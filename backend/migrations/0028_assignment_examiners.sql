-- Examiner grading by assignment: phase-4 learning-portal slice
-- (issue #8, the EXAMINER assigned scope of RBAC matrix 3.6 after
-- assignments/submissions/grading in 0021, rubrics in 0025, the
-- Q&A inbox in 0026 and the weighted gradebook in 0027).
--
-- `assignment_examiners` assigns one EXAMINER account to grade one
-- assignment. The row carries center_id/class_id like every other
-- assignment-scoped table (ADR-0011) and composite foreign keys
-- stop it from pointing at another center's class or assignment.
-- The examiner/assigner references are plain user ids validated in
-- the service (same center, active EXAMINER role), like graded_by
-- on assignment_submissions: users have no (id, center_id) unique
-- key because platform accounts have a null center. Removing an
-- examiner soft-deletes the row, so the same examiner can be
-- assigned again later; the partial unique index keeps at most
-- one live assignment per (assignment, examiner) pair and the
-- service answers a duplicate live assignment with 409
-- EXAMINER_ALREADY_ASSIGNED.
--
-- RBAC matrix section 3.6 scopes grades:create/update and
-- submissions:read to EXAMINER in ASSIGNED scope; this migration
-- grants the stored permission names (grades:update,
-- submissions:read) plus assignments:read so an examiner can open
-- the assigned assignment and its rubric, and classes:read in the
-- related-class scope of matrix 3.4 so the class picker can
-- discover classes holding an assigned assignment. The handlers
-- narrow every one of these by a live assignment_examiners row
-- and keep answering ASSIGNMENT_NOT_FOUND / SUBMISSION_NOT_FOUND /
-- CLASS_NOT_FOUND outside it, so the grants open nothing else:
-- an examiner cannot create/update assignments or rubrics, cannot
-- publish grades (grades:publish is not granted), cannot read the
-- class gradebook (gradebook:read is not granted) and cannot read
-- sessions or enrollments. PLATFORM_ADMIN receives none of these:
-- grades are tenant data.
CREATE TABLE assignment_examiners (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    class_id UUID NOT NULL,
    assignment_id UUID NOT NULL,
    examiner_user_id UUID NOT NULL REFERENCES users(id),
    assigned_by UUID REFERENCES users(id),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    deleted_at TIMESTAMPTZ,
    UNIQUE (id, center_id),
    FOREIGN KEY (class_id, center_id) REFERENCES classes (id, center_id),
    FOREIGN KEY (assignment_id, center_id)
        REFERENCES assignments (id, center_id)
);
CREATE UNIQUE INDEX assignment_examiners_assignment_examiner_live_idx
    ON assignment_examiners (assignment_id, examiner_user_id)
    WHERE deleted_at IS NULL;
CREATE INDEX assignment_examiners_examiner_idx
    ON assignment_examiners (examiner_user_id, class_id)
    WHERE deleted_at IS NULL;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code = 'EXAMINER'
    AND p.code IN (
        'assignments:read', 'submissions:read', 'grades:update',
        'classes:read'
    )
ON CONFLICT DO NOTHING;
