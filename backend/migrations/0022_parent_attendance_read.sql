-- Parent child attendance read and computed absence/late alerts
-- (phase 3, issue #7, closing slice): RBAC matrix 3.5 grants
-- PARENT `attendance:read` in CHILD scope only. The grant alone
-- never opens the session sheet: that handler narrows by staff
-- role and answers SESSION_NOT_FOUND to a parent, while the
-- linked-child and alert endpoints scope by active
-- parent_student_links rows of the caller's center. Alerts are
-- computed on read from student_attendance (absent/late rows of
-- non-cancelled sessions), so no alert table exists and nothing
-- is sent by email or Zalo until a notification channel does.
-- PLATFORM_ADMIN receives nothing: attendance is tenant data.
INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code = 'PARENT'
    AND p.code = 'attendance:read'
ON CONFLICT DO NOTHING;
