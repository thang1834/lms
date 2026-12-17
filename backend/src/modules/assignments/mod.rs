//! Class assignments, student submissions, grading and the
//! weighted gradebook (phase 4, issue #8): a teacher assigns work
//! to a class with a gradebook weight coefficient, enrolled
//! students submit text and/or a link, staff grade with a score
//! and feedback, and scores reach students only after the grades
//! are published. One live rubric per assignment adds criteria
//! summing to the assignment scale and per-criterion grading whose
//! total lands in the same submission score; a parent reads the
//! rubric, the published breakdown and the gradebook rows of a
//! linked child. Course gradebook component
//! weights (attendance/homework/midterm/final project) follow a
//! teacher-proposes/manager-reviews flow. The code editor and
//! file uploads are later slices. Voice-note feedback
//! (FR-AI-GRD-02, `voice_feedback`) attaches a grader's
//! 30-second to 2-minute browser recording to a submission;
//! the student and a linked parent listen after grades are
//! published, and the bytes go through the storage adapter
//! until the owner picks the production object store. The
//! grading assistant (FR-AI-GRD-01, `grading_suggestions`)
//! drafts feedback and a suggested score through the
//! provider adapter in `crate::grading_assistant` -- a
//! deterministic local analyser until the owner picks a real
//! AI provider, its cost ceiling and the data rules -- and a
//! grader approves, edits or rejects the draft before the
//! student ever sees it; nothing is sent automatically.
//! Every query is scoped by the caller's `center_id` (ADR-0011);
//! TEACHER/TA only reach classes they teach or assist, STUDENT only
//! classes they are actively enrolled in and only their own
//! submission and published scores.
pub mod grading_suggestions;
pub mod handler;
pub mod voice_feedback;
