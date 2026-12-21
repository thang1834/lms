//! Multi-center / multi-brand registry
//! (feature 50): one center runs several brands,
//! each with display fields, registered
//! hostnames and message templates, plus a
//! public hostname-to-brand resolve endpoint.
//! No domain is bought, no DNS record is
//! checked and no template is rendered or sent
//! by this slice; audit rows carry slugs, kinds,
//! statuses and counts only.

pub mod handler;
pub mod repository;
pub mod service;
