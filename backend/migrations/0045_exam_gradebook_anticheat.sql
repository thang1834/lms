-- Exam gradebook sync and basic anti-cheating (phase 7,
-- issue #11, the rest of FR-QUIZ-03): the class gradebook
-- gains quiz columns computed from submitted attempts (the
-- same read-model approach as assignment cells, so there is
-- still no second grade store), a student holds at most one
-- live exam session across every quiz, and integrity events
-- (tab switch, window blur, fullscreen exit, copy/paste
-- attempts) plus late submissions are logged per attempt for
-- staff review. Full browser lockdown (tab pinning, camera)
-- stays with subsystem 44; this slice only records signals,
-- it never auto-penalizes a score.
--
-- `quizzes.gradebook_weight` mirrors the assignment weight
-- coefficient (migration 0027): how strongly this quiz counts
-- in the weighted gradebook average, default 1. The best
-- submitted attempt per student (by percent, because each
-- paper's max score can differ with question points) is the
-- cell that counts.
--
-- One live session: migration 0044 already stopped two
-- in-progress attempts on the same quiz; this slice widens
-- the rule to every quiz at once. Existing duplicate
-- in-progress attempts of one student (possible before this
-- rule) keep only the newest session; the older ones are
-- expired here so the unique index can be created -- they
-- were abandoned sessions the student could no longer be
-- sitting in parallel. The handler expires stale sessions
-- past their deadline before refusing a new start with
-- QUIZ_ATTEMPT_IN_PROGRESS, so an abandoned paper never
-- blocks a student forever.
--
-- `quiz_attempt_events` is an append-only integrity log:
-- client-reported events (source 'client', only while the
-- attempt is in progress, capped per attempt in the handler)
-- and server-recorded late submissions (source 'server'):
-- `late_submission` when a submit lands after the nominal
-- deadline but inside the grace period and is accepted
-- (`quiz_attempts.submitted_late`/`late_seconds` carry the
-- same fact on the attempt), `late_submission_rejected`
-- when it lands after the grace period and expires the
-- attempt. `occurred_at` is the server receipt time; client
-- clocks are not trusted. Same tenant rules as 0044:
-- center_id on every row, composite foreign keys to the
-- attempt and quiz, six ADR-0005 audit fields plus soft
-- delete. The student reference is a plain user id like in
-- 0044. Reporting an event needs the new
-- `quiz-attempts:report-event` permission (STUDENT, own
-- attempt only); reading the log reuses `quiz-attempts:read`
-- with the attempt read scope minus PARENT.
ALTER TABLE quizzes
    ADD COLUMN gradebook_weight NUMERIC(6, 2) NOT NULL DEFAULT 1
        CHECK (gradebook_weight > 0 AND gradebook_weight <= 100);

ALTER TABLE quiz_attempts
    ADD COLUMN submitted_late BOOLEAN NOT NULL DEFAULT false,
    ADD COLUMN late_seconds INTEGER
        CHECK (late_seconds IS NULL OR late_seconds >= 0);

UPDATE quiz_attempts
SET status = 'expired', updated_at = now()
WHERE id IN (
    SELECT id FROM (
        SELECT id,
               row_number() OVER (
                   PARTITION BY student_id
                   ORDER BY started_at DESC, id DESC
               ) AS session_rank
        FROM quiz_attempts
        WHERE status = 'in_progress' AND deleted_at IS NULL
    ) ranked
    WHERE session_rank > 1
);

CREATE UNIQUE INDEX quiz_attempts_one_live_session_idx
    ON quiz_attempts (student_id)
    WHERE deleted_at IS NULL AND status = 'in_progress';

CREATE TABLE quiz_attempt_events (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    attempt_id UUID NOT NULL,
    quiz_id UUID NOT NULL,
    student_id UUID NOT NULL REFERENCES users(id),
    event_type TEXT NOT NULL
        CHECK (event_type IN (
            'tab_hidden', 'window_blur', 'fullscreen_exit',
            'copy_attempt', 'paste_attempt',
            'late_submission', 'late_submission_rejected'
        )),
    source TEXT NOT NULL
        CHECK (source IN ('client', 'server')),
    detail TEXT
        CHECK (detail IS NULL
            OR char_length(detail) BETWEEN 1 AND 500),
    occurred_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    deleted_at TIMESTAMPTZ,
    deleted_by UUID REFERENCES users(id),
    CHECK ((event_type IN (
                'late_submission', 'late_submission_rejected'
            )) = (source = 'server')),
    UNIQUE (id, center_id),
    FOREIGN KEY (attempt_id, center_id)
        REFERENCES quiz_attempts (id, center_id),
    FOREIGN KEY (quiz_id, center_id)
        REFERENCES quizzes (id, center_id)
);
CREATE INDEX quiz_attempt_events_attempt_idx
    ON quiz_attempt_events (attempt_id, occurred_at, id)
    WHERE deleted_at IS NULL;

INSERT INTO permissions (code, description) VALUES
    ('quiz-attempts:report-event',
     'Report an integrity event on the caller''s own in-progress quiz attempt')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code = 'STUDENT'
    AND p.code = 'quiz-attempts:report-event'
ON CONFLICT DO NOTHING;
