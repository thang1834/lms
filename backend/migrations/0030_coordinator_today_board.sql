-- Coordinator today board and teacher check-in watchdog: phase-5
-- class operations slice (issue #9, FR-COORD-SHIFT-01/02).
--
-- The board is a computed read model over class_sessions,
-- teacher_attendance and student_attendance, derived on read like
-- the absence/late alert list (migration 0022): there is no stored
-- board or alert state, so this migration adds no table, only the
-- dedicated read permission. A dedicated permission instead of
-- reusing sessions:read/timesheets:read because the board exposes
-- every teacher's check-in state for the whole center at once,
-- which TEACHER/TA (who hold both of those reads for their own
-- scope) must not see.
--
-- RBAC matrix section 3.3: SUPER_ADMIN, ACADEMIC_MANAGER and
-- CLASS_COORDINATOR read the board for their whole center (the
-- CLASS_COORDINATOR campus assignment scope waits for campus
-- assignment, like the other center-wide coordinator reads).
-- PLATFORM_ADMIN receives none of this: shift operations are
-- tenant data. The watchdog threshold (10 minutes after the
-- scheduled start without a teacher check-in) is a named constant
-- in the handler for now: no per-center operations settings table
-- exists yet (website_settings is branding only), so making it
-- configurable waits for that infrastructure.
INSERT INTO permissions (code, description) VALUES
    ('coordinator:today-read',
        'View the today shift board with teacher check-in watchdog')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN ('SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR')
    AND p.code = 'coordinator:today-read'
ON CONFLICT DO NOTHING;
