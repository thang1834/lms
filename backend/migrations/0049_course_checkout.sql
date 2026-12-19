-- Course store checkout and VietQR payment (phase 8,
-- issue #12, FR-CRS-01..04, FR-DISC-02): a student (or a
-- linked parent, or front-desk staff naming the student)
-- enrolls into a free published course in one click, or
-- checks out a paid published course: the server prices
-- the order from the listed tuition, optionally redeems
-- one discount code in the same transaction (migration
-- 0048, reference = order code), snapshots the amounts
-- and the beneficiary bank account, and returns a dynamic
-- VietQR Napas247 payload whose transfer content carries
-- the unique order code. The Casso webhook
-- (POST /api/v1/webhooks/payment, ADR-0011) authenticates
-- by shared secret, matches amount and order code, and
-- activates the course enrollment exactly once.
--
-- Course enrollment is its own table: the existing
-- enrollments table (0017) is class-based, while a store
-- purchase grants access to a course before (or without)
-- a class assignment. One live active course enrollment
-- per (course, student); withdrawing soft-deletes the row
-- so history is kept and the student can buy again.
--
-- Money is integer VND, never float (api-specification
-- section 1.5). An order keeps the price snapshot taken
-- at checkout; later tuition changes never reprice a
-- pending order. One live pending order per
-- (course, student) and an optional caller
-- Idempotency-Key unique per (center, creator) stop a
-- double click from creating two orders or spending a
-- discount use twice (external-integrations.md 2.3).
-- Pending orders expire after the configured TTL; expiry
-- is applied lazily on read/checkout/webhook in this
-- slice (no background job yet), and a discount use spent
-- on an order that expires unpaid is not restored
-- automatically - both are explicit assumptions pending
-- the owner's decision, reconciled manually meanwhile.
--
-- payment_webhook_events is the immutable transaction
-- log: one row per provider transaction, unique on
-- (provider, provider_transaction_id), never updated or
-- hard-deleted, so a replayed webhook answers idempotent
-- success without activating twice and every mismatch
-- (wrong amount, expired order, unknown code) stays
-- reconcilable. It deliberately has no soft-delete or
-- audit-by fields; received_at and the raw payload are
-- the record.
--
-- Same tenant rules as the earlier slices (ADR-0011):
-- center_id on every business row, composite foreign keys
-- stop cross-tenant course/discount/order references, and
-- the six ADR-0005 audit fields plus soft delete are
-- present on course_orders and course_enrollments. The
-- order code is unique system-wide because the webhook
-- looks it up from transfer content alone. Student and
-- creator references are plain user ids validated in the
-- service, like certificates and discounts.
--
-- RBAC matrix section 3.7 (`payments:create`,
-- `payments:read`): create (free enroll and checkout)
-- goes to SUPER_ADMIN and CLASS_COORDINATOR naming the
-- student (front desk), STUDENT for themself and PARENT
-- for a linked child; read adds ACADEMIC_MANAGER for
-- operations oversight. TEACHER, TA, EXAMINER and
-- PLATFORM_ADMIN receive neither: payment is tenant
-- financial data. The webhook uses no user permission;
-- it authenticates by the provider secret instead.
CREATE TABLE course_orders (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    -- Unique system-wide: the webhook finds the order from
    -- the transfer content alone, before any center scope.
    order_code TEXT NOT NULL UNIQUE
        CHECK (order_code ~ '^CRS[A-Z0-9]{10}$'),
    course_id UUID NOT NULL,
    student_id UUID NOT NULL REFERENCES users(id),
    discount_id UUID,
    discount_code TEXT
        CHECK (discount_code IS NULL
            OR discount_code ~ '^[A-Z0-9][A-Z0-9_-]{2,49}$'),
    list_amount_vnd BIGINT NOT NULL
        CHECK (list_amount_vnd BETWEEN 1 AND 1000000000000),
    discount_amount_vnd BIGINT NOT NULL DEFAULT 0
        CHECK (discount_amount_vnd BETWEEN 0 AND 1000000000000),
    final_amount_vnd BIGINT NOT NULL
        CHECK (final_amount_vnd BETWEEN 0 AND 1000000000000),
    status TEXT NOT NULL DEFAULT 'pending'
        CHECK (status IN ('pending', 'paid', 'expired', 'cancelled')),
    transfer_content TEXT NOT NULL
        CHECK (char_length(transfer_content) BETWEEN 1 AND 100),
    -- Beneficiary snapshot at checkout; null only for an
    -- order a 100% discount already settled.
    bank_bin TEXT
        CHECK (bank_bin IS NULL OR bank_bin ~ '^[0-9]{6}$'),
    bank_account_number TEXT
        CHECK (bank_account_number IS NULL
            OR char_length(bank_account_number) BETWEEN 1 AND 30),
    bank_account_name TEXT
        CHECK (bank_account_name IS NULL
            OR char_length(bank_account_name) BETWEEN 1 AND 100),
    idempotency_key TEXT
        CHECK (idempotency_key IS NULL
            OR char_length(idempotency_key) BETWEEN 1 AND 100),
    expires_at TIMESTAMPTZ NOT NULL,
    paid_at TIMESTAMPTZ,
    provider_transaction_id TEXT
        CHECK (provider_transaction_id IS NULL
            OR char_length(provider_transaction_id) BETWEEN 1 AND 100),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    CHECK (discount_amount_vnd <= list_amount_vnd),
    CHECK (final_amount_vnd = list_amount_vnd - discount_amount_vnd),
    CHECK ((discount_id IS NULL) = (discount_code IS NULL)),
    CHECK (paid_at IS NULL OR status = 'paid'),
    UNIQUE (id, center_id),
    FOREIGN KEY (course_id, center_id) REFERENCES courses (id, center_id),
    FOREIGN KEY (discount_id, center_id) REFERENCES discounts (id, center_id)
);
-- Composite foreign keys reference (id, center_id); PostgreSQL
-- requires the referenced columns to be unique.
ALTER TABLE course_orders ADD CONSTRAINT course_orders_id_center_key UNIQUE (id, center_id);
-- One live pending order per student and course: a second
-- checkout returns the pending order instead of creating
-- a rival one (and never spends a second discount use).
CREATE UNIQUE INDEX course_orders_pending_student_course_idx
    ON course_orders (course_id, student_id)
    WHERE status = 'pending' AND deleted_at IS NULL;
