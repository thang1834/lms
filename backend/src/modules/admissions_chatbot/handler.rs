//! HTTP handlers for the admissions chatbot
//! (feature 69): managers maintain the FAQ
//! knowledge base, coordinators work the
//! internal conversation ledger. A visitor
//! message is matched locally and
//! deterministically against the published
//! FAQs; the best match answers as the bot and
//! no match escalates to staff. The service
//! layer owns validation, matching and the
//! lifecycles; these handlers authenticate,
//! check the permission plus a matrix role and
//! center scope, and map DTOs.
//!
//! RBAC: `admissions_chatbot:read` and
//! `admissions_chatbot:manage_conversations`
//! for `SUPER_ADMIN`, `ACADEMIC_MANAGER` and
//! `CLASS_COORDINATOR`;
//! `admissions_chatbot:manage_faqs` for
//! `SUPER_ADMIN` and `ACADEMIC_MANAGER`. No
//! external AI provider is called, no public
//! widget is exposed, nothing is sent outside
//! the system and no visitor name, phone
//! number or email is collected. Audit rows
//! carry topics, channels, statuses and counts
//! only.

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

use crate::app::AppState;
use crate::http::{normalize_pagination, page_meta, ApiError, Envelope, ErrorEnvelope};
use crate::modules::admissions_chatbot::repository::{
    ConversationRow, FaqRow, MessageRow, SummaryRow,
};
use crate::modules::admissions_chatbot::service::{
    self, Caller, ConversationInput, EscalateInput, FaqInput, FaqStatusInput, MessageExchange,
    MessageInput,
};
use crate::modules::auth::rbac::{self, Authorized};

/// Roles that may read the chatbot ledger and
/// work conversations; the service narrows FAQ
/// management to `SUPER_ADMIN` and
/// `ACADEMIC_MANAGER`.
const READER_ROLES: [&str; 3] = ["SUPER_ADMIN", "ACADEMIC_MANAGER", "CLASS_COORDINATOR"];

// ---------------------------------------------------------------------
// DTOs
// ---------------------------------------------------------------------

/// One FAQ of the center knowledge base.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct AdmissionsChatbotFaq {
    pub id: String,
    /// `tuition`, `schedule`, `courses`,
    /// `enrollment`, `trial`, `location`,
    /// `policies` or `other`.
    pub topic: String,
    pub question: String,
    pub answer: String,
    /// Keyword phrases the deterministic matcher
    /// looks for in a visitor message.
    pub keywords: Vec<String>,
    /// `draft`, `published` or `archived`. Only
    /// published FAQs answer.
    pub status: String,
    /// Tie-break order between equal matches;
    /// lower wins.
    pub priority: i32,
    pub match_count: i64,
    pub last_matched_at: Option<String>,
    pub published_at: Option<String>,
    pub archived_at: Option<String>,
    pub created_by_name: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

impl From<FaqRow> for AdmissionsChatbotFaq {
    fn from(row: FaqRow) -> Self {
        Self {
            id: row.id,
            topic: row.topic,
            question: row.question,
            answer: row.answer,
            keywords: row.keywords,
            status: row.status,
            priority: row.priority,
            match_count: row.match_count,
            last_matched_at: row.last_matched_at,
            published_at: row.published_at,
            archived_at: row.archived_at,
            created_by_name: row.created_by_name,
            created_at: row.created_at,
            updated_at: row.updated_at,
        }
    }
}

/// Create or replace one FAQ. A new FAQ starts
/// as a draft; publishing needs at least one
/// keyword.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct AdmissionsChatbotFaqRequest {
    pub topic: Option<String>,
    pub question: String,
    pub answer: String,
    pub keywords: Option<Vec<String>>,
    pub priority: Option<i32>,
}

impl From<AdmissionsChatbotFaqRequest> for FaqInput {
    fn from(request: AdmissionsChatbotFaqRequest) -> Self {
        Self {
            topic: request.topic,
            question: request.question,
            answer: request.answer,
            keywords: request.keywords,
            priority: request.priority,
        }
    }
}

