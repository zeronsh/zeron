-- PR Review Coverage, Benchmark Verification, and Patch-Identical Rebase Carry
-- Applies cleanly on top of 0003_pr_reviews.sql and 0005_pr_review_usage.sql.

ALTER TABLE admin_pr_reviews ADD COLUMN coverage_json TEXT NOT NULL DEFAULT '{}';
ALTER TABLE admin_pr_reviews ADD COLUMN diff_patch_id TEXT;
ALTER TABLE admin_pr_reviews ADD COLUMN commit_patch_ids_json TEXT NOT NULL DEFAULT '[]';
ALTER TABLE admin_pr_reviews ADD COLUMN carried_from_review_id TEXT;
ALTER TABLE admin_pr_reviews ADD COLUMN carried_from_head_sha TEXT;

CREATE INDEX IF NOT EXISTS idx_admin_pr_reviews_pr_head_status
  ON admin_pr_reviews(repo, pr_number, head_sha, status);
