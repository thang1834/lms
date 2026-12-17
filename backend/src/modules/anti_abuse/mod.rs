//! CAPTCHA and exam-entry OTP anti-abuse controls
//! (phase 9, feature 102, issue #174): risk-triggered
//! CAPTCHA for registration/abnormal sign-in through a
//! provider adapter that fails open, and an OTP step before
//! an important exam. See `handler`.
pub mod handler;
