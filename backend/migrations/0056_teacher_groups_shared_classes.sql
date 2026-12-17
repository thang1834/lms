-- Teacher groups and shared classes (feature 96, issue
-- #168, phase 9).
--
-- A teacher group is a subject/department group inside one
-- center: the creator becomes its first `owner`, owners and
-- `admin` members invite colleagues, and any teacher of the
-- center may send a join request that an owner/admin (or the
-- academic manager) approves or rejects. Invitations and
-- join requests share one table (`kind` distinguishes them)
-- with a pending -> accepted/approved/rejected/declined
-- lifecycle; at most one pending row per group and user.
--
-- A shared class grants one colleague an in-class access
-- level (`view`, `grade`, `admin`) on one class, optionally
-- recorded as granted through a teacher group. The level is
-- scoped to that class only and never widens center-wide
-- permissions (RBAC matrix, features 92-103): `view` opens
-- the class and its assignment list, `grade` additionally
-- opens the submission sheet and grading, `admin`
-- additionally manages the shared teachers of that class.
-- Leaving or being removed from a group soft-deletes only
-- the membership row: classes, assignments, grades and
-- shared-class grants sourced from the group stay untouched,
-- so no class data is lost when a teacher leaves a group.
--
-- Tenant isolation (ADR-0011): every row carries center_id,
-- group/class/subject references are composite foreign keys,
-- and user references are plain ids validated in the handler
-- (same center, active, TEACHER/ACADEMIC_MANAGER) because
-- users have no (id, center_id) unique key (platform
-- accounts have a null center). Cross-center sharing is not
-- opened in this slice.
--
-- RBAC (planned permissions for feature 96): read goes to
-- SUPER_ADMIN (oversight), ACADEMIC_MANAGER and TEACHER;
-- create/invite/approve go to ACADEMIC_MANAGER and TEACHER
-- (the handler further narrows invite/approve and member
-- management to group owners/admins or the academic
-- manager). Shared-class read mirrors group read; managing
-- shared teachers goes to ACADEMIC_MANAGER (whole center)
-- and TEACHER (only the class main teacher or an in-class
-- `admin` holder). TA, EXAMINER, CLASS_COORDINATOR, STUDENT,
-- PARENT and PLATFORM_ADMIN receive none of these.
CREATE TABLE teacher_groups (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    subject_id UUID,
    name TEXT NOT NULL CHECK (char_length(name) BETWEEN 2 AND 120),
    description TEXT CHECK (
        description IS NULL OR char_length(description) <= 1000
    ),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    FOREIGN KEY (subject_id, center_id)
        REFERENCES subjects (id, center_id)
);
CREATE UNIQUE INDEX teacher_groups_live_name_idx
    ON teacher_groups (center_id, lower(name))
    WHERE deleted_at IS NULL;
CREATE INDEX teacher_groups_center_idx
    ON teacher_groups (center_id, subject_id)
    WHERE deleted_at IS NULL;

CREATE TABLE teacher_group_members (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    group_id UUID NOT NULL,
    user_id UUID NOT NULL REFERENCES users(id),
    role_in_group TEXT NOT NULL DEFAULT 'member'
        CHECK (role_in_group IN ('owner', 'admin', 'member')),
    joined_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    FOREIGN KEY (group_id, center_id)
        REFERENCES teacher_groups (id, center_id)
);
CREATE UNIQUE INDEX teacher_group_members_live_idx
    ON teacher_group_members (group_id, user_id)
    WHERE deleted_at IS NULL;
CREATE INDEX teacher_group_members_user_idx
    ON teacher_group_members (center_id, user_id)
    WHERE deleted_at IS NULL;

CREATE TABLE teacher_group_requests (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    group_id UUID NOT NULL,
    user_id UUID NOT NULL REFERENCES users(id),
    kind TEXT NOT NULL CHECK (kind IN ('invite', 'join_request')),
    status TEXT NOT NULL DEFAULT 'pending'
        CHECK (status IN (
            'pending', 'accepted', 'approved', 'rejected', 'declined'
        )),
    message TEXT CHECK (message IS NULL OR char_length(message) <= 500),
    decided_by UUID REFERENCES users(id),
    decided_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    FOREIGN KEY (group_id, center_id)
        REFERENCES teacher_groups (id, center_id)
);
CREATE UNIQUE INDEX teacher_group_requests_pending_idx
    ON teacher_group_requests (group_id, user_id)
    WHERE deleted_at IS NULL AND status = 'pending';
CREATE INDEX teacher_group_requests_user_idx
    ON teacher_group_requests (center_id, user_id, status)
    WHERE deleted_at IS NULL;
CREATE INDEX teacher_group_requests_group_idx
    ON teacher_group_requests (group_id, status)
    WHERE deleted_at IS NULL;

CREATE TABLE shared_class_teachers (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    class_id UUID NOT NULL,
    user_id UUID NOT NULL REFERENCES users(id),
    access_level TEXT NOT NULL
        CHECK (access_level IN ('view', 'grade', 'admin')),
    group_id UUID,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    FOREIGN KEY (class_id, center_id)
        REFERENCES classes (id, center_id),
    FOREIGN KEY (group_id, center_id)
        REFERENCES teacher_groups (id, center_id)
);
CREATE UNIQUE INDEX shared_class_teachers_live_idx
    ON shared_class_teachers (class_id, user_id)
    WHERE deleted_at IS NULL;
CREATE INDEX shared_class_teachers_user_idx
    ON shared_class_teachers (center_id, user_id)
    WHERE deleted_at IS NULL;

INSERT INTO permissions (code, description) VALUES
    ('teacher-groups:read', 'View teacher groups and shared classes'),
    ('teacher-groups:create', 'Create teacher groups'),
    ('teacher-groups:invite', 'Invite colleagues to a teacher group'),
    ('teacher-groups:approve', 'Approve join requests and manage group members'),
    ('shared-classes:read', 'View classes shared with the caller'),
    ('shared-classes:manage', 'Grant in-class access to colleagues')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN ('SUPER_ADMIN', 'ACADEMIC_MANAGER', 'TEACHER')
    AND p.code IN ('teacher-groups:read', 'shared-classes:read')
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN ('ACADEMIC_MANAGER', 'TEACHER')
    AND p.code IN (
        'teacher-groups:create', 'teacher-groups:invite',
        'teacher-groups:approve', 'shared-classes:manage'
    )
ON CONFLICT DO NOTHING;
