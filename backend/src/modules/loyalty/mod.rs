//! Referral and loyalty points (feature 68):
//! per-center program settings, referral codes,
//! a pending/qualified/rewarded referral
//! lifecycle that awards points to both members,
//! a points ledger with per-member balances, and
//! a redemption registry. Points are never
//! applied to a real invoice by this slice: an
//! approved redemption only records the VND value
//! under the settings at approval time. Member
//! names, codes and notes never reach audit rows.

pub mod handler;
pub mod repository;
pub mod service;
