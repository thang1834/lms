-- Multi-center / multi-brand registry
-- (feature 50): one center can run several
-- brands (for example a kids program and an
-- adult program under different names), each
-- brand carries its own display name, tagline,
-- colors, logo reference and contact lines,
-- registers the hostnames that should resolve
-- to it, and owns message templates (email,
-- certificate, invoice, receipt) with a fixed
-- placeholder allowlist. A public resolve
-- endpoint maps an active hostname to the
-- active brand display fields so the web client
-- can theme itself per brand.
--
-- Boundary: this slice is the in-center brand
-- registry. It complements the existing
-- website_settings branding (one record per
-- center, FR-WEB-01) instead of replacing it:
-- website settings stay the center website
-- record, brand profiles are the multi-brand
-- layer above it. No domain is bought, no DNS
-- record is checked and no certificate is
-- issued here: a hostname is registered with a
-- verification code staff can publish as a DNS
-- TXT record, and verification/activation are
-- registry states staff move by hand until a
-- DNS checker follow-up exists. Logo and
-- favicon are URL or text references only --
-- no file is uploaded or stored, the same
-- storage seam other slices keep. Templates
-- are stored and validated, never rendered or
-- sent by this slice. Audit rows carry slugs,
-- kinds, statuses and counts only -- never
-- display names, contact lines or template
-- bodies.
--
-- Assumptions pending the owner's word: the
-- brand lifecycle (draft -> active -> archived,
-- archived can return to draft), one default
-- brand per center, hostnames unique across
-- the whole platform (a hostname resolves to
-- exactly one brand), the hostname lifecycle
-- (pending_verification -> verified -> active,
-- disable returns to verified), one primary
-- hostname per brand, the template kinds and
-- placeholder allowlist, one default template
-- per brand and kind, and the roles below.
--
-- RBAC: `branding:read` goes to SUPER_ADMIN,
-- ACADEMIC_MANAGER and CLASS_COORDINATOR (read
-- brands, hostnames, templates and the
-- summary); `branding:manage` goes to
-- SUPER_ADMIN and ACADEMIC_MANAGER (create,
-- update, activate, archive and delete brands;
-- register, verify, activate, disable and
-- delete hostnames; write and move templates).
-- Handlers also require a matrix role plus a
-- center scope, so a custom role holding a
-- permission alone reaches nothing.
-- PLATFORM_ADMIN receives neither: brands are
-- tenant data.
CREATE TABLE brand_profiles (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    name TEXT NOT NULL
        CHECK (char_length(name) BETWEEN 1 AND 120),
    slug TEXT NOT NULL
        CHECK (slug ~ '^[a-z0-9][a-z0-9-]{1,62}[a-z0-9]$'),
    display_name TEXT NOT NULL
        CHECK (char_length(display_name) BETWEEN 1 AND 160),
    tagline TEXT
        CHECK (tagline IS NULL
            OR char_length(tagline) BETWEEN 1 AND 240),
    primary_color TEXT NOT NULL DEFAULT '#0f766e'
        CHECK (primary_color ~ '^#[0-9a-f]{6}$'),
    accent_color TEXT NOT NULL DEFAULT '#f59e0b'
        CHECK (accent_color ~ '^#[0-9a-f]{6}$'),
    logo_url TEXT
        CHECK (logo_url IS NULL
            OR char_length(logo_url) BETWEEN 1 AND 500),
    logo_text TEXT
        CHECK (logo_text IS NULL
            OR char_length(logo_text) BETWEEN 1 AND 40),
    favicon_url TEXT
        CHECK (favicon_url IS NULL
            OR char_length(favicon_url) BETWEEN 1 AND 500),
    contact_email TEXT
        CHECK (contact_email IS NULL
            OR char_length(contact_email) BETWEEN 3 AND 160),
    contact_phone TEXT
        CHECK (contact_phone IS NULL
            OR char_length(contact_phone) BETWEEN 3 AND 40),
    status TEXT NOT NULL DEFAULT 'draft'
        CHECK (status IN ('draft', 'active', 'archived')),
    is_default BOOLEAN NOT NULL DEFAULT FALSE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    CHECK (NOT is_default OR status = 'active')
);
CREATE UNIQUE INDEX brand_profiles_slug_live_idx
    ON brand_profiles (center_id, slug)
    WHERE deleted_at IS NULL;
