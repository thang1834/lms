//! Notification center (phase 9, issue #13, features 7 and
//! 35, plus feature 98): centrally managed message templates,
//! a unified in-app inbox, per-user channel preferences and
//! the external-delivery outbox live in `handler`; the
//! real-time WebSocket push of new inbox rows and read-state
//! sync lives in `realtime`. Provider workers for
//! Zalo/email/SMS/push are a later slice; this module only
//! queues external deliveries, it never calls a provider.
pub mod handler;
pub mod realtime;
