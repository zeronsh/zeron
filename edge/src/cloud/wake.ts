import { SandboxError, type SandboxFailure, type SandboxMachine, type SandboxProvider, type SandboxState } from "./sandbox-provider";

export const FAST_WAKE_DEADLINE_MS = 45_000;
export const MAX_WAKE_KICKS = 2;

export const slowWakeMs = (raw: string | undefined): number => {
  const seconds = Number(raw);
  return Number.isFinite(seconds) && seconds > 0 ? Math.round(seconds * 1000) : FAST_WAKE_DEADLINE_MS;
};
export const ENGINE_START_GRACE_MS = 3_000;
const CALL_RETRY_MS = 500;
const RESUME_ATTEMPTS = 3;

export const wakePollMs = (elapsedMs: number): number => {
  if (elapsedMs < 10_000) return 250;
  return elapsedMs < 30_000 ? 500 : 1_000;
};

export interface WakeStages {
  readonly started: number;
  resumed?: number;
  ready?: number;
  engineStarted?: number;
  engineExit?: number | null;
  engineRetried?: number;
  slow?: number;
  slowReason?: string;
  kickedAt?: number;
  kicks?: number;
}

export interface FastWake {
  readonly state: SandboxState;
  readonly stages: WakeStages;
  readonly refused?: SandboxFailure;
}

export interface FastWakeOptions {
  readonly ttlSeconds: number | null;
  readonly machine?: SandboxMachine;
  readonly startCommand: string;
  readonly deadlineMs?: number;
  readonly now?: () => number;
  readonly sleep?: (ms: number) => Promise<unknown>;
}

const transient = (e: unknown): boolean => !(e instanceof SandboxError) || e.kind === "retryable";

export const fastWake = async (
  provider: SandboxProvider,
  sandboxId: string,
  options: FastWakeOptions
): Promise<FastWake> => {
  const now = options.now ?? Date.now;
  const sleep = options.sleep ?? ((ms: number) => new Promise((resolve) => setTimeout(resolve, ms)));
  const started = now();
  const deadline = started + (options.deadlineMs ?? FAST_WAKE_DEADLINE_MS);
  const stages: WakeStages = { started };

  const read = async (fallback: SandboxState): Promise<SandboxState> => {
    try {
      return (await provider.get(sandboxId)).state;
    } catch (e) {
      if (transient(e)) return fallback;
      throw e;
    }
  };

  let state = await read("stopped");
  if (state === "deleted") return { state, stages };

  if (state === "stopped" || state === "stopping" || state === "error") {
    const stopping = state === "stopping";
    for (let attempt = 1; ; attempt++) {
      try {
        await provider.resume(sandboxId, { ttlSeconds: options.ttlSeconds, ...(options.machine ? { machine: options.machine } : {}) });
        stages.resumed = now();
        state = "provisioning";
        break;
      } catch (e) {
        if (e instanceof SandboxError && e.failure) return { state, stages, refused: e.failure };
        if (stopping && !transient(e)) return { state, stages };
        if (!transient(e) || attempt >= RESUME_ATTEMPTS) throw e;
        await sleep(CALL_RETRY_MS);
      }
    }
  }

  let answered = false;
  let over = false;
  const startEngine = async (): Promise<void> => {
    while (!over && now() < deadline) {
      try {
        const result = await provider.exec(sandboxId, { command: options.startCommand, timeoutSeconds: 60 });
        stages.engineStarted = now();
        stages.engineExit = result.exitCode;
        answered = true;
        return;
      } catch (e) {
        if (!transient(e) && !(e instanceof SandboxError && e.kind === "conflict")) {
          console.warn("cloud wake: starting the engine failed", String(e));
          stages.engineExit = null;
          answered = true;
          return;
        }
        await sleep(CALL_RETRY_MS);
      }
    }
  };
  const engine = startEngine();

  const commandRan = () => answered && typeof stages.engineExit === "number";
  while (state !== "ready" && !commandRan() && now() < deadline) {
    await sleep(wakePollMs(now() - started));
    if (commandRan()) break;
    state = await read(state);
    if (state === "error" || state === "deleted") {
      over = true;
      return { state, stages };
    }
  }
  if (commandRan()) state = "ready";
  if (state === "ready") stages.ready = now();
  if (!answered) await Promise.race([engine, sleep(ENGINE_START_GRACE_MS)]);
  over = true;
  return { state, stages };
};

export interface WakeTrace {
  readonly requested: number;
  readonly asleepMs?: number;
  online?: number;
  stages?: WakeStages;
  engine?: EngineTiming;
}

export interface EngineTiming {
  sent?: number;
  machineBoot?: number;
  processStart?: number;
  engineRun?: number;
  token?: number;
  relay?: number;
  nudge?: number;
  command?: number;
  agentSpawn?: number;
  agentStarted?: number;
  firstOutput?: number;
  updateChecked?: number;
  updateStarted?: number;
  updateRestart?: number;
  resumed?: number;
  released?: number;
  version?: string;
  updatedFrom?: string;
  updatedTo?: string;
  updateResult?: string;
}

export const WAKE_STAGES = ["updating", "slow"] as const;
export type WakeStage = (typeof WAKE_STAGES)[number];
export const WAKE_STAGE_TTL_MS = 10 * 60_000;

