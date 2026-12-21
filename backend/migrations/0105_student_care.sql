-- Student care services (phase 9, feature 77):
-- three per-center registers for the daily care
-- operations of a center that serves children:
-- school-bus routes with a passenger roster and
-- boarding/alighting outcomes, boarding (meal and
-- nap) records per student per day, and medical
-- records (health checks, vaccinations,
-- medication, illness and injury) followed until
-- resolved or referred.
--
-- Boundary: this slice is the registers only. It
-- tracks no vehicle by GPS, plans no route on a
-- map, charges no transport/boarding fee, sends
-- no notification to guardians, stores no medical
-- file and makes no medical decision; staff run
-- the service in person and record outcomes here.
-- Student, driver and guardian names, phone
-- numbers, dietary notes and medical text stay in
-- these rows of the caller's center and never
-- enter audit metadata.
--
-- Assumptions pending the owner's word: route
-- directions pickup/dropoff/round_trip, capacity
-- 1-100 seats (default 16), at most 100 passengers
-- on creation, route lifecycle draft -> active
-- <-> suspended -> archived, passenger outcomes
-- registered/boarded/dropped/absent/cancelled
-- recorded only while the route is active (staff
-- reset the roster to registered for the next
-- run; there is no per-day trip entity yet),
-- cancelled passengers free their seat and every
-- other status keeps it, soft-delete only a
-- draft/suspended/archived route, boarding meal
-- types lunch/snack/lunch_and_snack/none with a
-- nap flag and lifecycle registered -> present ->
-- completed or registered -> absent/cancelled,
-- one live boarding record per student per day,
-- soft-delete only a registered/cancelled
-- boarding record, medical record types
-- health_check/vaccination/medication/illness/
-- injury/other, severities low/medium/high/
-- critical, lifecycle open -> monitoring/
-- referred -> resolved with resolved terminal and
-- kept as history (no delete endpoint), students
-- identified by free-text name plus optional code
-- (no foreign key to a student account yet), and
-- the roles below (teachers and parents have no
-- access in this slice).
--
-- RBAC: `transport:read`/`transport:manage`,
-- `boarding:read`/`boarding:manage` and
-- `medical:read`/`medical:manage` all go to
-- SUPER_ADMIN, ACADEMIC_MANAGER and
-- CLASS_COORDINATOR because daily care operations
-- sit with the coordinator's office. Handlers also
-- require a matrix role plus a center scope, so a
-- custom role holding a permission alone reaches
-- nothing. PLATFORM_ADMIN receives none of them:
-- care registers are tenant data, and medical
-- rows are sensitive tenant data.
CREATE TABLE transport_routes (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    name TEXT NOT NULL
        CHECK (char_length(name) BETWEEN 1 AND 200),
    direction TEXT NOT NULL DEFAULT 'round_trip'
        CHECK (direction IN (
            'pickup', 'dropoff', 'round_trip')),
    vehicle_plate TEXT
        CHECK (vehicle_plate IS NULL
            OR char_length(vehicle_plate)
                BETWEEN 1 AND 30),
    driver_name TEXT
        CHECK (driver_name IS NULL
            OR char_length(driver_name)
                BETWEEN 1 AND 200),
    driver_phone TEXT
        CHECK (driver_phone IS NULL
            OR char_length(driver_phone)
                BETWEEN 1 AND 30),
    capacity INTEGER NOT NULL DEFAULT 16
        CHECK (capacity BETWEEN 1 AND 100),
    departure_time TEXT
        CHECK (departure_time IS NULL
            OR departure_time
                ~ '^[0-9]{2}:[0-9]{2}$'),
    status TEXT NOT NULL DEFAULT 'draft'
        CHECK (status IN (
            'draft', 'active', 'suspended',
            'archived')),
    note TEXT
        CHECK (note IS NULL
            OR char_length(note) BETWEEN 1 AND 1000),
    activated_at TIMESTAMPTZ,
    archived_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    CHECK (status NOT IN ('active', 'suspended')
        OR activated_at IS NOT NULL),
    CHECK (status <> 'archived'
        OR archived_at IS NOT NULL)
);
CREATE INDEX transport_routes_center_status_idx
    ON transport_routes (center_id, status, created_at DESC)
    WHERE deleted_at IS NULL;

