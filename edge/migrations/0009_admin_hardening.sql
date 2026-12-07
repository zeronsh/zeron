-- Security, atomicity, and concurrency hardening for Zeron Admin:
-- 1. Immutable per-version page asset links (`admin_page_version_assets`) joined on `current_version`.
-- 2. Encrypted server-side OAuth grant storage (`admin_oauth_codes.encrypted_grant`) for opaque auth codes.
-- 3. Authoritative OAuth refresh token families (`admin_oauth_refresh_families`) for atomic revocation.
-- 4. Per-connection refresh leases (`admin_refresh_locks`) to serialize ChatGPT token refreshes.
-- Applies cleanly on top of 0004_admin_oauth_and_assets.sql and 0007_chatgpt_pool.sql.

CREATE TABLE IF NOT EXISTS admin_page_version_assets (
  page_id TEXT NOT NULL,
  version INTEGER NOT NULL,
  asset_id TEXT NOT NULL,
  created_at INTEGER NOT NULL,
  PRIMARY KEY (page_id, version, asset_id)
);

CREATE INDEX IF NOT EXISTS idx_admin_page_version_assets_asset
  ON admin_page_version_assets(asset_id);

INSERT OR IGNORE INTO admin_page_version_assets (page_id, version, asset_id, created_at)
SELECT l.page_id, p.current_version, l.asset_id, l.created_at
FROM admin_page_asset_links l
INNER JOIN admin_pages p ON p.id = l.page_id;

ALTER TABLE admin_oauth_codes ADD COLUMN encrypted_grant TEXT;

CREATE TABLE IF NOT EXISTS admin_oauth_refresh_families (
  family_id TEXT PRIMARY KEY,
  client_id TEXT NOT NULL,
  user_id TEXT NOT NULL,
  revoked_at INTEGER,
  created_at INTEGER NOT NULL
);

INSERT OR IGNORE INTO admin_oauth_refresh_families (family_id, client_id, user_id, revoked_at, created_at)
SELECT
  family_id,
  MIN(client_id),
  MIN(user_id),
  MAX(revoked_at),
  MIN(created_at)
FROM admin_oauth_refresh_tokens
GROUP BY family_id;

CREATE TABLE IF NOT EXISTS admin_refresh_locks (
  connection_id TEXT PRIMARY KEY,
  owner_id TEXT NOT NULL,
  expires_at INTEGER NOT NULL
);
