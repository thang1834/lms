-- Generic approval workflow (phase 1, feature 52):
-- one center-scoped approval_requests row per request a
-- staff member puts to a manager -- class transfer,
-- enrollment deferral, tuition refund, discount, payroll
-- adjustment, leave request or other -- with an optional
-- generic subject id (no foreign key: the subject may
-- live in any module, so this table never owns it), an
-- optional non-negative amount in minor units, an
-- optional due time and a single-step decision
-- (pending -> approved / rejected, or cancelled while
-- still pending). Separation of duties is a database
-- CHECK as well as a handler rule: the requester can
-- never be the decider, and a rejection always carries
-- its decision note.
--
-- Boundary, stated plainly: this slice records and
-- decides requests only. Approving a row does NOT
-- execute the underlying transfer, deferral, refund,
-- discount, payroll adjustment or leave -- the owning
-- module still performs (or refuses) that action under
-- its own rules -- it sends no notification, and there
-- is no multi-level approval chain yet (one decision
-- step; a two-level flow such as coordinator transfers
-- keeps its own endpoints).
--
-- Assumptions pending the owner's word: the seven
-- request types below, the role grants (request/read
-- for SUPER_ADMIN, ACADEMIC_MANAGER, CLASS_COORDINATOR
-- and TEACHER, with non-deciders seeing only their own
-- requests; decide for SUPER_ADMIN and ACADEMIC_MANAGER
-- only), the ban on deciding one's own request, and
-- the required note on rejection.
--
-- RBAC: `approvals:request` (create, cancel own pending
-- or, for SUPER_ADMIN, any pending), `approvals:read`
-- (list, detail, summary, narrowed to own rows for
-- non-deciders) and `approvals:decide` (approve/reject
-- another staff member's pending request).
CREATE TABLE approval_requests (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    request_type TEXT NOT NULL
        CHECK (request_type IN (
            'class_transfer', 'enrollment_deferral',
            'tuition_refund', 'discount',
            'payroll_adjustment', 'leave_request', 'other')),
    -- Generic pointer to the record the request is about
    -- (an enrollment, an order, a payroll line, ...).
    -- Deliberately no foreign key: the subject belongs
    -- to its own module and may not exist as one table.
    subject_id UUID,
    title TEXT NOT NULL
        CHECK (char_length(title) BETWEEN 1 AND 200),
    description TEXT
        CHECK (description IS NULL
            OR char_length(description) BETWEEN 1 AND 2000),
    -- Optional amount in minor units (integer money,
    -- never a float); the currency/unit meaning belongs
    -- to the request type's owning module.
    amount_minor BIGINT
        CHECK (amount_minor IS NULL OR amount_minor >= 0),
    requested_by UUID NOT NULL REFERENCES users(id),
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
    -- request, enforced here as well as in the handler.
    CHECK (decided_by IS NULL OR decided_by <> requested_by),
    due_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id)
);
-- Approval board: requests of the center by status,
-- soonest due first.
CREATE INDEX approval_requests_center_status_due_live_idx
    ON approval_requests (center_id, status, due_at)
    WHERE deleted_at IS NULL;
-- Type-filtered board and the summary aggregation.
CREATE INDEX approval_requests_center_type_status_live_idx
    ON approval_requests (center_id, request_type, status)
    WHERE deleted_at IS NULL;
-- One requester's own requests, newest first (the
-- non-decider scope).
CREATE INDEX approval_requests_center_requester_live_idx
    ON approval_requests (center_id, requested_by, created_at)
    WHERE deleted_at IS NULL;
-- Overdue pending requests for the summary count.
CREATE INDEX approval_requests_center_overdue_pending_idx
    ON approval_requests (center_id, due_at)
    WHERE deleted_at IS NULL AND status = 'pending'
        AND due_at IS NOT NULL;

INSERT INTO permissions (code, description) VALUES
    ('approvals:request',
     'Create generic approval requests and cancel pending ones (own, or any for SUPER_ADMIN)'),
    ('approvals:read',
     'View generic approval requests (deciders center-wide, others own only) and the summary'),
    ('approvals:decide',
     'Approve or reject another staff member''s pending generic approval request')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN ('SUPER_ADMIN', 'ACADEMIC_MANAGER',
                 'CLASS_COORDINATOR', 'TEACHER')
    AND p.code IN ('approvals:request', 'approvals:read')
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN ('SUPER_ADMIN', 'ACADEMIC_MANAGER')
    AND p.code = 'approvals:decide'
ON CONFLICT DO NOTHING;
