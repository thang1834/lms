//! Bulk printing (phase 9, feature 72): staff
//! assemble one print batch per document type
//! with one item per recipient, shared paper
//! settings and a tracked queue lifecycle, and
//! record each item outcome while the batch
//! prints. This slice is the ledger and queue
//! only: it renders no document, stores no file,
//! talks to no printer or print service and sends
//! no notification.

pub mod handler;
pub mod repository;
pub mod service;
