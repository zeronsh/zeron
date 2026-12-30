-- Multi-account ChatGPT pool balancing & stats across all admin users
-- Applies cleanly on top of 0003_pr_reviews.sql in ERRORS_DB.

CREATE TABLE IF NOT EXISTS admin_chatgpt_pool_stats (
  connection_id TEXT PRIMARY KEY,
  owner_user_id TEXT NOT NULL DEFAULT '',
  owner_email TEXT,
  auth_method TEXT NOT NULL DEFAULT 'codex_oauth',
  enabled INTEGER NOT NULL DEFAULT 1,
  last_used_at INTEGER NOT NULL DEFAULT 0,
  use_count INTEGER NOT NULL DEFAULT 0,
  error_count INTEGER NOT NULL DEFAULT 0,
  rate_limited_until INTEGER NOT NULL DEFAULT 0,
  last_status_code INTEGER,
  updated_at INTEGER NOT NULL DEFAULT 0
);

CREATE INDEX IF NOT EXISTS idx_admin_chatgpt_pool_balance
  ON admin_chatgpt_pool_stats(enabled, rate_limited_until, last_used_at);
