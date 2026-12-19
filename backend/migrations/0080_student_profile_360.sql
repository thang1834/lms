-- Student profile 360 (phase 5, feature 39, issue #23): the
-- profile itself is a computed read model over data the center
-- already keeps (enrollments, attendance, assignment
-- submissions, tuition invoices, care logs, certificates and
-- guardian links), so this migration only adds the one piece
-- that had no home yet -- staff annotations on a student
-- (goal, support need, risk, achievement or general note,
-- optionally pinned) -- plus the two permissions that gate
-- the read model and the annotations.
--
-- Annotations are staff-only working notes: they are never
-- returned to STUDENT or PARENT accounts, the audit log
-- carries category/pinned/status only (never the note text),
-- and archiving replaces deletion (no hard delete; an
-- archived note can be reactivated). The student reference
-- is a plain user id validated in the service (same center,
-- holding STUDENT), like enrollments and care logs, because
-- users have no (id, center_id) unique key to reference
-- compositely while platform accounts have a null center.
--
-- Assumptions pending the owner's word: the five note
-- categories, pinning, archive/reactivate instead of delete,
-- the role grants below (read for SUPER_ADMIN,
-- ACADEMIC_MANAGER and CLASS_COORDINATOR over the whole
-- center plus TEACHER/TA narrowed in the handler to students
-- actively enrolled in a class they teach or assist;
-- annotate for the same set without TA), and STUDENT/PARENT
-- not receiving the 360 view in this slice because it mixes
-- staff notes with tuition debt.
--
-- RBAC: `student-profile:read` (list, detail) and
-- `student-profile:annotate` (create, update notes).
CREATE TABLE student_profile_notes (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    student_id UUID NOT NULL REFERENCES users(id),
    category TEXT NOT NULL
        CHECK (category IN (
            'goal', 'support', 'risk', 'achievement',
            'general')),
    -- Staff-only working note; shown on the 360 profile,
    -- never written to the audit log.
    note TEXT NOT NULL
        CHECK (char_length(note) BETWEEN 1 AND 2000),
    pinned BOOLEAN NOT NULL DEFAULT false,
    status TEXT NOT NULL DEFAULT 'active'
        CHECK (status IN ('active', 'archived')),
    archived_at TIMESTAMPTZ,
    CHECK ((status = 'archived') = (archived_at IS NOT NULL)),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id)
);
-- Profile read: one student's live notes, pinned first.
CREATE INDEX student_profile_notes_student_idx
    ON student_profile_notes
        (center_id, student_id, pinned DESC, created_at DESC)
    WHERE deleted_at IS NULL AND status = 'active';

INSERT INTO permissions (code, description) VALUES
    ('student-profile:read',
     'View the student profile 360 read model (enrollments, attendance, assignments, tuition, care, certificates, guardians, staff notes); TEACHER/TA narrowed to students of their classes'),
    ('student-profile:annotate',
     'Create and update staff annotations on a student profile 360; TEACHER narrowed to students of their classes')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN (
        'SUPER_ADMIN', 'ACADEMIC_MANAGER',
        'CLASS_COORDINATOR', 'TEACHER', 'TA')
    AND p.code = 'student-profile:read'
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN (
        'SUPER_ADMIN', 'ACADEMIC_MANAGER',
        'CLASS_COORDINATOR', 'TEACHER')
    AND p.code = 'student-profile:annotate'
ON CONFLICT DO NOTHING;
