-- Login history (feature 40): the own-account sign-in history reads
-- audit_logs by actor and action, newest first, so index that exact
-- access path instead of scanning the whole audit trail.
CREATE INDEX idx_audit_logs_actor_action_created
    ON audit_logs (actor_user_id, action, created_at DESC, id DESC);
