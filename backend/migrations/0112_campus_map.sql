-- Campus map and directions (feature 76): a
-- per-center registry of map points layered on
-- the existing campuses and rooms master data
-- (migration 0014). Managers state where each
-- point sits (optional coordinates, address,
-- floor label), when it opens, how to reach it
-- in words and an optional external map
-- reference URL; routes between two points
-- carry the travel mode, distance, duration
-- and step-by-step directions text. Points and
-- routes move draft -> published -> archived
-- -> draft; only published routes answer the
-- directions lookup.
--
-- Boundary: this slice is the registry plus a
-- deterministic directions lookup and an
-- external reference link builder. It calls no
-- paid map API, renders no map tiles and
-- tracks nobody in real time: the external
-- link is a plain reference URL the client may
-- open. Audit rows carry kinds, statuses and
-- counts only -- never names, addresses or
-- directions text.
--
-- Assumptions pending the owner's word: the
-- point kinds, the route modes, the publish
-- lifecycle, the public flag meaning (stored
-- for a future public page, nothing is public
-- yet) and the roles below.
--
-- RBAC: `campus_map:read` goes to SUPER_ADMIN,
-- ACADEMIC_MANAGER, CLASS_COORDINATOR, TEACHER
-- and TA, matching the campuses/rooms read
-- grant; `campus_map:manage` goes to
-- SUPER_ADMIN and ACADEMIC_MANAGER. Handlers
-- also require a matrix role plus a center
-- scope, so a custom role holding a permission
-- alone reaches nothing. PLATFORM_ADMIN
-- receives neither: map points are tenant data.
CREATE TABLE campus_map_points (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    campus_id UUID NOT NULL,
    -- Optional room of the same campus, checked
    -- in the service; the composite foreign key
    -- pins it to this center.
    room_id UUID,
    code TEXT NOT NULL
        CHECK (char_length(code) BETWEEN 2 AND 48),
    name TEXT NOT NULL
        CHECK (char_length(name) BETWEEN 1 AND 160),
    kind TEXT NOT NULL DEFAULT 'other'
        CHECK (kind IN (
            'entrance', 'reception', 'classroom_block',
            'parking', 'canteen', 'library', 'office',
            'sports', 'medical', 'other')),
    latitude DOUBLE PRECISION
        CHECK (latitude IS NULL
            OR latitude BETWEEN -90 AND 90),
    longitude DOUBLE PRECISION
        CHECK (longitude IS NULL
            OR longitude BETWEEN -180 AND 180),
    address TEXT
        CHECK (address IS NULL
            OR char_length(address) BETWEEN 1 AND 500),
    floor_label TEXT
        CHECK (floor_label IS NULL
            OR char_length(floor_label) BETWEEN 1 AND 64),
    opens_at TEXT
        CHECK (opens_at IS NULL
            OR opens_at ~ '^([01][0-9]|2[0-3]):[0-5][0-9]$'),
    closes_at TEXT
        CHECK (closes_at IS NULL
            OR closes_at ~ '^([01][0-9]|2[0-3]):[0-5][0-9]$'),
    opening_days TEXT
        CHECK (opening_days IS NULL
            OR char_length(opening_days) BETWEEN 1 AND 160),
    directions_note TEXT
        CHECK (directions_note IS NULL
            OR char_length(directions_note) BETWEEN 1 AND 2000),
    external_map_url TEXT
        CHECK (external_map_url IS NULL
            OR char_length(external_map_url) BETWEEN 1 AND 1000),
    is_public BOOLEAN NOT NULL DEFAULT FALSE,
    sort_order INTEGER NOT NULL DEFAULT 0
        CHECK (sort_order BETWEEN 0 AND 100000),
    status TEXT NOT NULL DEFAULT 'draft'
        CHECK (status IN ('draft', 'published', 'archived')),
    published_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    FOREIGN KEY (campus_id, center_id)
        REFERENCES campuses (id, center_id),
    FOREIGN KEY (room_id, center_id)
        REFERENCES rooms (id, center_id),
    CHECK ((latitude IS NULL) = (longitude IS NULL)),
    CHECK ((opens_at IS NULL) = (closes_at IS NULL))
);
CREATE UNIQUE INDEX campus_map_points_center_code_live_idx
    ON campus_map_points (center_id, code)
    WHERE deleted_at IS NULL;
CREATE INDEX campus_map_points_center_status_idx
    ON campus_map_points (center_id, status, sort_order)
    WHERE deleted_at IS NULL;
CREATE INDEX campus_map_points_campus_idx
    ON campus_map_points (center_id, campus_id)
    WHERE deleted_at IS NULL;

CREATE TABLE campus_routes (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    from_point_id UUID NOT NULL,
    to_point_id UUID NOT NULL,
    title TEXT NOT NULL
        CHECK (char_length(title) BETWEEN 1 AND 200),
    mode TEXT NOT NULL DEFAULT 'walk'
        CHECK (mode IN ('walk', 'drive', 'bus', 'bicycle')),
    distance_meters INTEGER
        CHECK (distance_meters IS NULL
            OR distance_meters BETWEEN 1 AND 1000000),
    duration_minutes INTEGER
        CHECK (duration_minutes IS NULL
            OR duration_minutes BETWEEN 1 AND 1440),
    steps TEXT
        CHECK (steps IS NULL
            OR char_length(steps) BETWEEN 1 AND 5000),
    status TEXT NOT NULL DEFAULT 'draft'
        CHECK (status IN ('draft', 'published', 'archived')),
    published_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    FOREIGN KEY (from_point_id, center_id)
        REFERENCES campus_map_points (id, center_id),
    FOREIGN KEY (to_point_id, center_id)
        REFERENCES campus_map_points (id, center_id),
    CHECK (from_point_id <> to_point_id)
);
CREATE INDEX campus_routes_center_status_idx
    ON campus_routes (center_id, status, created_at DESC)
    WHERE deleted_at IS NULL;
CREATE INDEX campus_routes_lookup_idx
    ON campus_routes (center_id, from_point_id, to_point_id)
    WHERE deleted_at IS NULL AND status = 'published';

INSERT INTO permissions (code, description) VALUES
    ('campus_map:read',
     'Read campus map points, routes, directions, external map links and summary'),
    ('campus_map:manage',
     'Create, update, publish, archive and delete campus map points and routes')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r
JOIN permissions p ON p.code = 'campus_map:read'
WHERE r.code IN (
    'SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR',
    'TEACHER', 'TA')
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r
JOIN permissions p ON p.code = 'campus_map:manage'
WHERE r.code IN ('SUPER_ADMIN', 'ACADEMIC_MANAGER')
ON CONFLICT DO NOTHING;
