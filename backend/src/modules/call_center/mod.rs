//! Call center and consultation recording
//! registry (feature 73): per-center inbound and
//! outbound consultation call logs with a
//! logged / `follow_up` / closed lifecycle, a
//! callback time, and recording references with
//! a SHA-256 hash and a retention date. The full
//! phone number is never stored -- only its
//! last four digits and a hash -- and only the
//! recording reference and hash are registered,
//! never a recording file. The registry connects
//! to no telephone exchange, places no call,
//! sends no message and records no audio; CRM
//! leads and consultation appointments keep
//! their own modules and a call log only links
//! to them.

pub mod handler;
pub mod repository;
pub mod service;
