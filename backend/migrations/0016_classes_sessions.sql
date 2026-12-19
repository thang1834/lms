-- Composite foreign keys below reference (id, center_id), which
-- PostgreSQL only accepts when the referenced columns are unique.
ALTER TABLE courses ADD CONSTRAINT courses_id_center_key UNIQUE (id, center_id);
ALTER TABLE rooms ADD CONSTRAINT rooms_id_center_key UNIQUE (id, center_id);

-- Classes and class sessions: phase-3 scheduling core (issue #6).
--
-- Same tenant rules as campuses/courses (ADR-0011): every row carries
-- center_id, deletes are soft, class codes are unique among live rows
-- of the center, and composite foreign keys stop a class/session from
-- pointing at another center's course, campus, room or class.
-- Teacher/assistant references are plain user ids validated in the
-- service (same center, active, holding TEACHER/TA); users have no
-- (id, center_id) unique key to reference compositely because
-- platform accounts have a null center.
--
-- Room/teacher double-booking is prevented in the service inside a
-- transaction serialized per center with an advisory lock, instead of
-- a tstzrange exclusion constraint: that would need the btree_gist
-- extension on every deployment, while the lock keeps the rule in one
-- place for room, teacher and assistant conflicts alike.
CREATE TABLE classes (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    course_id UUID NOT NULL,
    campus_id UUID NOT NULL,
    code TEXT NOT NULL,
    name TEXT NOT NULL,
    teacher_id UUID REFERENCES users(id),
    assistant_id UUID REFERENCES users(id),
    capacity INTEGER NOT NULL DEFAULT 20
        CHECK (capacity BETWEEN 1 AND 500),
    start_date DATE NOT NULL,
    end_date DATE,
    status TEXT NOT NULL DEFAULT 'planned'
        CHECK (status IN ('planned', 'ongoing', 'completed', 'cancelled')),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    deleted_at TIMESTAMPTZ,
    CHECK (end_date IS NULL OR end_date >= start_date),
    UNIQUE (id, center_id),
    FOREIGN KEY (course_id, center_id) REFERENCES courses (id, center_id),
    FOREIGN KEY (campus_id, center_id) REFERENCES campuses (id, center_id)
);
CREATE UNIQUE INDEX classes_center_code_live_idx
    ON classes (center_id, code) WHERE deleted_at IS NULL;
CREATE INDEX classes_center_status_idx
    ON classes (center_id, status) WHERE deleted_at IS NULL;
CREATE INDEX classes_center_teacher_idx
    ON classes (center_id, teacher_id) WHERE deleted_at IS NULL;

CREATE TABLE class_sessions (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    class_id UUID NOT NULL,
    room_id UUID,
    teacher_id UUID REFERENCES users(id),
    assistant_id UUID REFERENCES users(id),
    starts_at TIMESTAMPTZ NOT NULL,
    ends_at TIMESTAMPTZ NOT NULL,
    status TEXT NOT NULL DEFAULT 'scheduled'
        CHECK (status IN ('scheduled', 'completed', 'cancelled')),
    topic TEXT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    deleted_at TIMESTAMPTZ,
    CHECK (ends_at > starts_at),
    UNIQUE (id, center_id),
    FOREIGN KEY (class_id, center_id) REFERENCES classes (id, center_id),
    FOREIGN KEY (room_id, center_id) REFERENCES rooms (id, center_id)
);
CREATE UNIQUE INDEX class_sessions_class_start_live_idx
    ON class_sessions (class_id, starts_at) WHERE deleted_at IS NULL;
CREATE INDEX class_sessions_center_time_idx
    ON class_sessions (center_id, starts_at, ends_at)
    WHERE deleted_at IS NULL AND status <> 'cancelled';
CREATE INDEX class_sessions_room_time_idx
    ON class_sessions (room_id, starts_at, ends_at)
    WHERE deleted_at IS NULL AND status <> 'cancelled';
CREATE INDEX class_sessions_teacher_time_idx
    ON class_sessions (teacher_id, starts_at, ends_at)
    WHERE deleted_at IS NULL AND status <> 'cancelled';
CREATE INDEX class_sessions_assistant_time_idx
    ON class_sessions (assistant_id, starts_at, ends_at)
    WHERE deleted_at IS NULL AND status <> 'cancelled';

-- RBAC matrix section 3.4. Read goes to SUPER_ADMIN,
-- ACADEMIC_MANAGER, CLASS_COORDINATOR and TEACHER (the handler narrows
-- TEACHER to classes they teach; TA/EXAMINER/STUDENT/PARENT conditional
-- read waits for enrollment/assignment scope, so it is not granted
-- yet). Create/update/cancel go to SUPER_ADMIN and ACADEMIC_MANAGER
-- (CLASS_COORDINATOR campus scope waits for campus assignment).
-- PLATFORM_ADMIN receives none of these: scheduling is tenant data.
INSERT INTO permissions (code, description) VALUES
    ('classes:read', 'List and view classes'),
    ('classes:create', 'Create classes'),
    ('classes:update', 'Update classes'),
    ('classes:cancel', 'Cancel and soft-delete classes'),
    ('sessions:read', 'List and view class sessions'),
    ('sessions:create', 'Create and generate class sessions'),
    ('sessions:update', 'Update class sessions'),
    ('sessions:reschedule', 'Reschedule class sessions'),
    ('sessions:cancel', 'Cancel and soft-delete class sessions')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN (
        'SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR', 'TEACHER'
    )
    AND p.code IN ('classes:read', 'sessions:read')
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN ('SUPER_ADMIN', 'ACADEMIC_MANAGER')
    AND p.code IN (
        'classes:create', 'classes:update', 'classes:cancel',
        'sessions:create', 'sessions:update', 'sessions:reschedule',
        'sessions:cancel'
    )
ON CONFLICT DO NOTHING;
