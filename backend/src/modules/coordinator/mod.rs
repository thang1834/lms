//! Class operations for the coordinator (phase 5, issue #9): the
//! today shift board with the teacher check-in watchdog
//! (FR-COORD-SHIFT-01/02) is the first slice. The board is a
//! computed read model over sessions, teacher timesheets and
//! student attendance, scoped by the caller's `center_id`
//! (ADR-0011); broadcast, care logs, transfers/incidents and
//! makeup scheduling are later slices of the same issue.
pub mod handler;
