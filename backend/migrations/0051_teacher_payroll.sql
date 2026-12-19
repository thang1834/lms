-- Teacher salary grades and monthly payroll (phase 8,
-- issue #12, FR-PAYROLL-01/02): managers configure salary
-- grades (base hourly rate, evening/weekend multiplier,
-- KPI bonus rate, late penalty per minute), assign one
-- grade to each teacher/TA, and generate one payroll run
-- per center and month from the teacher_attendance
-- timesheet. Every payslip line snapshots the grade terms
-- it was computed with and every session line points back
-- at its source attendance row and session, so a payslip
-- stays traceable and later grade edits never rewrite a
-- generated run. The run moves draft -> approved -> paid;
-- approval and payment are four-eyes (never the person
-- who generated the run, RBAC matrix 3.7), an approved or
-- paid run is immutable, and only a draft can be
-- soft-deleted (then regenerated).
--
-- Money is integer VND everywhere; rates that are ratios
-- are integer basis points (10000 = 1.0x / 100%) so no
-- float ever touches pay. Explicit assumptions waiting
-- for the owner's decision (documented in the handler
-- and CHANGELOG): a session counts as overtime when it
-- starts at or after 18:00 Asia/Ho_Chi_Minh or on a
-- Saturday/Sunday and all its paid minutes take the
-- multiplier; paid minutes are the checked-out actual
-- duration (a check-in without check-out is excluded and
-- reported, never guessed); the late penalty is
-- late_minutes times the grade's per-minute penalty,
-- capped at the session amount; the KPI bonus is the
-- grade's kpi_bonus_rate_bp share of the base amount
-- when the month's average session feedback is at least
-- 4.5 stars. The printable payslip is rendered HTML
-- (print / save-as-PDF); binary PDF is FR-PDF-01 and is
-- not part of this slice, and no email is sent yet.
--
-- Same tenant rules as the earlier slices (ADR-0011):
-- center_id on every row, composite foreign keys stop
-- cross-tenant grade/run/line/session references, and
-- the six ADR-0005 audit fields plus soft delete are
-- present. Staff references are plain user ids validated
-- in the service (active TEACHER/TA of the center), like
-- teacher_attendance: users have no (id, center_id)
-- unique key because platform accounts have a null
-- center.
--
-- RBAC matrix section 3.7 (`salary-grades:read`,
-- `salary-grades:create/update`, `payrolls:generate/read`,
-- `payrolls:approve/pay`) stored as eight permissions:
-- `salary-grades:read` for SUPER_ADMIN/ACADEMIC_MANAGER
-- (whole center) and TEACHER/TA (only their own grade,
-- narrowed in the handler), `salary-grades:create`,
-- `salary-grades:update` (including assigning a grade to
-- a teacher) and `salary-grades:delete` for
-- SUPER_ADMIN/ACADEMIC_MANAGER, `payrolls:generate`
-- (generate, adjust a draft allowance, delete a draft)
-- for SUPER_ADMIN/ACADEMIC_MANAGER, `payrolls:read` for
-- SUPER_ADMIN/ACADEMIC_MANAGER (whole center) and
-- TEACHER/TA (only their own payslip once the run is
-- approved or paid), `payrolls:approve` and
-- `payrolls:pay` for SUPER_ADMIN/ACADEMIC_MANAGER with
-- the four-eyes rule in the handler. The TA rows stay
-- conditional in the matrix (open question in section
-- 7): TA receives the own-grade / own-payslip reads only,
-- the same settled scope as timesheets. CLASS_COORDINATOR,
-- EXAMINER, STUDENT, PARENT and PLATFORM_ADMIN receive
-- none of these.
CREATE TABLE salary_grades (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    code TEXT NOT NULL
        CHECK (code ~ '^[A-Z0-9][A-Z0-9_-]{2,49}$'),
    name TEXT NOT NULL
        CHECK (char_length(name) BETWEEN 2 AND 160),
    -- Integer VND per teaching hour.
    base_hourly_rate_vnd BIGINT NOT NULL
        CHECK (base_hourly_rate_vnd BETWEEN 1 AND 100000000),
    -- Evening/weekend multiplier in basis points:
    -- 10000 = 1.0x, 15000 = 1.5x.
    overtime_multiplier_bp INTEGER NOT NULL DEFAULT 10000
        CHECK (overtime_multiplier_bp BETWEEN 10000 AND 30000),
    -- KPI bonus as a share of the base amount, in basis
    -- points: 500 = 5%.
    kpi_bonus_rate_bp INTEGER NOT NULL DEFAULT 0
        CHECK (kpi_bonus_rate_bp BETWEEN 0 AND 10000),
    -- Integer VND deducted per late minute.
    late_penalty_per_minute_vnd BIGINT NOT NULL DEFAULT 0
        CHECK (late_penalty_per_minute_vnd BETWEEN 0 AND 10000000),
    is_active BOOLEAN NOT NULL DEFAULT true,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id)
);
CREATE UNIQUE INDEX salary_grades_center_code_live_idx
    ON salary_grades (center_id, code) WHERE deleted_at IS NULL;
