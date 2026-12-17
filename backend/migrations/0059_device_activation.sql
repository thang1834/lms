-- Device activation and minimum app version enforcement
-- (phase 9, feature 101, issue #173): every desktop/mobile
-- install registers itself against the signed-in account
-- (a stable client-generated device id, stored only as its
-- SHA-256 hash), the account owner lists and revokes their
-- devices, and SUPER_ADMIN manages the center device list
-- plus the per-platform minimum-version policy. A forced
-- policy (security patch) makes an older client answer
-- 426 APP_VERSION_TOO_OLD at registration/version check.
--
-- Safe defaults: no policy row exists until an admin sets
-- one, and a policy without a minimum version never blocks
-- anyone, so shipping this slice cannot lock out existing
-- users. Web login is untouched: registration is a separate
-- authenticated call the native apps make after sign-in,
-- and `web` is not a registrable platform.
--
-- Same tenant rules as the earlier slices (ADR-0011):
-- center_id on every business row, the six ADR-0005 audit
-- fields plus soft delete. The user reference is a plain
-- user id validated in the service, like quiz attempts and
-- offline submissions (users are not center-composite).
--
-- RBAC: `devices:register`/`devices:read`/`devices:revoke`
-- go to every tenant role for their OWN devices;
-- `devices:manage` (center-wide list, revoke/reactivate
-- anyone's device) and `app-versions:manage` (minimum
-- version policy) go to SUPER_ADMIN only, per the issue
-- roles. PLATFORM_ADMIN receives none of these: devices
-- and version policy are tenant business data (ADR-0011).
-- Assumption recorded for the owner: the RBAC matrix draft
-- had PLATFORM_ADMIN configuring the minimum version per
-- platform; this slice follows the issue roles (SUPER_ADMIN
-- manages, per center) so each center can force its own
-- security patch cadence.
CREATE TABLE user_devices (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    user_id UUID NOT NULL REFERENCES users(id),
    -- SHA-256 hex of the stable client-generated device id;
    -- the raw id never reaches storage, so the database
    -- alone cannot impersonate a registered install.
    device_key_hash TEXT NOT NULL
        CHECK (device_key_hash ~ '^[0-9a-f]{64}$'),
    platform TEXT NOT NULL
        CHECK (platform IN ('windows', 'macos', 'linux',
                            'android', 'ios')),
    -- Session device category (mobile 1, tablet 1, pc 1):
    -- revoking a device also revokes the live session of
    -- this category, which is how an unknown device is
    -- actually kicked out.
    device_type TEXT NOT NULL
        CHECK (device_type IN ('mobile', 'tablet', 'pc')),
    name TEXT NOT NULL
        CHECK (char_length(name) BETWEEN 1 AND 120),
    app_version TEXT NOT NULL
        CHECK (app_version ~ '^[0-9]+(\.[0-9]+){0,3}$'),
    os_version TEXT
        CHECK (os_version IS NULL
            OR char_length(os_version) BETWEEN 1 AND 120),
    status TEXT NOT NULL DEFAULT 'active'
        CHECK (status IN ('active', 'revoked')),
    first_seen_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    last_seen_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    revoked_at TIMESTAMPTZ,
    revoked_by UUID REFERENCES users(id),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    CHECK ((status = 'revoked') = (revoked_at IS NOT NULL)),
    UNIQUE (id, center_id)
);
CREATE UNIQUE INDEX user_devices_key_live_idx
    ON user_devices (user_id, device_key_hash)
    WHERE deleted_at IS NULL;
CREATE INDEX user_devices_center_idx
    ON user_devices (center_id, status, last_seen_at DESC)
    WHERE deleted_at IS NULL;
CREATE INDEX user_devices_user_idx
    ON user_devices (user_id, last_seen_at DESC)
    WHERE deleted_at IS NULL;

CREATE TABLE app_version_policies (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    platform TEXT NOT NULL
        CHECK (platform IN ('windows', 'macos', 'linux',
                            'android', 'ios')),
    -- NULL minimum = no enforcement for this platform (the
    -- safe default until an admin opts in).
    minimum_version TEXT
        CHECK (minimum_version IS NULL
            OR minimum_version ~ '^[0-9]+(\.[0-9]+){0,3}$'),
    latest_version TEXT
        CHECK (latest_version IS NULL
            OR latest_version ~ '^[0-9]+(\.[0-9]+){0,3}$'),
    -- Forced update (security patch): clients below the
    -- minimum are refused with 426 APP_VERSION_TOO_OLD.
    -- Without force they only see an update prompt flag.
    force_update BOOLEAN NOT NULL DEFAULT FALSE,
    update_url TEXT
        CHECK (update_url IS NULL
            OR (char_length(update_url) BETWEEN 1 AND 500
                AND update_url LIKE 'https://%')),
    message TEXT
        CHECK (message IS NULL
            OR char_length(message) BETWEEN 1 AND 500),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id)
);
CREATE UNIQUE INDEX app_version_policies_platform_live_idx
    ON app_version_policies (center_id, platform)
    WHERE deleted_at IS NULL;

INSERT INTO permissions (code, description) VALUES
    ('devices:register', 'Register own desktop/mobile devices'),
    ('devices:read', 'List own registered devices'),
    ('devices:revoke', 'Revoke own registered devices'),
    ('devices:manage', 'Manage every device of the center'),
    ('app-versions:manage',
     'Configure minimum app version policy per platform')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN ('SUPER_ADMIN', 'ACADEMIC_MANAGER',
                 'CLASS_COORDINATOR', 'TEACHER', 'TA',
                 'EXAMINER', 'STUDENT', 'PARENT')
    AND p.code IN ('devices:register', 'devices:read',
                   'devices:revoke')
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code = 'SUPER_ADMIN'
    AND p.code IN ('devices:manage', 'app-versions:manage')
ON CONFLICT DO NOTHING;
