-- Notification channel configuration,
-- routing and internal test registry
-- (feature 35): per-center channel
-- configurations for Zalo OA, SMS and email,
-- routing rules that map a notification
-- category to a configured channel in
-- priority order, and internal dry-run test
-- records evaluated against the existing
-- notification outbox.
--
-- Boundary: this slice is the in-center
-- configuration and routing ledger only. It
-- calls no Zalo, SMS or email provider,
-- sends nothing externally and asserts no
-- provider. Only a configuration *reference*
-- is stored -- the name of an environment
-- variable or vault key, enforced by the
-- uppercase pattern below -- never a token,
-- password, secret or credential value. The
-- notification center keeps owning templates,
-- the inbox, per-user channel preferences,
-- the outbox queue, business triggers, the
-- scheduler and realtime push (migrations
-- 0052/0064); this registry only decides
-- which configured channel a queued external
-- delivery would route to and records
-- internal test evaluations of that decision.
-- A test run never changes an outbox row and
-- never consumes quota: it checks channel
-- readiness, an enabled route, quiet hours
-- and the configured daily/per-minute limits
-- against today's queued outbox volume.
-- Audit rows carry kinds, categories,
-- statuses and counts only -- never sender
-- labels, configuration references, recipient
-- data or message content.
--
-- Assumptions pending the owner's word: the
-- three channel kinds, the draft / ready /
-- disabled lifecycle, the reference-name
-- pattern, quiet hours evaluated in
-- Asia/Ho_Chi_Minh, routing by notification
-- category with priority, the limit model
-- and the roles below.
--
-- RBAC: `notification_channels:read` goes to
-- SUPER_ADMIN, ACADEMIC_MANAGER and
-- CLASS_COORDINATOR; `notification_channels:manage`
-- goes to SUPER_ADMIN and ACADEMIC_MANAGER.
-- Handlers also require a matrix role plus a
-- center scope, so a custom role holding a
-- permission alone reaches nothing.
-- PLATFORM_ADMIN receives neither: channel
-- configuration is tenant data.
CREATE TABLE notification_channel_configs (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    code TEXT NOT NULL
        CHECK (code ~ '^[a-z0-9][a-z0-9_-]{1,79}$'),
    display_name TEXT NOT NULL
        CHECK (char_length(display_name) BETWEEN 2 AND 160),
    channel_kind TEXT NOT NULL
        CHECK (channel_kind IN ('zalo_oa', 'sms', 'email')),
    status TEXT NOT NULL DEFAULT 'draft'
        CHECK (status IN ('draft', 'ready', 'disabled')),
    sender_label TEXT
        CHECK (sender_label IS NULL
            OR char_length(sender_label) BETWEEN 1 AND 160),
    config_reference TEXT
        CHECK (config_reference IS NULL
            OR config_reference ~ '^[A-Z][A-Z0-9_]{2,79}$'),
    quiet_hours_start TEXT
        CHECK (quiet_hours_start IS NULL
            OR quiet_hours_start
                ~ '^([01][0-9]|2[0-3]):[0-5][0-9]$'),
    quiet_hours_end TEXT
        CHECK (quiet_hours_end IS NULL
            OR quiet_hours_end
                ~ '^([01][0-9]|2[0-3]):[0-5][0-9]$'),
    daily_message_limit INTEGER
        CHECK (daily_message_limit IS NULL
            OR daily_message_limit BETWEEN 1 AND 1000000),
    per_minute_limit INTEGER
        CHECK (per_minute_limit IS NULL
            OR per_minute_limit BETWEEN 1 AND 100000),
    description TEXT
        CHECK (description IS NULL
            OR char_length(description) BETWEEN 1 AND 500),
    last_tested_at TIMESTAMPTZ,
    last_test_outcome TEXT
        CHECK (last_test_outcome IS NULL
            OR last_test_outcome IN ('passed', 'blocked')),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    UNIQUE (id, center_id, channel_kind),
    CHECK ((quiet_hours_start IS NULL)
        = (quiet_hours_end IS NULL)),
    CHECK (quiet_hours_start IS NULL
        OR quiet_hours_start <> quiet_hours_end),
    CHECK (per_minute_limit IS NULL
        OR daily_message_limit IS NULL
        OR per_minute_limit <= daily_message_limit),
    CHECK ((last_tested_at IS NULL)
        = (last_test_outcome IS NULL)),
    CHECK (status <> 'ready'
        OR (sender_label IS NOT NULL
            AND config_reference IS NOT NULL))
);
CREATE UNIQUE INDEX notification_channels_center_code_live_idx
    ON notification_channel_configs (center_id, code)
    WHERE deleted_at IS NULL;
