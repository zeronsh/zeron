import { fail, type VaultFailure } from "./result";

// Account deletion: wipe a vault object's storage and leave only a
// `purge_marker` table, so the object refuses every later call for the
// deleted user (including stragglers holding a still-valid access token).

export const isPurged = (sql: SqlStorage): boolean =>
  sql.exec("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'purge_marker'").toArray().length > 0;

export const wipe = async (ctx: DurableObjectState): Promise<void> => {
  await ctx.storage.deleteAlarm();
  await ctx.storage.deleteAll();
  ctx.storage.sql.exec("CREATE TABLE IF NOT EXISTS purge_marker (at INTEGER NOT NULL)");
  ctx.storage.sql.exec("INSERT INTO purge_marker (at) VALUES (?)", Date.now());
};

export const purgedFailure = (): VaultFailure => fail("forbidden", "this account was deleted");
