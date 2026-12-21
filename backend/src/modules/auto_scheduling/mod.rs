//! Automatic schedule planning (feature 64):
//! a deterministic in-center solver. Managers
//! state a week plan (working days, day window,
//! slot grid, objective weights) and its demands
//! (class, teacher, sessions, duration, group
//! size, soft preferences); solving places
//! sessions greedily against the center's active
//! rooms and declared teacher unavailability,
//! stores placements with their cost, lists
//! unplaced sessions as conflicts and scores the
//! plan. Applying an approved plan only stamps
//! the registry -- it never writes real
//! `class_sessions`, because which existing
//! sessions a plan may replace is still an owner
//! decision. Audit rows carry statuses, weights
//! and counts only.

pub mod handler;
pub mod repository;
pub mod service;
