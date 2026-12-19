-- Per-class management profit report (phase 9, feature 48,
-- issue #61): a computed read model over invoice receipts,
-- paid course orders and refunds, payroll session lines,
-- enrollments, classes and the operating-cost ledger of the
-- caller's center for one reporting month. No aggregate
-- table is added: every figure reconciles with the source
-- rows at read time, like the analytics KPI summary. This
-- migration only seeds the read permission.
--
-- RBAC: the report mixes revenue with payroll cost per
-- class, so `class-profit:read` goes to SUPER_ADMIN and
-- ACADEMIC_MANAGER only, the same finance gate as operating
-- costs (feature 89, migration 0070). CLASS_COORDINATOR
-- reads the KPI summary under `analytics:read` but is not
-- granted payroll or operating-cost figures, so it is not
-- granted this report either; TEACHER, TA, EXAMINER,
-- STUDENT, PARENT and PLATFORM_ADMIN receive none (tenant
-- financial data). Handlers also require one of those
-- matrix roles plus a center scope, so a custom role
-- holding the permission alone reaches nothing. The grant
-- is an assumption pending the owner's word.
INSERT INTO permissions (code, description) VALUES
    ('class-profit:read',
     'View the per-class management profit report')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN ('SUPER_ADMIN', 'ACADEMIC_MANAGER')
    AND p.code = 'class-profit:read'
ON CONFLICT DO NOTHING;
