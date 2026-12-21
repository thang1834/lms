-- Offline/PWA, multilingual and accessibility
-- foundation (feature 80): each center configures
-- whether the installable web app and its offline
-- shell cache are offered, the default locale
-- (Vietnamese, optionally English), the shell
-- cache lifetime and the offline queue ceiling;
-- each user keeps their own locale and
-- accessibility preferences (text scale, reduced
-- motion, high contrast, offline opt-in); and
-- clients register offline sync batches
-- idempotently so a reconnect replay is recorded
-- once with its applied/failed outcome counts.
--
-- Boundary: the service worker caches only the
-- static app shell and an offline fallback page.
-- API responses, credentials and tenant data are
-- never cached by this slice, queued mutations
-- are replayed by the client through the normal
-- authenticated APIs (this registry stores counts
-- and outcomes only, never queued payloads), and
-- no push service, translation service or other
-- external provider is called. Full translation
-- of every screen and native offline queues in
-- the Tauri apps stay follow-up work.
--
-- Assumptions pending the owner's word: locales
-- are `vi` (default) and `en` (only when the
-- center allows English), text scale is one of
-- 90/100/110/125/150 percent, shell cache
-- lifetime is 1-168 hours (default 24), the
-- offline queue ceiling is 10-1000 items
-- (default 200), a sync batch is identified by a
-- client-generated id unique per user and center
-- (re-registering the same batch returns the
-- stored row, a different shape conflicts), batch
-- outcome counts are cumulative and never
-- decrease, and the roles below.
--
-- RBAC: `client_experience:use` goes to every
-- center role (read center settings, keep own
-- preferences, register and read own sync
-- batches); `client_experience:manage` goes to
-- SUPER_ADMIN and ACADEMIC_MANAGER (edit center
-- settings, read every sync batch of the
-- center). Handlers also require a matrix role
-- plus a center scope, so a custom role holding
-- a permission alone reaches nothing.
-- PLATFORM_ADMIN receives neither: settings,
-- preferences and sync batches are tenant data.
CREATE TABLE center_client_settings (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    pwa_enabled BOOLEAN NOT NULL DEFAULT TRUE,
    offline_cache_enabled BOOLEAN NOT NULL DEFAULT TRUE,
    default_locale TEXT NOT NULL DEFAULT 'vi'
        CHECK (default_locale IN ('vi', 'en')),
    allow_english BOOLEAN NOT NULL DEFAULT TRUE,
    cache_ttl_hours INTEGER NOT NULL DEFAULT 24
        CHECK (cache_ttl_hours BETWEEN 1 AND 168),
    max_offline_queue_items INTEGER NOT NULL DEFAULT 200
        CHECK (max_offline_queue_items BETWEEN 10 AND 1000),
    accessibility_statement TEXT
        CHECK (accessibility_statement IS NULL
            OR char_length(accessibility_statement)
                BETWEEN 1 AND 2000),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    CHECK (default_locale <> 'en' OR allow_english)
);
CREATE UNIQUE INDEX center_client_settings_center_live_idx
    ON center_client_settings (center_id)
    WHERE deleted_at IS NULL;

CREATE TABLE user_client_preferences (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    user_id UUID NOT NULL REFERENCES users(id),
    locale TEXT NOT NULL DEFAULT 'vi'
        CHECK (locale IN ('vi', 'en')),
    text_scale_percent INTEGER NOT NULL DEFAULT 100
        CHECK (text_scale_percent IN (90, 100, 110, 125, 150)),
    reduced_motion BOOLEAN NOT NULL DEFAULT FALSE,
    high_contrast BOOLEAN NOT NULL DEFAULT FALSE,
    offline_enabled BOOLEAN NOT NULL DEFAULT TRUE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id)
);
CREATE UNIQUE INDEX user_client_preferences_user_live_idx
    ON user_client_preferences (center_id, user_id)
    WHERE deleted_at IS NULL;

CREATE TABLE offline_sync_batches (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    user_id UUID NOT NULL REFERENCES users(id),
    client_batch_id TEXT NOT NULL
        CHECK (client_batch_id ~ '^[A-Za-z0-9_-]{8,64}$'),
    platform TEXT NOT NULL DEFAULT 'web'
        CHECK (platform IN ('web', 'desktop', 'mobile')),
    device_label TEXT
        CHECK (device_label IS NULL
            OR char_length(device_label) BETWEEN 1 AND 80),
    app_version TEXT
        CHECK (app_version IS NULL
            OR char_length(app_version) BETWEEN 1 AND 40),
    queued_count INTEGER NOT NULL
        CHECK (queued_count BETWEEN 1 AND 1000),
    applied_count INTEGER NOT NULL DEFAULT 0
        CHECK (applied_count BETWEEN 0 AND 1000),
    failed_count INTEGER NOT NULL DEFAULT 0
        CHECK (failed_count BETWEEN 0 AND 1000),
    status TEXT NOT NULL DEFAULT 'received'
        CHECK (status IN (
            'received', 'in_progress', 'completed',
            'completed_with_errors', 'failed')),
    completed_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    CHECK (applied_count + failed_count <= queued_count),
    CHECK ((status IN (
                'completed', 'completed_with_errors',
                'failed'))
            = (completed_at IS NOT NULL))
);
CREATE UNIQUE INDEX offline_sync_batches_client_live_idx
    ON offline_sync_batches (center_id, user_id, client_batch_id)
    WHERE deleted_at IS NULL;
CREATE INDEX offline_sync_batches_center_status_idx
    ON offline_sync_batches (center_id, status, created_at DESC)
    WHERE deleted_at IS NULL;

INSERT INTO permissions (code, description) VALUES
    ('client_experience:use',
     'Read center client settings, keep own locale/accessibility preferences and register offline sync batches'),
    ('client_experience:manage',
     'Edit center PWA/offline/locale settings and read every offline sync batch of the center')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r
JOIN permissions p ON p.code = 'client_experience:use'
WHERE r.code IN (
    'SUPER_ADMIN', 'ACADEMIC_MANAGER',
    'CLASS_COORDINATOR', 'TEACHER', 'TA',
    'EXAMINER', 'STUDENT', 'PARENT')
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r
JOIN permissions p ON p.code = 'client_experience:manage'
WHERE r.code IN ('SUPER_ADMIN', 'ACADEMIC_MANAGER')
ON CONFLICT DO NOTHING;
