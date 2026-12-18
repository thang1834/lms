-- Operations analytics KPI summary: phase-9 slice (issue #13,
-- FR-ANALYTICS-01). The summary is a computed read model over
-- enrollments, classes, class_sessions, student_attendance,
-- course_orders, practice_pack_orders and the churn queue read
-- model, so this migration adds no table, only the dedicated
-- read permission the RBAC matrix already names
-- (`analytics:read`, matrix section 3.2).
--
-- The matrix grants SUPER_ADMIN and ACADEMIC_MANAGER the whole
-- center, CLASS_COORDINATOR a campus/class scope and TEACHER
-- only their own classes without center-wide finance. Campus
-- assignment does not exist yet, so CLASS_COORDINATOR reads the
-- whole center like the other coordinator reads; TEACHER is not
-- granted in this slice because the summary carries paid
-- revenue, and a scoped non-finance teacher view is a later
-- slice. PLATFORM_ADMIN receives none of this: analytics are
-- tenant data.
INSERT INTO permissions (code, description) VALUES
    ('analytics:read', 'View the operations analytics KPI summary')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN ('SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR')
    AND p.code = 'analytics:read'
ON CONFLICT DO NOTHING;
