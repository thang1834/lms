-- Call center and consultation recording
-- registry (feature 73): a per-center log of
-- inbound and outbound consultation calls --
-- direction, purpose, outcome, duration, the
-- staff member in charge, an optional callback
-- time, an optional link to a CRM lead and/or a
-- consultation appointment, and a
-- logged / follow_up / closed lifecycle -- plus
-- recording references with a SHA-256 hash and
-- a retention date after which the reference is
-- purged. Only the reference and hash are
-- stored, never a recording file.
--
-- Phone minimisation: the full phone number is
-- never stored. Staff state it once on create
-- (or on an edit that replaces it); the service
-- normalises it (separators stripped, +84/84
-- folded to the domestic 0 form, the same rule
-- as CRM leads), keeps only the last four
-- digits for display and a SHA-256 hash of
-- "<center_id>:<normalised digits>" so the same
-- number can still be recognised inside one
-- center without keeping the number itself.
-- The hash is not a secret and a phone number
-- has a small search space, so it must still be
-- treated as personal data; it only avoids
-- storing or showing the full number.
--
-- Boundary: this slice is the in-center call
-- log and recording registry only. It connects
-- to no telephone exchange or call-center
-- provider, places no call, sends no SMS or
-- message, records no audio and stores no
-- recording file. CRM leads keep the admissions
-- funnel (feature 32) and consultation
-- appointments keep scheduling (feature 74);
-- a call log may link to either and replaces
-- neither -- logging a call moves no lead and
-- books no appointment. Audit rows carry
-- direction, purpose, outcome, status and
-- counts only -- never a phone number or its
-- last four digits, a contact name, a note, a
-- recording reference or a hash.
--
-- Assumptions pending the owner's word: the
-- direction, purpose and outcome lists, the
-- logged / follow_up / closed lifecycle (a
-- callback time on create opens the log as
-- follow_up; close from logged/follow_up;
-- reopen from closed; edit only while open;
-- soft-delete only a logged call with no
-- recording), the phone hash-plus-last-four
-- model above, a duration of 0-14400 seconds
-- that must be 0 for no_answer/busy/
-- wrong_number, the recording retention model
-- (a date-only retention_until, purge only
-- after that date, purge clears the reference
-- and keeps the hash as a tombstone) and the
-- roles below.
--
-- RBAC: `call_center:read` and
-- `call_center:manage` both go to SUPER_ADMIN,
-- ACADEMIC_MANAGER and CLASS_COORDINATOR --
-- coordinators run the consultation calls, so
-- unlike the legal registry they manage as
-- well as read. Handlers also require a matrix
-- role plus a center scope, so a custom role
-- holding a permission alone reaches nothing.
-- PLATFORM_ADMIN receives neither: call logs
-- are tenant data.
CREATE TABLE call_logs (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    -- Optional links to the admissions funnel
    -- and the appointment schedule; composite
    -- foreign keys keep them inside this center.
    lead_id UUID,
    appointment_id UUID,
    direction TEXT NOT NULL DEFAULT 'inbound'
        CHECK (direction IN ('inbound', 'outbound')),
    purpose TEXT NOT NULL DEFAULT 'other'
        CHECK (purpose IN (
            'admissions', 'course_info', 'tuition',
            'schedule', 'complaint', 'other')),
    contact_name TEXT
        CHECK (contact_name IS NULL
            OR char_length(contact_name) BETWEEN 1 AND 200),
    -- Display tail and recognition hash only;
    -- the full number is never stored (see the
    -- header note).
    phone_last4 TEXT NOT NULL
        CHECK (phone_last4 ~ '^[0-9]{4}$'),
    phone_hash_sha256 TEXT NOT NULL
        CHECK (phone_hash_sha256 ~ '^[0-9a-f]{64}$'),
    -- Staff member in charge of the call; the
    -- service checks the account is an active
    -- staff account of this center (users has no
    -- (id, center_id) unique key because platform
    -- accounts carry no center).
    staff_user_id UUID NOT NULL REFERENCES users(id),
    started_at TIMESTAMPTZ NOT NULL,
    duration_seconds INTEGER NOT NULL DEFAULT 0
        CHECK (duration_seconds BETWEEN 0 AND 14400),
    outcome TEXT NOT NULL DEFAULT 'connected'
        CHECK (outcome IN (
            'connected', 'no_answer', 'busy',
            'wrong_number', 'callback_requested',
            'other')),
    status TEXT NOT NULL DEFAULT 'logged'
        CHECK (status IN (
            'logged', 'follow_up', 'closed')),
    callback_at TIMESTAMPTZ,
    note TEXT
        CHECK (note IS NULL
            OR char_length(note) BETWEEN 1 AND 2000),
    closed_at TIMESTAMPTZ,
    closed_by UUID REFERENCES users(id),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    FOREIGN KEY (lead_id, center_id)
        REFERENCES crm_leads (id, center_id),
    FOREIGN KEY (appointment_id, center_id)
        REFERENCES consultation_appointments (id, center_id),
    CHECK (outcome NOT IN (
            'no_answer', 'busy', 'wrong_number')
        OR duration_seconds = 0),
    CHECK (status <> 'follow_up'
        OR callback_at IS NOT NULL),
    CHECK ((status = 'closed')
        = (closed_at IS NOT NULL)),
    CHECK ((closed_by IS NULL)
        = (closed_at IS NULL))
);
CREATE INDEX call_logs_center_status_idx
    ON call_logs (center_id, status, callback_at)
    WHERE deleted_at IS NULL;
