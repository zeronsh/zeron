-- Reclassify existing Edge Durable Object opaque Cloudflare internal error
-- issues (`Error: internal error; reference = <ref>`) from `error` to `warning`
-- so pre-deploy issue rows reflect the new classification (historical
-- `error_events` rows remain unchanged, and non-DO routes such as R2/D1 remain
-- untouched).
--
-- Rollout note: `edge/scripts/card-assets.mjs` applies pending D1 migrations
-- before `wrangler deploy`. If an older Worker instance records one more
-- `error` event on an active DO route between migration and cutover, the first
-- post-cutover `CloudflareInternalDurableObjectError` warning recorded by the
-- new Worker automatically downgrades the issue row back to `warning` via
-- `recordErrorEvents`. For any rare issue that only fires during that rollout
-- window and never recurs afterward, this statement is idempotent and may be
-- re-run after cutover:
--   npx wrangler d1 execute ERRORS_DB --remote --file=migrations/0011_reclassify_cf_do_internal_warnings.sql
UPDATE error_issues
SET severity = 'warning'
WHERE kind = 'worker_error'
  AND source = 'edge'
  AND severity = 'error'
  AND fingerprint GLOB '*|Error: internal error; reference = <ref>'
  AND (
    fingerprint GLOB 'worker_error|edge|* /chat2/:id/*|*'
    OR fingerprint GLOB 'worker_error|edge|* /device/:id/*|*'
    OR fingerprint GLOB 'worker_error|edge|* /device/cloud-:id/*|*'
    OR fingerprint GLOB 'worker_error|edge|* /registry/:orgId/*|*'
    OR fingerprint GLOB 'worker_error|edge|* /session/:id/*|*'
    OR fingerprint GLOB 'worker_error|edge|* /workspace/:orgId/*|*'
    OR fingerprint GLOB 'worker_error|edge|* /tail/:id|*'
    OR fingerprint GLOB 'worker_error|edge|* /stats/:id|*'
    OR fingerprint GLOB 'worker_error|edge|* /diff/:id|*'
    OR fingerprint GLOB 'worker_error|edge|* /snapshot/:id|*'
    OR fingerprint GLOB 'worker_error|edge|* /append/:id|*'
    OR fingerprint GLOB 'worker_error|edge|* /preview/:orgId/*|*'
    OR fingerprint GLOB 'worker_error|edge|* /plugin-keys|*'
    OR fingerprint GLOB 'worker_error|edge|* /plugin-keys/:key|*'
    OR fingerprint GLOB 'worker_error|edge|* /onboarding|*'
    OR fingerprint GLOB 'worker_error|edge|* /cloud/:orgId|*'
    OR fingerprint GLOB 'worker_error|edge|* /cloud/:orgId/*|*'
    OR fingerprint GLOB 'worker_error|edge|* /stripe/webhook|*'
    OR fingerprint GLOB 'worker_error|edge|* /runner/*|*'
    OR fingerprint GLOB 'worker_error|edge|* /vault/:orgId|*'
    OR fingerprint GLOB 'worker_error|edge|* /vault/:orgId/*|*'
  );
