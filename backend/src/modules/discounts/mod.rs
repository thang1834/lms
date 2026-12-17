//! Discount codes and promotions (phase 8, issue #12,
//! feature 13, FR-DISC-01/02): code management, checkout
//! validation without consuming a use, and redemption under
//! a row lock live in `handler`.
pub mod handler;
