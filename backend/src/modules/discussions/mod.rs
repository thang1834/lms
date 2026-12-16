//! Class Q&A / discussions (phase 4, issue #8): students and staff
//! ask questions in a class, anyone in scope answers, and the
//! question author (or a moderator) accepts one answer as the
//! resolution. Video lessons, the code editor and file uploads are
//! later slices of the same issue.
//! Every query is scoped by the caller's `center_id` (ADR-0011);
//! TEACHER/TA only reach classes they teach or assist, STUDENT only
//! classes they are actively enrolled in. A TA may answer in the
//! assisted class but never moderates or accepts answers for
//! others: TA verify-answer is still an open owner question in the
//! RBAC matrix (section 7).
pub mod handler;
