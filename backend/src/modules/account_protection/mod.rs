//! Account sharing protection and watermark
//! (feature 67): per-center device and
//! concurrent-session caps, anomaly case
//! registry, enforcement action registry and
//! watermark configuration, layered on the
//! existing per-device sessions. Nothing here
//! locks an account or revokes a real session.

pub mod handler;
pub mod repository;
pub mod service;
