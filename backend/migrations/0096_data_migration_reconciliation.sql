-- Data migration and reconciliation (phase 2,
-- feature 85): a center-scoped ledger of migration
-- batches from a legacy/source system into this LMS.
-- Each batch carries source-vs-target record counts
-- per dataset (the reconciliation lines), may only be
-- signed off once every discrepancy is resolved or
-- explicitly accepted with an explanation, and keeps
-- immutable minutes for the parallel run, the sign-off
-- and any rollback.
--
-- Boundary: this slice is the ledger, reconciliation
-- gate and minutes only. It does not move data itself
-- (feature 36 import/export and operator scripts do
-- that), does not diff row contents, and does not run
-- or schedule a rollback; a rollback here records the
-- decision and its minute.
--
-- Assumptions pending the owner's word: the dataset
-- allowlist below, the lifecycle
-- draft -> in_progress -> parallel_run -> signed_off
-- (rollback allowed from in_progress, parallel_run or
-- signed_off; cancel from draft or in_progress),
-- sign-off requires at least one reconciliation line,
-- no unresolved discrepancy, and a signer different
-- from the batch creator (four eyes), an accepted
-- discrepancy requires a written explanation, and
-- minutes are immutable once recorded.
--
-- RBAC: `data-migration:read`, `data-migration:manage`
-- and `data-migration:approve` (sign-off and rollback)
-- go to SUPER_ADMIN and ACADEMIC_MANAGER only: batch
-- counts describe the whole center. Handlers also
-- require a matrix role plus a center scope, so a
-- custom role holding a permission alone reaches
-- nothing. PLATFORM_ADMIN receives none of them:
-- migration batches are tenant business data.
CREATE TABLE data_migration_batches (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    code TEXT NOT NULL,
    name TEXT NOT NULL,
    source_system TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'draft'
        CHECK (status IN (
            'draft', 'in_progress', 'parallel_run',
            'signed_off', 'rolled_back', 'cancelled')),
    planned_cutover_date DATE,
    note TEXT,
    started_at TIMESTAMPTZ,
    parallel_run_started_at TIMESTAMPTZ,
    signed_off_by UUID REFERENCES users(id),
    signed_off_at TIMESTAMPTZ,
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
    CHECK ((signed_off_by IS NULL) = (signed_off_at IS NULL)),
    CHECK ((rolled_back_by IS NULL) = (rolled_back_at IS NULL)),
    CHECK (status <> 'signed_off' OR signed_off_at IS NOT NULL),
    CHECK (status <> 'rolled_back'
        OR (rolled_back_at IS NOT NULL
            AND rollback_reason IS NOT NULL))
);
CREATE UNIQUE INDEX data_migration_batches_center_code_live_idx
    ON data_migration_batches (center_id, code)
    WHERE deleted_at IS NULL;
CREATE INDEX data_migration_batches_center_status_idx
    ON data_migration_batches (center_id, status)
    WHERE deleted_at IS NULL;
CREATE INDEX data_migration_batches_center_created_idx
    ON data_migration_batches (center_id, created_at DESC)
    WHERE deleted_at IS NULL;

CREATE TABLE data_migration_reconciliation_lines (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    batch_id UUID NOT NULL,
    dataset_code TEXT NOT NULL
        CHECK (dataset_code IN (
            'students', 'teachers', 'classes',
            'enrollments', 'subjects', 'courses',
            'invoices', 'other')),
    source_count BIGINT NOT NULL CHECK (source_count >= 0),
    target_count BIGINT NOT NULL CHECK (target_count >= 0),
    accepted_discrepancy BOOLEAN NOT NULL DEFAULT false,
    explanation TEXT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    FOREIGN KEY (batch_id, center_id)
        REFERENCES data_migration_batches (id, center_id),
    -- An accepted discrepancy must really be a
    -- discrepancy and must carry its explanation.
    CHECK (NOT accepted_discrepancy
        OR (source_count <> target_count
            AND explanation IS NOT NULL))
);
CREATE UNIQUE INDEX data_migration_lines_batch_dataset_live_idx
    ON data_migration_reconciliation_lines (batch_id, dataset_code)
    WHERE deleted_at IS NULL;
CREATE INDEX data_migration_lines_center_batch_idx
    ON data_migration_reconciliation_lines (center_id, batch_id)
    WHERE deleted_at IS NULL;

CREATE TABLE data_migration_minutes (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    batch_id UUID NOT NULL,
    kind TEXT NOT NULL
        CHECK (kind IN (
            'parallel_run', 'sign_off', 'rollback', 'note')),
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
    FOREIGN KEY (batch_id, center_id)
        REFERENCES data_migration_batches (id, center_id)
);
CREATE INDEX data_migration_minutes_center_batch_idx
    ON data_migration_minutes (center_id, batch_id, created_at DESC)
    WHERE deleted_at IS NULL;

INSERT INTO permissions (code, description) VALUES
    ('data-migration:read',
     'View data migration batches, reconciliation lines and minutes of the center'),
    ('data-migration:manage',
     'Create and run data migration batches, record reconciliation counts and minutes'),
    ('data-migration:approve',
     'Sign off a reconciled data migration batch or record its rollback')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r
JOIN permissions p ON p.code IN (
    'data-migration:read', 'data-migration:manage',
    'data-migration:approve')
WHERE r.code IN ('SUPER_ADMIN', 'ACADEMIC_MANAGER')
ON CONFLICT DO NOTHING;
