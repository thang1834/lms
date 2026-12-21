//! Student care services (phase 9, feature 77):
//! three per-center registers for daily care
//! operations -- school-bus routes with a
//! passenger roster and boarding/alighting
//! outcomes, boarding (meal and nap) records per
//! student per day, and medical records followed
//! until resolved or referred. This slice is the
//! registers only: it tracks no vehicle, plans no
//! route on a map, charges no fee, sends no
//! notification, stores no medical file and makes
//! no medical decision.

pub mod handler;
pub mod repository;
pub mod service;