CREATE INDEX salary_grades_center_active_idx
    ON salary_grades (center_id, is_active, created_at DESC)
    WHERE deleted_at IS NULL;

-- One live grade assignment per staff member of a center;
-- reassigning updates the row, history lives in the audit
-- log and in the grade snapshot on each payroll line.
CREATE TABLE teacher_salary_grades (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    staff_user_id UUID NOT NULL REFERENCES users(id),
    salary_grade_id UUID NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    FOREIGN KEY (salary_grade_id, center_id)
        REFERENCES salary_grades (id, center_id)
);
CREATE UNIQUE INDEX teacher_salary_grades_center_staff_live_idx
    ON teacher_salary_grades (center_id, staff_user_id)
    WHERE deleted_at IS NULL;
CREATE INDEX teacher_salary_grades_grade_idx
    ON teacher_salary_grades (center_id, salary_grade_id)
    WHERE deleted_at IS NULL;

CREATE TABLE payroll_runs (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    period_year INTEGER NOT NULL CHECK (period_year BETWEEN 2000 AND 2100),
    period_month INTEGER NOT NULL CHECK (period_month BETWEEN 1 AND 12),
    status TEXT NOT NULL DEFAULT 'draft'
        CHECK (status IN ('draft', 'approved', 'paid')),
    generated_by UUID NOT NULL REFERENCES users(id),
    generated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    approved_by UUID REFERENCES users(id),
    approved_at TIMESTAMPTZ,
    paid_by UUID REFERENCES users(id),
    paid_at TIMESTAMPTZ,
    teacher_count INTEGER NOT NULL DEFAULT 0 CHECK (teacher_count >= 0),
    session_count INTEGER NOT NULL DEFAULT 0 CHECK (session_count >= 0),
    total_base_vnd BIGINT NOT NULL DEFAULT 0 CHECK (total_base_vnd >= 0),
    total_kpi_bonus_vnd BIGINT NOT NULL DEFAULT 0
        CHECK (total_kpi_bonus_vnd >= 0),
    total_late_penalty_vnd BIGINT NOT NULL DEFAULT 0
        CHECK (total_late_penalty_vnd >= 0),
    total_allowance_vnd BIGINT NOT NULL DEFAULT 0
        CHECK (total_allowance_vnd >= 0),
    total_net_vnd BIGINT NOT NULL DEFAULT 0 CHECK (total_net_vnd >= 0),
    -- Staff/sessions the generation had to leave out, as
    -- [{staffUserId, staffName, reason, sessionCount}]
    -- with reason missing_salary_grade or
    -- incomplete_check_out, so the reviewer sees exactly
    -- who is not on the run and why.
    skipped_staff JSONB NOT NULL DEFAULT '[]',
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    -- Status shape: approval and payment record who and
    -- when, and never the person who generated the run
    -- (four-eyes, RBAC matrix 3.7).
    CHECK ((status IN ('approved', 'paid'))
        = (approved_by IS NOT NULL AND approved_at IS NOT NULL)),
    CHECK ((status = 'paid')
        = (paid_by IS NOT NULL AND paid_at IS NOT NULL)),
    CHECK (approved_by IS NULL OR approved_by <> generated_by),
    CHECK (paid_by IS NULL OR paid_by <> generated_by),
    UNIQUE (id, center_id)
);
CREATE UNIQUE INDEX payroll_runs_center_period_live_idx
    ON payroll_runs (center_id, period_year, period_month)
    WHERE deleted_at IS NULL;
