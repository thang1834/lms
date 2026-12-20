-- Digital competency portfolio (phase 7, feature
-- 71): each learner keeps portfolio entries (skills,
-- projects, achievements, languages) optionally
-- linked to a course of the center, publishes the
-- ones the center may see, and teachers endorse
-- published entries. Staff read the center portfolio
-- and its summary.
--
-- Boundary: this slice records entries and
-- endorsements only. It stores no file or CV
-- (object storage is still an owner decision),
-- publishes nothing outside the center (no public
-- link or share token), sends no notification and
-- issues no certificate; an evidence link is an
-- optional https URL the learner supplies and the
-- center does not fetch or verify it.
--
-- Privacy: a draft or archived entry is visible to
-- its owner and to SUPER_ADMIN / ACADEMIC_MANAGER /
-- CLASS_COORDINATOR oversight only; a published
-- entry is visible inside the center to the reader
-- roles below. Endorsement notes are visible to
-- whoever may read the entry.
--
-- Assumptions pending the owner's word: the
-- category list (`skill`, `project`, `achievement`,
-- `language`, `other`), proficiency levels
-- (`beginner`, `intermediate`, `advanced`,
-- `expert`), the lifecycle `draft` -> `published`
-- -> `archived` (archive also from draft, archived
-- is final and locked for edits, soft-delete only a
-- draft or archived entry), one live endorsement
-- per endorser per entry, no self-endorsement, and
-- the roles below.
--
-- RBAC: `portfolio:read` goes to SUPER_ADMIN,
-- ACADEMIC_MANAGER, CLASS_COORDINATOR, TEACHER and
-- STUDENT (a student reads own entries in every
-- status plus published entries of the center; a
-- teacher reads published entries only);
-- `portfolio:manage` goes to STUDENT (own entries
-- only); `portfolio:endorse` goes to SUPER_ADMIN,
-- ACADEMIC_MANAGER and TEACHER. Handlers also
-- require a matrix role plus a center scope, so a
-- custom role holding a permission alone reaches
-- nothing. PLATFORM_ADMIN receives none of them:
-- portfolio data is tenant data.
CREATE TABLE portfolio_entries (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    -- Learner account owning the entry; validated in
    -- the service (same center, STUDENT role) because
    -- users has no (id, center_id) unique key.
    student_id UUID NOT NULL REFERENCES users(id),
    course_id UUID,
    category TEXT NOT NULL DEFAULT 'skill'
        CHECK (category IN (
            'skill', 'project', 'achievement',
            'language', 'other')),
    title TEXT NOT NULL
        CHECK (char_length(title) BETWEEN 1 AND 200),
    description TEXT
        CHECK (description IS NULL
            OR char_length(description) BETWEEN 1 AND 5000),
    proficiency_level TEXT
        CHECK (proficiency_level IS NULL
            OR proficiency_level IN (
                'beginner', 'intermediate',
                'advanced', 'expert')),
    evidence_url TEXT
        CHECK (evidence_url IS NULL
            OR char_length(evidence_url) BETWEEN 8 AND 1000),
    occurred_on DATE,
    status TEXT NOT NULL DEFAULT 'draft'
        CHECK (status IN ('draft', 'published', 'archived')),
    published_at TIMESTAMPTZ,
    archived_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    FOREIGN KEY (course_id, center_id)
        REFERENCES courses (id, center_id),
    CHECK (status <> 'published' OR published_at IS NOT NULL),
    CHECK (status <> 'archived' OR archived_at IS NOT NULL)
);
CREATE INDEX portfolio_entries_center_status_idx
    ON portfolio_entries (center_id, status)
    WHERE deleted_at IS NULL;
CREATE INDEX portfolio_entries_student_idx
    ON portfolio_entries (center_id, student_id, status)
    WHERE deleted_at IS NULL;
CREATE INDEX portfolio_entries_center_category_idx
    ON portfolio_entries (center_id, category)
    WHERE deleted_at IS NULL;

CREATE TABLE portfolio_endorsements (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    entry_id UUID NOT NULL,
    endorser_id UUID NOT NULL REFERENCES users(id),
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
    FOREIGN KEY (entry_id, center_id)
        REFERENCES portfolio_entries (id, center_id)
);
CREATE UNIQUE INDEX portfolio_endorsements_entry_endorser_live_idx
    ON portfolio_endorsements (entry_id, endorser_id)
    WHERE deleted_at IS NULL;
CREATE INDEX portfolio_endorsements_entry_idx
    ON portfolio_endorsements (center_id, entry_id)
    WHERE deleted_at IS NULL;

INSERT INTO permissions (code, description) VALUES
    ('portfolio:read',
     'View digital portfolio entries and summary'),
    ('portfolio:manage',
     'Manage own digital portfolio entries'),
    ('portfolio:endorse',
     'Endorse published digital portfolio entries')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r
JOIN permissions p ON p.code = 'portfolio:read'
WHERE r.code IN (
    'SUPER_ADMIN', 'ACADEMIC_MANAGER',
    'CLASS_COORDINATOR', 'TEACHER', 'STUDENT')
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r
JOIN permissions p ON p.code = 'portfolio:manage'
WHERE r.code = 'STUDENT'
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r
JOIN permissions p ON p.code = 'portfolio:endorse'
WHERE r.code IN (
    'SUPER_ADMIN', 'ACADEMIC_MANAGER', 'TEACHER')
ON CONFLICT DO NOTHING;
