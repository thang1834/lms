-- One-click urgent class broadcast: phase-5 class operations slice
-- (issue #9, FR-COORD-SHIFT-03), after the today board (0030).
--
-- A broadcast is an immutable snapshot taken at send time: the
-- message plus one `broadcast_recipients` row per recipient, so
-- later enrollment or link changes never rewrite who was told.
-- Recipients are the actively enrolled students of the session's
-- class, their actively linked parents (`parent_student_links` in
-- the same center) and the effective teacher/assistant (session
-- assignment, else class assignment), deduplicated per account by
-- the service with student > parent > teacher > assistant
-- precedence; the sender is excluded. Delivery in this slice is
-- in-app only: recipients read the broadcast from their inbox and
-- `read_at` records the first read. Zalo ZNS / SMS / push delivery
-- (FR-COORD-SHIFT-03 target, phase 9 notification channel) plugs
-- into the same recipient rows later; nothing is sent externally
-- yet, and no delivery state is invented before that channel
-- exists.
--
-- Same tenant rules as classes/sessions (ADR-0011): every row
-- carries center_id, composite foreign keys stop a broadcast from
-- pointing at another center's session/class and a recipient row
-- from pointing at another center's broadcast. Recipient and
-- sender references are plain user ids validated in the service
-- (same center, active), like teacher references in 0016: users
-- have no (id, center_id) unique key because platform accounts
-- have a null center. Both tables carry the six ADR-0005 audit
-- fields and soft delete; broadcasts are never edited after
-- sending, so updated_by only moves with a soft delete.
--
-- RBAC matrix section 3.3: SUPER_ADMIN, ACADEMIC_MANAGER and
-- CLASS_COORDINATOR send broadcasts and read a session's broadcast
-- history for their whole center (the CLASS_COORDINATOR campus
-- assignment scope waits for campus assignment, like the today
-- board). `coordinator:broadcast-read` is the recipient inbox:
-- granted to every tenant role that can be a recipient (the three
-- sender roles, TEACHER, TA, STUDENT, PARENT) and narrowed by the
-- handler to the caller's own recipient rows, so the grant alone
-- never exposes another account's inbox. EXAMINER is not a
-- recipient kind and receives nothing. PLATFORM_ADMIN receives
-- none of this: broadcasts are tenant data.
CREATE TABLE broadcasts (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    session_id UUID NOT NULL,
    class_id UUID NOT NULL,
    kind TEXT NOT NULL
        CHECK (kind IN ('room_change', 'online_link', 'teacher_late',
                        'schedule_change', 'general')),
    title TEXT NOT NULL CHECK (char_length(title) BETWEEN 1 AND 160),
    message TEXT NOT NULL CHECK (char_length(message) BETWEEN 1 AND 2000),
    sender_id UUID NOT NULL REFERENCES users(id),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    FOREIGN KEY (session_id, center_id)
        REFERENCES class_sessions (id, center_id),
    FOREIGN KEY (class_id, center_id) REFERENCES classes (id, center_id)
);
CREATE INDEX broadcasts_session_history_idx
    ON broadcasts (session_id, created_at DESC) WHERE deleted_at IS NULL;
CREATE INDEX broadcasts_center_history_idx
    ON broadcasts (center_id, created_at DESC) WHERE deleted_at IS NULL;

CREATE TABLE broadcast_recipients (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    broadcast_id UUID NOT NULL,
    recipient_user_id UUID NOT NULL REFERENCES users(id),
    recipient_kind TEXT NOT NULL
        CHECK (recipient_kind IN ('student', 'parent', 'teacher',
                                  'assistant')),
    read_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    FOREIGN KEY (broadcast_id, center_id)
        REFERENCES broadcasts (id, center_id)
);
CREATE UNIQUE INDEX broadcast_recipients_broadcast_user_live_idx
    ON broadcast_recipients (broadcast_id, recipient_user_id)
    WHERE deleted_at IS NULL;
CREATE INDEX broadcast_recipients_inbox_idx
    ON broadcast_recipients (recipient_user_id, created_at DESC)
    WHERE deleted_at IS NULL;
CREATE INDEX broadcast_recipients_unread_idx
    ON broadcast_recipients (recipient_user_id)
    WHERE deleted_at IS NULL AND read_at IS NULL;

INSERT INTO permissions (code, description) VALUES
    ('coordinator:broadcast-send',
        'Send an urgent broadcast to a class session and read its history'),
    ('coordinator:broadcast-read',
        'Read own class broadcast inbox and mark broadcasts read')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN ('SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR')
    AND p.code = 'coordinator:broadcast-send'
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN (
        'SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR',
        'TEACHER', 'TA', 'STUDENT', 'PARENT'
    )
    AND p.code = 'coordinator:broadcast-read'
ON CONFLICT DO NOTHING;
