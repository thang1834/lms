//! Course video lessons with anti-skip watch progress (phase 4,
//! issue #8): academic managers publish ordered video lessons for
//! a course, students watch them in sequence and the player sends
//! heartbeats; the server credits at most the real elapsed time
//! between heartbeats, so seeking past the watched frontier is
//! clamped and flagged, and reaching 95% of the declared duration
//! completes the lesson and unlocks the next one. This is a
//! deterrent, not DRM: the video URL is a plain link and a
//! determined client can fake heartbeats over real time.
//! Every query is scoped by the caller's `center_id` (ADR-0011);
//! TEACHER/TA only reach courses they teach or assist a class of,
//! STUDENT only published courses they are actively enrolled in
//! through a class, PARENT only the linked child's progress.
pub mod handler;
