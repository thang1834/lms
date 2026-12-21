//! Offline/PWA, multilingual and accessibility
//! foundation (feature 80): per-center PWA and
//! offline-shell settings, per-user locale and
//! accessibility preferences, and an idempotent
//! registry of offline sync batches. The service
//! worker caches only the static app shell; API
//! responses and tenant data are never cached and
//! no external provider is called.

pub mod handler;
pub mod repository;
pub mod service;
