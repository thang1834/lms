-- Grade appeals (phase 7, feature 44, the appeal half;
-- the basic anti-cheating integrity log landed in
-- migration 0045): a student appeals one published
-- assignment grade or one submitted quiz attempt score
-- with a mandatory reason, and a reviewer either adjusts
-- the score or upholds it with a mandatory decision
-- reason. Adjusting writes the real score back to
-- `assignment_submissions` / `quiz_attempts` in the same
-- transaction as the decision, so the gradebook (a read
-- model over those rows) never needs a second store.
--
-- One appeal row points at exactly one target:
-- `target_type` picks which of `submission_id` /
-- `attempt_id` is set, and composite foreign keys stop
-- the row from pointing at another center's class,
-- submission or attempt. `original_score` / `max_score`
-- snapshot the scale at filing time; `submission_version`
-- snapshots the submission version so a resubmission
-- (which clears the grade) cannot be decided against
-- stale content. At most one pending appeal per target
-- is enforced by the partial unique indexes; a decided
-- or withdrawn appeal frees the target for a new filing
-- while the window is still open.
--
-- Boundary: no appeal fee, no multi-level review chain,
-- no notification fan-out and no per-center window
-- setting in this slice; the 14-day filing window after
-- publication (assignment grades published, quiz attempt
-- submitted) is a service constant.
--
-- Assumptions pending the owner's word: the 14-day
-- window, re-appealing after a decision while the window
-- is open, an adjustment must change the score (an equal
-- score is an uphold), adjusting an assignment grade
-- clears the rubric criterion breakdown like plain
-- grading does, adjusting a quiz score leaves
-- `correct_count` untouched, EXAMINER reviewers only
-- reach assignment appeals they are assigned to grade
-- (quiz attempts have no examiner assignment), the class
-- teacher (not the assistant/TA) reviews, and
-- CLASS_COORDINATOR reads center-wide for oversight but
-- never decides.
--
-- RBAC: `grade-appeals:create` (file, withdraw own) goes
-- to STUDENT; `grade-appeals:read` goes to SUPER_ADMIN,
-- ACADEMIC_MANAGER, CLASS_COORDINATOR, TEACHER,
-- EXAMINER, STUDENT and PARENT, narrowed in the handler
-- (center-wide staff, class teacher, assigned examiner,
-- own rows, linked children); `grade-appeals:decide`
-- goes to SUPER_ADMIN, ACADEMIC_MANAGER, TEACHER and
-- EXAMINER with the same narrowing, and deciding one's
-- own appeal is refused in the handler and by the CHECK
-- below. Handlers also require a matrix role plus a
-- center scope, so a custom role holding a permission
-- alone reaches nothing. PLATFORM_ADMIN and TA receive
-- none of them: appeals are tenant grade data.
CREATE TABLE grade_appeals (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    class_id UUID NOT NULL,
    student_id UUID NOT NULL REFERENCES users(id),
    target_type TEXT NOT NULL
        CHECK (target_type IN (
            'assignment_submission', 'quiz_attempt')),
    submission_id UUID,
    attempt_id UUID,
    submission_version INTEGER
        CHECK (submission_version IS NULL
            OR submission_version >= 1),
    reason TEXT NOT NULL
        CHECK (char_length(reason) BETWEEN 1 AND 2000),
    status TEXT NOT NULL DEFAULT 'pending'
        CHECK (status IN (
            'pending', 'adjusted', 'upheld', 'withdrawn')),
    original_score NUMERIC(8, 2) NOT NULL
        CHECK (original_score >= 0),
    max_score NUMERIC(8, 2) NOT NULL
        CHECK (max_score > 0),
    decided_score NUMERIC(8, 2)
        CHECK (decided_score IS NULL OR decided_score >= 0),
    decision_reason TEXT
        CHECK (decision_reason IS NULL
            OR char_length(decision_reason) BETWEEN 1 AND 2000),
    decided_by UUID REFERENCES users(id),
    decided_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    CHECK (original_score <= max_score),
    CHECK (decided_score IS NULL OR decided_score <= max_score),
    CHECK ((target_type = 'assignment_submission')
        = (submission_id IS NOT NULL)),
    CHECK ((target_type = 'quiz_attempt')
        = (attempt_id IS NOT NULL)),
    CHECK ((target_type = 'assignment_submission')
        = (submission_version IS NOT NULL)),
    CHECK ((status IN ('adjusted', 'upheld'))
        = (decided_by IS NOT NULL
            AND decided_at IS NOT NULL
            AND decision_reason IS NOT NULL)),
    CHECK ((status = 'adjusted') = (decided_score IS NOT NULL)),
    CHECK (decided_by IS NULL OR decided_by <> student_id),
    UNIQUE (id, center_id),
    FOREIGN KEY (class_id, center_id)
        REFERENCES classes (id, center_id),
    FOREIGN KEY (submission_id, center_id)
        REFERENCES assignment_submissions (id, center_id),
    FOREIGN KEY (attempt_id, center_id)
        REFERENCES quiz_attempts (id, center_id)
);
-- One open appeal per target: the database-level guard
-- behind the handler's duplicate check.
CREATE UNIQUE INDEX grade_appeals_one_pending_submission_idx
    ON grade_appeals (submission_id)
    WHERE status = 'pending' AND deleted_at IS NULL;
CREATE UNIQUE INDEX grade_appeals_one_pending_attempt_idx
    ON grade_appeals (attempt_id)
    WHERE status = 'pending' AND deleted_at IS NULL;
CREATE INDEX grade_appeals_center_status_idx
    ON grade_appeals (center_id, status, created_at DESC)
    WHERE deleted_at IS NULL;
CREATE INDEX grade_appeals_center_student_idx
    ON grade_appeals (center_id, student_id, created_at DESC)
    WHERE deleted_at IS NULL;
CREATE INDEX grade_appeals_center_class_idx
    ON grade_appeals (center_id, class_id, created_at DESC)
    WHERE deleted_at IS NULL;

INSERT INTO permissions (code, description) VALUES
    ('grade-appeals:create',
     'File a grade appeal for the caller''s own published grade and withdraw it while pending'),
    ('grade-appeals:read',
     'View grade appeals in the caller''s scope (center, class, assigned, own or linked child)'),
    ('grade-appeals:decide',
     'Decide grade appeals in the caller''s scope by adjusting or upholding the score')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r
JOIN permissions p ON p.code = 'grade-appeals:create'
WHERE r.code = 'STUDENT'
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r
JOIN permissions p ON p.code = 'grade-appeals:read'
WHERE r.code IN (
    'SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR',
    'TEACHER', 'EXAMINER', 'STUDENT', 'PARENT')
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r
JOIN permissions p ON p.code = 'grade-appeals:decide'
WHERE r.code IN (
    'SUPER_ADMIN', 'ACADEMIC_MANAGER', 'TEACHER', 'EXAMINER')
ON CONFLICT DO NOTHING;
