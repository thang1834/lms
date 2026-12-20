//! Consultation and trial-lesson appointments
//! (phase 5, feature 74): admissions staff schedule
//! consultations and trial lessons, optionally linked
//! to a CRM lead and a campus, assigned to one staff
//! member who may not hold two overlapping open
//! appointments, and record confirmation, completion
//! with an outcome, no-show or cancellation. This
//! slice schedules and records only; it sends no
//! reminder and enrolls nobody by itself.

pub mod handler;
pub mod repository;
pub mod service;
