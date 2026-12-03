import type { SandboxMachine } from "./sandbox-provider";

export type CloudState =
  | "off"
  | "provisioning"
  | "starting"
  | "ready"
  | "sleeping"
  | "stopping"
  | "error"
  | "deleting"
  | "data_expired";

export type WorkflowKind = "provision" | "wake" | "sleep" | "delete";

export const cloudAccountName = (orgId: string, userId: string): string => `cloud1/${orgId}/${userId}`;

export const CLOUD_DEVICE_PREFIX = "cloud-";

export const newCloudDeviceId = (): string => `${CLOUD_DEVICE_PREFIX}${crypto.randomUUID()}`;

export const workflowInstanceId = (kind: WorkflowKind, deviceId: string, generation: number): string =>
  `${kind === "provision" ? "prov" : kind}-${deviceId}-${generation}`;

export const TOKEN_WINDOW_MS = 120_000;

export const tokenTimestampCheck = (
  ts: number,
  lastAccepted: number | undefined,
  now: number
): "ok" | "stale" | "replay" => {
  if (!Number.isSafeInteger(ts) || Math.abs(now - ts) > TOKEN_WINDOW_MS) return "stale";
  if (lastAccepted !== undefined && ts <= lastAccepted) return "replay";
  return "ok";
};

export const HEARTBEAT_STALE_MS = 3 * 60_000;

export const FAST_BEAT_MAX_MS = 20_000;
export const FAST_STALE_MIN_MS = 45_000;

export const heartbeatStaleMs = (beatEveryMs: number | undefined): number =>
  beatEveryMs !== undefined && beatEveryMs > 0 && beatEveryMs <= FAST_BEAT_MAX_MS
    ? Math.max(FAST_STALE_MIN_MS, 3 * beatEveryMs)
    : HEARTBEAT_STALE_MS;

export interface IdleInput {
  readonly now: number;
  readonly idleMs: number;
  readonly lastActiveAt: number | undefined;
  readonly lastHeartbeatAt: number | undefined;
  readonly activeRuns: number;
  readonly clients: number;
}

export type IdleDecision = { readonly sleep: true } | { readonly sleep: false; readonly checkAt: number };

export const idleDecision = (input: IdleInput): IdleDecision => {
  const { now, idleMs } = input;
  const fresh =
    input.lastHeartbeatAt !== undefined && now - input.lastHeartbeatAt < HEARTBEAT_STALE_MS;
  if (fresh && (input.activeRuns > 0 || input.clients > 0)) {
    return { sleep: false, checkAt: now + idleMs };
  }
  const since = input.lastActiveAt ?? 0;
  if (now - since >= idleMs) return { sleep: true };
  return { sleep: false, checkAt: since + idleMs };
};

export const TTL_EXTEND_EVERY_MS = 10 * 60_000;

export const shouldExtendTtl = (input: {
  readonly ttlSeconds: number | null;
  readonly busy: boolean;
  readonly lastExtendedAt: number | undefined;
  readonly now: number;
}): boolean =>
  input.ttlSeconds !== null &&
  input.busy &&
  input.now - (input.lastExtendedAt ?? 0) >= TTL_EXTEND_EVERY_MS;

export const parseTtlSeconds = (raw: string | undefined): number | null => {
  if (raw === undefined || raw.trim() === "" || raw.trim() === "null") return null;
  const n = Number(raw);
  return Number.isInteger(n) && n > 0 ? n : null;
};

export const parseMaxAwake = (raw: string | undefined): number => {
  const n = Number(raw);
  return Number.isInteger(n) && n > 0 ? n : 5;
};

export interface MachineSpec {
  readonly id: SandboxMachine;
  readonly name: string;
  readonly vcpu: number;
  readonly memoryGB: number;
  readonly diskGiB: number;
  readonly creditMultiplier: number;
}

export const MACHINES: readonly MachineSpec[] = [
  { id: "small", name: "Small", vcpu: 2, memoryGB: 4, diskGiB: 51.2, creditMultiplier: 0.5 },
  { id: "default", name: "Default", vcpu: 4, memoryGB: 8, diskGiB: 51.2, creditMultiplier: 1 },
  { id: "large", name: "Large", vcpu: 8, memoryGB: 16, diskGiB: 111.8, creditMultiplier: 2 },
  { id: "xlarge", name: "Extra large", vcpu: 16, memoryGB: 32, diskGiB: 251, creditMultiplier: 5.56 }
];

export const machineSpec = (id: string | undefined): MachineSpec | undefined => MACHINES.find((m) => m.id === id);

export const machineName = (raw: unknown): SandboxMachine | undefined =>
  typeof raw === "string" ? machineSpec(raw)?.id : undefined;

export type DiskLevel = "ok" | "warn" | "critical";

export const DISK_WARN = 0.8;
export const DISK_CRITICAL = 0.9;

export const diskLevel = (usedGiB: number, capacityGiB: number): DiskLevel => {
  const share = usedGiB / capacityGiB;
  return share >= DISK_CRITICAL ? "critical" : share >= DISK_WARN ? "warn" : "ok";
};

export const REFRESH_MARGIN_MS = 2 * 24 * 60 * 60_000;

export const refreshDueAt = (stoppedAt: number, retentionMs: number): number =>
  stoppedAt + retentionMs - REFRESH_MARGIN_MS;

export const parseMachine = (raw: string | undefined): SandboxMachine => machineName(raw) ?? "default";

export const parseTemplate = (raw: string | undefined): string | undefined => {
  const name = raw?.trim();
  return name && /^[A-Za-z0-9._-]{1,128}$/.test(name) ? name : undefined;
};

const FIRST_REPORT_GRACE_MS = 60_000;

export const AWAKE_STATES: ReadonlySet<CloudState> = new Set(["provisioning", "starting", "ready"]);

export interface AwakeSession {
  readonly chatId: string;
  readonly state: CloudState;
  readonly lastActiveAt?: number;
  readonly lastHeartbeatAt?: number;
  readonly activeRuns: number;
  readonly clients: number;
  readonly backgroundRuns?: number;
}

export const planEviction = (
  sessions: readonly AwakeSession[],
  waking: string,
  maxAwake: number,
  now: number
): string[] | undefined => {
  const awake = sessions.filter((s) => s.chatId !== waking && AWAKE_STATES.has(s.state));
  const need = awake.length - maxAwake + 1;
  if (need <= 0) return [];
  const idle = awake
    .filter((s) => {
      if (s.state !== "ready") return false;
      if (s.lastHeartbeatAt === undefined) {
        return now - (s.lastActiveAt ?? 0) >= FIRST_REPORT_GRACE_MS;
      }
      if (now - s.lastHeartbeatAt >= HEARTBEAT_STALE_MS) return true;
      return s.activeRuns === 0 && s.clients === 0 && (s.backgroundRuns ?? 0) === 0;
    })
    .sort((a, b) => (a.lastActiveAt ?? 0) - (b.lastActiveAt ?? 0));
  return idle.length >= need ? idle.slice(0, need).map((s) => s.chatId) : undefined;
};

export const parseIdleMs = (raw: string | undefined): number => {
  const minutes = Number(raw);
  return (Number.isFinite(minutes) && minutes > 0 ? minutes : 10) * 60_000;
};
