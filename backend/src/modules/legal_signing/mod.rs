//! Legal document signing registry
//! (feature 78): per-center legal documents
//! with signing parties in sequential order, a
//! draft / `pending_signature` / signed /
//! rejected / expired / cancelled lifecycle, a
//! signing deadline and a file reference plus
//! SHA-256 hash (never the file itself). The
//! registry calls no external
//! digital-signature provider, sends no
//! notification and asserts no legal validity;
//! training contracts and issued certificates
//! keep their own modules.

pub mod handler;
pub mod repository;
pub mod service;
