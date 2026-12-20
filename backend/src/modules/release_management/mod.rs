//! Release management and rollback (phase 9,
//! feature 87): center managers keep a ledger of
//! application releases, record the pre-release gate
//! checks, approve only when no check is pending or
//! failed and a rollback plan is written, and keep
//! immutable minutes for review, approval, the
//! recorded release and any rollback. This slice
//! records decisions only; it deploys nothing and
//! runs no rollback itself.

pub mod handler;
pub mod repository;
pub mod service;
