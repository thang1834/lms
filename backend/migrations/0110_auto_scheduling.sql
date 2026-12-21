-- Automatic schedule planning (feature 64):
-- a deterministic in-center solver. A plan
-- covers one week: managers state the working
-- days, the day window, the slot grid and the
-- objective weights, then add demands (one
-- class needs N sessions of M minutes with a
-- teacher, a group size and soft preferences).
-- Solving places sessions greedily in a fixed
-- order against the center's active rooms and
-- the teachers' declared unavailable slots,
-- stores every placement with its cost, lists
-- the sessions it could not place as conflicts
-- and scores the plan. The lifecycle is
-- draft -> solved -> approved -> applied, with
-- archive from any pre-applied state.
--
-- Boundary: this slice is the planning
-- registry. Applying a plan only stamps the
-- registry -- it never writes or overwrites
-- real class_sessions, because which existing
-- sessions an approved plan may replace is an
-- owner decision that is still open. Existing
-- sessions are not read as blockers either;
-- only rooms, demands and declared teacher
-- unavailability constrain the solver. Audit
-- rows carry statuses, weights and counts
-- only -- never class or teacher labels.
--
-- Assumptions pending the owner's word: the
-- objective weights and their defaults
-- (preferred day 40, room fit 20, teacher
-- balance 20, spread 20), the quality score
-- formula, the greedy deterministic order
-- (priority, then sessions per week, then
-- creation), one plan per week shape above,
-- and the roles below.
--
-- RBAC: `auto_scheduling:read` goes to
-- SUPER_ADMIN, ACADEMIC_MANAGER and
-- CLASS_COORDINATOR; `auto_scheduling:manage`
-- goes to SUPER_ADMIN and ACADEMIC_MANAGER.
-- Handlers also require a matrix role plus a
-- center scope, so a custom role holding a
-- permission alone reaches nothing.
-- PLATFORM_ADMIN receives neither: plans are
-- tenant data.
CREATE TABLE schedule_plans (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    name TEXT NOT NULL
        CHECK (char_length(name) BETWEEN 1 AND 160),
    week_start DATE NOT NULL,
    status TEXT NOT NULL DEFAULT 'draft'
        CHECK (status IN (
            'draft', 'solved', 'approved',
            'applied', 'archived')),
    working_days TEXT NOT NULL DEFAULT '1,2,3,4,5,6'
        CHECK (char_length(working_days) BETWEEN 1 AND 13),
    day_start_minute INTEGER NOT NULL DEFAULT 420
        CHECK (day_start_minute BETWEEN 0 AND 1439),
    day_end_minute INTEGER NOT NULL DEFAULT 1260
        CHECK (day_end_minute BETWEEN 1 AND 1440),
    slot_minutes INTEGER NOT NULL DEFAULT 30
        CHECK (slot_minutes IN (15, 30, 45, 60)),
    weight_preferred_day INTEGER NOT NULL DEFAULT 40
        CHECK (weight_preferred_day BETWEEN 0 AND 100),
    weight_room_fit INTEGER NOT NULL DEFAULT 20
        CHECK (weight_room_fit BETWEEN 0 AND 100),
    weight_teacher_balance INTEGER NOT NULL DEFAULT 20
        CHECK (weight_teacher_balance BETWEEN 0 AND 100),
    weight_spread INTEGER NOT NULL DEFAULT 20
        CHECK (weight_spread BETWEEN 0 AND 100),
    quality_score_bp INTEGER
        CHECK (quality_score_bp IS NULL
            OR quality_score_bp BETWEEN 0 AND 10000),
    placed_sessions INTEGER NOT NULL DEFAULT 0
        CHECK (placed_sessions >= 0),
    unplaced_sessions INTEGER NOT NULL DEFAULT 0
        CHECK (unplaced_sessions >= 0),
    solved_at TIMESTAMPTZ,
    approved_at TIMESTAMPTZ,
    applied_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    CHECK (day_start_minute < day_end_minute)
);
CREATE INDEX schedule_plans_center_status_idx
    ON schedule_plans (center_id, status, created_at DESC)
    WHERE deleted_at IS NULL;

