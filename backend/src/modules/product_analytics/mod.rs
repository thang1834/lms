//! Product measurement (phase 9, feature 88): client
//! usage events from the closed catalog in
//! `docs/06-operations-customers/analytics-events.md`,
//! recorded with a server-side pseudonymous id, plus the
//! manager usage summary and funnels. See `handler` for
//! the catalog, privacy boundary and role scoping.
pub mod handler;
