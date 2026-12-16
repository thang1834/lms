//! Student attendance, session feedback and teacher/TA timesheet
//! check-in (phase 3, issue #7): marking the attendance sheet of
//! one class session in bulk, the one-rating-per-student session
//! feedback, teacher/TA check-in/check-out with server-derived
//! on-time/late status and actual taught minutes, and student QR
//! self check-in with short-lived rotating codes, parent
//! linked-child attendance read and the computed absence/late
//! alert list (in-app only; no email/Zalo channel exists yet).
//! Every query is scoped by the caller's `center_id` (ADR-0011);
//! TEACHER/TA only reach sessions of classes they teach or assist,
//! STUDENT only sessions of classes they are actively enrolled in,
//! and PARENT only students actively linked to them.
pub mod handler;
