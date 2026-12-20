-- Release management and rollback (phase 9,
-- feature 87): a center-scoped ledger of application
-- releases, the pre-release gate checks that must be
-- green (or explicitly waived with an explanation)
-- before approval, and immutable minutes for review,
-- approval, the recorded release and any rollback.
--
-- Boundary: this slice is the ledger, the gate and the
-- approval/rollback record only. It does not deploy
-- anything, does not run or schedule a rollback, and
-- does not talk to any hosting or store service; an
-- operator performs the real deploy/rollback with the
-- existing tooling and records the decision here.
--
-- Assumptions pending the owner's word: the
-- environment and gate-check allowlists below, the
-- lifecycle draft -> in_review -> approved ->
-- released -> rolled_back (return in_review -> draft,
-- cancel from draft/in_review/approved, soft-delete
-- only a draft), approval requires at least one gate
-- check, no pending/failed check, a written rollback
-- plan and an approver different from the creator
-- (four eyes), a waived check requires a written
-- explanation, a passed check requires evidence, the
-- person who recorded the release cannot record its
-- rollback alone (four eyes), fields/checks/minutes
-- freeze once approved, and minutes are immutable.
--
-- RBAC: `release:read`, `release:manage` and
-- `release:approve` (approval, recording the release
-- and recording the rollback) go to SUPER_ADMIN and
-- ACADEMIC_MANAGER only. Handlers also require a
-- matrix role plus a center scope, so a custom role
-- holding a permission alone reaches nothing.
-- PLATFORM_ADMIN receives none of them: release
-- records are tenant-scoped operations data here.
CREATE TABLE release_records (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    code TEXT NOT NULL,
    version_label TEXT NOT NULL,
    title TEXT NOT NULL,
    environment TEXT NOT NULL DEFAULT 'production'
        CHECK (environment IN (
            'production', 'staging', 'desktop',
            'mobile', 'other')),
    status TEXT NOT NULL DEFAULT 'draft'
        CHECK (status IN (
            'draft', 'in_review', 'approved',
            'released', 'rolled_back', 'cancelled')),
    planned_release_date DATE,
    previous_version_label TEXT,
    rollback_plan TEXT,
    note TEXT,
    submitted_at TIMESTAMPTZ,
    approved_by UUID REFERENCES users(id),
    approved_at TIMESTAMPTZ,
    released_by UUID REFERENCES users(id),
    released_at TIMESTAMPTZ,
    rolled_back_by UUID REFERENCES users(id),
    rolled_back_at TIMESTAMPTZ,
    rollback_reason TEXT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    CHECK ((approved_by IS NULL) = (approved_at IS NULL)),
    CHECK ((released_by IS NULL) = (released_at IS NULL)),
    CHECK ((rolled_back_by IS NULL) = (rolled_back_at IS NULL)),
    CHECK (status NOT IN ('approved', 'released', 'rolled_back')
        OR approved_at IS NOT NULL),
    CHECK (status NOT IN ('released', 'rolled_back')
        OR released_at IS NOT NULL),
    CHECK (status <> 'rolled_back'
        OR (rolled_back_at IS NOT NULL
            AND rollback_reason IS NOT NULL))
);
CREATE UNIQUE INDEX release_records_center_code_live_idx
    ON release_records (center_id, code)
    WHERE deleted_at IS NULL;
CREATE INDEX release_records_center_status_idx
    ON release_records (center_id, status)
    WHERE deleted_at IS NULL;
CREATE INDEX release_records_center_created_idx
    ON release_records (center_id, created_at DESC)
    WHERE deleted_at IS NULL;

CREATE TABLE release_gate_checks (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    release_id UUID NOT NULL,
    check_code TEXT NOT NULL
        CHECK (check_code IN (
            'tests', 'backup', 'migration',
            'security_review', 'smoke_test',
            'documentation', 'rollback_plan', 'other')),
    status TEXT NOT NULL DEFAULT 'pending'
        CHECK (status IN (
            'pending', 'passed', 'failed', 'waived')),
    evidence_note TEXT,
    explanation TEXT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    FOREIGN KEY (release_id, center_id)
        REFERENCES release_records (id, center_id),
    -- A waived gate check must carry its explanation.
    CHECK (status <> 'waived' OR explanation IS NOT NULL)
);
CREATE UNIQUE INDEX release_gate_checks_release_code_live_idx
    ON release_gate_checks (release_id, check_code)
    WHERE deleted_at IS NULL;
CREATE INDEX release_gate_checks_center_release_idx
    ON release_gate_checks (center_id, release_id)
    WHERE deleted_at IS NULL;

CREATE TABLE release_minutes (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    release_id UUID NOT NULL,
    kind TEXT NOT NULL
        CHECK (kind IN (
            'review', 'approval', 'release',
            'rollback', 'note')),
    title TEXT NOT NULL,
    content TEXT NOT NULL,
    outcome TEXT NOT NULL DEFAULT 'not_applicable'
        CHECK (outcome IN ('passed', 'failed', 'not_applicable')),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    FOREIGN KEY (release_id, center_id)
        REFERENCES release_records (id, center_id)
);
CREATE INDEX release_minutes_center_release_idx
    ON release_minutes (center_id, release_id, created_at DESC)
    WHERE deleted_at IS NULL;

INSERT INTO permissions (code, description) VALUES
    ('release:read',
     'View release records, gate checks and minutes of the center'),
    ('release:manage',
     'Create and prepare release records, record gate checks and minutes'),
    ('release:approve',
     'Approve a release, record its release or record its rollback')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r
JOIN permissions p ON p.code IN (
    'release:read', 'release:manage', 'release:approve')
WHERE r.code IN ('SUPER_ADMIN', 'ACADEMIC_MANAGER')
ON CONFLICT DO NOTHING;
