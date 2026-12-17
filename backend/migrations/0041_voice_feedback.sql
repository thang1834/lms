-- Voice-note feedback on a graded submission: fifth phase-6
-- teacher slice (issue #10, FR-AI-GRD-02). The AI code-grading
-- half of the same requirement (FR-AI-GRD-01) deliberately does
-- not land here: it needs an owner decision on the provider,
-- the cost ceiling and what student code may leave the system.
--
-- A teacher, TA or assigned examiner records 30 seconds to
-- 2 minutes of spoken feedback in the browser and attaches it
-- to one submission; the student (and a linked parent) listens
-- next to the graded work once grades are published, exactly
-- like the written feedback. Several live notes may sit on one
-- submission (for example the class teacher and the TA each
-- leave one); only the author deletes their own note.
--
-- Storage: the architecture names MinIO/S3 for files, but no
-- object storage exists in the deployment yet and choosing one
-- is an infrastructure decision for the owner, so this slice
-- stores only metadata here plus an opaque `storage_key`, and
-- the bytes go through the `storage` adapter in the backend.
-- The one adapter shipped is a local-directory adapter for
-- development and single-node trials, enabled only when
-- VOICE_FEEDBACK_STORAGE_DIR is set; without it, recording
-- answers 503 STORAGE_UNAVAILABLE instead of silently dropping
-- audio. The key never contains a student name (privacy rules
-- section 6) and is never returned to clients.
--
-- Retention: `retention_until` is stamped at creation from
-- VOICE_FEEDBACK_RETENTION_DAYS (default 180 days, an explicit
-- assumption pending the center's media-retention decision;
-- the privacy frame keeps recordings only until grading plus
-- the appeal window). Past that date the note stops being
-- listed or playable for everyone, author included; the
-- physical purge of bytes and metadata (including backups on
-- their cycle) belongs to the future retention job, and a
-- manual delete removes the bytes immediately and soft-deletes
-- the metadata so the audit trail survives.
--
-- Same tenant rules as the earlier slices (ADR-0011):
-- center_id on every row, composite foreign keys where the
-- referenced table has (id, center_id), the six ADR-0005 audit
-- fields plus soft delete. The author reference is a plain
-- user id validated in the service (same center, grading
-- scope); users have no (id, center_id) unique key because
-- platform accounts have a null center.
CREATE TABLE submission_voice_feedback (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    class_id UUID NOT NULL,
    assignment_id UUID NOT NULL,
    submission_id UUID NOT NULL,
    student_id UUID NOT NULL REFERENCES users(id),
    author_id UUID NOT NULL REFERENCES users(id),
    -- Opaque adapter key (voice-feedback/<center>/<id>.<ext>);
    -- unique across live and deleted rows so a key is never
    -- reused for different audio.
    storage_key TEXT NOT NULL UNIQUE
        CHECK (char_length(storage_key) BETWEEN 1 AND 300),
    -- Which adapter holds the bytes, so a future MinIO/S3
    -- adapter can coexist with rows written by the local one
    -- during migration.
    storage_backend TEXT NOT NULL DEFAULT 'local'
        CHECK (storage_backend IN ('local')),
    -- Browser MediaRecorder output: WebM/Opus (Chrome/Edge),
    -- MP4/AAC (Safari) or Ogg/Opus. The service sniffs the
    -- container magic bytes and stores the sniffed type, never
    -- the client-declared one alone.
    content_type TEXT NOT NULL
        CHECK (content_type IN ('audio/webm', 'audio/mp4', 'audio/ogg')),
    size_bytes BIGINT NOT NULL
        CHECK (size_bytes > 0 AND size_bytes <= 8388608),
    -- Client-measured recording length. The server does not
    -- decode audio in this slice, so the 30-120 second window
    -- is enforced on the declared value plus the size cap; a
    -- future media worker can verify the real duration.
    duration_seconds INTEGER NOT NULL
        CHECK (duration_seconds BETWEEN 30 AND 120),
    -- SHA-256 of the stored bytes, hex, for integrity checks
    -- when the bytes move to object storage later.
    checksum_sha256 TEXT NOT NULL
        CHECK (checksum_sha256 ~ '^[0-9a-f]{64}$'),
    retention_until TIMESTAMPTZ NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    FOREIGN KEY (class_id, center_id) REFERENCES classes (id, center_id),
    FOREIGN KEY (assignment_id, center_id)
        REFERENCES assignments (id, center_id),
    FOREIGN KEY (submission_id, center_id)
        REFERENCES assignment_submissions (id, center_id)
);
CREATE INDEX submission_voice_feedback_submission_idx
    ON submission_voice_feedback (submission_id, created_at)
    WHERE deleted_at IS NULL;
CREATE INDEX submission_voice_feedback_center_author_idx
    ON submission_voice_feedback (center_id, author_id, created_at)
    WHERE deleted_at IS NULL;
-- The future retention purge scans by expiry.
CREATE INDEX submission_voice_feedback_retention_idx
    ON submission_voice_feedback (retention_until)
    WHERE deleted_at IS NULL;

-- RBAC matrix section 3.6 (voice-feedback rows): recording and
-- deleting one's own note follow the grading scope, so
-- voice-feedback:create goes to ACADEMIC_MANAGER, TEACHER, TA
-- and EXAMINER (the handler narrows TEACHER/TA to assigned
-- classes and EXAMINER to assignments they are assigned to
-- grade; SUPER_ADMIN and CLASS_COORDINATOR do not grade, so
-- they do not record either). Listening goes to the same
-- grading scope plus STUDENT (own submission) and PARENT
-- (linked child), with student/parent visibility gated on
-- published grades like the written feedback. PLATFORM_ADMIN
-- receives none of this: recordings are tenant data.
INSERT INTO permissions (code, description) VALUES
    ('voice-feedback:create',
        'Record voice-note feedback on a graded submission'),
    ('voice-feedback:read',
        'Listen to voice-note feedback on a submission'),
    ('voice-feedback:delete',
        'Delete own voice-note feedback')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN ('ACADEMIC_MANAGER', 'TEACHER', 'TA', 'EXAMINER')
    AND p.code IN (
        'voice-feedback:create', 'voice-feedback:read',
        'voice-feedback:delete'
    )
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN ('STUDENT', 'PARENT')
    AND p.code = 'voice-feedback:read'
ON CONFLICT DO NOTHING;