CREATE INDEX call_logs_center_started_idx
    ON call_logs (center_id, started_at DESC)
    WHERE deleted_at IS NULL;
CREATE INDEX call_logs_center_staff_idx
    ON call_logs (center_id, staff_user_id, status)
    WHERE deleted_at IS NULL;
CREATE INDEX call_logs_center_phone_hash_idx
    ON call_logs (center_id, phone_hash_sha256)
    WHERE deleted_at IS NULL;
CREATE INDEX call_logs_lead_idx
    ON call_logs (center_id, lead_id)
    WHERE deleted_at IS NULL AND lead_id IS NOT NULL;

CREATE TABLE call_recordings (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    call_log_id UUID NOT NULL,
    -- Reference to a recording held elsewhere
    -- (provider or storage key); the file itself
    -- is never stored. Purging after the
    -- retention date clears the reference and
    -- keeps the hash as a tombstone.
    recording_reference TEXT
        CHECK (recording_reference IS NULL
            OR char_length(recording_reference)
                BETWEEN 1 AND 500),
    recording_hash_sha256 TEXT NOT NULL
        CHECK (recording_hash_sha256 ~ '^[0-9a-f]{64}$'),
    duration_seconds INTEGER
        CHECK (duration_seconds IS NULL
            OR duration_seconds BETWEEN 0 AND 14400),
    retention_until DATE NOT NULL,
    status TEXT NOT NULL DEFAULT 'active'
        CHECK (status IN ('active', 'purged')),
    purged_at TIMESTAMPTZ,
    purged_by UUID REFERENCES users(id),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    FOREIGN KEY (call_log_id, center_id)
        REFERENCES call_logs (id, center_id),
    CHECK ((status = 'active')
        = (recording_reference IS NOT NULL)),
    CHECK ((status = 'purged')
        = (purged_at IS NOT NULL)),
    CHECK ((purged_by IS NULL)
        = (purged_at IS NULL))
);
-- One live recording per reference in a center,
-- so the same provider recording cannot be
-- registered twice by accident.
CREATE UNIQUE INDEX call_recordings_center_reference_live_idx
    ON call_recordings (center_id, recording_reference)
    WHERE deleted_at IS NULL
      AND recording_reference IS NOT NULL;
CREATE INDEX call_recordings_center_status_idx
    ON call_recordings (center_id, status, retention_until)
    WHERE deleted_at IS NULL;
CREATE INDEX call_recordings_call_idx
    ON call_recordings (center_id, call_log_id)
    WHERE deleted_at IS NULL;

INSERT INTO permissions (code, description) VALUES
    ('call_center:read',
     'Read consultation call logs, recording references and summary'),
    ('call_center:manage',
     'Manage consultation call logs and recording references, schedule callbacks, close and reopen calls, purge recordings after retention')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r
CROSS JOIN permissions p
WHERE r.code IN (
    'SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR')
  AND p.code IN ('call_center:read', 'call_center:manage')
ON CONFLICT DO NOTHING;
