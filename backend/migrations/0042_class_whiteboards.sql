-- Digital whiteboard per class session: sixth phase-6 teacher
-- slice (issue #10, FR-COCKPIT-03). The Excalidraw route stays
-- deferred (ADR-0003): the board is a plain Vue/Canvas freehand
-- surface in the Nuxt cockpit, so no React library or iframe
-- bridge joins the bundle. What is stored is the stroke scene
-- itself -- the center's own `lms-whiteboard` version 1 JSON
-- (logical 1600x900 canvas, pen/eraser strokes of [x, y] points)
-- -- not a rendered image, so students replay the exact board
-- the teacher drew and a future export can render from the same
-- scene.
--
-- One live board per session (partial unique index): the board
-- belongs to the lesson, not to whoever happens to draw, so the
-- teacher, the TA and an academic manager all edit the same
-- scene. `scene_version` is the optimistic-concurrency counter:
-- every save bumps it, and a client that sends the version it
-- based its drawing on (`baseVersion`) is refused with
-- VERSION_CONFLICT instead of silently overwriting a colleague's
-- newer strokes. `teacher_id` records the session's effective
-- teacher when the board is first created (architecture group
-- 16); the last editor is `updated_by`. `export_pdf_url` stays
-- null in this slice: PDF export is the planned
-- POST /teacher/whiteboards/{id}/export-pdf endpoint and needs
-- the object-storage decision first, like voice feedback.
--
-- Scene size is capped twice: the service validates the stroke
-- structure and the serialized size (1 MiB), and the CHECK below
-- is the database backstop so no other writer can store an
-- unbounded scene.
--
-- Same tenant rules as the earlier slices (ADR-0011):
-- center_id on the row, composite foreign keys stop
-- cross-tenant references to the session/class, and the six
-- ADR-0005 audit fields plus soft delete are present. The
-- teacher reference is a plain user id validated in the service
-- (session assignment); users have no (id, center_id) unique
-- key because platform accounts have a null center.
--
-- RBAC matrix section 3.3 (whiteboard rows): drawing follows
-- the teaching scope -- ACADEMIC_MANAGER for the whole center
-- and TEACHER/TA for sessions they teach or assist (narrowed in
-- the handler) -- while reading also goes to SUPER_ADMIN and
-- CLASS_COORDINATOR for oversight and to STUDENT for sessions
-- of classes they are actively enrolled in, read-only. PARENT
-- is not granted (the architecture matrix gives parents no
-- whiteboard access), and neither are EXAMINER or
-- PLATFORM_ADMIN.
CREATE TABLE class_whiteboards (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    session_id UUID NOT NULL,
    class_id UUID NOT NULL,
    teacher_id UUID REFERENCES users(id),
    title TEXT
        CHECK (title IS NULL OR char_length(title) BETWEEN 1 AND 200),
    board_data JSONB NOT NULL
        CHECK (octet_length(board_data::text) <= 1048576),
    scene_version BIGINT NOT NULL DEFAULT 1
        CHECK (scene_version >= 1),
    export_pdf_url TEXT
        CHECK (export_pdf_url IS NULL
            OR char_length(export_pdf_url) <= 500),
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
        REFERENCES classes (id, center_id)
);
CREATE UNIQUE INDEX class_whiteboards_session_live_idx
    ON class_whiteboards (session_id)
    WHERE deleted_at IS NULL;
CREATE INDEX class_whiteboards_center_class_idx
    ON class_whiteboards (center_id, class_id, created_at DESC)
    WHERE deleted_at IS NULL;

INSERT INTO permissions (code, description) VALUES
    ('whiteboard:read',
        'View the digital whiteboard of a class session'),
    ('whiteboard:write',
        'Draw and save the digital whiteboard of a class session')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN (
        'SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR',
        'TEACHER', 'TA', 'STUDENT'
    )
    AND p.code = 'whiteboard:read'
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN ('ACADEMIC_MANAGER', 'TEACHER', 'TA')
    AND p.code = 'whiteboard:write'
ON CONFLICT DO NOTHING;
