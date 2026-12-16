-- Admin password reset (API specification, section 2.14): the temporary
-- password an admin sets must be replaced by the account owner at the next
-- sign-in. The flag lives on the account so login/profile responses can
-- force the change and permission-gated endpoints can refuse until the
-- owner chooses their own password; a self-service change clears it.
ALTER TABLE users
    ADD COLUMN must_change_password BOOLEAN NOT NULL DEFAULT false;
