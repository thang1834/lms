-- Student attendance and session feedback: phase-3 attendance slice
-- (issue #7, student side; teacher/TA timesheet check-in is a later
-- slice).
--
-- Same tenant rules as classes/enrollments (ADR-0011): every row
-- carries center_id, deletes are soft, and composite foreign keys
-- stop attendance/feedback from pointing at another center's class
-- or session. The student reference is a plain user id validated in
-- the service (actively enrolled in the session's class); users have
-- no (id, center_id) unique key to reference compositely because
-- platform accounts have a null center.
--
-- One live attendance row per (session, student) and one live
-- feedback row per (session, student) are enforced by the partial
-- unique indexes below. Attendance statuses follow the MVP
-- acceptance criteria (present/absent/late) plus excused absence;
-- teacher_note and coordinator_note stay separate fields (glossary)
-- so care notes never overwrite the teacher's note.
CREATE TABLE student_attendance (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    class_id UUID NOT NULL,
    session_id UUID NOT NULL,
    student_id UUID NOT NULL REFERENCES users(id),
    status TEXT NOT NULL
        CHECK (status IN ('present', 'absent', 'excused', 'late')),
    teacher_note TEXT,
    coordinator_note TEXT,
    marked_by UUID REFERENCES users(id),
    marked_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    deleted_at TIMESTAMPTZ,
    UNIQUE (id, center_id),
    FOREIGN KEY (class_id, center_id) REFERENCES classes (id, center_id),
    FOREIGN KEY (session_id, center_id)
        REFERENCES class_sessions (id, center_id)
);
CREATE UNIQUE INDEX student_attendance_session_student_live_idx
    ON student_attendance (session_id, student_id)
    WHERE deleted_at IS NULL;
CREATE INDEX student_attendance_center_student_idx
    ON student_attendance (center_id, student_id, marked_at)
    WHERE deleted_at IS NULL;
CREATE INDEX student_attendance_class_idx
    ON student_attendance (class_id, status) WHERE deleted_at IS NULL;

-- One rating per student per attended session (RBAC matrix 3.5:
-- anonymous towards the teacher, so staff reads never expose the
-- student identity of a comment).
CREATE TABLE session_feedback (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    class_id UUID NOT NULL,
    session_id UUID NOT NULL,
    student_id UUID NOT NULL REFERENCES users(id),
    rating INTEGER NOT NULL CHECK (rating BETWEEN 1 AND 5),
    comment TEXT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    deleted_at TIMESTAMPTZ,
    UNIQUE (id, center_id),
    FOREIGN KEY (class_id, center_id) REFERENCES classes (id, center_id),
    FOREIGN KEY (session_id, center_id)
        REFERENCES class_sessions (id, center_id)
);
CREATE UNIQUE INDEX session_feedback_session_student_live_idx
    ON session_feedback (session_id, student_id)
    WHERE deleted_at IS NULL;
CREATE INDEX session_feedback_session_idx
    ON session_feedback (session_id) WHERE deleted_at IS NULL;

-- RBAC matrix section 3.5. Attendance read goes to SUPER_ADMIN,
-- ACADEMIC_MANAGER, CLASS_COORDINATOR, TEACHER and TA (the handler
-- narrows TEACHER/TA to sessions of classes they teach or assist;
-- TA marking attendance for the assigned class is settled in
-- ADR-0011). Marking (create/update in the matrix) goes to the same
-- staff set with the same narrowing; STUDENT QR self check-in and
-- PARENT child read wait for their own slices, so they are not
-- granted yet. Session feedback create is STUDENT-only (own,
-- actively enrolled); feedback read goes to staff (anonymized
-- aggregate/comments, TEACHER/TA narrowed to own sessions) and to
-- STUDENT for their own feedback only. PLATFORM_ADMIN receives none
-- of these: attendance and feedback are tenant data.
INSERT INTO permissions (code, description) VALUES
    ('attendance:read', 'View the attendance sheet of a class session'),
    ('attendance:update', 'Mark and correct student attendance'),
    ('session-feedback:create', 'Rate a class session as a student'),
    ('session-feedback:read', 'View session feedback and ratings')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN (
        'SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR',
        'TEACHER', 'TA'
    )
    AND p.code IN ('attendance:read', 'attendance:update')
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code = 'STUDENT'
    AND p.code = 'session-feedback:create'
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN (
        'SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR',
        'TEACHER', 'TA', 'STUDENT'
    )
    AND p.code = 'session-feedback:read'
ON CONFLICT DO NOTHING;

-- Discovery scope for this slice: TA reads classes/sessions/
-- enrollments of classes they assist (ADR-0011 assigned-class
-- scope, narrowed in the scheduling handler), and STUDENT reads
-- classes/sessions they are actively enrolled in so they can reach
-- the feedback form. PARENT child scope and EXAMINER assignment
-- scope still wait for their slices.
INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code = 'TA'
    AND p.code IN ('classes:read', 'sessions:read', 'enrollments:read')
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code = 'STUDENT'
    AND p.code IN ('classes:read', 'sessions:read')
ON CONFLICT DO NOTHING;
