-- CAPTCHA and exam-entry OTP anti-abuse controls
-- (phase 9, feature 102, issue #174): a per-center policy
-- (default fully off) can require a CAPTCHA challenge on
-- self-registration and on abnormal sign-in (repeated
-- failures for the attempted identity), and an OTP
-- verification step before a student starts an important
-- exam (midterm / final_module quizzes).
--
-- Provider adapter: `captcha_provider` selects the adapter
-- ('local' arithmetic challenge served by this backend, or
-- 'external' for a hosted provider such as Turnstile /
-- hCaptcha once the owner picks one and supplies its secret
-- via CAPTCHA_PROVIDER_SECRET). FAIL-OPEN is a hard rule of
-- the feature: when the configured provider is unavailable
-- (external selected but no secret configured, provider
-- error), the challenge is waived instead of blocking real
-- users, and the waiver is audit-logged where an actor
-- exists. No provider credentials exist yet, so 'local' is
-- the only working adapter in this slice.
--
-- Safe defaults: no policy row exists until SUPER_ADMIN
-- saves one, and every switch defaults off, so shipping
-- this slice cannot change existing register/login/exam
-- flows. The exam OTP code itself is only ever stored as a
-- peppered, account-and-quiz-bound hash; the plain code
-- leaves through the delivery seam (email/Zalo/SMS channel
-- still an owner decision), never in an API response.
--
-- Same tenant rules as the earlier slices (ADR-0011):
-- center_id on every business row, the six ADR-0005 audit
-- fields plus soft delete on the policy. The two ephemeral
-- code tables follow the registration_otp_codes /
-- login_throttles precedent (operational, short-lived rows
-- keyed to an identity, not audit history) but still carry
-- center_id where a center is known; CAPTCHA challenges are
-- keyed by a hash of the attempted identity (purpose +
-- email + center slug) so unknown emails behave exactly
-- like real accounts and existence never leaks. The exam
-- OTP quiz reference is composite (quiz_id, center_id) so
-- a code can never bind to another center's quiz.
--
-- RBAC: `anti-abuse:read` (own center policy) goes to every
-- tenant role; `anti-abuse:manage` (policy switches) to
-- SUPER_ADMIN only; `exam-otp:request`/`exam-otp:verify`
-- to STUDENT (the issue role entering an important exam).
-- The CAPTCHA challenge endpoint is public (guest
-- registering / signing in), rate-limited with the other
-- sensitive auth endpoints. PLATFORM_ADMIN receives none
-- of these: anti-abuse policy is tenant business data.
CREATE TABLE anti_abuse_policies (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    -- Master switch for CAPTCHA on register/abnormal login.
    captcha_enabled BOOLEAN NOT NULL DEFAULT FALSE,
    -- Adapter selection: 'local' arithmetic challenge, or
    -- 'external' hosted provider (needs the deployment
    -- secret; without it the adapter is unavailable and
    -- challenges fail open).
    captcha_provider TEXT NOT NULL DEFAULT 'local'
        CHECK (captcha_provider IN ('local', 'external')),
    -- Require the challenge on every self-registration.
    captcha_on_register BOOLEAN NOT NULL DEFAULT FALSE,
    -- Require the challenge at sign-in once the attempted
    -- identity has this many recent failures (abnormal
    -- login); below it, sign-in is untouched.
    captcha_login_failure_threshold INTEGER NOT NULL DEFAULT 3
        CHECK (captcha_login_failure_threshold BETWEEN 1 AND 20),
    -- Require OTP verification before starting an important
    -- exam (midterm / final_module); quick practice quizzes
    -- are never gated.
    exam_otp_enabled BOOLEAN NOT NULL DEFAULT FALSE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id)
);
CREATE UNIQUE INDEX anti_abuse_policies_center_live_idx
    ON anti_abuse_policies (center_id)
    WHERE deleted_at IS NULL;

CREATE TABLE captcha_challenges (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    -- Resolved center when the slug/single-center rule
    -- identifies one; NULL only when it cannot, in which
    -- case no challenge is required either (fail-open).
    center_id UUID REFERENCES centers(id),
    purpose TEXT NOT NULL
        CHECK (purpose IN ('register', 'login')),
    -- SHA-256 hex of purpose + normalized email + center
    -- slug: binds the challenge to the attempted identity
    -- without storing the email again.
    identity_hash TEXT NOT NULL
        CHECK (identity_hash ~ '^[0-9a-f]{64}$'),
    provider TEXT NOT NULL
        CHECK (provider IN ('local', 'external')),
    -- Peppered hash of the expected answer; the plain
    -- answer is never stored.
    answer_hash TEXT NOT NULL,
    attempt_count INTEGER NOT NULL DEFAULT 0,
    expires_at TIMESTAMPTZ NOT NULL,
    consumed_at TIMESTAMPTZ,
    revoked_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (id, center_id)
);
CREATE INDEX captcha_challenges_identity_idx
    ON captcha_challenges (identity_hash, created_at DESC)
    WHERE consumed_at IS NULL AND revoked_at IS NULL;

CREATE TABLE exam_otp_codes (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    user_id UUID NOT NULL REFERENCES users(id),
    quiz_id UUID NOT NULL,
    -- Peppered hash bound to account + quiz; the plain
    -- 6-digit code only leaves through the delivery seam.
    code_hash TEXT NOT NULL,
    -- Delivery channel label ('email' until the owner picks
    -- SMS/Zalo/email provider credentials).
    channel TEXT NOT NULL DEFAULT 'email'
        CHECK (channel IN ('email', 'sms', 'zalo')),
    attempt_count INTEGER NOT NULL DEFAULT 0,
    expires_at TIMESTAMPTZ NOT NULL,
    -- Set when the student proves the code; starting the
    -- exam consumes the verified code exactly once.
    verified_at TIMESTAMPTZ,
    consumed_at TIMESTAMPTZ,
    revoked_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    FOREIGN KEY (quiz_id, center_id)
        REFERENCES quizzes(id, center_id)
);
CREATE INDEX exam_otp_codes_student_quiz_idx
    ON exam_otp_codes (center_id, user_id, quiz_id, created_at DESC)
    WHERE deleted_at IS NULL;

INSERT INTO permissions (code, description) VALUES
    ('anti-abuse:read', 'Read the center CAPTCHA/exam OTP policy'),
    ('anti-abuse:manage',
     'Configure CAPTCHA and exam OTP anti-abuse policy'),
    ('exam-otp:request', 'Request an OTP before an important exam'),
    ('exam-otp:verify', 'Verify the OTP before an important exam')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN ('SUPER_ADMIN', 'ACADEMIC_MANAGER',
                 'CLASS_COORDINATOR', 'TEACHER', 'TA',
                 'EXAMINER', 'STUDENT', 'PARENT')
    AND p.code = 'anti-abuse:read'
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code = 'SUPER_ADMIN'
    AND p.code = 'anti-abuse:manage'
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code = 'STUDENT'
    AND p.code IN ('exam-otp:request', 'exam-otp:verify')
ON CONFLICT DO NOTHING;
