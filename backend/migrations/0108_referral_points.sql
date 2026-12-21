-- Referral and loyalty points (feature 68): each
-- center configures its own referral program
-- (points for the referrer and the referred
-- member, the VND value of one point, redemption
-- floors and ceilings, point expiry and a monthly
-- per-code referral cap), issues referral codes
-- to members, records referrals through a
-- pending/qualified/rewarded lifecycle, and keeps
-- a points ledger with per-member balances and a
-- redemption registry.
--
-- Boundary: this slice is the in-center program
-- registry and ledger. Points are never applied
-- to a real invoice, payment or discount by this
-- slice: an approved redemption records the VND
-- value the points were worth under the settings
-- at approval time and applying it only stamps
-- the registry row, so billing integration stays
-- a follow-up once the owner fixes the money
-- rules. No notification is sent and members are
-- identified by free-text name plus an optional
-- member code (no foreign key to student or
-- parent accounts yet), the same identity seam
-- the student-care slice uses. Audit rows carry
-- statuses, point counts and values only -- never
-- member names, codes or notes.
--
-- Anti-fraud rules in the service: a member
-- cannot refer themselves (same normalized name
-- or member code), one live referral per referred
-- member per center, codes can pause, expire,
-- exhaust a use cap and hit a monthly referral
-- cap, balances never go negative, pending
-- redemptions reserve against the balance, and
-- manual point adjustments require a reason.
--
-- Assumptions pending the owner's word: the
-- defaults below (100 points to the referrer, 50
-- to the referred member, 1 point = 1,000 VND,
-- redeem at least 100 and at most 10,000 points
-- per request, points expire after 365 days, at
-- most 20 referrals per code per month), the
-- lifecycles, and the roles below. Every money
-- figure is center-configurable; none of it
-- touches a real invoice yet.
--
-- RBAC: `loyalty:read` goes to SUPER_ADMIN,
-- ACADEMIC_MANAGER and CLASS_COORDINATOR (read
-- settings, codes, referrals, accounts, entries,
-- redemptions and the summary); `loyalty:manage`
-- goes to SUPER_ADMIN and ACADEMIC_MANAGER
-- (change settings, issue/pause/resume/revoke
-- codes, record and move referrals, adjust
-- points, decide redemptions). Handlers also
-- require a matrix role plus a center scope, so
-- a custom role holding a permission alone
-- reaches nothing. PLATFORM_ADMIN receives
-- neither: points are tenant data.
CREATE TABLE loyalty_settings (
    center_id UUID PRIMARY KEY REFERENCES centers(id),
    enabled BOOLEAN NOT NULL DEFAULT TRUE,
    referrer_points INTEGER NOT NULL DEFAULT 100
        CHECK (referrer_points BETWEEN 0 AND 100000),
    referee_points INTEGER NOT NULL DEFAULT 50
        CHECK (referee_points BETWEEN 0 AND 100000),
    point_value_vnd BIGINT NOT NULL DEFAULT 1000
        CHECK (point_value_vnd BETWEEN 1 AND 1000000),
    min_redeem_points INTEGER NOT NULL DEFAULT 100
        CHECK (min_redeem_points BETWEEN 1 AND 100000),
    max_redeem_points INTEGER NOT NULL DEFAULT 10000
        CHECK (max_redeem_points BETWEEN 1 AND 1000000),
    points_expiry_days INTEGER DEFAULT 365
        CHECK (points_expiry_days IS NULL
            OR points_expiry_days BETWEEN 30 AND 1825),
    monthly_referral_cap INTEGER NOT NULL DEFAULT 20
        CHECK (monthly_referral_cap BETWEEN 1 AND 1000),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    CHECK (max_redeem_points >= min_redeem_points)
);

