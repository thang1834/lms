-- Teacher/TA leave requests (phase 3, feature 37):
-- one center-scoped leave_requests row per leave a
-- TEACHER or TA asks for themselves -- annual, sick,
-- personal, unpaid or other -- over an explicit
-- starts_at/ends_at window with a reason, decided in
-- one step by a manager (pending -> approved /
-- rejected, or cancelled by the requester while still
-- pending). This is the owning module the generic
-- approval workflow (0076) deliberately did not
-- execute: leave itself lives here, next to the weekly
-- availability calendar (0039). Separation of duties
-- is a database CHECK as well as a handler rule: the
-- requester can never be the decider, and a rejection
-- always carries its decision note. One teacher/TA
-- can never hold two overlapping pending or approved
-- leaves: an exclusion constraint over the window
-- (btree_gist, already installed by 0039) enforces it
-- in the database, the handler checks first so the
-- caller gets a stable 409 instead of a raw error.
--
-- Boundary, stated plainly: this slice records and
-- decides leave only. Approving a row does NOT cancel
-- or reassign the teacher's sessions, post substitute
-- requests, change the availability calendar, adjust
-- payroll or send a notification -- those wirings are
-- later slices. No web UI in this slice either.
--
-- Assumptions pending the owner's word: the five
-- leave types below, the role grants (request for
-- TEACHER/TA only, read for SUPER_ADMIN,
-- ACADEMIC_MANAGER, TEACHER and TA with non-deciders
-- seeing only their own requests, decide for
-- SUPER_ADMIN and ACADEMIC_MANAGER only), the ban on
-- deciding one's own request, the required note on
-- rejection, a reason always being required, no
-- minimum lead time (retroactive sick leave is
-- allowed), a window of at most 366 days, and cancel
-- being the requester's own pending request only.
--
-- RBAC: `leave-requests:request` (create, cancel own
-- pending), `leave-requests:read` (list, detail,
-- summary, narrowed to own rows for non-deciders) and
-- `leave-requests:decide` (approve/reject another
-- staff member's pending leave request).
CREATE TABLE leave_requests (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    requested_by UUID NOT NULL REFERENCES users(id),
    leave_type TEXT NOT NULL
        CHECK (leave_type IN (
            'annual', 'sick', 'personal', 'unpaid', 'other')),
    starts_at TIMESTAMPTZ NOT NULL,
    ends_at TIMESTAMPTZ NOT NULL,
    CHECK (ends_at > starts_at),
    -- At most 366 days per request (assumption above).
    CHECK (ends_at - starts_at <= INTERVAL '366 days'),
    -- Why the leave is asked; shown to the decider,
    -- never written to the audit log.
    reason TEXT NOT NULL
        CHECK (char_length(reason) BETWEEN 1 AND 1000),
    status TEXT NOT NULL DEFAULT 'pending'
        CHECK (status IN (
            'pending', 'approved', 'rejected', 'cancelled')),
    decided_by UUID REFERENCES users(id),
    decided_at TIMESTAMPTZ,
    decision_note TEXT
        CHECK (decision_note IS NULL
            OR char_length(decision_note) BETWEEN 1 AND 1000),
    -- A decision stamps decider and time together;
    -- pending and cancelled rows carry neither (the
    -- cancel actor lands in updated_by and the audit
    -- log), and a rejection always explains itself.
    CHECK ((status IN ('approved', 'rejected'))
        = (decided_by IS NOT NULL AND decided_at IS NOT NULL)),
    CHECK (status <> 'rejected' OR decision_note IS NOT NULL),
    CHECK (status IN ('approved', 'rejected')
        OR decision_note IS NULL),
    -- Separation of duties: nobody decides their own
    -- leave, enforced here as well as in the handler.
    CHECK (decided_by IS NULL OR decided_by <> requested_by),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    -- No two overlapping pending/approved leaves for
    -- the same person; touching windows are fine
    -- (half-open range), rejected/cancelled rows and
    -- soft-deleted rows free their window.
    EXCLUDE USING gist (
        requested_by WITH =,
        tstzrange(starts_at, ends_at) WITH &&)
        WHERE (deleted_at IS NULL
            AND status IN ('pending', 'approved')),
    UNIQUE (id, center_id)
);
-- Leave board: requests of the center by status,
-- soonest leave first.
CREATE INDEX leave_requests_center_status_starts_live_idx
    ON leave_requests (center_id, status, starts_at)
    WHERE deleted_at IS NULL;
-- Type-filtered board and the summary aggregation.
CREATE INDEX leave_requests_center_type_status_live_idx
    ON leave_requests (center_id, leave_type, status)
    WHERE deleted_at IS NULL;
-- One requester's own requests, soonest first (the
-- non-decider scope and the overlap check).
CREATE INDEX leave_requests_center_requester_starts_live_idx
    ON leave_requests (center_id, requested_by, starts_at)
    WHERE deleted_at IS NULL;

INSERT INTO permissions (code, description) VALUES
    ('leave-requests:request',
     'Create own teacher/TA leave requests and cancel own pending ones'),
    ('leave-requests:read',
     'View teacher/TA leave requests (deciders center-wide, others own only) and the summary'),
    ('leave-requests:decide',
     'Approve or reject another staff member''s pending teacher/TA leave request')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN ('TEACHER', 'TA')
    AND p.code = 'leave-requests:request'
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN ('SUPER_ADMIN', 'ACADEMIC_MANAGER',
                 'TEACHER', 'TA')
    AND p.code = 'leave-requests:read'
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN ('SUPER_ADMIN', 'ACADEMIC_MANAGER')
    AND p.code = 'leave-requests:decide'
ON CONFLICT DO NOTHING;
