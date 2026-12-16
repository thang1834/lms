-- Platform administration and service plans (feature 91, issue #77).
--
-- The platform operator (the company selling the software) is a separate
-- layer above the eight in-center roles: a system PLATFORM_ADMIN role
-- held only by accounts with center_id IS NULL. Its permissions cover
-- service plans and tenant lifecycle only -- deliberately no users:*,
-- audit-logs:read or website-settings:update grant, so platform access
-- never silently becomes access to a tenant's business data. Temporary
-- support access to tenant data is a later, separately audited slice.
CREATE TABLE service_plans (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    code TEXT NOT NULL UNIQUE,
    name TEXT NOT NULL,
    -- Monthly price in VND; NULL means "contact sales" (enterprise).
    monthly_price_vnd BIGINT CHECK (monthly_price_vnd IS NULL OR monthly_price_vnd >= 0),
    -- NULL limit means unlimited for that dimension.
    max_active_students INTEGER CHECK (max_active_students IS NULL OR max_active_students > 0),
    max_campuses INTEGER CHECK (max_campuses IS NULL OR max_campuses > 0),
    storage_limit_gb INTEGER CHECK (storage_limit_gb IS NULL OR storage_limit_gb > 0),
    -- Feature flags as a flat object of booleans, validated by the API.
    features JSONB NOT NULL DEFAULT '{}',
    trial_days INTEGER NOT NULL DEFAULT 14 CHECK (trial_days BETWEEN 0 AND 365),
    is_active BOOLEAN NOT NULL DEFAULT true,
    sort_order INTEGER NOT NULL DEFAULT 0,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

-- Tenant lifecycle on centers: plan assignment plus trial/subscription
-- deadlines. Status keeps the 0001 column ('trial' default) and gains a
-- check so direct SQL writes stay inside the lifecycle states.
ALTER TABLE centers
    ADD COLUMN service_plan_id UUID REFERENCES service_plans(id),
    ADD COLUMN trial_ends_at TIMESTAMPTZ,
    ADD COLUMN subscription_expires_at TIMESTAMPTZ,
    ADD COLUMN updated_at TIMESTAMPTZ NOT NULL DEFAULT now();
UPDATE centers SET status = 'trial'
WHERE status NOT IN ('trial', 'active', 'locked');
ALTER TABLE centers
    ADD CONSTRAINT centers_status_check
    CHECK (status IN ('trial', 'active', 'locked'));
CREATE INDEX centers_service_plan_idx ON centers (service_plan_id);

-- Sample plans from the product docs. Seed data only: the business edits
-- names, prices and limits through the platform API, and ON CONFLICT DO
-- NOTHING keeps those edits when the migration set is replayed on a
-- fresh database that already carries them. No logic keys off the code.
INSERT INTO service_plans
    (code, name, monthly_price_vnd, max_active_students, max_campuses,
     storage_limit_gb, features, trial_days, sort_order)
VALUES
    ('starter', 'Khởi đầu', 299000, 100, 1, 5,
     '{"core": true}', 14, 1),
    ('growth', 'Tăng trưởng', 599000, 300, 3, 20,
     '{"core": true, "crm": true, "reports": true, "zalo_oa": true}', 14, 2),
    ('professional', 'Chuyên nghiệp', 999000, 1000, 10, 100,
     '{"core": true, "crm": true, "reports": true, "zalo_oa": true, "api": true, "webhooks": true}', 14, 3),
    ('enterprise', 'Doanh nghiệp', NULL, NULL, NULL, NULL,
     '{"core": true, "crm": true, "reports": true, "zalo_oa": true, "api": true, "webhooks": true}', 14, 4)
ON CONFLICT (code) DO NOTHING;

INSERT INTO roles (center_id, code, name)
SELECT NULL, 'PLATFORM_ADMIN', 'Quản trị nền tảng'
WHERE NOT EXISTS (
    SELECT 1 FROM roles r WHERE r.center_id IS NULL AND r.code = 'PLATFORM_ADMIN'
);

INSERT INTO permissions (code, description) VALUES
    ('service-plans:read', 'List service plans'),
    ('service-plans:create', 'Create service plans'),
    ('service-plans:update', 'Update service plans'),
    ('centers:read', 'List tenant centers'),
    ('centers:create', 'Create tenant centers'),
    ('centers:update', 'Update tenant lifecycle, plan and renewal')
ON CONFLICT (code) DO NOTHING;

-- Platform permissions go to PLATFORM_ADMIN only. In-center SUPER_ADMIN
-- deliberately receives none of them: tenant lifecycle is the platform
-- operator's job, not a center admin's.
INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code = 'PLATFORM_ADMIN' AND r.center_id IS NULL
    AND p.code IN (
        'service-plans:read', 'service-plans:create', 'service-plans:update',
        'centers:read', 'centers:create', 'centers:update',
        'auth:login', 'auth:refresh', 'auth:logout',
        'profile:read', 'profile:update', 'profile:change-password'
    )
ON CONFLICT DO NOTHING;
