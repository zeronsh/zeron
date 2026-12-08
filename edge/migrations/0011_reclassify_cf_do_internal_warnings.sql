-- Reclassify existing Edge Durable Object opaque Cloudflare internal error
-- issues (`Error: internal error; reference = <ref>`) from `error` to `warning`
-- so pre-deploy issue rows reflect the new classification once new warning
-- events arrive (historical `error_events` rows remain unchanged, and non-DO
-- routes such as R2/D1 remain untouched).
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
    OR fingerprint GLOB 'worker_error|edge|* /vault/:orgId|*'
    OR fingerprint GLOB 'worker_error|edge|* /vault/:orgId/*|*'
  );
