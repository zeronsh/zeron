-- PR Review Dashboard, Admin Settings, and Encrypted Connections (admin.zeron.sh)
-- Applies cleanly on top of 0001_errors.sql and 0002_pages.sql in ERRORS_DB.

CREATE TABLE IF NOT EXISTS admin_settings (
  id TEXT PRIMARY KEY,
  synced_repos_json TEXT NOT NULL DEFAULT '["zeronsh/zeron"]',
  auto_sync_enabled INTEGER NOT NULL DEFAULT 1,
  default_model TEXT NOT NULL DEFAULT 'gpt-6.2-sol',
  default_reasoning_effort TEXT NOT NULL DEFAULT 'high',
  review_depth TEXT NOT NULL DEFAULT 'full',
  enable_specialists INTEGER NOT NULL DEFAULT 1,
  enable_boat_vm INTEGER NOT NULL DEFAULT 1,
  boat_machine TEXT NOT NULL DEFAULT 'default',
  auto_post_reviews INTEGER NOT NULL DEFAULT 0,
  custom_instructions TEXT NOT NULL DEFAULT '',
  updated_by TEXT,
  updated_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS admin_connections (
  id TEXT PRIMARY KEY,
  scope TEXT NOT NULL,
  owner_user_id TEXT NOT NULL DEFAULT '',
  provider TEXT NOT NULL,
  status TEXT NOT NULL DEFAULT 'connected',
  account_label TEXT,
  account_email TEXT,
  account_id TEXT,
  avatar_url TEXT,
  plan TEXT,
  encrypted_payload TEXT NOT NULL,
  expires_at INTEGER,
  last_refresh_at INTEGER,
  last_error TEXT,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_admin_connections_scope_provider
  ON admin_connections(scope, provider, owner_user_id);

CREATE TABLE IF NOT EXISTS admin_pull_requests (
  repo TEXT NOT NULL,
  pr_number INTEGER NOT NULL,
  github_id INTEGER,
  title TEXT NOT NULL,
  body TEXT NOT NULL DEFAULT '',
  state TEXT NOT NULL,
  draft INTEGER NOT NULL DEFAULT 0,
  author_login TEXT NOT NULL,
  author_avatar TEXT,
  head_ref TEXT NOT NULL DEFAULT '',
  head_sha TEXT NOT NULL DEFAULT '',
  base_ref TEXT NOT NULL DEFAULT 'main',
  base_sha TEXT NOT NULL DEFAULT '',
  additions INTEGER NOT NULL DEFAULT 0,
  deletions INTEGER NOT NULL DEFAULT 0,
  changed_files INTEGER NOT NULL DEFAULT 0,
  labels_json TEXT NOT NULL DEFAULT '[]',
  review_decision TEXT,
  html_url TEXT NOT NULL,
  latest_review_id TEXT,
  latest_score INTEGER,
  latest_grade TEXT,
  open_p0_count INTEGER NOT NULL DEFAULT 0,
  open_p1_count INTEGER NOT NULL DEFAULT 0,
  open_p2_count INTEGER NOT NULL DEFAULT 0,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL,
  synced_at INTEGER NOT NULL,
  PRIMARY KEY (repo, pr_number)
);

CREATE INDEX IF NOT EXISTS idx_admin_prs_state_updated
  ON admin_pull_requests(state, updated_at DESC);

CREATE INDEX IF NOT EXISTS idx_admin_prs_repo_updated
  ON admin_pull_requests(repo, updated_at DESC);

CREATE TABLE IF NOT EXISTS admin_pr_reviews (
  id TEXT PRIMARY KEY,
  repo TEXT NOT NULL,
  pr_number INTEGER NOT NULL,
  head_sha TEXT NOT NULL,
  base_sha TEXT NOT NULL DEFAULT '',
  status TEXT NOT NULL,
  stage TEXT NOT NULL DEFAULT 'queued',
  mode TEXT NOT NULL DEFAULT 'full',
  focus TEXT,
  model TEXT NOT NULL,
  provider TEXT NOT NULL,
  risk_tier TEXT,
  specialists_json TEXT NOT NULL DEFAULT '[]',
  use_boat_vm INTEGER NOT NULL DEFAULT 0,
  boat_sandbox_id TEXT,
  boat_vm_status TEXT,
  boat_logs_json TEXT NOT NULL DEFAULT '[]',
  summary TEXT,
  pr_impact TEXT,
  score INTEGER,
  grade TEXT,
  penalty REAL,
  findings_json TEXT NOT NULL DEFAULT '[]',
  dropped_findings_json TEXT NOT NULL DEFAULT '[]',
  resolved_json TEXT NOT NULL DEFAULT '[]',
  steps_json TEXT NOT NULL DEFAULT '[]',
  error_message TEXT,
  triggered_by_user_id TEXT NOT NULL,
  triggered_by_email TEXT NOT NULL,
  posted_to_github_at INTEGER,
  posted_review_id TEXT,
  posted_by TEXT,
  created_at INTEGER NOT NULL,
  started_at INTEGER,
  completed_at INTEGER
);

CREATE INDEX IF NOT EXISTS idx_admin_pr_reviews_pr_created
  ON admin_pr_reviews(repo, pr_number, created_at DESC);

CREATE INDEX IF NOT EXISTS idx_admin_pr_reviews_status
  ON admin_pr_reviews(status, created_at DESC);

CREATE TABLE IF NOT EXISTS admin_pr_comments (
  id TEXT PRIMARY KEY,
  repo TEXT NOT NULL,
  pr_number INTEGER NOT NULL,
  github_comment_id INTEGER,
  kind TEXT NOT NULL,
  author_login TEXT NOT NULL,
  author_avatar TEXT,
  body TEXT NOT NULL,
  path TEXT,
  line INTEGER,
  review_state TEXT,
  html_url TEXT,
  posted_via_admin INTEGER NOT NULL DEFAULT 0,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_admin_pr_comments_pr_created
  ON admin_pr_comments(repo, pr_number, created_at ASC);
