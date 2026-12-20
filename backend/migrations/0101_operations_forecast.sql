-- Operations forecast (phase 9, feature 66): a
-- manager runs a deterministic monthly forecast over
-- data the center already holds (new enrollments,
-- active students, collected tuition revenue,
-- attendance rate) and the run, its history points
-- and its forecast points are kept so later months
-- can be compared with what actually happened
-- (mean absolute percentage error once a forecast
-- month has completed).
--
-- Boundary: this slice computes from existing
-- center rows only. It calls no AI provider and no
-- external service, sends no notification, changes
-- no price, schedule or enrollment, and never
-- writes back into the source tables. A forecast
-- is a planning aid, not a commitment.
--
-- Method: `linear_trend` is ordinary least squares
-- over the completed history months;
-- `moving_average` repeats the mean of the last
-- three observed months. Bounds are the point
-- forecast plus/minus 1.96 residual standard
-- errors, clamped at zero (and at 100 for the
-- attendance rate). History months are completed
-- calendar months in Asia/Ho_Chi_Minh; the first
-- forecast month is the current month.
--
-- Assumptions pending the owner's word: the four
-- metrics, the two methods, history 3-24 months
-- (default 12), horizon 1-12 months (default 6),
-- at least three observed months before a run is
-- allowed, active students counted from enrollment
-- and withdrawal timestamps (a completed enrollment
-- has no completion timestamp, so it still counts
-- until withdrawn), lifecycle `completed` ->
-- `archived` (archived is final and locked for
-- actual refresh, soft-delete only an archived
-- run), and the roles below.
--
-- RBAC: `forecast:read` goes to SUPER_ADMIN,
-- ACADEMIC_MANAGER and CLASS_COORDINATOR;
-- `forecast:manage` (run, refresh actuals,
-- archive, delete) goes to SUPER_ADMIN and
-- ACADEMIC_MANAGER because collected revenue is
-- finance data. Handlers also require a matrix
-- role plus a center scope, so a custom role
-- holding a permission alone reaches nothing.
-- PLATFORM_ADMIN receives neither: forecast data
-- is tenant data.
CREATE TABLE forecast_runs (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    metric TEXT NOT NULL
        CHECK (metric IN (
            'new_enrollments', 'active_students',
            'collected_revenue', 'attendance_rate')),
    method TEXT NOT NULL DEFAULT 'linear_trend'
        CHECK (method IN (
            'linear_trend', 'moving_average')),
    history_months INTEGER NOT NULL
        CHECK (history_months BETWEEN 3 AND 24),
    horizon_months INTEGER NOT NULL
        CHECK (horizon_months BETWEEN 1 AND 12),
    status TEXT NOT NULL DEFAULT 'completed'
        CHECK (status IN ('completed', 'archived')),
    sample_count INTEGER NOT NULL
        CHECK (sample_count BETWEEN 3 AND 24),
    slope NUMERIC(20, 6) NOT NULL,
    intercept NUMERIC(20, 6) NOT NULL,
    r_squared NUMERIC(10, 6)
        CHECK (r_squared IS NULL
            OR r_squared BETWEEN 0 AND 1),
    mape_percent NUMERIC(10, 2)
        CHECK (mape_percent IS NULL
            OR mape_percent >= 0),
    note TEXT
        CHECK (note IS NULL
            OR char_length(note) BETWEEN 1 AND 1000),
    archived_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    CHECK (status <> 'archived'
        OR archived_at IS NOT NULL)
);
CREATE INDEX forecast_runs_center_status_idx
    ON forecast_runs (center_id, status, created_at DESC)
    WHERE deleted_at IS NULL;
CREATE INDEX forecast_runs_center_metric_idx
    ON forecast_runs (center_id, metric, created_at DESC)
    WHERE deleted_at IS NULL;

CREATE TABLE forecast_points (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    run_id UUID NOT NULL,
    kind TEXT NOT NULL
        CHECK (kind IN ('history', 'forecast')),
    period_start DATE NOT NULL,
    sequence INTEGER NOT NULL
        CHECK (sequence BETWEEN 1 AND 36),
    value NUMERIC(20, 2) NOT NULL
        CHECK (value >= 0),
    lower_bound NUMERIC(20, 2)
        CHECK (lower_bound IS NULL
            OR lower_bound >= 0),
    upper_bound NUMERIC(20, 2)
        CHECK (upper_bound IS NULL
            OR upper_bound >= 0),
    actual_value NUMERIC(20, 2)
        CHECK (actual_value IS NULL
            OR actual_value >= 0),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    FOREIGN KEY (run_id, center_id)
        REFERENCES forecast_runs (id, center_id),
    CHECK (kind = 'forecast'
        OR (lower_bound IS NULL
            AND upper_bound IS NULL
            AND actual_value IS NULL)),
    CHECK (lower_bound IS NULL
        OR upper_bound IS NULL
        OR lower_bound <= upper_bound)
);
CREATE UNIQUE INDEX forecast_points_run_period_live_idx
    ON forecast_points (run_id, kind, period_start)
    WHERE deleted_at IS NULL;
CREATE INDEX forecast_points_run_idx
    ON forecast_points (center_id, run_id, kind, period_start)
    WHERE deleted_at IS NULL;

INSERT INTO permissions (code, description) VALUES
    ('forecast:read',
     'View operations forecast runs and summary'),
    ('forecast:manage',
     'Run, refresh, archive and delete operations forecasts')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r
JOIN permissions p ON p.code = 'forecast:read'
WHERE r.code IN (
    'SUPER_ADMIN', 'ACADEMIC_MANAGER',
    'CLASS_COORDINATOR')
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r
JOIN permissions p ON p.code = 'forecast:manage'
WHERE r.code IN ('SUPER_ADMIN', 'ACADEMIC_MANAGER')
ON CONFLICT DO NOTHING;
