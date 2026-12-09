export const NUDGE_PAGE = 64;
export const NUDGE_CAP = 4096;
export type PendingNudge = { chat_id: string; token: string; queued_at?: number };

export function ensureNudges(sql: SqlStorage): void {
  sql.exec(
    "CREATE TABLE IF NOT EXISTS pending_nudges (chat_id TEXT PRIMARY KEY, queued_at INTEGER NOT NULL, token TEXT NOT NULL DEFAULT '')"
  );
  const columns = [...sql.exec("PRAGMA table_info(pending_nudges)")];
  if (!columns.some((c) => c.name === "token")) {
    sql.exec("ALTER TABLE pending_nudges ADD COLUMN token TEXT NOT NULL DEFAULT ''");
    sql.exec("UPDATE pending_nudges SET token=lower(hex(randomblob(16))) WHERE token=''");
  }
  sql.exec("CREATE INDEX IF NOT EXISTS pending_nudges_order ON pending_nudges (queued_at, chat_id)");
  sql.exec("CREATE TABLE IF NOT EXISTS nudge_reconcile (id INTEGER PRIMARY KEY CHECK(id=1), token TEXT NOT NULL)");
}

export function enqueueNudge(sql: SqlStorage, chatId: string, token = crypto.randomUUID()): boolean {
  const exists = [...sql.exec("SELECT 1 FROM pending_nudges WHERE chat_id=?", chatId)].length > 0;
  if (!exists) {
    const count = [...sql.exec("SELECT count(*) AS n FROM pending_nudges")][0].n as number;
    if (count >= NUDGE_CAP) {
      sql.exec("INSERT INTO nudge_reconcile VALUES (1,?) ON CONFLICT(id) DO UPDATE SET token=excluded.token", token);
      return false;
    }
  }
  sql.exec(
    "INSERT INTO pending_nudges(chat_id,queued_at,token) VALUES (?,?,?) ON CONFLICT(chat_id) DO UPDATE SET queued_at=excluded.queued_at,token=excluded.token",
    chatId,
    Date.now(),
    token
  );
  return true;
}

export function pendingNudges(sql: SqlStorage): PendingNudge[] {
  const reconcile = [...sql.exec("SELECT '*' AS chat_id,token FROM nudge_reconcile")];
  const rows = [
    ...sql.exec("SELECT chat_id,token,queued_at FROM pending_nudges ORDER BY queued_at,chat_id LIMIT ?", NUDGE_PAGE * 2)
  ];
  return [...reconcile, ...rows] as PendingNudge[];
}

export function pendingNudgeForChat(sql: SqlStorage, chatId: string): PendingNudge | undefined {
  const rows =
    chatId === "*"
      ? [...sql.exec("SELECT '*' AS chat_id,token FROM nudge_reconcile")]
      : [...sql.exec("SELECT chat_id,token,queued_at FROM pending_nudges WHERE chat_id=?", chatId)];
  return rows[0] as PendingNudge | undefined;
}

export function pendingTailNudgesAfter(
  sql: SqlStorage,
  queuedAt: number,
  chatId: string,
  limit: number
): Array<{ chat_id: string; token: string; queued_at: number }> {
  if (limit <= 0) return [];
  return [
    ...sql.exec(
      "SELECT chat_id,token,queued_at FROM pending_nudges WHERE queued_at > ? OR (queued_at = ? AND chat_id > ?) ORDER BY queued_at,chat_id LIMIT ?",
      queuedAt,
      queuedAt,
      chatId,
      limit
    )
  ] as Array<{ chat_id: string; token: string; queued_at: number }>;
}

export function acknowledgeNudge(sql: SqlStorage, chatId: string, token: string): boolean {
  const cursor =
    chatId === "*"
      ? sql.exec("DELETE FROM nudge_reconcile WHERE id=1 AND token=? RETURNING 1", token)
      : sql.exec("DELETE FROM pending_nudges WHERE chat_id=? AND token=? RETURNING 1", chatId, token);
  return [...cursor].length > 0;
}
