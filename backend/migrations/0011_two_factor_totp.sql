-- Two-factor authentication with TOTP (GD1, feature 40; security rules,
-- section 3.3): an account owner enrolls an authenticator app from a
-- signed-in session (setup stores a pending secret, confirm proves
-- possession of the app before anything is enforced), and sign-in for an
-- enrolled account then needs a second step. The TOTP secret must be
-- recoverable to verify future codes, so it is stored encrypted with
-- AES-256-GCM under the server-side TOTP_ENCRYPTION_KEY and bound to the
-- user id as authenticated data -- never in plain text, never logged.
-- last_used_counter persists the newest accepted code period so a code
-- cannot be replayed inside the clock-drift window. Disabling deletes
-- the row after password + current-code proof.
CREATE TABLE user_two_factor (
    user_id UUID PRIMARY KEY REFERENCES users(id) ON DELETE CASCADE,
    -- Encrypted secret of the pending enrollment, awaiting confirmation.
    pending_secret_ciphertext TEXT,
    -- Encrypted secret in force; set only by a successful confirmation.
    secret_ciphertext TEXT,
    enabled_at TIMESTAMPTZ,
    last_used_counter BIGINT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    CHECK (pending_secret_ciphertext IS NOT NULL OR secret_ciphertext IS NOT NULL),
    CHECK ((secret_ciphertext IS NULL) = (enabled_at IS NULL))
);

-- Short-lived second-step sign-in challenges: a correct password for an
-- enrolled account issues no session, only one of these (5 minutes,
-- single use, attempt-limited), and presenting a valid TOTP code with
-- it completes sign-in for the device type named at password time.
-- Only a peppered, purpose-bound hash of the challenge token is stored,
-- like every other one-time code; issuing a new challenge revokes the
-- account's earlier unused ones.
CREATE TABLE two_factor_challenges (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    user_id UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    device_type TEXT NOT NULL CHECK (device_type IN ('mobile', 'tablet', 'pc')),
    challenge_hash TEXT NOT NULL UNIQUE,
    expires_at TIMESTAMPTZ NOT NULL,
    used_at TIMESTAMPTZ,
    revoked_at TIMESTAMPTZ,
    attempt_count INTEGER NOT NULL DEFAULT 0,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX two_factor_challenges_user_live_idx
    ON two_factor_challenges (user_id)
    WHERE used_at IS NULL AND revoked_at IS NULL;
