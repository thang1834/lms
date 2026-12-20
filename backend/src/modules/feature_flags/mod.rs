//! Feature flags, A/B assignment and the status
//! page (phase 9, feature 81): each center keeps
//! its own flags with a rollout percentage and a
//! treatment share, evaluates a flag for a subject
//! deterministically, and records status incidents
//! whose open severities drive the overall
//! status-page state. This slice calls no external
//! flag service, sends no notification and
//! publishes no public status page.

pub mod handler;
pub mod repository;
pub mod service;
