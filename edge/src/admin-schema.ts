/**
 * Strict read-only schema readiness verification for migration `0009_admin_hardening.sql`.
 *
 * Schema mutations belong strictly to the formal D1 migrator (`wrangler d1 execute`),
 * never to out-of-band Worker runtime DDL (which would collide with `ALTER TABLE` or
 * leave partial backfills). Verified databases are cached per isolate in a WeakSet so
 * steady-state overhead is two read-only catalog queries once per isolate.
 */

export class AdminSchemaNotReadyError extends Error {
  readonly code = "admin_schema_not_ready";
  readonly status = 503;

  constructor(missing: readonly string[]) {
    super(
      `Admin database schema is missing migration 0009_admin_hardening.sql (${missing.join(", ")}). Apply D1 migrations before serving traffic.`
    );
    this.name = "AdminSchemaNotReadyError";
  }
}

let verifiedHardeningDbs: WeakSet<D1Database> | undefined;

export const assertAdminHardeningSchemaReady = async (db: D1Database): Promise<void> => {
  if (!verifiedHardeningDbs) verifiedHardeningDbs = new WeakSet<D1Database>();
  if (verifiedHardeningDbs.has(db)) return;

  const [tablesRes, codeColsRes] = await Promise.all([
    db
      .prepare(
        `SELECT name FROM sqlite_master
         WHERE type = 'table'
           AND name IN (
             'admin_page_version_assets',
             'admin_oauth_refresh_families',
             'admin_refresh_locks',
             'admin_oauth_codes'
           )`
      )
      .all<{ name: string }>(),
    db.prepare(`PRAGMA table_info(admin_oauth_codes)`).all<{ name: string }>()
  ]);

  const tables = new Set((tablesRes.results ?? []).map((r) => r.name));
  const hasEncryptedGrant = (codeColsRes.results ?? []).some((c) => c.name === "encrypted_grant");

  const missing: string[] = [];
  if (!tables.has("admin_page_version_assets")) missing.push("table:admin_page_version_assets");
  if (!tables.has("admin_oauth_refresh_families")) missing.push("table:admin_oauth_refresh_families");
  if (!tables.has("admin_refresh_locks")) missing.push("table:admin_refresh_locks");
  if (!tables.has("admin_oauth_codes") || !hasEncryptedGrant) missing.push("column:admin_oauth_codes.encrypted_grant");

  if (missing.length > 0) {
    throw new AdminSchemaNotReadyError(missing);
  }

  verifiedHardeningDbs.add(db);
};
