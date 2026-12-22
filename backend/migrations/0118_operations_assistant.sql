-- Operations assistant suggestion ledger
-- (feature 51): per-center deterministic
-- rules over data the center already holds,
-- the suggestions those rules (or staff, by
-- hand) raise, and the generation runs that
-- evaluated the rules.
--
-- Boundary: this slice is the proposal and
-- approval layer only. It calls no external
-- AI provider, sends no message and applies
-- no business change by itself: a suggestion
-- moves pending -> approved -> applied (or
-- pending/approved -> rejected with a
-- reason), and "applied" is only the
-- approver's record that the change was made
-- by hand in the owning module. The
-- operations forecast (feature 66) projects
-- future numbers and proposes nothing; the
-- automatic scheduler (64) and teacher
-- matching (65) solve placement and ranking
-- inside their own registries; observability
-- (83) watches technical metrics; internal
-- tasks (54) own the work items and their
-- SLA; the AI tutor (62) answers learners
-- from curriculum excerpts. This ledger
-- reads counts from classes, enrollments,
-- sessions, internal tasks, CRM leads and
-- tuition invoices and writes nothing back
-- into those tables.
--
-- A rule-generated suggestion carries a
-- fingerprint (rule + subject) that is
-- unique while the suggestion is pending or
-- approved, so re-running the assistant
-- never duplicates an open proposal; once it
-- is rejected or applied the same finding
-- may be raised again by a later run. Audit
-- rows carry kinds, statuses, priorities
-- and counts only -- never titles, details,
-- class names, rejection reasons or notes.
--
-- Assumptions pending the owner's word: the
-- six rule kinds and their parameters, the
-- pending/approved/rejected/applied
-- lifecycle, rejection from pending or
-- approved, no four-eyes rule between
-- proposer and approver, the 200-finding cap
-- per rule and run, and the roles below.
--
-- RBAC: `operations_assistant:read` goes to
-- SUPER_ADMIN, ACADEMIC_MANAGER and
-- CLASS_COORDINATOR;
-- `operations_assistant:manage` goes to the
-- same three so coordinators can propose
-- suggestions by hand, while the service
-- narrows rule management, generation runs
-- and approve/reject/apply decisions to
-- SUPER_ADMIN and ACADEMIC_MANAGER. Handlers
-- also require a matrix role plus a center
-- scope, so a custom role holding a
-- permission alone reaches nothing.
-- PLATFORM_ADMIN receives neither: the
-- ledger is tenant data.
CREATE TABLE operations_assistant_rules (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    code TEXT NOT NULL
        CHECK (code ~ '^[a-z0-9][a-z0-9_-]{1,79}$'),
    display_name TEXT NOT NULL
        CHECK (char_length(display_name) BETWEEN 2 AND 160),
    rule_kind TEXT NOT NULL
        CHECK (rule_kind IN (
            'class_underfilled', 'class_nearly_full',
            'sessions_without_teacher',
            'overdue_internal_tasks', 'stale_crm_leads',
            'overdue_tuition_invoices'
        )),
    is_enabled BOOLEAN NOT NULL DEFAULT true,
    -- Fill-rate threshold for the two class
    -- kinds; count and window thresholds for
    -- the center-level kinds. The service
    -- stores only the parameters a kind uses
    -- and leaves the rest NULL.
    threshold_percent INTEGER
        CHECK (threshold_percent IS NULL
            OR threshold_percent BETWEEN 1 AND 100),
    threshold_count INTEGER
        CHECK (threshold_count IS NULL
            OR threshold_count BETWEEN 1 AND 100000),
    window_days INTEGER
        CHECK (window_days IS NULL
            OR window_days BETWEEN 1 AND 365),
    -- Priority stamped on suggestions this
    -- rule raises.
    priority TEXT NOT NULL DEFAULT 'normal'
        CHECK (priority IN ('urgent', 'high', 'normal', 'low')),
    description TEXT
        CHECK (description IS NULL
            OR char_length(description) BETWEEN 1 AND 500),
    last_run_at TIMESTAMPTZ,
    last_suggestions_created INTEGER
        CHECK (last_suggestions_created IS NULL
            OR last_suggestions_created >= 0),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    CHECK ((last_run_at IS NULL)
        = (last_suggestions_created IS NULL)),
    CHECK (rule_kind NOT IN (
            'class_underfilled', 'class_nearly_full')
        OR threshold_percent IS NOT NULL)
);
CREATE UNIQUE INDEX operations_rules_center_code_live_idx
    ON operations_assistant_rules (center_id, code)
    WHERE deleted_at IS NULL;
CREATE INDEX operations_rules_center_kind_idx
    ON operations_assistant_rules
        (center_id, rule_kind, is_enabled)
    WHERE deleted_at IS NULL;

