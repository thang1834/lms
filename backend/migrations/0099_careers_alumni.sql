-- Careers and alumni (phase 9, feature 46): a
-- center-scoped alumni registry, employer job
-- postings the center publishes to its learners, and
-- applications tracked through a hiring funnel.
--
-- Boundary: this slice records alumni, postings and
-- applications only. It connects to no external job
-- board, sends no email/Zalo/SMS, stores no CV file
-- (object storage is still an owner decision) and
-- guarantees nobody a job; marking an application
-- `hired` records the outcome the employer reported,
-- it creates no contract, payroll or account.
--
-- Privacy: an alumni profile holds contact details
-- plus current employer/title only, with an explicit
-- contact-consent flag; staff read it, learners never
-- see the registry. Salary on a posting is optional
-- and shown only when the employer supplied it.
--
-- Assumptions pending the owner's word: the alumni
-- status list (`active`, `inactive`, `opted_out`),
-- employment types, experience levels, the posting
-- lifecycle `draft` -> `published` -> `closed`
-- (re-publish a closed posting is not allowed, edit
-- only while draft/published, soft-delete only a
-- draft), the application funnel `applied` ->
-- `screening` -> `interview` -> `offer` -> `hired`
-- with `rejected`/`withdrawn` exits, one live
-- application per learner/alumnus per posting, and
-- the roles below.
--
-- RBAC: `careers:read` goes to SUPER_ADMIN,
-- ACADEMIC_MANAGER, CLASS_COORDINATOR and STUDENT (a
-- student reads published postings and only their own
-- applications, never the alumni registry);
-- `careers:manage` goes to the three staff roles;
-- `careers:apply` goes to STUDENT. Handlers also
-- require a matrix role plus a center scope, so a
-- custom role holding a permission alone reaches
-- nothing. PLATFORM_ADMIN receives none of them:
-- careers data is tenant data.
CREATE TABLE alumni_profiles (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    -- Optional learner account this alumnus studied
    -- under; validated in the service (same center,
    -- STUDENT role) because users has no
    -- (id, center_id) unique key.
    user_id UUID REFERENCES users(id),
    course_id UUID,
    full_name TEXT NOT NULL
        CHECK (char_length(full_name) BETWEEN 1 AND 200),
    email TEXT
        CHECK (email IS NULL
            OR char_length(email) BETWEEN 3 AND 254),
    phone TEXT
        CHECK (phone IS NULL
            OR char_length(phone) BETWEEN 8 AND 20),
    CHECK (email IS NOT NULL OR phone IS NOT NULL),
    graduation_year INTEGER
        CHECK (graduation_year IS NULL
            OR graduation_year BETWEEN 1950 AND 2100),
    current_company TEXT
        CHECK (current_company IS NULL
            OR char_length(current_company) BETWEEN 1 AND 200),
    current_title TEXT
        CHECK (current_title IS NULL
            OR char_length(current_title) BETWEEN 1 AND 200),
    industry TEXT
        CHECK (industry IS NULL
            OR char_length(industry) BETWEEN 1 AND 200),
    city TEXT
        CHECK (city IS NULL
            OR char_length(city) BETWEEN 1 AND 200),
    status TEXT NOT NULL DEFAULT 'active'
        CHECK (status IN ('active', 'inactive', 'opted_out')),
    contact_consent BOOLEAN NOT NULL DEFAULT FALSE,
    note TEXT
        CHECK (note IS NULL
            OR char_length(note) BETWEEN 1 AND 2000),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    FOREIGN KEY (course_id, center_id)
        REFERENCES courses (id, center_id)
);
CREATE UNIQUE INDEX alumni_profiles_center_email_live_idx
    ON alumni_profiles (center_id, lower(email))
    WHERE deleted_at IS NULL AND email IS NOT NULL;
CREATE UNIQUE INDEX alumni_profiles_center_user_live_idx
    ON alumni_profiles (center_id, user_id)
    WHERE deleted_at IS NULL AND user_id IS NOT NULL;
CREATE INDEX alumni_profiles_center_status_idx
    ON alumni_profiles (center_id, status)
    WHERE deleted_at IS NULL;

