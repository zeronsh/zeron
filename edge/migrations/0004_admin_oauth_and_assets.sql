-- Single-use OAuth authorization codes, rotating refresh token families,
-- and page-to-asset ownership links for Zeron Admin (admin.zeron.sh / pages.zeron.sh).
-- Applies cleanly on top of 0001_errors.sql, 0002_pages.sql, and 0003_pr_reviews.sql.

CREATE TABLE IF NOT EXISTS admin_oauth_codes (
  jti TEXT PRIMARY KEY,
  client_id TEXT NOT NULL,
  user_id TEXT NOT NULL,
  expires_at INTEGER NOT NULL,
  consumed_at INTEGER,
  created_at INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_admin_oauth_codes_expires
  ON admin_oauth_codes(expires_at);

CREATE TABLE IF NOT EXISTS admin_oauth_refresh_tokens (
  jti TEXT PRIMARY KEY,
  family_id TEXT NOT NULL,
  client_id TEXT NOT NULL,
  user_id TEXT NOT NULL,
  expires_at INTEGER NOT NULL,
  rotated_at INTEGER,
  revoked_at INTEGER,
  replaced_by TEXT,
  created_at INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_admin_oauth_refresh_family
  ON admin_oauth_refresh_tokens(family_id);

CREATE INDEX IF NOT EXISTS idx_admin_oauth_refresh_expires
  ON admin_oauth_refresh_tokens(expires_at);

CREATE TABLE IF NOT EXISTS admin_page_asset_links (
  page_id TEXT NOT NULL,
  asset_id TEXT NOT NULL,
  created_at INTEGER NOT NULL,
  PRIMARY KEY (page_id, asset_id)
);

CREATE INDEX IF NOT EXISTS idx_admin_page_asset_links_asset
  ON admin_page_asset_links(asset_id);
