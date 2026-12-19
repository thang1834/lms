//! Document library with versions and role visibility
//! (phase 4, feature 43): center-scoped documents with
//! append-only versions, a draft/published/archived
//! lifecycle and a visibility level per document. See
//! `library` for the categories, the visibility rules
//! and the boundary (metadata and storage references
//! only -- no file upload or serving yet).
pub mod library;
