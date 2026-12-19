-- Internal tasks & SLA (phase 5, feature 54): staff work
-- items of one center with an assignee, a priority and an
-- SLA deadline. Coordinators create and assign tasks;
-- the assignee moves their own task through
-- open/in_progress/blocked/done (cancelled is a manager
-- decision). The summary endpoint counts open work,
-- overdue work and work finished after its deadline, so
-- SLA compliance is a number, not an impression.
--
-- Boundary, stated plainly: this slice stores and reports
-- tasks only. It sends no reminder or escalation through
-- Zalo/SMS/email/push (the phase-9 notification channel
-- owns delivery once the owner picks providers), and it
-- does not auto-create tasks from other modules (care
-- queue, incidents, churn radar keep their own queues).
--
-- SLA hours by priority when no explicit due time is
-- given (urgent 4, high 24, normal 72, low 168) are
-- handler constants, an assumption pending the owner's
-- word, because no per-center operations configuration
-- table exists yet.
--
-- RBAC: `internal-tasks:manage` (create, edit, cancel)
-- goes to SUPER_ADMIN, ACADEMIC_MANAGER and
-- CLASS_COORDINATOR; `internal-tasks:read` additionally
-- goes to TEACHER and TA, whom the handler scopes to
-- tasks assigned to or created by themselves. Students,
-- parents and PLATFORM_ADMIN receive nothing: these are
-- internal staff work items of the tenant.
CREATE TABLE internal_tasks (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    title TEXT NOT NULL
        CHECK (char_length(title) BETWEEN 1 AND 200),
    description TEXT
        CHECK (description IS NULL
            OR char_length(description) BETWEEN 1 AND 4000),
    category TEXT NOT NULL DEFAULT 'operations'
        CHECK (category IN (
            'operations', 'academic', 'admissions', 'finance',
            'facility', 'technical', 'other')),
    priority TEXT NOT NULL DEFAULT 'normal'
        CHECK (priority IN ('urgent', 'high', 'normal', 'low')),
    status TEXT NOT NULL DEFAULT 'open'
        CHECK (status IN (
            'open', 'in_progress', 'blocked', 'done', 'cancelled')),
    -- Assignee is a staff account of the same center; the
    -- service checks that (users has no (id, center_id)
    -- unique key because platform accounts carry no center).
    assignee_user_id UUID NOT NULL REFERENCES users(id),
    -- SLA deadline; always set (explicit, or derived from
    -- the priority at creation time).
    due_at TIMESTAMPTZ NOT NULL,
    completed_at TIMESTAMPTZ,
    completed_by UUID REFERENCES users(id),
    completion_note TEXT
        CHECK (completion_note IS NULL
            OR char_length(completion_note) BETWEEN 1 AND 2000),
    CHECK ((status = 'done') = (completed_at IS NOT NULL)),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id)
);
-- Board list: open work of the center by deadline.
CREATE INDEX internal_tasks_center_status_due_live_idx
    ON internal_tasks (center_id, status, due_at)
    WHERE deleted_at IS NULL;
-- "My tasks" scope for TEACHER/TA assignees.
CREATE INDEX internal_tasks_center_assignee_live_idx
    ON internal_tasks (center_id, assignee_user_id, status)
    WHERE deleted_at IS NULL;

INSERT INTO permissions (code, description) VALUES
    ('internal-tasks:read',
     'View internal staff tasks and the SLA summary'),
    ('internal-tasks:manage',
     'Create, edit and cancel internal staff tasks')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN ('SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR')
    AND p.code IN ('internal-tasks:read', 'internal-tasks:manage')
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN ('TEACHER', 'TA')
    AND p.code = 'internal-tasks:read'
ON CONFLICT DO NOTHING;
