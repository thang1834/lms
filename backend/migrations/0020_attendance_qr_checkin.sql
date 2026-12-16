-- Student QR self check-in: phase-3 attendance slice (issue #7,
-- student side; automatic absence/late alerts and PARENT child read
-- are later slices).
--
-- Anti-proxy rules live in the token lifecycle: the assigned
-- teacher/TA or a CLASS_COORDINATOR opens a code for one session,
-- the plain token (256 bits of randomness) is returned exactly once
-- for display as a QR code, and only its peppered SHA-256 hash is
-- stored here. A code expires after five minutes and creating a new
-- code revokes the previous live code of the session (rotation), so
-- a photographed or forwarded code stops working quickly. The
-- student must be signed in as themselves and actively enrolled in
-- the session's class; the server derives present/late from the
-- scheduled start, exactly like teacher check-in.
--
-- Same tenant rules as student attendance (ADR-0011): every row
-- carries center_id, deletes are soft, and composite foreign keys
-- stop a code from pointing at another center's class or session.
-- One live (unrevoked) code per session is enforced by the partial
-- unique index below; expired codes stay as history until rotated.
CREATE TABLE attendance_qr_codes (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    class_id UUID NOT NULL,
    session_id UUID NOT NULL,
    token_hash TEXT NOT NULL,
    created_by UUID REFERENCES users(id),
    expires_at TIMESTAMPTZ NOT NULL,
    revoked_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    deleted_at TIMESTAMPTZ,
    UNIQUE (id, center_id),
    FOREIGN KEY (class_id, center_id) REFERENCES classes (id, center_id),
    FOREIGN KEY (session_id, center_id)
        REFERENCES class_sessions (id, center_id)
);
CREATE UNIQUE INDEX attendance_qr_codes_token_hash_live_idx
    ON attendance_qr_codes (token_hash) WHERE deleted_at IS NULL;
CREATE UNIQUE INDEX attendance_qr_codes_session_live_idx
    ON attendance_qr_codes (session_id)
    WHERE revoked_at IS NULL AND deleted_at IS NULL;
CREATE INDEX attendance_qr_codes_session_idx
    ON attendance_qr_codes (session_id, created_at)
    WHERE deleted_at IS NULL;

-- How an attendance row was recorded: staff marking on the sheet,
-- or the student checking themselves in with a QR code. A QR
-- check-in never overwrites an existing row (including a staff
-- absent/excused record); staff correction through the sheet flips
-- the source back to 'staff'.
ALTER TABLE student_attendance
    ADD COLUMN checkin_source TEXT NOT NULL DEFAULT 'staff'
        CHECK (checkin_source IN ('staff', 'qr'));

-- RBAC matrix section 3.5: STUDENT self check-in by QR is the
-- conditional attendance:create grant, narrowed in the handler to
-- the student's own actively enrolled class. Opening/rotating the
-- code goes to the TEACHER/TA assigned to the session and to
-- CLASS_COORDINATOR for the center; SUPER_ADMIN and
-- ACADEMIC_MANAGER do not open codes for other people's sessions,
-- mirroring teacher check-in. PARENT child read still waits for
-- its own slice. PLATFORM_ADMIN receives none of these: attendance
-- is tenant data.
INSERT INTO permissions (code, description) VALUES
    ('attendance:qr-code-create',
        'Open and rotate the QR check-in code of a class session'),
    ('attendance:self-checkin',
        'Check in to a class session as a student with a QR code')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN ('TEACHER', 'TA', 'CLASS_COORDINATOR')
    AND p.code = 'attendance:qr-code-create'
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code = 'STUDENT'
    AND p.code = 'attendance:self-checkin'
ON CONFLICT DO NOTHING;
