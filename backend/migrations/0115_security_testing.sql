-- Security testing and recovery-drill
-- registry (feature 84): a per-center registry
-- of security test campaigns, their findings
-- with severity-based remediation deadlines,
-- and center-level recovery exercises
-- (restore, tabletop, failover, backup
-- verification) with RTO targets and cadence.
--
-- Boundary: this slice is the in-center
-- registry only. It never runs a penetration
-- test, never scans anything, never restores
-- a backup and calls no external service:
-- campaigns, findings and drills are records
-- staff enter after testing or exercising
-- elsewhere (local, CI or staging), never
-- against production. This complements the
-- platform backup/restore registry
-- (migration 0066, PLATFORM_ADMIN, whole
-- database evidence) and the security
-- testing plan in docs; it replaces neither.
-- Audit rows carry kinds, severities,
-- statuses and counts only -- never titles,
-- descriptions or notes, because finding
-- detail is sensitive.
--
-- Assumptions pending the owner's word: the
-- campaign kinds, finding categories, SLA
-- defaults (critical 7, high 30, medium 90,
-- low 180, info 365 days), drill kinds,
-- RTO/cadence defaults (120 minutes,
-- 92 days) and the roles below.
--
-- RBAC: `security_testing:read` and
-- `security_testing:manage` both go to
-- SUPER_ADMIN and ACADEMIC_MANAGER only:
-- finding detail is sensitive, so
-- coordinators do not read this registry.
-- Handlers also require a matrix role plus a
-- center scope, so a custom role holding a
-- permission alone reaches nothing.
-- PLATFORM_ADMIN receives neither: the
-- registry is tenant data.
CREATE TABLE security_test_campaigns (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    slug TEXT NOT NULL
        CHECK (char_length(slug) BETWEEN 2 AND 80),
    name TEXT NOT NULL
        CHECK (char_length(name) BETWEEN 1 AND 160),
    description TEXT
        CHECK (description IS NULL
            OR char_length(description) BETWEEN 1 AND 500),
    kind TEXT NOT NULL DEFAULT 'pentest'
        CHECK (kind IN (
            'pentest', 'vulnerability_scan',
            'asvs_review', 'rbac_idor',
            'dependency_audit', 'code_review')),
    target_kind TEXT NOT NULL DEFAULT 'api'
        CHECK (target_kind IN (
            'api', 'web', 'mobile', 'desktop', 'system')),
    environment TEXT NOT NULL DEFAULT 'staging'
        CHECK (environment IN ('local', 'ci', 'staging')),
    status TEXT NOT NULL DEFAULT 'planned'
        CHECK (status IN (
            'planned', 'in_progress',
            'completed', 'cancelled')),
    critical_sla_days INTEGER NOT NULL DEFAULT 7
        CHECK (critical_sla_days BETWEEN 1 AND 3650),
    high_sla_days INTEGER NOT NULL DEFAULT 30
        CHECK (high_sla_days BETWEEN 1 AND 3650),
    medium_sla_days INTEGER NOT NULL DEFAULT 90
        CHECK (medium_sla_days BETWEEN 1 AND 3650),
    low_sla_days INTEGER NOT NULL DEFAULT 180
        CHECK (low_sla_days BETWEEN 1 AND 3650),
    planned_at TIMESTAMPTZ,
    started_at TIMESTAMPTZ,
    completed_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    CHECK (critical_sla_days <= high_sla_days),
    CHECK (high_sla_days <= medium_sla_days),
    CHECK (medium_sla_days <= low_sla_days)
);
CREATE UNIQUE INDEX security_campaigns_center_slug_live_idx
    ON security_test_campaigns (center_id, slug)
    WHERE deleted_at IS NULL;
CREATE INDEX security_campaigns_center_status_idx
    ON security_test_campaigns (center_id, status, slug)
    WHERE deleted_at IS NULL;

CREATE TABLE security_findings (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    campaign_id UUID NOT NULL,
    title TEXT NOT NULL
        CHECK (char_length(title) BETWEEN 1 AND 200),
    description TEXT
        CHECK (description IS NULL
            OR char_length(description) BETWEEN 1 AND 1000),
    category TEXT NOT NULL DEFAULT 'other'
        CHECK (category IN (
            'authentication', 'authorization', 'idor',
            'injection', 'xss', 'csrf', 'secrets',
            'dependency', 'configuration', 'crypto',
            'other')),
    severity TEXT NOT NULL DEFAULT 'medium'
        CHECK (severity IN (
            'critical', 'high', 'medium', 'low', 'info')),
    status TEXT NOT NULL DEFAULT 'open'
        CHECK (status IN (
            'open', 'in_remediation', 'resolved',
            'accepted_risk', 'false_positive')),
    sla_days INTEGER NOT NULL
        CHECK (sla_days BETWEEN 1 AND 3650),
    discovered_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    due_at TIMESTAMPTZ NOT NULL,
    resolved_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    FOREIGN KEY (campaign_id, center_id)
        REFERENCES security_test_campaigns (id, center_id)
);
CREATE INDEX security_findings_campaign_idx
    ON security_findings (center_id, campaign_id, due_at);
CREATE INDEX security_findings_center_status_idx
    ON security_findings (center_id, status, severity, due_at);

CREATE TABLE recovery_drills (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    slug TEXT NOT NULL
        CHECK (char_length(slug) BETWEEN 2 AND 80),
    name TEXT NOT NULL
        CHECK (char_length(name) BETWEEN 1 AND 160),
    description TEXT
        CHECK (description IS NULL
            OR char_length(description) BETWEEN 1 AND 500),
    kind TEXT NOT NULL DEFAULT 'restore'
        CHECK (kind IN (
            'restore', 'tabletop', 'failover',
            'backup_verify')),
    environment TEXT NOT NULL DEFAULT 'staging'
        CHECK (environment IN ('local', 'ci', 'staging')),
    status TEXT NOT NULL DEFAULT 'planned'
        CHECK (status IN (
            'planned', 'completed', 'failed', 'cancelled')),
    rto_target_minutes INTEGER NOT NULL DEFAULT 120
        CHECK (rto_target_minutes BETWEEN 1 AND 10080),
    cadence_days INTEGER NOT NULL DEFAULT 92
        CHECK (cadence_days BETWEEN 1 AND 3650),
    planned_at TIMESTAMPTZ,
    completed_at TIMESTAMPTZ,
    actual_minutes INTEGER
        CHECK (actual_minutes IS NULL
            OR actual_minutes BETWEEN 1 AND 10080),
    outcome TEXT
        CHECK (outcome IS NULL
            OR outcome IN ('passed', 'failed')),
    next_due_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    CHECK ((status IN ('completed', 'failed'))
        = (completed_at IS NOT NULL)),
    CHECK ((status = 'completed') = (outcome = 'passed')
        OR status NOT IN ('completed', 'failed'))
);
CREATE UNIQUE INDEX recovery_drills_center_slug_live_idx
    ON recovery_drills (center_id, slug)
    WHERE deleted_at IS NULL;
CREATE INDEX recovery_drills_center_status_idx
    ON recovery_drills (center_id, status, planned_at)
    WHERE deleted_at IS NULL;

INSERT INTO permissions (code, description) VALUES
    ('security_testing:read',
     'Read security test campaigns, findings, recovery drills and summary'),
    ('security_testing:manage',
     'Manage security test campaigns, findings and recovery drills')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r
JOIN permissions p ON p.code IN (
    'security_testing:read', 'security_testing:manage')
WHERE r.code IN ('SUPER_ADMIN', 'ACADEMIC_MANAGER')
ON CONFLICT DO NOTHING;
