-- Student community, forum and events/workshops
-- (phase 4, feature 58, issue #37): center-wide forum
-- threads with replies and moderation (lock, pin,
-- hide), plus events/workshops with capacity, a
-- waitlist and attendance marking. Every table is
-- center-scoped with composite foreign keys blocking
-- cross-tenant rows, audit fields and soft delete
-- (ADR-0005).
--
-- Boundary, stated plainly: backend only, no web UI in
-- this slice. No notifications are sent on a new
-- thread, reply, registration or waitlist promotion,
-- and there are no file attachments, reactions,
-- mentions or direct messages yet; those stay for a
-- later slice. Registering for an event enrolls the
-- user in no class and charges nothing.
--
-- Assumptions pending the owner's word: the four
-- thread categories and who may post an announcement
-- (moderators and event managers only), the moderation
-- model (hidden content is visible to moderators only,
-- authors edit only while open/visible), waitlist
-- promotion to the earliest waitlisted registration
-- when a seat frees or capacity grows, attendance
-- marking after the event starts, and the role grants
-- below (PARENT, EXAMINER and PLATFORM_ADMIN receive
-- nothing yet).
--
-- RBAC: `community:read` and `community:post` go to
-- SUPER_ADMIN, ACADEMIC_MANAGER, CLASS_COORDINATOR,
-- TEACHER, TA and STUDENT; `community:moderate` is
-- SUPER_ADMIN, ACADEMIC_MANAGER and
-- CLASS_COORDINATOR; `community-events:manage` adds
-- TEACHER to the moderators. Handlers also require a
-- matrix role plus a center scope, so a custom role
-- holding a permission alone reaches nothing.
CREATE TABLE community_threads (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    author_user_id UUID NOT NULL REFERENCES users(id),
    category TEXT NOT NULL DEFAULT 'general'
        CHECK (category IN (
            'general', 'study', 'career', 'announcement')),
    title TEXT NOT NULL
        CHECK (char_length(title) BETWEEN 1 AND 200),
    body TEXT NOT NULL
        CHECK (char_length(body) BETWEEN 1 AND 10000),
    status TEXT NOT NULL DEFAULT 'open'
        CHECK (status IN ('open', 'locked', 'hidden')),
    pinned BOOLEAN NOT NULL DEFAULT FALSE,
    last_activity_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id)
);
CREATE INDEX community_threads_center_activity_idx
    ON community_threads (
        center_id, pinned DESC, last_activity_at DESC)
    WHERE deleted_at IS NULL;
CREATE INDEX community_threads_center_category_idx
    ON community_threads (center_id, category, status)
    WHERE deleted_at IS NULL;

CREATE TABLE community_replies (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL,
    thread_id UUID NOT NULL,
    author_user_id UUID NOT NULL REFERENCES users(id),
    body TEXT NOT NULL
        CHECK (char_length(body) BETWEEN 1 AND 10000),
    status TEXT NOT NULL DEFAULT 'visible'
        CHECK (status IN ('visible', 'hidden')),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    FOREIGN KEY (thread_id, center_id)
        REFERENCES community_threads(id, center_id),
    UNIQUE (id, center_id)
);
CREATE INDEX community_replies_thread_idx
    ON community_replies (center_id, thread_id, created_at)
    WHERE deleted_at IS NULL;

CREATE TABLE community_events (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    organizer_user_id UUID NOT NULL REFERENCES users(id),
    title TEXT NOT NULL
        CHECK (char_length(title) BETWEEN 1 AND 200),
    description TEXT
        CHECK (description IS NULL
            OR char_length(description) BETWEEN 1 AND 5000),
    location TEXT
        CHECK (location IS NULL
            OR char_length(location) BETWEEN 1 AND 500),
    starts_at TIMESTAMPTZ NOT NULL,
    ends_at TIMESTAMPTZ NOT NULL,
    -- Null capacity means unlimited seats; a capped
    -- event waitlists registrations past the cap.
    capacity INTEGER
        CHECK (capacity IS NULL
            OR capacity BETWEEN 1 AND 100000),
    status TEXT NOT NULL DEFAULT 'draft'
        CHECK (status IN (
            'draft', 'published', 'cancelled', 'completed')),
    published_at TIMESTAMPTZ,
    cancelled_at TIMESTAMPTZ,
    completed_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    CHECK (ends_at > starts_at),
    UNIQUE (id, center_id)
);
-- Composite foreign keys reference (id, center_id); PostgreSQL
-- requires the referenced columns to be unique.
ALTER TABLE community_events ADD CONSTRAINT community_events_id_center_key UNIQUE (id, center_id);
CREATE INDEX community_events_center_starts_idx
    ON community_events (center_id, status, starts_at)
    WHERE deleted_at IS NULL;

CREATE TABLE community_event_registrations (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL,
    event_id UUID NOT NULL,
    user_id UUID NOT NULL REFERENCES users(id),
    status TEXT NOT NULL DEFAULT 'registered'
        CHECK (status IN (
            'registered', 'waitlisted', 'cancelled',
            'attended', 'no_show')),
    registered_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    cancelled_at TIMESTAMPTZ,
    attendance_marked_by UUID REFERENCES users(id),
    attendance_marked_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    FOREIGN KEY (event_id, center_id)
        REFERENCES community_events(id, center_id),
    CHECK ((status = 'cancelled') = (cancelled_at IS NOT NULL)),
    CHECK ((status IN ('attended', 'no_show'))
        = (attendance_marked_by IS NOT NULL
            AND attendance_marked_at IS NOT NULL)),
    UNIQUE (id, center_id)
);
-- One live (non-cancelled) registration per user per
-- event; cancelling frees the user to register again
-- on a fresh row while the cancelled row stays as
-- history.
CREATE UNIQUE INDEX community_registrations_live_idx
    ON community_event_registrations (event_id, user_id)
    WHERE deleted_at IS NULL AND status <> 'cancelled';
CREATE INDEX community_registrations_event_idx
    ON community_event_registrations (
        center_id, event_id, status, registered_at)
    WHERE deleted_at IS NULL;

INSERT INTO permissions (code, description) VALUES
    ('community:read',
     'View community forum threads, replies and events'),
    ('community:post',
     'Post community threads and replies, register for events'),
    ('community:moderate',
     'Moderate community threads and replies (lock, pin, hide)'),
    ('community-events:manage',
     'Manage community events, registrations and attendance')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN ('SUPER_ADMIN', 'ACADEMIC_MANAGER',
                 'CLASS_COORDINATOR', 'TEACHER', 'TA',
                 'STUDENT')
    AND p.code IN ('community:read', 'community:post')
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN ('SUPER_ADMIN', 'ACADEMIC_MANAGER',
                 'CLASS_COORDINATOR')
    AND p.code = 'community:moderate'
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN ('SUPER_ADMIN', 'ACADEMIC_MANAGER',
                 'CLASS_COORDINATOR', 'TEACHER')
    AND p.code = 'community-events:manage'
ON CONFLICT DO NOTHING;
