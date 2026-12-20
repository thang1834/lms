//! Careers and alumni (phase 9, feature 46): staff
//! keep an alumni registry with contact consent,
//! publish employer job postings to learners, and
//! track applications through a hiring funnel.
//! Learners read published postings and apply for
//! themselves. This slice connects to no external
//! job board, sends nothing and stores no CV file.

pub mod handler;
pub mod repository;
pub mod service;
