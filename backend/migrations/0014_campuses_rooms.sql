-- Campuses and rooms: the first phase-2 master data (issue #5).
--
-- Every row carries center_id and every query is scoped by it (ADR-0011
-- tenant isolation): a campus or room of another center answers the same
-- *_NOT_FOUND as a missing record. Deletes are soft (deleted_at) so
-- later domains (classes, sessions) can keep historical references;
-- codes are unique among live rows only, so a retired code can be
-- reused after its record is deleted. Rooms denormalize center_id and
-- reference campuses through a composite foreign key, which makes a
-- room pointing at another center's campus impossible at the database
-- level, not just by handler discipline.
CREATE TABLE campuses (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    code TEXT NOT NULL,
    name TEXT NOT NULL,
    address TEXT,
    phone TEXT,
    status TEXT NOT NULL DEFAULT 'active'
        CHECK (status IN ('active', 'inactive')),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    deleted_at TIMESTAMPTZ,
    -- Target for the composite rooms foreign key below.
    UNIQUE (id, center_id)
);
CREATE UNIQUE INDEX campuses_center_code_live_idx
    ON campuses (center_id, code) WHERE deleted_at IS NULL;
CREATE INDEX campuses_center_status_idx
    ON campuses (center_id, status) WHERE deleted_at IS NULL;

CREATE TABLE rooms (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    campus_id UUID NOT NULL,
    code TEXT NOT NULL,
    name TEXT NOT NULL,
    capacity INTEGER NOT NULL CHECK (capacity BETWEEN 1 AND 1000),
    room_type TEXT NOT NULL DEFAULT 'classroom'
        CHECK (room_type IN (
            'classroom', 'computer_lab', 'lab', 'music', 'art',
            'meeting', 'other'
        )),
    status TEXT NOT NULL DEFAULT 'active'
        CHECK (status IN ('active', 'inactive', 'maintenance')),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    deleted_at TIMESTAMPTZ,
    FOREIGN KEY (campus_id, center_id) REFERENCES campuses (id, center_id)
);
CREATE UNIQUE INDEX rooms_campus_code_live_idx
    ON rooms (campus_id, code) WHERE deleted_at IS NULL;
CREATE INDEX rooms_center_campus_idx
    ON rooms (center_id, campus_id) WHERE deleted_at IS NULL;
CREATE INDEX rooms_center_status_idx
    ON rooms (center_id, status) WHERE deleted_at IS NULL;

-- RBAC matrix section 3.3. Read is granted outright to the staff roles
-- whose scope is the whole center or their assigned classes; EXAMINER,
-- STUDENT and PARENT hold only a conditional (related-class) read, which
-- is granted when class scope enforcement lands, not ahead of it.
-- Campus create/update: SUPER_ADMIN and ACADEMIC_MANAGER (the manager
-- maintains operational details); campus delete stays SUPER_ADMIN.
-- Room create/update/delete: SUPER_ADMIN and ACADEMIC_MANAGER; the
-- CLASS_COORDINATOR campus-scoped grant waits for campus assignment.
-- PLATFORM_ADMIN deliberately receives none of these: campuses and
-- rooms are tenant business data.
INSERT INTO permissions (code, description) VALUES
    ('campuses:read', 'List and view campuses'),
    ('campuses:create', 'Create campuses'),
    ('campuses:update', 'Update campuses'),
    ('campuses:delete', 'Soft-delete campuses'),
    ('rooms:read', 'List and view rooms'),
    ('rooms:create', 'Create rooms'),
    ('rooms:update', 'Update rooms'),
    ('rooms:delete', 'Soft-delete rooms')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN (
        'SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR',
        'TEACHER', 'TA'
    )
    AND p.code IN ('campuses:read', 'rooms:read')
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN ('SUPER_ADMIN', 'ACADEMIC_MANAGER')
    AND p.code IN (
        'campuses:create', 'campuses:update',
        'rooms:create', 'rooms:update', 'rooms:delete'
    )
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code = 'SUPER_ADMIN'
    AND p.code = 'campuses:delete'
ON CONFLICT DO NOTHING;
