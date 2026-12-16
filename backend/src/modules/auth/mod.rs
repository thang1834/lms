//! Authentication and authorization module: login, refresh sessions with
//! per-device limits (mobile 1, tablet 1, pc 1), Dynamic RBAC checks and
//! audit logging. HTTP handlers stay thin; business rules live in service.
pub mod handler;
pub mod password;
pub mod rbac;
pub mod service;
pub mod token;
pub mod totp;
