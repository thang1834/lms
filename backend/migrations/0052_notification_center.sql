-- Notification center foundation (phase 9, issue #13,
-- features 7 and 35): centrally managed message templates,
-- a unified in-app inbox, per-user per-category channel
-- preferences and a delivery outbox for the external
-- channels (EMAIL/ZALO/SMS/PUSH).
--
-- This slice deliberately does NOT call any external
-- provider: sending renders the template (or takes an ad-hoc
-- title/body), writes one inbox row per recipient whose
-- in-app preference allows it, and queues one outbox row
-- per requested external channel the recipient has enabled.
-- A later phase-9 slice adds the provider workers that drain
-- the outbox (Zalo OA, SMTP, SMS, push) once the owner
-- provides credentials; until then rows stay QUEUED and
-- staff can inspect and re-queue them.
--
-- Categories: GENERAL/SCHEDULE/ATTENDANCE/LEARNING/BILLING/
-- SYSTEM. Preference defaults when no row exists: in-app,
-- email, Zalo and push on, SMS off (SMS costs money per
-- message, so it is opt-in). A notification row is always
-- the parent of its outbox rows; inbox_visible=false keeps
-- the delivery record without showing it in the inbox when
-- the recipient disabled the in-app channel but kept an
-- external one. Template variables use {{name}} placeholders
-- rendered server-side from a flat string map; unknown
-- placeholders are left untouched so a typo is visible
-- instead of silently blank.
--
-- Same tenant rules as the earlier slices (ADR-0011):
-- center_id on every row, composite foreign keys stop
-- cross-tenant template/notification references, and the six
-- ADR-0005 audit fields plus soft delete are present. The
-- template code is unique among live rows of one center.
-- Recipient/sender references are plain user ids validated
-- in the service, like certificates: users have no
-- (id, center_id) unique key because platform accounts have
-- a null center.
--
-- RBAC matrix section 3.8 stored as three permissions:
-- `notifications:read` for every tenant role (own inbox and
-- own preferences only), `notifications:send` for
-- SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR (whole
-- center) and TEACHER (only students of classes they teach
-- and parents linked to those students, enforced in the
-- handler), `notification-templates:manage` for
-- SUPER_ADMIN/ACADEMIC_MANAGER. Outbox inspection/requeue
-- reuses `notifications:send` narrowed to the three staff
-- roles. PLATFORM_ADMIN receives none of these.
CREATE TABLE notification_templates (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    code TEXT NOT NULL
        CHECK (code ~ '^[A-Z0-9][A-Z0-9_-]{2,49}$'),
    name TEXT NOT NULL
        CHECK (char_length(name) BETWEEN 2 AND 160),
    category TEXT NOT NULL DEFAULT 'GENERAL'
        CHECK (category IN (
            'GENERAL', 'SCHEDULE', 'ATTENDANCE',
            'LEARNING', 'BILLING', 'SYSTEM'
        )),
    title_template TEXT NOT NULL
        CHECK (char_length(title_template) BETWEEN 1 AND 200),
    body_template TEXT NOT NULL
        CHECK (char_length(body_template) BETWEEN 1 AND 4000),
    default_channels TEXT[] NOT NULL DEFAULT ARRAY['IN_APP']
        CHECK (cardinality(default_channels) BETWEEN 1 AND 5),
    is_active BOOLEAN NOT NULL DEFAULT true,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id)
);
CREATE UNIQUE INDEX notification_templates_center_code_live_idx
    ON notification_templates (center_id, code)
    WHERE deleted_at IS NULL;
CREATE INDEX notification_templates_center_active_idx
    ON notification_templates (center_id, is_active, created_at DESC)
    WHERE deleted_at IS NULL;

