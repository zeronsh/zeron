-- PR Review token usage & estimated USD cost tracking.
-- Applies cleanly on top of 0003_pr_reviews.sql and 0004_admin_oauth_and_assets.sql.

ALTER TABLE admin_pr_reviews ADD COLUMN input_tokens INTEGER NOT NULL DEFAULT 0;
ALTER TABLE admin_pr_reviews ADD COLUMN cached_input_tokens INTEGER NOT NULL DEFAULT 0;
ALTER TABLE admin_pr_reviews ADD COLUMN output_tokens INTEGER NOT NULL DEFAULT 0;
ALTER TABLE admin_pr_reviews ADD COLUMN reasoning_tokens INTEGER NOT NULL DEFAULT 0;
ALTER TABLE admin_pr_reviews ADD COLUMN total_tokens INTEGER NOT NULL DEFAULT 0;
ALTER TABLE admin_pr_reviews ADD COLUMN llm_calls INTEGER NOT NULL DEFAULT 0;
ALTER TABLE admin_pr_reviews ADD COLUMN estimated_cost_usd REAL NOT NULL DEFAULT 0;

ALTER TABLE admin_pull_requests ADD COLUMN total_review_tokens INTEGER NOT NULL DEFAULT 0;
ALTER TABLE admin_pull_requests ADD COLUMN total_review_cost_usd REAL NOT NULL DEFAULT 0;
ALTER TABLE admin_pull_requests ADD COLUMN review_count INTEGER NOT NULL DEFAULT 0;
