-- Substitute teacher marketplace: second phase-6 teacher slice
-- (issue #10, FR-SUB-02; FR-SUB-01 weekly availability and the
-- automatic same-subject matching/notification of FR-SUB-02 stay
-- later slices, so this table only carries the request itself).
--
-- A teacher who cannot teach one of their future sessions posts
-- a substitute request with a reason category (sick, business
-- trip, family, other -- the FR-SUB-02 examples) and a handover
-- note. Another teacher of the same center claims it (open ->
-- claimed, first claim wins under a row lock in the handler),
-- then a center manager approves or rejects the claim. Approval
-- writes the substitute into class_sessions.teacher_id for that
-- one session only (the class-level teacher is untouched), which
-- is the same session-level assignment FR-SCH-03 describes, so
-- the cockpit, coordinator board, attendance and timesheet all
-- read the substitute as the effective teacher with no extra
-- plumbing; the substitute's check-in then lands in
-- teacher_attendance under their own id and payroll reads it
-- from there. The requester (or a manager) may cancel while the
-- request is open or claimed; an approved request is final in
-- this slice (undoing it is a manager reschedule, FR-SCH-03).
--
-- At most one live (open or claimed) request per session by
-- partial unique index; rejected/cancelled/approved requests
-- keep their history and a fresh request may be posted after a
-- rejection or cancellation. Same tenant rules as the cockpit
-- slice (ADR-0011): center_id on the row, composite foreign
-- keys stop cross-tenant references to the session/class, the
-- six ADR-0005 audit fields plus soft delete. Teacher and
-- manager references are plain user ids validated in the
-- service (active account, TEACHER role for requester and
-- substitute); users have no (id, center_id) unique key because
-- platform accounts have a null center.
--
-- RBAC matrix section 3.3 (substitute:* rows): read goes to
-- SUPER_ADMIN, ACADEMIC_MANAGER, CLASS_COORDINATOR (whole
-- center) and TEACHER (the open marketplace, plus requests they
-- posted or claimed). Create and claim are TEACHER-only (the
-- requester posts their own session, a peer claims it); approve
-- is the three manager roles; cancel is the requester or a
-- manager. TA, EXAMINER, STUDENT, PARENT and PLATFORM_ADMIN
-- receive none of this.
CREATE TABLE substitute_requests (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    session_id UUID NOT NULL,
    class_id UUID NOT NULL,
    requesting_teacher_id UUID NOT NULL REFERENCES users(id),
    substitute_teacher_id UUID REFERENCES users(id),
    reason_category TEXT NOT NULL
        CHECK (reason_category IN
            ('sick', 'business_trip', 'family', 'other')),
    reason_note TEXT
        CHECK (char_length(reason_note) <= 500),
    handover_note TEXT
        CHECK (char_length(handover_note) <= 2000),
    status TEXT NOT NULL DEFAULT 'open'
        CHECK (status IN
            ('open', 'claimed', 'approved', 'rejected', 'cancelled')),
    claimed_at TIMESTAMPTZ,
    decided_by UUID REFERENCES users(id),
    decided_at TIMESTAMPTZ,
    decision_note TEXT
        CHECK (char_length(decision_note) <= 500),
    cancelled_by UUID REFERENCES users(id),
    cancelled_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    FOREIGN KEY (session_id, center_id)
        REFERENCES class_sessions (id, center_id),
    FOREIGN KEY (class_id, center_id)
        REFERENCES classes (id, center_id),
    -- The substitute is never the requester.
    CHECK (substitute_teacher_id IS NULL
        OR substitute_teacher_id <> requesting_teacher_id),
    -- Status shape: open has no substitute yet; claimed and
    -- approved name the substitute and the claim instant;
    -- approved/rejected record who decided and when; cancelled
    -- records who cancelled and when.
    CHECK (
        (status = 'open'
            AND substitute_teacher_id IS NULL
            AND claimed_at IS NULL
            AND decided_by IS NULL AND decided_at IS NULL
            AND cancelled_by IS NULL AND cancelled_at IS NULL)
        OR (status = 'claimed'
            AND substitute_teacher_id IS NOT NULL
            AND claimed_at IS NOT NULL
            AND decided_by IS NULL AND decided_at IS NULL
            AND cancelled_by IS NULL AND cancelled_at IS NULL)
        OR (status IN ('approved', 'rejected')
            AND substitute_teacher_id IS NOT NULL
            AND claimed_at IS NOT NULL
            AND decided_by IS NOT NULL AND decided_at IS NOT NULL
            AND cancelled_by IS NULL AND cancelled_at IS NULL)
        OR (status = 'cancelled'
            AND cancelled_by IS NOT NULL AND cancelled_at IS NOT NULL
            AND decided_by IS NULL AND decided_at IS NULL)
    )
);
CREATE UNIQUE INDEX substitute_requests_session_live_idx
    ON substitute_requests (session_id)
    WHERE deleted_at IS NULL AND status IN ('open', 'claimed');
CREATE INDEX substitute_requests_center_status_idx
    ON substitute_requests (center_id, status, created_at DESC)
    WHERE deleted_at IS NULL;
CREATE INDEX substitute_requests_requester_idx
    ON substitute_requests (requesting_teacher_id, created_at DESC)
    WHERE deleted_at IS NULL;
CREATE INDEX substitute_requests_substitute_idx
    ON substitute_requests (substitute_teacher_id, created_at DESC)
    WHERE deleted_at IS NULL AND substitute_teacher_id IS NOT NULL;

INSERT INTO permissions (code, description) VALUES
    ('substitute:read',
        'View substitute teacher requests'),
    ('substitute:create',
        'Post a substitute request for own session'),
    ('substitute:claim',
        'Claim an open substitute request'),
    ('substitute:approve',
        'Approve or reject a claimed substitute request'),
    ('substitute:cancel',
        'Cancel a substitute request')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN (
        'SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR'
    )
    AND p.code IN (
        'substitute:read',
        'substitute:approve',
        'substitute:cancel'
    )
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code = 'TEACHER'
    AND p.code IN (
        'substitute:read',
        'substitute:create',
        'substitute:claim',
        'substitute:cancel'
    )
ON CONFLICT DO NOTHING;
