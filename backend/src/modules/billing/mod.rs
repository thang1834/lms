//! Course store checkout and `VietQR` payment (phase 8,
//! issue #12, FR-CRS-01..04, FR-DISC-02): free one-click
//! enrollment, paid checkout with an optional discount
//! code and a dynamic `VietQR` `Napas247` payload, order and
//! course-enrollment reads, and the Casso payment webhook
//! that activates access exactly once live in `handler`.
//! Paid practice-exam packs by attempt credits / validity
//! period (feature 99, issue #171) live in `practice_packs`
//! and reuse the same checkout and webhook flow.
pub mod handler;
pub mod practice_packs;
