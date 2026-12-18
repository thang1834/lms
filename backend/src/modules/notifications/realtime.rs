//! Real-time in-app notifications over WebSocket (phase 9,
//! feature 98, issue #170).
//!
//! A signed-in client first exchanges its bearer access token
//! for a short-lived, single-use WebSocket ticket
//! (`POST /api/v1/notifications/ws-ticket`, permission
//! `notifications:read`) and then opens
//! `GET /api/v1/notifications/ws?ticket=...`. Browsers cannot
//! set an `Authorization` header on a WebSocket handshake, and
//! putting the access token itself in the URL would leak it
//! into proxy/access logs, so the ticket is a separate
//! 256-bit random value that lives 30 seconds, is bound to
//! the caller's center, user and login session (`sid`), is
//! stored only as a SHA-256 hash, and is consumed by the
//! first handshake that presents it. A center-less
//! `PLATFORM_ADMIN` operator mints the same ticket for its
//! platform inbox (migration 0067); its scope is the null
//! center, which no tenant connection can ever share. A cross-site page cannot
//! mint a ticket (the mint endpoint needs the bearer token),
//! so the socket is not exposed to cross-site WebSocket
//! hijacking.
//!
//! Events are JSON text frames: `connected` (with the current
//! unread count, so the client badge resynchronizes on every
//! reconnect), `notification.created` (the same inbox row the
//! REST list returns), `notification.read` and
//! `notification.read_all` (read-state sync across the
//! caller's own tabs/devices) and `pong` answering a client
//! `{"type":"ping"}`. The server also sends protocol ping
//! frames every 30 seconds and drops connections that stay
//! silent for 75 seconds; every connection is closed after
//! 30 minutes so the client re-authenticates with a fresh
//! ticket instead of holding a socket past session revocation
//! or permission changes. Delivery is scoped by
//! `(center_id, recipient_user_id)`: an event is only ever
//! handed to connections registered for that exact pair, so
//! nothing crosses tenants or users.
//!
//! Connection limits (feature 98 asks for a per-session cap):
//! at most 5 live connections per login session and 10 per
//! user; opening one more evicts the oldest connection of
//! that session (or user), which the evicted client treats
//! like any disconnect and covers with REST polling until it
//! reconnects. The hub is in-memory, so real-time delivery
//! reaches clients connected to this process; a multi-instance
//! deployment needs a shared bus (for example PostgreSQL
//! `LISTEN/NOTIFY` or Redis pub/sub) in a later slice, and
//! clients keep the REST inbox as the source of truth either
//! way — a missed event is never a lost notification.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use axum::Json;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::sync::mpsc;
use utoipa::{IntoParams, ToSchema};

use crate::app::AppState;
use crate::http::{ApiError, Envelope, ErrorEnvelope};
use crate::modules::auth::token;
use crate::modules::notifications::handler::{require_own_notifications, Notification};

/// Seconds a minted ticket stays redeemable.
pub const TICKET_TTL_SECONDS: u64 = 30;
/// Live connections allowed per login session (`sid`).
pub const MAX_CONNECTIONS_PER_SESSION: usize = 5;
/// Live connections allowed per user across all sessions.
pub const MAX_CONNECTIONS_PER_USER: usize = 10;
/// Server protocol-ping cadence, also told to the client.
pub const HEARTBEAT_SECONDS: u64 = 30;
/// Silence after which a connection is dropped as dead.
const IDLE_TIMEOUT_SECONDS: u64 = 75;
/// Hard connection lifetime; the client reconnects with a
/// fresh ticket (and therefore fresh authorization) after it.
pub const MAX_CONNECTION_SECONDS: u64 = 30 * 60;
/// Live tickets one user may hold; minting past it drops the
/// oldest, so a client loop cannot grow the ticket store.
const MAX_TICKETS_PER_USER: usize = 10;

