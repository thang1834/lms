-- Landing pages and self-built forms (phase 9,
-- feature 70): each center builds its own landing
-- pages with a self-defined form (the field
-- definition is a JSONB array validated in the
-- service layer), publishes a page under an
-- immutable slug, and collects public submissions
-- that staff then work through a small lead
-- funnel.
--
-- Boundary: this slice stores page definitions
-- and form submissions only. It renders no public
-- web page by itself (a client reads the published
-- page through the public API and renders it),
-- sends no notification or email, creates no CRM
-- lead, student or account from a submission, and
-- calls no external form, captcha or analytics
-- service. The public endpoints are unauthenticated
-- by design -- that is the point of a landing page
-- -- and only ever expose a published page.
--
-- Assumptions pending the owner's word: page slugs
-- are immutable lowercase slugs unique among live
-- pages of a center, lifecycle `draft` ->
-- `published` <-> `paused` -> `archived` (a
-- published page is paused before archiving,
-- soft-delete only a draft or archived page,
-- archived is final and locked for edits), a form
-- holds at most 20 fields of type text, email,
-- phone, number, textarea or select, public
-- submissions are accepted only while the page is
-- published and share the sensitive-endpoint rate
-- limit (no CAPTCHA is wired here; feature 102
-- exists separately), submissions move `new` ->
-- `contacted` -> `converted` or `new`/`contacted`
-- -> `rejected` (converted and rejected are
-- final), answers are kept as submitted JSON, and
-- the roles below.
--
-- RBAC: `landing_pages:read` goes to SUPER_ADMIN,
-- ACADEMIC_MANAGER and CLASS_COORDINATOR (pages,
-- summary and submissions, whose answers may hold
-- personal data); `landing_pages:manage` goes to
-- SUPER_ADMIN and ACADEMIC_MANAGER. Handlers also
-- require a matrix role plus a center scope, so a
-- custom role holding a permission alone reaches
-- nothing. PLATFORM_ADMIN receives neither: pages
-- and submissions are tenant data. The public
-- read/submit endpoints need no permission and
-- answer the same not-found for an unknown center,
-- an unknown slug and an unpublished page.
CREATE TABLE landing_pages (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    slug TEXT NOT NULL
        CHECK (slug ~ '^[a-z][a-z0-9-]{1,63}$'),
    title TEXT NOT NULL
        CHECK (char_length(title) BETWEEN 1 AND 200),
    headline TEXT
        CHECK (headline IS NULL
            OR char_length(headline) BETWEEN 1 AND 300),
    body TEXT
        CHECK (body IS NULL
            OR char_length(body) BETWEEN 1 AND 10000),
    call_to_action_label TEXT
        CHECK (call_to_action_label IS NULL
            OR char_length(call_to_action_label)
                BETWEEN 1 AND 80),
    status TEXT NOT NULL DEFAULT 'draft'
        CHECK (status IN (
            'draft', 'published', 'paused', 'archived')),
    form_fields JSONB NOT NULL DEFAULT '[]'::jsonb
        CHECK (jsonb_typeof(form_fields) = 'array'),
    published_at TIMESTAMPTZ,
    archived_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    CHECK (status <> 'archived'
        OR archived_at IS NOT NULL),
    CHECK (status <> 'published'
        OR published_at IS NOT NULL)
);
CREATE UNIQUE INDEX landing_pages_center_slug_live_idx
    ON landing_pages (center_id, slug)
    WHERE deleted_at IS NULL;
CREATE INDEX landing_pages_center_status_idx
    ON landing_pages (center_id, status, created_at DESC)
    WHERE deleted_at IS NULL;

CREATE TABLE form_submissions (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL,
    landing_page_id UUID NOT NULL,
    answers JSONB NOT NULL
        CHECK (jsonb_typeof(answers) = 'object'),
    status TEXT NOT NULL DEFAULT 'new'
        CHECK (status IN (
            'new', 'contacted', 'converted', 'rejected')),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    FOREIGN KEY (landing_page_id, center_id)
        REFERENCES landing_pages (id, center_id)
);
CREATE INDEX form_submissions_center_status_idx
    ON form_submissions (center_id, status, created_at DESC)
    WHERE deleted_at IS NULL;
CREATE INDEX form_submissions_page_idx
    ON form_submissions (landing_page_id, created_at DESC)
    WHERE deleted_at IS NULL;

INSERT INTO permissions (code, description) VALUES
    ('landing_pages:read',
     'View landing pages, their summary and form submissions'),
    ('landing_pages:manage',
     'Create and publish landing pages and work form submissions')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r
JOIN permissions p ON p.code = 'landing_pages:read'
WHERE r.code IN (
    'SUPER_ADMIN', 'ACADEMIC_MANAGER',
    'CLASS_COORDINATOR')
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r
JOIN permissions p ON p.code = 'landing_pages:manage'
WHERE r.code IN ('SUPER_ADMIN', 'ACADEMIC_MANAGER')
ON CONFLICT DO NOTHING;
