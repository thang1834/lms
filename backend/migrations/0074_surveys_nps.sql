-- Satisfaction surveys & NPS (phase 5, feature 45,
-- FR-EVAL-02): a center runs a mid-course or end-of-course
-- survey, optionally scoped to one course and/or class,
-- moving draft -> open -> closed with an optional response
-- window. Students (and parents, see the assumption below)
-- answer once with an NPS score 0-10, a star rating 1-5
-- and an optional comment; the summary endpoint aggregates
-- the NPS, the average rating and the
-- promoter/passive/detractor split.
--
-- Anonymity (FR-EVAL-02 says the survey form is
-- anonymous): respondent_id is stored only so one account
-- cannot answer the same survey twice. It is never
-- returned by any endpoint, never shown next to a comment
-- and the response audit row carries no actor. Managers
-- see aggregates and bare comment text only.
--
-- Boundary, stated plainly: this slice stores surveys and
-- responses and reports aggregates only. It sends no
-- reminder through Zalo/email/SMS (the phase-9
-- notification channel owns delivery once the owner picks
-- providers), it does not feed teacher pay/reward, and
-- there is no per-teacher question set yet -- one NPS
-- score, one star rating and one comment per response.
--
-- Assumptions pending the owner's word: parents may
-- respond alongside students (they are the paying
-- customer for child learners), one response per account
-- per survey with no editing after submit, editing a
-- survey only while it is still a draft, and the
-- draft -> open -> closed lifecycle with no reopening.
--
-- RBAC: `surveys:manage` (create, edit, move) and
-- `surveys:read` (list, detail, summary) both go to
-- SUPER_ADMIN, ACADEMIC_MANAGER and CLASS_COORDINATOR;
-- `surveys:respond` (list open surveys, submit one
-- response) goes to STUDENT and PARENT. Teachers receive
-- nothing in this slice: the results are about them.
CREATE TABLE surveys (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    title TEXT NOT NULL
        CHECK (char_length(title) BETWEEN 1 AND 200),
    description TEXT
        CHECK (description IS NULL
            OR char_length(description) BETWEEN 1 AND 2000),
    -- Optional scope: composite foreign keys so a survey
    -- can never point at another center's course/class.
    -- When both are set the handler also checks the class
    -- belongs to the course; class alone derives the
    -- course in the handler.
    course_id UUID,
    class_id UUID,
    status TEXT NOT NULL DEFAULT 'draft'
        CHECK (status IN ('draft', 'open', 'closed')),
    -- Optional response window; a response is accepted
    -- only while open and inside the window.
    opens_at TIMESTAMPTZ,
    closes_at TIMESTAMPTZ,
    CHECK (opens_at IS NULL OR closes_at IS NULL
        OR closes_at > opens_at),
    status_changed_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    FOREIGN KEY (course_id, center_id)
        REFERENCES courses (id, center_id),
    FOREIGN KEY (class_id, center_id)
        REFERENCES classes (id, center_id)
);
-- Composite foreign keys reference (id, center_id); PostgreSQL
-- requires the referenced columns to be unique.
ALTER TABLE surveys ADD CONSTRAINT surveys_id_center_key UNIQUE (id, center_id);
-- Survey board: surveys of the center by status/window.
CREATE INDEX surveys_center_status_live_idx
    ON surveys (center_id, status, opens_at)
    WHERE deleted_at IS NULL;
-- Course/class scoped surveys for the filters.
CREATE INDEX surveys_center_course_class_live_idx
    ON surveys (center_id, course_id, class_id)
    WHERE deleted_at IS NULL;

CREATE TABLE survey_responses (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    survey_id UUID NOT NULL,
    center_id UUID NOT NULL REFERENCES centers(id),
    -- Dedupe only, never exposed (see anonymity note).
    respondent_id UUID REFERENCES users(id),
    nps_score INTEGER NOT NULL CHECK (nps_score BETWEEN 0 AND 10),
    rating INTEGER NOT NULL CHECK (rating BETWEEN 1 AND 5),
    comment TEXT
        CHECK (comment IS NULL
            OR char_length(comment) BETWEEN 1 AND 2000),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    FOREIGN KEY (survey_id, center_id)
        REFERENCES surveys (id, center_id)
);
-- Summary aggregation over one survey's live responses.
CREATE INDEX survey_responses_survey_live_idx
    ON survey_responses (survey_id, created_at)
    WHERE deleted_at IS NULL;
-- One live response per account per survey.
CREATE UNIQUE INDEX survey_responses_survey_respondent_live_idx
    ON survey_responses (survey_id, respondent_id)
    WHERE deleted_at IS NULL AND respondent_id IS NOT NULL;

INSERT INTO permissions (code, description) VALUES
    ('surveys:read',
     'View satisfaction surveys and the NPS summary'),
    ('surveys:manage',
     'Create, edit and open/close satisfaction surveys'),
    ('surveys:respond',
     'Answer an open satisfaction survey once')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN ('SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR')
    AND p.code IN ('surveys:read', 'surveys:manage')
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN ('STUDENT', 'PARENT')
    AND p.code = 'surveys:respond'
ON CONFLICT DO NOTHING;
