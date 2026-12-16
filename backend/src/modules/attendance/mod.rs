//! Student attendance, session feedback and teacher/TA timesheet
//! check-in (phase 3, issue #7): marking the attendance sheet of
//! one class session in bulk, the one-rating-per-student session
//! feedback, and teacher/TA check-in/check-out with server-derived
//! on-time/late status and actual taught minutes. QR self check-in
//! and absence/late alerts are later slices of the same issue.
//! Every query is scoped by the caller's `center_id` (ADR-0011);
//! TEACHER/TA only reach sessions of classes they teach or assist,
//! STUDENT only sessions of classes they are actively enrolled in.
pub mod handler;
