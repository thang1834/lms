-- Makeup sessions for absent students: phase-5 coordinator slice
-- (issue #9, FR-MAKEUP-01/02/03), after the today board (0030),
-- class broadcasts (0031), student care logs (0032) and class
-- transfer/deferral requests (0033).
--
-- One row is one scheduled makeup for one student who was marked
-- absent or excused in the original session. Two shapes, enforced
-- by the CHECK below:
--   * parallel_class: the student joins a future session of a
--     parallel class (same course) that still has a seat; the
--     target session owns the window and the room, so the stored
--     starts_at/ends_at copy it and room_id/meet_url stay NULL.
--   * tutor_1on1: a teacher/TA tutors the student one-on-one in a
--     room and/or over a meet URL at an explicit window.
-- Status moves scheduled -> attended / absent / cancelled exactly
-- once (the service locks the row); an attended makeup flips the
-- original attendance row to the new 'made_up' status added below
-- in the same transaction, so attendance summaries, the care
-- queue absence streak, absence alerts and the transfer attended
-- count all see the session as made up instead of absent. Staff
-- can still correct that attendance row by hand afterwards; the
-- attended makeup row remains the record of the makeup itself.
-- A no-show (absent) or cancelled makeup leaves the original
-- absence untouched, so the student returns to the needs queue
-- and can be scheduled again; the partial unique index only stops
-- two live scheduled makeups (or two attended ones) for the same
-- original session and student.
--
-- Same tenant rules as the other coordinator slices (ADR-0011):
-- every row carries center_id, composite foreign keys stop
-- cross-tenant references, and the six ADR-0005 audit fields plus
-- soft delete are present. Student and instructor references are
-- plain user ids validated in the service (same center, active,
-- STUDENT / TEACHER-or-TA role), like enrollment and care-log
-- references: users have no (id, center_id) unique key because
-- platform accounts have a null center.
--
-- RBAC matrix section 3.3 (makeup-sessions rows): read goes to
-- SUPER_ADMIN, ACADEMIC_MANAGER, CLASS_COORDINATOR and TEACHER,
-- with TA/STUDENT/PARENT conditional -- the handler narrows those
-- to makeups they instruct, attend or are linked to as a parent.
-- Create/update (schedule/cancel) go to SUPER_ADMIN,
-- ACADEMIC_MANAGER and CLASS_COORDINATOR; attend (confirm
-- attended/no-show) additionally goes to TEACHER and TA, narrowed
-- in the handler to makeups they are responsible for. EXAMINER
-- and PLATFORM_ADMIN receive none of this: makeup sessions are
-- tenant data.
-- rooms never received the (id, center_id) unique key the other
-- tenant tables carry (same gap courses had until 0024); the
-- composite room foreign key below needs it as its target.
CREATE UNIQUE INDEX IF NOT EXISTS rooms_id_center_unique_idx
    ON rooms (id, center_id);

ALTER TABLE student_attendance DROP CONSTRAINT student_attendance_status_check;
ALTER TABLE student_attendance ADD CONSTRAINT student_attendance_status_check
    CHECK (status IN ('present', 'absent', 'excused', 'late', 'made_up'));

CREATE TABLE makeup_sessions (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    student_id UUID NOT NULL REFERENCES users(id),
    original_session_id UUID NOT NULL,
    original_class_id UUID NOT NULL,
    makeup_type TEXT NOT NULL
        CHECK (makeup_type IN ('parallel_class', 'tutor_1on1')),
    target_class_id UUID,
    target_session_id UUID,
    instructor_id UUID REFERENCES users(id),
    starts_at TIMESTAMPTZ NOT NULL,
    ends_at TIMESTAMPTZ NOT NULL,
    room_id UUID,
    meet_url TEXT CHECK (char_length(meet_url) <= 500),
    status TEXT NOT NULL DEFAULT 'scheduled'
        CHECK (status IN ('scheduled', 'attended', 'absent', 'cancelled')),
    coordinator_notes TEXT CHECK (char_length(coordinator_notes) <= 1000),
    outcome_note TEXT CHECK (char_length(outcome_note) <= 1000),
    resolved_at TIMESTAMPTZ,
    resolved_by UUID REFERENCES users(id),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    FOREIGN KEY (original_session_id, center_id)
        REFERENCES class_sessions (id, center_id),
    FOREIGN KEY (original_class_id, center_id)
        REFERENCES classes (id, center_id),
    FOREIGN KEY (target_class_id, center_id)
        REFERENCES classes (id, center_id),
    FOREIGN KEY (target_session_id, center_id)
        REFERENCES class_sessions (id, center_id),
    FOREIGN KEY (room_id, center_id)
        REFERENCES rooms (id, center_id),
    CHECK (ends_at > starts_at
        AND ends_at <= starts_at + INTERVAL '12 hours'),
    CHECK (
        (makeup_type = 'parallel_class'
            AND target_class_id IS NOT NULL
            AND target_session_id IS NOT NULL
            AND target_class_id <> original_class_id
            AND instructor_id IS NULL
            AND room_id IS NULL
            AND meet_url IS NULL)
        OR (makeup_type = 'tutor_1on1'
            AND target_class_id IS NULL
            AND target_session_id IS NULL
            AND instructor_id IS NOT NULL
            AND (room_id IS NOT NULL OR meet_url IS NOT NULL))
    ),
    CHECK (
        (status = 'scheduled'
            AND resolved_at IS NULL AND resolved_by IS NULL)
        OR (status IN ('attended', 'absent', 'cancelled')
            AND resolved_at IS NOT NULL AND resolved_by IS NOT NULL)
    )
);
-- One live scheduled makeup (and at most one attended makeup) per
-- original session and student: the service checks first and this
-- index backstops the race. Absent/cancelled rows do not block
-- scheduling the student again.
CREATE UNIQUE INDEX makeup_sessions_scheduled_original_idx
    ON makeup_sessions (original_session_id, student_id)
    WHERE status = 'scheduled' AND deleted_at IS NULL;
CREATE UNIQUE INDEX makeup_sessions_attended_original_idx
    ON makeup_sessions (original_session_id, student_id)
    WHERE status = 'attended' AND deleted_at IS NULL;
CREATE INDEX makeup_sessions_center_status_idx
    ON makeup_sessions (center_id, status, starts_at)
    WHERE deleted_at IS NULL;
CREATE INDEX makeup_sessions_student_idx
    ON makeup_sessions (center_id, student_id, starts_at)
    WHERE deleted_at IS NULL;
CREATE INDEX makeup_sessions_instructor_idx
    ON makeup_sessions (center_id, instructor_id, starts_at)
    WHERE deleted_at IS NULL AND instructor_id IS NOT NULL;
CREATE INDEX makeup_sessions_target_session_idx
    ON makeup_sessions (target_session_id)
    WHERE deleted_at IS NULL AND target_session_id IS NOT NULL;

INSERT INTO permissions (code, description) VALUES
    ('makeup-sessions:read',
        'View makeup sessions and the absent-student needs queue'),
    ('makeup-sessions:create',
        'Schedule parallel-class or one-on-one makeup sessions'),
    ('makeup-sessions:update',
        'Cancel scheduled makeup sessions'),
    ('makeup-sessions:attend',
        'Confirm makeup attendance or no-show')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN (
        'SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR',
        'TEACHER', 'TA', 'STUDENT', 'PARENT'
    )
    AND p.code = 'makeup-sessions:read'
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN ('SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR')
    AND p.code IN ('makeup-sessions:create', 'makeup-sessions:update')
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN (
        'SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR',
        'TEACHER', 'TA'
    )
    AND p.code = 'makeup-sessions:attend'
ON CONFLICT DO NOTHING;
