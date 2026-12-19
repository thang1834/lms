-- Retail sales and inventory (phase 8, feature 59,
-- issue #38): a per-center catalog of books, uniforms
-- and supplies with stock on hand, an append-only stock
-- movement ledger (receipts, adjustments, sales and
-- sale cancellations) and counter sales that deduct
-- stock atomically. Every table is center-scoped with
-- composite foreign keys blocking cross-tenant rows,
-- audit fields and soft delete (ADR-0005). Money is
-- whole VND in BIGINT, never a float; stock never goes
-- below zero (handler check under row locks plus the
-- CHECK constraints below).
--
-- Boundary, stated plainly: backend only, no web UI in
-- this slice. A sale records no payment: it creates no
-- course order, invoice, receipt or VietQR payload and
-- collects no money -- payment stays in the billing
-- module. There is no supplier, purchase order, barcode
-- scanning, discount, tax or multi-warehouse support
-- yet; those stay for a later slice.
--
-- Assumptions pending the owner's word: the four item
-- categories, one live SKU per center (case-insensitive),
-- low stock meaning stock at or below the reorder
-- threshold, a sale naming an optional STUDENT of the
-- center or a free-text walk-in buyer name, cancelling
-- a completed sale restoring its stock exactly once,
-- receipts/adjustments allowed on inactive items while
-- sales are not, and the role grants below (TEACHER,
-- TA, EXAMINER, STUDENT, PARENT and PLATFORM_ADMIN
-- receive nothing yet, because prices, stock and sales
-- totals are front-desk/finance data).
--
-- RBAC: `retail:read` and `retail:manage` go to
-- SUPER_ADMIN, ACADEMIC_MANAGER and CLASS_COORDINATOR
-- (the front desk sells and restocks). Handlers also
-- require a matrix role plus a center scope, so a
-- custom role holding a permission alone reaches
-- nothing.
CREATE TABLE retail_items (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    sku TEXT NOT NULL
        CHECK (char_length(sku) BETWEEN 1 AND 64),
    name TEXT NOT NULL
        CHECK (char_length(name) BETWEEN 1 AND 200),
    category TEXT NOT NULL DEFAULT 'other'
        CHECK (category IN (
            'book', 'uniform', 'supply', 'other')),
    -- Whole VND, never a float.
    unit_price_vnd BIGINT NOT NULL DEFAULT 0
        CHECK (unit_price_vnd BETWEEN 0 AND 100000000000),
    stock_quantity INTEGER NOT NULL DEFAULT 0
        CHECK (stock_quantity BETWEEN 0 AND 10000000),
    reorder_threshold INTEGER NOT NULL DEFAULT 0
        CHECK (reorder_threshold BETWEEN 0 AND 1000000),
    active BOOLEAN NOT NULL DEFAULT TRUE,
    note TEXT
        CHECK (note IS NULL
            OR char_length(note) BETWEEN 1 AND 2000),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id)
);
-- One live SKU per center, case-insensitive; the
-- handler stores SKUs upper-cased.
CREATE UNIQUE INDEX retail_items_sku_live_idx
    ON retail_items (center_id, lower(sku))
    WHERE deleted_at IS NULL;
CREATE INDEX retail_items_center_category_idx
    ON retail_items (center_id, category, active, name)
    WHERE deleted_at IS NULL;

