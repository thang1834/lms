//! Campus and room master data (phase 2, issue #5): the physical
//! locations classes and sessions will reference. Every query is scoped
//! by the caller's `center_id` (ADR-0011), deletes are soft, and campus
//! creation enforces the service plan's `maxCampuses` limit.
pub mod handler;
