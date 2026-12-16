-- Assignment grading rubric: criteria with per-criterion max scores
-- and per-submission criterion scores (phase 4, issue #8, the
-- rubric slice after assignments/submissions/grading in 0021).
--
-- Design: one live rubric per assignment (partial unique index
-- below), replaced as a whole through the API; criteria keep their
-- identity across replacements when the client sends their id, so
-- awarded criterion scores survive a rename or reorder. The
-- criteria max scores must sum exactly to the assignment's
-- max_score (enforced in the service under the same advisory lock
-- as grading and maxScore updates), so a rubric total always fits
-- the existing gradebook scale with no normalization step. A
-- criterion that already carries awarded scores cannot be removed
-- or shrunk below an awarded score, and a rubric with awarded
-- scores cannot be deleted; re-grading is the way to change a
-- breakdown. Plain (non-rubric) grading and resubmitting clear the
-- criterion breakdown so it never disagrees with the stored total.
--
-- Same tenant rules as assignments (ADR-0011): every row carries
-- center_id and class_id, deletes are soft, and composite foreign
-- keys stop a rubric/criterion/score from pointing at another
-- center's or another assignment's rows: the (id, assignment_id)
-- and (id, rubric_id) unique keys let child rows reference the
-- parent together with the assignment/rubric they claim to belong
-- to. The grader reference is a plain user id validated in the
-- service, like graded_by on assignment_submissions.
--
-- RBAC matrix section 3.6 already scopes assignments:read and
-- submissions:read to PARENT in CHILD scope; this migration adds
-- those two grants so a parent can read the rubric and the
-- published criterion breakdown of a linked child. The existing
-- assignment list/submission sheet handlers narrow by staff or
-- enrolled-student scope and keep answering NOT_FOUND to a
-- parent, so the grants open only the rubric reads, which check
-- the active parent_student_links row themselves. Rubric writes
-- reuse assignments:update (SUPER_ADMIN, ACADEMIC_MANAGER,
-- TEACHER own classes; TA reads only) and rubric grading reuses
-- grades:update (ACADEMIC_MANAGER, TEACHER, TA assigned classes).
-- PLATFORM_ADMIN receives none of these: rubrics are tenant data.
ALTER TABLE assignment_submissions
    ADD CONSTRAINT assignment_submissions_id_assignment_key
    UNIQUE (id, assignment_id);

CREATE TABLE assignment_rubrics (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    class_id UUID NOT NULL,
    assignment_id UUID NOT NULL,
    created_by UUID REFERENCES users(id),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    deleted_at TIMESTAMPTZ,
    UNIQUE (id, center_id),
    UNIQUE (id, assignment_id),
    FOREIGN KEY (class_id, center_id) REFERENCES classes (id, center_id),
    FOREIGN KEY (assignment_id, center_id)
        REFERENCES assignments (id, center_id)
);
CREATE UNIQUE INDEX assignment_rubrics_assignment_live_idx
    ON assignment_rubrics (assignment_id) WHERE deleted_at IS NULL;

CREATE TABLE rubric_criteria (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    class_id UUID NOT NULL,
    assignment_id UUID NOT NULL,
    rubric_id UUID NOT NULL,
    title TEXT NOT NULL,
    description TEXT,
    max_score NUMERIC(6, 2) NOT NULL
        CHECK (max_score > 0 AND max_score <= 1000),
    sort_order INTEGER NOT NULL DEFAULT 0 CHECK (sort_order >= 0),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    deleted_at TIMESTAMPTZ,
    UNIQUE (id, center_id),
    UNIQUE (id, rubric_id),
    FOREIGN KEY (class_id, center_id) REFERENCES classes (id, center_id),
    FOREIGN KEY (assignment_id, center_id)
        REFERENCES assignments (id, center_id),
    FOREIGN KEY (rubric_id, assignment_id)
        REFERENCES assignment_rubrics (id, assignment_id)
);
CREATE INDEX rubric_criteria_rubric_idx
    ON rubric_criteria (rubric_id, sort_order) WHERE deleted_at IS NULL;

CREATE TABLE submission_criterion_scores (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    class_id UUID NOT NULL,
    assignment_id UUID NOT NULL,
    rubric_id UUID NOT NULL,
    criterion_id UUID NOT NULL,
    submission_id UUID NOT NULL,
    score NUMERIC(6, 2) NOT NULL CHECK (score >= 0),
    comment TEXT,
    graded_by UUID REFERENCES users(id),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    deleted_at TIMESTAMPTZ,
    UNIQUE (id, center_id),
    FOREIGN KEY (class_id, center_id) REFERENCES classes (id, center_id),
    FOREIGN KEY (assignment_id, center_id)
        REFERENCES assignments (id, center_id),
    FOREIGN KEY (rubric_id, assignment_id)
        REFERENCES assignment_rubrics (id, assignment_id),
    FOREIGN KEY (criterion_id, rubric_id)
        REFERENCES rubric_criteria (id, rubric_id),
    FOREIGN KEY (submission_id, assignment_id)
        REFERENCES assignment_submissions (id, assignment_id)
);
CREATE UNIQUE INDEX submission_criterion_scores_submission_criterion_live_idx
    ON submission_criterion_scores (submission_id, criterion_id)
    WHERE deleted_at IS NULL;
CREATE INDEX submission_criterion_scores_criterion_idx
    ON submission_criterion_scores (criterion_id) WHERE deleted_at IS NULL;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code = 'PARENT'
    AND p.code IN ('assignments:read', 'submissions:read')
ON CONFLICT DO NOTHING;
