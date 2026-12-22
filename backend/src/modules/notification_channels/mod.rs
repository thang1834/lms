//! Notification channel configuration,
//! routing and internal test registry
//! (feature 35): per-center Zalo OA / SMS /
//! email channel configurations with a draft /
//! `ready` / disabled lifecycle, a
//! configuration reference name (never a
//! secret value), quiet hours and message
//! limits; routing rules mapping a
//! notification category to a configured
//! channel in priority order; and internal
//! dry-run test records evaluated against the
//! existing notification outbox. The registry
//! calls no provider and sends nothing
//! externally; templates, inbox, preferences,
//! the outbox queue, triggers, the scheduler
//! and realtime push stay in the
//! `notifications` module.

pub mod handler;
pub mod repository;
pub mod service;
