-- Tuition invoices, installment debt schedules and payment
-- receipts (phase 8, feature 33/34, issue #12).
--
-- An invoice is the center's receivable document for one
-- student: issued by finance staff either standalone (the
-- staff member states the total, e.g. tuition collected at
-- the front desk) or from a course order (the server takes
-- the order's final amount snapshot, never a client-sent
-- price). The total is split server-side into 1..24
-- installments (integer VND, the remainder lands on the
-- last installment so the parts always sum to the total),
-- each with its own due date. Recording a collection is a
-- manual staff action (cash, bank transfer or VietQR
-- reference entered after the money arrived): every
-- collection writes an immutable receipt row with its own
-- code, partial payments are allowed, overpaying an
-- installment is refused, and the system itself never
-- moves money or stores a bank account. Invoice and
-- installment paid amounts are maintained in the same
-- transaction as the receipt insert under row locks, so
-- the debt figures can never drift from the receipts.
--
-- Voiding is only possible before any collection (RBAC
-- matrix 3.7: cancelling an invoice that already has
-- transactions goes through refund/adjustment instead).
-- Overdue is derived from due dates at read time, never
-- stored, so no background job is needed to age the debt.
-- Explicit assumptions pending the owner's decision: no
-- late fee or interest, no e-invoice provider integration
-- (feature 34's tax invoice submission is a later slice),
-- no automatic VietQR collection matching for installments
-- yet, and the invoice template is the in-app document.
--
-- Same tenant rules as the earlier slices (ADR-0011):
-- center_id on every business row, composite foreign keys
-- stop cross-tenant student/course/order/invoice
-- references, and the six ADR-0005 audit fields plus soft
-- delete are present. Invoice and receipt codes are unique
-- system-wide like the order code.
--
-- RBAC matrix section 3.7: invoices:create goes to
-- SUPER_ADMIN, ACADEMIC_MANAGER and CLASS_COORDINATOR
-- (finance delegation), invoices:cancel to SUPER_ADMIN and
-- ACADEMIC_MANAGER, invoices:read additionally to STUDENT
-- (own) and PARENT (linked child); recording a collection
-- reuses payments:create but the handler narrows it to
-- SUPER_ADMIN and CLASS_COORDINATOR (front-desk collection),
-- so a student/parent can never mark their own debt paid.
CREATE TABLE tuition_invoices (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    -- Unique system-wide, like the order code, so a receipt
    -- or transfer reference names exactly one invoice.
    invoice_code TEXT NOT NULL UNIQUE
        CHECK (invoice_code ~ '^INV[A-Z0-9]{10}$'),
    student_id UUID NOT NULL REFERENCES users(id),
    course_id UUID,
    order_id UUID,
    title TEXT NOT NULL
        CHECK (char_length(title) BETWEEN 1 AND 200),
    total_amount_vnd BIGINT NOT NULL
        CHECK (total_amount_vnd BETWEEN 1 AND 1000000000000),
    paid_amount_vnd BIGINT NOT NULL DEFAULT 0
        CHECK (paid_amount_vnd BETWEEN 0 AND 1000000000000),
    status TEXT NOT NULL DEFAULT 'unpaid'
        CHECK (status IN ('unpaid', 'partially_paid', 'paid', 'void')),
    -- Due date of the last installment (the invoice-level
    -- deadline shown in debt lists).
    due_date DATE NOT NULL,
    installment_count INTEGER NOT NULL
        CHECK (installment_count BETWEEN 1 AND 24),
    voided_by UUID REFERENCES users(id),
    voided_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    CHECK (paid_amount_vnd <= total_amount_vnd),
    CHECK ((status = 'paid') = (paid_amount_vnd = total_amount_vnd)),
    CHECK (status <> 'partially_paid'
        OR (paid_amount_vnd > 0 AND paid_amount_vnd < total_amount_vnd)),
    CHECK (status <> 'unpaid' OR paid_amount_vnd = 0),
    -- Void only before any collection (matrix 3.7).
    CHECK (status <> 'void' OR paid_amount_vnd = 0),
    CHECK ((status = 'void') = (voided_by IS NOT NULL AND voided_at IS NOT NULL)),
    UNIQUE (id, center_id),
    FOREIGN KEY (course_id, center_id) REFERENCES courses (id, center_id),
    FOREIGN KEY (order_id, center_id) REFERENCES course_orders (id, center_id)
);
-- One live invoice per course order: re-issuing returns a
-- conflict instead of double-billing the same order.
CREATE UNIQUE INDEX tuition_invoices_order_live_idx
    ON tuition_invoices (order_id)
    WHERE order_id IS NOT NULL AND status <> 'void' AND deleted_at IS NULL;
CREATE INDEX tuition_invoices_center_status_idx
    ON tuition_invoices (center_id, status, created_at DESC)
    WHERE deleted_at IS NULL;
CREATE INDEX tuition_invoices_student_idx
    ON tuition_invoices (center_id, student_id, created_at DESC)
    WHERE deleted_at IS NULL;

CREATE TABLE invoice_installments (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    invoice_id UUID NOT NULL,
    sequence INTEGER NOT NULL CHECK (sequence BETWEEN 1 AND 24),
    amount_vnd BIGINT NOT NULL
        CHECK (amount_vnd BETWEEN 1 AND 1000000000000),
    paid_amount_vnd BIGINT NOT NULL DEFAULT 0
        CHECK (paid_amount_vnd BETWEEN 0 AND 1000000000000),
    due_date DATE NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    CHECK (paid_amount_vnd <= amount_vnd),
    UNIQUE (id, center_id),
    UNIQUE (invoice_id, sequence),
    FOREIGN KEY (invoice_id, center_id)
        REFERENCES tuition_invoices (id, center_id)
);
CREATE INDEX invoice_installments_due_idx
    ON invoice_installments (center_id, due_date)
    WHERE deleted_at IS NULL;

-- Immutable collection receipts: one row per recorded
-- payment, never updated or soft-deleted by the API (a
-- mistaken collection is corrected through the refund /
-- adjustment flow, not by editing history).
CREATE TABLE invoice_receipts (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    receipt_code TEXT NOT NULL UNIQUE
        CHECK (receipt_code ~ '^RCP[A-Z0-9]{10}$'),
    invoice_id UUID NOT NULL,
    installment_id UUID NOT NULL,
    student_id UUID NOT NULL REFERENCES users(id),
    amount_vnd BIGINT NOT NULL
        CHECK (amount_vnd BETWEEN 1 AND 1000000000000),
    method TEXT NOT NULL
        CHECK (method IN ('cash', 'bank_transfer', 'vietqr')),
    reference TEXT
        CHECK (reference IS NULL OR char_length(reference) BETWEEN 1 AND 100),
    received_by UUID NOT NULL REFERENCES users(id),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    FOREIGN KEY (invoice_id, center_id)
        REFERENCES tuition_invoices (id, center_id),
    FOREIGN KEY (installment_id, center_id)
        REFERENCES invoice_installments (id, center_id)
);
CREATE INDEX invoice_receipts_invoice_idx
    ON invoice_receipts (center_id, invoice_id, created_at DESC)
    WHERE deleted_at IS NULL;
CREATE INDEX invoice_receipts_student_idx
    ON invoice_receipts (center_id, student_id, created_at DESC)
    WHERE deleted_at IS NULL;

INSERT INTO permissions (code, description) VALUES
    ('invoices:create', 'Issue a tuition invoice with an installment schedule'),
    ('invoices:read', 'View tuition invoices, debt and payment receipts'),
    ('invoices:cancel', 'Void a tuition invoice before any collection')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN ('SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR')
    AND p.code IN ('invoices:create', 'invoices:read')
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN ('SUPER_ADMIN', 'ACADEMIC_MANAGER')
    AND p.code = 'invoices:cancel'
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN ('STUDENT', 'PARENT')
    AND p.code = 'invoices:read'
ON CONFLICT DO NOTHING;
