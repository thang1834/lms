-- Speaking grading / AI review registry
-- (feature 63): a per-center registry of
-- speaking rubrics (criteria with maximum
-- scores) and grading sessions. A session may
-- reference a student and a class by id, may
-- register a recording reference plus its
-- SHA-256 hash (never the recording itself),
-- and carries one integer score plus an
-- optional comment per rubric criterion; the
-- total is computed from the criterion scores.
-- Lifecycle draft / submitted / reviewed /
-- returned / cancelled.
--
-- Boundary: this slice is the in-center
-- registry and grading flow only. It performs
-- no speech recognition, calls no external AI
-- provider, stores no audio file and asserts
-- no automatic score: every score is recorded
-- by staff. Assignment rubrics, examiner
-- grading and the AI tutor keep their own
-- modules and are not duplicated here. Audit
-- rows carry statuses and counts only --
-- never names, prompts, comments, recording
-- references, hashes or scores.
--
-- Assumptions pending the owner's word: the
-- language codes, integer criterion scores,
-- criteria freezing once a rubric leaves
-- draft, student/class references stored as
-- ids without a foreign key, submit requiring
-- every criterion scored, and the roles below.
--
-- RBAC: `speaking_review:read` goes to
-- SUPER_ADMIN, ACADEMIC_MANAGER,
-- CLASS_COORDINATOR, TEACHER and EXAMINER;
-- `speaking_review:manage` goes to
-- SUPER_ADMIN, ACADEMIC_MANAGER, TEACHER and
-- EXAMINER. Handlers also require a matrix
-- role plus a center scope, so a custom role
-- holding a permission alone reaches nothing.
-- PLATFORM_ADMIN receives neither: the
-- registry is tenant data.
CREATE TABLE speaking_rubrics (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    code TEXT NOT NULL
        CHECK (char_length(code) BETWEEN 2 AND 80),
    title TEXT NOT NULL
        CHECK (char_length(title) BETWEEN 1 AND 200),
    description TEXT
        CHECK (description IS NULL
            OR char_length(description) BETWEEN 1 AND 500),
    language_code TEXT NOT NULL DEFAULT 'en'
        CHECK (language_code IN (
            'en', 'vi', 'zh', 'ja', 'ko', 'other')),
    status TEXT NOT NULL DEFAULT 'draft'
        CHECK (status IN ('draft', 'active', 'disabled')),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id)
);
CREATE UNIQUE INDEX speaking_rubrics_center_code_live_idx
    ON speaking_rubrics (center_id, code)
    WHERE deleted_at IS NULL;
CREATE INDEX speaking_rubrics_center_status_idx
    ON speaking_rubrics (center_id, status)
    WHERE deleted_at IS NULL;

CREATE TABLE speaking_rubric_criteria (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    rubric_id UUID NOT NULL,
    name TEXT NOT NULL
        CHECK (char_length(name) BETWEEN 1 AND 160),
    description TEXT
        CHECK (description IS NULL
            OR char_length(description) BETWEEN 1 AND 500),
    max_score INTEGER NOT NULL
        CHECK (max_score BETWEEN 1 AND 100),
    sort_order INTEGER NOT NULL DEFAULT 1
        CHECK (sort_order BETWEEN 1 AND 50),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    FOREIGN KEY (rubric_id, center_id)
        REFERENCES speaking_rubrics (id, center_id)
);
CREATE UNIQUE INDEX speaking_criteria_rubric_order_live_idx
    ON speaking_rubric_criteria (rubric_id, sort_order)
    WHERE deleted_at IS NULL;
CREATE INDEX speaking_criteria_rubric_idx
    ON speaking_rubric_criteria (center_id, rubric_id, sort_order)
    WHERE deleted_at IS NULL;

