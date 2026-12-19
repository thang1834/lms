-- Secure desktop exam client (phase 9, feature 92, issue
-- #164): a student starts an exam-client session bound to
-- one quiz (and, once the attempt exists, to their own
-- in-progress attempt), the client reports preflight checks
-- before the exam (network, audio, font, display and the
-- app version against the feature-101 minimum-version
-- policy), claims a lock-down state (fullscreen/kiosk),
-- heartbeats while sitting, and reports integrity events
-- (app switch, screenshot attempt, clipboard, shortcut,
-- focus loss) that the server records with a server-derived
-- severity. Ending records submitted/abandoned; a session
-- past its lifetime ends as expired.
--
-- This slice is the server plus the web seam: no Tauri
-- desktop app exists in the repo yet, so OS-level lock-down
-- (really blocking app switching, screenshots, clipboard
-- and system shortcuts) is a later client slice. Everything
-- the client claims here is advisory, exactly like the
-- feature-93 proctoring warnings: it never changes a score,
-- never blocks the existing exam flow, and grading keeps
-- trusting only the stored paper and answers. Events on a
-- session bound to a live attempt are mirrored into the
-- `quiz_attempt_events` integrity log (migration 0045) so
-- the proctoring board sees them; the three client-only
-- types (`app_switch`, `screenshot_attempt`,
-- `shortcut_attempt`) join that log's check constraint.
--
-- One active session per student, mirroring the one live
-- exam session rule (migration 0045): starting a new
-- session ends the previous active one as abandoned in the
-- same transaction (client crash/restart recovery), the
-- partial unique index guards the rule against races.
--
-- Same tenant rules as the earlier slices (ADR-0011):
-- center_id on every row, composite foreign keys to the
-- quiz, class and attempt, the six ADR-0005 audit fields
-- plus soft delete. The student reference is a plain user
-- id like in 0044/0045.
--
-- RBAC (issue roles): `exam-client:use` goes to STUDENT
-- (own sessions only), `exam-client:read` to TEACHER
-- (narrowed to classes they teach in the handler),
-- EXAMINER and ACADEMIC_MANAGER (whole center) so staff
-- supervise sessions next to the feature-93 board.
-- SUPER_ADMIN, CLASS_COORDINATOR, TA, PARENT and
-- PLATFORM_ADMIN receive neither.
CREATE TABLE exam_client_sessions (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    student_id UUID NOT NULL REFERENCES users(id),
    quiz_id UUID NOT NULL,
    class_id UUID NOT NULL,
    -- Set when the session is bound to the student's own
    -- attempt; NULL for a preflight-only session started
    -- before the attempt exists.
    attempt_id UUID,
    -- `web` is the browser seam until the Tauri client
    -- ships; the native platforms match feature 101.
    platform TEXT NOT NULL
        CHECK (platform IN ('windows', 'macos', 'linux',
                            'android', 'ios', 'web')),
    client_kind TEXT NOT NULL
        CHECK (client_kind IN ('tauri', 'web')),
    app_version TEXT NOT NULL
        CHECK (app_version ~ '^[0-9]+(\.[0-9]+){0,3}$'),
    device_name TEXT
        CHECK (device_name IS NULL
            OR char_length(device_name) BETWEEN 1 AND 120),
    os_version TEXT
        CHECK (os_version IS NULL
            OR char_length(os_version) BETWEEN 1 AND 120),
    status TEXT NOT NULL DEFAULT 'active'
        CHECK (status IN ('active', 'ended', 'expired')),
    end_reason TEXT
        CHECK (end_reason IS NULL OR end_reason IN (
            'submitted', 'abandoned', 'expired'
        )),
    -- Preflight snapshot reported by the client at start;
    -- NULL means the check was not run. `version_ok` and
    -- `minimum_version` are evaluated by the server against
    -- the feature-101 policy, never taken from the client.
    network_ok BOOLEAN,
    network_latency_ms INTEGER
        CHECK (network_latency_ms IS NULL
            OR network_latency_ms BETWEEN 0 AND 600000),
    audio_ok BOOLEAN,
    font_ok BOOLEAN,
    display_ok BOOLEAN,
    version_ok BOOLEAN NOT NULL DEFAULT TRUE,
    minimum_version TEXT
        CHECK (minimum_version IS NULL
            OR minimum_version ~ '^[0-9]+(\.[0-9]+){0,3}$'),
    preflight_status TEXT NOT NULL DEFAULT 'warning'
        CHECK (preflight_status IN ('passed', 'warning', 'failed')),
    -- Lock-down state claimed by the client (advisory):
    -- fullscreen and, on the future Tauri client, kiosk.
    fullscreen_active BOOLEAN NOT NULL DEFAULT FALSE,
    kiosk_active BOOLEAN NOT NULL DEFAULT FALSE,
    started_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    last_heartbeat_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    heartbeat_count INTEGER NOT NULL DEFAULT 0
        CHECK (heartbeat_count >= 0),
    -- Hard lifetime cap; heartbeats past it end the session
    -- as expired instead of reviving it forever.
    expires_at TIMESTAMPTZ NOT NULL,
    ended_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    CHECK ((status = 'active') = (ended_at IS NULL)),
    CHECK ((status = 'active') = (end_reason IS NULL)),
    CHECK ((status = 'expired') = (end_reason = 'expired')),
    CHECK (expires_at > started_at),
    UNIQUE (id, center_id),
    FOREIGN KEY (quiz_id, center_id)
        REFERENCES quizzes (id, center_id),
    FOREIGN KEY (class_id, center_id)
        REFERENCES classes (id, center_id),
    FOREIGN KEY (attempt_id, center_id)
        REFERENCES quiz_attempts (id, center_id)
);
-- Composite foreign keys reference (id, center_id); PostgreSQL
-- requires the referenced columns to be unique.
ALTER TABLE exam_client_sessions ADD CONSTRAINT exam_client_sessions_id_center_key UNIQUE (id, center_id);
CREATE UNIQUE INDEX exam_client_sessions_one_active_idx
    ON exam_client_sessions (student_id)
    WHERE deleted_at IS NULL AND status = 'active';
CREATE INDEX exam_client_sessions_center_idx
    ON exam_client_sessions (center_id, status, started_at DESC)
    WHERE deleted_at IS NULL;
CREATE INDEX exam_client_sessions_quiz_idx
    ON exam_client_sessions (quiz_id, status, started_at DESC)
    WHERE deleted_at IS NULL;
CREATE INDEX exam_client_sessions_student_idx
    ON exam_client_sessions (student_id, started_at DESC)
    WHERE deleted_at IS NULL;

-- Append-only client integrity events of one session.
-- Severity is derived by the server from the type; the
-- client cannot downgrade its own events.
CREATE TABLE exam_client_events (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    session_id UUID NOT NULL,
    student_id UUID NOT NULL REFERENCES users(id),
    attempt_id UUID,
    event_type TEXT NOT NULL
        CHECK (event_type IN (
            'app_switch', 'screenshot_attempt',
            'clipboard_copy', 'clipboard_paste',
            'shortcut_attempt', 'focus_loss',
            'fullscreen_exit', 'tab_hidden', 'window_blur'
        )),
    severity TEXT NOT NULL
        CHECK (severity IN ('info', 'warning', 'critical')),
    detail TEXT
        CHECK (detail IS NULL
            OR char_length(detail) BETWEEN 1 AND 500),
    occurred_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    FOREIGN KEY (session_id, center_id)
        REFERENCES exam_client_sessions (id, center_id),
    FOREIGN KEY (attempt_id, center_id)
        REFERENCES quiz_attempts (id, center_id)
);
CREATE INDEX exam_client_events_session_idx
    ON exam_client_events (session_id, occurred_at, id)
    WHERE deleted_at IS NULL;

-- The proctoring board reads `quiz_attempt_events`; let the
-- three secure-client-only signals join that log so a
-- mirrored app switch / screenshot / shortcut shows up as
-- an integrity alert next to tab switches. The direct
-- student report endpoint still accepts only its five
-- original client types (handler allow-list).
ALTER TABLE quiz_attempt_events
    DROP CONSTRAINT quiz_attempt_events_event_type_check;
ALTER TABLE quiz_attempt_events
    ADD CONSTRAINT quiz_attempt_events_event_type_check
        CHECK (event_type IN (
            'tab_hidden', 'window_blur', 'fullscreen_exit',
            'copy_attempt', 'paste_attempt',
            'app_switch', 'screenshot_attempt',
            'shortcut_attempt',
            'late_submission', 'late_submission_rejected'
        ));

INSERT INTO permissions (code, description) VALUES
    ('exam-client:use',
     'Start and run own secure exam-client sessions with preflight and integrity events'),
    ('exam-client:read',
     'Supervise secure exam-client sessions and their integrity events')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code = 'STUDENT'
    AND p.code = 'exam-client:use'
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN ('ACADEMIC_MANAGER', 'TEACHER', 'EXAMINER')
    AND p.code = 'exam-client:read'
ON CONFLICT DO NOTHING;
