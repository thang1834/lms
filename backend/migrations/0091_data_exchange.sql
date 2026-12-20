-- Standardised data import/export (phase 2, feature 36):
-- a per-center job ledger recording every CSV export and
-- subject/course import run through the data-exchange
-- endpoints, so bulk data movement is traceable like any
-- other write. The exported file itself is streamed in
-- the response and never stored; imported rows land in
-- the existing subjects/courses tables under their usual
-- tenant rules. CSV is the interchange format because it
-- opens directly in Excel (UTF-8 BOM, CRLF) without a
-- spreadsheet dependency on the server.
--
-- Boundary, stated plainly: exports cover students,
-- classes, enrollments, subjects and courses of the
-- caller's center only, capped per run; imports create
-- subjects and draft courses only (student accounts keep
-- their dedicated bulk-import flow with activation
-- codes). No stored export files, scheduled exports,
-- XLSX parsing or cross-center movement in this slice.
--
-- Assumptions pending the owner's word: the per-run row
-- cap, SUPER_ADMIN/ACADEMIC_MANAGER-only access (exports
-- carry student email addresses), import rows that fail
-- validation are skipped and reported per row while valid
-- rows still land, and imported courses always start as
-- drafts regardless of any status column.
--
-- RBAC: `data-exchange:read` (dataset catalog, template,
-- export, job history) and `data-exchange:import` go to
-- SUPER_ADMIN and ACADEMIC_MANAGER. Handlers also require
-- a matrix role plus a center scope, so a custom role
-- holding a permission alone reaches nothing.
CREATE TABLE data_exchange_jobs (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    kind TEXT NOT NULL
        CHECK (kind IN ('export', 'import')),
    dataset TEXT NOT NULL
        CHECK (dataset IN (
            'students', 'classes', 'enrollments',
            'subjects', 'courses')),
    dry_run BOOLEAN NOT NULL DEFAULT FALSE,
    total_rows INTEGER NOT NULL DEFAULT 0
        CHECK (total_rows >= 0),
    succeeded_rows INTEGER NOT NULL DEFAULT 0
        CHECK (succeeded_rows >= 0),
    failed_rows INTEGER NOT NULL DEFAULT 0
        CHECK (failed_rows >= 0),
    truncated BOOLEAN NOT NULL DEFAULT FALSE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id)
);
CREATE INDEX data_exchange_jobs_center_created_idx
    ON data_exchange_jobs (center_id, created_at DESC)
    WHERE deleted_at IS NULL;

INSERT INTO permissions (code, description) VALUES
    ('data-exchange:read',
     'List data-exchange datasets, download templates and exports, view job history'),
    ('data-exchange:import',
     'Import subjects and draft courses from CSV')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r
JOIN permissions p ON p.code IN (
    'data-exchange:read', 'data-exchange:import')
WHERE r.code IN ('SUPER_ADMIN', 'ACADEMIC_MANAGER')
ON CONFLICT DO NOTHING;
