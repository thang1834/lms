-- Admissions chatbot (feature 69): a per-center
-- FAQ knowledge base plus an internal
-- conversation ledger. A visitor message is
-- matched locally and deterministically against
-- the published FAQs (keyword phrases first,
-- then question-token overlap); the best match
-- answers as the bot, and no match escalates
-- the conversation to staff. Staff replies,
-- manual escalation, closing and reopening are
-- recorded in the same ledger.
--
-- Boundary: this slice is internal only. It
-- calls no external AI provider, exposes no
-- public widget, sends nothing outside the
-- system and collects no visitor name, phone
-- number or email: a conversation carries only
-- a channel label, a status and an optional
-- staff assignee. CRM leads (feature 32) keep
-- the contact details and the sales funnel,
-- and landing pages (feature 70) keep the
-- public pages and form submissions; an
-- escalated conversation does not create a
-- lead, and staff create one in CRM only when
-- the visitor actually leaves contact details
-- there. Audit rows carry topics, channels,
-- statuses and counts only -- never a
-- question, answer, keyword or message body.
--
-- Assumptions pending the owner's word: the
-- FAQ topics, the channel labels, the
-- keyword-first deterministic matching with no
-- external AI, the publish gate (at least one
-- keyword), staff replies clearing an
-- escalation back to open, collecting no
-- visitor contact details, and the roles
-- below.
--
-- RBAC: `admissions_chatbot:read` goes to
-- SUPER_ADMIN, ACADEMIC_MANAGER and
-- CLASS_COORDINATOR;
-- `admissions_chatbot:manage_faqs` goes to
-- SUPER_ADMIN and ACADEMIC_MANAGER;
-- `admissions_chatbot:manage_conversations`
-- goes to SUPER_ADMIN, ACADEMIC_MANAGER and
-- CLASS_COORDINATOR (coordinators work the
-- escalated queue). Handlers also require a
-- matrix role plus a center scope, so a custom
-- role holding a permission alone reaches
-- nothing. PLATFORM_ADMIN receives none: the
-- ledger is tenant data.
CREATE TABLE admissions_chatbot_faqs (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    topic TEXT NOT NULL DEFAULT 'other'
        CHECK (topic IN (
            'tuition', 'schedule', 'courses',
            'enrollment', 'trial', 'location',
            'policies', 'other')),
    question TEXT NOT NULL
        CHECK (char_length(question) BETWEEN 1 AND 500),
    answer TEXT NOT NULL
        CHECK (char_length(answer) BETWEEN 1 AND 4000),
    keywords TEXT[] NOT NULL DEFAULT ARRAY[]::TEXT[]
        CHECK (cardinality(keywords) <= 20),
    status TEXT NOT NULL DEFAULT 'draft'
        CHECK (status IN (
            'draft', 'published', 'archived')),
    priority INTEGER NOT NULL DEFAULT 100
        CHECK (priority BETWEEN 0 AND 1000),
    match_count BIGINT NOT NULL DEFAULT 0
        CHECK (match_count >= 0),
    last_matched_at TIMESTAMPTZ,
    published_at TIMESTAMPTZ,
    archived_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    CHECK (status <> 'published'
        OR published_at IS NOT NULL),
    CHECK (status <> 'archived'
        OR archived_at IS NOT NULL)
);
-- One live FAQ per question text in a center,
-- compared case-insensitively, so the bot can
-- never hold two answers to the same question.
CREATE UNIQUE INDEX admissions_chatbot_faqs_center_question_live_idx
    ON admissions_chatbot_faqs (center_id, lower(question))
    WHERE deleted_at IS NULL;
CREATE INDEX admissions_chatbot_faqs_center_status_idx
    ON admissions_chatbot_faqs (center_id, status, priority)
    WHERE deleted_at IS NULL;

CREATE TABLE admissions_chatbot_conversations (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    channel TEXT NOT NULL DEFAULT 'internal'
        CHECK (channel IN (
            'internal', 'website', 'facebook',
            'zalo', 'other')),
    status TEXT NOT NULL DEFAULT 'open'
        CHECK (status IN (
            'open', 'escalated', 'closed')),
    assigned_to UUID REFERENCES users(id),
    escalated_at TIMESTAMPTZ,
    closed_at TIMESTAMPTZ,
    last_message_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    CHECK (status <> 'escalated'
        OR escalated_at IS NOT NULL),
    CHECK (status <> 'closed'
        OR closed_at IS NOT NULL)
);
CREATE INDEX admissions_chatbot_conversations_center_status_idx
    ON admissions_chatbot_conversations
        (center_id, status, last_message_at)
    WHERE deleted_at IS NULL;
CREATE INDEX admissions_chatbot_conversations_assignee_idx
    ON admissions_chatbot_conversations
        (center_id, assigned_to, status)
    WHERE deleted_at IS NULL;

CREATE TABLE admissions_chatbot_messages (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    conversation_id UUID NOT NULL,
    sequence_no BIGINT NOT NULL
        CHECK (sequence_no >= 1),
    sender_kind TEXT NOT NULL
        CHECK (sender_kind IN (
            'visitor', 'bot', 'staff')),
    -- Visitor and staff input is capped at
    -- 2000 characters in the service; a bot
    -- reply copies the FAQ answer, which may
    -- hold up to 4000.
    body TEXT NOT NULL
        CHECK (char_length(body) BETWEEN 1 AND 4000),
    matched_faq_id UUID,
    match_score INTEGER
        CHECK (match_score IS NULL
            OR match_score >= 0),
    staff_user_id UUID REFERENCES users(id),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    -- A bot reply always cites the published
    -- FAQ it came from; visitor and staff
    -- messages never carry a match.
    CHECK ((sender_kind = 'bot')
        = (matched_faq_id IS NOT NULL)),
    CHECK ((sender_kind = 'bot')
        = (match_score IS NOT NULL)),
    CHECK ((sender_kind = 'staff')
        = (staff_user_id IS NOT NULL)),
    FOREIGN KEY (conversation_id, center_id)
        REFERENCES admissions_chatbot_conversations
            (id, center_id),
    FOREIGN KEY (matched_faq_id, center_id)
        REFERENCES admissions_chatbot_faqs
            (id, center_id)
);
CREATE UNIQUE INDEX admissions_chatbot_messages_sequence_idx
    ON admissions_chatbot_messages
        (conversation_id, sequence_no)
    WHERE deleted_at IS NULL;
CREATE INDEX admissions_chatbot_messages_center_sender_idx
    ON admissions_chatbot_messages
        (center_id, sender_kind, created_at)
    WHERE deleted_at IS NULL;

INSERT INTO permissions (code, description) VALUES
    ('admissions_chatbot:read',
     'Read admissions chatbot FAQs, conversations, messages and summary'),
    ('admissions_chatbot:manage_faqs',
     'Manage admissions chatbot FAQs: create, edit, publish, archive and delete'),
    ('admissions_chatbot:manage_conversations',
     'Manage admissions chatbot conversations: open, record messages, escalate, close and reopen')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r
JOIN permissions p ON p.code = 'admissions_chatbot:read'
WHERE r.code IN (
    'SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR')
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r
JOIN permissions p
    ON p.code = 'admissions_chatbot:manage_faqs'
WHERE r.code IN ('SUPER_ADMIN', 'ACADEMIC_MANAGER')
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r
JOIN permissions p
    ON p.code = 'admissions_chatbot:manage_conversations'
WHERE r.code IN (
    'SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR')
ON CONFLICT DO NOTHING;
