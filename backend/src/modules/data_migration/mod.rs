//! Data migration and reconciliation (phase 2,
//! feature 85): center managers keep a ledger of
//! migration batches from a source system, record
//! source-vs-target counts per dataset, run the new
//! system in parallel, and sign the batch off only
//! when no discrepancy is left unresolved; parallel
//! run, sign-off and rollback decisions are kept as
//! immutable minutes.

pub mod handler;
pub mod repository;
pub mod service;
