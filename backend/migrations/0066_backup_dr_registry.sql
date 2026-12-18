-- Backup & disaster-recovery status registry (phase 9,
-- issue #13, FR-BACKUP-01/02, TC-BACKUP-01/02).
--
-- Boundary, stated plainly: this migration and its module
-- are a registry/status layer only. Nothing here runs
-- `pg_dump`, encrypts a dump, uploads to cloud storage, or
-- restores anything. The real backup job (schedule,
-- destination, credentials, encryption key) is an owner
-- infrastructure decision that has not been made yet; when
-- it exists, that external job (or an operator) records
-- each run and each restore drill here, and the status
-- endpoint judges RPO/RTO/retention from those records.
-- A green status therefore means "recorded evidence is
-- fresh", never "this application took a backup".
--
-- RBAC: backup metadata covers the whole database (every
-- tenant), so it is platform operations, not tenant data.
-- `backup:read`/`backup:record` go only to the system
-- PLATFORM_ADMIN role (center-less, like service plans in
-- migration 0013); in-center SUPER_ADMIN and every tenant
-- role receive neither, because a tenant admin must not
-- learn backup timing, sizes, checksums or storage labels
-- of a database that also holds other centers. The handler
-- additionally passes `require_platform_permission`, so a
-- custom role holding the permission alone reaches nothing.
-- `storage_label` is a human label only (for example
-- `s3-backups-prod`); URLs, bucket credentials and keys
-- never belong in this table, and the handler rejects
-- URL-shaped labels.
CREATE TABLE backup_runs (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    status TEXT NOT NULL
        CHECK (status IN ('succeeded', 'failed')),
    started_at TIMESTAMPTZ NOT NULL,
    finished_at TIMESTAMPTZ NOT NULL
        CHECK (finished_at >= started_at),
    size_bytes BIGINT
        CHECK (size_bytes IS NULL OR size_bytes > 0),
    sha256_checksum TEXT
        CHECK (sha256_checksum IS NULL
            OR sha256_checksum ~ '^[0-9a-f]{64}$'),
    schema_version TEXT
        CHECK (schema_version IS NULL
            OR char_length(schema_version) BETWEEN 1 AND 50),
    storage_label TEXT
        CHECK (storage_label IS NULL
            OR char_length(storage_label) BETWEEN 1 AND 120),
    error_summary TEXT
        CHECK (error_summary IS NULL
            OR char_length(error_summary) BETWEEN 1 AND 1000),
    -- A recorded success must carry the evidence a restore
    -- would need; a recorded failure must say why.
    CHECK (status <> 'succeeded' OR (
        size_bytes IS NOT NULL
        AND sha256_checksum IS NOT NULL
        AND schema_version IS NOT NULL
        AND storage_label IS NOT NULL
        AND error_summary IS NULL)),
    CHECK (status <> 'failed' OR error_summary IS NOT NULL),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id)
);
-- Newest-first registry list and latest-success lookups.
CREATE INDEX backup_runs_finished_live_idx
    ON backup_runs (finished_at DESC, created_at DESC)
    WHERE deleted_at IS NULL;
CREATE INDEX backup_runs_status_finished_live_idx
    ON backup_runs (status, finished_at DESC)
    WHERE deleted_at IS NULL;

CREATE TABLE restore_drills (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    backup_run_id UUID NOT NULL REFERENCES backup_runs(id),
    status TEXT NOT NULL
        CHECK (status IN ('succeeded', 'failed')),
    started_at TIMESTAMPTZ NOT NULL,
    finished_at TIMESTAMPTZ NOT NULL
        CHECK (finished_at >= started_at),
    -- TC-BACKUP-02 verification checks on the restored copy.
    login_ok BOOLEAN NOT NULL DEFAULT false,
    core_table_counts_ok BOOLEAN NOT NULL DEFAULT false,
    attachment_open_ok BOOLEAN NOT NULL DEFAULT false,
    notes TEXT
        CHECK (notes IS NULL
            OR char_length(notes) BETWEEN 1 AND 2000),
    -- A drill only counts as succeeded when every check
    -- passed; a failed check is a failed drill.
    CHECK (status <> 'succeeded' OR (
        login_ok AND core_table_counts_ok AND attachment_open_ok)),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id)
);
CREATE INDEX restore_drills_finished_live_idx
    ON restore_drills (finished_at DESC, created_at DESC)
    WHERE deleted_at IS NULL;
CREATE INDEX restore_drills_status_finished_live_idx
    ON restore_drills (status, finished_at DESC)
    WHERE deleted_at IS NULL;
CREATE INDEX restore_drills_backup_run_live_idx
    ON restore_drills (backup_run_id)
    WHERE deleted_at IS NULL;

INSERT INTO permissions (code, description) VALUES
    ('backup:read',
     'View backup run registry and backup/DR status'),
    ('backup:record',
     'Record backup runs and restore drills')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code = 'PLATFORM_ADMIN' AND r.center_id IS NULL
    AND p.code IN ('backup:read', 'backup:record')
ON CONFLICT DO NOTHING;
