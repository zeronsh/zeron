import type { BlobStore } from "./blobs";

export const MAX_ROW_BYTES = 1024 * 1024;

export const CHECKPOINT_BLOB = "checkpoint";
export const FRONTIER_BLOB = "checkpoint-frontier";

export interface LogRow {
  seq: number;
  device: string;
  batchId: string;
  bytes: Uint8Array;
}

export const DEDUPE_WINDOW = 4096;

export const ensureChatLog = (sql: SqlStorage): void => {
  sql.exec(
    "CREATE TABLE IF NOT EXISTS rows (seq INTEGER PRIMARY KEY, device TEXT NOT NULL, batch_id TEXT NOT NULL, bytes BLOB NOT NULL, received_at INTEGER NOT NULL)"
  );
  sql.exec("CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL)");
};

export const getMeta = (sql: SqlStorage, key: string): string | undefined => {
  const rows = [...sql.exec("SELECT value FROM meta WHERE key = ?", key)];
  return rows[0]?.value as string | undefined;
};

export const setMeta = (sql: SqlStorage, key: string, value: string): void => {
  sql.exec(
    "INSERT INTO meta (key, value) VALUES (?, ?) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
    key,
    value
  );
};

export const headSeq = (sql: SqlStorage): number => {
  const top = [...sql.exec("SELECT MAX(seq) AS top FROM rows")][0]?.top as number | null;
  return Math.max(top ?? 0, seqFloor(sql), Number(getMeta(sql, "headSeq") ?? "0"));
};

export const flushHeadSeq = (sql: SqlStorage): void => {
  const head = headSeq(sql);
  if (head !== Number(getMeta(sql, "headSeq") ?? "0")) setMeta(sql, "headSeq", String(head));
};

export const seqFloor = (sql: SqlStorage): number => Number(getMeta(sql, "seqFloor") ?? "0");

export type AppendOutcome =
  | { ok: true; seq: number; dup: boolean }
  | { ok: false; error: "too_large" | "empty" };

export const appendRow = (
  sql: SqlStorage,
  device: string,
  batchId: string,
  bytes: Uint8Array,
  receivedAt: number
): AppendOutcome => {
  if (bytes.byteLength === 0) return { ok: false, error: "empty" };
  if (bytes.byteLength > MAX_ROW_BYTES) return { ok: false, error: "too_large" };
  const head = headSeq(sql);
  const existing = [
    ...sql.exec("SELECT seq FROM rows WHERE seq > ? AND batch_id = ?", head - DEDUPE_WINDOW, batchId)
  ];
  if (existing.length > 0) {
    return { ok: true, seq: existing[0]!.seq as number, dup: true };
  }
  const seq = head + 1;
  const insert = sql.exec(
    "INSERT OR IGNORE INTO rows (seq, device, batch_id, bytes, received_at) VALUES (?, ?, ?, ?, ?)",
    seq,
    device,
    batchId,
    bytes.buffer.slice(bytes.byteOffset, bytes.byteOffset + bytes.byteLength),
    receivedAt
  );
  if (insert.rowsWritten === 0) {
    const original = [...sql.exec("SELECT seq FROM rows WHERE batch_id = ?", batchId)];
    return { ok: true, seq: original[0]!.seq as number, dup: true };
  }
  return { ok: true, seq, dup: false };
};

export function* rowsAfter(
  sql: SqlStorage,
  after: number,
  excludeDevice?: string
): Generator<LogRow> {
  const cursor = excludeDevice
    ? sql.exec(
        "SELECT seq, device, batch_id, bytes FROM rows WHERE seq > ? AND device != ? ORDER BY seq",
        after,
        excludeDevice
      )
    : sql.exec("SELECT seq, device, batch_id, bytes FROM rows WHERE seq > ? ORDER BY seq", after);
  for (const raw of cursor) {
    yield {
      seq: raw.seq as number,
      device: raw.device as string,
      batchId: raw.batch_id as string,
      bytes: new Uint8Array(raw.bytes as ArrayBuffer)
    };
  }
}

export type CheckpointOutcome =
  | { ok: true; seqFloor: number; pruned: number }
  | { ok: false; error: "floor_regression" | "ahead_of_head" | "empty" | "incomplete" };

