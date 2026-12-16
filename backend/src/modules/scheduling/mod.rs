//! Classes, class sessions and enrollments (phase 3, issue #6):
//! opening classes from published courses, weekly session
//! generation, the room / teacher conflict guard, and enrolling
//! students under a per-class seat-capacity lock. Every query is
//! scoped by the caller's `center_id` (ADR-0011); TEACHER reads only
//! classes they teach or assist until assignment/own/child scope
//! exists for TA/EXAMINER/STUDENT/PARENT.
pub mod handler;