CREATE INDEX notification_channels_center_kind_status_idx
    ON notification_channel_configs
        (center_id, channel_kind, status)
    WHERE deleted_at IS NULL;

-- One routing rule: notifications of one
-- category may route to this configured
-- channel; lower priority wins when several
-- enabled rules compete for one category and
-- channel kind. The channel kind is
-- denormalized and bound to the configuration
-- by the composite foreign key, so a rule can
-- never disagree with its channel.
CREATE TABLE notification_channel_routes (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    channel_config_id UUID NOT NULL,
    channel_kind TEXT NOT NULL
        CHECK (channel_kind IN ('zalo_oa', 'sms', 'email')),
    category TEXT NOT NULL DEFAULT 'GENERAL'
        CHECK (category IN (
            'GENERAL', 'SCHEDULE', 'ATTENDANCE',
            'LEARNING', 'BILLING', 'SYSTEM'
        )),
    priority INTEGER NOT NULL DEFAULT 100
        CHECK (priority BETWEEN 1 AND 1000),
    is_enabled BOOLEAN NOT NULL DEFAULT true,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    FOREIGN KEY (channel_config_id, center_id, channel_kind)
        REFERENCES notification_channel_configs
            (id, center_id, channel_kind)
);
CREATE UNIQUE INDEX notification_routes_category_config_live_idx
    ON notification_channel_routes
        (center_id, category, channel_config_id)
    WHERE deleted_at IS NULL;
CREATE UNIQUE INDEX notification_routes_category_priority_live_idx
    ON notification_channel_routes
        (center_id, category, channel_kind, priority)
    WHERE deleted_at IS NULL;
CREATE INDEX notification_routes_center_category_idx
    ON notification_channel_routes
        (center_id, category, channel_kind, priority)
    WHERE deleted_at IS NULL;

-- One internal dry-run evaluation. It stores
-- the decision and its reason codes only:
-- no recipient, no message content and no
-- provider response, because nothing is sent.
CREATE TABLE notification_channel_test_runs (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    channel_config_id UUID NOT NULL,
    channel_kind TEXT NOT NULL
        CHECK (channel_kind IN ('zalo_oa', 'sms', 'email')),
    outbox_id UUID,
    category TEXT NOT NULL
        CHECK (category IN (
            'GENERAL', 'SCHEDULE', 'ATTENDANCE',
            'LEARNING', 'BILLING', 'SYSTEM'
        )),
    outcome TEXT NOT NULL
        CHECK (outcome IN ('passed', 'blocked')),
    reason_codes TEXT[] NOT NULL DEFAULT ARRAY[]::TEXT[]
        CHECK (cardinality(reason_codes) <= 10),
    quiet_hours_active BOOLEAN NOT NULL DEFAULT false,
    daily_outbox_count INTEGER NOT NULL DEFAULT 0
        CHECK (daily_outbox_count >= 0),
    per_minute_outbox_count INTEGER NOT NULL DEFAULT 0
        CHECK (per_minute_outbox_count >= 0),
    evaluated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    CHECK ((outcome = 'passed')
        = (cardinality(reason_codes) = 0)),
    FOREIGN KEY (channel_config_id, center_id, channel_kind)
        REFERENCES notification_channel_configs
            (id, center_id, channel_kind),
    FOREIGN KEY (outbox_id, center_id)
        REFERENCES notification_outbox (id, center_id)
);
CREATE INDEX notification_test_runs_center_outcome_idx
    ON notification_channel_test_runs
        (center_id, outcome, evaluated_at DESC)
    WHERE deleted_at IS NULL;
CREATE INDEX notification_test_runs_channel_idx
    ON notification_channel_test_runs
        (center_id, channel_config_id, evaluated_at DESC)
    WHERE deleted_at IS NULL;

INSERT INTO permissions (code, description) VALUES
    ('notification_channels:read',
     'Read notification channel configurations, routes, test runs and summary'),
    ('notification_channels:manage',
     'Manage notification channel configurations and routes, activate, disable and run internal channel tests')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r
JOIN permissions p ON p.code = 'notification_channels:read'
WHERE r.code IN (
    'SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR')
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r
JOIN permissions p ON p.code = 'notification_channels:manage'
WHERE r.code IN ('SUPER_ADMIN', 'ACADEMIC_MANAGER')
ON CONFLICT DO NOTHING;
