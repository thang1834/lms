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
//! deferral requests with two-level approval. The makeup slice
//! (FR-MAKEUP-01/02/03) adds the absent-student needs queue with
//! parallel-class suggestions, parallel-class and one-on-one
//! makeup scheduling with conflict checks, and outcome
//! confirmation that syncs the original attendance to `made_up`.
//! The incident slice (FR-COORD-INCIDENT-01) adds the session
//! incident log with category/severity, the immediate action taken,
//! coordinator handling through `open`/`in_progress`/`resolved`/`closed`,
//! and the summary counts for the board/technical report. The
//! parent digest slice (FR-COORD-DIGEST-01/02, FR-COORD-MAT-01)
//! adds template-based session digests drafted per session/class
//! and published to the in-app inbox of linked parents, the
//! computed-on-read student progress report, and the welcome-kit
//! materials tracker (prepare/deliver/return, not-received list).
//! Internal tasks & SLA (feature 54) adds staff work items
//! with an assignee, priority-derived SLA deadlines, a
//! lifecycle the assignee drives, and overdue/late counts.
//! The operations assistant (feature 51) only counts
//! overdue tasks among its deterministic findings; the
//! tasks themselves stay here.
//! CRM admissions leads & funnel (feature 32) adds
//! prospective-learner leads with a source, assignee,
//! interest, follow-up tracking and conversion counts.
//! Satisfaction surveys & NPS (feature 45, FR-EVAL-02)
//! adds draft/open/closed surveys scoped to a course or
//! class, one anonymous NPS + star response per student
//! or parent, and the aggregated NPS summary. The student
//! profile 360 (feature 39) adds the computed per-student
//! read model (enrollments, attendance, assignments,
//! tuition, care, certificates, guardians) plus staff
//! annotations.
pub mod crm_leads;
pub mod handler;
pub mod internal_tasks;
pub mod student_profile;
pub mod surveys;