CREATE TABLE referral_codes (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    owner_name TEXT NOT NULL
        CHECK (char_length(owner_name) BETWEEN 1 AND 120),
    owner_code TEXT
        CHECK (owner_code IS NULL
            OR char_length(owner_code) BETWEEN 1 AND 40),
    owner_key TEXT NOT NULL
        CHECK (char_length(owner_key) BETWEEN 1 AND 200),
    code TEXT NOT NULL
        CHECK (code ~ '^[A-Z0-9][A-Z0-9-]{3,31}$'),
    status TEXT NOT NULL DEFAULT 'active'
        CHECK (status IN ('active', 'paused', 'revoked')),
    max_uses INTEGER
        CHECK (max_uses IS NULL
            OR max_uses BETWEEN 1 AND 100000),
    usage_count INTEGER NOT NULL DEFAULT 0
        CHECK (usage_count >= 0),
    expires_at TIMESTAMPTZ,
    revoked_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    CHECK ((status = 'revoked') = (revoked_at IS NOT NULL))
);
CREATE UNIQUE INDEX referral_codes_code_live_idx
    ON referral_codes (center_id, code)
    WHERE deleted_at IS NULL;
CREATE INDEX referral_codes_center_status_idx
    ON referral_codes (center_id, status, created_at DESC)
    WHERE deleted_at IS NULL;

CREATE TABLE referrals (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    code_id UUID NOT NULL,
    referrer_name TEXT NOT NULL
        CHECK (char_length(referrer_name) BETWEEN 1 AND 120),
    referrer_code TEXT
        CHECK (referrer_code IS NULL
            OR char_length(referrer_code) BETWEEN 1 AND 40),
    referrer_key TEXT NOT NULL
        CHECK (char_length(referrer_key) BETWEEN 1 AND 200),
    referee_name TEXT NOT NULL
        CHECK (char_length(referee_name) BETWEEN 1 AND 120),
    referee_code TEXT
        CHECK (referee_code IS NULL
            OR char_length(referee_code) BETWEEN 1 AND 40),
    referee_key TEXT NOT NULL
        CHECK (char_length(referee_key) BETWEEN 1 AND 200),
    status TEXT NOT NULL DEFAULT 'pending'
        CHECK (status IN (
            'pending', 'qualified', 'rewarded',
            'rejected', 'cancelled')),
    referrer_points INTEGER NOT NULL DEFAULT 0
        CHECK (referrer_points BETWEEN 0 AND 100000),
    referee_points INTEGER NOT NULL DEFAULT 0
        CHECK (referee_points BETWEEN 0 AND 100000),
    note TEXT
        CHECK (note IS NULL
            OR char_length(note) BETWEEN 1 AND 500),
    qualified_at TIMESTAMPTZ,
    rewarded_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    FOREIGN KEY (code_id, center_id)
        REFERENCES referral_codes (id, center_id),
    CHECK (referrer_key <> referee_key),
    CHECK ((status = 'rewarded') = (rewarded_at IS NOT NULL))
);
CREATE UNIQUE INDEX referrals_referee_live_idx
    ON referrals (center_id, referee_key)
    WHERE deleted_at IS NULL
      AND status IN ('pending', 'qualified', 'rewarded');
CREATE INDEX referrals_center_status_idx
    ON referrals (center_id, status, created_at DESC)
    WHERE deleted_at IS NULL;
CREATE INDEX referrals_code_idx
    ON referrals (code_id, created_at DESC)
    WHERE deleted_at IS NULL;

CREATE TABLE point_accounts (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    member_name TEXT NOT NULL
        CHECK (char_length(member_name) BETWEEN 1 AND 120),
    member_code TEXT
        CHECK (member_code IS NULL
            OR char_length(member_code) BETWEEN 1 AND 40),
    member_key TEXT NOT NULL
        CHECK (char_length(member_key) BETWEEN 1 AND 200),
    balance INTEGER NOT NULL DEFAULT 0
        CHECK (balance >= 0),
    lifetime_earned INTEGER NOT NULL DEFAULT 0
        CHECK (lifetime_earned >= 0),
    lifetime_redeemed INTEGER NOT NULL DEFAULT 0
        CHECK (lifetime_redeemed >= 0),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (id, center_id)
);
CREATE UNIQUE INDEX point_accounts_member_idx
    ON point_accounts (center_id, member_key);
