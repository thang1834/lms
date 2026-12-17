//! Course store checkout and `VietQR` payment (phase 8,
//! issue #12, FR-CRS-01..04, FR-DISC-02): free one-click
//! enrollment, paid checkout with an optional discount
//! code and a dynamic `VietQR` `Napas247` payload, order and
//! course-enrollment reads, and the Casso payment webhook
//! that activates access exactly once live in `handler`.
pub mod handler;
