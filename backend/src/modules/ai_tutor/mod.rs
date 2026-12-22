//! AI tutor by curriculum (phase 4, feature 62):
//! per-center tutor sessions whose answers are local
//! and extractive only -- ranked verbatim excerpts of
//! the center's own published lessons, courses,
//! subjects and visible library documents, with
//! citations and an explicit no-answer state. No
//! external AI provider is called; that decision
//! (provider, cost, learner data) is still the
//! owner's. Backend only, no web UI in this slice.
//! See `handler` for the scope and boundary. The
//! similarly named operations assistant
//! (feature 51) is a different surface: a
//! deterministic suggestion ledger for staff,
//! with no learner-facing answers.
pub mod handler;
