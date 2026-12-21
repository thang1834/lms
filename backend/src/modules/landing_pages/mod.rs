//! Landing pages and self-built forms (phase 9,
//! feature 70): each center builds its own landing
//! pages with a self-defined form, publishes a page
//! under an immutable slug, and collects public
//! submissions that staff work through a small lead
//! funnel. This slice renders no public web page by
//! itself, sends nothing and creates no lead,
//! student or account from a submission.

pub mod handler;
pub mod repository;
pub mod service;
