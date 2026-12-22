//! Operations assistant suggestion ledger
//! (feature 51): per-center deterministic
//! rules over data the center already holds
//! (class fill rate, sessions without a
//! teacher, overdue internal tasks, stale
//! CRM leads, overdue tuition invoices), the
//! suggestions those rules or staff raise,
//! and the generation runs that evaluated
//! the rules. A suggestion moves pending ->
//! approved -> applied, or pending/approved
//! -> rejected with a reason; "applied" is
//! only the approver's record that the change
//! was made by hand in the owning module.
//! The ledger calls no external AI provider,
//! sends no message and applies no business
//! change by itself. Forecasting (66),
//! automatic scheduling (64), teacher
//! matching (65), observability (83),
//! internal tasks and SLA (54) and the AI
//! tutor (62) keep their own modules; this
//! is the proposal and approval layer above
//! them.

pub mod handler;
pub mod repository;
pub mod service;
