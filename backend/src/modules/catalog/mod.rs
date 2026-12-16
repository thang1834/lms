//! Subject and course master data (phase 2, issue #5): the academic
//! catalog classes and enrollments will reference. Every query is
//! scoped by the caller's `center_id` (ADR-0011), deletes are soft,
//! and non-staff roles only see active subjects and published courses
//! (RBAC matrix section 3.2).
pub mod handler;
