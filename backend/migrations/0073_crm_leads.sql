-- CRM admissions leads & funnel (phase 5, feature 32):
-- prospective-learner leads of one center moving through
-- the funnel new -> contacted -> trial_scheduled ->
-- enrolled / lost, with a source, an optional staff
-- assignee, the subject/course of interest, a note and
-- the next follow-up time. The summary endpoint counts
-- the funnel, the conversion rate and overdue follow-ups.
--
-- Boundary, stated plainly: this slice stores and reports
-- leads only. It sends no Zalo/SMS/email message (the
-- phase-9 notification channel owns delivery once the
-- owner picks providers) and marking a lead enrolled
-- creates no student account, enrollment or invoice --
-- admissions staff still do that through the existing
-- account/enrollment flows.
--
-- Child-data minimisation: a lead holds only the contact
-- name (parent/guardian or learner), one phone and/or one
-- email, the interest and free-text notes. No date of
-- birth, identity document, address or health data is
-- collected at lead stage.
--
-- Assumptions pending the owner's word: the funnel states
-- above, the source list, and duplicate handling -- the
-- same normalised phone may not hold two live leads of
-- one center (409 CRM_LEAD_PHONE_DUPLICATE) unless the
-- earlier lead is lost, so a returning family can be
-- captured again.
--
-- RBAC: `crm-leads:manage` (create, edit, move) and
-- `crm-leads:read` (list, detail, summary) both go to
-- SUPER_ADMIN, ACADEMIC_MANAGER and CLASS_COORDINATOR.
-- Teachers, students and parents receive nothing: leads
-- are pre-enrollment contact data of the tenant.
CREATE TABLE crm_leads (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    -- Contact name: parent/guardian or the learner.
    contact_name TEXT NOT NULL
        CHECK (char_length(contact_name) BETWEEN 1 AND 200),
    phone TEXT
        CHECK (phone IS NULL
            OR char_length(phone) BETWEEN 8 AND 20),
    -- Digits-only phone (+84 folded to 0) for duplicate
    -- detection; set by the handler whenever phone is set.
    phone_normalized TEXT
        CHECK (phone_normalized IS NULL
            OR char_length(phone_normalized) BETWEEN 8 AND 15),
    email TEXT
        CHECK (email IS NULL
            OR char_length(email) BETWEEN 3 AND 254),
    CHECK (phone IS NOT NULL OR email IS NOT NULL),
    source TEXT NOT NULL DEFAULT 'other'
        CHECK (source IN (
            'walk_in', 'referral', 'facebook', 'zalo',
            'website', 'hotline', 'school', 'other')),
    status TEXT NOT NULL DEFAULT 'new'
        CHECK (status IN (
            'new', 'contacted', 'trial_scheduled',
            'enrolled', 'lost')),
    -- Assignee is a staff account of the same center; the
    -- service checks that (users has no (id, center_id)
    -- unique key because platform accounts carry no
    -- center). NULL means not yet assigned.
    assignee_user_id UUID REFERENCES users(id),
    -- Interest: subject through a composite foreign key so
    -- it can never point at another center's subject;
    -- course has no (id, center_id) unique key, so the
    -- handler checks the center. interest_text is the
    -- free-text fallback when no catalog entry matches yet.
    interest_subject_id UUID,
    interest_course_id UUID REFERENCES courses(id),
    interest_text TEXT
        CHECK (interest_text IS NULL
            OR char_length(interest_text) BETWEEN 1 AND 200),
    note TEXT
        CHECK (note IS NULL
            OR char_length(note) BETWEEN 1 AND 2000),
    next_follow_up_at TIMESTAMPTZ,
    status_changed_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    enrolled_at TIMESTAMPTZ,
    lost_reason TEXT
        CHECK (lost_reason IS NULL
            OR char_length(lost_reason) BETWEEN 1 AND 500),
    CHECK ((status = 'enrolled') = (enrolled_at IS NOT NULL)),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    FOREIGN KEY (interest_subject_id, center_id)
        REFERENCES subjects (id, center_id)
);
-- Funnel board: leads of the center by status/follow-up.
CREATE INDEX crm_leads_center_status_followup_live_idx
    ON crm_leads (center_id, status, next_follow_up_at)
    WHERE deleted_at IS NULL;
-- "My leads" filter for the assignee.
CREATE INDEX crm_leads_center_assignee_live_idx
    ON crm_leads (center_id, assignee_user_id, status)
    WHERE deleted_at IS NULL;
-- One live (not lost) lead per phone per center.
CREATE UNIQUE INDEX crm_leads_center_phone_live_idx
    ON crm_leads (center_id, phone_normalized)
    WHERE deleted_at IS NULL AND status <> 'lost'
      AND phone_normalized IS NOT NULL;

INSERT INTO permissions (code, description) VALUES
    ('crm-leads:read',
     'View CRM admissions leads and the funnel summary'),
    ('crm-leads:manage',
     'Create, edit and move CRM admissions leads')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN ('SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR')
    AND p.code IN ('crm-leads:read', 'crm-leads:manage')
ON CONFLICT DO NOTHING;