-- One suggestion in the ledger, raised by a
-- rule run or proposed by hand. The subject
-- is a class for the two fill-rate kinds and
-- the center itself for the count kinds;
-- manual suggestions carry no subject.
-- Decided and applied stamps are bound to
-- the lifecycle by the checks below, so a
-- rejected suggestion always has a reason
-- and an applied one always names who
-- recorded it.
CREATE TABLE operations_assistant_suggestions (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    rule_id UUID,
    source TEXT NOT NULL
        CHECK (source IN ('rule', 'manual')),
    kind TEXT NOT NULL
        CHECK (kind IN (
            'class_underfilled', 'class_nearly_full',
            'sessions_without_teacher',
            'overdue_internal_tasks', 'stale_crm_leads',
            'overdue_tuition_invoices', 'other'
        )),
    title TEXT NOT NULL
        CHECK (char_length(title) BETWEEN 2 AND 200),
    detail TEXT
        CHECK (detail IS NULL
            OR char_length(detail) BETWEEN 1 AND 2000),
    priority TEXT NOT NULL DEFAULT 'normal'
        CHECK (priority IN ('urgent', 'high', 'normal', 'low')),
    status TEXT NOT NULL DEFAULT 'pending'
        CHECK (status IN (
            'pending', 'approved', 'rejected', 'applied')),
    subject_kind TEXT NOT NULL DEFAULT 'other'
        CHECK (subject_kind IN ('class', 'center', 'other')),
    subject_id UUID,
    subject_label TEXT
        CHECK (subject_label IS NULL
            OR char_length(subject_label) BETWEEN 1 AND 200),
    -- The measured value and the threshold it
    -- crossed, snapshotted at generation time
    -- so the approver sees the evidence even
    -- after the source data moves.
    observed_value BIGINT
        CHECK (observed_value IS NULL OR observed_value >= 0),
    threshold_value BIGINT
        CHECK (threshold_value IS NULL OR threshold_value >= 0),
    metric_unit TEXT
        CHECK (metric_unit IS NULL
            OR metric_unit IN ('percent', 'count')),
    fingerprint TEXT
        CHECK (fingerprint IS NULL
            OR char_length(fingerprint) BETWEEN 1 AND 200),
    decided_by UUID REFERENCES users(id),
    decided_at TIMESTAMPTZ,
    rejection_reason TEXT
        CHECK (rejection_reason IS NULL
            OR char_length(rejection_reason) BETWEEN 1 AND 1000),
    applied_by UUID REFERENCES users(id),
    applied_at TIMESTAMPTZ,
    applied_note TEXT
        CHECK (applied_note IS NULL
            OR char_length(applied_note) BETWEEN 1 AND 1000),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    CHECK ((source = 'rule') = (rule_id IS NOT NULL)),
    CHECK ((source = 'rule') = (fingerprint IS NOT NULL)),
    CHECK ((status = 'pending') = (decided_at IS NULL)),
    CHECK ((status = 'pending') = (decided_by IS NULL)),
    CHECK ((status = 'rejected')
        = (rejection_reason IS NOT NULL)),
    CHECK ((status = 'applied') = (applied_at IS NOT NULL)),
    CHECK ((status = 'applied') = (applied_by IS NOT NULL)),
    CHECK ((observed_value IS NULL)
        = (threshold_value IS NULL)),
    CHECK ((observed_value IS NULL) = (metric_unit IS NULL)),
    FOREIGN KEY (rule_id, center_id)
        REFERENCES operations_assistant_rules (id, center_id)
);
-- One open proposal per rule finding: while
-- a suggestion is pending or approved, a
-- re-run skips the same fingerprint instead
-- of duplicating it.
CREATE UNIQUE INDEX operations_suggestions_open_fingerprint_idx
    ON operations_assistant_suggestions (center_id, fingerprint)
    WHERE deleted_at IS NULL
      AND fingerprint IS NOT NULL
      AND status IN ('pending', 'approved');
CREATE INDEX operations_suggestions_center_status_idx
    ON operations_assistant_suggestions
        (center_id, status, priority, created_at DESC)
    WHERE deleted_at IS NULL;
CREATE INDEX operations_suggestions_rule_idx
    ON operations_assistant_suggestions
        (center_id, rule_id, status)
    WHERE deleted_at IS NULL;

-- One generation run: either every enabled
-- rule of the center (rule_id NULL) or one
-- named rule. Counts only; the suggestions
-- themselves are the findings.
CREATE TABLE operations_assistant_runs (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    rule_id UUID,
    rules_evaluated INTEGER NOT NULL DEFAULT 0
        CHECK (rules_evaluated >= 0),
    findings_total INTEGER NOT NULL DEFAULT 0
        CHECK (findings_total >= 0),
    suggestions_created INTEGER NOT NULL DEFAULT 0
        CHECK (suggestions_created >= 0),
    suggestions_skipped INTEGER NOT NULL DEFAULT 0
        CHECK (suggestions_skipped >= 0),
    evaluated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    CHECK (suggestions_created + suggestions_skipped
        = findings_total),
    FOREIGN KEY (rule_id, center_id)
        REFERENCES operations_assistant_rules (id, center_id)
);
CREATE INDEX operations_runs_center_evaluated_idx
    ON operations_assistant_runs
        (center_id, evaluated_at DESC)
    WHERE deleted_at IS NULL;

INSERT INTO permissions (code, description) VALUES
    ('operations_assistant:read',
     'Read operations assistant rules, suggestions, runs and summary'),
    ('operations_assistant:manage',
     'Propose operations assistant suggestions; managers also manage rules, run generation and approve, reject or record applied suggestions')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r
JOIN permissions p ON p.code = 'operations_assistant:read'
WHERE r.code IN (
    'SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR')
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r
JOIN permissions p ON p.code = 'operations_assistant:manage'
WHERE r.code IN (
    'SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR')
ON CONFLICT DO NOTHING;
