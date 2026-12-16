//! Student attendance and session feedback (phase 3, issue #7):
//! marking the attendance sheet of one class session in bulk and
//! the one-rating-per-student session feedback. Teacher/TA
//! timesheet check-in, QR self check-in and absence alerts are
//! later slices of the same issue. Every query is scoped by the
//! caller's `center_id` (ADR-0011); TEACHER/TA only reach sessions
//! of classes they teach or assist, STUDENT only sessions of
//! classes they are actively enrolled in.
pub mod handler;
