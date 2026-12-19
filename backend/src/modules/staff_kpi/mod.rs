//! Staff attendance and KPI (phase 8, feature 55):
//! office-shift work records for every staff role plus
//! monthly KPI targets with manager evaluation. Teaching
//! timesheets and the payroll KPI bonus stay in their
//! own modules and are only read by the monthly summary.
//! See `handler` for the lifecycle and boundary.
pub mod handler;
