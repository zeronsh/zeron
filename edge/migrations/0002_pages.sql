-- Zeron Admin Pages storage (D1 / SQLite).
-- HTML blobs and uploaded media live in R2 (`BLOBS` binding) under
-- `admin-pages/blobs/<sha256>.html` and `admin-pages/assets/<assetId>`.
-- Apply locally:  npx wrangler d1 migrations apply zeron-errors --local
-- Apply remote:   npx wrangler d1 migrations apply zeron-errors --remote

CREATE TABLE IF NOT EXISTS admin_pages (
  id TEXT PRIMARY KEY,
  slug TEXT NOT NULL,
  title TEXT NOT NULL,
  description TEXT,
  visibility TEXT NOT NULL DEFAULT 'private',
  created_by_id TEXT NOT NULL,
  created_by_email TEXT NOT NULL,
  created_by_name TEXT,
  updated_by_id TEXT NOT NULL,
  updated_by_email TEXT NOT NULL,
  updated_by_name TEXT,
  current_version INTEGER NOT NULL DEFAULT 1,
  current_hash TEXT NOT NULL,
  current_size_bytes INTEGER NOT NULL DEFAULT 0,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL,
  deleted_at INTEGER
);

CREATE UNIQUE INDEX IF NOT EXISTS idx_admin_pages_active_slug
  ON admin_pages (slug)
  WHERE deleted_at IS NULL;

CREATE INDEX IF NOT EXISTS idx_admin_pages_active_updated
  ON admin_pages (deleted_at, updated_at DESC);

CREATE INDEX IF NOT EXISTS idx_admin_pages_visibility_updated
  ON admin_pages (visibility, deleted_at, updated_at DESC);

CREATE INDEX IF NOT EXISTS idx_admin_pages_author
  ON admin_pages (created_by_email, deleted_at);

CREATE TABLE IF NOT EXISTS admin_page_versions (
  page_id TEXT NOT NULL,
  version INTEGER NOT NULL,
  title TEXT NOT NULL,
  description TEXT,
  note TEXT,
  content_hash TEXT NOT NULL,
  size_bytes INTEGER NOT NULL,
  created_by_id TEXT NOT NULL,
  created_by_email TEXT NOT NULL,
  created_by_name TEXT,
  created_at INTEGER NOT NULL,
  PRIMARY KEY (page_id, version),
  FOREIGN KEY (page_id) REFERENCES admin_pages(id) ON DELETE CASCADE
);

CREATE INDEX IF NOT EXISTS idx_admin_page_versions_page_desc
  ON admin_page_versions (page_id, version DESC);

CREATE TABLE IF NOT EXISTS admin_page_audit (
  id TEXT PRIMARY KEY,
  page_id TEXT NOT NULL,
  version INTEGER,
  action TEXT NOT NULL,
  actor_id TEXT NOT NULL,
  actor_email TEXT NOT NULL,
  actor_name TEXT,
  detail_json TEXT,
  created_at INTEGER NOT NULL,
  FOREIGN KEY (page_id) REFERENCES admin_pages(id) ON DELETE CASCADE
);

CREATE INDEX IF NOT EXISTS idx_admin_page_audit_page_created
  ON admin_page_audit (page_id, created_at DESC);

CREATE TABLE IF NOT EXISTS admin_page_assets (
  id TEXT PRIMARY KEY,
  content_type TEXT NOT NULL,
  size_bytes INTEGER NOT NULL,
  r2_key TEXT NOT NULL,
  uploaded_by_id TEXT NOT NULL,
  uploaded_by_email TEXT NOT NULL,
  created_at INTEGER NOT NULL
);
