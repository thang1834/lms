//! Teacher groups and shared classes (phase 9, feature 96,
//! issue #168): subject/department groups with invitations
//! and join requests, plus per-class access levels
//! (`view`/`grade`/`admin`) granted to colleagues. Leaving a
//! group never deletes class data. See `handler`.
pub mod handler;
