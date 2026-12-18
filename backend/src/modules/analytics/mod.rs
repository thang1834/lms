//! Operations analytics (phase 9, issue #13, FR-ANALYTICS-01/02/03):
//! the executive KPI summary, the churn risk radar and the
//! teacher performance matrix are computed read models over enrollments, classes, sessions,
//! student attendance, session feedback, teacher check-ins,
//! assignment grading, capstone results, paid orders and the
//! churn intervention queue, scoped by the caller's `center_id`
//! (ADR-0011). Nothing is stored and no aggregate table exists:
//! every number reconciles with the source rows of the caller's
//! center at read time.
pub mod handler;
