//! Device activation and minimum app version enforcement
//! (phase 9, feature 101, issue #173): desktop/mobile
//! installs register against the signed-in account, owners
//! revoke unknown devices, and `SUPER_ADMIN` manages the
//! center device list plus the per-platform minimum-version
//! policy with forced update for security patches. See
//! `handler`.
pub mod handler;
