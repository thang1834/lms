//! Business rule configuration registry (phase 1,
//! feature 53): one center-scoped named rule per row,
//! grouped by category with a typed value. See `rules`
//! for the categories, the value validation and the
//! boundary (registry only -- other modules do not yet
//! read these rules to change their behaviour).
pub mod rules;
