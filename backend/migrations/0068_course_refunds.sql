-- Tuition refunds for paid course orders (phase 8,
-- ADR-0012): before the course starts the unused tuition
-- is refunded in full; after partial study the refund is
-- pro-rated by the sessions not yet attended, minus a
-- per-center administrative fee. A refund is its own
-- transaction record (never an edit of the order) and
-- needs two people: the staff member who creates the
-- request can neither approve/reject it nor record the
-- payout (four-eyes, enforced in the handler and by the
-- CHECK constraints below, mirroring payroll 0051).
--
-- refund_policies holds the one per-center setting the
-- policy needs today: the administrative fee in integer
-- VND deducted from a partial-study refund. No row means
-- a fee of 0 until the center configures one - the amount
-- itself is the owner's decision, so nothing is seeded.
-- The fee never applies to a before-start (zero attended
-- sessions) refund, which ADR-0012 refunds at 100%.
--
-- course_refunds snapshots every input of the amount at
-- creation (order final amount, total/attended sessions,
-- fee), so a later tuition, session-count or fee change
-- never reprices a pending refund. One non-rejected
-- refund per order: a rejected request frees the order
-- for a corrected one, an approved/paid one closes it.
-- Money is integer VND, never float. Recording the
-- payout (method + reference, entered by staff after the
-- manual bank transfer or cash payment) withdraws the
-- course enrollment in the same transaction; no bank
-- account is stored and no payout is sent by the system.
--
-- Same tenant rules as the earlier slices (ADR-0011):
-- center_id on every business row, composite foreign key
-- stops a cross-tenant order reference, and the six
-- ADR-0005 audit fields plus soft delete are present.
-- The refund code is unique system-wide like the order
-- code, so a receipt reference can never be ambiguous.
--
-- RBAC matrix section 3.7 (`refunds:create/approve`):
-- create, read and approve go to SUPER_ADMIN and
-- ACADEMIC_MANAGER (the two finance roles the matrix
-- names); configuring the fee is SUPER_ADMIN only.
-- CLASS_COORDINATOR, TEACHER, TA, EXAMINER, STUDENT,
-- PARENT and PLATFORM_ADMIN receive none of them in this
-- slice: a refund is tenant financial data, and student/
-- parent self-service requests wait for the owner's
-- decision on the request channel.
CREATE TABLE refund_policies (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    admin_fee_vnd BIGINT NOT NULL DEFAULT 0
        CHECK (admin_fee_vnd BETWEEN 0 AND 1000000000000),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id)
);
-- One live policy per center.
CREATE UNIQUE INDEX refund_policies_center_live_idx
    ON refund_policies (center_id)
    WHERE deleted_at IS NULL;

CREATE TABLE course_refunds (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    -- Unique system-wide, like the order code, so a
    -- payout reference names exactly one refund.
    refund_code TEXT NOT NULL UNIQUE
        CHECK (refund_code ~ '^RFD[A-Z0-9]{10}$'),
    order_id UUID NOT NULL,
    -- Amount snapshot at creation; the order row itself
    -- is never repriced or edited by a refund.
    order_final_amount_vnd BIGINT NOT NULL
        CHECK (order_final_amount_vnd BETWEEN 1 AND 1000000000000),
    total_sessions INTEGER NOT NULL
        CHECK (total_sessions BETWEEN 1 AND 500),
    attended_sessions INTEGER NOT NULL
        CHECK (attended_sessions BETWEEN 0 AND 500),
    gross_refund_vnd BIGINT NOT NULL
        CHECK (gross_refund_vnd BETWEEN 0 AND 1000000000000),
    admin_fee_vnd BIGINT NOT NULL DEFAULT 0
        CHECK (admin_fee_vnd BETWEEN 0 AND 1000000000000),
    refund_amount_vnd BIGINT NOT NULL
        CHECK (refund_amount_vnd BETWEEN 1 AND 1000000000000),
    reason TEXT NOT NULL
        CHECK (char_length(reason) BETWEEN 1 AND 1000),
    status TEXT NOT NULL DEFAULT 'pending'
        CHECK (status IN ('pending', 'approved', 'rejected', 'paid')),
    requested_by UUID NOT NULL REFERENCES users(id),
    decided_by UUID REFERENCES users(id),
    decided_at TIMESTAMPTZ,
    decision_note TEXT
        CHECK (decision_note IS NULL
            OR char_length(decision_note) BETWEEN 1 AND 1000),
    payout_method TEXT
        CHECK (payout_method IS NULL
            OR payout_method IN ('bank_transfer', 'cash')),
    payout_reference TEXT
        CHECK (payout_reference IS NULL
            OR char_length(payout_reference) BETWEEN 1 AND 100),
    paid_by UUID REFERENCES users(id),
    paid_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    CHECK (attended_sessions <= total_sessions),
    CHECK (gross_refund_vnd <= order_final_amount_vnd),
    CHECK (refund_amount_vnd = gross_refund_vnd - admin_fee_vnd),
    -- The fee only ever applies to a partial-study refund.
    CHECK (attended_sessions > 0 OR admin_fee_vnd = 0),
    CHECK ((status = 'pending')
        = (decided_by IS NULL AND decided_at IS NULL)),
    CHECK (status <> 'rejected' OR decision_note IS NOT NULL),
    CHECK ((status = 'paid')
        = (payout_method IS NOT NULL AND paid_by IS NOT NULL
            AND paid_at IS NOT NULL)),
    -- Four-eyes (ADR-0012): the requester never decides
    -- or pays out their own refund.
    CHECK (decided_by IS NULL OR decided_by <> requested_by),
    CHECK (paid_by IS NULL OR paid_by <> requested_by),
    UNIQUE (id, center_id),
    FOREIGN KEY (order_id, center_id)
        REFERENCES course_orders (id, center_id)
);
-- One non-rejected refund per order, ever: approval and
-- payout close the order, rejection frees it for a
-- corrected request.
CREATE UNIQUE INDEX course_refunds_order_live_idx
    ON course_refunds (order_id)
    WHERE status <> 'rejected' AND deleted_at IS NULL;
CREATE INDEX course_refunds_center_status_idx
    ON course_refunds (center_id, status, created_at DESC)
    WHERE deleted_at IS NULL;

INSERT INTO permissions (code, description) VALUES
    ('refunds:create', 'Create a tuition refund request for a paid course order'),
    ('refunds:read', 'View tuition refund requests and the refund policy'),
    ('refunds:approve', 'Approve, reject and record payout of a tuition refund'),
    ('refunds:configure', 'Configure the per-center refund administrative fee')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN ('SUPER_ADMIN', 'ACADEMIC_MANAGER')
    AND p.code IN ('refunds:create', 'refunds:read', 'refunds:approve')
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code = 'SUPER_ADMIN'
    AND p.code = 'refunds:configure'
ON CONFLICT DO NOTHING;
