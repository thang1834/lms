-- Course video lessons and anti-skip watch progress: phase-4
-- learning-portal slice (issue #8, the two remaining checklists
-- "video bài giảng chống tua" and "tiến độ học tập theo khoá").
--
-- Same tenant rules as courses/assignments (ADR-0011): every row
-- carries center_id, deletes are soft, and composite foreign keys
-- stop a lesson/progress row from pointing at another center's
-- course or lesson. The progress row's denormalized course_id is
-- tied to its lesson by the three-column composite key, so
-- progress can never sit in a different course than its lesson.
-- The student reference is a plain user id validated in the
-- service (same center, STUDENT role, active enrollment in a
-- class of the course); users have no (id, center_id) unique key
-- to reference compositely because platform accounts have a null
-- center.
--
-- Anti-skip is a deterrent, NOT DRM: the server only trusts its
-- own heartbeat clock. `max_watched_seconds` never decreases,
-- each heartbeat may advance it by at most the real elapsed time
-- since the previous heartbeat (capped per heartbeat) times the
-- maximum credited playback rate plus a small tolerance, and a
-- heartbeat reporting a position beyond that ceiling is clamped
-- to the ceiling and flagged. A determined client can still fake
-- heartbeats over real time, and the video URL itself is a plain
-- link; signed URLs / DRM are later slices. A lesson completes
-- when max_watched reaches 95% of the declared duration (the
-- last seconds are usually credits / outro), which unlocks the
-- next published lesson in sort order.
--
-- courses never received the (id, center_id) unique key the
-- other tenant tables have, so add it here before referencing it
-- compositely from course_lessons.
CREATE UNIQUE INDEX IF NOT EXISTS courses_id_center_unique_idx
    ON courses (id, center_id);

CREATE TABLE course_lessons (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    course_id UUID NOT NULL,
    title TEXT NOT NULL,
    video_url TEXT NOT NULL,
    duration_seconds INTEGER NOT NULL
        CHECK (duration_seconds BETWEEN 1 AND 86400),
    sort_order INTEGER NOT NULL DEFAULT 0
        CHECK (sort_order BETWEEN 0 AND 10000),
    status TEXT NOT NULL DEFAULT 'draft'
        CHECK (status IN ('draft', 'published', 'archived')),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    deleted_at TIMESTAMPTZ,
    UNIQUE (id, center_id),
    UNIQUE (id, center_id, course_id),
    FOREIGN KEY (course_id, center_id) REFERENCES courses (id, center_id)
);
CREATE INDEX course_lessons_course_idx
    ON course_lessons (course_id, sort_order, created_at)
    WHERE deleted_at IS NULL;
CREATE INDEX course_lessons_center_idx
    ON course_lessons (center_id, status) WHERE deleted_at IS NULL;

CREATE TABLE lesson_progress (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    course_id UUID NOT NULL,
    lesson_id UUID NOT NULL,
    student_user_id UUID NOT NULL REFERENCES users(id),
    last_position_seconds INTEGER NOT NULL DEFAULT 0
        CHECK (last_position_seconds >= 0),
    max_watched_seconds INTEGER NOT NULL DEFAULT 0
        CHECK (max_watched_seconds >= 0),
    completed_at TIMESTAMPTZ,
    last_heartbeat_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    deleted_at TIMESTAMPTZ,
    UNIQUE (id, center_id),
    FOREIGN KEY (course_id, center_id) REFERENCES courses (id, center_id),
    FOREIGN KEY (lesson_id, center_id, course_id)
        REFERENCES course_lessons (id, center_id, course_id)
);
CREATE UNIQUE INDEX lesson_progress_lesson_student_live_idx
    ON lesson_progress (lesson_id, student_user_id)
    WHERE deleted_at IS NULL;
CREATE INDEX lesson_progress_course_student_idx
    ON lesson_progress (course_id, student_user_id)
    WHERE deleted_at IS NULL;
CREATE INDEX lesson_progress_center_idx
    ON lesson_progress (center_id, updated_at) WHERE deleted_at IS NULL;

-- RBAC matrix sections 3.2 and 3.8. Lesson read goes to
-- SUPER_ADMIN, ACADEMIC_MANAGER and CLASS_COORDINATOR (whole
-- center), TEACHER/TA (published lessons of courses they teach
-- or assist a class of) and STUDENT (published lessons of a
-- published course they are actively enrolled in through a
-- class; the handler narrows by scope). PARENT is not granted
-- lessons:read: a parent reads the linked child's progress
-- through lesson-progress:read instead and never receives the
-- video URL. Lesson create/update/delete go to SUPER_ADMIN and
-- ACADEMIC_MANAGER, matching courses; TEACHER draft authoring
-- waits for course assignment scope, same as courses.
-- lesson-progress:read follows matrix 3.8 CLASS/OWN/CHILD:
-- managers whole center, TEACHER/TA assigned courses, STUDENT
-- own, PARENT linked child. lesson-progress:update (heartbeat)
-- is STUDENT only, own progress; the server computes completion,
-- the client never declares it. PLATFORM_ADMIN receives none of
-- these: lessons and progress are tenant data.
INSERT INTO permissions (code, description) VALUES
    ('lessons:read', 'List and view course video lessons'),
    ('lessons:create', 'Create course video lessons'),
    ('lessons:update', 'Update course video lessons'),
    ('lessons:delete', 'Soft-delete course video lessons'),
    ('lesson-progress:read', 'View lesson watch progress'),
    ('lesson-progress:update', 'Send watch-progress heartbeats')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN (
        'SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR',
        'TEACHER', 'TA', 'STUDENT'
    )
    AND p.code = 'lessons:read'
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN ('SUPER_ADMIN', 'ACADEMIC_MANAGER')
    AND p.code IN ('lessons:create', 'lessons:update', 'lessons:delete')
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN (
        'SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR',
        'TEACHER', 'TA', 'STUDENT', 'PARENT'
    )
    AND p.code = 'lesson-progress:read'
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code = 'STUDENT'
    AND p.code = 'lesson-progress:update'
ON CONFLICT DO NOTHING;
