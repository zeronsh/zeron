-- Reclassify existing Edge Durable Object opaque Cloudflare internal error
-- issues (`Error: internal error; reference = <ref>`) from `error` to `warning`
-- for strictly DO-only routes (excluding mixed-binding routes such as
-- `/auth/me*`, `/auth/orgs*`, `/c/:username*`, and `/@:username*` that also
-- call R2, WorkOS, Browser Rendering, or D1). Historical `error_events` rows
-- remain unchanged.
--
-- Rollout note: `edge/scripts/card-assets.mjs` applies pending D1 migrations
-- before `wrangler deploy`. Post-deploy classified DO errors use the distinct
-- `CloudflareInternalDurableObjectError` message prefix (so they never collide
-- with unclassified non-DO errors on mixed-binding routes), and the existing
-- daily `runErrorRetentionCron` runs a bounded, error-isolated copy of this
-- statement after retention pruning so any pure-DO issue recorded by an older
-- Worker during the deploy window is repaired automatically after cutover.
UPDATE error_issues
SET severity = 'warning'
WHERE id IN (
  SELECT id FROM (
    SELECT
      id,
      substr(fingerprint, 19, length(fingerprint) - 59) AS loc
    FROM error_issues
    WHERE kind = 'worker_error'
      AND source = 'edge'
      AND severity = 'error'
      AND length(fingerprint) > 59
      AND substr(fingerprint, 1, 18) = 'worker_error|edge|'
      AND substr(fingerprint, -41) = '|Error: internal error; reference = <ref>'
  )
  WHERE instr(loc, ' ') > 0
    AND (
      loc IN (
        'GET /admin/users',
        'GET /admin/organizations',
        'GET /admin/badges',
        'POST /admin/badges',
        'POST /admin/badges/grant',
        'POST /admin/badges/revoke',
        'GET /username',
        'GET /username/check',
        'POST /stripe/webhook'
      )
      OR substr(loc, instr(loc, ' ') + 1) IN (
        '/plugin-keys',
        '/plugin-keys/:key',
        '/onboarding',
        '/tail/:id',
        '/stats/:id',
        '/diff/:id',
        '/snapshot/:id',
        '/append/:id',
        '/cloud/:orgId',
        '/vault/:orgId'
      )
      OR substr(loc, instr(loc, ' ') + 1) GLOB '/chat2/:id/*'
      OR substr(loc, instr(loc, ' ') + 1) GLOB '/device/:id/*'
      OR substr(loc, instr(loc, ' ') + 1) GLOB '/device/cloud-:id/*'
      OR substr(loc, instr(loc, ' ') + 1) GLOB '/registry/:orgId/*'
      OR substr(loc, instr(loc, ' ') + 1) GLOB '/session/:id/*'
      OR substr(loc, instr(loc, ' ') + 1) GLOB '/workspace/:orgId/*'
      OR substr(loc, instr(loc, ' ') + 1) GLOB '/preview/:orgId/*'
      OR substr(loc, instr(loc, ' ') + 1) GLOB '/cloud/:orgId/*'
      OR substr(loc, instr(loc, ' ') + 1) GLOB '/runner/*'
      OR substr(loc, instr(loc, ' ') + 1) GLOB '/vault/:orgId/*'
    )
);
