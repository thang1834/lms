-- Automatic business-event notification triggers (phase 9,
-- issue #13): attendance absence/late alerts, Q&A answers,
-- published grade/feedback, session incidents and urgent
-- class broadcasts now create notification-center rows in
-- the same transaction as the business write, queue the
-- external channels the recipient enabled (EMAIL/ZALO/SMS/
-- PUSH outbox, provider workers are still a later slice)
-- and push over the feature-98 WebSocket after commit.
--
-- `dedupe_key` is the idempotency guard: one live
-- notification per (center, recipient, dedupe_key), so a
-- retried request, a re-marked attendance sheet or a
-- re-published grade batch can never spam the same alert
-- twice. Manual sends keep a null dedupe_key and are
-- unaffected. A recipient who disabled every channel gets
-- no row at all (counted as skipped by the sender flow);
-- re-enabling a channel later does not resurrect the alert,
-- the REST surfaces (attendance alerts, gradebook, Q&A
-- inbox, incident list) stay the source of truth.
ALTER TABLE notifications
    ADD COLUMN dedupe_key TEXT
        CHECK (dedupe_key IS NULL
            OR char_length(dedupe_key) BETWEEN 1 AND 300);
CREATE UNIQUE INDEX notifications_dedupe_live_idx
    ON notifications (center_id, recipient_user_id, dedupe_key)
    WHERE dedupe_key IS NOT NULL AND deleted_at IS NULL;
