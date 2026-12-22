-- Franchise partner and white-label
-- registry (feature 79): per-center franchise
-- partners with a prospect / negotiating /
-- active / suspended / terminated lifecycle,
-- white-label brand packages for a partner
-- (display name, colors, logo reference and
-- an unverified domain reference string, draft
-- / active), and an operational readiness
-- checklist per partner (optionally tied to
-- one package).
--
-- Boundary: this slice is the in-center
-- franchise ledger only. It stores no
-- franchise fee, price, royalty or payment
-- term, drafts no contract and asserts no
-- legal effect (legal documents and signing
-- stay in feature 78), buys no domain,
-- checks no DNS record and issues no
-- certificate: the domain is a reference
-- string staff state, unique only inside the
-- center, and activation never proves
-- ownership or resolution. It creates no
-- tenant/center and provisions nothing. It
-- also does not replace multi-center
-- branding (feature 50, migration 0109):
-- brand_profiles / brand_domains /
-- brand_templates remain the live in-center
-- multi-brand registry with hostname
-- resolution, while a package here is the
-- franchise partner's planned white-label
-- identity recorded before any tenant or
-- hostname exists. Logo is a URL or text
-- reference only -- no file is uploaded or
-- stored. Audit rows carry statuses, kinds
-- and counts only -- never organization or
-- display names, domain or logo references,
-- checklist titles or descriptions.
--
-- Assumptions pending the owner's word: the
-- partner lifecycle and its transitions,
-- activation requiring one active package
-- and every required checklist item done or
-- waived, termination returning
-- active packages to draft (suspension
-- keeps the active package reserved), one active
-- package per partner, package activation
-- requiring a domain reference and a partner
-- in negotiating/active, the checklist kinds
-- and statuses, and the roles below
-- (including whether PLATFORM_ADMIN should
-- ever see franchise data across centers --
-- not granted here).
--
-- RBAC: `franchise:read` and
-- `franchise:manage` both go to SUPER_ADMIN
-- and ACADEMIC_MANAGER only; partner records
-- are commercially sensitive, so
-- CLASS_COORDINATOR receives neither (the
-- same restriction as security testing).
-- Handlers also require a matrix role plus a
-- center scope, so a custom role holding a
-- permission alone reaches nothing.
-- PLATFORM_ADMIN receives neither: franchise
-- partners are tenant data until the owner
-- decides a platform-level view.
CREATE TABLE franchise_partners (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    code TEXT NOT NULL
        CHECK (code ~ '^[a-z0-9][a-z0-9_-]{1,79}$'),
    organization_name TEXT NOT NULL
        CHECK (char_length(organization_name) BETWEEN 2 AND 200),
    region_label TEXT
        CHECK (region_label IS NULL
            OR char_length(region_label) BETWEEN 1 AND 120),
    description TEXT
        CHECK (description IS NULL
            OR char_length(description) BETWEEN 1 AND 500),
    status TEXT NOT NULL DEFAULT 'prospect'
        CHECK (status IN (
            'prospect', 'negotiating', 'active',
            'suspended', 'terminated')),
    status_changed_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id)
);
CREATE UNIQUE INDEX franchise_partners_center_code_live_idx
    ON franchise_partners (center_id, code)
    WHERE deleted_at IS NULL;
CREATE INDEX franchise_partners_center_status_idx
    ON franchise_partners (center_id, status, created_at DESC)
    WHERE deleted_at IS NULL;

