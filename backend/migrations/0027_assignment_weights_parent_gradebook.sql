-- Assignment grade weights and the parent gradebook read: phase-4
-- learning-portal slice (issue #8, weighted gradebook after the
-- rubric slice in 0025 and the Q&A inbox in 0026).
--
-- `assignments.weight` is the gradebook coefficient of one
-- assignment: the class gradebook averages each student's visible
-- graded cells as sum(score / max_score * weight) / sum(weight),
-- reported as a percent, so a heavier assignment moves the average
-- more without changing its own score scale. Existing assignments
-- default to weight 1, which keeps their gradebook average exactly
-- the previous unweighted mean. The service validates the same
-- range before writing (finite, greater than 0, at most 100, two
-- decimals); the CHECK keeps the stored value sane regardless.
-- Setting the weight reuses assignments:create/assignments:update
-- (SUPER_ADMIN/ACADEMIC_MANAGER whole center, TEACHER own classes);
-- the course-level gradebook:configure proposal/approval flow of
-- RBAC matrix 3.6 remains a later slice.
--
-- RBAC matrix section 3.6 already scopes gradebook:read to PARENT
-- in CHILD scope and classes:read to PARENT for related classes;
-- this migration adds those two grants so a parent can discover the
-- classes a linked child is actively enrolled in and read the
-- gradebook rows of exactly those children, published scores only.
-- The handlers narrow by the active parent_student_links row
-- themselves and keep answering CLASS_NOT_FOUND to an unlinked
-- parent, so the grants open no other class or grade data: the
-- assignment list and submission sheet still refuse a parent, and
-- sessions/enrollments reads are not granted here.
-- PLATFORM_ADMIN receives none of these: grades are tenant data.
ALTER TABLE assignments
    ADD COLUMN weight NUMERIC(6, 2) NOT NULL DEFAULT 1
        CHECK (weight > 0 AND weight <= 100);

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code = 'PARENT'
    AND p.code IN ('gradebook:read', 'classes:read')
ON CONFLICT DO NOTHING;
