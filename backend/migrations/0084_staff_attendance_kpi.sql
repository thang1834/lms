-- Staff attendance and KPI (phase 8, feature 55, issue
-- #34): the part of "cham cong & KPI nhan su" that did
-- not exist yet. Teaching-session timesheets already live
-- in teacher_attendance (migration 0019) and the payroll
-- KPI bonus in payroll_lines (migration 0051); this slice
-- adds office-shift attendance for every staff role and
-- monthly KPI targets with manager evaluation, and the
-- monthly summary reuses the teaching/payroll rows
-- instead of duplicating them.
--
-- Boundary, stated plainly: backend only, no web UI in
-- this slice. No shift schedule table exists yet, so a
-- work record carries no late/early judgement -- only
-- check-in/check-out stamps and worked minutes; lateness
-- stays measured where a schedule exists (teaching
-- sessions). KPI achievement does not feed payroll: the
-- payroll bonus keeps its rating rule until the owner
-- settles how evaluated targets convert to money. No
-- biometric/GPS proof of presence is collected.
--
-- Assumptions pending the owner's word: one work record
-- per staff member per work date (Asia/Ho_Chi_Minh),
-- self check-in/out stamped by the server clock, a
-- manager recording or correcting for someone else must
-- give a reason, the closed metric/unit lists below,
-- target/actual as scaled integers (percent in basis
-- points, score in hundredths), one live target per
-- staff/month/metric, achievement capped at 150%, and
-- the role grants below.
--
-- RBAC: `staff-attendance:record` (own check-in/out and
-- own records) and `staff-kpi:read` (own targets and
-- own summary row) go to the six staff roles;
-- `staff-attendance:manage` (record/correct for others,
-- read the whole center) adds CLASS_COORDINATOR next to
-- SUPER_ADMIN/ACADEMIC_MANAGER, like the teaching
-- timesheet; `staff-kpi:manage` (create targets, record
-- actuals, evaluate) is SUPER_ADMIN/ACADEMIC_MANAGER
-- only. STUDENT/PARENT/PLATFORM_ADMIN receive none
-- (tenant staff data). Handlers also require a matrix
-- role plus a center scope, so a custom role holding a
-- permission alone reaches nothing.
CREATE TABLE staff_work_records (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    staff_user_id UUID NOT NULL REFERENCES users(id),
    -- Work date in Asia/Ho_Chi_Minh, derived by the
    -- server at self check-in or given by a manager.
    work_date DATE NOT NULL,
    check_in_at TIMESTAMPTZ NOT NULL,
    check_out_at TIMESTAMPTZ,
    -- Who created the row: the staff member themselves
    -- or a manager recording on their behalf (then note
    -- carries the mandatory reason).
    source TEXT NOT NULL CHECK (source IN ('self', 'manager')),
    note TEXT
        CHECK (note IS NULL OR char_length(note) BETWEEN 1 AND 500),
    recorded_by UUID REFERENCES users(id),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    CHECK (check_out_at IS NULL OR check_out_at >= check_in_at),
    UNIQUE (id, center_id)
);
-- One live record per staff member per work date: a
-- second check-in the same day is a conflict, and a
-- manager corrects the existing row instead.
CREATE UNIQUE INDEX staff_work_records_day_live_idx
    ON staff_work_records (center_id, staff_user_id, work_date)
    WHERE deleted_at IS NULL;
CREATE INDEX staff_work_records_center_date_idx
    ON staff_work_records (center_id, work_date DESC)
    WHERE deleted_at IS NULL;

CREATE TABLE staff_kpi_targets (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    staff_user_id UUID NOT NULL REFERENCES users(id),
    period_year INTEGER NOT NULL CHECK (period_year BETWEEN 2000 AND 2100),
    period_month INTEGER NOT NULL CHECK (period_month BETWEEN 1 AND 12),
    -- Closed metric catalog; `other` carries its meaning
    -- in title.
    metric_code TEXT NOT NULL
        CHECK (metric_code IN (
            'attendance_days', 'teaching_sessions',
            'student_care', 'enrollment', 'revenue_vnd',
            'task_completion', 'quality_score', 'other')),
    title TEXT NOT NULL
        CHECK (char_length(title) BETWEEN 1 AND 200),
    -- Scaled integers only, never floats: percent in
    -- basis points (10000 = 100%), score in hundredths
    -- (450 = 4.50), vnd in whole dong, count as-is.
    unit TEXT NOT NULL
        CHECK (unit IN ('count', 'percent_bp', 'vnd', 'score_x100')),
    target_value BIGINT NOT NULL CHECK (target_value > 0),
    actual_value BIGINT CHECK (actual_value IS NULL OR actual_value >= 0),
    -- Share of the monthly evaluation, basis points.
    weight_bp INTEGER NOT NULL DEFAULT 10000
        CHECK (weight_bp BETWEEN 1 AND 10000),
    status TEXT NOT NULL DEFAULT 'open'
        CHECK (status IN ('open', 'evaluated', 'cancelled')),
    evaluated_by UUID REFERENCES users(id),
    evaluated_at TIMESTAMPTZ,
    note TEXT
        CHECK (note IS NULL OR char_length(note) BETWEEN 1 AND 1000),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    -- Evaluation records who and when, and needs an
    -- actual value to evaluate against.
    CHECK ((status = 'evaluated')
        = (evaluated_by IS NOT NULL AND evaluated_at IS NOT NULL)),
    CHECK (status <> 'evaluated' OR actual_value IS NOT NULL),
    UNIQUE (id, center_id)
);
-- One live target per staff member, month and metric.
CREATE UNIQUE INDEX staff_kpi_targets_month_metric_live_idx
    ON staff_kpi_targets
        (center_id, staff_user_id, period_year, period_month, metric_code)
    WHERE deleted_at IS NULL;
CREATE INDEX staff_kpi_targets_center_period_idx
    ON staff_kpi_targets (center_id, period_year, period_month, status)
    WHERE deleted_at IS NULL;

INSERT INTO permissions (code, description) VALUES
    ('staff-attendance:record',
     'Check in and out of own office shift and view own work records'),
    ('staff-attendance:manage',
     'Record or correct staff work records and view the whole center'),
    ('staff-kpi:read',
     'View own monthly KPI targets and own KPI summary row'),
    ('staff-kpi:manage',
     'Create staff KPI targets, record actuals and evaluate them')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN (
        'SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR',
        'TEACHER', 'TA', 'EXAMINER')
    AND p.code IN ('staff-attendance:record', 'staff-kpi:read')
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN (
        'SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR')
    AND p.code = 'staff-attendance:manage'
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN ('SUPER_ADMIN', 'ACADEMIC_MANAGER')
    AND p.code = 'staff-kpi:manage'
ON CONFLICT DO NOTHING;
