-- Online meeting links and calendar feed (phase 6,
-- feature 42): one live meeting link per class session
-- (Zoom / Google Meet / Microsoft Teams / other https
-- provider), set by staff or the session teacher and
-- visible only to people with a real tie to the session
-- (staff, session teacher/assistant, enrolled student,
-- linked parent). The link itself is created in the
-- provider's own product; this system stores and scopes
-- it, and exports the caller's upcoming meetings as an
-- iCalendar (.ics) feed for Google/Apple/Outlook
-- Calendar. No provider API account, OAuth or webhook
-- is needed for this slice.
--
-- Boundary: no automatic meeting creation, recording,
-- attendance sync from the provider, or calendar
-- two-way sync. Join URLs are validated server-side
-- (https only, provider host allowlist) so a stored
-- link cannot become a phishing redirect.
--
-- Assumptions pending the owner's word: one live link
-- per session (replacing soft-deletes the old row),
-- CLASS_COORDINATOR may manage links center-wide,
-- TEACHER only for own sessions, passcode stored in
-- plain text because it must be shown to joiners, and
-- the .ics feed covers the next 90 days.
--
-- RBAC: `meetings:read` goes to all eight center roles
-- (the handler narrows by session tie);
-- `meetings:manage` goes to SUPER_ADMIN,
-- ACADEMIC_MANAGER, CLASS_COORDINATOR and TEACHER
-- (teacher narrowed to own sessions). Handlers also
-- require a matrix role plus a center scope, so a
-- custom role holding a permission alone reaches
-- nothing. PLATFORM_ADMIN receives neither.
CREATE TABLE session_meetings (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    class_session_id UUID NOT NULL,
    provider TEXT NOT NULL
        CHECK (provider IN (
            'zoom', 'google_meet', 'microsoft_teams', 'other')),
    join_url TEXT NOT NULL,
    meeting_code TEXT,
    passcode TEXT,
    notes TEXT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    FOREIGN KEY (class_session_id, center_id)
        REFERENCES class_sessions (id, center_id)
);
CREATE UNIQUE INDEX session_meetings_session_live_idx
    ON session_meetings (class_session_id)
    WHERE deleted_at IS NULL;
CREATE INDEX session_meetings_center_created_idx
    ON session_meetings (center_id, created_at DESC)
    WHERE deleted_at IS NULL;

INSERT INTO permissions (code, description) VALUES
    ('meetings:read',
     'View online meeting links of sessions the caller is tied to'),
    ('meetings:manage',
     'Set, replace and remove online meeting links of class sessions')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r
JOIN permissions p ON p.code = 'meetings:read'
WHERE r.code IN (
    'SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR',
    'TEACHER', 'TA', 'STUDENT', 'PARENT')
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r
JOIN permissions p ON p.code = 'meetings:manage'
WHERE r.code IN (
    'SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR',
    'TEACHER')
ON CONFLICT DO NOTHING;
