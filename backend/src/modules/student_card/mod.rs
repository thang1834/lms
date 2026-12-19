//! Student cards and access control (phase 3,
//! feature 60): per-center student cards linked to a
//! STUDENT of the same center and an append-only log of
//! entry/exit checks by card code, granted or denied
//! with a reason. Backend only, no web UI in this
//! slice. See `handler` for the lifecycle and boundary.
pub mod handler;
