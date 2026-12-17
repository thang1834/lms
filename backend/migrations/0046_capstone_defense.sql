-- Capstone defense council (phase 7, issue #11, FR-EXAM-01/02/03):
-- a student submits one capstone project per class (title, summary
-- and the repository / live-demo / slide / video links the council
-- reviews), SUPER_ADMIN/ACADEMIC_MANAGER assign a council of active
-- EXAMINER or TEACHER accounts and schedule the defense (time plus
-- a room or an online link), and each assigned member submits one
-- independent evaluation per defense round scored on the four
-- FR-EXAM-03 rubric criteria (product completeness 30%, technical
-- architecture and code quality 25%, presentation and Q&A 25%,
-- creativity and practical value 20%; each criterion 0-100, the
-- weighted total computed by the server). When every assigned
-- member of the current round has evaluated, the project finalizes
-- in the same transaction: `final_score` is the mean of the
-- members' weighted totals and the status becomes `passed` at 50
-- or above, `revision_required` below it. The 50-point pass
-- threshold is an explicit assumption (the requirements name the
-- rubric weights but no pass mark) recorded in the docs for the
-- owner to confirm. A `revision_required` project can be updated
-- by the student, which opens the next defense round
-- (`defense_round` + 1, schedule and final score cleared); council
-- assignments and evaluations carry their round so the earlier
-- round stays readable history and members may evaluate again in
-- the new round. One live project per (class, student) and one
-- live evaluation per (project, round, examiner) are partial
-- unique indexes; duplicates answer 409 CAPSTONE_PROJECT_EXISTS /
-- CAPSTONE_ALREADY_EVALUATED.
--
-- The council aggregate is stored on the project; it is not yet
-- folded into the class gradebook averages. The gradebook read
-- model averages assignment and quiz cells today and the approved
-- course component weights (migration 0029, final-project share)
-- have no component formula yet, so inventing one here would
-- silently change every existing average. That sync joins when
-- the component formula is decided.
--
-- Same tenant rules as the earlier slices (ADR-0011): center_id on
-- every row, composite foreign keys to class/project stop
-- cross-tenant references, and the six ADR-0005 audit fields plus
-- soft delete are present. Student/examiner references are plain
-- user ids validated in the service (enrollment, active role),
-- like quiz attempts: users have no (id, center_id) unique key
-- because platform accounts have a null center.
--
-- RBAC matrix section 3.6 (`capstone:read`, `capstone:evaluate`)
-- plus two stored permissions the matrix rows imply:
-- `capstone:submit` for the student submitting/updating their own
-- project (ACADEMIC_MANAGER may submit on behalf of an enrolled
-- student) and `capstone:manage` for council assignment and
-- defense scheduling (SUPER_ADMIN/ACADEMIC_MANAGER, FR-EXAM-01).
-- `capstone:read` goes to SUPER_ADMIN/ACADEMIC_MANAGER/
-- CLASS_COORDINATOR (whole center), TEACHER (own class), EXAMINER
-- (assigned projects only), STUDENT (own project) and PARENT
-- (linked child); evaluations stay hidden from student/parent
-- until the round finalizes and an examiner sees other members'
-- sheets only after finalization, so scoring stays independent.
-- `capstone:evaluate` goes to EXAMINER/TEACHER/ACADEMIC_MANAGER
-- but the handler still requires a live council assignment for
-- the current round, so the permission alone opens nothing. TA
-- and PLATFORM_ADMIN receive none of these permissions.
CREATE TABLE capstone_projects (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    class_id UUID NOT NULL,
    student_id UUID NOT NULL REFERENCES users(id),
    title TEXT NOT NULL
        CHECK (char_length(title) BETWEEN 1 AND 300),
    description TEXT
        CHECK (description IS NULL
            OR char_length(description) BETWEEN 1 AND 5000),
    github_url TEXT
        CHECK (github_url IS NULL
            OR char_length(github_url) BETWEEN 1 AND 1000),
    demo_url TEXT
        CHECK (demo_url IS NULL
            OR char_length(demo_url) BETWEEN 1 AND 1000),
    slide_url TEXT
        CHECK (slide_url IS NULL
            OR char_length(slide_url) BETWEEN 1 AND 1000),
    video_url TEXT
        CHECK (video_url IS NULL
            OR char_length(video_url) BETWEEN 1 AND 1000),
    status TEXT NOT NULL DEFAULT 'submitted'
        CHECK (status IN (
            'submitted', 'defense_scheduled',
            'passed', 'revision_required'
        )),
    defense_round INTEGER NOT NULL DEFAULT 1
        CHECK (defense_round BETWEEN 1 AND 20),
    defense_at TIMESTAMPTZ,
    defense_location TEXT
        CHECK (defense_location IS NULL
            OR char_length(defense_location) BETWEEN 1 AND 300),
    defense_online_url TEXT
        CHECK (defense_online_url IS NULL
            OR char_length(defense_online_url) BETWEEN 1 AND 1000),
    final_score NUMERIC(5, 2)
        CHECK (final_score IS NULL
            OR final_score BETWEEN 0 AND 100),
    submitted_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    CHECK ((status IN ('passed', 'revision_required'))
        = (final_score IS NOT NULL)),
    CHECK (status <> 'defense_scheduled' OR defense_at IS NOT NULL),
    UNIQUE (id, center_id),
    FOREIGN KEY (class_id, center_id)
        REFERENCES classes (id, center_id)
);
CREATE UNIQUE INDEX capstone_projects_class_student_live_idx
    ON capstone_projects (class_id, student_id)
    WHERE deleted_at IS NULL;
CREATE INDEX capstone_projects_center_status_idx
    ON capstone_projects (center_id, status, created_at DESC)
    WHERE deleted_at IS NULL;
CREATE INDEX capstone_projects_student_idx
    ON capstone_projects (center_id, student_id)
    WHERE deleted_at IS NULL;

CREATE TABLE capstone_council_members (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    class_id UUID NOT NULL,
    project_id UUID NOT NULL,
    examiner_user_id UUID NOT NULL REFERENCES users(id),
    defense_round INTEGER NOT NULL
        CHECK (defense_round BETWEEN 1 AND 20),
    assigned_by UUID REFERENCES users(id),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    FOREIGN KEY (class_id, center_id)
        REFERENCES classes (id, center_id),
    FOREIGN KEY (project_id, center_id)
        REFERENCES capstone_projects (id, center_id)
);
CREATE UNIQUE INDEX capstone_council_project_round_examiner_live_idx
    ON capstone_council_members (project_id, defense_round, examiner_user_id)
    WHERE deleted_at IS NULL;
CREATE INDEX capstone_council_examiner_idx
    ON capstone_council_members (examiner_user_id, project_id)
    WHERE deleted_at IS NULL;

CREATE TABLE capstone_evaluations (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    class_id UUID NOT NULL,
    project_id UUID NOT NULL,
    examiner_user_id UUID NOT NULL REFERENCES users(id),
    defense_round INTEGER NOT NULL
        CHECK (defense_round BETWEEN 1 AND 20),
    score_completion NUMERIC(5, 2) NOT NULL
        CHECK (score_completion BETWEEN 0 AND 100),
    score_architecture NUMERIC(5, 2) NOT NULL
        CHECK (score_architecture BETWEEN 0 AND 100),
    score_presentation NUMERIC(5, 2) NOT NULL
        CHECK (score_presentation BETWEEN 0 AND 100),
    score_creativity NUMERIC(5, 2) NOT NULL
        CHECK (score_creativity BETWEEN 0 AND 100),
    final_score NUMERIC(5, 2) NOT NULL
        CHECK (final_score BETWEEN 0 AND 100),
    comment TEXT NOT NULL
        CHECK (char_length(comment) BETWEEN 1 AND 5000),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    FOREIGN KEY (class_id, center_id)
        REFERENCES classes (id, center_id),
    FOREIGN KEY (project_id, center_id)
        REFERENCES capstone_projects (id, center_id)
);
CREATE UNIQUE INDEX capstone_evaluations_project_round_examiner_live_idx
    ON capstone_evaluations (project_id, defense_round, examiner_user_id)
    WHERE deleted_at IS NULL;
CREATE INDEX capstone_evaluations_project_idx
    ON capstone_evaluations (project_id, defense_round, created_at)
    WHERE deleted_at IS NULL;

INSERT INTO permissions (code, description) VALUES
    ('capstone:read', 'View capstone projects and defense results in scope'),
    ('capstone:submit', 'Submit or update a capstone project'),
    ('capstone:manage', 'Assign the defense council and schedule the defense'),
    ('capstone:evaluate', 'Submit a council evaluation for an assigned project')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN (
        'SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR',
        'TEACHER', 'EXAMINER', 'STUDENT', 'PARENT'
    )
    AND p.code = 'capstone:read'
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN ('ACADEMIC_MANAGER', 'STUDENT')
    AND p.code = 'capstone:submit'
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN ('SUPER_ADMIN', 'ACADEMIC_MANAGER')
    AND p.code = 'capstone:manage'
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN ('ACADEMIC_MANAGER', 'TEACHER', 'EXAMINER')
    AND p.code = 'capstone:evaluate'
ON CONFLICT DO NOTHING;
