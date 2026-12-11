// Account deletion for Durable Objects that hold one user's data.
//
// `wipeRoom` drops every row, blob and alarm the object holds and leaves only
// a `purge_marker` table: a timestamp with no personal data. Rooms check
// `isPurged` before serving anything, so a device that still holds a valid
// access token for a deleted account can't write its chats back in.

export const PURGE_PATH = "/purge";
export const PURGE_INVENTORY_PATH = "/purge-inventory";
export const PURGED_CLOSE_CODE = 4410;

export const isPurged = (sql: SqlStorage): boolean =>
  sql.exec("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'purge_marker'").toArray().length > 0;

export const wipeRoom = async (
  ctx: DurableObjectState,
  reason = "account deleted",
  closeCode = PURGED_CLOSE_CODE
): Promise<void> => {
  for (const ws of ctx.getWebSockets()) {
    try {
      ws.close(closeCode, reason);
    } catch {
    }
  }
  await ctx.storage.deleteAlarm();
  await ctx.storage.deleteAll();
  ctx.storage.sql.exec("CREATE TABLE IF NOT EXISTS purge_marker (at INTEGER NOT NULL)");
  ctx.storage.sql.exec("INSERT INTO purge_marker (at) VALUES (?)", Date.now());
};

export const purgedResponse = (): Response =>
  new Response(JSON.stringify({ error: "gone", message: "This account was deleted." }), {
    status: 410,
    headers: { "content-type": "application/json" }
  });

export const deletePrefix = async (bucket: R2Bucket, prefix: string): Promise<number> => {
  let deleted = 0;
  let cursor: string | undefined;
  do {
    const page = await bucket.list({ prefix, cursor, limit: 1000 });
    const keys = page.objects.map((o) => o.key);
    if (keys.length > 0) {
      await bucket.delete(keys);
      deleted += keys.length;
    }
    cursor = page.truncated ? page.cursor : undefined;
  } while (cursor);
  return deleted;
};
