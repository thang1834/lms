-- Course gradebook weight configuration with a proposal/approval
-- flow: phase-4 learning-portal slice (issue #8, the
-- `gradebook:configure` row of RBAC matrix 3.6 after assignments,
-- rubrics, the Q&A inbox, the weighted gradebook and examiner
-- grading in 0021-0028).
--
-- `gradebook_configs` holds the approved component weights of one
-- course (architecture section 12): attendance 10, homework 30,
-- midterm 20 and final project 40 by default, integer percents
-- summing to exactly 100. A course without a row reads as those
-- defaults; the row only appears once a proposal is approved.
-- `gradebook_config_proposals` is the four-eyes flow around it:
-- a TEACHER proposes weights for a course they teach (through a
-- class of the course they teach or assist), an ACADEMIC_MANAGER
-- or SUPER_ADMIN of the center approves or rejects, and the
-- proposer never reviews their own proposal. Approving applies
-- the weights to `gradebook_configs` in the same transaction;
-- rejecting keeps the current configuration untouched and stores
-- the mandatory rejection reason. At most one proposal per course
-- may be pending: a new proposal while one waits answers 409
-- GRADEBOOK_CONFIG_PROPOSAL_PENDING instead of replacing it, so a
-- pending decision is never silently overwritten.
--
-- Both tables carry center_id and composite foreign keys stop
-- them from pointing at another center's course (or, for the
-- config's source proposal, another center's proposal). The
-- proposer/reviewer references are plain user ids validated in
-- the service, like graded_by on assignment_submissions: users
-- have no (id, center_id) unique key because platform accounts
-- have a null center. The CHECK constraints keep every stored
-- weight an integer percent between 0 and 100 with a total of
-- exactly 100, whatever the service validated.
--
-- This slice stores and governs the configuration only. The
-- class gradebook keeps averaging assignment cells by
-- `assignments.weight` (migration 0027): attendance, midterm and
-- final-project component scores do not exist yet, so no
-- component formula is invented here.
--
-- RBAC matrix section 3.6 grants `gradebook:configure` to
-- SUPER_ADMIN (scoped), ACADEMIC_MANAGER (whole center) and
-- TEACHER (own courses); every other role, PLATFORM_ADMIN
-- included, receives nothing: gradebook configuration is tenant
-- data. The handlers narrow TEACHER to courses of classes they
-- teach or assist and answer COURSE_NOT_FOUND outside that
-- scope, and only ACADEMIC_MANAGER/SUPER_ADMIN review proposals.
CREATE TABLE gradebook_config_proposals (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    course_id UUID NOT NULL,
    attendance_weight INTEGER NOT NULL
        CHECK (attendance_weight BETWEEN 0 AND 100),
    homework_weight INTEGER NOT NULL
        CHECK (homework_weight BETWEEN 0 AND 100),
    midterm_weight INTEGER NOT NULL
        CHECK (midterm_weight BETWEEN 0 AND 100),
    final_project_weight INTEGER NOT NULL
        CHECK (final_project_weight BETWEEN 0 AND 100),
    status TEXT NOT NULL DEFAULT 'pending'
        CHECK (status IN ('pending', 'approved', 'rejected')),
    proposed_by UUID NOT NULL REFERENCES users(id),
    reviewed_by UUID REFERENCES users(id),
    reviewed_at TIMESTAMPTZ,
    rejection_reason TEXT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    deleted_at TIMESTAMPTZ,
    CHECK (attendance_weight + homework_weight + midterm_weight
        + final_project_weight = 100),
    CHECK ((status = 'pending')
        = (reviewed_by IS NULL AND reviewed_at IS NULL)),
    CHECK (status <> 'rejected' OR rejection_reason IS NOT NULL),
    CHECK (status = 'rejected' OR rejection_reason IS NULL),
    UNIQUE (id, center_id),
    FOREIGN KEY (course_id, center_id) REFERENCES courses (id, center_id)
);
CREATE UNIQUE INDEX gradebook_config_proposals_course_pending_idx
    ON gradebook_config_proposals (course_id)
    WHERE status = 'pending' AND deleted_at IS NULL;
CREATE INDEX gradebook_config_proposals_course_history_idx
    ON gradebook_config_proposals (course_id, created_at DESC)
    WHERE deleted_at IS NULL;

CREATE TABLE gradebook_configs (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    course_id UUID NOT NULL,
    attendance_weight INTEGER NOT NULL DEFAULT 10
        CHECK (attendance_weight BETWEEN 0 AND 100),
    homework_weight INTEGER NOT NULL DEFAULT 30
        CHECK (homework_weight BETWEEN 0 AND 100),
    midterm_weight INTEGER NOT NULL DEFAULT 20
        CHECK (midterm_weight BETWEEN 0 AND 100),
    final_project_weight INTEGER NOT NULL DEFAULT 40
        CHECK (final_project_weight BETWEEN 0 AND 100),
    source_proposal_id UUID,
    updated_by UUID REFERENCES users(id),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    deleted_at TIMESTAMPTZ,
    CHECK (attendance_weight + homework_weight + midterm_weight
        + final_project_weight = 100),
    UNIQUE (id, center_id),
    FOREIGN KEY (course_id, center_id) REFERENCES courses (id, center_id),
    FOREIGN KEY (source_proposal_id, center_id)
        REFERENCES gradebook_config_proposals (id, center_id)
);
CREATE UNIQUE INDEX gradebook_configs_course_live_idx
    ON gradebook_configs (course_id) WHERE deleted_at IS NULL;

INSERT INTO permissions (code, description) VALUES
    ('gradebook:configure',
     'Propose and review course gradebook component weights')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN ('SUPER_ADMIN', 'ACADEMIC_MANAGER', 'TEACHER')
    AND p.code = 'gradebook:configure'
ON CONFLICT DO NOTHING;
