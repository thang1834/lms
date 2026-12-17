-- Electronic training contracts (phase 8, issue #12,
-- FR-CONTRACT-01, US-CONTRACT-01): center staff keep
-- contract templates (training commitment, tuition
-- installment, job placement guarantee), create a contract
-- for one student from a template (optionally naming the
-- course and class it belongs to), issue it, and the
-- student themself or a linked parent signs it in the app.
-- Issuing renders the template body with the student,
-- course, class and center names into an immutable content
-- snapshot and stores its SHA-256 hex digest; later
-- template edits never rewrite an issued contract, and the
-- digest is recomputed on sign and on print so any
-- tampering with the stored snapshot is detected instead
-- of signed or printed. Signing is a one-way conditional
-- transition under a row lock (issued -> signed exactly
-- once, a second attempt answers 409
-- CONTRACT_ALREADY_SIGNED) and records the signer, their
-- role, the typed signer name, the time, the client IP and
-- user agent, and the signature method. Voiding keeps the
-- row and its snapshot for audit; only drafts can be
-- soft-deleted.
--
-- Signature method is an explicit extension point: this
-- slice stores 'in_app_confirmation' (authenticated
-- in-app confirmation with a typed full name). SMS OTP
-- and CA digital signatures need a provider decision from
-- the owner, so 'otp_sms' and 'ca_digital_signature' are
-- already accepted by the check constraint but no endpoint
-- produces them yet. The printable document is rendered
-- HTML (printable / save-as-PDF from the browser); binary
-- PDF generation with an electronic center seal is the
-- FR-PDF-01 engine and is not part of this slice, so no
-- PDF file or file URL is stored - the snapshot plus its
-- digest are the record.
--
-- Same tenant rules as the earlier slices (ADR-0011):
-- center_id on every row, composite foreign keys stop
-- cross-tenant template/course/class references, and the
-- six ADR-0005 audit fields plus soft delete are present.
-- The template code and the contract code are unique among
-- live rows of one center. Student and signer references
-- are plain user ids validated in the service, like
-- certificates, discounts and billing: users have no
-- (id, center_id) unique key because platform accounts
-- have a null center.
--
-- RBAC matrix section 3.7 (`contracts:read`,
-- `contracts:create/sign`) stored as five permissions:
-- `contracts:read` for SUPER_ADMIN/ACADEMIC_MANAGER/
-- CLASS_COORDINATOR (whole center) and STUDENT (own) /
-- PARENT (linked child), `contracts:create` for
-- SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR
-- (templates and draft contracts; the coordinator grant
-- is the conditional front-desk scope narrowed to the
-- caller's center, like payments:create),
-- `contracts:update` for SUPER_ADMIN/ACADEMIC_MANAGER
-- (template edits, issue and void) and
-- `contracts:delete` for SUPER_ADMIN/ACADEMIC_MANAGER
-- (soft-delete templates and draft contracts).
-- `contracts:sign` goes only to STUDENT and PARENT: staff
-- never sign on a student's behalf (matrix note: no
-- signing for another party without a valid mandate, and
-- no mandate flow exists yet). TEACHER, TA, EXAMINER and
-- PLATFORM_ADMIN receive none of these.
CREATE TABLE contract_templates (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    code TEXT NOT NULL
        CHECK (code ~ '^[A-Z0-9][A-Z0-9_-]{2,49}$'),
    name TEXT NOT NULL
        CHECK (char_length(name) BETWEEN 2 AND 160),
    contract_type TEXT NOT NULL
        CHECK (contract_type IN (
            'TRAINING_COMMITMENT',
            'TUITION_INSTALLMENT',
            'JOB_PLACEMENT_GUARANTEE'
        )),
    title TEXT NOT NULL
        CHECK (char_length(title) BETWEEN 2 AND 200),
    -- Template body with {{studentName}}, {{courseName}},
    -- {{className}}, {{centerName}} and {{contractCode}}
    -- placeholders, rendered once at issue time.
    body_content TEXT NOT NULL
        CHECK (char_length(body_content) BETWEEN 20 AND 50000),
    is_active BOOLEAN NOT NULL DEFAULT true,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id)
);
CREATE UNIQUE INDEX contract_templates_center_code_live_idx
    ON contract_templates (center_id, code) WHERE deleted_at IS NULL;
CREATE INDEX contract_templates_center_active_idx
    ON contract_templates (center_id, is_active, created_at DESC)
    WHERE deleted_at IS NULL;