CREATE INDEX payroll_runs_center_status_idx
    ON payroll_runs (center_id, status, period_year DESC, period_month DESC)
    WHERE deleted_at IS NULL;

-- One payslip line per staff member on a run, with the
-- grade terms snapshotted at generation time.
CREATE TABLE payroll_lines (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    run_id UUID NOT NULL,
    staff_user_id UUID NOT NULL REFERENCES users(id),
    staff_name TEXT NOT NULL
        CHECK (char_length(staff_name) BETWEEN 1 AND 200),
    salary_grade_id UUID,
    grade_code TEXT NOT NULL
        CHECK (grade_code ~ '^[A-Z0-9][A-Z0-9_-]{2,49}$'),
    grade_name TEXT NOT NULL
        CHECK (char_length(grade_name) BETWEEN 2 AND 160),
    base_hourly_rate_vnd BIGINT NOT NULL CHECK (base_hourly_rate_vnd > 0),
    overtime_multiplier_bp INTEGER NOT NULL
        CHECK (overtime_multiplier_bp BETWEEN 10000 AND 30000),
    kpi_bonus_rate_bp INTEGER NOT NULL
        CHECK (kpi_bonus_rate_bp BETWEEN 0 AND 10000),
    late_penalty_per_minute_vnd BIGINT NOT NULL
        CHECK (late_penalty_per_minute_vnd >= 0),
    session_count INTEGER NOT NULL DEFAULT 0 CHECK (session_count >= 0),
    total_minutes INTEGER NOT NULL DEFAULT 0 CHECK (total_minutes >= 0),
    overtime_minutes INTEGER NOT NULL DEFAULT 0
        CHECK (overtime_minutes >= 0 AND overtime_minutes <= total_minutes),
    late_minutes INTEGER NOT NULL DEFAULT 0 CHECK (late_minutes >= 0),
    -- Average session feedback in hundredths of a star
    -- (450 = 4.50); null when nobody rated the month.
    feedback_average_x100 INTEGER
        CHECK (feedback_average_x100 IS NULL
            OR feedback_average_x100 BETWEEN 100 AND 500),
    feedback_count INTEGER NOT NULL DEFAULT 0 CHECK (feedback_count >= 0),
    base_amount_vnd BIGINT NOT NULL DEFAULT 0 CHECK (base_amount_vnd >= 0),
    kpi_bonus_vnd BIGINT NOT NULL DEFAULT 0 CHECK (kpi_bonus_vnd >= 0),
    late_penalty_vnd BIGINT NOT NULL DEFAULT 0 CHECK (late_penalty_vnd >= 0),
    -- Manual allowance a manager sets while the run is a
    -- draft (the "+ Phụ cấp" term of FR-PAYROLL-02).
    allowance_vnd BIGINT NOT NULL DEFAULT 0 CHECK (allowance_vnd >= 0),
    allowance_note TEXT
        CHECK (allowance_note IS NULL
            OR char_length(allowance_note) BETWEEN 1 AND 500),
    net_amount_vnd BIGINT NOT NULL DEFAULT 0 CHECK (net_amount_vnd >= 0),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    CHECK (net_amount_vnd
        = base_amount_vnd + kpi_bonus_vnd - late_penalty_vnd + allowance_vnd),
    UNIQUE (id, center_id),
    FOREIGN KEY (run_id, center_id)
        REFERENCES payroll_runs (id, center_id),
    FOREIGN KEY (salary_grade_id, center_id)
        REFERENCES salary_grades (id, center_id)
);
-- Composite foreign keys reference (id, center_id); PostgreSQL
-- requires the referenced columns to be unique.
ALTER TABLE payroll_lines ADD CONSTRAINT payroll_lines_id_center_key UNIQUE (id, center_id);
CREATE UNIQUE INDEX payroll_lines_run_staff_live_idx
    ON payroll_lines (run_id, staff_user_id) WHERE deleted_at IS NULL;
