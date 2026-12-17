//! Notification center foundation (phase 9, issue #13,
//! features 7 and 35): centrally managed message templates,
//! a unified in-app inbox, per-user channel preferences and
//! the external-delivery outbox live in `handler`. Provider
//! workers for Zalo/email/SMS/push are a later slice; this
//! module only queues deliveries, it never calls a provider.
pub mod handler;
