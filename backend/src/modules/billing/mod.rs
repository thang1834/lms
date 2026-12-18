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
/// Tuition invoices, installment debt and payment receipts
/// (phase 8, features 33/34, migration 0069): server-side
/// installment split, manual collection receipts and the
/// debt summary live in `invoices`.
pub mod invoices;
pub mod practice_packs;
/// Tuition refunds for paid course orders (phase 8,
/// ADR-0012, migration 0068): two-person approval,
/// pro-rated amounts and the per-center fee live in
/// `refunds`.
pub mod refunds;