/// Ticket answer of `POST /api/v1/notifications/ws-ticket`.
/// The plain ticket is returned exactly once; open
/// `wsPath?ticket=<ticket>` within `expiresInSeconds`.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct NotificationWsTicket {
    pub ticket: String,
    pub expires_in_seconds: u64,
    pub ws_path: String,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct NotificationWsQuery {
    /// Single-use ticket from the ws-ticket endpoint.
    pub ticket: Option<String>,
}

/// Who a consumed ticket (and therefore the socket) belongs
/// to. Center and user scope every event the socket may
/// see; a null center is the platform-operator scope
/// (migration 0067), never a tenant.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RealtimeIdentity {
    pub center_id: Option<String>,
    pub user_id: String,
    pub session_id: String,
}

struct Ticket {
    identity: RealtimeIdentity,
    expires_at: Instant,
}

struct Connection {
    id: u64,
    session_id: String,
    sender: mpsc::UnboundedSender<Arc<str>>,
}

#[derive(Default)]
struct HubInner {
    tickets: HashMap<String, Ticket>,
    connections: HashMap<(Option<String>, String), Vec<Connection>>,
    next_connection_id: u64,
}

/// In-memory registry of pending tickets and live sockets,
/// shared through `AppState`. All state is process-local by
/// design (see the module docs for the multi-instance note).
#[derive(Default)]
pub struct RealtimeHub {
    inner: Mutex<HubInner>,
}

fn ticket_hash(ticket: &str) -> String {
    use std::fmt::Write as _;
    let mut hasher = Sha256::new();
    hasher.update(ticket.as_bytes());
    let mut hash = String::with_capacity(64);
    for byte in hasher.finalize() {
        // Writing hex into a String cannot fail.
        let _ = write!(hash, "{byte:02x}");
    }
    hash
}

impl RealtimeHub {
    pub fn new() -> Self {
        Self::default()
    }

    /// Mints a single-use ticket for one identity. Only the
    /// hash is kept; the plain value leaves exactly once.
    pub fn issue_ticket(&self, identity: RealtimeIdentity) -> String {
        self.issue_ticket_at(identity, Instant::now())
    }

    fn issue_ticket_at(&self, identity: RealtimeIdentity, now: Instant) -> String {
        let plain = token::generate_refresh_token();
        let mut inner = self.lock();
        inner.tickets.retain(|_, ticket| ticket.expires_at > now);
        let mut mine: Vec<(String, Instant)> = inner
            .tickets
            .iter()
            .filter(|(_, ticket)| {
                ticket.identity.center_id == identity.center_id
                    && ticket.identity.user_id == identity.user_id
            })
            .map(|(hash, ticket)| (hash.clone(), ticket.expires_at))
            .collect();
        mine.sort_by_key(|(_, expires_at)| *expires_at);
        while mine.len() >= MAX_TICKETS_PER_USER {
            let (oldest, _) = mine.remove(0);
            inner.tickets.remove(&oldest);
        }
        inner.tickets.insert(
            ticket_hash(&plain),
            Ticket {
                identity,
                expires_at: now + Duration::from_secs(TICKET_TTL_SECONDS),
            },
        );
        plain
    }

    /// Redeems a ticket exactly once. Unknown, expired and
    /// already-redeemed tickets all answer `None`, so the
    /// handshake cannot tell them apart.
    pub fn consume_ticket(&self, plain: &str) -> Option<RealtimeIdentity> {
        self.consume_ticket_at(plain, Instant::now())
    }

    fn consume_ticket_at(&self, plain: &str, now: Instant) -> Option<RealtimeIdentity> {
        let mut inner = self.lock();
        inner.tickets.retain(|_, ticket| ticket.expires_at > now);
        inner
            .tickets
            .remove(&ticket_hash(plain))
            .map(|ticket| ticket.identity)
    }

