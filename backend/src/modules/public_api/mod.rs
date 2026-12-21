//! Public API keys and outbound webhooks
//! (feature 49): per-center API keys stored as
//! SHA-256 hashes with a fixed scope allowlist, a
//! public key-authenticated read seam, HTTPS
//! webhook endpoints subscribed to a fixed event
//! catalog, and a signed delivery queue whose
//! attempt outcomes are recorded in the registry.
//! No outbound HTTP call is made by this slice
//! and no domain event is emitted automatically
//! yet; key material, signing secrets, endpoint
//! URLs and payloads never reach audit rows.

pub mod handler;
pub mod repository;
pub mod service;
