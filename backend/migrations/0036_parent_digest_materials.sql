-- Parent digest and student materials tracker: phase-5 coordinator
-- slice (issue #9, FR-COORD-DIGEST-01/02 and FR-COORD-MAT-01),
-- after the today board (0030), class broadcasts (0031), student
-- care logs (0032), class transfer/deferral requests (0033),
-- makeup sessions (0034) and session incidents (0035).
--
-- session_digests is the electronic contact book: one row is one
-- session report drafted from a built-in template (lesson summary,
-- praise, homework reminder or custom) for a whole class session,
-- or narrowed to one student (student_id set, e.g. individual
-- praise). Publishing snapshots the recipients into
-- digest_recipients: the actively linked parents of the actively
-- enrolled students (or of the target student). Delivery is the
-- in-app parent inbox only in this slice; no Zalo ZNS/email/SMS
-- message is sent or claimed until the phase-9 notification
-- channel exists. A parent reads a digest only while the
-- parent_student_links row for that child is still active, so
-- unlinking revokes inbox access even for older digests.
--
-- material_issuances tracks the welcome-kit handout per student:
-- uniform (size S/M/L/XL), notebook, backpack and printed textbook
-- kit. One row moves pending (prepared) -> issued (handed over,
-- the deliver confirmation) -> returned (taken back); a returned
-- item can be prepared again as a new row. The partial unique
-- index keeps at most one live pending/issued row per student and
-- item type, so nobody is issued the same item twice.
--
-- Same tenant rules as the other coordinator slices (ADR-0011):
-- every row carries center_id, composite foreign keys stop
-- cross-tenant references to the session/class/digest, and the six
-- ADR-0005 audit fields plus soft delete are present. Student and
-- parent references are plain user ids validated in the service
-- (same center, active enrollment / active link): users have no
-- (id, center_id) unique key because platform accounts have a
-- null center.
--
-- RBAC matrix section 3.3 (coordinator:digest-* and
-- coordinator:materials-* rows): digest-write and materials
-- read/write go to SUPER_ADMIN, ACADEMIC_MANAGER and
-- CLASS_COORDINATOR for the whole center. digest-read also goes
-- to PARENT, narrowed in the handler to digests snapshotted to
-- the caller for a still-linked child and to the progress report
-- of a linked child. TEACHER/TA/EXAMINER/STUDENT and
-- PLATFORM_ADMIN receive none of this in this slice.
CREATE TABLE session_digests (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    session_id UUID NOT NULL,
    class_id UUID NOT NULL,
    student_id UUID REFERENCES users(id),
    template_kind TEXT NOT NULL DEFAULT 'lesson_summary'
        CHECK (template_kind IN ('lesson_summary', 'praise',
                                 'homework_reminder', 'custom')),
    title TEXT NOT NULL
        CHECK (char_length(title) BETWEEN 1 AND 160),
    lesson_summary TEXT NOT NULL
        CHECK (char_length(lesson_summary) BETWEEN 1 AND 2000),
    praise_note TEXT
        CHECK (char_length(praise_note) <= 1000),
    homework_reminder TEXT
        CHECK (char_length(homework_reminder) <= 1000),
    status TEXT NOT NULL DEFAULT 'draft'
        CHECK (status IN ('draft', 'published')),
    published_at TIMESTAMPTZ,
    published_by UUID REFERENCES users(id),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    FOREIGN KEY (session_id, center_id)
        REFERENCES class_sessions (id, center_id),
    FOREIGN KEY (class_id, center_id)
        REFERENCES classes (id, center_id),
    CHECK (
        (status = 'draft'
            AND published_at IS NULL AND published_by IS NULL)
        OR (status = 'published'
            AND published_at IS NOT NULL AND published_by IS NOT NULL)
    )
);
CREATE INDEX session_digests_center_status_idx
    ON session_digests (center_id, status, created_at DESC)
    WHERE deleted_at IS NULL;
CREATE INDEX session_digests_session_idx
    ON session_digests (center_id, session_id, created_at DESC)
    WHERE deleted_at IS NULL;
CREATE INDEX session_digests_class_idx
    ON session_digests (center_id, class_id, created_at DESC)
    WHERE deleted_at IS NULL;

CREATE TABLE digest_recipients (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    digest_id UUID NOT NULL,
    parent_user_id UUID NOT NULL REFERENCES users(id),
    student_id UUID NOT NULL REFERENCES users(id),
    read_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    FOREIGN KEY (digest_id, center_id)
        REFERENCES session_digests (id, center_id)
);
CREATE UNIQUE INDEX digest_recipients_digest_parent_student_live_idx
    ON digest_recipients (digest_id, parent_user_id, student_id)
    WHERE deleted_at IS NULL;
CREATE INDEX digest_recipients_parent_idx
    ON digest_recipients (center_id, parent_user_id, created_at DESC)
    WHERE deleted_at IS NULL;

CREATE TABLE material_issuances (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    class_id UUID NOT NULL,
    student_id UUID NOT NULL REFERENCES users(id),
    item_type TEXT NOT NULL
        CHECK (item_type IN ('uniform', 'notebook', 'backpack',
                             'textbook_kit')),
    size TEXT
        CHECK (size IN ('S', 'M', 'L', 'XL')),
    status TEXT NOT NULL DEFAULT 'pending'
        CHECK (status IN ('pending', 'issued', 'returned')),
    note TEXT
        CHECK (char_length(note) <= 500),
    issued_at TIMESTAMPTZ,
    issued_by UUID REFERENCES users(id),
    returned_at TIMESTAMPTZ,
    returned_by UUID REFERENCES users(id),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    FOREIGN KEY (class_id, center_id)
        REFERENCES classes (id, center_id),
    CHECK ((item_type = 'uniform') = (size IS NOT NULL)),
    CHECK (
        (status = 'pending'
            AND issued_at IS NULL AND issued_by IS NULL
            AND returned_at IS NULL AND returned_by IS NULL)
        OR (status = 'issued'
            AND issued_at IS NOT NULL AND issued_by IS NOT NULL
            AND returned_at IS NULL AND returned_by IS NULL)
        OR (status = 'returned'
            AND issued_at IS NOT NULL AND issued_by IS NOT NULL
            AND returned_at IS NOT NULL AND returned_by IS NOT NULL)
    )
);
CREATE UNIQUE INDEX material_issuances_student_item_live_idx
    ON material_issuances (center_id, student_id, item_type)
    WHERE deleted_at IS NULL AND status IN ('pending', 'issued');
CREATE INDEX material_issuances_class_status_idx
    ON material_issuances (center_id, class_id, status)
    WHERE deleted_at IS NULL;
CREATE INDEX material_issuances_student_idx
    ON material_issuances (center_id, student_id, created_at DESC)
    WHERE deleted_at IS NULL;

INSERT INTO permissions (code, description) VALUES
    ('coordinator:digest-read',
        'View session digests and student progress reports'),
    ('coordinator:digest-write',
        'Draft, edit and publish session digests to parents'),
    ('coordinator:materials-read',
        'View student material issuance and not-received lists'),
    ('coordinator:materials-write',
        'Prepare, deliver and take back student materials')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN (
        'SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR'
    )
    AND p.code IN (
        'coordinator:digest-read',
        'coordinator:digest-write',
        'coordinator:materials-read',
        'coordinator:materials-write'
    )
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code = 'PARENT'
    AND p.code = 'coordinator:digest-read'
ON CONFLICT DO NOTHING;
