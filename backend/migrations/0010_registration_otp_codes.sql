-- Self-service registration OTP codes (GD1, API specification 2.1): a
-- student/parent registers with email, full name and their own password;
-- the account stays in status 'pending_verification' (login refuses it
-- with ACCOUNT_INACTIVE) until the owner proves control of the email by
-- presenting the 6-digit one-time code via verify-otp. Only a peppered,
-- purpose- and account-bound hash of the code is stored (security rules:
-- one-time codes are hashed, short-lived, single-use, never logged);
-- issuing a new code revokes every still-unused code for the account,
-- so at most one code is live at a time. Wrong guesses are counted
-- atomically in attempt_count and the code is revoked at the attempt
-- limit, because a 6-digit code has too little entropy to rely on the
-- hash alone. The plain code is never returned by the public register
-- response; it reaches the owner only through the delivery channel
-- (email/Zalo), which is still pending.
CREATE TABLE registration_otp_codes (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    user_id UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    code_hash TEXT NOT NULL UNIQUE,
    expires_at TIMESTAMPTZ NOT NULL,
    used_at TIMESTAMPTZ,
    revoked_at TIMESTAMPTZ,
    attempt_count INTEGER NOT NULL DEFAULT 0,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX registration_otp_codes_user_live_idx
    ON registration_otp_codes (user_id)
    WHERE used_at IS NULL AND revoked_at IS NULL;
CREATE INDEX registration_otp_codes_user_created_idx
    ON registration_otp_codes (user_id, created_at);
