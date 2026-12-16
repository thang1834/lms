-- Parent-student links (GĐ1, API specification 2.14): a PARENT account may
-- see only the students linked here, so the link row is the authorization
-- record for every later CHILD-scope check. Links are created by staff
-- after verifying the relationship (security rules: invite code, staff
-- confirmation or an equivalent approved process); unlinking is a soft
-- delete with audit, never a hard delete, so access history stays
-- traceable. The partial unique index keeps at most one active link per
-- pair while allowing a removed link to be created again later.
CREATE TABLE parent_student_links (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID REFERENCES centers(id),
    parent_user_id UUID NOT NULL REFERENCES users(id),
    student_user_id UUID NOT NULL REFERENCES users(id),
    relationship TEXT NOT NULL
        CHECK (relationship IN ('father', 'mother', 'guardian', 'other')),
    created_by UUID REFERENCES users(id),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    deleted_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    CHECK (parent_user_id <> student_user_id)
);
CREATE UNIQUE INDEX parent_student_links_active_pair_idx
    ON parent_student_links (parent_user_id, student_user_id)
    WHERE deleted_at IS NULL;
CREATE INDEX parent_student_links_parent_idx
    ON parent_student_links (parent_user_id) WHERE deleted_at IS NULL;
CREATE INDEX parent_student_links_student_idx
    ON parent_student_links (student_user_id) WHERE deleted_at IS NULL;

-- RBAC matrix 3.1: SUPER_ADMIN and ACADEMIC_MANAGER hold
-- `parents:link-student` outright; the CLASS_COORDINATOR grant is
-- conditional (◐, own class/campus) and lands with that scope
-- enforcement, matching how earlier conditional grants were handled.
INSERT INTO permissions (code, description) VALUES
    ('parents:link-student', 'Link a parent account to student accounts')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN ('SUPER_ADMIN', 'ACADEMIC_MANAGER')
    AND p.code = 'parents:link-student'
ON CONFLICT DO NOTHING;
