-- Teacher-class matching (phase 3, feature 65):
-- deterministic candidate ranking for planned/ongoing
-- classes plus the competency profiles the ranking
-- needs. A competency row says one TEACHER/TA can
-- teach one subject at a proficiency level, with a
-- weekly load cap (sessions and hours) and an
-- optional preferred campus. Applying a match writes
-- classes.teacher_id / assistant_id, propagates to
-- the class's future scheduled sessions, and records
-- one teacher_matching_assignments history row with
-- the score snapshot, all in one transaction.
--
-- The ranking itself is computed on read from live
-- data (competencies, weekly availability slots from
-- 0039, class_sessions, approved leave_requests from
-- 0078, prior classes of the same course/subject);
-- only the applied assignment is stored. Composite
-- foreign keys stop a competency or assignment from
-- pointing at another center's subject, campus or
-- class. Teacher references are plain user ids
-- validated in the service (same center, active,
-- TEACHER/TA role), like classes.teacher_id.
--
-- Boundary: no automatic assignment, no timetable
-- generation or rescheduling to fit a teacher, no
-- salary/payroll effect and no notification fan-out
-- in this slice; a manager always confirms the pick.
--
-- Assumptions pending the owner's word: the
-- proficiency allowlist and score weights
-- (competency 35, availability 25, load 20, campus
-- preference 10, prior experience 10), the default
-- weekly cap (20 sessions / 40 hours) when no
-- competency row exists, load measured over the next
-- 7 days excluding the target class, availability
-- read in Asia/Ho_Chi_Minh local time, assigning
-- propagates to future scheduled sessions only, and
-- CLASS_COORDINATOR reads the matching board but
-- never applies an assignment.
--
-- RBAC: `teacher-matching:read` (competencies,
-- matchable classes, candidate ranking, summary,
-- assignment history) goes to SUPER_ADMIN,
-- ACADEMIC_MANAGER and CLASS_COORDINATOR;
-- `teacher-matching:manage` (competency CRUD and
-- applying an assignment) goes to SUPER_ADMIN and
-- ACADEMIC_MANAGER. Handlers also require a matrix
-- role plus a center scope, so a custom role holding
-- a permission alone reaches nothing.
-- PLATFORM_ADMIN receives none of them: staffing is
-- tenant business data.
CREATE TABLE teacher_competencies (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    teacher_id UUID NOT NULL REFERENCES users(id),
    subject_id UUID NOT NULL,
    proficiency_level TEXT NOT NULL
        CHECK (proficiency_level IN (
            'beginner', 'intermediate', 'advanced', 'expert')),
    years_experience INTEGER
        CHECK (years_experience IS NULL
            OR years_experience BETWEEN 0 AND 60),
    max_weekly_sessions INTEGER NOT NULL DEFAULT 20
        CHECK (max_weekly_sessions BETWEEN 1 AND 40),
    max_weekly_hours INTEGER NOT NULL DEFAULT 40
        CHECK (max_weekly_hours BETWEEN 1 AND 80),
    preferred_campus_id UUID,
    note TEXT
        CHECK (note IS NULL OR char_length(note) <= 500),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    FOREIGN KEY (subject_id, center_id)
        REFERENCES subjects (id, center_id),
    FOREIGN KEY (preferred_campus_id, center_id)
        REFERENCES campuses (id, center_id)
);
-- One live competency profile per teacher and subject:
-- the database-level guard behind the handler's
-- duplicate check.
CREATE UNIQUE INDEX teacher_competencies_teacher_subject_live_idx
    ON teacher_competencies (center_id, teacher_id, subject_id)
    WHERE deleted_at IS NULL;
CREATE INDEX teacher_competencies_center_subject_idx
    ON teacher_competencies (center_id, subject_id)
    WHERE deleted_at IS NULL;
CREATE INDEX teacher_competencies_center_teacher_idx
    ON teacher_competencies (center_id, teacher_id)
    WHERE deleted_at IS NULL;

CREATE TABLE teacher_matching_assignments (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    class_id UUID NOT NULL,
    user_id UUID NOT NULL REFERENCES users(id),
    assignment_role TEXT NOT NULL
        CHECK (assignment_role IN ('teacher', 'assistant')),
    previous_user_id UUID REFERENCES users(id),
    -- Deterministic matching score at apply time,
    -- 0-100, with its component breakdown snapshot.
    score INTEGER NOT NULL CHECK (score BETWEEN 0 AND 100),
    score_breakdown JSONB NOT NULL DEFAULT '{}'::jsonb,
    note TEXT
        CHECK (note IS NULL OR char_length(note) <= 500),
    assigned_by UUID REFERENCES users(id),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    CHECK (previous_user_id IS NULL OR previous_user_id <> user_id),
    UNIQUE (id, center_id),
    FOREIGN KEY (class_id, center_id)
        REFERENCES classes (id, center_id)
);
CREATE INDEX teacher_matching_assignments_center_created_idx
    ON teacher_matching_assignments (center_id, created_at DESC)
    WHERE deleted_at IS NULL;
CREATE INDEX teacher_matching_assignments_center_class_idx
    ON teacher_matching_assignments (center_id, class_id, created_at DESC)
    WHERE deleted_at IS NULL;
CREATE INDEX teacher_matching_assignments_center_user_idx
    ON teacher_matching_assignments (center_id, user_id, created_at DESC)
    WHERE deleted_at IS NULL;

INSERT INTO permissions (code, description) VALUES
    ('teacher-matching:read',
     'View teacher competencies, matchable classes, candidate rankings, the matching summary and assignment history of the center'),
    ('teacher-matching:manage',
     'Manage teacher competency profiles and apply a teacher/assistant assignment to a class')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r
JOIN permissions p ON p.code = 'teacher-matching:read'
WHERE r.code IN (
    'SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR')
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r
JOIN permissions p ON p.code = 'teacher-matching:manage'
WHERE r.code IN ('SUPER_ADMIN', 'ACADEMIC_MANAGER')
ON CONFLICT DO NOTHING;