CREATE TABLE contracts (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    -- Server-generated, unique among live rows of the
    -- center (for example HDDT-2026-8F3K2Q).
    contract_code TEXT NOT NULL
        CHECK (contract_code ~ '^HDDT-[0-9]{4}-[A-Z0-9]{6}$'),
    template_id UUID NOT NULL,
    student_id UUID NOT NULL REFERENCES users(id),
    course_id UUID,
    class_id UUID,
    -- Title and type are copied from the template at
    -- creation so the contract keeps its identity even if
    -- the template is later renamed or soft-deleted.
    contract_type TEXT NOT NULL
        CHECK (contract_type IN (
            'TRAINING_COMMITMENT',
            'TUITION_INSTALLMENT',
            'JOB_PLACEMENT_GUARANTEE'
        )),
    title TEXT NOT NULL
        CHECK (char_length(title) BETWEEN 2 AND 200),
    status TEXT NOT NULL DEFAULT 'draft'
        CHECK (status IN ('draft', 'issued', 'signed', 'voided')),
    -- Immutable rendered content, frozen at issue time;
    -- null while the contract is still a draft.
    content_snapshot TEXT
        CHECK (content_snapshot IS NULL
            OR char_length(content_snapshot) BETWEEN 1 AND 60000),
    -- Lowercase hex SHA-256 of content_snapshot.
    content_sha256 TEXT
        CHECK (content_sha256 IS NULL
            OR content_sha256 ~ '^[0-9a-f]{64}$'),
    issued_at TIMESTAMPTZ,
    issued_by UUID REFERENCES users(id),
    signed_at TIMESTAMPTZ,
    signed_by UUID REFERENCES users(id),
    signer_role TEXT
        CHECK (signer_role IS NULL
            OR signer_role IN ('STUDENT', 'PARENT')),
    signer_name TEXT
        CHECK (signer_name IS NULL
            OR char_length(signer_name) BETWEEN 2 AND 160),
    signer_ip TEXT
        CHECK (signer_ip IS NULL
            OR char_length(signer_ip) BETWEEN 1 AND 64),
    signer_user_agent TEXT
        CHECK (signer_user_agent IS NULL
            OR char_length(signer_user_agent) BETWEEN 1 AND 512),
    signature_method TEXT
        CHECK (signature_method IS NULL
            OR signature_method IN (
                'in_app_confirmation',
                'otp_sms',
                'ca_digital_signature'
            )),
    voided_at TIMESTAMPTZ,
    voided_by UUID REFERENCES users(id),
    void_reason TEXT
        CHECK (void_reason IS NULL
            OR char_length(void_reason) BETWEEN 1 AND 1000),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    -- A draft has no snapshot and no signature yet; an
    -- issued or signed contract always carries the frozen
    -- snapshot and its digest; a signed contract always
    -- carries the full signer record; a voided contract
    -- always records when and by whom it was voided.
    CHECK (status <> 'draft'
        OR (content_snapshot IS NULL
            AND content_sha256 IS NULL
            AND issued_at IS NULL)),
    CHECK (status NOT IN ('issued', 'signed')
        OR (content_snapshot IS NOT NULL
            AND content_sha256 IS NOT NULL
            AND issued_at IS NOT NULL)),
    CHECK ((status = 'signed')
        = (signed_at IS NOT NULL
            AND signed_by IS NOT NULL
            AND signer_role IS NOT NULL
            AND signer_name IS NOT NULL
            AND signature_method IS NOT NULL)),
    CHECK ((status = 'voided')
        = (voided_at IS NOT NULL AND voided_by IS NOT NULL)),
    UNIQUE (id, center_id),
    FOREIGN KEY (template_id, center_id)
        REFERENCES contract_templates (id, center_id),
    FOREIGN KEY (course_id, center_id)
        REFERENCES courses (id, center_id),
    FOREIGN KEY (class_id, center_id)
        REFERENCES classes (id, center_id)
);
CREATE UNIQUE INDEX contracts_center_code_live_idx
    ON contracts (center_id, contract_code) WHERE deleted_at IS NULL;
CREATE INDEX contracts_center_status_idx
    ON contracts (center_id, status, created_at DESC)
    WHERE deleted_at IS NULL;
CREATE INDEX contracts_student_idx
    ON contracts (center_id, student_id, created_at DESC)
    WHERE deleted_at IS NULL;
CREATE INDEX contracts_template_idx
    ON contracts (center_id, template_id)
    WHERE deleted_at IS NULL;

INSERT INTO permissions (code, description) VALUES
    ('contracts:read', 'View training contracts in scope'),
    ('contracts:create', 'Create contract templates and draft contracts'),
    ('contracts:update', 'Update templates, issue and void contracts'),
    ('contracts:delete', 'Soft-delete contract templates and draft contracts'),
    ('contracts:sign', 'Sign an issued training contract as the student or a linked parent')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN (
        'SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR',
        'STUDENT', 'PARENT'
    )
    AND p.code = 'contracts:read'
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN ('SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR')
    AND p.code = 'contracts:create'
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN ('SUPER_ADMIN', 'ACADEMIC_MANAGER')
    AND p.code IN ('contracts:update', 'contracts:delete')
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN ('STUDENT', 'PARENT')
    AND p.code = 'contracts:sign'
ON CONFLICT DO NOTHING;
