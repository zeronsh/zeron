-- Bind external repository approvals in `admin_verified_repos` to GitHub's immutable
-- numeric repository ID so a deleted or renamed repository replaced by another repo of
-- the same `owner/name` cannot inherit the prior approval without re-verification.
ALTER TABLE admin_verified_repos ADD COLUMN github_repo_id INTEGER;
