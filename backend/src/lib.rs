//! LMS Center Platform backend library.
//!
//! Domain modules live here so integration tests and the binary share the
//! same code. The binary in `main.rs` only wires configuration, the
//! database pool, routing and the HTTP server.

pub mod app;
pub mod bootstrap;
pub mod config;
pub mod db;
pub mod grading_assistant;
pub mod http;
pub mod modules;
pub mod openapi;
pub mod shutdown;
pub mod storage;
