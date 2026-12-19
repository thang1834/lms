-- User training, role guides and in-app support
-- (phase 9, feature 86, issue #52): center-scoped help
-- articles written for one audience role (or everyone)
-- with a draft/published/archived lifecycle, plus support
-- tickets any center account opens for themselves, with a
-- message thread, optional staff assignee and internal
-- staff notes the requester never sees.
--
-- Boundary, stated plainly: in-app only. No email, Zalo
-- or SMS notification is sent, no attachment is stored,
-- no SLA clock or escalation runs, and articles are plain
-- text (no rich-text editor or media) in this slice.
--
-- Assumptions pending the owner's word: the article and
-- ticket category lists, the single audience role per
-- article, CLASS_COORDINATOR as front-line support next
-- to SUPER_ADMIN/ACADEMIC_MANAGER, internal notes, and
-- the ticket status flow below.
--
-- RBAC: `support:use` (read published guides for the
-- caller's role, open/read/reply to own tickets, close
-- or reopen own tickets) goes to all eight center roles;
-- `support:manage` (write guides, read and handle every
-- ticket of the center, internal notes, summary) goes to
-- SUPER_ADMIN, ACADEMIC_MANAGER and CLASS_COORDINATOR.
-- PLATFORM_ADMIN receives none (tenant data). Handlers
-- also require a matrix role plus a center scope, so a
-- custom role holding a permission alone reaches nothing.
CREATE TABLE help_articles (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    -- Stable kebab-case key, unique among live articles
    -- of the center so clients can deep-link a guide.
    slug TEXT NOT NULL
        CHECK (char_length(slug) BETWEEN 3 AND 80),
    title TEXT NOT NULL
        CHECK (char_length(title) BETWEEN 1 AND 200),
    -- Plain-text guide body; rich text/media is later.
    body TEXT NOT NULL
        CHECK (char_length(body) BETWEEN 1 AND 20000),
    category TEXT NOT NULL
        CHECK (category IN (
            'getting_started', 'account', 'classes',
            'learning', 'payments', 'other')),
    -- One audience role, or 'all' for every center role.
    audience_role TEXT NOT NULL DEFAULT 'all'
        CHECK (audience_role IN (
            'all', 'SUPER_ADMIN', 'ACADEMIC_MANAGER',
            'CLASS_COORDINATOR', 'TEACHER', 'TA',
            'EXAMINER', 'STUDENT', 'PARENT')),
    status TEXT NOT NULL DEFAULT 'draft'
        CHECK (status IN ('draft', 'published', 'archived')),
    published_at TIMESTAMPTZ,
    CHECK ((status = 'published') = (published_at IS NOT NULL)
        OR status = 'archived'),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id)
);
CREATE UNIQUE INDEX help_articles_center_slug_live_idx
    ON help_articles (center_id, slug)
    WHERE deleted_at IS NULL;
-- Guide list: published articles of one audience.
CREATE INDEX help_articles_center_audience_status_idx
    ON help_articles (center_id, audience_role, status)
    WHERE deleted_at IS NULL;

CREATE TABLE support_tickets (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    -- The account asking for help; handlers always set it
    -- from the caller's token, never from the request.
    requester_user_id UUID NOT NULL REFERENCES users(id),
    -- Staff member handling the ticket; NULL = unassigned.
    assignee_user_id UUID REFERENCES users(id),
    category TEXT NOT NULL
        CHECK (category IN (
            'account', 'classes', 'learning', 'payments',
            'technical', 'other')),
    priority TEXT NOT NULL DEFAULT 'normal'
        CHECK (priority IN ('low', 'normal', 'high', 'urgent')),
    subject TEXT NOT NULL
        CHECK (char_length(subject) BETWEEN 1 AND 200),
    status TEXT NOT NULL DEFAULT 'open'
        CHECK (status IN (
            'open', 'in_progress', 'waiting_requester',
            'resolved', 'closed')),
    resolved_at TIMESTAMPTZ,
    closed_at TIMESTAMPTZ,
    CHECK (status <> 'resolved' OR resolved_at IS NOT NULL),
    CHECK (status <> 'closed' OR closed_at IS NOT NULL),
    last_message_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id)
);
-- Composite foreign keys reference (id, center_id); PostgreSQL
-- requires the referenced columns to be unique.
ALTER TABLE support_tickets ADD CONSTRAINT support_tickets_id_center_key UNIQUE (id, center_id);
-- Staff board: tickets of the center by status/priority.
CREATE INDEX support_tickets_center_status_idx
    ON support_tickets (center_id, status, priority)
    WHERE deleted_at IS NULL;
-- Own tickets of one requester, newest activity first.
CREATE INDEX support_tickets_center_requester_idx
    ON support_tickets (center_id, requester_user_id, last_message_at)
    WHERE deleted_at IS NULL;

CREATE TABLE support_ticket_messages (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    ticket_id UUID NOT NULL,
    FOREIGN KEY (ticket_id, center_id)
        REFERENCES support_tickets (id, center_id),
    author_user_id UUID NOT NULL REFERENCES users(id),
    body TEXT NOT NULL
        CHECK (char_length(body) BETWEEN 1 AND 5000),
    -- Staff-only note; never returned to the requester.
    is_internal_note BOOLEAN NOT NULL DEFAULT FALSE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id)
);
-- One ticket thread, oldest first.
CREATE INDEX support_ticket_messages_ticket_idx
    ON support_ticket_messages (center_id, ticket_id, created_at)
    WHERE deleted_at IS NULL;

INSERT INTO permissions (code, description) VALUES
    ('support:use',
     'Read published role guides and open, read, reply to, close or reopen own support tickets'),
    ('support:manage',
     'Write help articles, handle every support ticket of the center, add internal notes and view the support summary')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN (
        'SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR',
        'TEACHER', 'TA', 'EXAMINER', 'STUDENT', 'PARENT')
    AND p.code = 'support:use'
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN ('SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR')
    AND p.code = 'support:manage'
ON CONFLICT DO NOTHING;
