//! Teacher portal (phase 6, issue #10): the live class cockpit
//! (FR-COCKPIT-01) and the two-minute mini poll (FR-COCKPIT-02)
//! are the first slice, and the substitute teacher marketplace
//! (FR-SUB-02, `substitute`) is the second: post a request for
//! one's own future session, a peer claims it, a manager
//! approves and the session changes teacher for that session
//! only. The cockpit is a computed read model over
//! sessions, teacher timesheets and student attendance; the
//! one-click start writes the existing teacher check-in
//! idempotently and returns the room/meeting link, and the mini
//! poll stores one question with 2-6 options per session that
//! enrolled students vote in (changeable while open, results
//! hidden from a student until they vote or the poll closes).
//! Results refresh by client polling in this slice: the
//! WebSocket hub and the digital whiteboard (FR-COCKPIT-03,
//! deferred) join later, as does automatic Zoom/Meet link
//! creation, so the meeting link is pasted once at start and
//! stored on the session.
pub mod handler;
pub mod substitute;
