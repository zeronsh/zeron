-- Reclassify existing Edge Durable Object opaque Cloudflare internal error
-- issues (`Error: internal error; reference = <ref>`) from `error` to `warning`
-- for strictly DO-only routes (excluding Vault service bindings and
-- mixed-binding routes such as `/auth/me*`, `/auth/orgs*`, `/cards/:username`,
-- `/c/:username*`, and `/@:username*` that also call R2, Cache API, WorkOS,
-- Browser Rendering, or D1). Historical `error_events` rows remain unchanged.
--
-- Rollout note: `edge/scripts/card-assets.mjs` applies pending D1 migrations
-- before `wrangler deploy`. Post-deploy classified DO errors use the distinct
-- `CloudflareInternalDurableObjectError` message prefix (so they never collide
-- with unclassified non-DO errors on mixed-binding routes). `error_backfills`
-- tracks a single bounded, PK-cursored post-cutover pass in
-- `runErrorRetentionCron` (`ready_after` starts NULL at migration time and is
-- armed to cutover observation + 1 hour only once the newly deployed Worker is
-- executing scheduled triggers, so a failed or delayed deploy never consumes
-- the grace period; once eligible, <= 500 rows are examined per invocation and
-- the backfill stops permanently once `done_at` is set) so any pure-DO issue
-- recorded by an older Worker during the deploy window is repaired
-- automatically with zero recurring scan cost afterward.
CREATE TABLE IF NOT EXISTS error_backfills (
  name TEXT PRIMARY KEY,
  cursor_id TEXT NOT NULL DEFAULT '',
  ready_after INTEGER,
  done_at INTEGER
);

INSERT INTO error_backfills (name, cursor_id, ready_after, done_at)
VALUES ('cf_do_internal_warnings_v1', '', NULL, NULL)
ON CONFLICT(name) DO NOTHING;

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
        '/cloud/:orgId'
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
    )
);