CREATE TABLE transport_passengers (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    route_id UUID NOT NULL,
    sequence INTEGER NOT NULL
        CHECK (sequence BETWEEN 1 AND 200),
    student_name TEXT NOT NULL
        CHECK (char_length(student_name)
            BETWEEN 1 AND 200),
    student_code TEXT
        CHECK (student_code IS NULL
            OR char_length(student_code)
                BETWEEN 1 AND 100),
    pickup_point TEXT NOT NULL
        CHECK (char_length(pickup_point)
            BETWEEN 1 AND 300),
    guardian_phone TEXT
        CHECK (guardian_phone IS NULL
            OR char_length(guardian_phone)
                BETWEEN 1 AND 30),
    status TEXT NOT NULL DEFAULT 'registered'
        CHECK (status IN (
            'registered', 'boarded', 'dropped',
            'absent', 'cancelled')),
    note TEXT
        CHECK (note IS NULL
            OR char_length(note) BETWEEN 1 AND 500),
    boarded_at TIMESTAMPTZ,
    dropped_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    FOREIGN KEY (route_id, center_id)
        REFERENCES transport_routes (id, center_id),
    CHECK (status <> 'boarded'
        OR boarded_at IS NOT NULL),
    CHECK (status <> 'dropped'
        OR dropped_at IS NOT NULL)
);
CREATE UNIQUE INDEX transport_passengers_route_sequence_live_idx
    ON transport_passengers (route_id, sequence)
    WHERE deleted_at IS NULL;
CREATE INDEX transport_passengers_route_idx
    ON transport_passengers (center_id, route_id, sequence)
    WHERE deleted_at IS NULL;

CREATE TABLE boarding_records (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    student_name TEXT NOT NULL
        CHECK (char_length(student_name)
            BETWEEN 1 AND 200),
    student_code TEXT
        CHECK (student_code IS NULL
            OR char_length(student_code)
                BETWEEN 1 AND 100),
    service_date DATE NOT NULL,
    meal_type TEXT NOT NULL DEFAULT 'lunch'
        CHECK (meal_type IN (
            'lunch', 'snack', 'lunch_and_snack',
            'none')),
    nap BOOLEAN NOT NULL DEFAULT TRUE,
    dietary_note TEXT
        CHECK (dietary_note IS NULL
            OR char_length(dietary_note)
                BETWEEN 1 AND 500),
    status TEXT NOT NULL DEFAULT 'registered'
        CHECK (status IN (
            'registered', 'present', 'absent',
            'completed', 'cancelled')),
    note TEXT
        CHECK (note IS NULL
            OR char_length(note) BETWEEN 1 AND 500),
    checked_in_at TIMESTAMPTZ,
    checked_out_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    CHECK (status NOT IN ('present', 'completed')
        OR checked_in_at IS NOT NULL),
    CHECK (status <> 'completed'
        OR checked_out_at IS NOT NULL)
);
CREATE UNIQUE INDEX boarding_records_student_day_live_idx
    ON boarding_records (
        center_id, service_date,
        lower(student_name),
        coalesce(student_code, ''))
    WHERE deleted_at IS NULL
      AND status <> 'cancelled';
CREATE INDEX boarding_records_center_date_idx
    ON boarding_records (center_id, service_date DESC, status)
    WHERE deleted_at IS NULL;

CREATE TABLE medical_records (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    student_name TEXT NOT NULL
        CHECK (char_length(student_name)
            BETWEEN 1 AND 200),
    student_code TEXT
        CHECK (student_code IS NULL
            OR char_length(student_code)
                BETWEEN 1 AND 100),
    record_type TEXT NOT NULL
        CHECK (record_type IN (
            'health_check', 'vaccination',
            'medication', 'illness', 'injury',
            'other')),
    severity TEXT NOT NULL DEFAULT 'low'
        CHECK (severity IN (
            'low', 'medium', 'high', 'critical')),
    occurred_on DATE NOT NULL,
    summary TEXT NOT NULL
        CHECK (char_length(summary)
            BETWEEN 1 AND 2000),
    action_taken TEXT
        CHECK (action_taken IS NULL
            OR char_length(action_taken)
                BETWEEN 1 AND 2000),
    guardian_notified BOOLEAN NOT NULL DEFAULT FALSE,
    follow_up_date DATE,
    status TEXT NOT NULL DEFAULT 'open'
        CHECK (status IN (
            'open', 'monitoring', 'referred',
            'resolved')),
    resolved_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    CHECK (status <> 'resolved'
        OR resolved_at IS NOT NULL),
    CHECK (follow_up_date IS NULL
        OR follow_up_date >= occurred_on)
);
CREATE INDEX medical_records_center_status_idx
    ON medical_records (center_id, status, severity, occurred_on DESC)
    WHERE deleted_at IS NULL;

INSERT INTO permissions (code, description) VALUES
    ('transport:read',
     'View school-bus routes, passenger rosters and care summary'),
    ('transport:manage',
     'Create and run school-bus routes and record passenger outcomes'),
    ('boarding:read',
     'View boarding meal and nap records'),
    ('boarding:manage',
     'Create boarding records and record attendance outcomes'),
    ('medical:read',
     'View student medical records'),
    ('medical:manage',
     'Create medical records and follow them to resolution')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r
JOIN permissions p ON p.code IN (
    'transport:read', 'transport:manage',
    'boarding:read', 'boarding:manage',
    'medical:read', 'medical:manage')
WHERE r.code IN (
    'SUPER_ADMIN', 'ACADEMIC_MANAGER',
    'CLASS_COORDINATOR')
ON CONFLICT DO NOTHING;
