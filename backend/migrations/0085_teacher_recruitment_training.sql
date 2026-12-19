-- Teacher recruitment and training (phase 9, feature 56,
-- issue #35): a candidate pipeline per center, scored
-- interview/demo evaluations, and an onboarding training
-- plan for hired candidates.
--
-- Boundary, stated plainly: backend only, no web UI in
-- this slice. Hiring a candidate does not create a user
-- account, assign classes, set pay or send any message;
-- account creation stays in the admin user flow and
-- payroll in its own module. No CV file, identity
-- document or external job-board integration is stored.
--
-- Assumptions pending the owner's word: the stage list
-- and forward-only transitions (rejected/withdrawn may
-- reopen to applied, hired is terminal), one live
-- candidate per email per center, evaluation score
-- 0-100, training items only for hired candidates, and
-- the role grants below.
--
-- RBAC: `teacher-recruitment:read` goes to SUPER_ADMIN,
-- ACADEMIC_MANAGER and CLASS_COORDINATOR (whole center);
-- `teacher-recruitment:manage` is SUPER_ADMIN and
-- ACADEMIC_MANAGER only. Candidate contact details are
-- hiring data, so TEACHER/TA/EXAMINER/STUDENT/PARENT and
-- PLATFORM_ADMIN receive none. Handlers also require a
-- matrix role plus a center scope, so a custom role
-- holding a permission alone reaches nothing.
CREATE TABLE teacher_candidates (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    full_name TEXT NOT NULL
        CHECK (char_length(full_name) BETWEEN 1 AND 200),
    email TEXT NOT NULL
        CHECK (char_length(email) BETWEEN 3 AND 320),
    phone TEXT
        CHECK (phone IS NULL OR char_length(phone) BETWEEN 1 AND 32),
    -- Free-text teaching subject/specialty label.
    subject TEXT NOT NULL
        CHECK (char_length(subject) BETWEEN 1 AND 200),
    target_role TEXT NOT NULL DEFAULT 'teacher'
        CHECK (target_role IN ('teacher', 'teaching_assistant', 'examiner')),
    source TEXT NOT NULL DEFAULT 'other'
        CHECK (source IN (
            'referral', 'job_board', 'website',
            'walk_in', 'agency', 'other')),
    stage TEXT NOT NULL DEFAULT 'applied'
        CHECK (stage IN (
            'applied', 'screening', 'interview',
            'demo_lesson', 'offer', 'hired',
            'rejected', 'withdrawn')),
    note TEXT
        CHECK (note IS NULL OR char_length(note) BETWEEN 1 AND 2000),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id)
);
-- One live candidate per email per center: a returning
-- applicant reopens the existing row instead of a copy.
CREATE UNIQUE INDEX teacher_candidates_email_live_idx
    ON teacher_candidates (center_id, lower(email))
    WHERE deleted_at IS NULL;
CREATE INDEX teacher_candidates_center_stage_idx
    ON teacher_candidates (center_id, stage, created_at DESC)
    WHERE deleted_at IS NULL;

CREATE TABLE teacher_candidate_evaluations (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL,
    candidate_id UUID NOT NULL,
    kind TEXT NOT NULL
        CHECK (kind IN ('interview', 'demo_lesson', 'document_review')),
    -- Whole score 0-100, never a float.
    score INTEGER NOT NULL CHECK (score BETWEEN 0 AND 100),
    recommendation TEXT NOT NULL
        CHECK (recommendation IN ('advance', 'hold', 'reject')),
    note TEXT
        CHECK (note IS NULL OR char_length(note) BETWEEN 1 AND 2000),
    evaluator_user_id UUID REFERENCES users(id),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    FOREIGN KEY (candidate_id, center_id)
        REFERENCES teacher_candidates(id, center_id),
    UNIQUE (id, center_id)
);
CREATE INDEX teacher_candidate_evaluations_candidate_idx
    ON teacher_candidate_evaluations (center_id, candidate_id, created_at DESC)
    WHERE deleted_at IS NULL;

CREATE TABLE teacher_training_items (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL,
    candidate_id UUID NOT NULL,
    title TEXT NOT NULL
        CHECK (char_length(title) BETWEEN 1 AND 200),
    category TEXT NOT NULL DEFAULT 'onboarding'
        CHECK (category IN (
            'onboarding', 'pedagogy', 'product', 'safety', 'other')),
    due_date DATE,
    status TEXT NOT NULL DEFAULT 'open'
        CHECK (status IN ('open', 'completed', 'cancelled')),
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
    FOREIGN KEY (candidate_id, center_id)
        REFERENCES teacher_candidates(id, center_id),
    CHECK ((status = 'completed')
        = (completed_by IS NOT NULL AND completed_at IS NOT NULL)),
    UNIQUE (id, center_id)
);
CREATE INDEX teacher_training_items_candidate_idx
    ON teacher_training_items (center_id, candidate_id, status, due_date)
    WHERE deleted_at IS NULL;

INSERT INTO permissions (code, description) VALUES
    ('teacher-recruitment:read',
     'View teacher candidates, evaluations, training plans and summary'),
    ('teacher-recruitment:manage',
     'Manage teacher candidates, evaluations and training plans')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN ('SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR')
    AND p.code = 'teacher-recruitment:read'
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN ('SUPER_ADMIN', 'ACADEMIC_MANAGER')
    AND p.code = 'teacher-recruitment:manage'
ON CONFLICT DO NOTHING;