CREATE TABLE retail_sales (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    -- Optional STUDENT of the center; a walk-in sale
    -- leaves this null and may carry a buyer name.
    student_user_id UUID REFERENCES users(id),
    buyer_name TEXT
        CHECK (buyer_name IS NULL
            OR char_length(buyer_name) BETWEEN 1 AND 200),
    status TEXT NOT NULL DEFAULT 'completed'
        CHECK (status IN ('completed', 'cancelled')),
    -- Server-computed sum of the sale lines, whole VND.
    total_vnd BIGINT NOT NULL DEFAULT 0
        CHECK (total_vnd >= 0),
    note TEXT
        CHECK (note IS NULL
            OR char_length(note) BETWEEN 1 AND 2000),
    cancelled_at TIMESTAMPTZ,
    cancelled_by UUID REFERENCES users(id),
    cancel_reason TEXT
        CHECK (cancel_reason IS NULL
            OR char_length(cancel_reason) BETWEEN 1 AND 500),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    CHECK ((status = 'cancelled')
        = (cancelled_at IS NOT NULL
            AND cancelled_by IS NOT NULL)),
    UNIQUE (id, center_id)
);
-- Composite foreign keys reference (id, center_id); PostgreSQL
-- requires the referenced columns to be unique.
ALTER TABLE retail_sales ADD CONSTRAINT retail_sales_id_center_key UNIQUE (id, center_id);
CREATE INDEX retail_sales_center_status_idx
    ON retail_sales (center_id, status, created_at DESC)
    WHERE deleted_at IS NULL;
CREATE INDEX retail_sales_student_idx
    ON retail_sales (center_id, student_user_id, created_at DESC)
    WHERE deleted_at IS NULL;

CREATE TABLE retail_sale_lines (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL,
    sale_id UUID NOT NULL,
    item_id UUID NOT NULL,
    -- Snapshots: renaming or repricing an item later
    -- never rewrites a past sale.
    sku_snapshot TEXT NOT NULL,
    name_snapshot TEXT NOT NULL,
    unit_price_vnd BIGINT NOT NULL
        CHECK (unit_price_vnd BETWEEN 0 AND 100000000000),
    quantity INTEGER NOT NULL
        CHECK (quantity BETWEEN 1 AND 100000),
    line_total_vnd BIGINT NOT NULL
        CHECK (line_total_vnd >= 0),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    FOREIGN KEY (sale_id, center_id)
        REFERENCES retail_sales(id, center_id),
    FOREIGN KEY (item_id, center_id)
        REFERENCES retail_items(id, center_id),
    -- Duplicate items in one request are merged by the
    -- handler, so one line per item per sale.
    UNIQUE (sale_id, item_id),
    UNIQUE (id, center_id)
);
CREATE INDEX retail_sale_lines_sale_idx
    ON retail_sale_lines (center_id, sale_id)
    WHERE deleted_at IS NULL;

-- Append-only stock ledger: every change to
-- retail_items.stock_quantity writes one row here in
-- the same transaction. Manual receipts/adjustments
-- carry a mandatory reason (enforced by the handler);
-- sale/cancellation rows link back to their sale.
CREATE TABLE retail_stock_movements (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL,
    item_id UUID NOT NULL,
    sale_id UUID,
    kind TEXT NOT NULL
        CHECK (kind IN (
            'receipt', 'adjustment', 'sale', 'cancellation')),
    delta INTEGER NOT NULL CHECK (delta <> 0),
    quantity_after INTEGER NOT NULL
        CHECK (quantity_after BETWEEN 0 AND 10000000),
    reason TEXT
        CHECK (reason IS NULL
            OR char_length(reason) BETWEEN 1 AND 500),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    FOREIGN KEY (item_id, center_id)
        REFERENCES retail_items(id, center_id),
    FOREIGN KEY (sale_id, center_id)
        REFERENCES retail_sales(id, center_id),
    CHECK ((kind IN ('sale', 'cancellation'))
        = (sale_id IS NOT NULL)),
    CHECK (kind <> 'receipt' OR delta > 0),
    CHECK (kind <> 'sale' OR delta < 0),
    CHECK (kind <> 'cancellation' OR delta > 0),
    UNIQUE (id, center_id)
);
CREATE INDEX retail_stock_movements_item_idx
    ON retail_stock_movements (center_id, item_id, created_at DESC)
    WHERE deleted_at IS NULL;

INSERT INTO permissions (code, description) VALUES
    ('retail:read',
     'View retail items, stock movements, sales and summary'),
    ('retail:manage',
     'Manage retail items and stock, record and cancel sales')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN ('SUPER_ADMIN', 'ACADEMIC_MANAGER',
                 'CLASS_COORDINATOR')
    AND p.code IN ('retail:read', 'retail:manage')
ON CONFLICT DO NOTHING;
