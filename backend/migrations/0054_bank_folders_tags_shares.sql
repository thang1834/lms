-- Folders, tags and sharing for the question bank / exams
-- (feature 95, issue #167, phase-7 supplement).
--
-- Folders form one tree per kind (`question`, `quiz`,
-- `matrix`) inside a center: a folder's parent must be a live
-- folder of the same kind and center (composite FK plus the
-- handler's cycle/depth checks, depth at most 5). Each bank
-- question, quiz and matrix template gains a nullable
-- `folder_id` pointing at a folder of its own kind. Tags are
-- center-wide labels (name unique case-insensitively among
-- live tags) attached through one link table per target type
-- so every reference keeps a composite foreign key.
--
-- Shares grant one colleague of the same center `read`,
-- `use` (generate a paper) or `edit` access to one folder,
-- question, quiz or matrix template; a folder share also
-- covers the items directly inside that folder. The target is
-- polymorphic, so it cannot carry a composite FK: the handler
-- resolves the target inside the caller's center before
-- writing, and the recipient FK plus center_id keep the row
-- tenant-bound. Only the owner (or the academic manager) may
-- share or revoke; an `edit` share is the only way a
-- colleague may modify somebody else's item, mirroring the
-- authorship scope of the earlier slices. Cross-center
-- sharing is deliberately not opened in this slice (tenant
-- isolation ADR-0011; sharing with another center needs an
-- owner decision).
--
-- RBAC (feature 95 roles TEACHER/EXAMINER/ACADEMIC_MANAGER):
-- organization is read by SUPER_ADMIN (oversight),
-- ACADEMIC_MANAGER, TEACHER and EXAMINER; written and shared
-- by ACADEMIC_MANAGER (whole center) and TEACHER/EXAMINER
-- (their own folders/items; an edit share widens that).
-- TA, CLASS_COORDINATOR, STUDENT, PARENT and PLATFORM_ADMIN
-- receive none of these permissions.
CREATE TABLE bank_folders (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    kind TEXT NOT NULL CHECK (kind IN ('question', 'quiz', 'matrix')),
    parent_id UUID,
    name TEXT NOT NULL CHECK (char_length(name) BETWEEN 1 AND 120),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    FOREIGN KEY (parent_id, center_id)
        REFERENCES bank_folders (id, center_id)
);
CREATE UNIQUE INDEX bank_folders_live_sibling_name_idx
    ON bank_folders (
        center_id, kind, COALESCE(parent_id::text, ''), lower(name)
    )
    WHERE deleted_at IS NULL;
CREATE INDEX bank_folders_center_kind_idx
    ON bank_folders (center_id, kind, parent_id)
    WHERE deleted_at IS NULL;

ALTER TABLE question_bank_questions ADD COLUMN folder_id UUID;
ALTER TABLE question_bank_questions
    ADD CONSTRAINT question_bank_questions_folder_fk
    FOREIGN KEY (folder_id, center_id)
        REFERENCES bank_folders (id, center_id);
ALTER TABLE quizzes ADD COLUMN folder_id UUID;
ALTER TABLE quizzes
    ADD CONSTRAINT quizzes_folder_fk
    FOREIGN KEY (folder_id, center_id)
        REFERENCES bank_folders (id, center_id);
ALTER TABLE exam_matrix_templates ADD COLUMN folder_id UUID;
ALTER TABLE exam_matrix_templates
    ADD CONSTRAINT exam_matrix_templates_folder_fk
    FOREIGN KEY (folder_id, center_id)
        REFERENCES bank_folders (id, center_id);

CREATE TABLE bank_tags (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    name TEXT NOT NULL CHECK (char_length(name) BETWEEN 1 AND 60),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id)
);
CREATE UNIQUE INDEX bank_tags_live_name_idx
    ON bank_tags (center_id, lower(name))
    WHERE deleted_at IS NULL;

CREATE TABLE question_tag_links (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    question_id UUID NOT NULL,
    tag_id UUID NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    FOREIGN KEY (question_id, center_id)
        REFERENCES question_bank_questions (id, center_id),
    FOREIGN KEY (tag_id, center_id)
        REFERENCES bank_tags (id, center_id)
);
CREATE UNIQUE INDEX question_tag_links_live_idx
    ON question_tag_links (question_id, tag_id)
    WHERE deleted_at IS NULL;

CREATE TABLE quiz_tag_links (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    quiz_id UUID NOT NULL,
    tag_id UUID NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    FOREIGN KEY (quiz_id, center_id)
        REFERENCES quizzes (id, center_id),
    FOREIGN KEY (tag_id, center_id)
        REFERENCES bank_tags (id, center_id)
);
CREATE UNIQUE INDEX quiz_tag_links_live_idx
    ON quiz_tag_links (quiz_id, tag_id)
    WHERE deleted_at IS NULL;

CREATE TABLE matrix_tag_links (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    template_id UUID NOT NULL,
    tag_id UUID NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    FOREIGN KEY (template_id, center_id)
        REFERENCES exam_matrix_templates (id, center_id),
    FOREIGN KEY (tag_id, center_id)
        REFERENCES bank_tags (id, center_id)
);
CREATE UNIQUE INDEX matrix_tag_links_live_idx
    ON matrix_tag_links (template_id, tag_id)
    WHERE deleted_at IS NULL;

CREATE TABLE bank_shares (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    target_type TEXT NOT NULL
        CHECK (target_type IN ('folder', 'question', 'quiz', 'matrix')),
    target_id UUID NOT NULL,
    shared_with_user_id UUID NOT NULL REFERENCES users(id),
    access_level TEXT NOT NULL
        CHECK (access_level IN ('read', 'use', 'edit')),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id)
);
CREATE UNIQUE INDEX bank_shares_live_idx
    ON bank_shares (target_type, target_id, shared_with_user_id)
    WHERE deleted_at IS NULL;
CREATE INDEX bank_shares_recipient_idx
    ON bank_shares (center_id, shared_with_user_id)
    WHERE deleted_at IS NULL;

INSERT INTO permissions (code, description) VALUES
    ('bank-organization:read', 'View question-bank folders, tags and shares'),
    ('bank-organization:write', 'Manage folders/tags and organize bank items'),
    ('bank-organization:share', 'Share bank folders/items with colleagues')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN (
        'SUPER_ADMIN', 'ACADEMIC_MANAGER', 'TEACHER', 'EXAMINER'
    )
    AND p.code = 'bank-organization:read'
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN ('ACADEMIC_MANAGER', 'TEACHER', 'EXAMINER')
    AND p.code IN ('bank-organization:write', 'bank-organization:share')
ON CONFLICT DO NOTHING;

-- An `edit` share on a quiz must be usable by an EXAMINER
-- recipient too: grant the stored permission, while the
-- handlers keep creation to ACADEMIC_MANAGER/TEACHER and
-- narrow updates to manager, class teacher or edit-share
-- holder, so the grant alone opens nothing.
INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code = 'EXAMINER' AND p.code = 'quizzes:create'
ON CONFLICT DO NOTHING;
