-- Class Q&A / discussions: phase-4 learning-portal slice (issue
-- #8, question -> answers -> accepted answer; video heartbeat,
-- Monaco/Tiptap, file upload and the detailed rubric are later
-- slices of the same issue).
--
-- Same tenant rules as classes/assignments (ADR-0011): every row
-- carries center_id, deletes are soft, and composite foreign keys
-- stop a question/answer from pointing at another center's class
-- or question. The answer's denormalized class_id is tied to its
-- question by the three-column composite key, so an answer can
-- never sit in a different class than its question. Author
-- references are plain user ids validated in the service (same
-- center, role and class scope); users have no (id, center_id)
-- unique key to reference compositely because platform accounts
-- have a null center.
--
-- Status lifecycle: a question starts `open`, accepting an answer
-- moves it to `answered` (unaccepting returns it to `open`), and
-- a moderator may `closed` it from either state (reopening returns
-- to `answered` when an accepted answer is still set, else
-- `open`). The CHECK constraints keep `open` free of an accepted
-- answer and `answered` always carrying one; a closed question may
-- keep its accepted answer as the recorded resolution. At most one
-- live answer per question is accepted (partial unique index), and
-- `accepted_answer_id` is a composite foreign key added after both
-- tables exist because the two tables reference each other.
CREATE TABLE class_questions (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    class_id UUID NOT NULL,
    author_id UUID NOT NULL REFERENCES users(id),
    title TEXT NOT NULL,
    body TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'open'
        CHECK (status IN ('open', 'answered', 'closed')),
    is_pinned BOOLEAN NOT NULL DEFAULT false,
    accepted_answer_id UUID,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    deleted_at TIMESTAMPTZ,
    CHECK (status <> 'open' OR accepted_answer_id IS NULL),
    CHECK (status <> 'answered' OR accepted_answer_id IS NOT NULL),
    UNIQUE (id, center_id),
    UNIQUE (id, center_id, class_id),
    FOREIGN KEY (class_id, center_id) REFERENCES classes (id, center_id)
);
CREATE INDEX class_questions_class_idx
    ON class_questions (class_id, is_pinned DESC, created_at DESC)
    WHERE deleted_at IS NULL;
CREATE INDEX class_questions_center_idx
    ON class_questions (center_id, created_at) WHERE deleted_at IS NULL;

CREATE TABLE class_answers (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    class_id UUID NOT NULL,
    question_id UUID NOT NULL,
    author_id UUID NOT NULL REFERENCES users(id),
    body TEXT NOT NULL,
    is_accepted BOOLEAN NOT NULL DEFAULT false,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    deleted_at TIMESTAMPTZ,
    UNIQUE (id, center_id),
    FOREIGN KEY (class_id, center_id) REFERENCES classes (id, center_id),
    FOREIGN KEY (question_id, center_id, class_id)
        REFERENCES class_questions (id, center_id, class_id)
);
CREATE INDEX class_answers_question_idx
    ON class_answers (question_id, created_at) WHERE deleted_at IS NULL;
CREATE UNIQUE INDEX class_answers_one_accepted_live_idx
    ON class_answers (question_id)
    WHERE deleted_at IS NULL AND is_accepted;

ALTER TABLE class_questions
    ADD CONSTRAINT class_questions_accepted_answer_fk
    FOREIGN KEY (accepted_answer_id, center_id)
        REFERENCES class_answers (id, center_id);

-- RBAC matrix section 3.8. Discussion read/create go to
-- SUPER_ADMIN, ACADEMIC_MANAGER, CLASS_COORDINATOR, TEACHER, TA
-- and STUDENT (the handler narrows TEACHER/TA to classes they
-- teach or assist and STUDENT to classes they are actively
-- enrolled in; PARENT and EXAMINER are not granted). Moderate
-- (pin, close/reopen, delete others' posts, accept an answer on
-- someone else's question) goes to SUPER_ADMIN, ACADEMIC_MANAGER,
-- CLASS_COORDINATOR and TEACHER (own class). TA may answer in the
-- assisted class but is NOT granted moderate: whether a TA may
-- verify/accept answers is still an open question for the owner
-- in matrix section 7, so this slice does not seed it. The
-- question author may accept an answer to their own question
-- under discussions:create without holding moderate.
-- PLATFORM_ADMIN receives none of these: discussions are tenant
-- data.
INSERT INTO permissions (code, description) VALUES
    ('discussions:read', 'List and view class questions and answers'),
    ('discussions:create', 'Ask and answer class questions'),
    ('discussions:moderate', 'Pin, close and moderate class discussions')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN (
        'SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR',
        'TEACHER', 'TA', 'STUDENT'
    )
    AND p.code IN ('discussions:read', 'discussions:create')
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN (
        'SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR', 'TEACHER'
    )
    AND p.code = 'discussions:moderate'
ON CONFLICT DO NOTHING;