export const commitCheckpoint = (
  sql: SqlStorage,
  blobs: BlobStore,
  seqCovered: number,
  frontier: Uint8Array,
  bytes: Uint8Array,
  committedAt: number
): CheckpointOutcome => {
  if (bytes.byteLength === 0) return { ok: false, error: "empty" };
  if (seqCovered < seqFloor(sql)) return { ok: false, error: "floor_regression" };
  if (seqCovered > headSeq(sql)) return { ok: false, error: "ahead_of_head" };
  blobs.put(CHECKPOINT_BLOB, bytes);
  return landCheckpoint(sql, blobs, seqCovered, frontier, bytes.byteLength, committedAt);
};

export const STAGED_CHECKPOINT_BLOB = "checkpoint-upload";
export const STAGED_CHECKPOINT_PREFIX = "checkpoint-upload:";
const UPLOAD_ID_RE = /^[A-Za-z0-9_-]{1,64}$/;

export const stagedCheckpointBlob = (upload: string | null): string | null => {
  if (upload === null) return STAGED_CHECKPOINT_BLOB;
  if (!UPLOAD_ID_RE.test(upload)) return null;
  return `${STAGED_CHECKPOINT_PREFIX}${upload}`;
};

export const commitStagedCheckpoint = (
  sql: SqlStorage,
  blobs: BlobStore,
  seqCovered: number,
  frontier: Uint8Array,
  size: number,
  committedAt: number,
  stagedBlob = STAGED_CHECKPOINT_BLOB
): CheckpointOutcome => {
  const staged = blobs.size(stagedBlob) ?? 0;
  if (size <= 0 || staged === 0) return { ok: false, error: "empty" };
  if (staged !== size) return { ok: false, error: "incomplete" };
  if (seqCovered < seqFloor(sql)) return { ok: false, error: "floor_regression" };
  if (seqCovered > headSeq(sql)) return { ok: false, error: "ahead_of_head" };
  blobs.rename(stagedBlob, CHECKPOINT_BLOB);
  return landCheckpoint(sql, blobs, seqCovered, frontier, size, committedAt);
};

const landCheckpoint = (
  sql: SqlStorage,
  blobs: BlobStore,
  seqCovered: number,
  frontier: Uint8Array,
  size: number,
  committedAt: number
): CheckpointOutcome => {
  blobs.put(FRONTIER_BLOB, frontier);
  const before = rowCount(sql);
  sql.exec("DELETE FROM rows WHERE seq <= ?", seqCovered);
  const pruned = before - rowCount(sql);
  const prevSeq = getMeta(sql, "checkpointSeq");
  const resetSeq = getMeta(sql, "resetCheckpointSeq");
  const resetSeqNum = resetSeq !== undefined ? Number(resetSeq) : undefined;
  const sameSeqReplaced =
    (prevSeq !== undefined && prevSeq === String(seqCovered))
    || (resetSeqNum !== undefined && seqCovered <= resetSeqNum);
  const nextRev = crypto.randomUUID();
  setMeta(sql, "seqFloor", String(seqCovered));
  setMeta(sql, "checkpointSeq", String(seqCovered));
  setMeta(sql, "checkpointSize", String(size));
  setMeta(sql, "checkpointAt", String(committedAt));
  setMeta(sql, "checkpointRev", nextRev);
  setMeta(sql, "checkpointSameSeqReplaced", sameSeqReplaced ? "1" : "0");
  if (resetSeqNum !== undefined && seqCovered >= resetSeqNum) {
    sql.exec("DELETE FROM meta WHERE key = 'resetCheckpointSeq'");
  }
  return { ok: true, seqFloor: seqCovered, pruned };
};

const rowCount = (sql: SqlStorage): number =>
  [...sql.exec("SELECT COUNT(*) AS n FROM rows")][0]?.n as number;

export interface LogStats {
  headSeq: number;
  seqFloor: number;
  rowCount: number;
  rowBytes: number;
  checkpointSeq: number;
  checkpointSize: number;
  checkpointAt: number;
}

export const logStats = (sql: SqlStorage): LogStats => {
  const agg = [
    ...sql.exec("SELECT COUNT(*) AS n, COALESCE(SUM(LENGTH(bytes)), 0) AS b FROM rows")
  ][0]!;
  return {
    headSeq: headSeq(sql),
    seqFloor: seqFloor(sql),
    rowCount: agg.n as number,
    rowBytes: agg.b as number,
    checkpointSeq: Number(getMeta(sql, "checkpointSeq") ?? "0"),
    checkpointSize: Number(getMeta(sql, "checkpointSize") ?? "0"),
    checkpointAt: Number(getMeta(sql, "checkpointAt") ?? "0")
  };
};