CREATE TABLE job_postings (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    employer_name TEXT NOT NULL
        CHECK (char_length(employer_name) BETWEEN 1 AND 200),
    title TEXT NOT NULL
        CHECK (char_length(title) BETWEEN 1 AND 200),
    description TEXT NOT NULL
        CHECK (char_length(description) BETWEEN 1 AND 10000),
    location TEXT
        CHECK (location IS NULL
            OR char_length(location) BETWEEN 1 AND 200),
    employment_type TEXT NOT NULL DEFAULT 'full_time'
        CHECK (employment_type IN (
            'full_time', 'part_time', 'internship',
            'freelance', 'contract')),
    experience_level TEXT NOT NULL DEFAULT 'any'
        CHECK (experience_level IN (
            'entry', 'junior', 'mid', 'senior', 'any')),
    salary_min_vnd BIGINT
        CHECK (salary_min_vnd IS NULL OR salary_min_vnd >= 0),
    salary_max_vnd BIGINT
        CHECK (salary_max_vnd IS NULL OR salary_max_vnd >= 0),
    CHECK (salary_min_vnd IS NULL
        OR salary_max_vnd IS NULL
        OR salary_max_vnd >= salary_min_vnd),
    openings INTEGER NOT NULL DEFAULT 1
        CHECK (openings BETWEEN 1 AND 1000),
    application_deadline DATE,
    contact_email TEXT
        CHECK (contact_email IS NULL
            OR char_length(contact_email) BETWEEN 3 AND 254),
    application_url TEXT
        CHECK (application_url IS NULL
            OR char_length(application_url) BETWEEN 8 AND 1000),
    status TEXT NOT NULL DEFAULT 'draft'
        CHECK (status IN ('draft', 'published', 'closed')),
    published_at TIMESTAMPTZ,
    closed_by UUID REFERENCES users(id),
    closed_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    CHECK ((closed_by IS NULL) = (closed_at IS NULL)),
    CHECK (status <> 'published' OR published_at IS NOT NULL),
    CHECK (status <> 'closed' OR closed_at IS NOT NULL)
);
CREATE INDEX job_postings_center_status_idx
    ON job_postings (center_id, status)
    WHERE deleted_at IS NULL;
CREATE INDEX job_postings_center_deadline_idx
    ON job_postings (center_id, application_deadline)
    WHERE deleted_at IS NULL;

CREATE TABLE job_applications (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    job_id UUID NOT NULL,
    alumni_id UUID,
    -- Learner account applying for themselves; a
    -- staff-recorded application for an alumnus may
    -- carry no account.
    applicant_user_id UUID REFERENCES users(id),
    applicant_name TEXT NOT NULL
        CHECK (char_length(applicant_name) BETWEEN 1 AND 200),
    applicant_email TEXT
        CHECK (applicant_email IS NULL
            OR char_length(applicant_email) BETWEEN 3 AND 254),
    cover_note TEXT
        CHECK (cover_note IS NULL
            OR char_length(cover_note) BETWEEN 1 AND 2000),
    status TEXT NOT NULL DEFAULT 'applied'
        CHECK (status IN (
            'applied', 'screening', 'interview', 'offer',
            'hired', 'rejected', 'withdrawn')),
    status_note TEXT
        CHECK (status_note IS NULL
            OR char_length(status_note) BETWEEN 1 AND 2000),
    decided_by UUID REFERENCES users(id),
    decided_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    FOREIGN KEY (job_id, center_id)
        REFERENCES job_postings (id, center_id),
    FOREIGN KEY (alumni_id, center_id)
        REFERENCES alumni_profiles (id, center_id),
    CHECK (alumni_id IS NOT NULL
        OR applicant_user_id IS NOT NULL),
    CHECK ((decided_by IS NULL) = (decided_at IS NULL))
);
CREATE UNIQUE INDEX job_applications_job_user_live_idx
    ON job_applications (job_id, applicant_user_id)
    WHERE deleted_at IS NULL
        AND applicant_user_id IS NOT NULL
        AND status <> 'withdrawn';
CREATE UNIQUE INDEX job_applications_job_alumni_live_idx
    ON job_applications (job_id, alumni_id)
    WHERE deleted_at IS NULL
        AND alumni_id IS NOT NULL
        AND status <> 'withdrawn';
CREATE INDEX job_applications_center_status_idx
    ON job_applications (center_id, status)
    WHERE deleted_at IS NULL;
CREATE INDEX job_applications_job_idx
    ON job_applications (center_id, job_id)
    WHERE deleted_at IS NULL;

INSERT INTO permissions (code, description) VALUES
    ('careers:read',
     'View alumni registry (staff), job postings and applications'),
    ('careers:manage',
     'Manage alumni profiles, job postings and application funnel'),
    ('careers:apply',
     'Apply to published job postings and withdraw own applications')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r
JOIN permissions p ON p.code = 'careers:read'
WHERE r.code IN (
    'SUPER_ADMIN', 'ACADEMIC_MANAGER',
    'CLASS_COORDINATOR', 'STUDENT')
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r
JOIN permissions p ON p.code = 'careers:manage'
WHERE r.code IN (
    'SUPER_ADMIN', 'ACADEMIC_MANAGER',
    'CLASS_COORDINATOR')
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r
JOIN permissions p ON p.code = 'careers:apply'
WHERE r.code = 'STUDENT'
ON CONFLICT DO NOTHING;
