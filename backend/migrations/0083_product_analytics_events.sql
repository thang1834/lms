-- Product measurement (phase 9, feature 88, issue #58):
-- client usage events from the closed catalog in
-- docs/06-operations-customers/analytics-events.md,
-- recorded center-scoped with a server-side pseudonymous
-- id (HMAC, never the user id, email or phone), so the
-- owner can see feature usage and funnel drop-off points
-- without collecting free text or personal data.
--
-- Boundary, stated plainly: this slice is the recording
-- and aggregation backend only. No web/desktop/mobile
-- client sends events yet, no server-side business event
-- is emitted, and no external analytics provider is
-- called. Real collection stays off until the owner
-- settles retention, consent wording and a dedicated
-- pseudonym salt (checklist in analytics-events.md
-- section 7); until then the HMAC key is the existing
-- server pepper with a domain-separated message.
--
-- Assumptions pending the owner's word: the eleven
-- client events below (the client-sourced rows of the
-- catalog), the feature/screen code lists, the batch cap
-- of 50, the 30-day backfill window, schema version 1
-- only, and the role grants below.
--
-- RBAC: `product-analytics:record` (send own usage
-- events) goes to all eight center roles;
-- `product-analytics:read` (catalog, summary, funnels)
-- goes to SUPER_ADMIN and ACADEMIC_MANAGER only.
-- PLATFORM_ADMIN receives none (tenant data). Handlers
-- also require a matrix role plus a center scope, so a
-- custom role holding a permission alone reaches
-- nothing. No endpoint returns a single event or a
-- pseudonymous id: reads are aggregates only.
CREATE TABLE product_analytics_events (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    -- Client-generated idempotency key: a retried batch
    -- never double-counts (unique per center below).
    client_event_id UUID NOT NULL,
    -- HMAC-SHA256 hex of the account, computed by the
    -- server; the raw user id is never stored here.
    pseudonymous_id TEXT NOT NULL
        CHECK (char_length(pseudonymous_id) = 64),
    -- App usage session (not the login session), an
    -- opaque client token with no personal data.
    session_id TEXT NOT NULL
        CHECK (char_length(session_id) BETWEEN 8 AND 64),
    -- Closed catalog: client-sourced events only.
    event_name TEXT NOT NULL
        CHECK (event_name IN (
            'app_opened', 'feature_used', 'search_performed',
            'lesson_started', 'lesson_completed',
            'course_viewed', 'checkout_started',
            'notification_opened', 'update_prompt_shown',
            'update_completed', 'client_error')),
    platform TEXT NOT NULL
        CHECK (platform IN ('web', 'desktop', 'mobile')),
    app_version TEXT NOT NULL
        CHECK (char_length(app_version) BETWEEN 1 AND 32),
    os_family TEXT NOT NULL
        CHECK (os_family IN (
            'windows', 'macos', 'linux', 'ios', 'android',
            'web')),
    -- The matrix role the caller acted as; handlers check
    -- it is one of the caller's own roles.
    role TEXT NOT NULL
        CHECK (role IN (
            'SUPER_ADMIN', 'ACADEMIC_MANAGER',
            'CLASS_COORDINATOR', 'TEACHER', 'TA', 'EXAMINER',
            'STUDENT', 'PARENT')),
    locale TEXT NOT NULL DEFAULT 'vi-VN'
        CHECK (locale IN ('vi-VN', 'en-US')),
    schema_version INTEGER NOT NULL DEFAULT 1
        CHECK (schema_version = 1),
    -- Closed-code properties only; no free text column
    -- exists on purpose (analytics-events.md section 3).
    feature_code TEXT
        CHECK (feature_code IS NULL OR feature_code IN (
            'dashboard', 'classes', 'attendance',
            'assignments', 'exams', 'billing',
            'notifications', 'documents', 'search',
            'support', 'analytics', 'other')),
    screen_code TEXT
        CHECK (screen_code IS NULL OR screen_code IN (
            'dashboard', 'classes', 'attendance',
            'assignments', 'exams', 'billing',
            'notifications', 'documents', 'search',
            'support', 'analytics', 'other')),
    -- Stable machine error code, never a message.
    error_code TEXT
        CHECK (error_code IS NULL
            OR char_length(error_code) BETWEEN 2 AND 64),
    result_count_bucket TEXT
        CHECK (result_count_bucket IS NULL
            OR result_count_bucket IN (
                '0', '1_5', '6_20', '21_plus')),
    occurred_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id)
);
-- Idempotent batch retry: one row per client event.
CREATE UNIQUE INDEX product_analytics_events_client_idx
    ON product_analytics_events (center_id, client_event_id)
    WHERE deleted_at IS NULL;
-- Summary/funnel scans: one center, one window.
CREATE INDEX product_analytics_events_center_time_idx
    ON product_analytics_events (center_id, occurred_at)
    WHERE deleted_at IS NULL;
-- Per-event and per-feature aggregation.
CREATE INDEX product_analytics_events_center_event_idx
    ON product_analytics_events (center_id, event_name, occurred_at)
    WHERE deleted_at IS NULL;

INSERT INTO permissions (code, description) VALUES
    ('product-analytics:record',
     'Send own product usage events from the closed event catalog'),
    ('product-analytics:read',
     'Read the product analytics event catalog, usage summary and funnels')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN (
        'SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR',
        'TEACHER', 'TA', 'EXAMINER', 'STUDENT', 'PARENT')
    AND p.code = 'product-analytics:record'
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN ('SUPER_ADMIN', 'ACADEMIC_MANAGER')
    AND p.code = 'product-analytics:read'
ON CONFLICT DO NOTHING;
