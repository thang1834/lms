//! Class operations for the coordinator (phase 5, issue #9): the
//! today shift board with the teacher check-in watchdog
//! (FR-COORD-SHIFT-01/02) is the first slice. The board is a
//! computed read model over sessions, teacher timesheets and
//! student attendance, scoped by the caller's `center_id`
//! (ADR-0011). The one-click urgent class broadcast
//! (FR-COORD-SHIFT-03) snapshots its recipients (active students,
//! linked parents, effective teacher/assistant) into an in-app
//! inbox. The student care slice (FR-COORD-CARE-01/02) adds the
//! computed churn intervention queue and append-only care logs.
//! The transfer slice (FR-COORD-TRANS-01) adds class transfer and
//! deferral requests with two-level approval; incidents and
//! makeup scheduling are later slices of the same issue.
pub mod handler;