CREATE TABLE franchise_white_label_packages (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    partner_id UUID NOT NULL,
    code TEXT NOT NULL
        CHECK (code ~ '^[a-z0-9][a-z0-9_-]{1,79}$'),
    display_name TEXT NOT NULL
        CHECK (char_length(display_name) BETWEEN 2 AND 160),
    tagline TEXT
        CHECK (tagline IS NULL
            OR char_length(tagline) BETWEEN 1 AND 240),
    primary_color TEXT NOT NULL DEFAULT '#0f766e'
        CHECK (primary_color ~ '^#[0-9a-f]{6}$'),
    accent_color TEXT NOT NULL DEFAULT '#f59e0b'
        CHECK (accent_color ~ '^#[0-9a-f]{6}$'),
    logo_reference TEXT
        CHECK (logo_reference IS NULL
            OR char_length(logo_reference) BETWEEN 1 AND 500),
    -- Unverified reference string only: no DNS
    -- lookup, ownership proof or certificate
    -- is implied by storing or activating it.
    domain_reference TEXT
        CHECK (domain_reference IS NULL
            OR char_length(domain_reference) BETWEEN 4 AND 253),
    status TEXT NOT NULL DEFAULT 'draft'
        CHECK (status IN ('draft', 'active')),
    activated_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    UNIQUE (id, partner_id),
    FOREIGN KEY (partner_id, center_id)
        REFERENCES franchise_partners (id, center_id),
    CHECK (status <> 'active'
        OR domain_reference IS NOT NULL),
    CHECK ((status = 'active')
        = (activated_at IS NOT NULL))
);
CREATE UNIQUE INDEX franchise_packages_center_code_live_idx
    ON franchise_white_label_packages (center_id, code)
    WHERE deleted_at IS NULL;
-- A stated domain reference is unique inside
-- the center only; it is not a platform-wide
-- hostname claim (that is feature 50).
CREATE UNIQUE INDEX franchise_packages_center_domain_live_idx
    ON franchise_white_label_packages
        (center_id, domain_reference)
    WHERE deleted_at IS NULL
        AND domain_reference IS NOT NULL;
CREATE UNIQUE INDEX franchise_packages_partner_active_idx
    ON franchise_white_label_packages (partner_id)
    WHERE deleted_at IS NULL AND status = 'active';
CREATE INDEX franchise_packages_center_status_idx
    ON franchise_white_label_packages
        (center_id, status, created_at DESC)
    WHERE deleted_at IS NULL;
CREATE INDEX franchise_packages_partner_idx
    ON franchise_white_label_packages
        (partner_id, created_at DESC)
    WHERE deleted_at IS NULL;

CREATE TABLE franchise_checklist_items (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    partner_id UUID NOT NULL,
    package_id UUID,
    kind TEXT NOT NULL DEFAULT 'operations'
        CHECK (kind IN (
            'facility', 'training', 'branding',
            'technical', 'operations', 'other')),
    title TEXT NOT NULL
        CHECK (char_length(title) BETWEEN 2 AND 200),
    description TEXT
        CHECK (description IS NULL
            OR char_length(description) BETWEEN 1 AND 500),
    is_required BOOLEAN NOT NULL DEFAULT TRUE,
    due_date DATE,
    sort_order INTEGER NOT NULL DEFAULT 100
        CHECK (sort_order BETWEEN 1 AND 1000),
    status TEXT NOT NULL DEFAULT 'pending'
        CHECK (status IN (
            'pending', 'in_progress', 'done',
            'blocked', 'waived')),
    completed_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    FOREIGN KEY (partner_id, center_id)
        REFERENCES franchise_partners (id, center_id),
    FOREIGN KEY (package_id, center_id)
        REFERENCES franchise_white_label_packages (id, center_id),
    FOREIGN KEY (package_id, partner_id)
        REFERENCES franchise_white_label_packages (id, partner_id),
    CHECK ((status = 'done')
        = (completed_at IS NOT NULL))
);
CREATE INDEX franchise_checklist_center_status_idx
    ON franchise_checklist_items
        (center_id, status, due_date)
    WHERE deleted_at IS NULL;
CREATE INDEX franchise_checklist_partner_idx
    ON franchise_checklist_items
        (partner_id, sort_order, created_at)
    WHERE deleted_at IS NULL;
CREATE INDEX franchise_checklist_package_idx
    ON franchise_checklist_items (package_id)
    WHERE deleted_at IS NULL AND package_id IS NOT NULL;

INSERT INTO permissions (code, description) VALUES
    ('franchise:read',
     'Read the center franchise partners, white-label packages, readiness checklist and summary'),
    ('franchise:manage',
     'Create, update, transition and delete franchise partners; write and activate white-label packages; write and move readiness checklist items')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r
JOIN permissions p ON p.code = 'franchise:read'
WHERE r.code IN ('SUPER_ADMIN', 'ACADEMIC_MANAGER')
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r
JOIN permissions p ON p.code = 'franchise:manage'
WHERE r.code IN ('SUPER_ADMIN', 'ACADEMIC_MANAGER')
ON CONFLICT DO NOTHING;
