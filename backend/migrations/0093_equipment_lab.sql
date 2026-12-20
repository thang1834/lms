-- Equipment and lab room management (phase 6,
-- feature 47): a center-wide register of physical
-- equipment (computers, projectors, audio, network
-- gear, furniture, lab kits) pinned to a campus and
-- optionally a room, plus a loan ledger so staff can
-- lend an item to a center user and take it back with
-- a recorded return condition. One open loan per item
-- is enforced by a partial unique index; lending flips
-- the item to `in_use` in the same transaction.
--
-- Boundary: no barcode/RFID scanning, depreciation or
-- purchase-order accounting, maintenance tickets,
-- reservation calendar or student self-service loans
-- in this slice; the register and the loan ledger are
-- the whole scope.
--
-- Assumptions pending the owner's word: the category
-- and status allowlists below, only `available` items
-- can be lent, a `damaged`/`broken` return sends the
-- item to `maintenance`, codes are unique per center
-- among live rows (case-sensitive), and borrowers are
-- active users of the same center.
--
-- RBAC: `equipment:read` goes to SUPER_ADMIN,
-- ACADEMIC_MANAGER, CLASS_COORDINATOR, TEACHER and TA;
-- `equipment:manage` (register CRUD) and
-- `equipment:loan` (lend/return) go to SUPER_ADMIN,
-- ACADEMIC_MANAGER and CLASS_COORDINATOR. Handlers
-- also require a matrix role plus a center scope, so
-- a custom role holding a permission alone reaches
-- nothing. PLATFORM_ADMIN receives none of them:
-- equipment is tenant business data.
CREATE TABLE equipment_items (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    campus_id UUID NOT NULL,
    room_id UUID,
    code TEXT NOT NULL,
    name TEXT NOT NULL,
    category TEXT NOT NULL
        CHECK (category IN (
            'computer', 'projector', 'audio', 'network',
            'furniture', 'lab_kit', 'other')),
    serial_number TEXT,
    status TEXT NOT NULL DEFAULT 'available'
        CHECK (status IN (
            'available', 'in_use', 'maintenance',
            'broken', 'retired')),
    condition_note TEXT,
    purchased_at DATE,
    warranty_until DATE,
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
    CHECK (warranty_until IS NULL OR purchased_at IS NULL
        OR warranty_until >= purchased_at)
);
CREATE UNIQUE INDEX equipment_items_center_code_live_idx
    ON equipment_items (center_id, code)
    WHERE deleted_at IS NULL;
CREATE INDEX equipment_items_center_status_idx
    ON equipment_items (center_id, status)
    WHERE deleted_at IS NULL;
CREATE INDEX equipment_items_center_campus_idx
    ON equipment_items (center_id, campus_id)
    WHERE deleted_at IS NULL;

CREATE TABLE equipment_loans (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    equipment_id UUID NOT NULL,
    borrower_user_id UUID NOT NULL REFERENCES users(id),
    purpose TEXT,
    borrowed_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    due_at TIMESTAMPTZ NOT NULL,
    returned_at TIMESTAMPTZ,
    return_condition TEXT
        CHECK (return_condition IN (
            'good', 'worn', 'damaged', 'broken')),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    FOREIGN KEY (equipment_id, center_id)
        REFERENCES equipment_items (id, center_id),
    CHECK (due_at > borrowed_at),
    CHECK (returned_at IS NULL OR returned_at >= borrowed_at),
    CHECK ((returned_at IS NULL) = (return_condition IS NULL))
);
-- One open loan per item: the database-level guard
-- behind the handler's status check.
CREATE UNIQUE INDEX equipment_loans_one_open_idx
    ON equipment_loans (equipment_id)
    WHERE returned_at IS NULL AND deleted_at IS NULL;
CREATE INDEX equipment_loans_center_due_idx
    ON equipment_loans (center_id, due_at)
    WHERE returned_at IS NULL AND deleted_at IS NULL;
CREATE INDEX equipment_loans_center_created_idx
    ON equipment_loans (center_id, created_at DESC)
    WHERE deleted_at IS NULL;

INSERT INTO permissions (code, description) VALUES
    ('equipment:read',
     'View the equipment register, loans and summary of the center'),
    ('equipment:manage',
     'Create, update and remove equipment register entries'),
    ('equipment:loan',
     'Lend equipment to center users and record returns')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r
JOIN permissions p ON p.code = 'equipment:read'
WHERE r.code IN (
    'SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR',
    'TEACHER', 'TA')
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r
JOIN permissions p ON p.code IN ('equipment:manage', 'equipment:loan')
WHERE r.code IN (
    'SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR')
ON CONFLICT DO NOTHING;