/// Move one FAQ to `draft`, `published` or
/// `archived`.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct AdmissionsChatbotFaqStatusRequest {
    pub status: String,
}

impl From<AdmissionsChatbotFaqStatusRequest> for FaqStatusInput {
    fn from(request: AdmissionsChatbotFaqStatusRequest) -> Self {
        Self {
            status: request.status,
        }
    }
}

/// One internal conversation. Only a channel
/// label, a status and an optional staff
/// assignee are stored; no visitor contact
/// details exist in this slice.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct AdmissionsChatbotConversation {
    pub id: String,
    /// `internal`, `website`, `facebook`, `zalo`
    /// or `other` -- a label only; nothing is
    /// sent to that channel.
    pub channel: String,
    /// `open`, `escalated` or `closed`.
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

impl From<ConversationRow> for AdmissionsChatbotConversation {
    fn from(row: ConversationRow) -> Self {
        Self {
            id: row.id,
            channel: row.channel,
            status: row.status,
            assigned_to: row.assigned_to,
            assigned_to_name: row.assigned_to_name,
            messages_total: row.messages_total,
            visitor_messages: row.visitor_messages,
            bot_messages: row.bot_messages,
            staff_messages: row.staff_messages,
            escalated_at: row.escalated_at,
            closed_at: row.closed_at,
            last_message_at: row.last_message_at,
            created_by_name: row.created_by_name,
            created_at: row.created_at,
            updated_at: row.updated_at,
        }
    }
}

/// Open one internal conversation.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct AdmissionsChatbotConversationRequest {
    pub channel: Option<String>,
    pub assigned_to: Option<String>,
}

impl From<AdmissionsChatbotConversationRequest> for ConversationInput {
    fn from(request: AdmissionsChatbotConversationRequest) -> Self {
        Self {
            channel: request.channel,
            assigned_to: request.assigned_to,
        }
    }
}

/// One ledger message. A bot message cites the
/// FAQ it answered from and the match score.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct AdmissionsChatbotMessage {
    pub id: String,
    pub conversation_id: String,
    pub sequence_no: i64,
    /// `visitor`, `bot` or `staff`.
    pub sender_kind: String,
    pub body: String,
    pub matched_faq_id: Option<String>,
    pub matched_question: Option<String>,
    pub match_score: Option<i32>,
    pub staff_user_name: Option<String>,
    pub created_at: String,
}

impl From<MessageRow> for AdmissionsChatbotMessage {
    fn from(row: MessageRow) -> Self {
        Self {
            id: row.id,
            conversation_id: row.conversation_id,
            sequence_no: row.sequence_no,
            sender_kind: row.sender_kind,
            body: row.body,
            matched_faq_id: row.matched_faq_id,
            matched_question: row.matched_question,
            match_score: row.match_score,
            staff_user_name: row.staff_user_name,
            created_at: row.created_at,
        }
    }
}

/// Record one message: a visitor message is
/// matched against the published FAQs, a staff
/// reply clears an escalation.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct AdmissionsChatbotMessageRequest {
    /// `visitor` (default) or `staff`.
    pub sender_kind: Option<String>,
    pub body: String,
}

impl From<AdmissionsChatbotMessageRequest> for MessageInput {
    fn from(request: AdmissionsChatbotMessageRequest) -> Self {
        Self {
            sender_kind: request.sender_kind,
            body: request.body,
        }
    }
}

/// The outcome of recording one message.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct AdmissionsChatbotMessageExchange {
    pub conversation: AdmissionsChatbotConversation,
    pub message: AdmissionsChatbotMessage,
    /// The bot reply when a published FAQ
    /// matched; absent when the conversation
    /// escalated or a staff reply was recorded.
    pub bot_message: Option<AdmissionsChatbotMessage>,
    /// Whether the conversation now waits for
    /// staff.
    pub escalated: bool,
}

