//! Trash and restore of soft-deleted records (phase 9,
//! feature 97, issue #169): the center trash lists the
//! `deleted_at` rows of the master-data and question-bank
//! domains whose restore is safe to automate, restores one
//! record at a time under its live-code/name uniqueness
//! rules, and permanently purges only for `SUPER_ADMIN`
//! with typed confirmation, a foreign-key reference guard
//! and a full audit snapshot. See `handler`.
pub mod handler;