CREATE UNIQUE INDEX course_orders_idempotency_idx
    ON course_orders (center_id, created_by, idempotency_key)
    WHERE idempotency_key IS NOT NULL AND deleted_at IS NULL;
CREATE INDEX course_orders_center_status_idx
    ON course_orders (center_id, status, created_at DESC)
    WHERE deleted_at IS NULL;
CREATE INDEX course_orders_student_idx
    ON course_orders (center_id, student_id, created_at DESC)
    WHERE deleted_at IS NULL;

CREATE TABLE course_enrollments (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    course_id UUID NOT NULL,
    student_id UUID NOT NULL REFERENCES users(id),
    -- How access was granted: free one-click enrollment or
    -- a paid (possibly fully discounted) order.
    source TEXT NOT NULL
        CHECK (source IN ('free', 'paid')),
    order_id UUID,
    status TEXT NOT NULL DEFAULT 'active'
        CHECK (status IN ('active', 'withdrawn', 'completed')),
    enrolled_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    withdrawn_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    CHECK (withdrawn_at IS NULL OR status = 'withdrawn'),
    CHECK ((source = 'paid') = (order_id IS NOT NULL)),
    UNIQUE (id, center_id),
    FOREIGN KEY (course_id, center_id) REFERENCES courses (id, center_id),
    FOREIGN KEY (order_id, center_id) REFERENCES course_orders (id, center_id)
);
CREATE UNIQUE INDEX course_enrollments_course_student_active_idx
    ON course_enrollments (course_id, student_id)
    WHERE status = 'active' AND deleted_at IS NULL;
CREATE INDEX course_enrollments_student_idx
    ON course_enrollments (center_id, student_id, created_at DESC)
    WHERE deleted_at IS NULL;

-- Immutable provider transaction log. center_id/order_id
-- stay null when the transfer content names no known
-- order; the row is still recorded for reconciliation.
CREATE TABLE payment_webhook_events (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    provider TEXT NOT NULL
        CHECK (provider IN ('casso')),
    provider_transaction_id TEXT NOT NULL
        CHECK (char_length(provider_transaction_id) BETWEEN 1 AND 100),
    center_id UUID REFERENCES centers(id),
    order_id UUID,
    amount_vnd BIGINT NOT NULL,
    description TEXT NOT NULL DEFAULT '',
    outcome TEXT NOT NULL
        CHECK (outcome IN (
            'matched', 'amount_mismatch', 'account_mismatch',
            'order_not_found', 'order_expired', 'already_paid',
            'ignored_non_positive'
        )),
    raw_payload JSONB NOT NULL,
    received_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (provider, provider_transaction_id),
    FOREIGN KEY (order_id, center_id) REFERENCES course_orders (id, center_id)
);
CREATE INDEX payment_webhook_events_order_idx
    ON payment_webhook_events (order_id, received_at DESC);
CREATE INDEX payment_webhook_events_outcome_idx
    ON payment_webhook_events (outcome, received_at DESC);

INSERT INTO permissions (code, description) VALUES
    ('payments:create', 'Enroll into a free course or check out a paid course'),
    ('payments:read', 'View course orders and course enrollments')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN ('SUPER_ADMIN', 'CLASS_COORDINATOR', 'STUDENT', 'PARENT')
    AND p.code = 'payments:create'
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN (
        'SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR',
        'STUDENT', 'PARENT'
    )
    AND p.code = 'payments:read'
ON CONFLICT DO NOTHING;
