-- Self-service password reset codes (GĐ1, API specification 2.1): the
-- account owner requests a one-time code via forgot-password and trades
-- it for a new password via reset-password. Only a peppered,
-- purpose-bound hash of the code is stored (security rules: one-time
-- codes are hashed, short-lived, single-use, never logged); requesting
-- a new code revokes every still-unused code for the account, so at
-- most one code is live at a time. The plain code is never returned by
-- the public endpoint; it reaches the owner only through the delivery
-- channel (email/Zalo), which is still pending.
CREATE TABLE password_reset_codes (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    user_id UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    code_hash TEXT NOT NULL UNIQUE,
    expires_at TIMESTAMPTZ NOT NULL,
    used_at TIMESTAMPTZ,
    revoked_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX password_reset_codes_user_live_idx
    ON password_reset_codes (user_id)
    WHERE used_at IS NULL AND revoked_at IS NULL;
CREATE INDEX password_reset_codes_user_created_idx
    ON password_reset_codes (user_id, created_at);
