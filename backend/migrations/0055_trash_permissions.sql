-- Trash and restore of soft-deleted records (feature 97,
-- issue #169, phase 9): no new table. The trash reads the
-- `deleted_at` rows the earlier slices already keep
-- (ADR-0005 soft delete) for the master-data and question
-- bank domains whose restore is safe to automate: campuses,
-- rooms, subjects, courses, classes, bank questions,
-- quizzes, exam matrix templates, bank folders and bank
-- tags. Transactional/history domains (enrollments,
-- attendance, submissions, attempts, orders, contracts,
-- payroll, notifications, ...) are deliberately not listed:
-- restoring or purging them would rewrite financial or
-- learning history, so they stay soft-deleted until an
-- owner decision opens them one by one.
--
-- RBAC assumption recorded for the owner: listing and
-- restoring go to SUPER_ADMIN and ACADEMIC_MANAGER of the
-- center (the issue roles), while permanent purge is
-- SUPER_ADMIN only, needs the record code/name typed back
-- as explicit confirmation, is blocked while any row still
-- references the record, and always writes an audit entry
-- with a snapshot of what was destroyed. Retention is an
-- assumed 90 days shown as a projected expiry date only;
-- no destructive auto-purge job runs in this slice.
-- PLATFORM_ADMIN receives none of these permissions: the
-- trash is tenant business data (ADR-0011).
INSERT INTO permissions (code, description) VALUES
    ('trash:read', 'List soft-deleted records of the center'),
    ('trash:restore', 'Restore soft-deleted records'),
    ('trash:purge', 'Permanently delete soft-deleted records')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN ('SUPER_ADMIN', 'ACADEMIC_MANAGER')
    AND p.code IN ('trash:read', 'trash:restore')
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code = 'SUPER_ADMIN'
    AND p.code = 'trash:purge'
ON CONFLICT DO NOTHING;
