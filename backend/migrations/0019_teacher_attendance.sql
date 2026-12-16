-- Teacher/TA timesheet check-in and check-out: phase-3 attendance
-- slice (issue #7, staff side; QR self check-in and absence/late
-- alerts are later slices).
--
-- Same tenant rules as student attendance (ADR-0011): every row
-- carries center_id, deletes are soft, and composite foreign keys
-- stop a timesheet row from pointing at another center's class or
-- session. The staff reference is a plain user id validated in the
-- service (assigned to the session as teacher or assistant, directly
-- or through the class); users have no (id, center_id) unique key to
-- reference compositely because platform accounts have a null center.
--
-- One live row per (session, staff member) is enforced by the partial
-- unique index below: check-in creates the row, check-out completes
-- it, and a second check-in for the same session is a conflict, not
-- a second shift. Status is derived on the server at check-in
-- (on_time when check-in is at or before the session start, late
-- afterwards with late_minutes counted from the scheduled start);
-- actual_duration_minutes is derived at check-out. recorded_by is
-- whoever pressed the button: the staff member themselves, or a
-- CLASS_COORDINATOR recording on their behalf with a mandatory
-- reason in note / check_out_note (RBAC matrix 3.5).
CREATE TABLE teacher_attendance (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    class_id UUID NOT NULL,
    session_id UUID NOT NULL,
    staff_user_id UUID NOT NULL REFERENCES users(id),
    staff_role TEXT NOT NULL CHECK (staff_role IN ('teacher', 'assistant')),
    status TEXT NOT NULL CHECK (status IN ('on_time', 'late')),
    check_in_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    check_out_at TIMESTAMPTZ,
    late_minutes INTEGER NOT NULL DEFAULT 0 CHECK (late_minutes >= 0),
    actual_duration_minutes INTEGER
        CHECK (actual_duration_minutes IS NULL
            OR actual_duration_minutes >= 0),
    note TEXT,
    check_out_note TEXT,
    recorded_by UUID REFERENCES users(id),
    check_out_recorded_by UUID REFERENCES users(id),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    deleted_at TIMESTAMPTZ,
    CHECK (check_out_at IS NULL OR check_out_at >= check_in_at),
    UNIQUE (id, center_id),
    FOREIGN KEY (class_id, center_id) REFERENCES classes (id, center_id),
    FOREIGN KEY (session_id, center_id)
        REFERENCES class_sessions (id, center_id)
);
CREATE UNIQUE INDEX teacher_attendance_session_staff_live_idx
    ON teacher_attendance (session_id, staff_user_id)
    WHERE deleted_at IS NULL;
CREATE INDEX teacher_attendance_center_staff_idx
    ON teacher_attendance (center_id, staff_user_id, check_in_at)
    WHERE deleted_at IS NULL;
CREATE INDEX teacher_attendance_session_idx
    ON teacher_attendance (session_id) WHERE deleted_at IS NULL;

-- RBAC matrix section 3.5. Check-in/check-out goes to TEACHER and
-- TA for sessions they teach or assist, and to CLASS_COORDINATOR
-- recording on behalf of the assigned staff with a reason (the
-- handler narrows all three to the session assignment);
-- SUPER_ADMIN and ACADEMIC_MANAGER do not check in for other people.
-- Timesheet read goes to SUPER_ADMIN, ACADEMIC_MANAGER and
-- CLASS_COORDINATOR for the center, and to TEACHER/TA for their own
-- sessions and their own list (narrowed in the handler). The
-- automatic late alert after 10 minutes and payroll stay later
-- phases, so no alert/payroll permission is granted here.
-- PLATFORM_ADMIN receives none of these: timesheets are tenant data.
INSERT INTO permissions (code, description) VALUES
    ('attendance:teacher-checkin',
        'Check in and out of a teaching session, or record it on behalf'),
    ('timesheets:read', 'View teacher/TA timesheets')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN ('TEACHER', 'TA', 'CLASS_COORDINATOR')
    AND p.code = 'attendance:teacher-checkin'
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN (
        'SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR',
        'TEACHER', 'TA'
    )
    AND p.code = 'timesheets:read'
ON CONFLICT DO NOTHING;
