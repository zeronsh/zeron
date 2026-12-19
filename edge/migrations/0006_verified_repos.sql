-- External GitHub repositories explicitly verified as owned/writable by an
-- authenticated Zeron Admin user via their personal GitHub connection.
-- First-party `zeronsh/*` repos remain implicitly allowed; any repo outside
-- `zeronsh` MUST exist in this table before it can be synced or reviewed.
CREATE TABLE IF NOT EXISTS admin_verified_repos (
  repo TEXT PRIMARY KEY,
  full_name TEXT NOT NULL,
  owner_user_id TEXT NOT NULL,
  owner_github_login TEXT NOT NULL,
  verified_at INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_admin_verified_repos_owner
  ON admin_verified_repos(owner_user_id);