-- One delivered (or delivery-parent) notification for one
-- recipient. Title/body are the rendered snapshot at send
-- time; later template edits never rewrite history.
CREATE TABLE notifications (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    template_id UUID,
    recipient_user_id UUID NOT NULL REFERENCES users(id),
    sender_user_id UUID REFERENCES users(id),
    category TEXT NOT NULL DEFAULT 'GENERAL'
        CHECK (category IN (
            'GENERAL', 'SCHEDULE', 'ATTENDANCE',
            'LEARNING', 'BILLING', 'SYSTEM'
        )),
    title TEXT NOT NULL
        CHECK (char_length(title) BETWEEN 1 AND 200),
    body TEXT NOT NULL
        CHECK (char_length(body) BETWEEN 1 AND 4000),
    link_path TEXT
        CHECK (link_path IS NULL
            OR char_length(link_path) BETWEEN 1 AND 500),
    inbox_visible BOOLEAN NOT NULL DEFAULT true,
    read_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    FOREIGN KEY (template_id, center_id)
        REFERENCES notification_templates (id, center_id)
);
CREATE INDEX notifications_recipient_inbox_idx
    ON notifications (center_id, recipient_user_id, created_at DESC)
    WHERE deleted_at IS NULL AND inbox_visible;
CREATE INDEX notifications_recipient_unread_idx
    ON notifications (center_id, recipient_user_id)
    WHERE deleted_at IS NULL AND inbox_visible AND read_at IS NULL;

-- Per-user, per-category channel switches. No row means the
-- documented defaults apply.
CREATE TABLE notification_preferences (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    user_id UUID NOT NULL REFERENCES users(id),
    category TEXT NOT NULL
        CHECK (category IN (
            'GENERAL', 'SCHEDULE', 'ATTENDANCE',
            'LEARNING', 'BILLING', 'SYSTEM'
        )),
    in_app_enabled BOOLEAN NOT NULL DEFAULT true,
    email_enabled BOOLEAN NOT NULL DEFAULT true,
    zalo_enabled BOOLEAN NOT NULL DEFAULT true,
    sms_enabled BOOLEAN NOT NULL DEFAULT false,
    push_enabled BOOLEAN NOT NULL DEFAULT true,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id)
);
CREATE UNIQUE INDEX notification_preferences_user_category_live_idx
    ON notification_preferences (center_id, user_id, category)
    WHERE deleted_at IS NULL;

-- One queued external delivery. Provider workers (later
-- slice) claim QUEUED rows, send, and stamp SENT/FAILED
-- with the provider message id; this slice only queues,
-- lists and re-queues.
CREATE TABLE notification_outbox (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    notification_id UUID NOT NULL,
    recipient_user_id UUID NOT NULL REFERENCES users(id),
    channel TEXT NOT NULL
        CHECK (channel IN ('EMAIL', 'ZALO', 'SMS', 'PUSH')),
    status TEXT NOT NULL DEFAULT 'QUEUED'
        CHECK (status IN ('QUEUED', 'SENDING', 'SENT', 'FAILED')),
    attempts INTEGER NOT NULL DEFAULT 0
        CHECK (attempts >= 0),
    last_error TEXT
        CHECK (last_error IS NULL
            OR char_length(last_error) BETWEEN 1 AND 1000),
    provider_message_id TEXT
        CHECK (provider_message_id IS NULL
            OR char_length(provider_message_id) BETWEEN 1 AND 200),
    sent_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    FOREIGN KEY (notification_id, center_id)
        REFERENCES notifications (id, center_id)
);
CREATE INDEX notification_outbox_queue_idx
    ON notification_outbox (center_id, status, created_at)
    WHERE deleted_at IS NULL;
CREATE INDEX notification_outbox_notification_idx
    ON notification_outbox (center_id, notification_id)
    WHERE deleted_at IS NULL;

INSERT INTO permissions (code, description) VALUES
    ('notifications:read', 'Read own notification inbox and preferences'),
    ('notifications:send', 'Send notifications and inspect the delivery outbox'),
    ('notification-templates:manage', 'Manage notification message templates')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN (
        'SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR',
        'TEACHER', 'TA', 'EXAMINER', 'STUDENT', 'PARENT'
    )
    AND p.code = 'notifications:read'
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN (
        'SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR',
        'TEACHER'
    )
    AND p.code = 'notifications:send'
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN ('SUPER_ADMIN', 'ACADEMIC_MANAGER')
    AND p.code = 'notification-templates:manage'
ON CONFLICT DO NOTHING;