    /// Registers one live socket and returns its connection
    /// id. Evicts the oldest connection of the session (then
    /// of the user) past the caps; an evicted socket sees its
    /// channel close and disconnects itself.
    pub fn register(
        &self,
        identity: &RealtimeIdentity,
        sender: mpsc::UnboundedSender<Arc<str>>,
    ) -> u64 {
        let mut inner = self.lock();
        inner.next_connection_id += 1;
        let connection_id = inner.next_connection_id;
        let key = (identity.center_id.clone(), identity.user_id.clone());
        let connections = inner.connections.entry(key).or_default();
        connections.push(Connection {
            id: connection_id,
            session_id: identity.session_id.clone(),
            sender,
        });
        while connections
            .iter()
            .filter(|connection| connection.session_id == identity.session_id)
            .count()
            > MAX_CONNECTIONS_PER_SESSION
        {
            if let Some(position) = connections
                .iter()
                .position(|connection| connection.session_id == identity.session_id)
            {
                connections.remove(position);
            } else {
                break;
            }
        }
        while connections.len() > MAX_CONNECTIONS_PER_USER {
            connections.remove(0);
        }
        connection_id
    }

    /// Drops one socket registration; unknown ids are a no-op.
    pub fn unregister(&self, identity: &RealtimeIdentity, connection_id: u64) {
        let mut inner = self.lock();
        let key = (identity.center_id.clone(), identity.user_id.clone());
        if let Some(connections) = inner.connections.get_mut(&key) {
            connections.retain(|connection| connection.id != connection_id);
            if connections.is_empty() {
                inner.connections.remove(&key);
            }
        }
    }

