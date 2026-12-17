-- Internal pedagogy notebook and personal exercise template
-- bank: fourth phase-6 teacher slice (issue #10,
-- FR-PEDAGOGY-01 + FR-ASG-BANK-01).
--
-- `pedagogy_notes` is the private per-student notebook shared
-- only by the teaching staff responsible for that student: a
-- teacher or TA who teaches/assists a class the student is
-- actively enrolled in reads every note about the student (so
-- handover between the class teacher and the TA is seamless),
-- writes their own notes, and edits/deletes only their own.
-- Students and parents never see these rows. Decision on
-- managers: SUPER_ADMIN and ACADEMIC_MANAGER get read-only
-- oversight of the whole center (safeguarding and academic
-- quality), CLASS_COORDINATOR gets nothing -- coordination
-- already has the care log for operational follow-up, and the
-- pedagogy notebook stays with teaching staff plus academic
-- oversight. Nobody edits another author's note.
--
-- `exercise_templates` is one teacher's/TA's personal bank of
-- reusable exercise templates (title, description, starter
-- code, test cases, score scale). Only the owner reads or
-- changes a template. Cloning creates a real row in the
-- existing `assignments` table of a class the owner teaches;
-- `assignments.source_template_id` (added below) keeps the
-- provenance. Starter code and test cases stay on the
-- template for now: `assignments` has no columns for them yet
-- (the Monaco/code-editor slice owns that), and test cases
-- must never leak into the student-visible description.
--
-- Same tenant rules as the earlier teacher slices (ADR-0011):
-- center_id on every row, composite foreign keys where the
-- referenced table has (id, center_id), the six ADR-0005
-- audit fields plus soft delete. Student/author/owner
-- references are plain user ids validated in the service
-- (same center, active, role); users have no (id, center_id)
-- unique key because platform accounts have a null center.
CREATE TABLE pedagogy_notes (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    student_id UUID NOT NULL REFERENCES users(id),
    author_id UUID NOT NULL REFERENCES users(id),
    -- Optional class context the observation came from; the
    -- handler requires the author to teach/assist that class
    -- and the student to be actively enrolled in it.
    class_id UUID,
    category TEXT NOT NULL DEFAULT 'progress'
        CHECK (category IN (
            'progress', 'habit', 'difficulty', 'behavior', 'other'
        )),
    attention_level TEXT NOT NULL DEFAULT 'normal'
        CHECK (attention_level IN ('normal', 'watch', 'urgent')),
    title TEXT CHECK (char_length(title) BETWEEN 1 AND 200),
    content TEXT NOT NULL
        CHECK (char_length(content) BETWEEN 1 AND 5000),
    pinned BOOLEAN NOT NULL DEFAULT false,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    FOREIGN KEY (class_id, center_id) REFERENCES classes (id, center_id)
);
CREATE INDEX pedagogy_notes_center_student_idx
    ON pedagogy_notes (center_id, student_id, pinned, created_at)
    WHERE deleted_at IS NULL;
CREATE INDEX pedagogy_notes_center_author_idx
    ON pedagogy_notes (center_id, author_id, created_at)
    WHERE deleted_at IS NULL;

CREATE TABLE exercise_templates (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    owner_id UUID NOT NULL REFERENCES users(id),
    title TEXT NOT NULL CHECK (char_length(title) BETWEEN 1 AND 200),
    description TEXT CHECK (char_length(description) <= 5000),
    starter_code TEXT CHECK (char_length(starter_code) <= 20000),
    test_cases TEXT CHECK (char_length(test_cases) <= 20000),
    category TEXT CHECK (char_length(category) BETWEEN 1 AND 80),
    max_score NUMERIC(6, 2) NOT NULL DEFAULT 10
        CHECK (max_score > 0 AND max_score <= 1000),
    weight NUMERIC(6, 2) NOT NULL DEFAULT 1
        CHECK (weight > 0 AND weight <= 100),
    allow_late BOOLEAN NOT NULL DEFAULT true,
    clone_count INTEGER NOT NULL DEFAULT 0 CHECK (clone_count >= 0),
    last_cloned_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    CHECK ((clone_count = 0) = (last_cloned_at IS NULL))
);
-- One live template title per owner, case-insensitive, so the
-- personal bank stays searchable without near-duplicates.
CREATE UNIQUE INDEX exercise_templates_owner_title_live_idx
    ON exercise_templates (center_id, owner_id, lower(title))
    WHERE deleted_at IS NULL;
CREATE INDEX exercise_templates_center_owner_idx
    ON exercise_templates (center_id, owner_id, updated_at)
    WHERE deleted_at IS NULL;

-- Provenance of an assignment cloned from a template. Null
-- for assignments created directly in a class.
ALTER TABLE assignments
    ADD COLUMN source_template_id UUID;
ALTER TABLE assignments
    ADD CONSTRAINT assignments_source_template_fk
    FOREIGN KEY (source_template_id, center_id)
        REFERENCES exercise_templates (id, center_id);
CREATE INDEX assignments_source_template_idx
    ON assignments (source_template_id)
    WHERE source_template_id IS NOT NULL AND deleted_at IS NULL;

-- RBAC matrix section 3.3 (pedagogy:* / exercise-template:*
-- rows): pedagogy read goes to SUPER_ADMIN and
-- ACADEMIC_MANAGER (whole center, read-only oversight) plus
-- TEACHER/TA narrowed in the handler to students they are
-- responsible for; pedagogy write is TEACHER/TA only, own
-- notes only. The template bank is personal: TEACHER/TA read
-- and write only their own templates, and cloning into a
-- class is TEACHER-only because assignments:create already
-- excludes TA. CLASS_COORDINATOR, EXAMINER, STUDENT, PARENT
-- and PLATFORM_ADMIN receive none of this.
INSERT INTO permissions (code, description) VALUES
    ('pedagogy:read',
        'View internal pedagogy notes of responsible students'),
    ('pedagogy:write',
        'Write own internal pedagogy notes'),
    ('exercise-template:read',
        'View own exercise template bank'),
    ('exercise-template:write',
        'Manage own exercise template bank'),
    ('exercise-template:clone',
        'Clone own exercise template into a taught class')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN ('SUPER_ADMIN', 'ACADEMIC_MANAGER')
    AND p.code = 'pedagogy:read'
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN ('TEACHER', 'TA')
    AND p.code IN (
        'pedagogy:read', 'pedagogy:write',
        'exercise-template:read', 'exercise-template:write'
    )
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code = 'TEACHER'
    AND p.code = 'exercise-template:clone'
ON CONFLICT DO NOTHING;
