//! Admissions chatbot (feature 69): a
//! per-center FAQ knowledge base plus an
//! internal conversation ledger. Visitor
//! messages are matched locally and
//! deterministically against the published
//! FAQs; the best match answers as the bot and
//! no match escalates to staff. No external AI
//! provider is called, no public widget is
//! exposed, nothing is sent outside the system
//! and no visitor name, phone number or email
//! is collected. CRM leads keep the contact
//! details and landing pages keep the public
//! forms; this module replaces neither.

pub mod handler;
pub mod repository;
pub mod service;
