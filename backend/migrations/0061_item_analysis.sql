-- Post-exam item analysis (phase 9, feature 103, issue
-- #175): actual difficulty, discrimination, per-option
-- selection rates and per-exam/per-class statistics with
-- revise/retire suggestions for poor-quality questions.
--
-- No new table: the analysis is computed on read from the
-- submitted attempts' paper snapshots and answers
-- (migration 0044), so it always reflects the papers
-- students actually held and can never drift from the
-- stored scores. Suggestions are advisory only; nothing
-- here edits or archives a bank question automatically.
--
-- RBAC (issue roles): `item-analysis:read` goes to
-- TEACHER (narrowed to classes they teach in the handler),
-- EXAMINER and ACADEMIC_MANAGER (whole center).
-- SUPER_ADMIN oversight and PLATFORM_ADMIN receive none,
-- matching the issue's role list.
INSERT INTO permissions (code, description) VALUES
    ('item-analysis:read',
     'View post-exam item analysis and question quality suggestions')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN ('ACADEMIC_MANAGER', 'TEACHER', 'EXAMINER')
    AND p.code = 'item-analysis:read'
ON CONFLICT DO NOTHING;