export const parseWakeStage = (body: unknown): { stage: WakeStage | null } | undefined => {
  if (typeof body !== "object" || body === null) return undefined;
  const { stage } = body as { stage?: unknown };
  if (stage === null || stage === undefined) return { stage: null };
  return (WAKE_STAGES as readonly unknown[]).includes(stage) ? { stage: stage as WakeStage } : undefined;
};

const ENGINE_KEYS = [
  "sent",
  "machineBoot",
  "processStart",
  "engineRun",
  "token",
  "relay",
  "nudge",
  "command",
  "agentSpawn",
  "agentStarted",
  "firstOutput",
  "updateChecked",
  "updateStarted",
  "updateRestart",
  "resumed",
  "released"
] as const satisfies readonly (keyof EngineTiming)[];

const ENGINE_LABELS = ["version", "updatedFrom", "updatedTo", "updateResult"] as const satisfies readonly (keyof EngineTiming)[];
const LABEL_RE = /^[A-Za-z0-9._+-]{1,64}$/;

export const parseEngineTiming = (body: unknown, now: number): EngineTiming | undefined => {
  if (typeof body !== "object" || body === null) return undefined;
  const raw = body as Record<string, unknown>;
  const timing: EngineTiming = {};
  for (const key of ENGINE_KEYS) {
    const value = raw[key];
    if (value === undefined || value === null) continue;
    if (typeof value !== "number" || !Number.isInteger(value)) return undefined;
    if (value < 0 || value > now + 86_400_000) return undefined;
    timing[key] = value;
  }
  for (const key of ENGINE_LABELS) {
    const value = raw[key];
    if (value === undefined || value === null) continue;
    if (typeof value !== "string" || !LABEL_RE.test(value)) return undefined;
    timing[key] = value;
  }
  return timing;
};

const timeline = (trace: WakeTrace, engine: EngineTiming | undefined): readonly (readonly [string, number | undefined])[] => [
  ["sent", engine?.sent],
  ["requested", trace.requested],
  ["workflowStarted", trace.stages?.started],
  ["resumed", trace.stages?.resumed],
  ["slow", trace.stages?.slow],
  ["kicked", trace.stages?.kickedAt],
  ["machineBoot", engine?.machineBoot],
  ["ready", trace.stages?.ready],
  ["engineStarted", trace.stages?.engineStarted],
  ["processStart", engine?.processStart],
  ["engineRun", engine?.engineRun],
  ["token", engine?.token],
  ["online", trace.online],
  ["relay", engine?.relay],
  ["nudge", engine?.nudge],
  ["updateChecked", engine?.updateChecked],
  ["updateStarted", engine?.updateStarted],
  ["updateRestart", engine?.updateRestart],
  ["resumed", engine?.resumed],
  ["released", engine?.released],
  ["command", engine?.command],
  ["agentSpawn", engine?.agentSpawn],
  ["agentStarted", engine?.agentStarted],
  ["firstOutput", engine?.firstOutput]
];

export interface WakeTiming {
  readonly at: Readonly<Record<string, number>>;
  readonly spans: Readonly<Record<string, number>>;
  readonly requestedAt: number;
  readonly asleepMs?: number;
  readonly engineExit?: number | null;
  readonly engineRetried?: boolean;
  readonly slowReason?: string;
  readonly kicks?: number;
  readonly version?: string;
  readonly updatedFrom?: string;
  readonly updatedTo?: string;
  readonly updateResult?: string;
}

export const wakeTiming = (trace: WakeTrace, engine?: EngineTiming): WakeTiming => {
  const at: Record<string, number> = {};
  for (const [stage, time] of timeline(trace, engine)) {
    if (time !== undefined) at[stage] = time - trace.requested;
  }
  const span = (from: string, to: string): [string, number][] =>
    at[from] !== undefined && at[to] !== undefined ? [[`${from}To${to[0]!.toUpperCase()}${to.slice(1)}`, at[to]! - at[from]!]] : [];
  return {
    at,
    spans: Object.fromEntries([
      ...span("sent", "requested"),
      ...span("engineRun", "updateChecked"),
      ...span("updateStarted", "updateRestart"),
      ...span("updateRestart", "resumed"),
      ...span("resumed", "released"),
      ...span("updateStarted", "released"),
      ...span("engineRun", "released"),
      ...span("requested", "online"),
      ...span("requested", "ready"),
      ...span("online", "command"),
      ...span("command", "agentSpawn"),
      ...span("agentSpawn", "agentStarted"),
      ...span("agentStarted", "firstOutput"),
      ...span("sent", "agentSpawn"),
      ...span("sent", "agentStarted"),
      ...span("sent", "firstOutput")
    ]),
    requestedAt: trace.requested,
    ...(trace.asleepMs === undefined ? {} : { asleepMs: trace.asleepMs }),
    ...(trace.stages?.engineExit === undefined ? {} : { engineExit: trace.stages.engineExit }),
    ...(trace.stages?.engineRetried === undefined ? {} : { engineRetried: true }),
    ...(trace.stages?.slowReason === undefined ? {} : { slowReason: trace.stages.slowReason }),
    ...(trace.stages?.kicks === undefined ? {} : { kicks: trace.stages.kicks }),
    ...(engine?.version === undefined ? {} : { version: engine.version }),
    ...(engine?.updatedFrom === undefined ? {} : { updatedFrom: engine.updatedFrom }),
    ...(engine?.updatedTo === undefined ? {} : { updatedTo: engine.updatedTo }),
    ...(engine?.updateResult === undefined ? {} : { updateResult: engine.updateResult })
  };
};
