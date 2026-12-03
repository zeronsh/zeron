import { appendRow, MAX_ROW_BYTES } from "./chat-log";

export interface QueueRow {
  device: string;
  batchId: string;
  bytes: Uint8Array;
}

export type EnqueueOutcome =
  | { ok: true; dup: boolean }
  | { ok: false; error: "too_large" | "empty" };

export const ensureRelayQueue = (sql: SqlStorage): void => {
  sql.exec(
    "CREATE TABLE IF NOT EXISTS relay_queue (id INTEGER PRIMARY KEY, device TEXT NOT NULL, batch_id TEXT NOT NULL, bytes BLOB NOT NULL, received_at INTEGER NOT NULL)"
  );
};

export const enqueueRow = (
  sql: SqlStorage,
  device: string,
  batchId: string,
  bytes: Uint8Array,
  receivedAt: number
): EnqueueOutcome => {
  if (bytes.byteLength === 0) return { ok: false, error: "empty" };
  if (bytes.byteLength > MAX_ROW_BYTES) return { ok: false, error: "too_large" };
  if (queueHolds(sql, batchId)) return { ok: true, dup: true };
  sql.exec(
    "INSERT INTO relay_queue (device, batch_id, bytes, received_at) VALUES (?, ?, ?, ?)",
    device,
    batchId,
    bytes.buffer.slice(bytes.byteOffset, bytes.byteOffset + bytes.byteLength),
    receivedAt
  );
  return { ok: true, dup: false };
};

export const queueHolds = (sql: SqlStorage, batchId: string): boolean =>
  [...sql.exec("SELECT 1 FROM relay_queue WHERE batch_id = ?", batchId)].length > 0;

export function* queueRows(sql: SqlStorage): Generator<QueueRow> {
  for (const raw of sql.exec("SELECT device, batch_id, bytes FROM relay_queue ORDER BY id")) {
    yield {
      device: raw.device as string,
      batchId: raw.batch_id as string,
      bytes: new Uint8Array(raw.bytes as ArrayBuffer)
    };
  }
}

export const markDelivered = (sql: SqlStorage, batchIds: string[]): void => {
  for (const batchId of batchIds) {
    sql.exec("DELETE FROM relay_queue WHERE batch_id = ?", batchId);
  }
};

export const markDeliveredByOthers = (sql: SqlStorage, device: string, batchIds: string[]): void => {
  for (const batchId of batchIds) {
    sql.exec("DELETE FROM relay_queue WHERE batch_id = ? AND device != ?", batchId, device);
  }
};

export const decodeVersion = (bytes: Uint8Array): Map<bigint, number> | null => {
  let at = 0;
  const varint = (): bigint | null => {
    let value = 0n;
    for (let shift = 0n; shift < 70n; shift += 7n) {
      if (at >= bytes.byteLength) return null;
      const byte = bytes[at++]!;
      value |= BigInt(byte & 0x7f) << shift;
      if ((byte & 0x80) === 0) return value;
    }
    return null;
  };
  const count = varint();
  if (count === null || count > 1_000_000n) return null;
  const version = new Map<bigint, number>();
  for (let i = 0n; i < count; i++) {
    const peer = varint();
    const raw = varint();
    if (peer === null || raw === null) return null;
    version.set(peer, Number((raw >> 1n) ^ -(raw & 1n)));
  }
  return at === bytes.byteLength ? version : null;
};

export const versionIncludes = (next: Map<bigint, number>, previous: Map<bigint, number>): boolean => {
  for (const [peer, counter] of previous) {
    if ((next.get(peer) ?? 0) < counter) return false;
  }
  return true;
};

export const hasRelayQueue = (sql: SqlStorage): boolean =>
  [...sql.exec("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'relay_queue'")].length > 0;

export const drainQueueIntoRows = (
  sql: SqlStorage,
  receivedAt: number
): Array<QueueRow & { seq: number }> => {
  const moved: Array<QueueRow & { seq: number }> = [];
  for (const row of [...queueRows(sql)]) {
    const outcome = appendRow(sql, row.device, row.batchId, row.bytes, receivedAt);
    if (outcome.ok && !outcome.dup) moved.push({ ...row, seq: outcome.seq });
  }
  sql.exec("DELETE FROM relay_queue");
  return moved;
};

export const queueLength = (sql: SqlStorage): number =>
  [...sql.exec("SELECT COUNT(*) AS n FROM relay_queue")][0]?.n as number;