impl From<MessageExchange> for AdmissionsChatbotMessageExchange {
    fn from(exchange: MessageExchange) -> Self {
        Self {
            conversation: AdmissionsChatbotConversation::from(exchange.conversation),
            message: AdmissionsChatbotMessage::from(exchange.message),
            bot_message: exchange.bot_message.map(AdmissionsChatbotMessage::from),
            escalated: exchange.escalated,
        }
    }
}

/// Manually escalate one conversation,
/// optionally handing it to a staff member.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct AdmissionsChatbotEscalateRequest {
    pub assigned_to: Option<String>,
}

impl From<AdmissionsChatbotEscalateRequest> for EscalateInput {
    fn from(request: AdmissionsChatbotEscalateRequest) -> Self {
        Self {
            assigned_to: request.assigned_to,
        }
    }
}

/// Chatbot counts for the summary cards.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct AdmissionsChatbotSummary {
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
    /// Bot replies over visitor messages, one
    /// decimal place; 0 when no visitor message
    /// exists yet.
    pub bot_answer_rate_percent: f64,
}

impl From<SummaryRow> for AdmissionsChatbotSummary {
    fn from(row: SummaryRow) -> Self {
        let bot_answer_rate_percent = if row.visitor_messages > 0 {
            f64::from(
                i32::try_from(
                    (row.bot_messages * 1000 + row.visitor_messages / 2) / row.visitor_messages,
                )
                .unwrap_or(i32::MAX),
            ) / 10.0
        } else {
            0.0
        };
        Self {
            faqs_total: row.faqs_total,
            faqs_draft: row.faqs_draft,
            faqs_published: row.faqs_published,
            faqs_archived: row.faqs_archived,
            faq_matches_total: row.faq_matches_total,
            conversations_total: row.conversations_total,
            conversations_open: row.conversations_open,
            conversations_escalated: row.conversations_escalated,
            conversations_closed: row.conversations_closed,
            messages_total: row.messages_total,
            visitor_messages: row.visitor_messages,
            bot_messages: row.bot_messages,
            staff_messages: row.staff_messages,
            bot_answer_rate_percent,
        }
    }
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct FaqListQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    pub status: Option<String>,
    pub topic: Option<String>,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ConversationListQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    pub status: Option<String>,
    pub channel: Option<String>,
    pub assigned_to: Option<String>,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct MessageListQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
}

// ---------------------------------------------------------------------
// Authorization
// ---------------------------------------------------------------------

fn permission_denied() -> ApiError {
    ApiError::new(
        StatusCode::FORBIDDEN,
        "PERMISSION_DENIED",
        "You do not have permission to perform this action.",
    )
}

/// Permission plus matrix role plus center scope:
/// the permission alone (custom role) reaches
/// nothing.
async fn authorize(
    state: &AppState,
    headers: &HeaderMap,
    permission: &str,
) -> Result<Caller, ApiError> {
    let authorized: Authorized = rbac::require_permission(state, headers, permission).await?;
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
        .any(|role| READER_ROLES.contains(&role.as_str()))
    {
        return Err(permission_denied());
    }
    Ok(Caller {
        user_id: authorized.user_id().to_string(),
        center_id,
        roles,
    })
}

// ---------------------------------------------------------------------
// FAQs
// ---------------------------------------------------------------------

