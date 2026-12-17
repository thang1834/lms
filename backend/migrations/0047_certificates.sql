-- Digital certificates with public verification (phase 7,
-- issue #11, US-FRP-02): SUPER_ADMIN/ACADEMIC_MANAGER issue a
-- certificate for a student of one class and may revoke it
-- with a required internal reason; anyone can verify the
-- certificate code on the public endpoint, which returns
-- only the minimal verification fields (student name, course
-- name, center name, issue date, status) and never the
-- revocation reason. Re-issuing after a revocation creates a
-- new row with a fresh code; the revoked row stays history.
--
-- Eligibility is an explicit assumption recorded in the docs
-- for the owner to confirm, because the requirements say
-- only "course completion" (glossary: attendance, scores and
-- capstone depend on the course) without a per-course rule:
-- the student is eligible when their enrollment in the class
-- is `completed` OR their capstone project in the class
-- `passed`. Anything else answers 422
-- CERTIFICATE_NOT_ELIGIBLE naming the missing condition.
-- Automatic issuance on completion (US-FRP-02 wording) is
-- not wired yet: issuance is a manager action in this slice,
-- so a human still checks the result before it is public.
--
-- Same tenant rules as the earlier slices (ADR-0011):
-- center_id on every row, composite foreign keys to class
-- and course stop cross-tenant references, and the six
-- ADR-0005 audit fields plus soft delete are present. The
-- course is copied from the class at issuance; the composite
-- foreign key to (class_id, course_id) on classes keeps the
-- pair consistent in the database, not only in the service.
-- Student/issuer/revoker references are plain user ids
-- validated in the service, like capstone: users have no
-- (id, center_id) unique key because platform accounts have
-- a null center.
--
-- The certificate code is unique over the whole table (not
-- a partial index): a code is never reused, not even after
-- revocation or soft delete (database rules section on
-- uniqueness). One live (`issued`) certificate per
-- (student, course) and per (class, student) are partial
-- unique indexes; a second live one answers 409
-- CERTIFICATE_ALREADY_ISSUED.
--
-- RBAC matrix section 3.6 (`certificates:issue/revoke`,
-- `certificates:read/verify`) stored as three permissions:
-- `certificates:issue` and `certificates:revoke` for
-- SUPER_ADMIN/ACADEMIC_MANAGER (revocation records the
-- reason and an audit entry), `certificates:read` for
-- SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR (whole
-- center), TEACHER (own class), EXAMINER (council seat on
-- the student's capstone in the class), STUDENT (own
-- certificates) and PARENT (linked child). The revocation
-- reason is shown only to the oversight roles. Verification
-- by code is public and needs no permission. TA and
-- PLATFORM_ADMIN receive none of these permissions.
CREATE UNIQUE INDEX IF NOT EXISTS classes_id_course_unique_idx
    ON classes (id, course_id);

CREATE TABLE certificates (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    class_id UUID NOT NULL,
    course_id UUID NOT NULL,
    student_id UUID NOT NULL REFERENCES users(id),
    certificate_code TEXT NOT NULL
        CHECK (char_length(certificate_code) BETWEEN 10 AND 64),
    status TEXT NOT NULL DEFAULT 'issued'
        CHECK (status IN ('issued', 'revoked')),
    grade_classification TEXT
        CHECK (grade_classification IS NULL
            OR char_length(grade_classification) BETWEEN 1 AND 100),
    issued_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    issued_by UUID NOT NULL REFERENCES users(id),
    revoked_at TIMESTAMPTZ,
    revoked_by UUID REFERENCES users(id),
    revoke_reason TEXT
        CHECK (revoke_reason IS NULL
            OR char_length(revoke_reason) BETWEEN 1 AND 1000),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    CHECK ((status = 'revoked'
            AND revoked_at IS NOT NULL
            AND revoked_by IS NOT NULL
            AND revoke_reason IS NOT NULL)
        OR (status = 'issued'
            AND revoked_at IS NULL
            AND revoked_by IS NULL
            AND revoke_reason IS NULL)),
    CHECK (revoked_at IS NULL OR revoked_at >= issued_at),
    UNIQUE (id, center_id),
    UNIQUE (certificate_code),
    FOREIGN KEY (class_id, center_id)
        REFERENCES classes (id, center_id),
    FOREIGN KEY (course_id, center_id)
        REFERENCES courses (id, center_id),
    FOREIGN KEY (class_id, course_id)
        REFERENCES classes (id, course_id)
);
CREATE UNIQUE INDEX certificates_student_course_issued_idx
    ON certificates (student_id, course_id)
    WHERE status = 'issued' AND deleted_at IS NULL;
CREATE UNIQUE INDEX certificates_class_student_issued_idx
    ON certificates (class_id, student_id)
    WHERE status = 'issued' AND deleted_at IS NULL;
CREATE INDEX certificates_center_status_idx
    ON certificates (center_id, status, issued_at DESC)
    WHERE deleted_at IS NULL;
CREATE INDEX certificates_student_idx
    ON certificates (center_id, student_id)
    WHERE deleted_at IS NULL;

INSERT INTO permissions (code, description) VALUES
    ('certificates:read', 'View certificates in scope'),
    ('certificates:issue', 'Issue a digital certificate'),
    ('certificates:revoke', 'Revoke a digital certificate with a reason')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN (
        'SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR',
        'TEACHER', 'EXAMINER', 'STUDENT', 'PARENT'
    )
    AND p.code = 'certificates:read'
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN ('SUPER_ADMIN', 'ACADEMIC_MANAGER')
    AND p.code IN ('certificates:issue', 'certificates:revoke')
ON CONFLICT DO NOTHING;
