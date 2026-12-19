-- Paper exam export and encrypted offline exam packages
-- (phase 9, feature 100, issue #172): staff draw one paper
-- from a quiz mix and fan it out into several paper exam
-- codes (ma de) by deterministic shuffling of the question
-- and option order, print the student paper and the answer
-- key as separate documents, and seal the student papers
-- into an AES-256-GCM package a computer room without
-- network can preload. The sealed payload never contains
-- correct answers; the per-package key is handed to staff
-- once at creation and only its SHA-256 fingerprint is
-- stored, so the database alone cannot open a package.
-- The manifest carries the SHA-256 hash of the sealed
-- payload and an expiry; offline submissions sync back
-- with a client hash over the canonical submission that
-- the server recomputes, so a tampered or re-sent paper is
-- rejected or answered idempotently instead of graded
-- twice. Grading reads the stored variant snapshot, never
-- the live bank.
--
-- Same tenant rules as the earlier slices (ADR-0011):
-- center_id on every business row, composite foreign keys
-- stop cross-tenant quiz/package references, and the six
-- ADR-0005 audit fields plus soft delete are present.
-- The student reference is a plain user id validated in
-- the service, like quiz attempts.
--
-- RBAC: `offline-exams:manage` (create packages, print
-- papers and answer keys, download the sealed package,
-- revoke, read synced submissions) goes to
-- ACADEMIC_MANAGER, TEACHER and EXAMINER, narrowed in the
-- handler to the class teacher for TEACHER exactly like
-- quiz generation. `offline-exams:sync` additionally goes
-- to STUDENT, who may only sync their own submission;
-- staff sync on behalf of a named student (proctor device).
-- SUPER_ADMIN, TA, PARENT, CLASS_COORDINATOR and
-- PLATFORM_ADMIN receive neither permission: the answer
-- key must not widen beyond the exam staff roles.
CREATE TABLE offline_exam_packages (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    quiz_id UUID NOT NULL,
    class_id UUID NOT NULL,
    subject_id UUID NOT NULL,
    -- Human package code, unique per center, printed on the
    -- paper header next to the variant code.
    code TEXT NOT NULL
        CHECK (code ~ '^[A-Z0-9][A-Z0-9_-]{2,49}$'),
    title TEXT NOT NULL
        CHECK (char_length(title) BETWEEN 1 AND 200),
    variant_count INTEGER NOT NULL
        CHECK (variant_count BETWEEN 1 AND 20),
    total_questions INTEGER NOT NULL
        CHECK (total_questions BETWEEN 1 AND 200),
    max_score NUMERIC(8, 2) NOT NULL
        CHECK (max_score > 0),
    duration_minutes INTEGER NOT NULL
        CHECK (duration_minutes BETWEEN 1 AND 600),
    status TEXT NOT NULL DEFAULT 'sealed'
        CHECK (status IN ('sealed', 'revoked')),
    -- Variant snapshots including the answer key, server
    -- side only: [{code, questions: [SnapshotQuestion]}].
    variants JSONB NOT NULL
        CHECK (jsonb_typeof(variants) = 'array'
            AND octet_length(variants::text) <= 4194304),
    -- Hex of nonce || AES-256-GCM ciphertext over the
    -- student-paper payload (no correct answers inside).
    sealed_payload TEXT NOT NULL
        CHECK (sealed_payload ~ '^[0-9a-f]+$'
            AND char_length(sealed_payload) <= 8388608),
    -- SHA-256 hex of the sealed payload bytes (manifest).
    manifest_hash TEXT NOT NULL
        CHECK (manifest_hash ~ '^[0-9a-f]{64}$'),
    -- SHA-256 hex of the per-package key; the key itself
    -- is returned to staff once and never stored.
    key_fingerprint TEXT NOT NULL
        CHECK (key_fingerprint ~ '^[0-9a-f]{64}$'),
    expires_at TIMESTAMPTZ NOT NULL,
    revoked_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    CHECK ((status = 'revoked') = (revoked_at IS NOT NULL)),
    UNIQUE (id, center_id),
    FOREIGN KEY (quiz_id, center_id)
        REFERENCES quizzes (id, center_id),
    FOREIGN KEY (class_id, center_id)
        REFERENCES classes (id, center_id),
    FOREIGN KEY (subject_id, center_id)
        REFERENCES subjects (id, center_id)
);
-- Composite foreign keys reference (id, center_id); PostgreSQL
-- requires the referenced columns to be unique.
ALTER TABLE offline_exam_packages ADD CONSTRAINT offline_exam_packages_id_center_key UNIQUE (id, center_id);
CREATE UNIQUE INDEX offline_exam_packages_code_live_idx
    ON offline_exam_packages (center_id, code)
    WHERE deleted_at IS NULL;
CREATE INDEX offline_exam_packages_quiz_idx
    ON offline_exam_packages (center_id, quiz_id, created_at DESC)
    WHERE deleted_at IS NULL;

CREATE TABLE offline_exam_submissions (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    package_id UUID NOT NULL,
    variant_code TEXT NOT NULL
        CHECK (variant_code ~ '^[0-9]{3}$'),
    student_id UUID NOT NULL REFERENCES users(id),
    -- Client-generated idempotency id from the offline
    -- device; unique per package among live rows.
    client_submission_id TEXT NOT NULL
        CHECK (char_length(client_submission_id) BETWEEN 8 AND 100),
    answers JSONB NOT NULL
        CHECK (jsonb_typeof(answers) = 'array'
            AND octet_length(answers::text) <= 262144),
    -- SHA-256 hex the client computed over the canonical
    -- submission; the server recomputes it before grading.
    submission_hash TEXT NOT NULL
        CHECK (submission_hash ~ '^[0-9a-f]{64}$'),
    score NUMERIC(8, 2) NOT NULL
        CHECK (score >= 0),
    max_score NUMERIC(8, 2) NOT NULL
        CHECK (max_score > 0),
    correct_count INTEGER NOT NULL
        CHECK (correct_count >= 0),
    -- When the student finished offline (client clock,
    -- bound into the submission hash); synced_at is when
    -- the server accepted it.
    submitted_at TIMESTAMPTZ NOT NULL,
    synced_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    UNIQUE (id, center_id),
    FOREIGN KEY (package_id, center_id)
        REFERENCES offline_exam_packages (id, center_id)
);
CREATE UNIQUE INDEX offline_exam_submissions_client_live_idx
    ON offline_exam_submissions (package_id, client_submission_id)
    WHERE deleted_at IS NULL;
CREATE UNIQUE INDEX offline_exam_submissions_student_live_idx
    ON offline_exam_submissions (package_id, student_id)
    WHERE deleted_at IS NULL;
CREATE INDEX offline_exam_submissions_package_idx
    ON offline_exam_submissions (center_id, package_id, synced_at DESC)
    WHERE deleted_at IS NULL;

INSERT INTO permissions (code, description) VALUES
    ('offline-exams:manage',
     'Create paper/offline exam packages, print answer keys, revoke packages'),
    ('offline-exams:sync',
     'Sync offline exam submissions back to the server')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN ('ACADEMIC_MANAGER', 'TEACHER', 'EXAMINER')
    AND p.code = 'offline-exams:manage'
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN ('ACADEMIC_MANAGER', 'TEACHER', 'EXAMINER', 'STUDENT')
    AND p.code = 'offline-exams:sync'
ON CONFLICT DO NOTHING;
