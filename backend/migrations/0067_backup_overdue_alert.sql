-- Proactive backup overdue alert (phase 9, issue #13,
-- FR-BACKUP-01/02): the explicit gap left by migration
-- 0066 ("no proactive alert when a backup is overdue").
-- The background notification scheduler now judges the
-- recorded backup evidence on every scan and, while the
-- computed status is warning or critical, alerts the
-- platform operators through the existing notification
-- delivery path (in-app inbox, per-category channel
-- preferences, external channels queued in the outbox,
-- `dedupe_key` idempotency, WebSocket push after commit).
--
-- Why this migration exists at all: backup metadata is
-- platform operations, not tenant data, and the only
-- accounts allowed to read it are center-less
-- `PLATFORM_ADMIN` operators (`backup:read` plus
-- `require_platform_permission`). The notification tables
-- of migration 0052 require a `center_id` on every row and
-- `PLATFORM_ADMIN` holds no `notifications:read`, so an
-- alert addressed to a platform operator could neither be
-- stored nor read. Delivering into a tenant center instead
-- would leak backup timing to tenant staff, so the
-- notification scope gains a platform variant:
-- `center_id IS NULL` rows belong to no center and are
-- only ever addressed to center-less platform accounts by
-- system triggers; tenant rows are unchanged.
--
-- `NULLS NOT DISTINCT` (PostgreSQL 15+, the project runs
-- 16/17) keeps the two uniqueness guards honest for the
-- platform scope: without it two platform rows with a null
-- center would never conflict, so the dedupe key could not
-- stop repeat alerts and a platform preference upsert
-- would insert a second row instead of updating.
--
-- The composite foreign keys keep working: a tenant row
-- still checks (template/notification, center) together,
-- while a platform row's null center skips the composite
-- check (MATCH SIMPLE), which is why the outbox also gains
-- a plain foreign key on `notification_id` — a queued
-- platform delivery must still reference a real
-- notification. Existing rows already satisfy it through
-- the composite key, so the constraint validates as-is.
--
-- RBAC: `notifications:read` is granted to the system
-- `PLATFORM_ADMIN` role only (center-less, like
-- `backup:read` in 0066) so operators can read their own
-- platform inbox and preferences. Send/template/outbox
-- inspection stays tenant-staff only; a platform operator
-- still cannot send notifications or see any center's
-- queue.
ALTER TABLE notifications
    ALTER COLUMN center_id DROP NOT NULL;
ALTER TABLE notification_preferences
    ALTER COLUMN center_id DROP NOT NULL;
ALTER TABLE notification_outbox
    ALTER COLUMN center_id DROP NOT NULL;

DROP INDEX notifications_dedupe_live_idx;
CREATE UNIQUE INDEX notifications_dedupe_live_idx
    ON notifications (center_id, recipient_user_id, dedupe_key)
    NULLS NOT DISTINCT
    WHERE dedupe_key IS NOT NULL AND deleted_at IS NULL;

DROP INDEX notification_preferences_user_category_live_idx;
CREATE UNIQUE INDEX notification_preferences_user_category_live_idx
    ON notification_preferences (center_id, user_id, category)
    NULLS NOT DISTINCT
    WHERE deleted_at IS NULL;

ALTER TABLE notification_outbox
    ADD CONSTRAINT notification_outbox_notification_id_fk
    FOREIGN KEY (notification_id) REFERENCES notifications (id);

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code = 'PLATFORM_ADMIN' AND r.center_id IS NULL
    AND p.code = 'notifications:read'
ON CONFLICT DO NOTHING;
