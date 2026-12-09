-- Reclassify existing Edge Durable Object opaque Cloudflare internal error
-- issues (`Error: internal error; reference = <ref>`) from `error` to `warning`
-- so pre-deploy issue rows reflect the new classification (historical
-- `error_events` rows remain unchanged, and non-DO routes such as R2/D1 remain
-- untouched).
--
-- Rollout note: `edge/scripts/card-assets.mjs` applies pending D1 migrations
-- before `wrangler deploy`. If an older Worker instance records one more
-- `error` event on a DO route between migration and cutover:
--   1. Active issues self-heal immediately on the first post-cutover warning
--      recorded by the new Worker (`recordErrorEvents`).
--   2. Non-recurring issues are automatically repaired after cutover by the
--      existing daily `runErrorRetentionCron` (`RECLASSIFY_CF_DO_INTERNAL_SQL`),
--      which executes this same idempotent statement once old Workers are gone.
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
        'POST /admin/usernames/set',
        'POST /admin/usernames/clear',
        'POST /admin/usernames/face',
        'GET /username',
        'POST /username',
        'GET /username/check',
        'GET /cards/:username',
        'HEAD /cards/:username',
        'GET /c/:username',
        'HEAD /c/:username',
        'GET /@:username',
        'HEAD /@:username',
        'POST /auth/orgs',
        'PATCH /auth/orgs/:orgId',
        'DELETE /auth/orgs/:orgId',
        'POST /auth/orgs/:orgId/invitations',
        'POST /auth/orgs/:orgId/invitations/:id/resend',
        'DELETE /auth/orgs/:orgId/invitations/:id',
        'PATCH /auth/orgs/:orgId/members/:id',
        'DELETE /auth/orgs/:orgId/members/:id',
        'PATCH /auth/me',
        'DELETE /auth/me',
        'PUT /auth/me/photo',
        'DELETE /auth/me/photo',
        'PUT /auth/me/images',
        'DELETE /auth/me/images/:key',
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
      OR loc GLOB 'GET /c/:username/*'
      OR loc GLOB 'HEAD /c/:username/*'
      OR loc GLOB 'GET /@:username/*'
      OR loc GLOB 'HEAD /@:username/*'
    )
);
