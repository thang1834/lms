-- Discount codes and promotions (phase 8, issue #12,
-- feature 13, FR-DISC-01/02): SUPER_ADMIN/ACADEMIC_MANAGER
-- manage promotion codes of their center (percent or fixed
-- VND amount, optional cap, minimum order, validity window,
-- total and per-student usage limits, active switch and an
-- optional course scope); staff, students and linked parents
-- validate a code before checkout without consuming a use,
-- and redeeming records one redemption row and increments
-- the used counter in the same transaction under a row lock,
-- so the last use of a code can never be spent twice.
--
-- Money is integer VND, never float (api-specification
-- section 1.5): a PERCENT value is a whole percent 1-100 and
-- the discount is floored to whole VND, then capped by
-- max_discount_amount_vnd when set and never above the order
-- amount; a FIXED value is a VND amount. One code applies to
-- one order in this slice (no stacking); the checkout and
-- tuition-invoice flow that will call redeem is a later
-- phase-8 slice, so a redemption keeps an optional caller
-- reference (future invoice/order reference) that is unique
-- per center while live, which makes a repeated redeem for
-- the same order answer 409 DISCOUNT_ALREADY_APPLIED instead
-- of spending a second use.
--
-- Same tenant rules as the earlier slices (ADR-0011):
-- center_id on every row, composite foreign keys stop
-- cross-tenant course/discount references, and the six
-- ADR-0005 audit fields plus soft delete are present. The
-- code is unique among live rows of one center (the same
-- code may exist in another center); a soft-deleted code can
-- be created again, its redemption history stays attached to
-- the deleted row. Student/redeemer references are plain user
-- ids validated in the service, like certificates: users
-- have no (id, center_id) unique key because platform
-- accounts have a null center.
--
-- RBAC matrix section 3.7 (`discounts:read/validate`,
-- `discounts:create/update/delete`) stored as six
-- permissions: `discounts:read` for SUPER_ADMIN/
-- ACADEMIC_MANAGER/CLASS_COORDINATOR (the management list;
-- a code is a secret worth money, so TEACHER/STUDENT/PARENT
-- never list codes), `discounts:create`/`update`/`delete`
-- for SUPER_ADMIN/ACADEMIC_MANAGER (soft delete; a code that
-- already has redemptions keeps its value terms, only the
-- name, description, window, limits, course scope and the
-- active switch may still change), `discounts:validate` for
-- SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR/TEACHER/
-- STUDENT/PARENT (own or linked-child checkout, no internal
-- limits or remaining uses in the answer) and
-- `discounts:redeem` for the same roles except TEACHER.
-- TA, EXAMINER and PLATFORM_ADMIN receive none of these.
CREATE TABLE discounts (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    code TEXT NOT NULL
        CHECK (code ~ '^[A-Z0-9][A-Z0-9_-]{2,49}$'),
    name TEXT NOT NULL
        CHECK (char_length(name) BETWEEN 2 AND 160),
    description TEXT
        CHECK (description IS NULL
            OR char_length(description) BETWEEN 1 AND 1000),
    discount_type TEXT NOT NULL
        CHECK (discount_type IN ('PERCENT', 'FIXED')),
    discount_value BIGINT NOT NULL,
    max_discount_amount_vnd BIGINT
        CHECK (max_discount_amount_vnd IS NULL
            OR max_discount_amount_vnd BETWEEN 1 AND 1000000000000),
    min_order_amount_vnd BIGINT NOT NULL DEFAULT 0
        CHECK (min_order_amount_vnd BETWEEN 0 AND 1000000000000),
    starts_at TIMESTAMPTZ,
    ends_at TIMESTAMPTZ,
    usage_limit INTEGER
        CHECK (usage_limit IS NULL OR usage_limit BETWEEN 1 AND 1000000),
    per_student_limit INTEGER
        CHECK (per_student_limit IS NULL
            OR per_student_limit BETWEEN 1 AND 1000000),
    used_count INTEGER NOT NULL DEFAULT 0
        CHECK (used_count >= 0),
    is_active BOOLEAN NOT NULL DEFAULT true,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    CHECK ((discount_type = 'PERCENT'
            AND discount_value BETWEEN 1 AND 100)
        OR (discount_type = 'FIXED'
            AND discount_value BETWEEN 1 AND 1000000000000
            AND max_discount_amount_vnd IS NULL)),
    CHECK (starts_at IS NULL OR ends_at IS NULL OR ends_at > starts_at),
    CHECK (usage_limit IS NULL OR per_student_limit IS NULL
        OR per_student_limit <= usage_limit),
    UNIQUE (id, center_id)
);
CREATE UNIQUE INDEX discounts_center_code_live_idx
    ON discounts (center_id, code) WHERE deleted_at IS NULL;
