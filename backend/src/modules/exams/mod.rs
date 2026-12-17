//! Examinations (phase 7, issue #11): the question bank,
//! randomized quiz generation, auto-graded attempts, the
//! gradebook sync of exam scores and the basic integrity log
//! (FR-QUIZ-01/02/03) live in `handler`. The capstone council
//! and certificates are the other phase-7 slices. Reusable
//! exam matrix templates and paper generation from a matrix
//! (feature 94, issue #166) live in `matrix`.
pub mod handler;
pub mod matrix;
