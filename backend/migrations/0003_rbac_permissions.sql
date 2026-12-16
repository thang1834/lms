-- Dynamic RBAC (ADR-0002): permissions are `resource:action` codes granted
-- to roles; endpoint checks read them from the database on every request
-- so revoking a role or permission takes effect immediately, without
-- waiting for the access token to expire (RBAC matrix, section 5).
CREATE TABLE permissions (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    code TEXT NOT NULL UNIQUE,
    description TEXT NOT NULL DEFAULT ''
);
CREATE TABLE role_permissions (
    role_id UUID NOT NULL REFERENCES roles(id) ON DELETE CASCADE,
    permission_id UUID NOT NULL REFERENCES permissions(id) ON DELETE CASCADE,
    PRIMARY KEY (role_id, permission_id)
);
CREATE INDEX role_permissions_permission_idx ON role_permissions (permission_id);

-- The eight system roles (center_id IS NULL). Existing center-scoped role
-- rows with the same codes are left untouched and still receive the grants
-- below, so an already-seeded SUPER_ADMIN keeps working.
INSERT INTO roles (center_id, code, name)
SELECT NULL, seed.code, seed.name
FROM (VALUES
    ('SUPER_ADMIN', 'Quản trị hệ thống'),
    ('ACADEMIC_MANAGER', 'Quản lý đào tạo'),
    ('CLASS_COORDINATOR', 'Chuyên viên vận hành lớp'),
    ('TEACHER', 'Giảng viên'),
    ('TA', 'Trợ giảng'),
    ('EXAMINER', 'Giám khảo'),
    ('STUDENT', 'Học viên'),
    ('PARENT', 'Phụ huynh')
) AS seed(code, name)
WHERE NOT EXISTS (
    SELECT 1 FROM roles r WHERE r.center_id IS NULL AND r.code = seed.code
);

-- Only permissions whose feature exists are seeded (RBAC matrix: do not
-- grant ahead of the implementing phase). Conditional (◐) grants such as
-- ACADEMIC_MANAGER reading users within a campus/class scope are added
-- when that scope enforcement lands; until then the admin endpoints are
-- SUPER_ADMIN-only in practice.
INSERT INTO permissions (code, description) VALUES
    ('auth:login', 'Sign in'),
    ('auth:refresh', 'Refresh a session'),
    ('auth:logout', 'Sign out'),
    ('profile:read', 'Read own profile'),
    ('profile:update', 'Update own profile'),
    ('profile:change-password', 'Change own password'),
    ('website-settings:read', 'Read public website settings'),
    ('website-settings:update', 'Update website settings'),
    ('users:read', 'List and view user accounts'),
    ('users:create', 'Create user accounts'),
    ('users:invite', 'Invite or re-invite user accounts'),
    ('users:bulk-import', 'Bulk-import user accounts'),
    ('users:update-status', 'Lock or unlock user accounts'),
    ('users:reset-password', 'Reset a user password as admin'),
    ('roles:read', 'Read roles'),
    ('roles:assign', 'Assign roles to users'),
    ('permissions:read', 'Read permissions'),
    ('permissions:assign', 'Assign permissions to roles'),
    ('audit-logs:read', 'Read audit logs')
ON CONFLICT (code) DO NOTHING;

-- SUPER_ADMIN holds every seeded permission.
INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code = 'SUPER_ADMIN'
ON CONFLICT DO NOTHING;

-- Every role can sign in and manage its own profile; website settings are
-- public-read. These are own-scope rights, not business-data access.
INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN (
        'SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR', 'TEACHER',
        'TA', 'EXAMINER', 'STUDENT', 'PARENT'
    )
    AND p.code IN (
        'auth:login', 'auth:refresh', 'auth:logout',
        'profile:read', 'profile:update', 'profile:change-password',
        'website-settings:read'
    )
ON CONFLICT DO NOTHING;
