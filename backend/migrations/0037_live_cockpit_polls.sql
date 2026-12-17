-- Live class cockpit and mini poll: first phase-6 teacher slice
-- (issue #10, FR-COCKPIT-01/02).
--
-- The cockpit itself is a computed read model over class_sessions,
-- teacher_attendance and student_attendance, like the coordinator
-- today board (0030): no cockpit state is stored. The one-click
-- start writes the existing teacher_attendance row (idempotently)
-- and may store the online meeting link on the session, which is
-- why class_sessions gains meeting_url here (null for in-person
-- sessions; the Zoom/Meet integration that would create the link
-- automatically is a later phase-6 slice, so the teacher pastes it
-- once and every later start returns it).
--
-- session_polls is the two-minute mini poll of FR-COCKPIT-02: one
-- question with 2-6 options (session_poll_options) for one class
-- session, open for duration_seconds (120 by default) and then
-- expired, or closed early by the teaching staff. At most one
-- stored-open poll per session (partial unique index); the handler
-- auto-closes expired polls before creating the next one, so an
-- expired poll never blocks a new question. session_poll_votes is
-- one live vote per student per poll; a student may change their
-- vote while the poll is still open, which updates the same row.
--
-- Same tenant rules as the coordinator slices (ADR-0011): every
-- row carries center_id, composite foreign keys stop cross-tenant
-- references to the session/class/poll/option, and the six
-- ADR-0005 audit fields plus soft delete are present. Student and
-- staff references are plain user ids validated in the service
-- (active enrollment / session assignment); users have no
-- (id, center_id) unique key because platform accounts have a
-- null center.
--
-- RBAC matrix section 3.3 (teacher-cockpit:* rows): read/start and
-- poll-create/poll-read go to SUPER_ADMIN, ACADEMIC_MANAGER and
-- CLASS_COORDINATOR for the whole center and to TEACHER/TA for
-- sessions they teach or assist (narrowed in the handler).
-- poll-read also goes to STUDENT, narrowed to sessions of classes
-- they are actively enrolled in, with result counts hidden until
-- they vote or the poll closes. poll-vote is STUDENT-only.
-- EXAMINER, PARENT and PLATFORM_ADMIN receive none of this.
ALTER TABLE class_sessions
    ADD COLUMN meeting_url TEXT
        CHECK (char_length(meeting_url) <= 500);

CREATE TABLE session_polls (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    session_id UUID NOT NULL,
    class_id UUID NOT NULL,
    question TEXT NOT NULL
        CHECK (char_length(question) BETWEEN 1 AND 300),
    status TEXT NOT NULL DEFAULT 'open'
        CHECK (status IN ('open', 'closed')),
    duration_seconds INTEGER NOT NULL DEFAULT 120
        CHECK (duration_seconds BETWEEN 10 AND 1800),
    expires_at TIMESTAMPTZ NOT NULL,
    closed_at TIMESTAMPTZ,
    closed_by UUID REFERENCES users(id),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    FOREIGN KEY (session_id, center_id)
        REFERENCES class_sessions (id, center_id),
    FOREIGN KEY (class_id, center_id)
        REFERENCES classes (id, center_id),
    CHECK (expires_at > created_at),
    -- closed_by stays null only for expiry auto-close (closed_at
    -- is then the expiry instant); a manual early close records
    -- who pressed it.
    CHECK (
        (status = 'open'
            AND closed_at IS NULL AND closed_by IS NULL)
        OR (status = 'closed' AND closed_at IS NOT NULL)
    )
);
CREATE UNIQUE INDEX session_polls_session_open_live_idx
    ON session_polls (session_id)
    WHERE deleted_at IS NULL AND status = 'open';
CREATE INDEX session_polls_center_session_idx
    ON session_polls (center_id, session_id, created_at DESC)
    WHERE deleted_at IS NULL;

CREATE TABLE session_poll_options (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    poll_id UUID NOT NULL,
    label TEXT NOT NULL
        CHECK (char_length(label) BETWEEN 1 AND 120),
    sort_order INTEGER NOT NULL
        CHECK (sort_order BETWEEN 0 AND 5),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    UNIQUE (id, poll_id),
    FOREIGN KEY (poll_id, center_id)
        REFERENCES session_polls (id, center_id)
);
CREATE UNIQUE INDEX session_poll_options_poll_sort_live_idx
    ON session_poll_options (poll_id, sort_order)
    WHERE deleted_at IS NULL;

CREATE TABLE session_poll_votes (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    poll_id UUID NOT NULL,
    option_id UUID NOT NULL,
    student_id UUID NOT NULL REFERENCES users(id),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    FOREIGN KEY (poll_id, center_id)
        REFERENCES session_polls (id, center_id),
    FOREIGN KEY (option_id, poll_id)
        REFERENCES session_poll_options (id, poll_id)
);
CREATE UNIQUE INDEX session_poll_votes_poll_student_live_idx
    ON session_poll_votes (poll_id, student_id)
    WHERE deleted_at IS NULL;
CREATE INDEX session_poll_votes_option_idx
    ON session_poll_votes (option_id)
    WHERE deleted_at IS NULL;

INSERT INTO permissions (code, description) VALUES
    ('teacher-cockpit:read',
        'View the live class cockpit of a session'),
    ('teacher-cockpit:start',
        'Start a session from the cockpit with teacher check-in'),
    ('teacher-cockpit:poll-create',
        'Create and close mini polls in the live cockpit'),
    ('teacher-cockpit:poll-read',
        'View a mini poll and its results'),
    ('teacher-cockpit:poll-vote',
        'Vote in a mini poll as an enrolled student')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN (
        'SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR',
        'TEACHER', 'TA'
    )
    AND p.code IN (
        'teacher-cockpit:read',
        'teacher-cockpit:start',
        'teacher-cockpit:poll-create',
        'teacher-cockpit:poll-read'
    )
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code = 'STUDENT'
    AND p.code IN (
        'teacher-cockpit:read',
        'teacher-cockpit:poll-read',
        'teacher-cockpit:poll-vote'
    )
ON CONFLICT DO NOTHING;
