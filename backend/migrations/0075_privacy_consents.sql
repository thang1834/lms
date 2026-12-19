-- Privacy consent registry (phase 1, feature 41):
-- one row per consent decision for one student and one
-- purpose, recorded by staff from the channel where the
-- student or guardian actually agreed (in app, paper
-- form, training contract, or an import record that
-- carries its own consent basis). Purposes are separate
-- scopes -- training operations, notifications, media,
-- marketing, AI processing and third-party sharing are
-- never one blanket consent (privacy-and-compliance.md
-- sections 1 and 3). Revoking flips the live row to
-- `revoked` with the time and an optional reason;
-- granting again after a revoke inserts a new history
-- row, so the full grant/revoke trail stays readable.
-- The partial unique index keeps at most one currently
-- granted row per (center, student, purpose).
--
-- Boundary, stated plainly: this slice records consent
-- only. It does not by itself block media publishing,
-- marketing sends, AI processing or third-party sharing
-- in other modules yet, it is not legal advice, and it
-- decides no retention period (privacy-and-compliance.md
-- section 4 stays an open owner/legal decision).
--
-- Assumptions pending the owner's word: the six purposes
-- and four sources below, staff (not the student or
-- parent) record grants and revocations in this slice
-- while self-service in-app consent is a later UI slice,
-- and a named guardian must already be linked to the
-- student through an active parent_student_links row.
--
-- RBAC: `privacy-consents:manage` (record a grant,
-- record a revoke, read the center summary) goes to
-- SUPER_ADMIN, ACADEMIC_MANAGER and CLASS_COORDINATOR;
-- `privacy-consents:read` (list) goes to those three
-- center-wide plus STUDENT (own records only) and
-- PARENT (actively linked children only), narrowed in
-- the query. Teachers receive nothing: consent records
-- are family data, not class data.
CREATE TABLE privacy_consents (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    -- The data subject. The handler checks the account is
    -- an active STUDENT of this center (users has no
    -- (id, center_id) unique key because platform
    -- accounts carry no center).
    student_user_id UUID NOT NULL REFERENCES users(id),
    -- The consenting guardian for a minor learner, when
    -- the consent came from one; NULL when an adult
    -- student consented for themselves. The handler
    -- checks an active PARENT of this center with an
    -- active parent_student_links row to the student.
    guardian_user_id UUID REFERENCES users(id),
    CHECK (guardian_user_id IS NULL
        OR guardian_user_id <> student_user_id),
    purpose TEXT NOT NULL
        CHECK (purpose IN (
            'training_operations', 'notifications', 'media',
            'marketing', 'ai_processing',
            'third_party_sharing')),
    status TEXT NOT NULL DEFAULT 'granted'
        CHECK (status IN ('granted', 'revoked')),
    source TEXT NOT NULL
        CHECK (source IN (
            'in_app', 'paper_form', 'contract',
            'import_record')),
    -- Version of the published privacy policy / terms the
    -- consent was given against; always recorded so a
    -- later policy change can be told apart from the
    -- consent actually given.
    policy_version TEXT NOT NULL
        CHECK (char_length(policy_version) BETWEEN 1 AND 50),
    granted_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    revoked_at TIMESTAMPTZ,
    revoke_reason TEXT
        CHECK (revoke_reason IS NULL
            OR char_length(revoke_reason) BETWEEN 1 AND 500),
    CHECK ((status = 'granted') = (revoked_at IS NULL)),
    CHECK (status = 'revoked' OR revoke_reason IS NULL),
    CHECK (revoked_at IS NULL OR revoked_at >= granted_at),
    -- Staff account that recorded the grant; the revoke
    -- actor lands in updated_by and the audit log.
    recorded_by UUID REFERENCES users(id),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id)
);
-- Consent board: records of the center by purpose/status.
CREATE INDEX privacy_consents_center_purpose_status_live_idx
    ON privacy_consents (center_id, purpose, status)
    WHERE deleted_at IS NULL;
-- One student's consent history, newest first.
CREATE INDEX privacy_consents_center_student_live_idx
    ON privacy_consents (center_id, student_user_id, granted_at)
    WHERE deleted_at IS NULL;
-- At most one currently granted consent per student and
-- purpose; revoked history rows never block a re-grant.
CREATE UNIQUE INDEX privacy_consents_student_purpose_granted_idx
    ON privacy_consents (center_id, student_user_id, purpose)
    WHERE deleted_at IS NULL AND status = 'granted';

INSERT INTO permissions (code, description) VALUES
    ('privacy-consents:read',
     'View privacy consent records (managers center-wide, students own, parents linked children)'),
    ('privacy-consents:manage',
     'Record privacy consent grants and revocations and view the consent summary')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN ('SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR')
    AND p.code IN ('privacy-consents:read', 'privacy-consents:manage')
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN ('STUDENT', 'PARENT')
    AND p.code = 'privacy-consents:read'
ON CONFLICT DO NOTHING;
