//! Classes and class sessions (phase 3, issue #6): opening classes
//! from published courses, weekly session generation, and the room /
//! teacher conflict guard. Every query is scoped by the caller's
//! `center_id` (ADR-0011); TEACHER reads only classes they teach until
//! enrollment scope exists for TA/EXAMINER/STUDENT/PARENT.
pub mod handler;
