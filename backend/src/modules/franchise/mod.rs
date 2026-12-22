//! Franchise partner and white-label
//! registry (feature 79): per-center
//! franchise partners with a prospect /
//! negotiating / active / suspended /
//! terminated lifecycle, white-label brand
//! packages (display name, colors, logo
//! reference, unverified domain reference,
//! draft / active) and an operational
//! readiness checklist. The registry stores
//! no fee or contract term, asserts no legal
//! effect, resolves no domain, creates no
//! tenant and does not replace the live
//! multi-brand registry of feature 50.

pub mod handler;
pub mod repository;
pub mod service;
