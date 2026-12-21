//! Campus map and directions (feature 76):
//! per-center map points layered on the
//! existing campuses and rooms, routes between
//! points with step-by-step directions text, a
//! deterministic directions lookup and an
//! external reference link builder. No paid
//! map API is called and nobody is tracked.

pub mod handler;
pub mod repository;
pub mod service;
