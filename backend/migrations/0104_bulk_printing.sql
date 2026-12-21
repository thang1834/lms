-- Bulk printing (phase 9, feature 72): staff
-- assemble one print batch per document type
-- (certificates, student cards, receipts, report
-- cards, contracts, attendance sheets, exam
-- papers or a custom document) with one item per
-- recipient, shared paper settings and a tracked
-- queue lifecycle, so a large print run is
-- planned, counted and followed item by item
-- instead of being sent to a printer ad hoc.
--
-- Boundary: this slice is the batch ledger and
-- queue only. It renders no document, stores no
-- file, talks to no printer or print service and
-- sends no notification; staff print from the
-- source screens and record each item outcome
-- here. Recipient names stay in the item rows of
-- the caller's center and never enter audit
-- metadata.
--
-- Assumptions pending the owner's word: the
-- eight document types, paper sizes
-- a4/a5/a3/letter/card, portrait/landscape,
-- color/grayscale, duplex flag, 1-20 copies per
-- item, priority normal/high/urgent, 1-500 items
-- per batch, 1-100 pages per item, lifecycle
-- draft -> queued -> printing -> completed (or
-- failed when any item failed at completion),
-- cancel from draft/queued/printing, item
-- outcomes recorded only while queued/printing,
-- completion marks still-pending items printed,
-- soft-delete only a draft/completed/failed/
-- cancelled batch, and the roles below.
--
-- RBAC: `print:read` and `print:manage` both go
-- to SUPER_ADMIN, ACADEMIC_MANAGER and
-- CLASS_COORDINATOR because printing is a daily
-- front-office operation. Handlers also require
-- a matrix role plus a center scope, so a custom
-- role holding a permission alone reaches
-- nothing. PLATFORM_ADMIN receives neither:
-- print batches are tenant data.
CREATE TABLE print_batches (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    title TEXT NOT NULL
        CHECK (char_length(title) BETWEEN 1 AND 200),
    document_type TEXT NOT NULL
        CHECK (document_type IN (
            'certificate', 'student_card', 'receipt',
            'report_card', 'contract',
            'attendance_sheet', 'exam_paper',
            'custom')),
    paper_size TEXT NOT NULL DEFAULT 'a4'
        CHECK (paper_size IN (
            'a4', 'a5', 'a3', 'letter', 'card')),
    orientation TEXT NOT NULL DEFAULT 'portrait'
        CHECK (orientation IN (
            'portrait', 'landscape')),
    color_mode TEXT NOT NULL DEFAULT 'grayscale'
        CHECK (color_mode IN ('color', 'grayscale')),
    duplex BOOLEAN NOT NULL DEFAULT FALSE,
    copies_per_item INTEGER NOT NULL DEFAULT 1
        CHECK (copies_per_item BETWEEN 1 AND 20),
    priority TEXT NOT NULL DEFAULT 'normal'
        CHECK (priority IN (
            'normal', 'high', 'urgent')),
    status TEXT NOT NULL DEFAULT 'draft'
        CHECK (status IN (
            'draft', 'queued', 'printing',
            'completed', 'failed', 'cancelled')),
    note TEXT
        CHECK (note IS NULL
            OR char_length(note) BETWEEN 1 AND 1000),
    queued_at TIMESTAMPTZ,
    started_at TIMESTAMPTZ,
    finished_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    CHECK (status NOT IN ('queued', 'printing',
                           'completed', 'failed')
        OR queued_at IS NOT NULL),
    CHECK (status NOT IN ('printing', 'completed',
                           'failed')
        OR started_at IS NOT NULL),
    CHECK (status NOT IN ('completed', 'failed',
                           'cancelled')
        OR finished_at IS NOT NULL)
);
CREATE INDEX print_batches_center_status_idx
    ON print_batches (center_id, status, created_at DESC)
    WHERE deleted_at IS NULL;
CREATE INDEX print_batches_center_type_idx
    ON print_batches (center_id, document_type, created_at DESC)
    WHERE deleted_at IS NULL;

CREATE TABLE print_batch_items (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    batch_id UUID NOT NULL,
    sequence INTEGER NOT NULL
        CHECK (sequence BETWEEN 1 AND 500),
    recipient_name TEXT NOT NULL
        CHECK (char_length(recipient_name)
            BETWEEN 1 AND 200),
    reference_code TEXT
        CHECK (reference_code IS NULL
            OR char_length(reference_code)
                BETWEEN 1 AND 100),
    page_count INTEGER NOT NULL DEFAULT 1
        CHECK (page_count BETWEEN 1 AND 100),
    status TEXT NOT NULL DEFAULT 'pending'
        CHECK (status IN (
            'pending', 'printed', 'failed',
            'skipped')),
    note TEXT
        CHECK (note IS NULL
            OR char_length(note) BETWEEN 1 AND 500),
    printed_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    FOREIGN KEY (batch_id, center_id)
        REFERENCES print_batches (id, center_id),
    CHECK (status <> 'printed'
        OR printed_at IS NOT NULL)
);
CREATE UNIQUE INDEX print_batch_items_batch_sequence_live_idx
    ON print_batch_items (batch_id, sequence)
    WHERE deleted_at IS NULL;
CREATE INDEX print_batch_items_batch_idx
    ON print_batch_items (center_id, batch_id, sequence)
    WHERE deleted_at IS NULL;

INSERT INTO permissions (code, description) VALUES
    ('print:read',
     'View bulk print batches, items and summary'),
    ('print:manage',
     'Create and run bulk print batches and record item outcomes')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r
JOIN permissions p ON p.code IN ('print:read', 'print:manage')
WHERE r.code IN (
    'SUPER_ADMIN', 'ACADEMIC_MANAGER',
    'CLASS_COORDINATOR')
ON CONFLICT DO NOTHING;