CREATE TABLE schedule_demands (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    plan_id UUID NOT NULL,
    class_label TEXT NOT NULL
        CHECK (char_length(class_label) BETWEEN 1 AND 160),
    subject_label TEXT
        CHECK (subject_label IS NULL
            OR char_length(subject_label) BETWEEN 1 AND 160),
    teacher_label TEXT NOT NULL
        CHECK (char_length(teacher_label) BETWEEN 1 AND 160),
    -- Optional link to a real teacher account;
    -- when set, the declared unavailable slots
    -- of that teacher constrain the solver.
    teacher_id UUID REFERENCES users(id),
    sessions_per_week INTEGER NOT NULL DEFAULT 2
        CHECK (sessions_per_week BETWEEN 1 AND 14),
    duration_minutes INTEGER NOT NULL DEFAULT 90
        CHECK (duration_minutes BETWEEN 15 AND 480),
    group_size INTEGER NOT NULL DEFAULT 20
        CHECK (group_size BETWEEN 1 AND 500),
    preferred_days TEXT
        CHECK (preferred_days IS NULL
            OR char_length(preferred_days) BETWEEN 1 AND 13),
    preferred_start_minute INTEGER
        CHECK (preferred_start_minute IS NULL
            OR preferred_start_minute BETWEEN 0 AND 1439),
    room_type TEXT
        CHECK (room_type IS NULL OR room_type IN (
            'classroom', 'computer_lab', 'lab',
            'music', 'art', 'meeting', 'other')),
    priority INTEGER NOT NULL DEFAULT 3
        CHECK (priority BETWEEN 1 AND 5),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    FOREIGN KEY (plan_id, center_id)
        REFERENCES schedule_plans (id, center_id)
);
CREATE INDEX schedule_demands_plan_idx
    ON schedule_demands (plan_id, created_at)
    WHERE deleted_at IS NULL;
CREATE INDEX schedule_demands_center_idx
    ON schedule_demands (center_id, created_at DESC)
    WHERE deleted_at IS NULL;

CREATE TABLE schedule_placements (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    plan_id UUID NOT NULL,
    demand_id UUID NOT NULL,
    weekday INTEGER NOT NULL
        CHECK (weekday BETWEEN 1 AND 7),
    start_minute INTEGER NOT NULL
        CHECK (start_minute BETWEEN 0 AND 1439),
    end_minute INTEGER NOT NULL
        CHECK (end_minute BETWEEN 1 AND 1440),
    room_id UUID,
    room_label TEXT NOT NULL
        CHECK (char_length(room_label) BETWEEN 1 AND 160),
    room_capacity INTEGER NOT NULL
        CHECK (room_capacity BETWEEN 1 AND 1000),
    cost INTEGER NOT NULL DEFAULT 0
        CHECK (cost >= 0),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    FOREIGN KEY (plan_id, center_id)
        REFERENCES schedule_plans (id, center_id),
    FOREIGN KEY (demand_id, center_id)
        REFERENCES schedule_demands (id, center_id),
    CHECK (start_minute < end_minute)
);
CREATE INDEX schedule_placements_plan_idx
    ON schedule_placements (plan_id, weekday, start_minute)
    WHERE deleted_at IS NULL;

CREATE TABLE schedule_conflicts (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    plan_id UUID NOT NULL,
    demand_id UUID,
    kind TEXT NOT NULL
        CHECK (kind IN (
            'no_room_capacity', 'no_room_type',
            'no_slot_available')),
    missing_sessions INTEGER NOT NULL DEFAULT 1
        CHECK (missing_sessions BETWEEN 1 AND 14),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    FOREIGN KEY (plan_id, center_id)
        REFERENCES schedule_plans (id, center_id),
    FOREIGN KEY (demand_id, center_id)
        REFERENCES schedule_demands (id, center_id)
);
CREATE INDEX schedule_conflicts_plan_idx
    ON schedule_conflicts (plan_id, created_at)
    WHERE deleted_at IS NULL;

INSERT INTO permissions (code, description) VALUES
    ('auto_scheduling:read',
     'Read automatic schedule plans, demands, placements, conflicts and summary'),
    ('auto_scheduling:manage',
     'Create, update, solve, approve, apply, archive and delete schedule plans and their demands')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r
JOIN permissions p ON p.code = 'auto_scheduling:read'
WHERE r.code IN (
    'SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR')
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r
JOIN permissions p ON p.code = 'auto_scheduling:manage'
WHERE r.code IN ('SUPER_ADMIN', 'ACADEMIC_MANAGER')
ON CONFLICT DO NOTHING;
