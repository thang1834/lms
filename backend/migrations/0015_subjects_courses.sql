-- Subjects and courses: phase-2 academic master data (issue #5).
--
-- Same tenant rules as campuses/rooms (ADR-0011): every row carries
-- center_id, deletes are soft, codes are unique among live rows of the
-- center, and courses reference subjects through a composite foreign
-- key so a course can never point at another center's subject.
-- Tuition is integer VND (never float, api-specification section 1.5);
-- it is a reference price for the catalog, billing computes the real
-- charge later. Course status follows the publish workflow of RBAC
-- matrix 3.2: draft -> published -> archived.
CREATE TABLE subjects (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    code TEXT NOT NULL,
    name TEXT NOT NULL,
    description TEXT,
    status TEXT NOT NULL DEFAULT 'active'
        CHECK (status IN ('active', 'inactive')),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    deleted_at TIMESTAMPTZ,
    UNIQUE (id, center_id)
);
CREATE UNIQUE INDEX subjects_center_code_live_idx
    ON subjects (center_id, code) WHERE deleted_at IS NULL;
CREATE INDEX subjects_center_status_idx
    ON subjects (center_id, status) WHERE deleted_at IS NULL;

CREATE TABLE courses (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    subject_id UUID NOT NULL,
    code TEXT NOT NULL,
    name TEXT NOT NULL,
    description TEXT,
    target_audience TEXT NOT NULL DEFAULT 'all'
        CHECK (target_audience IN (
            'children', 'students', 'working_learners', 'all'
        )),
    min_age INTEGER CHECK (min_age BETWEEN 3 AND 100),
    max_age INTEGER CHECK (max_age BETWEEN 3 AND 100),
    total_sessions INTEGER NOT NULL DEFAULT 1
        CHECK (total_sessions BETWEEN 1 AND 500),
    session_duration_minutes INTEGER NOT NULL DEFAULT 90
        CHECK (session_duration_minutes BETWEEN 15 AND 480),
    tuition_fee_vnd BIGINT NOT NULL DEFAULT 0
        CHECK (tuition_fee_vnd BETWEEN 0 AND 1000000000000),
    status TEXT NOT NULL DEFAULT 'draft'
        CHECK (status IN ('draft', 'published', 'archived')),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    deleted_at TIMESTAMPTZ,
    CHECK (min_age IS NULL OR max_age IS NULL OR min_age <= max_age),
    FOREIGN KEY (subject_id, center_id) REFERENCES subjects (id, center_id)
);
CREATE UNIQUE INDEX courses_center_code_live_idx
    ON courses (center_id, code) WHERE deleted_at IS NULL;
CREATE INDEX courses_center_subject_idx
    ON courses (center_id, subject_id) WHERE deleted_at IS NULL;
CREATE INDEX courses_center_status_idx
    ON courses (center_id, status) WHERE deleted_at IS NULL;

-- RBAC matrix section 3.2. Subjects are readable by every center role
-- (the handler narrows non-staff callers to active subjects); subject
-- create/update/delete go to SUPER_ADMIN and ACADEMIC_MANAGER. Courses
-- are readable by every center role, with EXAMINER/STUDENT/PARENT
-- narrowed to published courses in the handler; create/update/publish
-- go to SUPER_ADMIN and ACADEMIC_MANAGER (TEACHER draft authoring waits
-- for course assignment scope). PLATFORM_ADMIN receives none of these:
-- the catalog is tenant business data.
INSERT INTO permissions (code, description) VALUES
    ('subjects:read', 'List and view subjects'),
    ('subjects:create', 'Create subjects'),
    ('subjects:update', 'Update subjects'),
    ('subjects:delete', 'Soft-delete subjects'),
    ('courses:read', 'List and view courses'),
    ('courses:create', 'Create courses'),
    ('courses:update', 'Update courses'),
    ('courses:delete', 'Soft-delete courses'),
    ('courses:publish', 'Publish courses')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN (
        'SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR',
        'TEACHER', 'TA', 'EXAMINER', 'STUDENT', 'PARENT'
    )
    AND p.code IN ('subjects:read', 'courses:read')
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN ('SUPER_ADMIN', 'ACADEMIC_MANAGER')
    AND p.code IN (
        'subjects:create', 'subjects:update', 'subjects:delete',
        'courses:create', 'courses:update', 'courses:delete',
        'courses:publish'
    )
ON CONFLICT DO NOTHING;
