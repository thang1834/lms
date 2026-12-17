-- Student care logs and the churn intervention queue: phase-5
-- student retention slice (issue #9, FR-COORD-CARE-01/02), after
-- the today board (0030) and class broadcasts (0031).
--
-- A care log is one recorded outreach to a student or their parent:
-- who was contacted, the classified reason, what was agreed and an
-- optional follow-up appointment. Logs are append-only history in
-- this slice (no edit endpoint), so updated_by only moves with a
-- soft delete. The churn queue itself is a computed read model over
-- student_attendance, assignments/submissions and these logs,
-- derived on read like the today board: no queue or alert state is
-- stored, so this migration adds only the log table and the care
-- permissions. Nothing is sent externally yet: the follow-up
-- reminder over Zalo/SMS waits for the phase-9 notification
-- channel, and next_follow_up_at is surfaced in the queue until
-- then.
--
-- Same tenant rules as broadcasts (ADR-0011): every row carries
-- center_id and the six ADR-0005 audit fields plus soft delete.
-- The student reference is a plain user id validated in the service
-- (same center, active STUDENT account), like attendance and
-- enrollment references: users have no (id, center_id) unique key
-- because platform accounts have a null center.
--
-- RBAC matrix section 3.4 (care-logs rows): the dedicated
-- coordinator:care-read / coordinator:care-write permissions go
-- to SUPER_ADMIN, ACADEMIC_MANAGER and CLASS_COORDINATOR for their
-- whole center (the CLASS_COORDINATOR campus assignment scope
-- waits for campus assignment, like the other coordinator reads).
-- TEACHER class-scope care notes and PARENT shared content from
-- the matrix wait for their own slices, so they are not granted
-- yet. PLATFORM_ADMIN receives none of this: care logs are tenant
-- data.
CREATE TABLE student_care_logs (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    student_id UUID NOT NULL REFERENCES users(id),
    contacted_party TEXT NOT NULL
        CHECK (contacted_party IN ('student', 'parent')),
    reason_category TEXT NOT NULL
        CHECK (reason_category IN ('illness', 'exam_busy',
                                    'pace_too_fast', 'work_shift',
                                    'other')),
    note TEXT NOT NULL CHECK (char_length(note) BETWEEN 1 AND 2000),
    agreed_action TEXT NOT NULL
        CHECK (char_length(agreed_action) BETWEEN 1 AND 1000),
    next_follow_up_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id)
);
CREATE INDEX student_care_logs_student_history_idx
    ON student_care_logs (center_id, student_id, created_at DESC)
    WHERE deleted_at IS NULL;
CREATE INDEX student_care_logs_follow_up_idx
    ON student_care_logs (center_id, next_follow_up_at)
    WHERE deleted_at IS NULL AND next_follow_up_at IS NOT NULL;

INSERT INTO permissions (code, description) VALUES
    ('coordinator:care-read',
        'View the churn intervention queue and student care history'),
    ('coordinator:care-write',
        'Record student care logs after outreach')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN ('SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR')
    AND p.code IN ('coordinator:care-read', 'coordinator:care-write')
ON CONFLICT DO NOTHING;
