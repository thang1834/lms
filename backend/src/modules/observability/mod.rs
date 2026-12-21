//! Observability registry (feature 83):
//! per-center metric definitions with warn and
//! critical thresholds, manually recorded
//! samples and alert incidents that breaching
//! samples open or dedupe into. This registry
//! complements the process-level `/metrics`
//! Prometheus text endpoint, the `/health`
//! probes and the audit log; it calls no
//! external observability service and sends no
//! alerts anywhere.

pub mod handler;
pub mod repository;
pub mod service;
