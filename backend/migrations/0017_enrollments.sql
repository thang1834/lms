-- Class enrollments: phase-3 enrollment slice (issue #6).
--
-- Same tenant rules as classes (ADR-0011): every row carries
-- center_id, deletes are soft, and the composite foreign key stops an
-- enrollment from pointing at another center's class. The student
-- reference is a plain user id validated in the service (same center,
-- active, holding STUDENT); users have no (id, center_id) unique key
-- to reference compositely because platform accounts have a null
-- center.
--
-- One live active enrollment per (class, student) is enforced by the
-- partial unique index below; withdrawing soft-deletes the row
-- (status 'withdrawn' + withdrawn_at + deleted_at), so the student
-- can be enrolled again later as a new row and history is kept.
-- 'completed' rows stay visible but no longer occupy a seat.
--
-- Seat capacity is enforced in the service inside a transaction
-- serialized per class with an advisory lock (same approach as the
-- session conflict guard in 0016), so two concurrent enrollments
-- racing for the last seat cannot both pass.
CREATE TABLE enrollments (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    class_id UUID NOT NULL,
    student_id UUID NOT NULL REFERENCES users(id),
    status TEXT NOT NULL DEFAULT 'active'
        CHECK (status IN ('active', 'withdrawn', 'completed')),
    enrolled_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    withdrawn_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    deleted_at TIMESTAMPTZ,
    CHECK (withdrawn_at IS NULL OR status = 'withdrawn'),
    UNIQUE (id, center_id),
    FOREIGN KEY (class_id, center_id) REFERENCES classes (id, center_id)
);
CREATE UNIQUE INDEX enrollments_class_student_active_idx
    ON enrollments (class_id, student_id)
    WHERE status = 'active' AND deleted_at IS NULL;
CREATE INDEX enrollments_class_status_idx
    ON enrollments (class_id, status) WHERE deleted_at IS NULL;
CREATE INDEX enrollments_center_student_idx
    ON enrollments (center_id, student_id) WHERE deleted_at IS NULL;

-- RBAC matrix section 3.4. Read goes to SUPER_ADMIN,
-- ACADEMIC_MANAGER, CLASS_COORDINATOR and TEACHER (the handler
-- narrows TEACHER to classes they teach or assist; TA/STUDENT/PARENT
-- conditional read waits for assignment/own/child scope, so it is
-- not granted yet). Create and update-status go to SUPER_ADMIN and
-- ACADEMIC_MANAGER (CLASS_COORDINATOR campus/class scope waits for
-- campus assignment, same as classes/sessions writes).
-- PLATFORM_ADMIN receives none of these: enrollment is tenant data.
INSERT INTO permissions (code, description) VALUES
    ('enrollments:read', 'List class enrollments'),
    ('enrollments:create', 'Enroll students into classes'),
    ('enrollments:update-status', 'Withdraw or complete class enrollments')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN (
        'SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR', 'TEACHER'
    )
    AND p.code = 'enrollments:read'
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN ('SUPER_ADMIN', 'ACADEMIC_MANAGER')
    AND p.code IN ('enrollments:create', 'enrollments:update-status')
ON CONFLICT DO NOTHING;
