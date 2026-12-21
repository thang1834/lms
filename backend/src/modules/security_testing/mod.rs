//! Security testing and recovery-drill
//! registry (feature 84): per-center security
//! test campaigns, findings with
//! severity-based remediation deadlines and
//! overdue tracking, and center-level recovery
//! exercises with RTO targets and cadence.
//! The registry never runs a penetration test,
//! never scans anything and never restores a
//! backup; records are entered after testing
//! or exercising elsewhere (local, CI or
//! staging), never against production.

pub mod handler;
pub mod repository;
pub mod service;
