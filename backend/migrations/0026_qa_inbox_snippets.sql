-- Centralized Q&A inbox with TA dispatch and answer snippets:
-- phase-4 learning-portal slice (issue #8, feature 25, after class
-- Q&A in 0023, video lessons in 0024 and rubrics in 0025).
--
-- A question may now point at the course lesson (with the video
-- timestamp the student was watching) and/or the assignment it is
-- about, so staff see the context without asking. Both references
-- are composite foreign keys: an assignment must belong to the
-- same class as the question (the (id, center_id, class_id)
-- unique key added below), and a lesson must belong to the same
-- center; the service additionally checks the lesson belongs to
-- the course of the question's class and that the timestamp fits
-- the lesson duration, because that relation crosses classes.
-- `lesson_timestamp_seconds` requires a lesson.
--
-- Handling is tracked separately from the discussion status
-- (open/answered/closed, which records the accepted-answer
-- lifecycle): `handling_status` is the staff workflow
-- open -> assigned -> answered -> resolved, with `escalated` for
-- questions a TA cannot settle. `sla_due_at` is the first-response
-- deadline, two hours after creation (backfilled for existing
-- questions from their created_at); a question is overdue while
-- it is past that deadline and not yet answered/resolved. The
-- assignee is a plain user id validated in the service (same
-- center, active TEACHER or TA account), like author references
-- in 0023. Assigning stamps `assigned_at`, resolving stamps
-- `resolved_at`, and reopening clears `resolved_at`; the CHECK
-- keeps resolved rows stamped and open rows unassigned.
--
-- Answer snippets are the center's reusable reply templates:
-- tenant-scoped, soft-deleted, one live title per center. Using a
-- snippet copies its body into a normal class answer, so editing
-- or deleting a snippet never rewrites answers already sent.
--
-- RBAC matrix section 3.8 (`inbox:read/delegate`): the inbox is
-- staff-only. qa-inbox:read goes to SUPER_ADMIN,
-- ACADEMIC_MANAGER and CLASS_COORDINATOR (whole center, they
-- coordinate dispatch) and TEACHER/TA (only questions of classes
-- they teach/assist or questions assigned to them).
-- qa-inbox:assign (assign/reassign/unassign) goes to the managers
-- and to TEACHER for their own class, matching the matrix note
-- "TEACHER delegates questions to the TA of their class"; a TA
-- never assigns. qa-inbox:update (handling-status transitions)
-- goes to the managers, TEACHER and TA within the same scope, so
-- the assigned TA can mark progress. Snippets: qa-snippets:read
-- for managers/TEACHER/TA (TA uses them to answer),
-- qa-snippets:create/update/delete for managers and TEACHER
-- (the handler narrows TEACHER to snippets they created; managers
-- manage the whole center library). STUDENT and PARENT receive
-- none of these. TA moderate/accept-on-behalf stays unseeded,
-- still an open owner question (matrix section 7), exactly as in
-- 0023. PLATFORM_ADMIN receives none: the inbox is tenant data.
CREATE UNIQUE INDEX IF NOT EXISTS assignments_id_center_class_unique_idx
    ON assignments (id, center_id, class_id);

ALTER TABLE class_questions
    ADD COLUMN lesson_id UUID,
    ADD COLUMN lesson_timestamp_seconds INTEGER
        CHECK (lesson_timestamp_seconds IS NULL
            OR lesson_timestamp_seconds BETWEEN 0 AND 86400),
    ADD COLUMN assignment_id UUID,
    ADD COLUMN assignee_id UUID REFERENCES users(id),
    ADD COLUMN handling_status TEXT NOT NULL DEFAULT 'open'
        CHECK (handling_status IN (
            'open', 'assigned', 'answered', 'resolved', 'escalated')),
    ADD COLUMN sla_due_at TIMESTAMPTZ NOT NULL
        DEFAULT (now() + interval '2 hours'),
    ADD COLUMN assigned_at TIMESTAMPTZ,
    ADD COLUMN resolved_at TIMESTAMPTZ,
    ADD CONSTRAINT class_questions_lesson_fk
        FOREIGN KEY (lesson_id, center_id)
        REFERENCES course_lessons (id, center_id),
    ADD CONSTRAINT class_questions_assignment_fk
        FOREIGN KEY (assignment_id, center_id, class_id)
        REFERENCES assignments (id, center_id, class_id),
    ADD CONSTRAINT class_questions_timestamp_needs_lesson
        CHECK (lesson_timestamp_seconds IS NULL OR lesson_id IS NOT NULL),
    ADD CONSTRAINT class_questions_handling_consistency
        CHECK (
            (handling_status <> 'resolved' OR resolved_at IS NOT NULL)
            AND (handling_status <> 'open' OR assignee_id IS NULL)
            AND (handling_status <> 'assigned' OR assignee_id IS NOT NULL)
        );

-- Existing questions get the same two-hour deadline from their
-- creation time; ones already answered or closed count as handled.
UPDATE class_questions
SET sla_due_at = created_at + interval '2 hours',
    handling_status = CASE
        WHEN status IN ('answered', 'closed') THEN 'resolved'
        ELSE 'open'
    END,
    resolved_at = CASE
        WHEN status IN ('answered', 'closed') THEN updated_at
        ELSE NULL
    END;

CREATE INDEX class_questions_inbox_idx
    ON class_questions (center_id, handling_status, sla_due_at)
    WHERE deleted_at IS NULL;
CREATE INDEX class_questions_assignee_idx
    ON class_questions (assignee_id, handling_status)
    WHERE deleted_at IS NULL AND assignee_id IS NOT NULL;

CREATE TABLE answer_snippets (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    title TEXT NOT NULL,
    body TEXT NOT NULL,
    created_by UUID REFERENCES users(id),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    deleted_at TIMESTAMPTZ,
    UNIQUE (id, center_id)
);
CREATE UNIQUE INDEX answer_snippets_center_title_live_idx
    ON answer_snippets (center_id, lower(title)) WHERE deleted_at IS NULL;
CREATE INDEX answer_snippets_center_idx
    ON answer_snippets (center_id, title) WHERE deleted_at IS NULL;

INSERT INTO permissions (code, description) VALUES
    ('qa-inbox:read', 'View the centralized Q&A inbox'),
    ('qa-inbox:assign', 'Assign Q&A questions to a teacher or TA'),
    ('qa-inbox:update', 'Update Q&A handling status'),
    ('qa-snippets:read', 'List reusable answer snippets'),
    ('qa-snippets:create', 'Create reusable answer snippets'),
    ('qa-snippets:update', 'Update reusable answer snippets'),
    ('qa-snippets:delete', 'Soft-delete reusable answer snippets')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN (
        'SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR',
        'TEACHER', 'TA'
    )
    AND p.code IN ('qa-inbox:read', 'qa-inbox:update', 'qa-snippets:read')
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN (
        'SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR', 'TEACHER'
    )
    AND p.code IN (
        'qa-inbox:assign',
        'qa-snippets:create', 'qa-snippets:update', 'qa-snippets:delete'
    )
ON CONFLICT DO NOTHING;
