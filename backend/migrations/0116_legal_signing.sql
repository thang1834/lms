-- Legal document signing registry
-- (feature 78): a per-center registry of legal
-- documents and their signing flow -- document
-- kind, signing parties in order, lifecycle
-- draft / pending_signature / signed /
-- rejected / expired / cancelled, signing
-- deadline and a file reference plus SHA-256
-- hash. Only the reference and hash are
-- stored, never the file itself.
--
-- Boundary: this slice is the in-center
-- registry and flow only. It calls no external
-- digital-signature provider, sends no
-- notification and asserts no legal validity:
-- a recorded signature is a staff-recorded
-- outcome (with an optional signature
-- reference), not a CA-backed digital
-- signature. Training contracts stay in the
-- contracts module (in-app confirmation with a
-- frozen snapshot) and issued certificates
-- stay in the certificates module (public
-- verification); this registry covers the
-- remaining legal documents (addenda, consent
-- forms, commitments, minutes, decisions,
-- authorizations) and replaces neither.
-- Audit rows carry kinds, statuses and counts
-- only -- never names, emails, file
-- references, hashes or rejection reasons.
--
-- Assumptions pending the owner's word: the
-- document kinds, signer roles, sequential
-- signing order, the date-only deadline, the
-- staff-recorded outcome model and the roles
-- below.
--
-- RBAC: `legal_signing:read` goes to
-- SUPER_ADMIN, ACADEMIC_MANAGER and
-- CLASS_COORDINATOR; `legal_signing:manage`
-- goes to SUPER_ADMIN and ACADEMIC_MANAGER.
-- Handlers also require a matrix role plus a
-- center scope, so a custom role holding a
-- permission alone reaches nothing.
-- PLATFORM_ADMIN receives neither: the
-- registry is tenant data.
CREATE TABLE legal_documents (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    code TEXT NOT NULL
        CHECK (char_length(code) BETWEEN 2 AND 80),
    title TEXT NOT NULL
        CHECK (char_length(title) BETWEEN 1 AND 200),
    description TEXT
        CHECK (description IS NULL
            OR char_length(description) BETWEEN 1 AND 500),
    document_kind TEXT NOT NULL DEFAULT 'other'
        CHECK (document_kind IN (
            'contract_addendum', 'consent_form',
            'commitment', 'minutes', 'decision',
            'authorization', 'other')),
    status TEXT NOT NULL DEFAULT 'draft'
        CHECK (status IN (
            'draft', 'pending_signature', 'signed',
            'rejected', 'expired', 'cancelled')),
    file_reference TEXT
        CHECK (file_reference IS NULL
            OR char_length(file_reference) BETWEEN 1 AND 500),
    file_hash_sha256 TEXT
        CHECK (file_hash_sha256 IS NULL
            OR file_hash_sha256 ~ '^[0-9a-f]{64}$'),
    signing_deadline DATE,
    sent_at TIMESTAMPTZ,
    completed_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    CHECK ((file_reference IS NULL)
        = (file_hash_sha256 IS NULL)),
    CHECK (status IN ('draft', 'cancelled')
        OR sent_at IS NOT NULL),
    CHECK (status NOT IN ('signed', 'rejected')
        OR completed_at IS NOT NULL)
);
CREATE UNIQUE INDEX legal_documents_center_code_live_idx
    ON legal_documents (center_id, code)
    WHERE deleted_at IS NULL;
CREATE INDEX legal_documents_center_status_idx
    ON legal_documents (center_id, status, signing_deadline)
    WHERE deleted_at IS NULL;

CREATE TABLE legal_document_signers (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    document_id UUID NOT NULL,
    signer_name TEXT NOT NULL
        CHECK (char_length(signer_name) BETWEEN 1 AND 160),
    signer_role TEXT NOT NULL DEFAULT 'other'
        CHECK (signer_role IN (
            'center_representative', 'student',
            'parent', 'teacher', 'partner',
            'witness', 'other')),
    signer_email TEXT
        CHECK (signer_email IS NULL
            OR char_length(signer_email) BETWEEN 3 AND 254),
    signing_order INTEGER NOT NULL DEFAULT 1
        CHECK (signing_order BETWEEN 1 AND 20),
    status TEXT NOT NULL DEFAULT 'pending'
        CHECK (status IN (
            'pending', 'signed', 'rejected',
            'expired', 'cancelled')),
    signed_at TIMESTAMPTZ,
    signature_reference TEXT
        CHECK (signature_reference IS NULL
            OR char_length(signature_reference) BETWEEN 1 AND 500),
    rejection_reason TEXT
        CHECK (rejection_reason IS NULL
            OR char_length(rejection_reason) BETWEEN 1 AND 500),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    CHECK (status <> 'signed' OR signed_at IS NOT NULL),
    CHECK (status <> 'rejected'
        OR rejection_reason IS NOT NULL),
    FOREIGN KEY (document_id, center_id)
        REFERENCES legal_documents (id, center_id)
);
-- One live signer per signing step of a
-- document: signing is sequential by order.
CREATE UNIQUE INDEX legal_signers_document_order_live_idx
    ON legal_document_signers (document_id, signing_order)
    WHERE deleted_at IS NULL;
CREATE INDEX legal_signers_center_status_idx
    ON legal_document_signers (center_id, status, signing_order)
    WHERE deleted_at IS NULL;
CREATE INDEX legal_signers_document_idx
    ON legal_document_signers (center_id, document_id, signing_order)
    WHERE deleted_at IS NULL;

INSERT INTO permissions (code, description) VALUES
    ('legal_signing:read',
     'Read legal documents, signing parties and summary'),
    ('legal_signing:manage',
     'Manage legal documents and signing parties, send, record signing outcomes, cancel and expire')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r
JOIN permissions p ON p.code = 'legal_signing:read'
WHERE r.code IN (
    'SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR')
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r
JOIN permissions p ON p.code = 'legal_signing:manage'
WHERE r.code IN ('SUPER_ADMIN', 'ACADEMIC_MANAGER')
ON CONFLICT DO NOTHING;
