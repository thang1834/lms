//! Speaking grading / AI review registry
//! (feature 63): per-center speaking rubrics
//! with criteria and maximum scores, and
//! grading sessions with an optional student
//! and class reference, a recording reference
//! plus SHA-256 hash (never the recording
//! itself), one staff-recorded score and
//! comment per criterion, and a draft /
//! submitted / reviewed / returned / cancelled
//! lifecycle. The registry performs no speech
//! recognition, calls no external AI provider
//! and asserts no automatic score.

pub mod handler;
pub mod repository;
pub mod service;