CREATE TABLE speaking_review_sessions (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    rubric_id UUID NOT NULL,
    title TEXT NOT NULL
        CHECK (char_length(title) BETWEEN 1 AND 200),
    prompt_text TEXT
        CHECK (prompt_text IS NULL
            OR char_length(prompt_text) BETWEEN 1 AND 2000),
    -- Optional references by id only. No foreign
    -- key: the registry must not couple its
    -- lifecycle to the student/class modules,
    -- and the display names below keep a session
    -- readable on its own.
    student_id UUID,
    student_name TEXT
        CHECK (student_name IS NULL
            OR char_length(student_name) BETWEEN 1 AND 160),
    class_id UUID,
    class_name TEXT
        CHECK (class_name IS NULL
            OR char_length(class_name) BETWEEN 1 AND 160),
    recording_reference TEXT
        CHECK (recording_reference IS NULL
            OR char_length(recording_reference) BETWEEN 1 AND 500),
    recording_hash_sha256 TEXT
        CHECK (recording_hash_sha256 IS NULL
            OR recording_hash_sha256 ~ '^[0-9a-f]{64}$'),
    duration_seconds INTEGER
        CHECK (duration_seconds IS NULL
            OR duration_seconds BETWEEN 1 AND 86400),
    status TEXT NOT NULL DEFAULT 'draft'
        CHECK (status IN (
            'draft', 'submitted', 'reviewed',
            'returned', 'cancelled')),
    overall_comment TEXT
        CHECK (overall_comment IS NULL
            OR char_length(overall_comment) BETWEEN 1 AND 2000),
    return_reason TEXT
        CHECK (return_reason IS NULL
            OR char_length(return_reason) BETWEEN 1 AND 500),
    submitted_at TIMESTAMPTZ,
    reviewed_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    CHECK ((recording_reference IS NULL)
        = (recording_hash_sha256 IS NULL)),
    CHECK (status IN ('draft', 'cancelled')
        OR submitted_at IS NOT NULL),
    CHECK (status <> 'reviewed'
        OR reviewed_at IS NOT NULL),
    CHECK (status <> 'returned'
        OR return_reason IS NOT NULL),
    FOREIGN KEY (rubric_id, center_id)
        REFERENCES speaking_rubrics (id, center_id)
);
CREATE INDEX speaking_sessions_center_status_idx
    ON speaking_review_sessions (center_id, status, created_at)
    WHERE deleted_at IS NULL;
CREATE INDEX speaking_sessions_rubric_idx
    ON speaking_review_sessions (center_id, rubric_id)
    WHERE deleted_at IS NULL;

CREATE TABLE speaking_review_scores (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    session_id UUID NOT NULL,
    criterion_id UUID NOT NULL,
    score INTEGER NOT NULL
        CHECK (score BETWEEN 0 AND 100),
    comment TEXT
        CHECK (comment IS NULL
            OR char_length(comment) BETWEEN 1 AND 1000),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    FOREIGN KEY (session_id, center_id)
        REFERENCES speaking_review_sessions (id, center_id),
    FOREIGN KEY (criterion_id, center_id)
        REFERENCES speaking_rubric_criteria (id, center_id)
);
-- One live score per criterion of a session;
-- the score never exceeds the criterion
-- maximum, enforced by the service under the
-- session lock.
CREATE UNIQUE INDEX speaking_scores_session_criterion_live_idx
    ON speaking_review_scores (session_id, criterion_id)
    WHERE deleted_at IS NULL;
CREATE INDEX speaking_scores_session_idx
    ON speaking_review_scores (center_id, session_id)
    WHERE deleted_at IS NULL;

INSERT INTO permissions (code, description) VALUES
    ('speaking_review:read',
     'Read speaking rubrics, grading sessions, criterion scores and summary'),
    ('speaking_review:manage',
     'Manage speaking rubrics and criteria, grade sessions, submit, review, return and cancel')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r
JOIN permissions p ON p.code = 'speaking_review:read'
WHERE r.code IN (
    'SUPER_ADMIN', 'ACADEMIC_MANAGER',
    'CLASS_COORDINATOR', 'TEACHER', 'EXAMINER')
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r
JOIN permissions p ON p.code = 'speaking_review:manage'
WHERE r.code IN (
    'SUPER_ADMIN', 'ACADEMIC_MANAGER',
    'TEACHER', 'EXAMINER')
ON CONFLICT DO NOTHING;
