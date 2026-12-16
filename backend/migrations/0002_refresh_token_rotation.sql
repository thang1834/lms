-- Refresh token rotation: keep the previous token hash so replaying a
-- rotated-out token is detected as reuse (revoke the whole session family)
-- instead of looking like an unknown token. Lookups by token hash get
-- indexes because every refresh/logout hits them.
ALTER TABLE sessions ADD COLUMN previous_refresh_token_hash TEXT;
CREATE INDEX sessions_refresh_token_hash_idx ON sessions (refresh_token_hash);
CREATE INDEX sessions_previous_refresh_token_hash_idx
    ON sessions (previous_refresh_token_hash);
CREATE INDEX sessions_user_device_idx ON sessions (user_id, device_type);
