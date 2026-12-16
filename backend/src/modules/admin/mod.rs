//! System administration module (API specification, section 2.14):
//! user-account management behind Dynamic RBAC permissions, scoped to the
//! caller's center so one center's admin never sees another center's
//! accounts (out-of-scope ids answer `USER_NOT_FOUND`, like missing ones).
pub mod handler;
