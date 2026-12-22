//! Document OCR registry (feature 75):
//! per-center scanned identity and credential
//! documents with OCR runs (queued / processing
//! / completed / failed / reviewed) and the
//! extracted fields awaiting staff review
//! (pending / approved / corrected / rejected).
//! Only the file reference and its SHA-256 hash
//! are stored, never the file itself. The
//! registry runs no OCR engine, stores no file
//! and sends no data outside the center: the
//! engine is a manually stated label and staff
//! record each extracted field and decision.
//! Sensitive values are masked in list reads;
//! the document library and legal signing keep
//! their own modules.

pub mod handler;
pub mod repository;
pub mod service;
