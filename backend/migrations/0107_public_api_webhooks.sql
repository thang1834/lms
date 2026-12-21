-- Public API keys and outbound webhooks
-- (feature 49): each center issues API keys for
-- its own integrations (only the SHA-256 hash of
-- a key is stored; the full key is shown once at
-- creation and rotation), registers HTTPS webhook
-- endpoints subscribed to a fixed event catalog
-- (only the SHA-256 hash of the signing secret
-- is stored; the secret is shown once), and
-- queues signed webhook deliveries whose attempt
-- outcomes are recorded in the registry.
--
-- Boundary: this slice is the registry, the key
-- authentication seam (public ping and center
-- profile reads) and the delivery queue with
-- HMAC-SHA256 signatures. No outbound HTTP call
-- is made and no domain event is emitted
-- automatically yet: a future delivery worker
-- will claim queued deliveries, POST them and
-- record the outcome through the same lifecycle,
-- and domain modules will enqueue events when
-- the owner approves the event catalog. Payloads
-- are stored as queued (capped in the service)
-- so the worker can send exactly what was
-- signed; audit rows never carry key material,
-- signing secrets, endpoint URLs or payloads.
--
-- Assumptions pending the owner's word: key
-- scopes come from a fixed allowlist
-- (center:read, students:read, classes:read,
-- enrollments:read, billing:read), a key may
-- expire 1-365 days after issue or never,
-- rotation replaces the secret immediately,
-- revoked and expired keys stop authenticating
-- at once, webhook endpoints must be HTTPS,
-- events come from a fixed catalog, the signing
-- key is the hex SHA-256 of the shown-once
-- secret (so the secret itself is never stored),
-- a delivery is queued, then delivered, failed
-- or cancelled, failed deliveries may be
-- retried back to queued, and the roles below.
--
-- RBAC: `public_api:read` goes to SUPER_ADMIN
-- and ACADEMIC_MANAGER (list keys, endpoints,
-- deliveries and the summary); `public_api:manage`
-- goes to SUPER_ADMIN only (issue, rotate and
-- revoke keys; register, pause, resume and
-- rotate webhook endpoints; enqueue, cancel,
-- retry and record delivery attempts). Handlers
-- also require a matrix role plus a center
-- scope, so a custom role holding a permission
-- alone reaches nothing. PLATFORM_ADMIN receives
-- neither: keys and webhooks are tenant data.
CREATE TABLE api_keys (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    name TEXT NOT NULL
        CHECK (char_length(name) BETWEEN 1 AND 80),
    key_prefix TEXT NOT NULL
        CHECK (key_prefix ~ '^[0-9a-f]{8}$'),
    key_hash TEXT NOT NULL
        CHECK (key_hash ~ '^[0-9a-f]{64}$'),
    scopes TEXT NOT NULL
        CHECK (char_length(scopes) BETWEEN 1 AND 200),
    status TEXT NOT NULL DEFAULT 'active'
        CHECK (status IN ('active', 'revoked')),
    expires_at TIMESTAMPTZ,
    revoked_at TIMESTAMPTZ,
    last_used_at TIMESTAMPTZ,
    usage_count BIGINT NOT NULL DEFAULT 0
        CHECK (usage_count >= 0),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    CHECK ((status = 'revoked') = (revoked_at IS NOT NULL))
);
CREATE UNIQUE INDEX api_keys_prefix_live_idx
    ON api_keys (key_prefix)
    WHERE deleted_at IS NULL;
CREATE INDEX api_keys_center_status_idx
    ON api_keys (center_id, status, created_at DESC)
    WHERE deleted_at IS NULL;

CREATE TABLE webhook_endpoints (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    name TEXT NOT NULL
        CHECK (char_length(name) BETWEEN 1 AND 80),
    url TEXT NOT NULL
        CHECK (char_length(url) BETWEEN 12 AND 500
            AND url LIKE 'https://%'),
    secret_hash TEXT NOT NULL
        CHECK (secret_hash ~ '^[0-9a-f]{64}$'),
    events TEXT NOT NULL
        CHECK (char_length(events) BETWEEN 1 AND 300),
    status TEXT NOT NULL DEFAULT 'active'
        CHECK (status IN ('active', 'paused')),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id)
);
CREATE INDEX webhook_endpoints_center_status_idx
    ON webhook_endpoints (center_id, status, created_at DESC)
    WHERE deleted_at IS NULL;

CREATE TABLE webhook_deliveries (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    endpoint_id UUID NOT NULL,
    event_type TEXT NOT NULL
        CHECK (char_length(event_type) BETWEEN 1 AND 60),
    payload JSONB NOT NULL,
    signature TEXT NOT NULL
        CHECK (char_length(signature) BETWEEN 1 AND 120),
    status TEXT NOT NULL DEFAULT 'queued'
        CHECK (status IN (
            'queued', 'delivered', 'failed', 'cancelled')),
    attempt_count INTEGER NOT NULL DEFAULT 0
        CHECK (attempt_count BETWEEN 0 AND 100),
    last_status_code INTEGER
        CHECK (last_status_code IS NULL
            OR last_status_code BETWEEN 100 AND 599),
    last_error TEXT
        CHECK (last_error IS NULL
            OR char_length(last_error) BETWEEN 1 AND 500),
    delivered_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    FOREIGN KEY (endpoint_id, center_id)
        REFERENCES webhook_endpoints (id, center_id),
    CHECK ((status = 'delivered')
            = (delivered_at IS NOT NULL))
);
CREATE INDEX webhook_deliveries_center_status_idx
    ON webhook_deliveries (center_id, status, created_at DESC)
    WHERE deleted_at IS NULL;
CREATE INDEX webhook_deliveries_endpoint_idx
    ON webhook_deliveries (endpoint_id, created_at DESC)
    WHERE deleted_at IS NULL;

INSERT INTO permissions (code, description) VALUES
    ('public_api:read',
     'Read the center API keys, webhook endpoints, webhook deliveries and public API summary'),
    ('public_api:manage',
     'Issue, rotate and revoke center API keys; register, pause, resume and rotate webhook endpoints; enqueue and manage webhook deliveries')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r
JOIN permissions p ON p.code = 'public_api:read'
WHERE r.code IN ('SUPER_ADMIN', 'ACADEMIC_MANAGER')
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r
JOIN permissions p ON p.code = 'public_api:manage'
WHERE r.code IN ('SUPER_ADMIN')
ON CONFLICT DO NOTHING;
