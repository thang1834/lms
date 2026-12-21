-- Observability registry (feature 83): a
-- per-center registry of metric definitions,
-- manually recorded samples and alert
-- incidents. A breaching sample opens (or
-- dedupes into) one live incident per metric;
-- incidents move open -> acknowledged ->
-- resolved.
--
-- Boundary: this slice is the in-center
-- registry only. It does not replace the
-- process-level Prometheus text endpoint
-- (`GET /metrics`, http/metrics.rs), the
-- `/health` and readiness probes, or the
-- audit log: those stay the platform signals,
-- while this registry records center-level
-- metric definitions, samples staff record
-- through the API and the incidents they
-- raise. No external observability service is
-- called and no alert is sent anywhere;
-- incidents are worked in the dashboard.
-- Audit rows carry kinds, statuses and counts
-- only -- never names or notes.
--
-- Assumptions pending the owner's word: the
-- metric kinds, sample sources, threshold
-- direction semantics, the incident lifecycle
-- and the roles below.
--
-- RBAC: `observability:read` goes to
-- SUPER_ADMIN, ACADEMIC_MANAGER and
-- CLASS_COORDINATOR; `observability:manage`
-- goes to SUPER_ADMIN and ACADEMIC_MANAGER.
-- Handlers also require a matrix role plus a
-- center scope, so a custom role holding a
-- permission alone reaches nothing.
-- PLATFORM_ADMIN receives neither: the
-- registry is tenant data.
CREATE TABLE observability_metrics (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    slug TEXT NOT NULL
        CHECK (char_length(slug) BETWEEN 2 AND 80),
    name TEXT NOT NULL
        CHECK (char_length(name) BETWEEN 1 AND 160),
    description TEXT
        CHECK (description IS NULL
            OR char_length(description) BETWEEN 1 AND 500),
    kind TEXT NOT NULL DEFAULT 'gauge'
        CHECK (kind IN ('gauge', 'counter', 'histogram')),
    unit TEXT
        CHECK (unit IS NULL
            OR char_length(unit) BETWEEN 1 AND 32),
    warn_threshold DOUBLE PRECISION,
    critical_threshold DOUBLE PRECISION,
    direction TEXT NOT NULL DEFAULT 'above'
        CHECK (direction IN ('above', 'below')),
    enabled BOOLEAN NOT NULL DEFAULT TRUE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    CHECK (warn_threshold IS NULL
        OR critical_threshold IS NULL
        OR (direction = 'above'
            AND warn_threshold < critical_threshold)
        OR (direction = 'below'
            AND warn_threshold > critical_threshold))
);
CREATE UNIQUE INDEX observability_metrics_center_slug_live_idx
    ON observability_metrics (center_id, slug)
    WHERE deleted_at IS NULL;
CREATE INDEX observability_metrics_center_enabled_idx
    ON observability_metrics (center_id, enabled, slug)
    WHERE deleted_at IS NULL;

CREATE TABLE observability_samples (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    metric_id UUID NOT NULL,
    value DOUBLE PRECISION NOT NULL,
    source TEXT NOT NULL DEFAULT 'manual'
        CHECK (source IN (
            'manual', 'health', 'metrics_endpoint',
            'import')),
    recorded_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    FOREIGN KEY (metric_id, center_id)
        REFERENCES observability_metrics (id, center_id)
);
CREATE INDEX observability_samples_metric_recorded_idx
    ON observability_samples (center_id, metric_id, recorded_at DESC);
CREATE INDEX observability_samples_center_recorded_idx
    ON observability_samples (center_id, recorded_at DESC);

CREATE TABLE observability_incidents (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    metric_id UUID NOT NULL,
    -- The sample that opened the incident and
    -- the most recent breaching sample.
    first_sample_id UUID NOT NULL,
    last_sample_id UUID NOT NULL,
    severity TEXT NOT NULL
        CHECK (severity IN ('warning', 'critical')),
    status TEXT NOT NULL DEFAULT 'open'
        CHECK (status IN ('open', 'acknowledged', 'resolved')),
    breach_count INTEGER NOT NULL DEFAULT 1
        CHECK (breach_count >= 1),
    first_value DOUBLE PRECISION NOT NULL,
    last_value DOUBLE PRECISION NOT NULL,
    opened_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    last_breached_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    acknowledged_at TIMESTAMPTZ,
    acknowledged_by UUID REFERENCES users(id),
    resolved_at TIMESTAMPTZ,
    resolved_by UUID REFERENCES users(id),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    FOREIGN KEY (metric_id, center_id)
        REFERENCES observability_metrics (id, center_id),
    FOREIGN KEY (first_sample_id, center_id)
        REFERENCES observability_samples (id, center_id),
    FOREIGN KEY (last_sample_id, center_id)
        REFERENCES observability_samples (id, center_id)
);
-- One live (open or acknowledged) incident per
-- metric: repeat breaches dedupe into it.
CREATE UNIQUE INDEX observability_incidents_metric_live_idx
    ON observability_incidents (metric_id)
    WHERE status IN ('open', 'acknowledged');
CREATE INDEX observability_incidents_center_status_idx
    ON observability_incidents (center_id, status, opened_at DESC);
CREATE INDEX observability_incidents_metric_idx
    ON observability_incidents (center_id, metric_id, opened_at DESC);

INSERT INTO permissions (code, description) VALUES
    ('observability:read',
     'Read observability metric definitions, samples, alert incidents and summary'),
    ('observability:manage',
     'Manage observability metric definitions, record samples and work alert incidents')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r
JOIN permissions p ON p.code = 'observability:read'
WHERE r.code IN (
    'SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR')
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r
JOIN permissions p ON p.code = 'observability:manage'
WHERE r.code IN ('SUPER_ADMIN', 'ACADEMIC_MANAGER')
ON CONFLICT DO NOTHING;
