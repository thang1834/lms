-- Consultation and trial-lesson appointments (phase 5,
-- feature 74): a center-scoped schedule of admissions
-- consultations and trial lessons, optionally linked to a
-- CRM lead and a campus, assigned to one staff member,
-- with a lifecycle scheduled -> confirmed -> completed /
-- no_show / cancelled and a recorded outcome.
--
-- Boundary: this slice schedules and records appointments
-- only. It sends no Zalo/SMS/email reminder (the phase-9
-- notification channel owns delivery once the owner picks
-- providers), creates no student account, enrollment or
-- invoice, and a completed trial lesson does not enroll
-- the learner by itself. Booking a trial lesson for a CRM
-- lead moves that lead to `trial_scheduled` when it is
-- still `new`/`contacted`, in the same transaction.
--
-- Child-data minimisation: an appointment holds only the
-- contact name (parent/guardian or learner), one phone
-- and/or one email, an optional learner name and the
-- interest text. No date of birth, identity document,
-- address or health data is collected here.
--
-- Assumptions pending the owner's word: the kind list
-- (`consultation`, `trial_lesson`), the channel list
-- (`in_person`, `online`, `phone`), the lifecycle above
-- (confirm from `scheduled`; complete, no-show and cancel
-- from `scheduled`/`confirmed`; edit/reschedule only
-- while `scheduled`/`confirmed`; soft-delete only a
-- cancelled appointment), a duration of 15-480 minutes,
-- one staff member may not hold two overlapping
-- scheduled/confirmed appointments, the outcome list
-- (`enrolled`, `follow_up`, `not_interested`, `other`),
-- and the roles below.
--
-- RBAC: `appointments:read` goes to SUPER_ADMIN,
-- ACADEMIC_MANAGER, CLASS_COORDINATOR and TEACHER (a
-- teacher reads only appointments assigned to them);
-- `appointments:manage` goes to SUPER_ADMIN,
-- ACADEMIC_MANAGER and CLASS_COORDINATOR. Handlers also
-- require a matrix role plus a center scope, so a custom
-- role holding a permission alone reaches nothing.
-- PLATFORM_ADMIN receives none of them: appointments are
-- tenant admissions data.
ALTER TABLE crm_leads
    ADD CONSTRAINT crm_leads_id_center_unique
    UNIQUE (id, center_id);

CREATE TABLE consultation_appointments (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    lead_id UUID,
    campus_id UUID,
    -- Assigned consultant or trial-lesson teacher; the
    -- service checks the account belongs to this center
    -- (users has no (id, center_id) unique key because
    -- platform accounts carry no center).
    staff_user_id UUID NOT NULL REFERENCES users(id),
    kind TEXT NOT NULL DEFAULT 'consultation'
        CHECK (kind IN ('consultation', 'trial_lesson')),
    channel TEXT NOT NULL DEFAULT 'in_person'
        CHECK (channel IN ('in_person', 'online', 'phone')),
    contact_name TEXT NOT NULL
        CHECK (char_length(contact_name) BETWEEN 1 AND 200),
    phone TEXT
        CHECK (phone IS NULL
            OR char_length(phone) BETWEEN 8 AND 20),
    email TEXT
        CHECK (email IS NULL
            OR char_length(email) BETWEEN 3 AND 254),
    CHECK (phone IS NOT NULL OR email IS NOT NULL),
    learner_name TEXT
        CHECK (learner_name IS NULL
            OR char_length(learner_name) BETWEEN 1 AND 200),
    interest_text TEXT
        CHECK (interest_text IS NULL
            OR char_length(interest_text) BETWEEN 1 AND 200),
    location_note TEXT
        CHECK (location_note IS NULL
            OR char_length(location_note) BETWEEN 1 AND 500),
    note TEXT
        CHECK (note IS NULL
            OR char_length(note) BETWEEN 1 AND 2000),
    scheduled_start TIMESTAMPTZ NOT NULL,
    scheduled_end TIMESTAMPTZ NOT NULL,
    CHECK (scheduled_end > scheduled_start),
    CHECK (scheduled_end - scheduled_start
        BETWEEN interval '15 minutes'
            AND interval '480 minutes'),
    status TEXT NOT NULL DEFAULT 'scheduled'
        CHECK (status IN (
            'scheduled', 'confirmed', 'completed',
            'no_show', 'cancelled')),
    outcome TEXT
        CHECK (outcome IS NULL OR outcome IN (
            'enrolled', 'follow_up',
            'not_interested', 'other')),
    outcome_note TEXT
        CHECK (outcome_note IS NULL
            OR char_length(outcome_note) BETWEEN 1 AND 2000),
    cancel_reason TEXT
        CHECK (cancel_reason IS NULL
            OR char_length(cancel_reason) BETWEEN 1 AND 500),
    reschedule_count INTEGER NOT NULL DEFAULT 0
        CHECK (reschedule_count >= 0),
    confirmed_by UUID REFERENCES users(id),
    confirmed_at TIMESTAMPTZ,
    completed_by UUID REFERENCES users(id),
    completed_at TIMESTAMPTZ,
    cancelled_by UUID REFERENCES users(id),
    cancelled_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    FOREIGN KEY (lead_id, center_id)
        REFERENCES crm_leads (id, center_id),
    FOREIGN KEY (campus_id, center_id)
        REFERENCES campuses (id, center_id),
    CHECK ((confirmed_by IS NULL) = (confirmed_at IS NULL)),
    CHECK ((completed_by IS NULL) = (completed_at IS NULL)),
    CHECK ((cancelled_by IS NULL) = (cancelled_at IS NULL)),
    CHECK (status <> 'completed'
        OR (completed_at IS NOT NULL
            AND outcome IS NOT NULL)),
    CHECK (status <> 'cancelled'
        OR (cancelled_at IS NOT NULL
            AND cancel_reason IS NOT NULL))
);
CREATE INDEX consultation_appointments_center_start_idx
    ON consultation_appointments
        (center_id, scheduled_start)
    WHERE deleted_at IS NULL;
CREATE INDEX consultation_appointments_center_status_idx
    ON consultation_appointments (center_id, status)
    WHERE deleted_at IS NULL;
CREATE INDEX consultation_appointments_staff_idx
    ON consultation_appointments
        (center_id, staff_user_id, scheduled_start)
    WHERE deleted_at IS NULL;
CREATE INDEX consultation_appointments_lead_idx
    ON consultation_appointments (center_id, lead_id)
    WHERE deleted_at IS NULL AND lead_id IS NOT NULL;

INSERT INTO permissions (code, description) VALUES
    ('appointments:read',
     'View consultation and trial-lesson appointments'),
    ('appointments:manage',
     'Create, reschedule, confirm, complete, mark no-show and cancel appointments')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r
JOIN permissions p ON p.code = 'appointments:read'
WHERE r.code IN (
    'SUPER_ADMIN', 'ACADEMIC_MANAGER',
    'CLASS_COORDINATOR', 'TEACHER')
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r
JOIN permissions p ON p.code = 'appointments:manage'
WHERE r.code IN (
    'SUPER_ADMIN', 'ACADEMIC_MANAGER',
    'CLASS_COORDINATOR')
ON CONFLICT DO NOTHING;
