-- Error & crash telemetry storage (D1 / SQLite + FTS5).
-- Apply locally:  npx wrangler d1 migrations apply zeron-errors --local
-- Apply remote:   npx wrangler d1 migrations apply zeron-errors --remote

CREATE TABLE IF NOT EXISTS error_issues (
  id TEXT PRIMARY KEY,
  fingerprint TEXT NOT NULL UNIQUE,
  title TEXT NOT NULL,
  kind TEXT NOT NULL,
  severity TEXT NOT NULL DEFAULT 'error',
  source TEXT NOT NULL,
  status TEXT NOT NULL DEFAULT 'open',
  resolved_version TEXT,
  resolved_at INTEGER,
  resolved_by TEXT,
  notes TEXT,
  first_seen INTEGER NOT NULL,
  last_seen INTEGER NOT NULL,
  event_count INTEGER NOT NULL DEFAULT 1,
  affected_users INTEGER NOT NULL DEFAULT 0,
  last_version TEXT,
  last_platform TEXT,
  sample_message TEXT NOT NULL,
  sample_location TEXT,
  sample_stack TEXT
);

CREATE INDEX IF NOT EXISTS idx_error_issues_status_last_seen
  ON error_issues (status, last_seen DESC);
CREATE INDEX IF NOT EXISTS idx_error_issues_last_seen
  ON error_issues (last_seen DESC);
CREATE INDEX IF NOT EXISTS idx_error_issues_event_count
  ON error_issues (event_count DESC);
CREATE INDEX IF NOT EXISTS idx_error_issues_affected_users
  ON error_issues (affected_users DESC);
CREATE INDEX IF NOT EXISTS idx_error_issues_kind
  ON error_issues (kind);
CREATE INDEX IF NOT EXISTS idx_error_issues_source
  ON error_issues (source);

CREATE TABLE IF NOT EXISTS error_issue_users (
  issue_id TEXT NOT NULL,
  actor_key TEXT NOT NULL,
  user_id TEXT,
  user_email TEXT,
  first_seen INTEGER NOT NULL,
  last_seen INTEGER NOT NULL,
  event_count INTEGER NOT NULL DEFAULT 1,
  PRIMARY KEY (issue_id, actor_key),
  FOREIGN KEY (issue_id) REFERENCES error_issues(id) ON DELETE CASCADE
);

CREATE INDEX IF NOT EXISTS idx_error_issue_users_user_id
  ON error_issue_users (user_id);

CREATE TABLE IF NOT EXISTS error_events (
  id TEXT PRIMARY KEY,
  issue_id TEXT NOT NULL,
  kind TEXT NOT NULL,
  severity TEXT NOT NULL DEFAULT 'error',
  source TEXT NOT NULL,
  message TEXT NOT NULL,
  location TEXT,
  stack TEXT,
  app_version TEXT,
  engine_version TEXT,
  platform TEXT,
  arch TEXT,
  os_version TEXT,
  screen TEXT,
  user_id TEXT,
  user_email TEXT,
  org_id TEXT,
  device_id TEXT,
  install_id TEXT,
  breadcrumbs_json TEXT,
  context_json TEXT,
  created_at INTEGER NOT NULL,
  FOREIGN KEY (issue_id) REFERENCES error_issues(id) ON DELETE CASCADE
);

CREATE INDEX IF NOT EXISTS idx_error_events_issue_created
  ON error_events (issue_id, created_at DESC);
CREATE INDEX IF NOT EXISTS idx_error_events_created
  ON error_events (created_at DESC);
CREATE INDEX IF NOT EXISTS idx_error_events_user_id
  ON error_events (user_id);
CREATE INDEX IF NOT EXISTS idx_error_events_version
  ON error_events (app_version);
CREATE INDEX IF NOT EXISTS idx_error_events_platform
  ON error_events (platform);
CREATE INDEX IF NOT EXISTS idx_error_events_kind
  ON error_events (kind);

-- External-content FTS5 index over error_events for instant full-text search
-- across messages, file:line locations, stack traces, context JSON, and users.
CREATE VIRTUAL TABLE IF NOT EXISTS error_events_fts USING fts5(
  message,
  location,
  stack,
  context_json,
  user_email,
  app_version,
  platform,
  screen,
  content='error_events',
  content_rowid='rowid',
  tokenize='unicode61'
);

CREATE TRIGGER IF NOT EXISTS error_events_ai AFTER INSERT ON error_events BEGIN
  INSERT INTO error_events_fts(
    rowid, message, location, stack, context_json, user_email, app_version, platform, screen
  ) VALUES (
    new.rowid,
    coalesce(new.message, ''),
    coalesce(new.location, ''),
    coalesce(new.stack, ''),
    coalesce(new.context_json, ''),
    coalesce(new.user_email, ''),
    coalesce(new.app_version, ''),
    coalesce(new.platform, ''),
    coalesce(new.screen, '')
  );
END;

CREATE TRIGGER IF NOT EXISTS error_events_ad AFTER DELETE ON error_events BEGIN
  INSERT INTO error_events_fts(
    error_events_fts, rowid, message, location, stack, context_json, user_email, app_version, platform, screen
  ) VALUES (
    'delete',
    old.rowid,
    coalesce(old.message, ''),
    coalesce(old.location, ''),
    coalesce(old.stack, ''),
    coalesce(old.context_json, ''),
    coalesce(old.user_email, ''),
    coalesce(old.app_version, ''),
    coalesce(old.platform, ''),
    coalesce(old.screen, '')
  );
END;
