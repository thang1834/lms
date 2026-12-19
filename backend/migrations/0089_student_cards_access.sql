-- Student cards and access control (phase 3,
-- feature 60): per-center student cards linked to a
-- STUDENT of the same center and an append-only log of
-- entry/exit checks by card code. A check always writes
-- one event row -- granted, or denied with a reason
-- (unknown card, suspended, lost, replaced, expired or
-- not yet valid) -- so a refused tap is evidence, not a
-- lost error. Every table is center-scoped with
-- composite foreign keys blocking cross-tenant rows,
-- audit fields and soft delete (ADR-0005). Dates are
-- calendar dates judged in Asia/Ho_Chi_Minh; a card is
-- usable on its issued and expiry dates inclusive.
--
-- Boundary, stated plainly: backend only, no web UI in
-- this slice. No card printing, NFC/RFID hardware,
-- turnstile, photo, biometric or anti-passback rule
-- yet; the gate label is free text naming the door or
-- desk that recorded the check. An access event is not
-- class attendance and never writes attendance rows.
--
-- Assumptions pending the owner's word: one live card
-- code per center (case-insensitive, stored
-- upper-cased), at most one ACTIVE card per student
-- (suspended/lost cards may coexist until replaced),
-- the status lifecycle active/suspended/lost/replaced
-- with replaced terminal and reached only through the
-- replace flow, denied checks recorded with HTTP 201
-- like granted ones, expiry inclusive, and the role
-- grants below (TEACHER, TA, EXAMINER, STUDENT, PARENT
-- and PLATFORM_ADMIN receive nothing yet, because card
-- codes are credentials and movement history is
-- front-desk data).
--
-- RBAC: `access:read` and `access:manage` go to
-- SUPER_ADMIN, ACADEMIC_MANAGER and CLASS_COORDINATOR
-- (the front desk issues cards and staffs the gate).
-- Handlers also require a matrix role plus a center
-- scope, so a custom role holding a permission alone
-- reaches nothing.
CREATE TABLE student_cards (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    student_user_id UUID NOT NULL REFERENCES users(id),
    card_code TEXT NOT NULL
        CHECK (char_length(card_code) BETWEEN 1 AND 64),
    status TEXT NOT NULL DEFAULT 'active'
        CHECK (status IN (
            'active', 'suspended', 'lost', 'replaced')),
    issued_on DATE NOT NULL,
    expires_on DATE,
    -- Set exactly when this card was replaced by a
    -- newer card for the same student.
    replaced_by_card_id UUID,
    note TEXT
        CHECK (note IS NULL
            OR char_length(note) BETWEEN 1 AND 2000),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    CHECK (expires_on IS NULL OR expires_on >= issued_on),
    CHECK ((status = 'replaced')
        = (replaced_by_card_id IS NOT NULL)),
    FOREIGN KEY (replaced_by_card_id, center_id)
        REFERENCES student_cards(id, center_id),
    UNIQUE (id, center_id)
);
-- One live card code per center, case-insensitive; the
-- handler stores codes upper-cased. A replaced/lost
-- code stays reserved so an old card can never be
-- reissued to someone else while it is still live.
CREATE UNIQUE INDEX student_cards_code_live_idx
    ON student_cards (center_id, lower(card_code))
    WHERE deleted_at IS NULL;
-- At most one active card per student per center.
CREATE UNIQUE INDEX student_cards_active_student_idx
    ON student_cards (center_id, student_user_id)
    WHERE deleted_at IS NULL AND status = 'active';
CREATE INDEX student_cards_center_status_idx
    ON student_cards (center_id, status, issued_on DESC)
    WHERE deleted_at IS NULL;
CREATE INDEX student_cards_student_idx
    ON student_cards (center_id, student_user_id, issued_on DESC)
    WHERE deleted_at IS NULL;

-- Append-only access log: one row per entry/exit
-- check, granted or denied. Unknown codes keep only
-- the attempted code snapshot; known cards link the
-- card and its student. Rows are never updated or
-- deleted through the API.
CREATE TABLE access_events (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    card_id UUID,
    student_user_id UUID REFERENCES users(id),
    -- Snapshot of the code as presented, upper-cased,
    -- so unknown-card attempts stay auditable.
    card_code TEXT NOT NULL
        CHECK (char_length(card_code) BETWEEN 1 AND 64),
    direction TEXT NOT NULL
        CHECK (direction IN ('entry', 'exit')),
    result TEXT NOT NULL
        CHECK (result IN ('granted', 'denied')),
    reason TEXT NOT NULL
        CHECK (reason IN (
            'granted', 'unknown_card', 'card_suspended',
            'card_lost', 'card_replaced', 'card_expired',
            'card_not_yet_valid')),
    -- Free-text door/desk label, e.g. 'Main gate'.
    gate_label TEXT
        CHECK (gate_label IS NULL
            OR char_length(gate_label) BETWEEN 1 AND 100),
    occurred_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    CHECK ((result = 'granted') = (reason = 'granted')),
    CHECK ((reason = 'unknown_card')
        = (card_id IS NULL AND student_user_id IS NULL)),
    FOREIGN KEY (card_id, center_id)
        REFERENCES student_cards(id, center_id),
    UNIQUE (id, center_id)
);
CREATE INDEX access_events_center_time_idx
    ON access_events (center_id, occurred_at DESC)
    WHERE deleted_at IS NULL;
CREATE INDEX access_events_card_idx
    ON access_events (center_id, card_id, occurred_at DESC)
    WHERE deleted_at IS NULL;
CREATE INDEX access_events_student_idx
    ON access_events (center_id, student_user_id, occurred_at DESC)
    WHERE deleted_at IS NULL;

INSERT INTO permissions (code, description) VALUES
    ('access:read',
     'View student cards, access events and summary'),
    ('access:manage',
     'Issue, update and replace student cards, record access checks')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN ('SUPER_ADMIN', 'ACADEMIC_MANAGER',
                 'CLASS_COORDINATOR')
    AND p.code IN ('access:read', 'access:manage')
ON CONFLICT DO NOTHING;
