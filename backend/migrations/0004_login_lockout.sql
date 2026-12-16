-- Login lockout counters, keyed by the attempted identity (normalized
-- email + center slug, empty slug when the client sent none) instead of a
-- users row. Unknown or ambiguous emails therefore throttle exactly like
-- real accounts, so the lockout response cannot be used to probe whether
-- an account exists. Rows are operational counters, not audit history:
-- a successful login deletes the row, and failures older than the lockout
-- window stop counting (handled in the login handler's upsert).
CREATE TABLE login_throttles (
    email TEXT NOT NULL,
    center_slug TEXT NOT NULL DEFAULT '',
    failed_attempts INTEGER NOT NULL DEFAULT 0,
    locked_until TIMESTAMPTZ,
    last_failed_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (email, center_slug)
);