    /// Hands one serialized event to every live connection of
    /// exactly this `(center, user)` pair and answers how
    /// many sockets took it. A null center addresses the
    /// platform-operator scope only. Dead registrations are
    /// pruned.
    pub fn publish(&self, center_id: Option<&str>, user_id: &str, event: &str) -> usize {
        let mut inner = self.lock();
        let key = (center_id.map(ToString::to_string), user_id.to_string());
        let Some(connections) = inner.connections.get_mut(&key) else {
            return 0;
        };
        let payload: Arc<str> = Arc::from(event);
        let mut delivered = 0;
        connections.retain(|connection| {
            if connection.sender.send(Arc::clone(&payload)).is_ok() {
                delivered += 1;
                true
            } else {
                false
            }
        });
        if connections.is_empty() {
            inner.connections.remove(&key);
        }
        delivered
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HubInner> {
        // A poisoned hub mutex only means another thread
        // panicked while holding it; the registry data is
        // still structurally sound, so keep serving instead of
        // taking real-time delivery down with it.
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

/// Serializes one event frame; the shapes are the contract
/// the web/desktop/mobile clients parse.
pub fn connected_event(unread_count: i64) -> String {
    serde_json::json!({
        "type": "connected",
        "unreadCount": unread_count,
        "heartbeatSeconds": HEARTBEAT_SECONDS,
        "maxConnectionSeconds": MAX_CONNECTION_SECONDS,
    })
    .to_string()
}

pub fn notification_created_event(notification: &Notification) -> String {
    serde_json::json!({
        "type": "notification.created",
        "notification": notification,
    })
    .to_string()
}

pub fn notification_read_event(notification_id: &str) -> String {
    serde_json::json!({
        "type": "notification.read",
        "notificationId": notification_id,
    })
    .to_string()
}

pub fn notification_read_all_event(marked_count: i64) -> String {
    serde_json::json!({
        "type": "notification.read_all",
        "markedCount": marked_count,
    })
    .to_string()
}

fn pong_event() -> String {
    serde_json::json!({ "type": "pong" }).to_string()
}

fn ticket_invalid() -> ApiError {
    ApiError::new(
        StatusCode::UNAUTHORIZED,
        "NOTIFICATION_WS_TICKET_INVALID",
        "The real-time notification ticket is invalid or has expired.",
    )
}

/// `POST /api/v1/notifications/ws-ticket` — mint one ticket.
#[utoipa::path(
    post,
    path = "/api/v1/notifications/ws-ticket",
    tag = "notifications",
    description = "Mint a single-use ticket for the real-time notification WebSocket (feature 98): open GET /api/v1/notifications/ws?ticket=<ticket> within expiresInSeconds (30). The ticket is bound to the caller's center, user and login session, stored only as a hash, and consumed by the first handshake; an unknown, expired or reused ticket answers 401 NOTIFICATION_WS_TICKET_INVALID. The socket then receives JSON events connected (with unreadCount), notification.created, notification.read and notification.read_all for the caller's own inbox only, at most 5 live connections per session and 10 per user (the oldest is evicted), each connection capped at 30 minutes before the client reconnects with a fresh ticket. Requires permission notifications:read.",
    security(("bearer_auth" = [])),
    responses((status = 201, description = "Single-use WebSocket ticket", body = Envelope<NotificationWsTicket>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_notification_ws_ticket(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<(StatusCode, Json<Envelope<NotificationWsTicket>>), ApiError> {
    let (caller, center_id) = require_own_notifications(&state, &headers).await?;
    let ticket = state.realtime.issue_ticket(RealtimeIdentity {
        center_id,
        user_id: caller.user_id().to_string(),
        session_id: caller.claims.sid.clone(),
    });
    Ok((
        StatusCode::CREATED,
        Envelope::ok(NotificationWsTicket {
            ticket,
            expires_in_seconds: TICKET_TTL_SECONDS,
            ws_path: "/api/v1/notifications/ws".to_string(),
        }),
    ))
}

/// `GET /api/v1/notifications/ws?ticket=...` — the socket.
/// Deliberately not an `OpenAPI` operation (utoipa cannot
/// describe WebSocket frames); the contract lives in
/// `docs/03-backend-data/api-specification.md` section 2.8.
pub async fn notification_ws(
    State(state): State<AppState>,
    Query(query): Query<NotificationWsQuery>,
    upgrade: WebSocketUpgrade,
) -> Result<Response, ApiError> {
    let plain = query
        .ticket
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(ticket_invalid)?;
    let identity = state
        .realtime
        .consume_ticket(plain)
        .ok_or_else(ticket_invalid)?;
    let unread_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM notifications \
         WHERE center_id IS NOT DISTINCT FROM $1::uuid \
           AND recipient_user_id = $2::uuid \
           AND deleted_at IS NULL AND inbox_visible AND read_at IS NULL",
    )
    .bind(identity.center_id.as_deref())
    .bind(&identity.user_id)
    .fetch_one(&state.pool)
    .await?;
    let hub = Arc::clone(&state.realtime);
    Ok(upgrade.on_upgrade(move |socket| handle_socket(socket, hub, identity, unread_count)))
}

async fn handle_socket(
    mut socket: WebSocket,
    hub: Arc<RealtimeHub>,
    identity: RealtimeIdentity,
    unread_count: i64,
) {
    let (sender, mut receiver) = mpsc::unbounded_channel::<Arc<str>>();
    let connection_id = hub.register(&identity, sender);
    let connected = connected_event(unread_count);
    if socket.send(Message::Text(connected.into())).await.is_err() {
        hub.unregister(&identity, connection_id);
        return;
    }
    let mut heartbeat = tokio::time::interval(Duration::from_secs(HEARTBEAT_SECONDS));
    heartbeat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let deadline = tokio::time::sleep(Duration::from_secs(MAX_CONNECTION_SECONDS));
    tokio::pin!(deadline);
    let mut last_activity = Instant::now();
    loop {
        tokio::select! {
            outgoing = receiver.recv() => {
                match outgoing {
                    // Evicted by a newer connection of this
                    // session/user: close so the client falls
                    // back to polling instead of sitting on a
                    // socket that will never receive events.
                    None => break,
                    Some(event) => {
                        if socket.send(Message::Text(event.to_string().into())).await.is_err() {
                            break;
                        }
                    }
                }
            }
            incoming = socket.recv() => {
                match incoming {
                    Some(Ok(Message::Text(text))) => {
                        last_activity = Instant::now();
                        if is_ping(&text) && socket.send(Message::Text(pong_event().into())).await.is_err() {
                            break;
                        }
                    }
                    Some(Ok(Message::Ping(payload))) => {
                        last_activity = Instant::now();
                        if socket.send(Message::Pong(payload)).await.is_err() {
                            break;
                        }
                    }
                    Some(Ok(Message::Pong(_))) => {
                        last_activity = Instant::now();
                    }
                    Some(Ok(Message::Binary(_) | Message::Close(_)) | Err(_)) | None => break,
                }
            }
            _ = heartbeat.tick() => {
                if last_activity.elapsed() > Duration::from_secs(IDLE_TIMEOUT_SECONDS) {
                    break;
                }
                if socket.send(Message::Ping(Vec::new().into())).await.is_err() {
                    break;
                }
            }
            () = &mut deadline => {
                let _ = socket
                    .send(Message::Close(Some(CloseFrame {
                        code: 1001,
                        reason: "reconnect with a fresh ticket".into(),
                    })))
                    .await;
                break;
            }
        }
    }
    hub.unregister(&identity, connection_id);
}

/// Client heartbeat text frame: `{"type":"ping"}` (a bare
/// `ping` is accepted too for simple native clients).
fn is_ping(text: &str) -> bool {
    let text = text.trim();
    if text == "ping" {
        return true;
    }
    serde_json::from_str::<serde_json::Value>(text)
        .ok()
        .and_then(|value| {
            value
                .get("type")
                .and_then(serde_json::Value::as_str)
                .map(str::to_string)
        })
        .as_deref()
        == Some("ping")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn identity(center: &str, user: &str, session: &str) -> RealtimeIdentity {
        RealtimeIdentity {
            center_id: Some(center.to_string()),
            user_id: user.to_string(),
            session_id: session.to_string(),
        }
    }

    #[test]
    fn ticket_is_single_use_and_expires() {
        let hub = RealtimeHub::new();
        let now = Instant::now();
        let plain = hub.issue_ticket_at(identity("c1", "u1", "s1"), now);
        assert_eq!(
            hub.consume_ticket_at(&plain, now),
            Some(identity("c1", "u1", "s1"))
        );
        // Second redemption of the same ticket fails.
        assert_eq!(hub.consume_ticket_at(&plain, now), None);
        // Unknown tickets fail the same way.
        assert_eq!(hub.consume_ticket_at("not-a-ticket", now), None);
        // A ticket presented after its TTL fails.
        let stale = hub.issue_ticket_at(identity("c1", "u1", "s1"), now);
        let later = now + Duration::from_secs(TICKET_TTL_SECONDS + 1);
        assert_eq!(hub.consume_ticket_at(&stale, later), None);
    }

    #[test]
    fn publish_reaches_only_the_exact_center_and_user() {
        let hub = RealtimeHub::new();
        let (tx_a, mut rx_a) = mpsc::unbounded_channel();
        let (tx_b, mut rx_b) = mpsc::unbounded_channel();
        let (tx_c, mut rx_c) = mpsc::unbounded_channel();
        hub.register(&identity("c1", "u1", "s1"), tx_a);
        // Same user id in another center, and another user in
        // the same center: neither may receive the event.
        hub.register(&identity("c2", "u1", "s1"), tx_b);
        hub.register(&identity("c1", "u2", "s1"), tx_c);
        assert_eq!(hub.publish(Some("c1"), "u1", "{\"type\":\"x\"}"), 1);
        assert_eq!(rx_a.try_recv().unwrap().as_ref(), "{\"type\":\"x\"}");
        assert!(rx_b.try_recv().is_err());
        assert!(rx_c.try_recv().is_err());
        assert_eq!(hub.publish(Some("c9"), "u9", "{}"), 0);
        // The platform scope (null center) is its own pair:
        // a tenant connection of the same user id never
        // receives a platform event and vice versa.
        let (tx_platform, mut rx_platform) = mpsc::unbounded_channel();
        hub.register(
            &RealtimeIdentity {
                center_id: None,
                user_id: "u1".to_string(),
                session_id: "s1".to_string(),
            },
            tx_platform,
        );
        assert_eq!(hub.publish(None, "u1", "{\"type\":\"p\"}"), 1);
        assert_eq!(rx_platform.try_recv().unwrap().as_ref(), "{\"type\":\"p\"}");
        assert!(rx_a.try_recv().is_err());
        assert!(rx_b.try_recv().is_err());
    }

    #[test]
    fn session_limit_evicts_the_oldest_connection() {
        let hub = RealtimeHub::new();
        let mut receivers = Vec::new();
        for _ in 0..=MAX_CONNECTIONS_PER_SESSION {
            let (tx, rx) = mpsc::unbounded_channel();
            hub.register(&identity("c1", "u1", "s1"), tx);
            receivers.push(rx);
        }
        // The oldest socket was evicted: its channel is closed.
        assert!(matches!(
            receivers[0].try_recv(),
            Err(mpsc::error::TryRecvError::Disconnected)
        ));
        assert_eq!(
            hub.publish(Some("c1"), "u1", "{}"),
            MAX_CONNECTIONS_PER_SESSION
        );
        // A different session of the same user is unaffected
        // by the per-session cap.
        let (tx, mut rx) = mpsc::unbounded_channel();
        hub.register(&identity("c1", "u1", "s2"), tx);
        assert_eq!(
            hub.publish(Some("c1"), "u1", "{}"),
            MAX_CONNECTIONS_PER_SESSION + 1
        );
        assert!(rx.try_recv().is_ok());
    }

    #[test]
    fn unregister_stops_delivery_and_prunes_dead_sockets() {
        let hub = RealtimeHub::new();
        let (tx, mut rx) = mpsc::unbounded_channel();
        let connection_id = hub.register(&identity("c1", "u1", "s1"), tx);
        hub.unregister(&identity("c1", "u1", "s1"), connection_id);
        assert_eq!(hub.publish(Some("c1"), "u1", "{}"), 0);
        assert!(matches!(
            rx.try_recv(),
            Err(mpsc::error::TryRecvError::Disconnected)
        ));
        // A socket whose receiver vanished without unregister
        // is pruned on the next publish instead of erroring.
        let (tx, rx) = mpsc::unbounded_channel();
        hub.register(&identity("c1", "u1", "s1"), tx);
        drop(rx);
        assert_eq!(hub.publish(Some("c1"), "u1", "{}"), 0);
        assert_eq!(hub.publish(Some("c1"), "u1", "{}"), 0);
    }

    #[test]
    fn event_frames_carry_the_documented_shape() {
        let connected: serde_json::Value = serde_json::from_str(&connected_event(3)).unwrap();
        assert_eq!(connected["type"], "connected");
        assert_eq!(connected["unreadCount"], 3);
        let created: serde_json::Value =
            serde_json::from_str(&notification_created_event(&Notification {
                id: "n1".to_string(),
                category: "LEARNING".to_string(),
                title: "Điểm mới".to_string(),
                body: "Đã có điểm".to_string(),
                link_path: Some("/dashboard/gradebook".to_string()),
                is_read: false,
                read_at: None,
                sender_name: Some("Giáo viên".to_string()),
                created_at: "2026-12-18T02:00:00Z".to_string(),
            }))
            .unwrap();
        assert_eq!(created["type"], "notification.created");
        assert_eq!(created["notification"]["id"], "n1");
        assert_eq!(created["notification"]["isRead"], false);
        assert!(is_ping("{\"type\":\"ping\"}"));
        assert!(is_ping("ping"));
        assert!(!is_ping("{\"type\":\"notification.read\"}"));
        assert!(!is_ping("not json"));
    }
}
