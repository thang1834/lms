//! Performance and load-testing registry
//! (feature 82): per-center load test scenarios
//! with performance budgets, recorded run
//! results and a deterministic regression
//! comparison against the scenario baseline
//! run. The registry never generates load and
//! calls no external service; runs are results
//! staff or CI recorded after running a load
//! tool elsewhere (local, CI or staging).

pub mod handler;
pub mod repository;
pub mod service;