CREATE INDEX point_accounts_center_balance_idx
    ON point_accounts (center_id, balance DESC);

CREATE TABLE point_entries (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    account_id UUID NOT NULL,
    member_name TEXT NOT NULL
        CHECK (char_length(member_name) BETWEEN 1 AND 120),
    member_code TEXT
        CHECK (member_code IS NULL
            OR char_length(member_code) BETWEEN 1 AND 40),
    member_key TEXT NOT NULL
        CHECK (char_length(member_key) BETWEEN 1 AND 200),
    entry_type TEXT NOT NULL
        CHECK (entry_type IN (
            'earn', 'redeem', 'adjust', 'expire')),
    points INTEGER NOT NULL
        CHECK (points <> 0
            AND points BETWEEN -1000000 AND 1000000),
    balance_after INTEGER NOT NULL
        CHECK (balance_after >= 0),
    source_type TEXT NOT NULL
        CHECK (source_type IN (
            'referral', 'manual', 'redemption')),
    source_id UUID,
    reason TEXT
        CHECK (reason IS NULL
            OR char_length(reason) BETWEEN 1 AND 500),
    expires_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    FOREIGN KEY (account_id, center_id)
        REFERENCES point_accounts (id, center_id)
);
CREATE INDEX point_entries_center_member_idx
    ON point_entries (center_id, member_key, created_at DESC);
CREATE INDEX point_entries_center_type_idx
    ON point_entries (center_id, entry_type, created_at DESC);

CREATE TABLE point_redemptions (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    account_id UUID NOT NULL,
    member_name TEXT NOT NULL
        CHECK (char_length(member_name) BETWEEN 1 AND 120),
    member_code TEXT
        CHECK (member_code IS NULL
            OR char_length(member_code) BETWEEN 1 AND 40),
    member_key TEXT NOT NULL
        CHECK (char_length(member_key) BETWEEN 1 AND 200),
    points INTEGER NOT NULL
        CHECK (points BETWEEN 1 AND 1000000),
    value_vnd BIGINT NOT NULL DEFAULT 0
        CHECK (value_vnd >= 0),
    status TEXT NOT NULL DEFAULT 'requested'
        CHECK (status IN (
            'requested', 'approved', 'applied',
            'rejected', 'cancelled')),
    note TEXT
        CHECK (note IS NULL
            OR char_length(note) BETWEEN 1 AND 500),
    decided_at TIMESTAMPTZ,
    applied_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    FOREIGN KEY (account_id, center_id)
        REFERENCES point_accounts (id, center_id),
    CHECK ((status = 'applied') = (applied_at IS NOT NULL))
);
CREATE INDEX point_redemptions_center_status_idx
    ON point_redemptions (center_id, status, created_at DESC)
    WHERE deleted_at IS NULL;
CREATE INDEX point_redemptions_member_idx
    ON point_redemptions (center_id, member_key, created_at DESC)
    WHERE deleted_at IS NULL;

INSERT INTO permissions (code, description) VALUES
    ('loyalty:read',
     'Read the center referral program settings, codes, referrals, point accounts, ledger entries, redemptions and summary'),
    ('loyalty:manage',
     'Change referral program settings; issue, pause, resume and revoke referral codes; record and move referrals; adjust points; decide point redemptions')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r
JOIN permissions p ON p.code = 'loyalty:read'
WHERE r.code IN (
    'SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR')
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r
JOIN permissions p ON p.code = 'loyalty:manage'
WHERE r.code IN ('SUPER_ADMIN', 'ACADEMIC_MANAGER')
ON CONFLICT DO NOTHING;
