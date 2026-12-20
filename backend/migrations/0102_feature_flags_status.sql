-- Feature flags, A/B assignment and the status
-- page (phase 9, feature 81): each center keeps
-- its own flags with a rollout percentage and a
-- treatment share for A/B assignment, evaluates a
-- flag for a subject deterministically (the same
-- subject always lands in the same bucket), and
-- records status incidents whose open severities
-- drive the overall status-page state.
--
-- Boundary: this slice stores flag definitions,
-- incident records and deterministic evaluation
-- only. It calls no external flag service, sends
-- no notification, publishes no public status page
-- (the status summary stays behind the staff
-- permission below) and changes no other module's
-- behaviour by itself: a flag only takes effect
-- where code chooses to evaluate it.
--
-- Assumptions pending the owner's word: flag keys
-- are immutable lowercase slugs unique among live
-- flags of a center, lifecycle `draft` -> `active`
-- <-> `paused` -> `archived` (an active flag is
-- paused before archiving, soft-delete only a
-- draft or archived flag, archived is final and
-- locked for edits), rollout and treatment
-- percentages are whole percents, evaluation is a
-- staff preview under the read permission and is
-- not audited (the subject id is never stored),
-- incidents move `investigating`/`identified`/
-- `monitoring` -> `resolved` (resolved is final
-- and kept as history), the overall state is
-- `outage` with an open critical incident,
-- `degraded` with any other open incident and
-- `operational` otherwise, and the roles below.
--
-- RBAC: `feature_flags:read` goes to SUPER_ADMIN,
-- ACADEMIC_MANAGER and CLASS_COORDINATOR;
-- `feature_flags:manage` (flags and incidents)
-- goes to SUPER_ADMIN and ACADEMIC_MANAGER.
-- Handlers also require a matrix role plus a
-- center scope, so a custom role holding a
-- permission alone reaches nothing.
-- PLATFORM_ADMIN receives neither: flags and
-- incidents are tenant data.
CREATE TABLE feature_flags (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    flag_key TEXT NOT NULL
        CHECK (flag_key ~ '^[a-z][a-z0-9_.-]{1,63}$'),
    name TEXT NOT NULL
        CHECK (char_length(name) BETWEEN 1 AND 160),
    description TEXT
        CHECK (description IS NULL
            OR char_length(description) BETWEEN 1 AND 1000),
    status TEXT NOT NULL DEFAULT 'draft'
        CHECK (status IN (
            'draft', 'active', 'paused', 'archived')),
    rollout_percent INTEGER NOT NULL DEFAULT 0
        CHECK (rollout_percent BETWEEN 0 AND 100),
    treatment_percent INTEGER NOT NULL DEFAULT 50
        CHECK (treatment_percent BETWEEN 0 AND 100),
    activated_at TIMESTAMPTZ,
    archived_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    CHECK (status <> 'archived'
        OR archived_at IS NOT NULL),
    CHECK (status <> 'active'
        OR activated_at IS NOT NULL)
);
CREATE UNIQUE INDEX feature_flags_center_key_live_idx
    ON feature_flags (center_id, flag_key)
    WHERE deleted_at IS NULL;
CREATE INDEX feature_flags_center_status_idx
    ON feature_flags (center_id, status, created_at DESC)
    WHERE deleted_at IS NULL;

CREATE TABLE status_incidents (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    title TEXT NOT NULL
        CHECK (char_length(title) BETWEEN 1 AND 200),
    message TEXT
        CHECK (message IS NULL
            OR char_length(message) BETWEEN 1 AND 2000),
    severity TEXT NOT NULL DEFAULT 'minor'
        CHECK (severity IN ('minor', 'major', 'critical')),
    status TEXT NOT NULL DEFAULT 'investigating'
        CHECK (status IN (
            'investigating', 'identified',
            'monitoring', 'resolved')),
    started_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    resolved_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    CHECK ((status = 'resolved')
        = (resolved_at IS NOT NULL))
);
CREATE INDEX status_incidents_center_status_idx
    ON status_incidents (center_id, status, started_at DESC)
    WHERE deleted_at IS NULL;

INSERT INTO permissions (code, description) VALUES
    ('feature_flags:read',
     'View feature flags, evaluate assignments and read the status page'),
    ('feature_flags:manage',
     'Create and roll out feature flags and manage status incidents')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r
JOIN permissions p ON p.code = 'feature_flags:read'
WHERE r.code IN (
    'SUPER_ADMIN', 'ACADEMIC_MANAGER',
    'CLASS_COORDINATOR')
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r
JOIN permissions p ON p.code = 'feature_flags:manage'
WHERE r.code IN ('SUPER_ADMIN', 'ACADEMIC_MANAGER')
ON CONFLICT DO NOTHING;
