-- Global search & quick actions (phase 1, feature 61):
-- one search box over the record types the caller may
-- see (platform-rules.md section 2). This migration adds
-- no business table: it adds the diacritic-folding
-- function the search queries share, trigram indexes on
-- the folded name/title/code expressions so substring
-- matching stays indexed, and the `search:use`
-- permission.
--
-- `search_fold` lower-cases and strips Vietnamese
-- diacritics (precomposed form) so "nguyen" finds
-- "Nguyễn" and "dang" finds "Đặng". The handler folds
-- the query with the identical mapping in Rust
-- (modules/search/handler.rs); keep the two in sync.
-- Decomposed (combining-mark) input is folded on the
-- query side in Rust; stored names are expected in the
-- precomposed form every client sends today.
--
-- RBAC: `search:use` goes to every center role
-- (SUPER_ADMIN, ACADEMIC_MANAGER, CLASS_COORDINATOR,
-- TEACHER, TA, EXAMINER, STUDENT, PARENT); which record
-- types and which rows each role may see is narrowed in
-- the handler query itself, never after fetching.
-- PLATFORM_ADMIN receives nothing: search reads tenant
-- business data. The per-role type grant is an
-- assumption pending the owner's word.
CREATE EXTENSION IF NOT EXISTS pg_trgm;

CREATE OR REPLACE FUNCTION search_fold(input TEXT)
RETURNS TEXT
LANGUAGE sql
IMMUTABLE
PARALLEL SAFE
AS $$
    SELECT translate(
        lower(coalesce(input, '')),
        'àáảãạăắằẳẵặâấầẩẫậèéẻẽẹêếềểễệìíỉĩịòóỏõọôốồổỗộơớờởỡợùúủũụưứừửữựỳýỷỹỵđ',
        'aaaaaaaaaaaaaaaaaeeeeeeeeeeeiiiiiooooooooooooooooouuuuuuuuuuuyyyyyd'
    )
$$;

-- Trigram indexes on the folded expressions the search
-- handler matches with LIKE '%...%'. Partial on live
-- rows where the table soft-deletes.
CREATE INDEX users_search_fold_name_idx
    ON users USING gin ((search_fold(full_name)) gin_trgm_ops);
CREATE INDEX classes_center_search_fold_name_idx
    ON classes USING gin ((search_fold(name)) gin_trgm_ops)
    WHERE deleted_at IS NULL;
CREATE INDEX classes_center_search_fold_code_idx
    ON classes USING gin ((search_fold(code)) gin_trgm_ops)
    WHERE deleted_at IS NULL;
CREATE INDEX courses_center_search_fold_name_idx
    ON courses USING gin ((search_fold(name)) gin_trgm_ops)
    WHERE deleted_at IS NULL;
CREATE INDEX courses_center_search_fold_code_idx
    ON courses USING gin ((search_fold(code)) gin_trgm_ops)
    WHERE deleted_at IS NULL;
CREATE INDEX subjects_center_search_fold_name_idx
    ON subjects USING gin ((search_fold(name)) gin_trgm_ops)
    WHERE deleted_at IS NULL;
CREATE INDEX subjects_center_search_fold_code_idx
    ON subjects USING gin ((search_fold(code)) gin_trgm_ops)
    WHERE deleted_at IS NULL;
CREATE INDEX assignments_center_search_fold_title_idx
    ON assignments USING gin ((search_fold(title)) gin_trgm_ops)
    WHERE deleted_at IS NULL;
CREATE INDEX tuition_invoices_search_fold_title_idx
    ON tuition_invoices USING gin ((search_fold(title)) gin_trgm_ops)
    WHERE deleted_at IS NULL;

INSERT INTO permissions (code, description) VALUES
    ('search:use', 'Use global search over records the role may see')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM roles r CROSS JOIN permissions p
WHERE r.code IN (
        'SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR',
        'TEACHER', 'TA', 'EXAMINER', 'STUDENT', 'PARENT'
    )
    AND p.code = 'search:use'
ON CONFLICT DO NOTHING;
