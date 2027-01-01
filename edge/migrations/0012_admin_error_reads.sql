-- Keep the dashboard's version and platform filters off the wide event rows
-- (stack traces, breadcrumbs and JSON). The issue list joins by issue_id.
CREATE INDEX IF NOT EXISTS idx_error_events_issue_facets
  ON error_events (issue_id, app_version, platform, created_at DESC);

-- Range summaries use the same time window for counts, trend and breakdowns.
CREATE INDEX IF NOT EXISTS idx_error_events_range_stats
  ON error_events (created_at DESC, platform, app_version, kind, user_id, install_id);
