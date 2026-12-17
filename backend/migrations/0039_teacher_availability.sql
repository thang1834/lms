-- Weekly teacher availability: third phase-6 teacher slice
-- (issue #10, FR-SUB-01). The substitute marketplace of
-- migration 0038 shipped without the weekly availability
-- calendar; this table closes that gap so the training office
-- can avoid a teacher's busy hours when scheduling classes and
-- a peer browsing the marketplace sees whether an open session
-- falls inside their own declared free time.
--
-- One row is one recurring weekly slot of one teacher:
-- ISO weekday (1 = Monday .. 7 = Sunday), a start/end pair in
-- minutes after local midnight (Asia/Ho_Chi_Minh, the same
-- fixed timezone the cockpit and coordinator board resolve in
-- while centers have no timezone column), and a kind:
-- 'available' (free to teach) or 'unavailable' (busy, do not
-- schedule). Minutes instead of TIME keep the no-overlap rule
-- enforceable in the database: an exclusion constraint over
-- (center, teacher, weekday, minute range) rejects overlapping
-- live slots of either kind, so a teacher can never declare
-- themselves both free and busy at the same time. The handler
-- validates the same rule first for a friendly error and the
-- constraint is the backstop, like the live-request partial
-- unique index in 0038. btree_gist is a trusted extension
-- (PostgreSQL 13+), installable by the database owner.
--
-- Writes replace the teacher's whole week in one transaction
-- (soft-delete the old rows, insert the new set), which keeps
-- the client simple and the operation idempotent in state.
-- Same tenant rules as the earlier teacher slices (ADR-0011):
-- center_id on the row, the six ADR-0005 audit fields plus
-- soft delete. The teacher reference is a plain user id
-- validated in the service (active account, TEACHER role);
-- users have no (id, center_id) unique key because platform
-- accounts have a null center.
--
-- RBAC matrix section 3.3 (availability:* rows): read goes to
-- SUPER_ADMIN, ACADEMIC_MANAGER, CLASS_COORDINATOR (every
-- teacher of the center, for scheduling) and TEACHER (their
-- own week only); write is TEACHER-only and only ever their
-- own week -- managers never edit a teacher's declaration.
-- TA receives neither in this slice: FR-SUB-01 speaks of
-- teachers, and the marketplace already excludes TA from
-- claiming, so availability follows the same line until a
-- later decision widens it. EXAMINER, STUDENT, PARENT and
-- PLATFORM_ADMIN receive none of this.
CREATE EXTENSION IF NOT EXISTS btree_gist;

CREATE TABLE teacher_availability_slots (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    teacher_id UUID NOT NULL REFERENCES users(id),
    weekday SMALLINT NOT NULL CHECK (weekday BETWEEN 1 AND 7),
    start_minute SMALLINT NOT NULL
        CHECK (start_minute BETWEEN 0 AND 1439),
    end_minute SMALLINT NOT NULL
        CHECK (end_minute BETWEEN 1 AND 1440),
    kind TEXT NOT NULL CHECK (kind IN ('available', 'unavailable')),
    note TEXT CHECK (char_length(note) <= 200),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    CHECK (start_minute < end_minute),
    -- No two live slots of one teacher overlap on one weekday,
    -- whatever their kind: free and busy never contradict.
    EXCLUDE USING gist (
        center_id WITH =,
        teacher_id WITH =,
        weekday WITH =,
        int4range(start_minute, end_minute) WITH &&
    ) WHERE (deleted_at IS NULL)
);
CREATE INDEX teacher_availability_center_teacher_idx
    ON teacher_availability_slots (center_id, teacher_id, weekday, start_minute)
    WHERE deleted_at IS NULL;

INSERT INTO permissions (code, description) VALUES
    ('availability:read',
        'View weekly teacher availability'),
    ('availability:write',
        'Declare own weekly availability')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN (
        'SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR'
    )
    AND p.code = 'availability:read'
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code = 'TEACHER'
    AND p.code IN ('availability:read', 'availability:write')
ON CONFLICT DO NOTHING;
