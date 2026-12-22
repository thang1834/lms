-- Document OCR registry (feature 75): a
-- per-center registry of scanned identity and
-- credential documents, their OCR runs and the
-- extracted fields awaiting staff review.
-- Only the file reference and its SHA-256 hash
-- are stored, never the file itself.
--
-- Boundary: this slice is the in-center
-- registry and review flow only. It runs no
-- OCR engine, stores no file and sends no data
-- outside the center: a run records a manually
-- stated engine label (default `manual`, or
-- `not_run` while nothing has run) and staff
-- record each extracted field and review
-- decision. The document library (feature 43)
-- keeps published center documents and legal
-- signing (feature 78) keeps legal documents
-- and signing parties; this registry covers
-- scanned personal papers (identity card,
-- passport, birth certificate, diploma,
-- certificate, transcript) and replaces
-- neither. Extracted values of sensitive
-- fields are masked in list reads and never
-- copied into audit rows, which carry kinds,
-- statuses and counts only -- never titles,
-- file references, hashes, field names,
-- extracted or corrected values, failure
-- reasons or review notes.
--
-- Assumptions pending the owner's word: the
-- document kinds, the registered/archived
-- document lifecycle, one active run per
-- document, fields recorded only on a
-- completed run, the sensitive field-name set,
-- masking in lists with the full value behind
-- a manager-only detail read, and the roles
-- below. The real OCR engine, file storage
-- and any external processing wait for the
-- owner's provider and data decisions.
--
-- RBAC: `document_ocr:read` goes to
-- SUPER_ADMIN, ACADEMIC_MANAGER and
-- CLASS_COORDINATOR; `document_ocr:manage`
-- goes to SUPER_ADMIN and ACADEMIC_MANAGER.
-- Handlers also require a matrix role plus a
-- center scope, so a custom role holding a
-- permission alone reaches nothing.
-- PLATFORM_ADMIN receives neither: the
-- registry is tenant data.
CREATE TABLE ocr_documents (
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
            'identity_card', 'passport',
            'birth_certificate', 'diploma',
            'certificate', 'transcript', 'other')),
    status TEXT NOT NULL DEFAULT 'registered'
        CHECK (status IN ('registered', 'archived')),
    file_reference TEXT NOT NULL
        CHECK (char_length(file_reference) BETWEEN 1 AND 500),
    file_hash_sha256 TEXT NOT NULL
        CHECK (file_hash_sha256 ~ '^[0-9a-f]{64}$'),
    archived_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    CHECK ((status = 'archived') = (archived_at IS NOT NULL))
);
CREATE UNIQUE INDEX ocr_documents_center_code_live_idx
    ON ocr_documents (center_id, code)
    WHERE deleted_at IS NULL;
CREATE INDEX ocr_documents_center_status_idx
    ON ocr_documents (center_id, status, document_kind)
    WHERE deleted_at IS NULL;

CREATE TABLE ocr_runs (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    document_id UUID NOT NULL,
    -- Manually stated engine label only: this
    -- slice runs no engine, so `manual` (staff
    -- transcribed the fields) and `not_run`
    -- (nothing has run yet) are the expected
    -- labels until a real engine is approved.
    engine_label TEXT NOT NULL DEFAULT 'manual'
        CHECK (engine_label ~ '^[a-z0-9][a-z0-9_-]{1,79}$'),
    status TEXT NOT NULL DEFAULT 'queued'
        CHECK (status IN (
            'queued', 'processing', 'completed',
            'failed', 'reviewed')),
    failure_reason TEXT
        CHECK (failure_reason IS NULL
            OR char_length(failure_reason) BETWEEN 1 AND 500),
    started_at TIMESTAMPTZ,
    completed_at TIMESTAMPTZ,
    reviewed_at TIMESTAMPTZ,
    reviewed_by UUID REFERENCES users(id),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    CHECK (status NOT IN ('processing', 'completed', 'reviewed')
        OR started_at IS NOT NULL),
    CHECK (status NOT IN ('completed', 'reviewed')
        OR completed_at IS NOT NULL),
    CHECK (status <> 'reviewed'
        OR (reviewed_at IS NOT NULL AND reviewed_by IS NOT NULL)),
    CHECK (status <> 'failed' OR failure_reason IS NOT NULL),
    FOREIGN KEY (document_id, center_id)
        REFERENCES ocr_documents (id, center_id)
);
-- One active (queued or processing) run per
-- document, so two extractions never race on
-- the same scan.
CREATE UNIQUE INDEX ocr_runs_document_active_live_idx
    ON ocr_runs (document_id)
    WHERE deleted_at IS NULL
      AND status IN ('queued', 'processing');
CREATE INDEX ocr_runs_center_status_idx
    ON ocr_runs (center_id, status, created_at)
    WHERE deleted_at IS NULL;
CREATE INDEX ocr_runs_document_idx
    ON ocr_runs (center_id, document_id, created_at)
    WHERE deleted_at IS NULL;

CREATE TABLE ocr_extracted_fields (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    run_id UUID NOT NULL,
    field_name TEXT NOT NULL
        CHECK (field_name ~ '^[a-z][a-z0-9_]{0,79}$'),
    extracted_value TEXT NOT NULL
        CHECK (char_length(extracted_value) BETWEEN 1 AND 500),
    corrected_value TEXT
        CHECK (corrected_value IS NULL
            OR char_length(corrected_value) BETWEEN 1 AND 500),
    -- Integer percent, never a float, so the
    -- value round-trips exactly; NULL means the
    -- manual entry stated no confidence.
    confidence_percent INTEGER
        CHECK (confidence_percent IS NULL
            OR confidence_percent BETWEEN 0 AND 100),
    is_sensitive BOOLEAN NOT NULL DEFAULT FALSE,
    status TEXT NOT NULL DEFAULT 'pending'
        CHECK (status IN (
            'pending', 'approved', 'corrected',
            'rejected')),
    review_note TEXT
        CHECK (review_note IS NULL
            OR char_length(review_note) BETWEEN 1 AND 500),
    reviewed_at TIMESTAMPTZ,
    reviewed_by UUID REFERENCES users(id),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    CHECK ((status = 'corrected') = (corrected_value IS NOT NULL)),
    CHECK ((status = 'pending')
        = (reviewed_at IS NULL AND reviewed_by IS NULL)),
    FOREIGN KEY (run_id, center_id)
        REFERENCES ocr_runs (id, center_id)
);
-- One live field per name within a run.
CREATE UNIQUE INDEX ocr_fields_run_name_live_idx
    ON ocr_extracted_fields (run_id, field_name)
    WHERE deleted_at IS NULL;
CREATE INDEX ocr_fields_center_status_idx
    ON ocr_extracted_fields (center_id, status, created_at)
    WHERE deleted_at IS NULL;
CREATE INDEX ocr_fields_run_idx
    ON ocr_extracted_fields (center_id, run_id, field_name)
    WHERE deleted_at IS NULL;

INSERT INTO permissions (code, description) VALUES
    ('document_ocr:read',
     'Read scanned documents, OCR runs, extracted fields (sensitive values masked in lists) and summary'),
    ('document_ocr:manage',
     'Manage scanned documents and OCR runs, record extracted fields, review them and read full sensitive values')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r
JOIN permissions p ON p.code = 'document_ocr:read'
WHERE r.code IN (
    'SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR')
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r
JOIN permissions p ON p.code = 'document_ocr:manage'
WHERE r.code IN ('SUPER_ADMIN', 'ACADEMIC_MANAGER')
ON CONFLICT DO NOTHING;
