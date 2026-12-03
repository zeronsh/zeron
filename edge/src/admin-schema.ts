/**
 * Idempotent runtime guard for migration `0009_admin_hardening.sql` tables & columns.
 *
 * Fast path (normal deployed DBs): two read-only catalog checks once per Worker isolate,
 * zero DDL writes, cached in a WeakSet keyed by D1Database.
 *
 * Fallback path (if a Worker deploys against a DB still at 0008): idempotently applies
 * the 0009 schema & backfills before serving OAuth, Pages asset, or ChatGPT refresh traffic.
 *
 * Never swallows real D1 outages — throws so fail-closed auth paths still return HTTP 503.
 */

let ensuredHardeningDbs: WeakSet<D1Database> | undefined;

export const ensureAdminHardeningSchema = async (db: D1Database): Promise<void> => {
  if (!ensuredHardeningDbs) ensuredHardeningDbs = new WeakSet<D1Database>();
  if (ensuredHardeningDbs.has(db)) return;

  const [tablesRes, codeColsRes] = await Promise.all([
    db
      .prepare(
        `SELECT name FROM sqlite_master
         WHERE type = 'table'
           AND name IN (
             'admin_page_version_assets',
             'admin_oauth_refresh_families',
             'admin_refresh_locks',
             'admin_page_asset_links',
             'admin_pages',
             'admin_oauth_codes',
             'admin_oauth_refresh_tokens'
           )`
      )
      .all<{ name: string }>(),
    db.prepare(`PRAGMA table_info(admin_oauth_codes)`).all<{ name: string }>()
  ]);

  const tables = new Set((tablesRes.results ?? []).map((r) => r.name));
  const hasEncryptedGrant = (codeColsRes.results ?? []).some((c) => c.name === "encrypted_grant");

  if (
    tables.has("admin_page_version_assets") &&
    tables.has("admin_oauth_refresh_families") &&
    tables.has("admin_refresh_locks") &&
    (!tables.has("admin_oauth_codes") || hasEncryptedGrant)
  ) {
    ensuredHardeningDbs.add(db);
    return;
  }

  if (!tables.has("admin_page_version_assets")) {
    await db
      .prepare(
        `CREATE TABLE IF NOT EXISTS admin_page_version_assets (
           page_id TEXT NOT NULL,
           version INTEGER NOT NULL,
           asset_id TEXT NOT NULL,
           created_at INTEGER NOT NULL,
           PRIMARY KEY (page_id, version, asset_id)
         )`
      )
      .run();
    await db
      .prepare(
        `CREATE INDEX IF NOT EXISTS idx_admin_page_version_assets_asset
         ON admin_page_version_assets(asset_id)`
      )
      .run();
    if (tables.has("admin_page_asset_links") && tables.has("admin_pages")) {
      await db
        .prepare(
          `INSERT OR IGNORE INTO admin_page_version_assets (page_id, version, asset_id, created_at)
           SELECT l.page_id, p.current_version, l.asset_id, l.created_at
           FROM admin_page_asset_links l
           INNER JOIN admin_pages p ON p.id = l.page_id`
        )
        .run();
    }
  }

  if (tables.has("admin_oauth_codes") && !hasEncryptedGrant) {
    try {
      await db.prepare(`ALTER TABLE admin_oauth_codes ADD COLUMN encrypted_grant TEXT`).run();
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      if (!/duplicate column/i.test(msg)) throw err;
    }
  }

  if (!tables.has("admin_oauth_refresh_families")) {
    await db
      .prepare(
        `CREATE TABLE IF NOT EXISTS admin_oauth_refresh_families (
           family_id TEXT PRIMARY KEY,
           client_id TEXT NOT NULL,
           user_id TEXT NOT NULL,
           revoked_at INTEGER,
           created_at INTEGER NOT NULL
         )`
      )
      .run();
    if (tables.has("admin_oauth_refresh_tokens")) {
      await db
        .prepare(
          `INSERT OR IGNORE INTO admin_oauth_refresh_families (family_id, client_id, user_id, revoked_at, created_at)
           SELECT family_id, MIN(client_id), MIN(user_id), MAX(revoked_at), MIN(created_at)
           FROM admin_oauth_refresh_tokens
           GROUP BY family_id`
        )
        .run();
    }
  }

  if (!tables.has("admin_refresh_locks")) {
    await db
      .prepare(
        `CREATE TABLE IF NOT EXISTS admin_refresh_locks (
           connection_id TEXT PRIMARY KEY,
           owner_id TEXT NOT NULL,
           expires_at INTEGER NOT NULL
         )`
      )
      .run();
  }

  ensuredHardeningDbs.add(db);
};
