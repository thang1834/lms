//! Generic approval workflow (phase 1, feature 52): one
//! center-scoped request/decision record any module's
//! staff action can be put through. See `requests` for
//! the request types, the single-step decision rules
//! and the boundary (recording and deciding only --
//! approving never executes the underlying action).
pub mod requests;