CREATE INDEX payroll_lines_center_staff_idx
    ON payroll_lines (center_id, staff_user_id, created_at DESC)
    WHERE deleted_at IS NULL;

-- One row per paid session: the traceability record from
-- a payslip back to the attendance row that earned it.
CREATE TABLE payroll_session_lines (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    run_id UUID NOT NULL,
    line_id UUID NOT NULL,
    teacher_attendance_id UUID NOT NULL,
    session_id UUID NOT NULL,
    class_id UUID NOT NULL,
    class_code TEXT NOT NULL,
    class_name TEXT NOT NULL,
    staff_role TEXT NOT NULL CHECK (staff_role IN ('teacher', 'assistant')),
    -- True when an approved substitute request put this
    -- staff member on the session (FR-SCH-03).
    is_substitute BOOLEAN NOT NULL DEFAULT false,
    session_starts_at TIMESTAMPTZ NOT NULL,
    session_ends_at TIMESTAMPTZ NOT NULL,
    check_in_at TIMESTAMPTZ NOT NULL,
    check_out_at TIMESTAMPTZ NOT NULL,
    actual_minutes INTEGER NOT NULL CHECK (actual_minutes >= 0),
    is_overtime BOOLEAN NOT NULL DEFAULT false,
    late_minutes INTEGER NOT NULL DEFAULT 0 CHECK (late_minutes >= 0),
    amount_vnd BIGINT NOT NULL DEFAULT 0 CHECK (amount_vnd >= 0),
    late_penalty_vnd BIGINT NOT NULL DEFAULT 0
        CHECK (late_penalty_vnd >= 0 AND late_penalty_vnd <= amount_vnd),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    FOREIGN KEY (run_id, center_id)
        REFERENCES payroll_runs (id, center_id),
    FOREIGN KEY (line_id, center_id)
        REFERENCES payroll_lines (id, center_id),
    FOREIGN KEY (teacher_attendance_id, center_id)
        REFERENCES teacher_attendance (id, center_id),
    FOREIGN KEY (session_id, center_id)
        REFERENCES class_sessions (id, center_id),
    FOREIGN KEY (class_id, center_id)
        REFERENCES classes (id, center_id)
);
CREATE UNIQUE INDEX payroll_session_lines_attendance_live_idx
    ON payroll_session_lines (run_id, teacher_attendance_id)
    WHERE deleted_at IS NULL;
CREATE INDEX payroll_session_lines_line_idx
    ON payroll_session_lines (line_id, session_starts_at)
    WHERE deleted_at IS NULL;

INSERT INTO permissions (code, description) VALUES
    ('salary-grades:read', 'View salary grades in scope'),
    ('salary-grades:create', 'Create salary grades'),
    ('salary-grades:update', 'Update salary grades and assign them to teachers'),
    ('salary-grades:delete', 'Soft-delete salary grades'),
    ('payrolls:generate', 'Generate a monthly payroll run and adjust its draft'),
    ('payrolls:read', 'View payroll runs in scope or own published payslip'),
    ('payrolls:approve', 'Approve a draft payroll run'),
    ('payrolls:pay', 'Mark an approved payroll run as paid')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN ('SUPER_ADMIN', 'ACADEMIC_MANAGER', 'TEACHER', 'TA')
    AND p.code IN ('salary-grades:read', 'payrolls:read')
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN ('SUPER_ADMIN', 'ACADEMIC_MANAGER')
    AND p.code IN (
        'salary-grades:create', 'salary-grades:update',
        'salary-grades:delete', 'payrolls:generate',
        'payrolls:approve', 'payrolls:pay'
    )
ON CONFLICT DO NOTHING;
