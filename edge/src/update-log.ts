import { CHUNK_BYTES } from "./blobs";

export const ensureUpdateLog = (sql: SqlStorage): void => {
  sql.exec(
    "CREATE TABLE IF NOT EXISTS updates (seq INTEGER PRIMARY KEY AUTOINCREMENT, bytes BLOB NOT NULL, received_at INTEGER NOT NULL, cont INTEGER NOT NULL DEFAULT 0)"
  );
  try {
    sql.exec("ALTER TABLE updates ADD COLUMN cont INTEGER NOT NULL DEFAULT 0");
  } catch {
  }
};

export const appendUpdateRow = (sql: SqlStorage, update: Uint8Array, receivedAt: number): void => {
  for (let off = 0; off < update.byteLength; off += CHUNK_BYTES) {
    const end = Math.min(off + CHUNK_BYTES, update.byteLength);
    sql.exec(
      "INSERT INTO updates (bytes, received_at, cont) VALUES (?, ?, ?)",
      update.buffer.slice(update.byteOffset + off, update.byteOffset + end),
      receivedAt,
      off === 0 ? 0 : 1
    );
  }
};

export function* readUpdateRows(sql: SqlStorage): Generator<Uint8Array> {
  let parts: Uint8Array[] = [];
  const join = (group: Uint8Array[]): Uint8Array => {
    if (group.length === 1) return group[0]!;
    const out = new Uint8Array(group.reduce((n, p) => n + p.length, 0));
    let off = 0;
    for (const p of group) {
      out.set(p, off);
      off += p.length;
    }
    return out;
  };
  for (const row of sql.exec("SELECT bytes, cont FROM updates ORDER BY seq")) {
    const bytes = new Uint8Array(row.bytes as ArrayBuffer);
    if (!(row.cont as number) && parts.length > 0) {
      yield join(parts);
      parts = [];
    }
    parts.push(bytes);
  }
  if (parts.length > 0) yield join(parts);
}