CREATE UNIQUE INDEX brand_profiles_default_idx
    ON brand_profiles (center_id)
    WHERE deleted_at IS NULL AND is_default;
CREATE INDEX brand_profiles_center_status_idx
    ON brand_profiles (center_id, status, created_at DESC)
    WHERE deleted_at IS NULL;

CREATE TABLE brand_domains (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    brand_id UUID NOT NULL,
    hostname TEXT NOT NULL
        CHECK (char_length(hostname) BETWEEN 4 AND 253),
    kind TEXT NOT NULL DEFAULT 'custom_domain'
        CHECK (kind IN ('subdomain', 'custom_domain')),
    status TEXT NOT NULL DEFAULT 'pending_verification'
        CHECK (status IN (
            'pending_verification', 'verified',
            'active', 'disabled')),
    verification_code TEXT NOT NULL
        CHECK (char_length(verification_code) BETWEEN 8 AND 80),
    is_primary BOOLEAN NOT NULL DEFAULT FALSE,
    verified_at TIMESTAMPTZ,
    activated_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    FOREIGN KEY (brand_id, center_id)
        REFERENCES brand_profiles (id, center_id),
    CHECK (NOT is_primary OR status = 'active')
);
-- A hostname resolves to exactly one brand on
-- the whole platform, so live hostnames are
-- globally unique, not only per center.
CREATE UNIQUE INDEX brand_domains_hostname_live_idx
    ON brand_domains (hostname)
    WHERE deleted_at IS NULL;
CREATE UNIQUE INDEX brand_domains_primary_idx
    ON brand_domains (brand_id)
    WHERE deleted_at IS NULL AND is_primary;
CREATE INDEX brand_domains_center_status_idx
    ON brand_domains (center_id, status, created_at DESC)
    WHERE deleted_at IS NULL;
CREATE INDEX brand_domains_brand_idx
    ON brand_domains (brand_id, created_at DESC)
    WHERE deleted_at IS NULL;

CREATE TABLE brand_templates (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    brand_id UUID NOT NULL,
    kind TEXT NOT NULL
        CHECK (kind IN (
            'email', 'certificate', 'invoice', 'receipt')),
    name TEXT NOT NULL
        CHECK (char_length(name) BETWEEN 1 AND 120),
    subject TEXT
        CHECK (subject IS NULL
            OR char_length(subject) BETWEEN 1 AND 240),
    body TEXT NOT NULL
        CHECK (char_length(body) BETWEEN 1 AND 20000),
    status TEXT NOT NULL DEFAULT 'draft'
        CHECK (status IN ('draft', 'active', 'archived')),
    is_default BOOLEAN NOT NULL DEFAULT FALSE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    FOREIGN KEY (brand_id, center_id)
        REFERENCES brand_profiles (id, center_id),
    CHECK (NOT is_default OR status = 'active')
);
CREATE UNIQUE INDEX brand_templates_default_idx
    ON brand_templates (brand_id, kind)
    WHERE deleted_at IS NULL AND is_default;
CREATE INDEX brand_templates_center_kind_idx
    ON brand_templates (center_id, kind, status, created_at DESC)
    WHERE deleted_at IS NULL;
CREATE INDEX brand_templates_brand_idx
    ON brand_templates (brand_id, created_at DESC)
    WHERE deleted_at IS NULL;

INSERT INTO permissions (code, description) VALUES
    ('branding:read',
     'Read the center brand profiles, registered hostnames, message templates and summary'),
    ('branding:manage',
     'Create, update, activate, archive and delete brand profiles; register, verify, activate, disable and delete hostnames; write and move message templates')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r
JOIN permissions p ON p.code = 'branding:read'
WHERE r.code IN (
    'SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR')
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r
JOIN permissions p ON p.code = 'branding:manage'
WHERE r.code IN ('SUPER_ADMIN', 'ACADEMIC_MANAGER')
ON CONFLICT DO NOTHING;
