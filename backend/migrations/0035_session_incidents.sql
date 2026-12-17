-- Session incident reports: phase-5 coordinator slice (issue #9,
-- FR-COORD-INCIDENT-01), after the today board (0030), class
-- broadcasts (0031), student care logs (0032), class
-- transfer/deferral requests (0033) and makeup sessions (0034).
--
-- One row is one operational incident reported against one class
-- session: facility/operations failures (power outage, LAN drop,
-- broken air conditioning or projector), a teacher falling ill
-- mid-session, or an emergency room/online-link change. The row
-- stores the immediate action taken on the spot, the severity
-- assessment and the handling lifecycle
-- open -> in_progress -> resolved -> closed (resolved may reopen
-- to in_progress; closed is terminal), so the summary endpoint
-- can report counts by category/severity/status to the board of
-- directors and the technical team. Resolving or closing stamps
-- resolved_by/resolved_at; reopening clears them, and the CHECK
-- below keeps that pairing true at the database level.
--
-- Same tenant rules as the other coordinator slices (ADR-0011):
-- every row carries center_id, composite foreign keys stop
-- cross-tenant references to the session/class, and the six
-- ADR-0005 audit fields plus soft delete are present. The
-- reporter/resolver references are plain user ids validated in
-- the service (same center; TEACHER/TA only for sessions they
-- effectively teach or assist), like care-log references: users
-- have no (id, center_id) unique key because platform accounts
-- have a null center.
--
-- RBAC matrix section 3.3 (coordinator:incidents-* rows):
-- incidents-read and incidents-report go to SUPER_ADMIN,
-- ACADEMIC_MANAGER and CLASS_COORDINATOR for the whole center,
-- plus TEACHER/TA narrowed in the handler to incidents of
-- sessions they effectively teach/assist or reported themselves
-- (report: only their own sessions). incidents-update (status /
-- resolution handling) stays with the three coordinator roles.
-- EXAMINER and PLATFORM_ADMIN receive none of this: incident
-- reports are tenant operations data.
CREATE TABLE session_incidents (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID NOT NULL REFERENCES centers(id),
    session_id UUID NOT NULL,
    class_id UUID NOT NULL,
    category TEXT NOT NULL
        CHECK (category IN ('power_outage', 'network_outage',
                            'equipment_failure', 'facility_issue',
                            'teacher_unavailable',
                            'room_or_link_change', 'other')),
    severity TEXT NOT NULL DEFAULT 'medium'
        CHECK (severity IN ('low', 'medium', 'high', 'critical')),
    status TEXT NOT NULL DEFAULT 'open'
        CHECK (status IN ('open', 'in_progress', 'resolved',
                          'closed')),
    description TEXT NOT NULL
        CHECK (char_length(description) BETWEEN 1 AND 2000),
    immediate_action TEXT
        CHECK (char_length(immediate_action) <= 1000),
    resolution_note TEXT
        CHECK (char_length(resolution_note) <= 1000),
    occurred_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    reported_by UUID REFERENCES users(id),
    resolved_at TIMESTAMPTZ,
    resolved_by UUID REFERENCES users(id),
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
        REFERENCES classes (id, center_id),
    CHECK (
        (status IN ('open', 'in_progress')
            AND resolved_at IS NULL AND resolved_by IS NULL)
        OR (status IN ('resolved', 'closed')
            AND resolved_at IS NOT NULL AND resolved_by IS NOT NULL)
    )
);
CREATE INDEX session_incidents_center_status_idx
    ON session_incidents (center_id, status, created_at DESC)
    WHERE deleted_at IS NULL;
CREATE INDEX session_incidents_center_severity_idx
    ON session_incidents (center_id, severity, created_at DESC)
    WHERE deleted_at IS NULL;
CREATE INDEX session_incidents_session_idx
    ON session_incidents (center_id, session_id, created_at DESC)
    WHERE deleted_at IS NULL;
CREATE INDEX session_incidents_class_idx
    ON session_incidents (center_id, class_id, created_at DESC)
    WHERE deleted_at IS NULL;

INSERT INTO permissions (code, description) VALUES
    ('coordinator:incidents-read',
        'View session incident reports and the incident summary'),
    ('coordinator:incidents-report',
        'Report an operational incident for a class session'),
    ('coordinator:incidents-update',
        'Update incident status and resolution handling')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN (
        'SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR',
        'TEACHER', 'TA'
    )
    AND p.code IN (
        'coordinator:incidents-read',
        'coordinator:incidents-report'
    )
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN ('SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR')
    AND p.code = 'coordinator:incidents-update'
ON CONFLICT DO NOTHING;
