//! Retail sales and inventory (phase 8, feature 59,
//! issue #38): a per-center catalog of books, uniforms
//! and supplies, an append-only stock movement ledger
//! and counter sales that deduct stock atomically.
//! Backend only, no web UI in this slice. See `handler`
//! for the lifecycle and boundary.
pub mod handler;
