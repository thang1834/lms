//! Global search & quick actions (phase 1, feature 61):
//! one search endpoint over the record types the caller
//! may see, grouped by type, scoped by `center_id` and
//! by role inside every query (platform-rules.md
//! section 2). See `handler` for the type registry and
//! the per-role visibility rules.
pub mod handler;
