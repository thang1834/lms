//! Platform administration module (feature 91, issue #77): service
//! plans and tenant lifecycle for the platform operator, kept apart
//! from in-center administration. Callers pass
//! `rbac::require_platform_permission`, so a center admin never reaches
//! these handlers and a platform admin gains no tenant business data.
pub mod handler;
