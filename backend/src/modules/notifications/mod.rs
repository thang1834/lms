//! Notification center (phase 9, issue #13, features 7 and
//! 35, plus feature 98): centrally managed message templates,
//! a unified in-app inbox, per-user channel preferences and
//! the external-delivery outbox live in `handler`; the
//! real-time WebSocket push of new inbox rows and read-state
//! sync lives in `realtime`; automatic business-event
//! triggers (attendance alerts, Q&A answers, published
//! grades/feedback, session incidents, urgent broadcasts)
//! live in `triggers`; the time-driven session reminders
//! and late-teacher alerts live in `scheduler`, a background
//! worker emitting through the same trigger delivery.
//! Provider workers for
//! Zalo/email/SMS/push are a later slice; this module only
//! queues external deliveries, it never calls a provider.
//! Per-center Zalo OA/SMS/email channel configuration,
//! category routing and internal dry-run tests against
//! this outbox live in `notification_channels`
//! (feature 35), which also calls no provider.
pub mod handler;
pub mod realtime;
pub mod scheduler;
pub mod triggers;
