-- Document library with versions and role visibility
-- (phase 4, feature 43): one center-scoped
-- library_documents row per document the center keeps
-- (policy, curriculum, form, guide, announcement or
-- other), with a visibility level naming the audience
-- that may read it once published (staff, teachers,
-- students, parents or everyone) and a lifecycle of
-- draft -> published -> archived. Every revision is an
-- append-only document_versions row with an increasing
-- version_number (unique per document), a change note
-- and the storage reference of the file itself; the
-- document points at its current version number.
-- Archiving replaces deletion: there is no hard delete
-- in this slice, and an archived document leaves every
-- read-only view while managers keep its history.
--
-- Boundary, stated plainly: this slice stores metadata
-- and a storage reference (URL or object-storage key)
-- plus an optional checksum only. It does NOT upload,
-- download, scan or serve file bytes, and no storage
-- provider is wired yet -- the reference is whatever
-- the manager recorded, refused when it embeds
-- credentials. No web UI in this slice either.
--
-- Assumptions pending the owner's word: the six
-- categories, the five visibility levels and which
-- roles each level admits, the role grants below
-- (manage for SUPER_ADMIN, ACADEMIC_MANAGER and
-- TEACHER over the whole center library; read for all
-- eight roles, narrowed in the query to published
-- documents inside the caller's visibility), creating
-- a document always recording version 1 as a draft,
-- adding a version to a published document making it
-- current immediately, publish only from draft,
-- archive as the terminal state, and metadata edits
-- being refused once archived.
--
-- RBAC: `documents:read` (list, detail, narrowed as
-- above for non-managers) and `documents:manage`
-- (create, update metadata, add version, publish,
-- archive).
CREATE TABLE library_documents (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    title TEXT NOT NULL
        CHECK (char_length(title) BETWEEN 1 AND 200),
    description TEXT
        CHECK (description IS NULL
            OR char_length(description) BETWEEN 1 AND 2000),
    category TEXT NOT NULL
        CHECK (category IN (
            'policy', 'curriculum', 'form', 'guide',
            'announcement', 'other')),
    -- Audience that may read the document once it is
    -- published; managers (documents:manage) always
    -- see the whole library, drafts included.
    visibility TEXT NOT NULL
        CHECK (visibility IN (
            'staff', 'teachers', 'students', 'parents',
            'everyone')),
    status TEXT NOT NULL DEFAULT 'draft'
        CHECK (status IN ('draft', 'published', 'archived')),
    -- Version number of the current revision; version
    -- rows themselves are append-only below.
    current_version INTEGER NOT NULL DEFAULT 1
        CHECK (current_version >= 1),
    published_at TIMESTAMPTZ,
    archived_at TIMESTAMPTZ,
    -- Lifecycle stamps stay consistent with the status:
    -- a draft was never published or archived, a
    -- published document carries its publish stamp and
    -- no archive stamp, an archived one its archive
    -- stamp (its earlier publish stamp is kept).
    CHECK (status <> 'draft'
        OR (published_at IS NULL AND archived_at IS NULL)),
    CHECK (status <> 'published'
        OR (published_at IS NOT NULL AND archived_at IS NULL)),
    CHECK (status <> 'archived' OR archived_at IS NOT NULL),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id)
);
-- Composite foreign keys reference (id, center_id); PostgreSQL
-- requires the referenced columns to be unique.
ALTER TABLE library_documents ADD CONSTRAINT library_documents_id_center_key UNIQUE (id, center_id);
-- Library board and read-only views: the center's
-- documents by status, category and visibility.
CREATE INDEX library_documents_center_status_category_idx
    ON library_documents (center_id, status, category)
    WHERE deleted_at IS NULL;
CREATE INDEX library_documents_center_visibility_status_idx
    ON library_documents (center_id, visibility, status)
    WHERE deleted_at IS NULL;

CREATE TABLE document_versions (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    document_id UUID NOT NULL,
    -- Increasing revision number within the document,
    -- assigned under the document row lock.
    version_number INTEGER NOT NULL
        CHECK (version_number >= 1),
    -- What changed in this revision; shown in the
    -- version history, never written to the audit log.
    change_note TEXT NOT NULL DEFAULT ''
        CHECK (char_length(change_note) <= 1000),
    file_name TEXT
        CHECK (file_name IS NULL
            OR char_length(file_name) BETWEEN 1 AND 255),
    -- URL or object-storage key of the file bytes. The
    -- handler refuses credential-bearing references;
    -- serving the bytes is a later storage slice.
    storage_ref TEXT NOT NULL
        CHECK (char_length(storage_ref) BETWEEN 1 AND 2000),
    -- Optional hex digest (for example SHA-256) of the
    -- file, recorded so a later storage slice can
    -- verify what it serves.
    checksum TEXT
        CHECK (checksum IS NULL
            OR checksum ~ '^[A-Fa-f0-9]{32,128}$'),
    content_type TEXT
        CHECK (content_type IS NULL
            OR char_length(content_type) BETWEEN 1 AND 128),
    size_bytes BIGINT
        CHECK (size_bytes IS NULL OR size_bytes >= 0),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    UNIQUE (document_id, version_number),
    FOREIGN KEY (document_id, center_id)
        REFERENCES library_documents (id, center_id)
);
-- Version history of one document, newest first.
CREATE INDEX document_versions_document_number_idx
    ON document_versions (document_id, version_number DESC);

INSERT INTO permissions (code, description) VALUES
    ('documents:read',
     'View published library documents inside the visibility level of the caller role; managers see the whole library'),
    ('documents:manage',
     'Create library documents, update their metadata, add versions, publish and archive them')
ON CONFLICT (code) DO NOTHING;

-- Read for every role (narrowed by visibility and
-- status in the handler); manage for managers and
-- teachers over the whole center library.
INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN (
        'SUPER_ADMIN', 'ACADEMIC_MANAGER',
        'CLASS_COORDINATOR', 'TEACHER', 'TA', 'EXAMINER',
        'STUDENT', 'PARENT')
    AND p.code = 'documents:read'
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN ('SUPER_ADMIN', 'ACADEMIC_MANAGER', 'TEACHER')
    AND p.code = 'documents:manage'
ON CONFLICT DO NOTHING;
