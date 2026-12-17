-- Grading-assistant draft suggestions on a submission: the
-- last phase-6 teacher slice (issue #10, FR-AI-GRD-01),
-- closing the checklist the voice-note slice (0041,
-- FR-AI-GRD-02) and the whiteboard slice (0042) left open.
--
-- A grader asks the assistant to analyse one submission; the
-- provider adapter (`backend/src/grading_assistant`) returns a
-- draft feedback text, structured findings and a suggested
-- score, stored here as a `draft` that only graders in grading
-- scope can see. A teacher/TA/examiner then approves it (with
-- edits) or rejects it; only an approved suggestion reaches
-- the student (and a linked parent), and only once grades are
-- published, like the written feedback. Nothing here ever
-- writes the official score or sends anything on its own:
-- approving records the reviewed text/score on the suggestion,
-- and official grading stays the existing grade/rubric flow.
--
-- Provider: ADR-0011 settles a multi-provider adapter
-- (Gemini/Claude/custom), but the provider choice, the cost
-- ceiling and what student code may leave the system are
-- still owner decisions, so this slice ships only the
-- deterministic local analyser (`local-heuristic`): no
-- external AI API is called and no student data leaves the
-- backend. A real provider later implements the same trait
-- and adds its own `provider` value here.
--
-- `submission_version` snapshots the submission version that
-- was analysed: resubmitting bumps the version, which makes
-- older drafts stale (they can no longer be approved) and
-- hides approved suggestions written for the old content.
-- One live draft per (submission, version) keeps regenerating
-- idempotent; after a review a fresh draft may be generated.
--
-- Same tenant rules as the earlier slices (ADR-0011):
-- center_id on every row, composite foreign keys where the
-- referenced table has (id, center_id), the six ADR-0005
-- audit fields plus soft delete. Student/requester/reviewer
-- references are plain user ids validated in the service
-- (same center, grading scope); users have no (id, center_id)
-- unique key because platform accounts have a null center.
CREATE TABLE submission_grading_suggestions (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    class_id UUID NOT NULL,
    assignment_id UUID NOT NULL,
    submission_id UUID NOT NULL,
    student_id UUID NOT NULL REFERENCES users(id),
    requested_by UUID NOT NULL REFERENCES users(id),
    -- Which adapter produced the draft. Only the local
    -- deterministic analyser exists until the owner picks a
    -- real AI provider, its cost ceiling and the data rules.
    provider TEXT NOT NULL DEFAULT 'local-heuristic'
        CHECK (provider IN ('local-heuristic')),
    status TEXT NOT NULL DEFAULT 'draft'
        CHECK (status IN ('draft', 'approved', 'rejected')),
    -- Submission version the draft was generated from.
    submission_version INTEGER NOT NULL CHECK (submission_version >= 1),
    -- Suggested score on the assignment scale snapshotted in
    -- max_score; null when the submission is a link the local
    -- analyser cannot read, so no number is invented.
    suggested_score NUMERIC(6, 2)
        CHECK (suggested_score IS NULL OR suggested_score >= 0),
    max_score NUMERIC(6, 2) NOT NULL
        CHECK (max_score > 0 AND max_score <= 1000),
    draft_feedback TEXT NOT NULL
        CHECK (char_length(draft_feedback) BETWEEN 1 AND 4000),
    -- Structured findings: [{code, severity, message, line}].
    findings JSONB NOT NULL DEFAULT '[]'::jsonb
        CHECK (jsonb_typeof(findings) = 'array'),
    -- The reviewer's final text/score on approval; the draft
    -- above stays untouched so what the assistant proposed
    -- and what the human sent remain distinguishable.
    reviewed_feedback TEXT
        CHECK (reviewed_feedback IS NULL
            OR char_length(reviewed_feedback) BETWEEN 1 AND 2000),
    reviewed_score NUMERIC(6, 2)
        CHECK (reviewed_score IS NULL OR reviewed_score >= 0),
    rejection_reason TEXT
        CHECK (rejection_reason IS NULL
            OR char_length(rejection_reason) <= 1000),
    reviewed_by UUID REFERENCES users(id),
    reviewed_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    CHECK (suggested_score IS NULL OR suggested_score <= max_score),
    CHECK (reviewed_score IS NULL OR reviewed_score <= max_score),
    CHECK ((status = 'draft') = (reviewed_at IS NULL)),
    CHECK (status <> 'approved' OR reviewed_feedback IS NOT NULL),
    UNIQUE (id, center_id),
    FOREIGN KEY (class_id, center_id) REFERENCES classes (id, center_id),
    FOREIGN KEY (assignment_id, center_id)
        REFERENCES assignments (id, center_id),
    FOREIGN KEY (submission_id, center_id)
        REFERENCES assignment_submissions (id, center_id)
);
CREATE INDEX submission_grading_suggestions_submission_idx
    ON submission_grading_suggestions (submission_id, created_at)
    WHERE deleted_at IS NULL;
-- Regenerating a draft for the same submission version is
-- idempotent: at most one live draft per version.
CREATE UNIQUE INDEX submission_grading_suggestions_live_draft_idx
    ON submission_grading_suggestions (submission_id, submission_version)
    WHERE deleted_at IS NULL AND status = 'draft';

-- RBAC matrix section 3.6 (grading-suggestions rows):
-- generating and reviewing a draft follow the grading scope,
-- so grading-suggestions:create/review go to
-- ACADEMIC_MANAGER, TEACHER, TA and EXAMINER (the handler
-- narrows TEACHER/TA to assigned classes and EXAMINER to
-- assignments they are assigned to grade; SUPER_ADMIN and
-- CLASS_COORDINATOR do not grade, so they never see drafts).
-- Reading goes to the same grading scope plus STUDENT (own
-- submission) and PARENT (linked child), but students and
-- parents only ever receive approved suggestions after grades
-- are published. PLATFORM_ADMIN receives none of this:
-- suggestions are tenant data.
INSERT INTO permissions (code, description) VALUES
    ('grading-suggestions:create',
        'Generate a grading-assistant draft for a submission'),
    ('grading-suggestions:read',
        'Read grading-assistant suggestions of a submission'),
    ('grading-suggestions:review',
        'Approve or reject a grading-assistant draft')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN ('ACADEMIC_MANAGER', 'TEACHER', 'TA', 'EXAMINER')
    AND p.code IN (
        'grading-suggestions:create', 'grading-suggestions:read',
        'grading-suggestions:review'
    )
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN ('STUDENT', 'PARENT')
    AND p.code = 'grading-suggestions:read'
ON CONFLICT DO NOTHING;
