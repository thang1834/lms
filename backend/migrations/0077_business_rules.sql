-- Business rule configuration registry (phase 1,
-- feature 53): one center-scoped business_rules row per
-- named operational rule the center configures for
-- itself -- attendance thresholds, billing windows,
-- enrollment cut-offs, grading scales, notification
-- timing or a general switch -- with a fixed category, a
-- fixed value type (boolean, integer, decimal, string or
-- json) and the value stored as canonical text the
-- handler validated against that type (integer/decimal
-- parse, boolean true/false, bounded string, bounded
-- parseable json). The rule key is snake_case and unique
-- among the center's live rows, so the effective lookup
-- by key is never ambiguous; turning a rule off
-- (is_active = false) keeps the row and its history
-- instead of deleting it.
--
-- Boundary, stated plainly: this slice is the registry
-- only. Other modules do NOT yet read these rules to
-- change their behaviour -- wiring each module to its
-- rules is a later slice per module -- and a rule value
-- is configuration, never a secret: the handler refuses
-- credential-bearing URLs and secret-looking text, so
-- tokens and passwords stay in the secret store.
--
-- Assumptions pending the owner's word: the six
-- categories, the five value types, the role grants
-- (read/manage for SUPER_ADMIN and ACADEMIC_MANAGER
-- only), rule key/category/value type being immutable
-- after creation (only value, description and is_active
-- change), and a required Vietnamese description.
--
-- RBAC: `business-rules:read` (list, summary, effective
-- lookup) and `business-rules:manage` (create, update).
CREATE TABLE business_rules (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    -- Snake_case key other modules will look the rule up
    -- by once they are wired to the registry.
    rule_key TEXT NOT NULL
        CHECK (rule_key ~ '^[a-z][a-z0-9_]{2,63}$'),
    category TEXT NOT NULL
        CHECK (category IN (
            'attendance', 'billing', 'enrollment',
            'grading', 'notification', 'general')),
    value_type TEXT NOT NULL
        CHECK (value_type IN (
            'boolean', 'integer', 'decimal', 'string',
            'json')),
    -- Canonical text form of the value, validated by the
    -- handler against value_type before it lands here;
    -- the length CHECK is the database backstop.
    value_text TEXT NOT NULL
        CHECK (char_length(value_text) BETWEEN 1 AND 4000),
    -- Vietnamese explanation of what the rule controls,
    -- shown wherever the registry is administered.
    description TEXT NOT NULL
        CHECK (char_length(description) BETWEEN 1 AND 500),
    is_active BOOLEAN NOT NULL DEFAULT TRUE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id)
);
-- One live rule per key per center: the effective lookup
-- and the duplicate check both ride this index.
CREATE UNIQUE INDEX business_rules_center_key_live_uidx
    ON business_rules (center_id, rule_key)
    WHERE deleted_at IS NULL;
-- Registry board and summary: the center's rules by
-- category and active state.
CREATE INDEX business_rules_center_category_active_live_idx
    ON business_rules (center_id, category, is_active)
    WHERE deleted_at IS NULL;

INSERT INTO permissions (code, description) VALUES
    ('business-rules:read',
     'View the center business rule registry, its summary and the effective rule by key'),
    ('business-rules:manage',
     'Create business rules and update their value, description and active state')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN ('SUPER_ADMIN', 'ACADEMIC_MANAGER')
    AND p.code IN ('business-rules:read', 'business-rules:manage')
ON CONFLICT DO NOTHING;
