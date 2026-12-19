-- Paid practice-exam packs by attempt credits / validity
-- period (phase 8 supplement, feature 99, issue #171): the
-- center sells packs of practice attempts (or unlimited
-- attempts for a validity period) scoped to one subject or
-- to every subject, through the existing VietQR checkout
-- and Casso webhook flow of migration 0049. A pack order
-- snapshots the price and the pack terms at checkout, the
-- webhook activates a student entitlement exactly once,
-- and starting a practice attempt inside the pack scope
-- charges one credit with a conditional atomic update in
-- the same transaction that creates the attempt, so two
-- concurrent starts can never spend the last credit twice.
-- An expired or exhausted pack blocks new attempts only:
-- attempts, papers and results already produced stay
-- readable and submittable, nothing already done is locked.
--
-- Practice scope: a published pack covering a subject
-- turns that subject's quick (practice) quizzes into
-- pack-gated attempts; midterm and final-module quizzes
-- are class exams and are never charged. With no published
-- pack covering the subject, quick quizzes stay free as
-- before, so configuring the first pack is what switches
-- the paywall on (explicit assumption pending the owner's
-- decision, recorded in the API specification).
--
-- attempt_credits NULL means unlimited attempts inside the
-- validity period (a time-based pack); a number means that
-- many attempts, still bounded by validity_days. Money is
-- integer VND, never float. A zero-price pack settles
-- immediately at checkout like a 100% discount. Buying
-- again while an entitlement is live is a top-up: each paid
-- order grants its own entitlement and consumption spends
-- the subject-specific, earliest-expiring one first.
--
-- Same tenant rules as the earlier slices (ADR-0011):
-- center_id on every business row, composite foreign keys
-- stop cross-tenant pack/subject/order/attempt references,
-- and the six ADR-0005 audit fields plus soft delete are
-- present on the catalog, order and entitlement tables.
-- practice_pack_usages is the immutable charge ledger (one
-- row per charged attempt, unique per attempt), so every
-- credit spent is reconcilable. The pack order code is
-- unique system-wide because the webhook looks it up from
-- transfer content alone, exactly like course orders.
-- payment_webhook_events gains the pack-order reference;
-- one event names at most one order of either kind.
--
-- RBAC: `practice-packs:manage` (catalog configuration)
-- goes to SUPER_ADMIN and ACADEMIC_MANAGER only;
-- `practice-packs:read` (published catalog, own/linked
-- entitlements) adds CLASS_COORDINATOR, STUDENT and
-- PARENT. Buying reuses `payments:create` and order reads
-- reuse `payments:read` from migration 0049, so the buyer
-- roles match course checkout (STUDENT themself, PARENT a
-- linked child, SUPER_ADMIN/CLASS_COORDINATOR naming the
-- student). TEACHER, TA, EXAMINER and PLATFORM_ADMIN
-- receive neither new permission.
CREATE TABLE practice_packs (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    code TEXT NOT NULL
        CHECK (code ~ '^[A-Z0-9][A-Z0-9_-]{2,49}$'),
    name TEXT NOT NULL
        CHECK (char_length(name) BETWEEN 1 AND 200),
    description TEXT
        CHECK (description IS NULL
            OR char_length(description) BETWEEN 1 AND 2000),
    -- Null scope covers every subject of the center.
    subject_id UUID,
    price_vnd BIGINT NOT NULL
        CHECK (price_vnd BETWEEN 0 AND 1000000000000),
    -- Null means unlimited attempts inside the validity
    -- period (time-based pack).
    attempt_credits INTEGER
        CHECK (attempt_credits IS NULL
            OR attempt_credits BETWEEN 1 AND 100000),
    validity_days INTEGER NOT NULL
        CHECK (validity_days BETWEEN 1 AND 3650),
    status TEXT NOT NULL DEFAULT 'draft'
        CHECK (status IN ('draft', 'published', 'archived')),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    FOREIGN KEY (subject_id, center_id)
        REFERENCES subjects (id, center_id)
);
CREATE UNIQUE INDEX practice_packs_center_code_live_idx
    ON practice_packs (center_id, code)
    WHERE deleted_at IS NULL;
CREATE INDEX practice_packs_center_status_idx
    ON practice_packs (center_id, status, created_at DESC)
    WHERE deleted_at IS NULL;

CREATE TABLE practice_pack_orders (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    -- Unique system-wide: the webhook finds the order from
    -- the transfer content alone, before any center scope.
    order_code TEXT NOT NULL UNIQUE
        CHECK (order_code ~ '^PCK[A-Z0-9]{10}$'),
    pack_id UUID NOT NULL,
    student_id UUID NOT NULL REFERENCES users(id),
    -- Terms snapshot at checkout: later pack edits never
    -- reprice a pending order nor change a paid grant.
    pack_code TEXT NOT NULL
        CHECK (pack_code ~ '^[A-Z0-9][A-Z0-9_-]{2,49}$'),
    pack_name TEXT NOT NULL
        CHECK (char_length(pack_name) BETWEEN 1 AND 200),
    subject_id UUID,
    attempt_credits INTEGER
        CHECK (attempt_credits IS NULL
            OR attempt_credits BETWEEN 1 AND 100000),
    validity_days INTEGER NOT NULL
        CHECK (validity_days BETWEEN 1 AND 3650),
    amount_vnd BIGINT NOT NULL
        CHECK (amount_vnd BETWEEN 0 AND 1000000000000),
    status TEXT NOT NULL DEFAULT 'pending'
        CHECK (status IN ('pending', 'paid', 'expired', 'cancelled')),
    transfer_content TEXT NOT NULL
        CHECK (char_length(transfer_content) BETWEEN 1 AND 100),
    -- Beneficiary snapshot at checkout; null only for a
    -- zero-price order that settled immediately.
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
    CHECK (paid_at IS NULL OR status = 'paid'),
    UNIQUE (id, center_id),
    FOREIGN KEY (pack_id, center_id)
        REFERENCES practice_packs (id, center_id),
    FOREIGN KEY (subject_id, center_id)
        REFERENCES subjects (id, center_id)
);
-- Composite foreign keys reference (id, center_id); PostgreSQL
-- requires the referenced columns to be unique.
ALTER TABLE practice_pack_orders ADD CONSTRAINT practice_pack_orders_id_center_key UNIQUE (id, center_id);
-- One live pending order per student and pack: a second
-- checkout returns the pending order instead of creating
-- a rival one.
CREATE UNIQUE INDEX practice_pack_orders_pending_student_pack_idx
    ON practice_pack_orders (pack_id, student_id)
    WHERE status = 'pending' AND deleted_at IS NULL;
CREATE UNIQUE INDEX practice_pack_orders_idempotency_idx
    ON practice_pack_orders (center_id, created_by, idempotency_key)
    WHERE idempotency_key IS NOT NULL AND deleted_at IS NULL;
CREATE INDEX practice_pack_orders_center_status_idx
    ON practice_pack_orders (center_id, status, created_at DESC)
    WHERE deleted_at IS NULL;
CREATE INDEX practice_pack_orders_student_idx
    ON practice_pack_orders (center_id, student_id, created_at DESC)
    WHERE deleted_at IS NULL;

CREATE TABLE student_practice_packs (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    pack_id UUID NOT NULL,
    -- The paid order that granted this entitlement; one
    -- entitlement per order, so a replayed webhook or a
    -- repeated activation can never grant twice.
    order_id UUID NOT NULL,
    student_id UUID NOT NULL REFERENCES users(id),
    -- Grant snapshot copied from the order: catalog edits
    -- or archiving the pack never change a live grant.
    subject_id UUID,
    total_credits INTEGER
        CHECK (total_credits IS NULL
            OR total_credits BETWEEN 1 AND 100000),
    remaining_credits INTEGER
        CHECK (remaining_credits IS NULL
            OR remaining_credits BETWEEN 0 AND 100000),
    status TEXT NOT NULL DEFAULT 'active'
        CHECK (status IN ('active', 'revoked')),
    starts_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    expires_at TIMESTAMPTZ NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    CHECK ((total_credits IS NULL) = (remaining_credits IS NULL)),
    CHECK (remaining_credits IS NULL
        OR remaining_credits <= total_credits),
    CHECK (expires_at > starts_at),
    UNIQUE (id, center_id),
    FOREIGN KEY (pack_id, center_id)
        REFERENCES practice_packs (id, center_id),
    FOREIGN KEY (order_id, center_id)
        REFERENCES practice_pack_orders (id, center_id),
    FOREIGN KEY (subject_id, center_id)
        REFERENCES subjects (id, center_id)
);
-- Composite foreign keys reference (id, center_id); PostgreSQL
-- requires the referenced columns to be unique.
ALTER TABLE student_practice_packs ADD CONSTRAINT student_practice_packs_id_center_key UNIQUE (id, center_id);
CREATE UNIQUE INDEX student_practice_packs_order_live_idx
    ON student_practice_packs (order_id)
    WHERE deleted_at IS NULL;
CREATE INDEX student_practice_packs_student_idx
    ON student_practice_packs (center_id, student_id, expires_at)
    WHERE deleted_at IS NULL AND status = 'active';

-- Immutable charge ledger: one row per charged attempt.
-- credits_charged is 1 for a credit pack and 0 for an
-- unlimited time-based pack (the attempt is still recorded
-- so usage inside the validity period stays auditable).
CREATE TABLE practice_pack_usages (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    student_pack_id UUID NOT NULL,
    student_id UUID NOT NULL REFERENCES users(id),
    quiz_id UUID NOT NULL,
    attempt_id UUID NOT NULL,
    credits_charged INTEGER NOT NULL
        CHECK (credits_charged IN (0, 1)),
    remaining_after INTEGER
        CHECK (remaining_after IS NULL
            OR remaining_after BETWEEN 0 AND 100000),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    FOREIGN KEY (student_pack_id, center_id)
        REFERENCES student_practice_packs (id, center_id),
    FOREIGN KEY (quiz_id, center_id)
        REFERENCES quizzes (id, center_id),
    FOREIGN KEY (attempt_id, center_id)
        REFERENCES quiz_attempts (id, center_id)
);
CREATE UNIQUE INDEX practice_pack_usages_attempt_idx
    ON practice_pack_usages (attempt_id);
CREATE INDEX practice_pack_usages_student_pack_idx
    ON practice_pack_usages (student_pack_id, created_at DESC);

-- One webhook event names at most one order, of either
-- kind; the pack reference joins the immutable log of
-- migration 0049 instead of a second provider log.
ALTER TABLE payment_webhook_events
    ADD COLUMN practice_pack_order_id UUID,
    ADD CONSTRAINT payment_webhook_events_one_order_check
        CHECK (order_id IS NULL OR practice_pack_order_id IS NULL),
    ADD CONSTRAINT payment_webhook_events_pack_order_fk
        FOREIGN KEY (practice_pack_order_id, center_id)
        REFERENCES practice_pack_orders (id, center_id);

INSERT INTO permissions (code, description) VALUES
    ('practice-packs:manage', 'Configure practice-exam packs'),
    ('practice-packs:read', 'View practice packs and own pack entitlements')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN ('SUPER_ADMIN', 'ACADEMIC_MANAGER')
    AND p.code = 'practice-packs:manage'
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN (
        'SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR',
        'STUDENT', 'PARENT'
    )
    AND p.code = 'practice-packs:read'
ON CONFLICT DO NOTHING;
