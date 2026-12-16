-- Account activation invites (GĐ1, API specification 2.1/2.14): an admin
-- issues a one-time activation code so the account owner sets their own
-- first password instead of keeping an admin-chosen one. Only a peppered
-- hash of the code is stored (security rules: one-time codes are hashed,
-- short-lived, single-use, never logged); re-inviting revokes every
-- still-unused code for the account, so at most one code is live at a
-- time. The plain code is returned to the inviting admin exactly once
-- until the email/Zalo delivery channel lands.
CREATE TABLE account_invites (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    user_id UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    code_hash TEXT NOT NULL UNIQUE,
    expires_at TIMESTAMPTZ NOT NULL,
    used_at TIMESTAMPTZ,
    revoked_at TIMESTAMPTZ,
    created_by UUID REFERENCES users(id),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX account_invites_user_live_idx
    ON account_invites (user_id)
    WHERE used_at IS NULL AND revoked_at IS NULL;
