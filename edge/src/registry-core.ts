export type Hlc = string;

export const encodeHlc = (ms: number, counter: number, device: string): Hlc =>
  `${String(ms).padStart(13, "0")}-${String(counter).padStart(6, "0")}-${device}`;

export const hlcNewer = (a: Hlc, b: Hlc | undefined): boolean => b === undefined || a > b;

export type FieldValue = string | number | boolean | null | FieldValue[] | { [k: string]: FieldValue };

export interface Row {
  kind: string;
  id: string;
  seq: number;
  deleted: boolean;
  delHlc?: Hlc;
  fields: Record<string, FieldValue>;
  clocks: Record<string, Hlc>;
}

export type OpKind = "upsert" | "update" | "delete";

export interface Op {
  kind: string;
  id: string;
  op: OpKind;
  set?: Record<string, FieldValue | null>;
  hlc: Hlc;
  clocks?: Record<string, Hlc>;
}

const ID_RE = /^[A-Za-z0-9_.:@\/-]{1,256}$/;
const KIND_RE = /^[a-z][a-zA-Z0-9]{0,31}$/;
const FIELD_RE = /^[a-zA-Z][a-zA-Z0-9]{0,63}$/;
const HLC_RE = /^\d{13}-\d{6}-[A-Za-z0-9_-]{1,128}$/;
export const MAX_OP_BYTES = 16 * 1024;

export const validateOp = (op: Op): string | null => validateShape(op) ?? validateKindFields(op);

export const validateShape = (op: Op): string | null => {
  if (!KIND_RE.test(op.kind)) return "bad kind";
  if (!ID_RE.test(op.id)) return "bad id";
  if (op.op !== "upsert" && op.op !== "update" && op.op !== "delete") return "bad op";
  if (!HLC_RE.test(op.hlc)) return "bad hlc";
  if (op.op === "delete") {
    if (op.set !== undefined) return "delete carries set";
  } else {
    if (op.set === undefined || typeof op.set !== "object" || Array.isArray(op.set)) {
      return "missing set";
    }
    for (const key of Object.keys(op.set)) {
      if (!FIELD_RE.test(key)) return `bad field: ${key}`;
    }
  }
  if (op.clocks !== undefined) {
    for (const [key, hlc] of Object.entries(op.clocks)) {
      if (!FIELD_RE.test(key)) return `bad clock field: ${key}`;
      if (!HLC_RE.test(hlc)) return `bad clock: ${key}`;
    }
  }
  if (JSON.stringify(op).length > MAX_OP_BYTES) return "op too large";
  return null;
};

/** The fields some kinds allow: a newer room may allow more, so an op
 * refused here may pass once it is deployed. */
export const validateKindFields = (op: Op): string | null => {
  if (op.kind === "sidebarPins") {
    if (op.op === "delete") return "pins use explicit membership, not row deletion";
    for (const [key, value] of Object.entries(op.set ?? {})) {
      if (key === "pinned" && typeof value === "boolean") continue;
      if (key === "orderKey" && typeof value === "string" && value.length <= 8192 && /^[0-9a-f]*[1-9a-f]$/.test(value)) continue;
      return "invalid sidebar pin field";
    }
  }
  if (op.kind === "cloudAgents") {
    for (const [key, value] of Object.entries(op.set ?? {})) {
      if (CLOUD_AGENT_FIELDS.has(key) && (typeof value === "boolean" || value === null)) continue;
      return "invalid cloud agent field";
    }
  }
  return null;
};

const CLOUD_AGENT_FIELDS = new Set(["nativeSubagents", "codeMode", "zeronMcpOnly"]);

export interface ApplyResult {
  row: Row | undefined;
  changed: boolean;
}

export const applyOp = (row: Row | undefined, op: Op): ApplyResult => {
  const clockFor = (field: string): Hlc => op.clocks?.[field] ?? op.hlc;

  if (op.op === "delete") {
    if (row === undefined) {
      return {
        row: { kind: op.kind, id: op.id, seq: 0, deleted: true, delHlc: op.hlc, fields: {}, clocks: {} },
        changed: true
      };
    }
    if (row.deleted ? hlcNewer(op.hlc, row.delHlc) : hlcNewer(op.hlc, maxClock(row))) {
      return {
        row: { ...row, deleted: true, delHlc: op.hlc, fields: {}, clocks: {} },
        changed: true
      };
    }
    return { row, changed: false };
  }

  let base: Row;
  if (row === undefined) {
    if (op.op === "update") return { row: undefined, changed: false };
    base = { kind: op.kind, id: op.id, seq: 0, deleted: false, fields: {}, clocks: {} };
  } else if (row.deleted) {
    if (op.op === "update") return { row, changed: false };
    if (!hlcNewer(op.hlc, row.delHlc)) return { row, changed: false };
    base = { kind: row.kind, id: row.id, seq: row.seq, deleted: false, delHlc: row.delHlc, fields: {}, clocks: {} };
  } else {
    base = row;
  }

  let changed = row === undefined || (row.deleted && !base.deleted);
  let fields = base.fields;
  let clocks = base.clocks;
  for (const [key, value] of Object.entries(op.set ?? {})) {
    const clock = clockFor(key);
    if (!hlcNewer(clock, clocks[key])) continue;
    if (fields === base.fields) {
      fields = { ...base.fields };
      clocks = { ...base.clocks };
    }
    if (value === null) delete fields[key];
    else fields[key] = value;
    clocks[key] = clock;
    changed = true;
  }
  if (!changed) return { row: base, changed: false };
  return { row: { ...base, deleted: false, fields, clocks }, changed: true };
};

export const maxClock = (row: Row): Hlc | undefined => {
  let max: Hlc | undefined = row.delHlc;
  for (const clock of Object.values(row.clocks)) {
    if (max === undefined || clock > max) max = clock;
  }
  return max;
};

export const rowToSeedOp = (row: Row): Op => {
  if (row.deleted) {
    return { kind: row.kind, id: row.id, op: "delete", hlc: row.delHlc ?? encodeHlc(0, 0, "seed") };
  }
  const max = maxClock(row) ?? encodeHlc(0, 0, "seed");
  return {
    kind: row.kind,
    id: row.id,
    op: "upsert",
    set: { ...row.fields },
    hlc: max,
    clocks: { ...row.clocks }
  };
};
