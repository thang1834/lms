-- Real-time exam proctoring (phase 9, feature 93, issue
-- #165): a live board of in-progress quiz attempts by
-- class/quiz with integrity-event alerts, plus proctor
-- actions to pause an attempt, reassign (void it and grant
-- a fresh attempt) and force-submit it with a reason.
-- Every action is audit-logged by the handler.
--
-- Pause keeps `status = 'in_progress'` on purpose: the
-- one-live-session and one-in-progress unique indexes
-- (migrations 0044/0045) keep holding while paused, so a
-- paused student still cannot start a second exam. The
-- deadline is derived, never stored: nominal deadline is
-- `started_at + duration`, and the effective deadline adds
-- `paused_total_seconds` plus the current pause span
-- (`now() - paused_at`) while paused. Resuming folds the
-- pause span into `paused_total_seconds`, so paused time
-- never eats into the student's remaining time and a
-- paused attempt never expires.
--
-- Reassign voids the live attempt (`status = 'voided'`
-- with `voided_at`/`void_reason`) instead of deleting or
-- expiring it: the paper and its integrity log stay for
-- review, the voided attempt stops counting against
-- `quizzes.max_attempts`, and the student starts a fresh
-- attempt (new randomized paper, clock starts then)
-- through the normal start flow. Attempt numbers keep
-- increasing across voided attempts, so the number range
-- widens past the old 1..10 allowance cap.
--
-- Force-submit grades the answers stored on the attempt
-- (empty when the student never submitted, because answers
-- are only sent at submit time in this slice) with the
-- same grading rule as a student submit and records
-- `force_submit_reason`; the score then feeds the class
-- gradebook like any submitted attempt.
--
-- RBAC (issue roles): `exam-proctoring:read` (live board
-- and summary) and `exam-proctoring:manage` (pause,
-- resume, reassign, force-submit) go to TEACHER (narrowed
-- to classes they teach in the handler), EXAMINER and
-- ACADEMIC_MANAGER (whole center). SUPER_ADMIN oversight,
-- CLASS_COORDINATOR, TA, STUDENT, PARENT and
-- PLATFORM_ADMIN receive neither, matching the issue's
-- role list.
ALTER TABLE quiz_attempts
    ADD COLUMN paused_at TIMESTAMPTZ,
    ADD COLUMN paused_total_seconds INTEGER NOT NULL DEFAULT 0
        CHECK (paused_total_seconds >= 0),
    ADD COLUMN pause_reason TEXT
        CHECK (pause_reason IS NULL
            OR char_length(pause_reason) BETWEEN 1 AND 500),
    ADD COLUMN voided_at TIMESTAMPTZ,
    ADD COLUMN void_reason TEXT
        CHECK (void_reason IS NULL
            OR char_length(void_reason) BETWEEN 1 AND 500),
    ADD COLUMN force_submit_reason TEXT
        CHECK (force_submit_reason IS NULL
            OR char_length(force_submit_reason) BETWEEN 1 AND 500);

ALTER TABLE quiz_attempts
    DROP CONSTRAINT quiz_attempts_status_check;
ALTER TABLE quiz_attempts
    ADD CONSTRAINT quiz_attempts_status_check
        CHECK (status IN (
            'in_progress', 'submitted', 'expired', 'voided'
        ));

ALTER TABLE quiz_attempts
    DROP CONSTRAINT quiz_attempts_attempt_number_check;
ALTER TABLE quiz_attempts
    ADD CONSTRAINT quiz_attempts_attempt_number_check
        CHECK (attempt_number BETWEEN 1 AND 100);

ALTER TABLE quiz_attempts
    ADD CONSTRAINT quiz_attempts_paused_in_progress_check
        CHECK (paused_at IS NULL OR status = 'in_progress'),
    ADD CONSTRAINT quiz_attempts_voided_check
        CHECK ((status = 'voided') = (voided_at IS NOT NULL)),
    ADD CONSTRAINT quiz_attempts_void_reason_required_check
        CHECK ((status = 'voided') = (void_reason IS NOT NULL)),
    ADD CONSTRAINT quiz_attempts_force_submit_reason_status_check
        CHECK (force_submit_reason IS NULL
            OR status = 'submitted');

-- Live board reads: in-progress attempts of one center,
-- optionally narrowed to one quiz/class, oldest first.
CREATE INDEX quiz_attempts_proctoring_board_idx
    ON quiz_attempts (center_id, quiz_id, class_id, started_at)
    WHERE deleted_at IS NULL AND status = 'in_progress';

INSERT INTO permissions (code, description) VALUES
    ('exam-proctoring:read',
     'View the real-time exam proctoring board and integrity alerts'),
    ('exam-proctoring:manage',
     'Pause, resume, reassign or force-submit a live quiz attempt')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN ('ACADEMIC_MANAGER', 'TEACHER', 'EXAMINER')
    AND p.code IN ('exam-proctoring:read', 'exam-proctoring:manage')
ON CONFLICT DO NOTHING;
