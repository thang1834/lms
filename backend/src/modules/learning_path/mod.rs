//! Personalized learning paths (phase 4, feature 57):
//! an ordered per-student plan whose steps reference a
//! course, subject, assignment or quiz, with per-step
//! progress and a deterministic next-step
//! recommendation. No external AI provider is called.
//! See `handler` for the lifecycle and boundary.
pub mod handler;
