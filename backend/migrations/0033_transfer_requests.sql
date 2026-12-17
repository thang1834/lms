-- Class transfer and deferral requests: phase-5 coordinator slice
-- (issue #9, FR-COORD-TRANS-01), after the today board (0030),
-- class broadcasts (0031) and student care logs (0032).
--
-- One row is one request to move a student to another class
-- (transfer) or to pause the course for at most six months
-- (deferral). The coordinator proposes, an academic manager (or
-- super admin) other than the proposer approves or rejects: the
-- two-level approval of the requirement is enforced in the service
-- (approver role + different person), while this table stores who
-- proposed, who reviewed, when and the review note.
--
-- sessions_attended / total_sessions / reserved_credit_vnd are a
-- snapshot taken when the request is created: sessions already
-- held by the source class that the student attended (present or
-- late), the course total_sessions and the remaining tuition
-- estimate reserved_credit_vnd = tuition_fee_vnd * remaining /
-- total_sessions in integer VND. The estimate uses the course
-- reference tuition because no finance/invoice module exists yet;
-- it stays NULL when the course carries no reference tuition, so
-- no amount is invented.
--
-- Approving a deferral moves the source enrollment to the new
-- 'deferred' status added below: the row stays live (not soft
-- deleted) so the class roster can still show it, but every seat
-- count, broadcast recipient snapshot, attendance roster and the
-- care queue already filter on status = 'active', so a deferred
-- student occupies no seat and receives no class traffic. There
-- is no resume endpoint in this slice; re-enrolling the student
-- later creates a fresh active row and the deferred row remains
-- history (the one-active-enrollment unique index is unchanged).
--
-- Same tenant rules as care logs (ADR-0011): every row carries
-- center_id, composite foreign keys stop cross-tenant references,
-- and the six ADR-0005 audit fields plus soft delete are present.
-- The student and staff references are plain user ids validated in
-- the service, like enrollment and care-log references: users have
-- no (id, center_id) unique key because platform accounts have a
-- null center.
--
-- RBAC matrix section 3.4 (transfers rows): the dedicated
-- coordinator:transfer-read / coordinator:transfer-write
-- permissions (propose) go to SUPER_ADMIN, ACADEMIC_MANAGER and
-- CLASS_COORDINATOR for their whole center (the CLASS_COORDINATOR
-- campus assignment scope waits for campus assignment, like the
-- other coordinator reads); coordinator:transfer-approve goes
-- only to SUPER_ADMIN and ACADEMIC_MANAGER, and the handler also
-- refuses the proposer as reviewer. STUDENT/PARENT self-service
-- requests from the matrix wait for their own slice, so they are
-- not granted yet. PLATFORM_ADMIN receives none of this: transfer
-- requests are tenant data.
ALTER TABLE enrollments DROP CONSTRAINT enrollments_status_check;
ALTER TABLE enrollments ADD CONSTRAINT enrollments_status_check
    CHECK (status IN ('active', 'withdrawn', 'completed', 'deferred'));

CREATE TABLE transfer_requests (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    request_type TEXT NOT NULL
        CHECK (request_type IN ('transfer', 'deferral')),
    student_id UUID NOT NULL REFERENCES users(id),
    source_enrollment_id UUID NOT NULL,
    source_class_id UUID NOT NULL,
    target_class_id UUID,
    reason TEXT NOT NULL CHECK (char_length(reason) BETWEEN 1 AND 1000),
    status TEXT NOT NULL DEFAULT 'pending'
        CHECK (status IN ('pending', 'approved', 'rejected')),
    deferral_start_date DATE,
    deferral_end_date DATE,
    sessions_attended INTEGER NOT NULL DEFAULT 0
        CHECK (sessions_attended >= 0),
    total_sessions INTEGER CHECK (total_sessions > 0),
    reserved_credit_vnd BIGINT CHECK (reserved_credit_vnd >= 0),
    resulting_enrollment_id UUID,
    requested_by UUID REFERENCES users(id),
    reviewed_by UUID REFERENCES users(id),
    reviewed_at TIMESTAMPTZ,
    review_note TEXT CHECK (char_length(review_note) <= 1000),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    FOREIGN KEY (source_enrollment_id, center_id)
        REFERENCES enrollments (id, center_id),
    FOREIGN KEY (source_class_id, center_id)
        REFERENCES classes (id, center_id),
    FOREIGN KEY (target_class_id, center_id)
        REFERENCES classes (id, center_id),
    FOREIGN KEY (resulting_enrollment_id, center_id)
        REFERENCES enrollments (id, center_id),
    CHECK (
        (request_type = 'transfer'
            AND target_class_id IS NOT NULL
            AND target_class_id <> source_class_id
            AND deferral_start_date IS NULL
            AND deferral_end_date IS NULL)
        OR (request_type = 'deferral'
            AND target_class_id IS NULL
            AND deferral_start_date IS NOT NULL
            AND deferral_end_date IS NOT NULL
            AND deferral_end_date >= deferral_start_date
            AND deferral_end_date
                <= (deferral_start_date + INTERVAL '6 months')::date)
    ),
    CHECK (
        (status = 'pending' AND reviewed_by IS NULL AND reviewed_at IS NULL)
        OR (status IN ('approved', 'rejected')
            AND reviewed_by IS NOT NULL AND reviewed_at IS NOT NULL)
    )
);
-- One open request per source enrollment: a second pending
-- transfer/deferral for the same enrollment is refused by the
-- service and backstopped here.
CREATE UNIQUE INDEX transfer_requests_pending_enrollment_idx
    ON transfer_requests (source_enrollment_id)
    WHERE status = 'pending' AND deleted_at IS NULL;
CREATE INDEX transfer_requests_center_status_idx
    ON transfer_requests (center_id, status, created_at DESC)
    WHERE deleted_at IS NULL;
CREATE INDEX transfer_requests_student_idx
    ON transfer_requests (center_id, student_id, created_at DESC)
    WHERE deleted_at IS NULL;

INSERT INTO permissions (code, description) VALUES
    ('coordinator:transfer-read',
        'View class transfer and deferral requests'),
    ('coordinator:transfer-write',
        'Propose class transfer and deferral requests'),
    ('coordinator:transfer-approve',
        'Approve or reject class transfer and deferral requests')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN ('SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR')
    AND p.code IN ('coordinator:transfer-read', 'coordinator:transfer-write')
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN ('SUPER_ADMIN', 'ACADEMIC_MANAGER')
    AND p.code = 'coordinator:transfer-approve'
ON CONFLICT DO NOTHING;
