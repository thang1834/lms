//! LMS Center Platform backend library.
//!
//! Domain modules live here so integration tests and the binary share the
//! same code. The binary in `main.rs` only wires configuration, routing and
//! the HTTP server.

pub mod config;
pub mod modules;
