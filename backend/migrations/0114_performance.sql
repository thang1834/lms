-- Performance and load-testing registry
-- (feature 82): a per-center registry of load
-- test scenarios with performance budgets,
-- recorded run results and a deterministic
-- regression comparison against the scenario
-- baseline run.
--
-- Boundary: this slice is the in-center
-- registry only. It never generates load,
-- never calls an external service and must
-- not be pointed at production: a run row is
-- a result staff or CI recorded after running
-- a load tool elsewhere (local, CI or
-- staging). The verdict (passed/failed) is
-- computed deterministically from the
-- scenario budget, and a run is flagged as a
-- regression when its p95 latency, error rate
-- or throughput worsens past the scenario
-- tolerance versus the baseline run. This
-- complements the observability registry
-- (feature 83) and the process `/metrics`
-- endpoint; it replaces neither.
-- Audit rows carry kinds, verdicts and counts
-- only -- never names or notes.
--
-- Assumptions pending the owner's word: the
-- target kinds, environments, budget defaults,
-- regression tolerance semantics and the
-- roles below.
--
-- RBAC: `performance:read` goes to
-- SUPER_ADMIN, ACADEMIC_MANAGER and
-- CLASS_COORDINATOR; `performance:manage`
-- goes to SUPER_ADMIN and ACADEMIC_MANAGER.
-- Handlers also require a matrix role plus a
-- center scope, so a custom role holding a
-- permission alone reaches nothing.
-- PLATFORM_ADMIN receives neither: the
-- registry is tenant data.
CREATE TABLE load_test_scenarios (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    slug TEXT NOT NULL
        CHECK (char_length(slug) BETWEEN 2 AND 80),
    name TEXT NOT NULL
        CHECK (char_length(name) BETWEEN 1 AND 160),
    description TEXT
        CHECK (description IS NULL
            OR char_length(description) BETWEEN 1 AND 500),
    target_kind TEXT NOT NULL DEFAULT 'api'
        CHECK (target_kind IN (
            'api', 'web', 'mobile', 'desktop', 'system')),
    environment TEXT NOT NULL DEFAULT 'staging'
        CHECK (environment IN ('local', 'ci', 'staging')),
    virtual_users INTEGER NOT NULL DEFAULT 50
        CHECK (virtual_users BETWEEN 1 AND 10000),
    duration_seconds INTEGER NOT NULL DEFAULT 300
        CHECK (duration_seconds BETWEEN 10 AND 86400),
    ramp_up_seconds INTEGER NOT NULL DEFAULT 60
        CHECK (ramp_up_seconds BETWEEN 0 AND 3600),
    p95_budget_ms INTEGER NOT NULL DEFAULT 500
        CHECK (p95_budget_ms BETWEEN 1 AND 600000),
    p99_budget_ms INTEGER
        CHECK (p99_budget_ms IS NULL
            OR p99_budget_ms BETWEEN 1 AND 600000),
    max_error_rate_bp INTEGER NOT NULL DEFAULT 100
        CHECK (max_error_rate_bp BETWEEN 0 AND 10000),
    min_throughput_rps DOUBLE PRECISION
        CHECK (min_throughput_rps IS NULL
            OR min_throughput_rps > 0),
    regression_tolerance_bp INTEGER NOT NULL DEFAULT 1000
        CHECK (regression_tolerance_bp BETWEEN 0 AND 10000),
    enabled BOOLEAN NOT NULL DEFAULT TRUE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    CHECK (ramp_up_seconds <= duration_seconds),
    CHECK (p99_budget_ms IS NULL
        OR p99_budget_ms > p95_budget_ms)
);
CREATE UNIQUE INDEX load_test_scenarios_center_slug_live_idx
    ON load_test_scenarios (center_id, slug)
    WHERE deleted_at IS NULL;
CREATE INDEX load_test_scenarios_center_enabled_idx
    ON load_test_scenarios (center_id, enabled, slug)
    WHERE deleted_at IS NULL;

CREATE TABLE load_test_runs (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    scenario_id UUID NOT NULL,
    source TEXT NOT NULL DEFAULT 'manual'
        CHECK (source IN ('manual', 'ci', 'import')),
    verdict TEXT NOT NULL
        CHECK (verdict IN ('passed', 'failed')),
    is_baseline BOOLEAN NOT NULL DEFAULT FALSE,
    baseline_run_id UUID,
    regression BOOLEAN NOT NULL DEFAULT FALSE,
    requests_total BIGINT NOT NULL
        CHECK (requests_total >= 1),
    errors_total BIGINT NOT NULL DEFAULT 0
        CHECK (errors_total >= 0),
    error_rate_bp INTEGER NOT NULL
        CHECK (error_rate_bp BETWEEN 0 AND 10000),
    throughput_rps DOUBLE PRECISION NOT NULL
        CHECK (throughput_rps >= 0),
    avg_latency_ms DOUBLE PRECISION NOT NULL
        CHECK (avg_latency_ms >= 0),
    p50_latency_ms DOUBLE PRECISION NOT NULL
        CHECK (p50_latency_ms >= 0),
    p95_latency_ms DOUBLE PRECISION NOT NULL
        CHECK (p95_latency_ms >= 0),
    p99_latency_ms DOUBLE PRECISION NOT NULL
        CHECK (p99_latency_ms >= 0),
    max_latency_ms DOUBLE PRECISION NOT NULL
        CHECK (max_latency_ms >= 0),
    duration_seconds INTEGER NOT NULL
        CHECK (duration_seconds BETWEEN 1 AND 86400),
    virtual_users INTEGER NOT NULL
        CHECK (virtual_users BETWEEN 1 AND 10000),
    commit_sha TEXT
        CHECK (commit_sha IS NULL
            OR char_length(commit_sha) BETWEEN 4 AND 64),
    p95_delta_bp INTEGER,
    throughput_delta_bp INTEGER,
    error_rate_delta_bp INTEGER,
    recorded_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    CHECK (errors_total <= requests_total),
    CHECK (p50_latency_ms <= p95_latency_ms),
    CHECK (p95_latency_ms <= p99_latency_ms),
    CHECK (p99_latency_ms <= max_latency_ms),
    FOREIGN KEY (scenario_id, center_id)
        REFERENCES load_test_scenarios (id, center_id),
    FOREIGN KEY (baseline_run_id, center_id)
        REFERENCES load_test_runs (id, center_id)
);
-- One baseline run per scenario: marking a new
-- baseline clears the previous one in the same
-- transaction.
CREATE UNIQUE INDEX load_test_runs_scenario_baseline_idx
    ON load_test_runs (scenario_id)
    WHERE is_baseline;
CREATE INDEX load_test_runs_scenario_recorded_idx
    ON load_test_runs (center_id, scenario_id, recorded_at DESC);
CREATE INDEX load_test_runs_center_verdict_idx
    ON load_test_runs (center_id, verdict, recorded_at DESC);

INSERT INTO permissions (code, description) VALUES
    ('performance:read',
     'Read load test scenarios, performance budgets, recorded runs and summary'),
    ('performance:manage',
     'Manage load test scenarios and budgets, record runs and mark baselines')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r
JOIN permissions p ON p.code = 'performance:read'
WHERE r.code IN (
    'SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR')
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r
JOIN permissions p ON p.code = 'performance:manage'
WHERE r.code IN ('SUPER_ADMIN', 'ACADEMIC_MANAGER')
ON CONFLICT DO NOTHING;
