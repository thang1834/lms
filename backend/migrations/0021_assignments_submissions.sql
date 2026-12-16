-- Class assignments, student submissions and grading: phase-4
-- learning-portal slice (issue #8, assignment -> submit -> grade ->
-- published score; video/Q&A/code-editor/file-upload are later
-- slices of the same issue).
--
-- Same tenant rules as classes/enrollments/attendance (ADR-0011):
-- every row carries center_id, deletes are soft, and composite
-- foreign keys stop an assignment/submission from pointing at
-- another center's class or assignment. The student/creator/grader
-- references are plain user ids validated in the service (same
-- center, role and class scope); users have no (id, center_id)
-- unique key to reference compositely because platform accounts
-- have a null center.
--
-- One live submission per (assignment, student) is enforced by the
-- partial unique index below. Resubmitting updates that row,
-- increments `version`, refreshes `submitted_at`/`is_late` and
-- clears any previous grade, so a stale score never survives new
-- content; the audit log keeps the submit/resubmit/grade history.
-- Scores are NUMERIC with two decimals; the service rejects a
-- score above the assignment's max_score before writing, and the
-- CHECK constraints keep the stored range sane regardless.
-- `grades_published` gates student visibility: an unpublished score
-- is never returned to STUDENT (RBAC matrix 3.6).
CREATE TABLE assignments (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    class_id UUID NOT NULL,
    title TEXT NOT NULL,
    description TEXT,
    status TEXT NOT NULL DEFAULT 'published'
        CHECK (status IN ('draft', 'published')),
    max_score NUMERIC(6, 2) NOT NULL DEFAULT 10
        CHECK (max_score > 0 AND max_score <= 1000),
    due_at TIMESTAMPTZ,
    allow_late BOOLEAN NOT NULL DEFAULT true,
    grades_published BOOLEAN NOT NULL DEFAULT false,
    grades_published_at TIMESTAMPTZ,
    created_by UUID REFERENCES users(id),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    deleted_at TIMESTAMPTZ,
    CHECK (grades_published OR grades_published_at IS NULL),
    UNIQUE (id, center_id),
    FOREIGN KEY (class_id, center_id) REFERENCES classes (id, center_id)
);
CREATE INDEX assignments_class_idx
    ON assignments (class_id, status, due_at) WHERE deleted_at IS NULL;
CREATE INDEX assignments_center_idx
    ON assignments (center_id, created_at) WHERE deleted_at IS NULL;

CREATE TABLE assignment_submissions (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    class_id UUID NOT NULL,
    assignment_id UUID NOT NULL,
    student_id UUID NOT NULL REFERENCES users(id),
    content_text TEXT,
    content_url TEXT,
    version INTEGER NOT NULL DEFAULT 1 CHECK (version >= 1),
    is_late BOOLEAN NOT NULL DEFAULT false,
    submitted_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    score NUMERIC(6, 2) CHECK (score IS NULL OR score >= 0),
    feedback TEXT,
    graded_by UUID REFERENCES users(id),
    graded_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    deleted_at TIMESTAMPTZ,
    CHECK (content_text IS NOT NULL OR content_url IS NOT NULL),
    CHECK ((score IS NULL) = (graded_at IS NULL)),
    UNIQUE (id, center_id),
    FOREIGN KEY (class_id, center_id) REFERENCES classes (id, center_id),
    FOREIGN KEY (assignment_id, center_id)
        REFERENCES assignments (id, center_id)
);
CREATE UNIQUE INDEX assignment_submissions_assignment_student_live_idx
    ON assignment_submissions (assignment_id, student_id)
    WHERE deleted_at IS NULL;
CREATE INDEX assignment_submissions_class_student_idx
    ON assignment_submissions (class_id, student_id)
    WHERE deleted_at IS NULL;

-- RBAC matrix section 3.6. Assignment read goes to SUPER_ADMIN,
-- ACADEMIC_MANAGER, CLASS_COORDINATOR, TEACHER, TA and STUDENT
-- (the handler narrows TEACHER/TA to classes they teach or assist
-- and STUDENT to classes they are actively enrolled in, published
-- assignments only; PARENT child scope waits for its own slice).
-- Create/update go to SUPER_ADMIN, ACADEMIC_MANAGER and TEACHER
-- (own classes; the TA draft-proposal flow of the matrix waits for
-- its slice, so TA is not granted write yet). Submitting is
-- STUDENT-only (own, actively enrolled). Submission read goes to
-- staff (TEACHER/TA narrowed to assigned classes) and STUDENT for
-- their own submission only. Grading goes to ACADEMIC_MANAGER,
-- TEACHER and TA (TA grading the assisted class is settled in
-- ADR-0011); publishing grades stays ACADEMIC_MANAGER/TEACHER per
-- the matrix, so TA grades but never publishes. Gradebook read
-- goes to SUPER_ADMIN, ACADEMIC_MANAGER, CLASS_COORDINATOR,
-- TEACHER, TA and STUDENT (own published scores only).
-- PLATFORM_ADMIN receives none of these: assignments are tenant data.
INSERT INTO permissions (code, description) VALUES
    ('assignments:read', 'List class assignments'),
    ('assignments:create', 'Create class assignments'),
    ('assignments:update', 'Update class assignments'),
    ('submissions:create', 'Submit assignment work as a student'),
    ('submissions:read', 'View assignment submissions'),
    ('grades:update', 'Grade assignment submissions'),
    ('grades:publish', 'Publish assignment grades to students'),
    ('gradebook:read', 'View the class gradebook')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN (
        'SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR',
        'TEACHER', 'TA', 'STUDENT'
    )
    AND p.code IN ('assignments:read', 'gradebook:read')
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN ('SUPER_ADMIN', 'ACADEMIC_MANAGER', 'TEACHER')
    AND p.code IN ('assignments:create', 'assignments:update')
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code = 'STUDENT'
    AND p.code = 'submissions:create'
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN (
        'SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR',
        'TEACHER', 'TA', 'STUDENT'
    )
    AND p.code = 'submissions:read'
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN ('ACADEMIC_MANAGER', 'TEACHER', 'TA')
    AND p.code = 'grades:update'
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN ('ACADEMIC_MANAGER', 'TEACHER')
    AND p.code = 'grades:publish'
ON CONFLICT DO NOTHING;
