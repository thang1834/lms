//! Class assignments, student submissions, grading and the minimal
//! gradebook (phase 4, issue #8): a teacher assigns work to a class,
//! enrolled students submit text and/or a link, staff grade with a
//! score and feedback, and scores reach students only after the
//! grades are published. Video lessons, Q&A, the code editor and
//! file uploads are later slices of the same issue.
//! Every query is scoped by the caller's `center_id` (ADR-0011);
//! TEACHER/TA only reach classes they teach or assist, STUDENT only
//! classes they are actively enrolled in and only their own
//! submission and published scores.
pub mod handler;
