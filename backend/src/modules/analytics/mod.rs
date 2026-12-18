//! Operations analytics (phase 9, issue #13, FR-ANALYTICS-01):
//! the executive KPI summary is a computed read model over
//! enrollments, classes, sessions, student attendance, paid
//! orders and the churn intervention queue, scoped by the
//! caller's `center_id` (ADR-0011). Nothing is stored and no
//! aggregate table exists: every number reconciles with the
//! source rows of the caller's center at read time.
pub mod handler;
