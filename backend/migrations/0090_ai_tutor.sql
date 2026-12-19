-- AI tutor by curriculum (phase 4, feature 62):
-- per-center tutor sessions owned by one STUDENT,
-- TEACHER or TA, optionally scoped to one published
-- course the owner may reach, and one exchange row per
-- question with the answer the server composed.
--
-- Boundary, stated plainly: this slice calls NO
-- external AI provider and runs NO generative model.
-- The owner has not decided the AI provider, its cost
-- or what learner data may leave the center, so the
-- answer is LOCAL and EXTRACTIVE only: the handler
-- ranks the center's own published lessons, courses,
-- subjects and visible library documents by folded
-- keyword overlap with the question and quotes the
-- best matching excerpts verbatim with citations
-- (snapshot rows below, so a later edit or soft delete
-- of the source never rewrites history). When nothing
-- matches well enough the exchange is stored as
-- `no_answer` with a fixed Vietnamese refusal instead
-- of an invented answer. Lesson bodies, document file
-- bytes and embeddings are not read: lessons carry a
-- title only and documents metadata plus description
-- in this codebase today.
--
-- Assumptions pending the owner's word: the extractive
-- ranking and its confidence threshold, at most 3
-- citations per answer, at most 200 questions per
-- session, sessions `active`/`closed` (closed may
-- reopen, asking in a closed session is refused),
-- TEACHER oversight over the whole center, managers
-- read-only (they cannot ask in someone else's
-- session), PARENT/EXAMINER receive nothing, and the
-- role grants below. Audit metadata carries ids,
-- status, confidence and citation counts only --
-- never question, answer, excerpt or title text.
--
-- RBAC: `ai-tutor:read` goes to SUPER_ADMIN,
-- ACADEMIC_MANAGER, CLASS_COORDINATOR, TEACHER, TA
-- and STUDENT (the handler narrows TA/STUDENT to
-- their own sessions and the summary to oversight
-- roles); `ai-tutor:use` goes to STUDENT, TEACHER
-- and TA for their own sessions, questions and
-- feedback. PLATFORM_ADMIN receives nothing: tutor
-- sessions are tenant learning data. Handlers also
-- require a matrix role plus a center scope, so a
-- custom role holding a permission alone reaches
-- nothing.
CREATE TABLE ai_tutor_sessions (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    owner_user_id UUID NOT NULL REFERENCES users(id),
    -- Optional course scope; composite key blocks a
    -- session pointing at another center's course.
    course_id UUID,
    title TEXT NOT NULL
        CHECK (char_length(title) BETWEEN 1 AND 200),
    status TEXT NOT NULL DEFAULT 'active'
        CHECK (status IN ('active', 'closed')),
    last_question_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    FOREIGN KEY (course_id, center_id)
        REFERENCES courses(id, center_id),
    UNIQUE (id, center_id)
);
CREATE INDEX ai_tutor_sessions_center_status_idx
    ON ai_tutor_sessions (center_id, status, updated_at DESC)
    WHERE deleted_at IS NULL;
CREATE INDEX ai_tutor_sessions_owner_idx
    ON ai_tutor_sessions (center_id, owner_user_id, updated_at DESC)
    WHERE deleted_at IS NULL;

-- One row per question: the question as asked, the
-- extractive answer (or the fixed no-answer refusal),
-- the keyword confidence behind it and the owner's
-- helpful/not_helpful feedback. Rows are never edited
-- except for feedback.
CREATE TABLE ai_tutor_exchanges (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    session_id UUID NOT NULL,
    question TEXT NOT NULL
        CHECK (char_length(question) BETWEEN 1 AND 1000),
    answer TEXT NOT NULL
        CHECK (char_length(answer) BETWEEN 1 AND 4000),
    answer_status TEXT NOT NULL
        CHECK (answer_status IN ('answered', 'no_answer')),
    -- Distinct meaningful question terms found in the
    -- best source, as a percent 0-100.
    confidence_percent INTEGER NOT NULL
        CHECK (confidence_percent BETWEEN 0 AND 100),
    feedback TEXT
        CHECK (feedback IS NULL
            OR feedback IN ('helpful', 'not_helpful')),
    feedback_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    CHECK ((feedback IS NULL) = (feedback_at IS NULL)),
    FOREIGN KEY (session_id, center_id)
        REFERENCES ai_tutor_sessions(id, center_id),
    UNIQUE (id, center_id)
);
CREATE INDEX ai_tutor_exchanges_session_idx
    ON ai_tutor_exchanges (session_id, created_at)
    WHERE deleted_at IS NULL;
CREATE INDEX ai_tutor_exchanges_center_time_idx
    ON ai_tutor_exchanges (center_id, created_at DESC)
    WHERE deleted_at IS NULL;

-- Citation snapshots for one answered exchange: which
-- center record the excerpt came from, its title and
-- the verbatim excerpt at answer time. `source_id` is
-- polymorphic (lesson/course/subject/document) so it
-- carries no foreign key; the handler only ever
-- writes ids it just read inside the caller's center
-- and scope.
CREATE TABLE ai_tutor_citations (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    exchange_id UUID NOT NULL,
    rank INTEGER NOT NULL CHECK (rank BETWEEN 1 AND 3),
    source_type TEXT NOT NULL
        CHECK (source_type IN (
            'lesson', 'course', 'subject', 'document')),
    source_id UUID NOT NULL,
    source_title TEXT NOT NULL
        CHECK (char_length(source_title) BETWEEN 1 AND 300),
    excerpt TEXT NOT NULL
        CHECK (char_length(excerpt) BETWEEN 1 AND 1000),
    score_percent INTEGER NOT NULL
        CHECK (score_percent BETWEEN 0 AND 100),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (id, center_id),
    UNIQUE (exchange_id, rank),
    FOREIGN KEY (exchange_id, center_id)
        REFERENCES ai_tutor_exchanges(id, center_id)
);
CREATE INDEX ai_tutor_citations_exchange_idx
    ON ai_tutor_citations (exchange_id, rank);

INSERT INTO permissions (code, description) VALUES
    ('ai-tutor:read',
     'View AI tutor sessions and exchanges (own, or whole center for oversight roles) and the oversight summary'),
    ('ai-tutor:use',
     'Open own AI tutor sessions, ask curriculum questions and rate answers')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN (
        'SUPER_ADMIN', 'ACADEMIC_MANAGER',
        'CLASS_COORDINATOR', 'TEACHER', 'TA', 'STUDENT')
    AND p.code = 'ai-tutor:read'
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN ('TEACHER', 'TA', 'STUDENT')
    AND p.code = 'ai-tutor:use'
ON CONFLICT DO NOTHING;
