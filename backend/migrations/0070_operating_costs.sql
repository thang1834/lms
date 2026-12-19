-- Operating cost management (phase 9, feature 89,
-- issue #54): the monthly cost ledger and per-category
-- budget thresholds behind observability-and-slo.md
-- section 8. Staff record real provider invoice amounts
-- (never estimates) per cost group and month; the summary
-- endpoint totals each group for a month and flags groups
-- at or over their budget so the section 7 alert rule
-- "notification/AI cost exceeds the period budget" has
-- numbers to judge.
--
-- Categories are the seven cost groups of section 8 plus
-- `other`: infrastructure (server/container, database,
-- object storage, bandwidth), observability (log/metric/
-- trace ingest and retention), notification (Zalo OA /
-- SMS / email / push), payment (VietQR / Casso fees),
-- video (video/meeting subscriptions or self-hosted
-- minutes), ai (tokens/calls per feature) and einvoice
-- (e-invoice/accounting fees).
--
-- Boundary, stated plainly: this is a manual ledger. The
-- application does not call any provider billing API,
-- read invoices, move money or store provider
-- credentials; amounts are integer VND typed by staff
-- from the real invoice. Automatic collection from
-- provider APIs and proactive over-budget notifications
-- are later slices once the owner picks providers and an
-- alert channel. No default budget is seeded: a category
-- without a budget row simply has no threshold, because
-- budget figures are an owner decision, not a constant.
--
-- RBAC: operating costs are center finance, so
-- `operating-costs:read`/`operating-costs:record` go to
-- SUPER_ADMIN and ACADEMIC_MANAGER of the center only
-- (assumption pending the owner's word; CLASS_COORDINATOR
-- and TEACHER are not granted, PLATFORM_ADMIN receives
-- none because the ledger is tenant data). Handlers also
-- require one of those matrix roles, so a custom role
-- holding the permission alone reaches nothing, matching
-- the analytics reads.
CREATE TABLE operating_cost_entries (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    category TEXT NOT NULL
        CHECK (category IN (
            'infrastructure', 'observability', 'notification',
            'payment', 'video', 'ai', 'einvoice', 'other')),
    -- Billing month as `YYYY-MM`; monthly reporting is the
    -- cadence section 8 proposes.
    period_month TEXT NOT NULL
        CHECK (period_month ~ '^[0-9]{4}-(0[1-9]|1[0-2])$'),
    amount_vnd BIGINT NOT NULL
        CHECK (amount_vnd BETWEEN 0 AND 1000000000000),
    -- Human label of the provider (for example the SMS
    -- vendor name); never a credential or signed URL.
    provider TEXT
        CHECK (provider IS NULL
            OR char_length(provider) BETWEEN 1 AND 120),
    note TEXT
        CHECK (note IS NULL
            OR char_length(note) BETWEEN 1 AND 1000),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id)
);
-- Monthly summary and filtered list lookups.
CREATE INDEX operating_cost_entries_center_period_live_idx
    ON operating_cost_entries (center_id, period_month, category)
    WHERE deleted_at IS NULL;
CREATE INDEX operating_cost_entries_center_created_live_idx
    ON operating_cost_entries (center_id, created_at DESC)
    WHERE deleted_at IS NULL;

CREATE TABLE operating_cost_budgets (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    category TEXT NOT NULL
        CHECK (category IN (
            'infrastructure', 'observability', 'notification',
            'payment', 'video', 'ai', 'einvoice', 'other')),
    period_month TEXT NOT NULL
        CHECK (period_month ~ '^[0-9]{4}-(0[1-9]|1[0-2])$'),
    -- Monthly ceiling for the group; 0 means no spend is
    -- allowed that month. No row means no threshold.
    budget_amount_vnd BIGINT NOT NULL
        CHECK (budget_amount_vnd BETWEEN 0 AND 1000000000000),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id)
);
-- One live budget per center, group and month; the
-- upsert endpoint conflicts on this index.
CREATE UNIQUE INDEX operating_cost_budgets_center_category_period_live_idx
    ON operating_cost_budgets (center_id, category, period_month)
    WHERE deleted_at IS NULL;

INSERT INTO permissions (code, description) VALUES
    ('operating-costs:read',
     'View the operating cost ledger, budgets and monthly summary'),
    ('operating-costs:record',
     'Record operating cost entries and set monthly budgets')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN ('SUPER_ADMIN', 'ACADEMIC_MANAGER')
    AND p.code IN ('operating-costs:read', 'operating-costs:record')
ON CONFLICT DO NOTHING;
