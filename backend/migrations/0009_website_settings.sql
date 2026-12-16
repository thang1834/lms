-- Website branding settings (GĐ1, API specification 2.14, FR-WEB-01):
-- one row per center plus at most one platform-level row (center_id IS
-- NULL) that a platform SUPER_ADMIN maintains as the default branding.
-- The public GET resolves a center row first, then the platform row,
-- then built-in defaults, so the site renders before any row exists.
-- Colors are stored normalized as lowercase #rrggbb (the handler also
-- accepts #rgb and expands it); the CHECK keeps direct SQL writes to
-- the same shape. Social links and SEO metadata are small fixed-shape
-- JSON objects validated by the handler, never free-form client JSON.
CREATE TABLE website_settings (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    center_id UUID REFERENCES centers(id),
    site_title TEXT NOT NULL DEFAULT 'LMS Center Platform'
        CHECK (char_length(site_title) BETWEEN 1 AND 120),
    site_tagline TEXT,
    logo_url TEXT,
    logo_dark_url TEXT,
    favicon_url TEXT,
    header_bg_color TEXT NOT NULL DEFAULT '#0f172a'
        CHECK (header_bg_color ~ '^#[0-9a-f]{6}$'),
    header_text_color TEXT NOT NULL DEFAULT '#f8fafc'
        CHECK (header_text_color ~ '^#[0-9a-f]{6}$'),
    footer_bg_color TEXT NOT NULL DEFAULT '#0f172a'
        CHECK (footer_bg_color ~ '^#[0-9a-f]{6}$'),
    footer_text_color TEXT NOT NULL DEFAULT '#94a3b8'
        CHECK (footer_text_color ~ '^#[0-9a-f]{6}$'),
    footer_copyright TEXT,
    primary_color TEXT NOT NULL DEFAULT '#0284c7'
        CHECK (primary_color ~ '^#[0-9a-f]{6}$'),
    banner_url TEXT,
    contact_email TEXT,
    contact_phone TEXT,
    hotline TEXT,
    address TEXT,
    social_links JSONB NOT NULL DEFAULT '{}',
    seo_meta JSONB NOT NULL DEFAULT '{}',
    created_by UUID REFERENCES users(id),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID REFERENCES users(id),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE UNIQUE INDEX website_settings_center_idx
    ON website_settings (center_id)
    WHERE center_id IS NOT NULL;
CREATE UNIQUE INDEX website_settings_platform_idx
    ON website_settings ((center_id IS NULL))
    WHERE center_id IS NULL;
