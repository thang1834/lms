-- Personalized learning paths (phase 4, feature 57):
-- one ordered plan per student, built from steps that
-- reference a course, subject, assignment or quiz of
-- the same center (or a free-form custom step), with
-- per-step progress and a deterministic next-step
-- recommendation computed from step order, status and
-- due dates.
--
-- Boundary, stated plainly: backend only, no web UI in
-- this slice. No external AI provider is called and no
-- model generates the plan: staff author the steps and
-- the recommendation is a fixed rule (earliest overdue
-- step, else earliest in-progress, else earliest not
-- started). Completing a step does not submit an
-- assignment, sit a quiz, change a grade or enroll the
-- student anywhere; those stay in their own modules.
-- The polymorphic step reference carries no foreign
-- key, so handlers verify the referenced row exists in
-- the caller's center before writing.
--
-- Assumptions pending the owner's word: the path and
-- step status lists and transitions, one live path
-- title per student, one live step per position and
-- per referenced item in a path, mastery score 0-100,
-- and the role grants below (TEACHER reads/manages the
-- whole center for now, STUDENT only their own paths
-- and step progress, PARENT receives nothing yet).
--
-- RBAC: `learning-paths:read` goes to SUPER_ADMIN,
-- ACADEMIC_MANAGER, CLASS_COORDINATOR, TEACHER (whole
-- center) and STUDENT (own paths only, narrowed in the
-- handler); `learning-paths:manage` is SUPER_ADMIN,
-- ACADEMIC_MANAGER, CLASS_COORDINATOR and TEACHER;
-- `learning-paths:progress` adds STUDENT for updating
-- status/mastery/note on their own steps. TA, EXAMINER,
-- PARENT and PLATFORM_ADMIN receive none. Handlers also
-- require a matrix role plus a center scope, so a
-- custom role holding a permission alone reaches
-- nothing.
CREATE TABLE learning_paths (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    student_user_id UUID NOT NULL REFERENCES users(id),
    subject_id UUID,
    title TEXT NOT NULL
        CHECK (char_length(title) BETWEEN 1 AND 200),
    goal TEXT
        CHECK (goal IS NULL OR char_length(goal) BETWEEN 1 AND 1000),
    status TEXT NOT NULL DEFAULT 'draft'
        CHECK (status IN ('draft', 'active', 'completed', 'archived')),
    target_date DATE,
    note TEXT
        CHECK (note IS NULL OR char_length(note) BETWEEN 1 AND 2000),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    FOREIGN KEY (subject_id, center_id)
        REFERENCES subjects(id, center_id),
    UNIQUE (id, center_id)
);
-- One live path title per student: re-planning edits
-- the existing path instead of a same-named copy.
CREATE UNIQUE INDEX learning_paths_student_title_live_idx
    ON learning_paths (center_id, student_user_id, lower(title))
    WHERE deleted_at IS NULL;
CREATE INDEX learning_paths_center_status_idx
    ON learning_paths (center_id, status, created_at DESC)
    WHERE deleted_at IS NULL;
CREATE INDEX learning_paths_student_idx
    ON learning_paths (center_id, student_user_id, status)
    WHERE deleted_at IS NULL;

CREATE TABLE learning_path_steps (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL,
    path_id UUID NOT NULL,
    position INTEGER NOT NULL CHECK (position BETWEEN 1 AND 1000),
    kind TEXT NOT NULL
        CHECK (kind IN ('course', 'subject', 'assignment', 'quiz', 'custom')),
    -- Referenced course/subject/assignment/quiz id in
    -- the same center, verified by the handler; custom
    -- steps reference nothing.
    reference_id UUID,
    title TEXT NOT NULL
        CHECK (char_length(title) BETWEEN 1 AND 200),
    description TEXT
        CHECK (description IS NULL
            OR char_length(description) BETWEEN 1 AND 2000),
    status TEXT NOT NULL DEFAULT 'not_started'
        CHECK (status IN (
            'not_started', 'in_progress', 'completed', 'skipped')),
    -- Whole mastery score 0-100, never a float.
    mastery_score INTEGER
        CHECK (mastery_score IS NULL
            OR mastery_score BETWEEN 0 AND 100),
    due_date DATE,
    completed_by UUID REFERENCES users(id),
    completed_at TIMESTAMPTZ,
    note TEXT
        CHECK (note IS NULL OR char_length(note) BETWEEN 1 AND 2000),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    FOREIGN KEY (path_id, center_id)
        REFERENCES learning_paths(id, center_id),
    CHECK ((kind = 'custom') = (reference_id IS NULL)),
    CHECK ((status = 'completed')
        = (completed_by IS NOT NULL AND completed_at IS NOT NULL)),
    UNIQUE (id, center_id)
);
CREATE UNIQUE INDEX learning_path_steps_position_live_idx
    ON learning_path_steps (path_id, position)
    WHERE deleted_at IS NULL;
CREATE UNIQUE INDEX learning_path_steps_reference_live_idx
    ON learning_path_steps (path_id, kind, reference_id)
    WHERE deleted_at IS NULL AND reference_id IS NOT NULL;
CREATE INDEX learning_path_steps_path_idx
    ON learning_path_steps (center_id, path_id, position)
    WHERE deleted_at IS NULL;

INSERT INTO permissions (code, description) VALUES
    ('learning-paths:read',
     'View personalized learning paths, steps and next-step recommendation'),
    ('learning-paths:manage',
     'Manage personalized learning paths and their steps'),
    ('learning-paths:progress',
     'Update learning path step progress')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN ('SUPER_ADMIN', 'ACADEMIC_MANAGER',
                 'CLASS_COORDINATOR', 'TEACHER', 'STUDENT')
    AND p.code = 'learning-paths:read'
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN ('SUPER_ADMIN', 'ACADEMIC_MANAGER',
                 'CLASS_COORDINATOR', 'TEACHER')
    AND p.code = 'learning-paths:manage'
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN ('SUPER_ADMIN', 'ACADEMIC_MANAGER',
                 'CLASS_COORDINATOR', 'TEACHER', 'STUDENT')
    AND p.code = 'learning-paths:progress'
ON CONFLICT DO NOTHING;