CREATE INDEX discounts_center_active_idx
    ON discounts (center_id, is_active, created_at DESC)
    WHERE deleted_at IS NULL;

-- Optional course scope of a code: no live row means the
-- code applies to every course/order of the center; one or
-- more live rows restrict it to those courses.
CREATE TABLE discount_courses (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    discount_id UUID NOT NULL,
    course_id UUID NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    FOREIGN KEY (discount_id, center_id)
        REFERENCES discounts (id, center_id),
    FOREIGN KEY (course_id, center_id)
        REFERENCES courses (id, center_id)
);
CREATE UNIQUE INDEX discount_courses_pair_live_idx
    ON discount_courses (discount_id, course_id)
    WHERE deleted_at IS NULL;
CREATE INDEX discount_courses_discount_idx
    ON discount_courses (center_id, discount_id)
    WHERE deleted_at IS NULL;

-- One spent use of a code. Amounts are the server-computed
-- snapshot at redeem time; later edits of the code never
-- rewrite a redemption. The optional reference is the
-- caller's order/invoice reference, unique per center while
-- live so the same order cannot spend a code twice.
CREATE TABLE discount_redemptions (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    discount_id UUID NOT NULL,
    student_id UUID NOT NULL REFERENCES users(id),
    course_id UUID,
    order_amount_vnd BIGINT NOT NULL
        CHECK (order_amount_vnd BETWEEN 1 AND 1000000000000),
    discount_amount_vnd BIGINT NOT NULL
        CHECK (discount_amount_vnd BETWEEN 0 AND 1000000000000),
    final_amount_vnd BIGINT NOT NULL
        CHECK (final_amount_vnd BETWEEN 0 AND 1000000000000),
    reference TEXT
        CHECK (reference IS NULL
            OR char_length(reference) BETWEEN 1 AND 100),
    redeemed_by UUID NOT NULL REFERENCES users(id),
    redeemed_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    CHECK (discount_amount_vnd <= order_amount_vnd),
    CHECK (final_amount_vnd = order_amount_vnd - discount_amount_vnd),
    UNIQUE (id, center_id),
    FOREIGN KEY (discount_id, center_id)
        REFERENCES discounts (id, center_id),
    FOREIGN KEY (course_id, center_id)
        REFERENCES courses (id, center_id)
);
CREATE UNIQUE INDEX discount_redemptions_reference_live_idx
    ON discount_redemptions (center_id, reference)
    WHERE reference IS NOT NULL AND deleted_at IS NULL;
CREATE INDEX discount_redemptions_discount_idx
    ON discount_redemptions (center_id, discount_id, redeemed_at DESC)
    WHERE deleted_at IS NULL;
CREATE INDEX discount_redemptions_student_idx
    ON discount_redemptions (center_id, discount_id, student_id)
    WHERE deleted_at IS NULL;

INSERT INTO permissions (code, description) VALUES
    ('discounts:read', 'View discount codes and their redemptions'),
    ('discounts:create', 'Create a discount code'),
    ('discounts:update', 'Update or activate/deactivate a discount code'),
    ('discounts:delete', 'Soft-delete a discount code'),
    ('discounts:validate', 'Validate a discount code before checkout'),
    ('discounts:redeem', 'Redeem a discount code for one order')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN ('SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR')
    AND p.code = 'discounts:read'
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN ('SUPER_ADMIN', 'ACADEMIC_MANAGER')
    AND p.code IN ('discounts:create', 'discounts:update', 'discounts:delete')
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN (
        'SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR',
        'TEACHER', 'STUDENT', 'PARENT'
    )
    AND p.code = 'discounts:validate'
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN (
        'SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR',
        'STUDENT', 'PARENT'
    )
    AND p.code = 'discounts:redeem'
ON CONFLICT DO NOTHING;
