import { applyOp, type Op, type Row } from "./registry-core";

export type RunnerReach = "devices" | "isolated";

export const isRunnerReach = (value: unknown): value is RunnerReach => value === "devices" || value === "isolated";

const HOSTED_KINDS = new Set(["chats", "spaces", "sessions"]);

const ACCOUNT_READ_KINDS = new Set(["pluginSwitches"]);

const HOST_FIELD = "deviceId";

const CHILD_FIELDS = new Set(["title", "archived"]);

export interface RunnerScope {
  readonly spaces: ReadonlySet<string>;
  readonly children: ReadonlySet<string>;
}

export const NO_SCOPE: RunnerScope = { spaces: new Set(), children: new Set() };

const hostOf = (row: Row | undefined): string | undefined => {
  if (!row || row.deleted) return undefined;
  const host = row.fields.deviceId;
  return typeof host === "string" ? host : undefined;
};

export const runnerOpRefusal = (
  device: string,
  before: Row | undefined,
  op: Op,
  reach: RunnerReach,
  children: ReadonlySet<string> = NO_SCOPE.children
): string | null => {
  if (op.kind === "devices") return op.id === device ? null : "not this runner's device row";
  if (!HOSTED_KINDS.has(op.kind)) return `kind ${op.kind} is not writable by a runner`;
  const live = before !== undefined && !before.deleted ? before : undefined;
  if (live && hostOf(live) !== device) {
    const child = children.has(op.id);
    if (op.op === "delete") {
      return child && (op.kind === "chats" || op.kind === "sessions") ? null : "hosted by another device";
    }
    if (op.kind !== "chats") return "hosted by another device";
    const keys = [...Object.keys(op.set ?? {}), ...Object.keys(op.clocks ?? {})];
    if (reach === "isolated") {
      if (!child) return "hosted by another device";
      return keys.every((key) => CHILD_FIELDS.has(key)) ? null : "a parent may only rename, archive or delete its child chats";
    }
    return keys.includes(HOST_FIELD) ? "a chat on another device stays hosted there" : null;
  }
  if (op.op === "delete") return live ? null : "no row of this runner's to delete";
  if (before?.deleted) return "a runner cannot revive a deleted row";
  const { row } = applyOp(before, op);
  if (!row || row.deleted) return null;
  const host = hostOf(row);
  if (reach === "devices" && before === undefined && op.kind === "chats" && host !== undefined) return null;
  if (host !== device) return "the row would not be hosted by this runner";
  return null;
};

export const runnerCanSee = (device: string, row: Row, reach: RunnerReach, scope: RunnerScope = NO_SCOPE): boolean => {
  if (row.kind === "devices") return true;
  if (ACCOUNT_READ_KINDS.has(row.kind)) return true;
  if (row.kind === "cloudAgents") return true;
  if (!HOSTED_KINDS.has(row.kind)) return false;
  if (reach === "devices" || row.deleted) return true;
  if (hostOf(row) === device) return true;
  if (row.kind === "spaces") return scope.spaces.has(row.id);
  return scope.children.has(row.id);
};

export const parentOf = (row: Row | undefined): string | undefined => {
  if (!row || row.deleted || row.kind !== "chats") return undefined;
  const parent = row.fields.parentChatId;
  return typeof parent === "string" && parent !== "" ? parent : undefined;
};

export const chatHost = (row: Row | undefined): string | undefined =>
  row?.kind === "chats" ? hostOf(row) : undefined;