/// `GET /api/v1/admissions-chatbot/faqs`.
#[utoipa::path(
    get,
    path = "/api/v1/admissions-chatbot/faqs",
    tag = "admissions-chatbot",
    description = "List FAQs, published first then by priority, optionally filtered by status and topic. Requires permission admissions_chatbot:read.",
    params(FaqListQuery),
    responses((status = 200, description = "FAQ page", body = Envelope<Vec<AdmissionsChatbotFaq>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_faqs(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<FaqListQuery>,
) -> Result<Json<Envelope<Vec<AdmissionsChatbotFaq>>>, ApiError> {
    let caller = authorize(&state, &headers, "admissions_chatbot:read").await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let (faqs, total) = service::list_faqs(
        &state.pool,
        &caller,
        query.status.as_deref(),
        query.topic.as_deref(),
        per_page,
        (page - 1) * per_page,
    )
    .await?;
    Ok(Envelope::paged(
        faqs.into_iter().map(AdmissionsChatbotFaq::from).collect(),
        page_meta(page, per_page, total),
    ))
}

/// `POST /api/v1/admissions-chatbot/faqs`.
#[utoipa::path(
    post,
    path = "/api/v1/admissions-chatbot/faqs",
    tag = "admissions-chatbot",
    description = "Create one draft FAQ. A question another live FAQ of the center already holds answers 409 ADMISSIONS_CHATBOT_FAQ_QUESTION_ALREADY_EXISTS. Requires permission admissions_chatbot:manage_faqs.",
    request_body = AdmissionsChatbotFaqRequest,
    responses((status = 201, description = "Created FAQ", body = Envelope<AdmissionsChatbotFaq>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_faq(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<AdmissionsChatbotFaqRequest>,
) -> Result<(StatusCode, Json<Envelope<AdmissionsChatbotFaq>>), ApiError> {
    let caller = authorize(&state, &headers, "admissions_chatbot:manage_faqs").await?;
    let faq = service::create_faq(&state.pool, &caller, FaqInput::from(request)).await?;
    Ok((
        StatusCode::CREATED,
        Envelope::ok(AdmissionsChatbotFaq::from(faq)),
    ))
}

/// `GET /api/v1/admissions-chatbot/faqs/{id}`.
#[utoipa::path(
    get,
    path = "/api/v1/admissions-chatbot/faqs/{id}",
    tag = "admissions-chatbot",
    description = "Get one FAQ; another center FAQ answers ADMISSIONS_CHATBOT_FAQ_NOT_FOUND. Requires permission admissions_chatbot:read.",
    params(("id" = String, Path, description = "FAQ id")),
    responses((status = 200, description = "FAQ", body = Envelope<AdmissionsChatbotFaq>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_faq(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(faq_id): Path<String>,
) -> Result<Json<Envelope<AdmissionsChatbotFaq>>, ApiError> {
    let caller = authorize(&state, &headers, "admissions_chatbot:read").await?;
    let faq = service::get_faq(&state.pool, &caller, &faq_id).await?;
    Ok(Envelope::ok(AdmissionsChatbotFaq::from(faq)))
}

/// `PUT /api/v1/admissions-chatbot/faqs/{id}`.
#[utoipa::path(
    put,
    path = "/api/v1/admissions-chatbot/faqs/{id}",
    tag = "admissions-chatbot",
    description = "Replace one draft or published FAQ; an archived FAQ is frozen and answers 422 ADMISSIONS_CHATBOT_INVALID_TRANSITION, and a published FAQ must keep at least one keyword. Requires permission admissions_chatbot:manage_faqs.",
    params(("id" = String, Path, description = "FAQ id")),
    request_body = AdmissionsChatbotFaqRequest,
    responses((status = 200, description = "Updated FAQ", body = Envelope<AdmissionsChatbotFaq>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_faq(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(faq_id): Path<String>,
    Json(request): Json<AdmissionsChatbotFaqRequest>,
) -> Result<Json<Envelope<AdmissionsChatbotFaq>>, ApiError> {
    let caller = authorize(&state, &headers, "admissions_chatbot:manage_faqs").await?;
    let faq = service::update_faq(&state.pool, &caller, &faq_id, FaqInput::from(request)).await?;
    Ok(Envelope::ok(AdmissionsChatbotFaq::from(faq)))
}

/// `POST /api/v1/admissions-chatbot/faqs/{id}/status`.
#[utoipa::path(
    post,
    path = "/api/v1/admissions-chatbot/faqs/{id}/status",
    tag = "admissions-chatbot",
    description = "Move one FAQ: draft to published (needs at least one keyword, otherwise 422 ADMISSIONS_CHATBOT_FAQ_NOT_READY) or archived, published to draft or archived, archived to draft. Other moves answer 422 ADMISSIONS_CHATBOT_INVALID_TRANSITION. Requires permission admissions_chatbot:manage_faqs.",
    params(("id" = String, Path, description = "FAQ id")),
    request_body = AdmissionsChatbotFaqStatusRequest,
    responses((status = 200, description = "Updated FAQ", body = Envelope<AdmissionsChatbotFaq>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn set_faq_status(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(faq_id): Path<String>,
    Json(request): Json<AdmissionsChatbotFaqStatusRequest>,
) -> Result<Json<Envelope<AdmissionsChatbotFaq>>, ApiError> {
    let caller = authorize(&state, &headers, "admissions_chatbot:manage_faqs").await?;
    let faq = service::set_faq_status(&state.pool, &caller, &faq_id, FaqStatusInput::from(request))
        .await?;
    Ok(Envelope::ok(AdmissionsChatbotFaq::from(faq)))
}

/// `DELETE /api/v1/admissions-chatbot/faqs/{id}`.
#[utoipa::path(
    delete,
    path = "/api/v1/admissions-chatbot/faqs/{id}",
    tag = "admissions-chatbot",
    description = "Soft-delete one draft or archived FAQ; a published FAQ must be unpublished or archived first. Requires permission admissions_chatbot:manage_faqs.",
    params(("id" = String, Path, description = "FAQ id")),
    responses((status = 200, description = "Deleted FAQ", body = Envelope<AdmissionsChatbotFaq>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn delete_faq(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(faq_id): Path<String>,
) -> Result<Json<Envelope<AdmissionsChatbotFaq>>, ApiError> {
    let caller = authorize(&state, &headers, "admissions_chatbot:manage_faqs").await?;
    let faq = service::delete_faq(&state.pool, &caller, &faq_id).await?;
    Ok(Envelope::ok(AdmissionsChatbotFaq::from(faq)))
}

// ---------------------------------------------------------------------
// Conversations and messages
// ---------------------------------------------------------------------

/// `GET /api/v1/admissions-chatbot/conversations`.
#[utoipa::path(
    get,
    path = "/api/v1/admissions-chatbot/conversations",
    tag = "admissions-chatbot",
    description = "List internal conversations, escalated first then open, optionally filtered by status, channel and assignee. Requires permission admissions_chatbot:read.",
    params(ConversationListQuery),
    responses((status = 200, description = "Conversation page", body = Envelope<Vec<AdmissionsChatbotConversation>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_conversations(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ConversationListQuery>,
) -> Result<Json<Envelope<Vec<AdmissionsChatbotConversation>>>, ApiError> {
    let caller = authorize(&state, &headers, "admissions_chatbot:read").await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let (conversations, total) = service::list_conversations(
        &state.pool,
        &caller,
        query.status.as_deref(),
        query.channel.as_deref(),
        query.assigned_to.as_deref(),
        per_page,
        (page - 1) * per_page,
    )
    .await?;
    Ok(Envelope::paged(
        conversations
            .into_iter()
            .map(AdmissionsChatbotConversation::from)
            .collect(),
        page_meta(page, per_page, total),
    ))
}

/// `POST /api/v1/admissions-chatbot/conversations`.
#[utoipa::path(
    post,
    path = "/api/v1/admissions-chatbot/conversations",
    tag = "admissions-chatbot",
    description = "Open one internal conversation with a channel label and an optional staff assignee. No visitor name, phone number or email is collected and nothing is sent to the channel. Requires permission admissions_chatbot:manage_conversations.",
    request_body = AdmissionsChatbotConversationRequest,
    responses((status = 201, description = "Created conversation", body = Envelope<AdmissionsChatbotConversation>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_conversation(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<AdmissionsChatbotConversationRequest>,
) -> Result<(StatusCode, Json<Envelope<AdmissionsChatbotConversation>>), ApiError> {
    let caller = authorize(&state, &headers, "admissions_chatbot:manage_conversations").await?;
    let conversation =
        service::create_conversation(&state.pool, &caller, ConversationInput::from(request))
            .await?;
    Ok((
        StatusCode::CREATED,
        Envelope::ok(AdmissionsChatbotConversation::from(conversation)),
    ))
}

/// `GET /api/v1/admissions-chatbot/conversations/summary`.
#[utoipa::path(
    get,
    path = "/api/v1/admissions-chatbot/conversations/summary",
    tag = "admissions-chatbot",
    description = "FAQ, conversation and message counts plus the bot answer rate for the summary cards. Requires permission admissions_chatbot:read.",
    responses((status = 200, description = "Admissions chatbot summary", body = Envelope<AdmissionsChatbotSummary>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn admissions_chatbot_summary(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Envelope<AdmissionsChatbotSummary>>, ApiError> {
    let caller = authorize(&state, &headers, "admissions_chatbot:read").await?;
    let summary = service::summary(&state.pool, &caller).await?;
    Ok(Envelope::ok(AdmissionsChatbotSummary::from(summary)))
}

/// `GET /api/v1/admissions-chatbot/conversations/{id}`.
#[utoipa::path(
    get,
    path = "/api/v1/admissions-chatbot/conversations/{id}",
    tag = "admissions-chatbot",
    description = "Get one conversation; another center conversation answers ADMISSIONS_CHATBOT_CONVERSATION_NOT_FOUND. Requires permission admissions_chatbot:read.",
    params(("id" = String, Path, description = "Conversation id")),
    responses((status = 200, description = "Conversation", body = Envelope<AdmissionsChatbotConversation>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_conversation(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(conversation_id): Path<String>,
) -> Result<Json<Envelope<AdmissionsChatbotConversation>>, ApiError> {
    let caller = authorize(&state, &headers, "admissions_chatbot:read").await?;
    let conversation = service::get_conversation(&state.pool, &caller, &conversation_id).await?;
    Ok(Envelope::ok(AdmissionsChatbotConversation::from(
        conversation,
    )))
}

/// `GET /api/v1/admissions-chatbot/conversations/{id}/messages`.
#[utoipa::path(
    get,
    path = "/api/v1/admissions-chatbot/conversations/{id}/messages",
    tag = "admissions-chatbot",
    description = "List the messages of one conversation in sequence order. Requires permission admissions_chatbot:read.",
    params(("id" = String, Path, description = "Conversation id"), MessageListQuery),
    responses((status = 200, description = "Message page", body = Envelope<Vec<AdmissionsChatbotMessage>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_messages(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(conversation_id): Path<String>,
    Query(query): Query<MessageListQuery>,
) -> Result<Json<Envelope<Vec<AdmissionsChatbotMessage>>>, ApiError> {
    let caller = authorize(&state, &headers, "admissions_chatbot:read").await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let (messages, total) = service::list_messages(
        &state.pool,
        &caller,
        &conversation_id,
        per_page,
        (page - 1) * per_page,
    )
    .await?;
    Ok(Envelope::paged(
        messages
            .into_iter()
            .map(AdmissionsChatbotMessage::from)
            .collect(),
        page_meta(page, per_page, total),
    ))
}

/// `POST /api/v1/admissions-chatbot/conversations/{id}/messages`.
#[utoipa::path(
    post,
    path = "/api/v1/admissions-chatbot/conversations/{id}/messages",
    tag = "admissions-chatbot",
    description = "Record one message. A visitor message is matched locally and deterministically against the published FAQs: the best match is appended as the bot reply citing its FAQ and score, and no match escalates the conversation to staff. A staff reply clears an escalation back to open. A closed conversation answers 422 ADMISSIONS_CHATBOT_INVALID_TRANSITION. No external AI is called and nothing is sent outside the system. Requires permission admissions_chatbot:manage_conversations.",
    params(("id" = String, Path, description = "Conversation id")),
    request_body = AdmissionsChatbotMessageRequest,
    responses((status = 201, description = "Recorded message exchange", body = Envelope<AdmissionsChatbotMessageExchange>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn record_message(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(conversation_id): Path<String>,
    Json(request): Json<AdmissionsChatbotMessageRequest>,
) -> Result<(StatusCode, Json<Envelope<AdmissionsChatbotMessageExchange>>), ApiError> {
    let caller = authorize(&state, &headers, "admissions_chatbot:manage_conversations").await?;
    let exchange = service::record_message(
        &state.pool,
        &caller,
        &conversation_id,
        MessageInput::from(request),
    )
    .await?;
    Ok((
        StatusCode::CREATED,
        Envelope::ok(AdmissionsChatbotMessageExchange::from(exchange)),
    ))
}

/// `POST /api/v1/admissions-chatbot/conversations/{id}/escalate`.
#[utoipa::path(
    post,
    path = "/api/v1/admissions-chatbot/conversations/{id}/escalate",
    tag = "admissions-chatbot",
    description = "Manually escalate one open conversation to staff, optionally naming the assignee; an escalated conversation may be re-escalated only to hand it over. Requires permission admissions_chatbot:manage_conversations.",
    params(("id" = String, Path, description = "Conversation id")),
    request_body = AdmissionsChatbotEscalateRequest,
    responses((status = 200, description = "Updated conversation", body = Envelope<AdmissionsChatbotConversation>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn escalate_conversation(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(conversation_id): Path<String>,
    Json(request): Json<AdmissionsChatbotEscalateRequest>,
) -> Result<Json<Envelope<AdmissionsChatbotConversation>>, ApiError> {
    let caller = authorize(&state, &headers, "admissions_chatbot:manage_conversations").await?;
    let conversation = service::escalate_conversation(
        &state.pool,
        &caller,
        &conversation_id,
        EscalateInput::from(request),
    )
    .await?;
    Ok(Envelope::ok(AdmissionsChatbotConversation::from(
        conversation,
    )))
}

/// `POST /api/v1/admissions-chatbot/conversations/{id}/close`.
#[utoipa::path(
    post,
    path = "/api/v1/admissions-chatbot/conversations/{id}/close",
    tag = "admissions-chatbot",
    description = "Close one open or escalated conversation; the ledger stays as history. Requires permission admissions_chatbot:manage_conversations.",
    params(("id" = String, Path, description = "Conversation id")),
    responses((status = 200, description = "Updated conversation", body = Envelope<AdmissionsChatbotConversation>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn close_conversation(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(conversation_id): Path<String>,
) -> Result<Json<Envelope<AdmissionsChatbotConversation>>, ApiError> {
    let caller = authorize(&state, &headers, "admissions_chatbot:manage_conversations").await?;
    let conversation = service::close_conversation(&state.pool, &caller, &conversation_id).await?;
    Ok(Envelope::ok(AdmissionsChatbotConversation::from(
        conversation,
    )))
}

/// `POST /api/v1/admissions-chatbot/conversations/{id}/reopen`.
#[utoipa::path(
    post,
    path = "/api/v1/admissions-chatbot/conversations/{id}/reopen",
    tag = "admissions-chatbot",
    description = "Reopen one closed conversation back to open. Requires permission admissions_chatbot:manage_conversations.",
    params(("id" = String, Path, description = "Conversation id")),
    responses((status = 200, description = "Updated conversation", body = Envelope<AdmissionsChatbotConversation>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn reopen_conversation(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(conversation_id): Path<String>,
) -> Result<Json<Envelope<AdmissionsChatbotConversation>>, ApiError> {
    let caller = authorize(&state, &headers, "admissions_chatbot:manage_conversations").await?;
    let conversation = service::reopen_conversation(&state.pool, &caller, &conversation_id).await?;
    Ok(Envelope::ok(AdmissionsChatbotConversation::from(
        conversation,
    )))
}
