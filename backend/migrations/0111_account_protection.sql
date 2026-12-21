-- Account sharing protection and watermark
-- (feature 67): a per-center policy registry on
-- top of the existing device sessions (one live
-- session per device type: mobile, tablet, pc,
-- revoked on a newer sign-in of the same type).
-- Managers state the device and concurrent
-- session caps, the anomaly window and score
-- threshold, the enforcement mode and the
-- watermark shown over learning content; staff
-- record or evaluate sharing anomalies and work
-- them through open -> reviewing ->
-- confirmed/dismissed, and record enforcement
-- actions (warn, restrict content, revoke
-- sessions, monitor) as recorded -> applied or
-- cancelled.
--
-- Boundary: this slice is the policy and case
-- registry. It never locks an account by
-- itself, never revokes a real session and
-- applies no DRM: applying an action only
-- stamps the registry, because the thresholds
-- and the real enforcement step are owner
-- decisions that are still open. The watermark
-- is configuration plus a preview text; no
-- content renderer consumes it yet. Audit rows
-- carry kinds, statuses and counts only --
-- never member labels, member codes or notes.
--
-- Assumptions pending the owner's word: the
-- caps (1 device per type, 3 concurrent
-- sessions), the 24-hour window and score
-- threshold 5, the risk score weights, the
-- enforcement modes (observe/warn/restrict,
-- default observe), the watermark defaults
-- (name and code shown, 18 percent opacity,
-- diagonal pattern) and the roles below.
--
-- RBAC: `account_protection:read` goes to
-- SUPER_ADMIN, ACADEMIC_MANAGER and
-- CLASS_COORDINATOR; `account_protection:manage`
-- goes to SUPER_ADMIN and ACADEMIC_MANAGER.
-- Handlers also require a matrix role plus a
-- center scope, so a custom role holding a
-- permission alone reaches nothing.
-- PLATFORM_ADMIN receives neither: cases are
-- tenant data.
CREATE TABLE account_protection_settings (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    enabled BOOLEAN NOT NULL DEFAULT TRUE,
    max_mobile_devices INTEGER NOT NULL DEFAULT 1
        CHECK (max_mobile_devices BETWEEN 1 AND 5),
    max_tablet_devices INTEGER NOT NULL DEFAULT 1
        CHECK (max_tablet_devices BETWEEN 1 AND 5),
    max_pc_devices INTEGER NOT NULL DEFAULT 1
        CHECK (max_pc_devices BETWEEN 1 AND 5),
    max_concurrent_sessions INTEGER NOT NULL DEFAULT 3
        CHECK (max_concurrent_sessions BETWEEN 1 AND 10),
    anomaly_window_hours INTEGER NOT NULL DEFAULT 24
        CHECK (anomaly_window_hours BETWEEN 1 AND 720),
    anomaly_threshold INTEGER NOT NULL DEFAULT 5
        CHECK (anomaly_threshold BETWEEN 2 AND 100),
    enforcement_mode TEXT NOT NULL DEFAULT 'observe'
        CHECK (enforcement_mode IN (
            'observe', 'warn', 'restrict')),
    watermark_enabled BOOLEAN NOT NULL DEFAULT TRUE,
    watermark_show_name BOOLEAN NOT NULL DEFAULT TRUE,
    watermark_show_code BOOLEAN NOT NULL DEFAULT TRUE,
    watermark_opacity_percent INTEGER NOT NULL DEFAULT 18
        CHECK (watermark_opacity_percent BETWEEN 5 AND 60),
    watermark_pattern TEXT NOT NULL DEFAULT 'diagonal'
        CHECK (watermark_pattern IN (
            'diagonal', 'grid', 'corner')),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    UNIQUE (center_id)
);

CREATE TABLE sharing_events (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    member_label TEXT NOT NULL
        CHECK (char_length(member_label) BETWEEN 1 AND 160),
    member_code TEXT
        CHECK (member_code IS NULL
            OR char_length(member_code) BETWEEN 1 AND 64),
    -- Optional link to a real account of the
    -- same center, checked in the service.
    user_id UUID REFERENCES users(id),
    kind TEXT NOT NULL
        CHECK (kind IN (
            'concurrent_sessions', 'many_devices',
            'rapid_location_change',
            'impossible_travel',
            'repeated_revoked_session',
            'manual_report')),
    severity TEXT NOT NULL DEFAULT 'medium'
        CHECK (severity IN ('low', 'medium', 'high')),
    device_type TEXT
        CHECK (device_type IS NULL OR device_type IN (
            'mobile', 'tablet', 'pc')),
    observed_count INTEGER NOT NULL DEFAULT 1
        CHECK (observed_count BETWEEN 1 AND 1000),
    threshold_count INTEGER NOT NULL DEFAULT 1
        CHECK (threshold_count BETWEEN 1 AND 1000),
    risk_score INTEGER NOT NULL DEFAULT 0
        CHECK (risk_score BETWEEN 0 AND 100),
    status TEXT NOT NULL DEFAULT 'open'
        CHECK (status IN (
            'open', 'reviewing', 'confirmed',
            'dismissed')),
    note TEXT
        CHECK (note IS NULL
            OR char_length(note) BETWEEN 1 AND 1000),
    detected_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    reviewed_at TIMESTAMPTZ,
    reviewed_by UUID REFERENCES users(id),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id)
);
CREATE INDEX sharing_events_center_status_idx
    ON sharing_events (center_id, status, created_at DESC)
    WHERE deleted_at IS NULL;

CREATE TABLE enforcement_actions (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    event_id UUID,
    member_label TEXT NOT NULL
        CHECK (char_length(member_label) BETWEEN 1 AND 160),
    member_code TEXT
        CHECK (member_code IS NULL
            OR char_length(member_code) BETWEEN 1 AND 64),
    user_id UUID REFERENCES users(id),
    action TEXT NOT NULL
        CHECK (action IN (
            'warn', 'restrict_content',
            'revoke_sessions', 'monitor')),
    status TEXT NOT NULL DEFAULT 'recorded'
        CHECK (status IN (
            'recorded', 'applied', 'cancelled')),
    reason TEXT
        CHECK (reason IS NULL
            OR char_length(reason) BETWEEN 1 AND 1000),
    applied_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    FOREIGN KEY (event_id, center_id)
        REFERENCES sharing_events (id, center_id)
);
CREATE INDEX enforcement_actions_center_status_idx
    ON enforcement_actions (center_id, status, created_at DESC)
    WHERE deleted_at IS NULL;

INSERT INTO permissions (code, description) VALUES
    ('account_protection:read',
     'Read account sharing policy, anomaly cases, enforcement actions, watermark and summary'),
    ('account_protection:manage',
     'Update sharing policy, record and review anomaly cases, evaluate signals and record enforcement actions')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r
JOIN permissions p ON p.code = 'account_protection:read'
WHERE r.code IN (
    'SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR')
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r
JOIN permissions p ON p.code = 'account_protection:manage'
WHERE r.code IN ('SUPER_ADMIN', 'ACADEMIC_MANAGER')
ON CONFLICT DO NOTHING;
