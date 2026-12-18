//! Examinations (phase 7, issue #11): the question bank,
//! randomized quiz generation, auto-graded attempts, the
//! gradebook sync of exam scores and the basic integrity log
//! (FR-QUIZ-01/02/03) live in `handler`. The capstone council
//! and certificates are the other phase-7 slices. Reusable
//! exam matrix templates and paper generation from a matrix
//! (feature 94, issue #166) live in `matrix`. Folders, tags
//! and colleague sharing for the bank and exams (feature 95,
//! issue #167) live in `organization`. Paper exam export
//! and encrypted offline packages (feature 100, issue
//! #172) live in `offline`. Post-exam item analysis
//! (feature 103, issue #175) lives in `item_analysis`.
//! Real-time proctoring with pause, reassign and
//! force-submit (feature 93, issue #165) lives in
//! `proctoring`. Secure exam-client sessions with
//! preflight, lock-down claims and integrity events
//! (feature 92, issue #164) live in `exam_client`.
pub mod exam_client;
pub mod handler;
pub mod item_analysis;
pub mod matrix;
pub mod offline;
pub mod organization;
pub mod proctoring;
