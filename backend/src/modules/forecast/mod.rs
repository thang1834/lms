//! Operations forecast (phase 9, feature 66):
//! managers run a deterministic monthly forecast
//! (linear trend or moving average) over data the
//! center already holds -- new enrollments, active
//! students, collected tuition revenue and the
//! attendance rate -- and later compare forecast
//! months with the actual values. This slice calls
//! no AI provider and no external service, sends
//! no notification and writes nothing back into
//! the source tables.

pub mod handler;
pub mod repository;
pub mod service;
