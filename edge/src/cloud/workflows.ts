import { WorkflowEntrypoint, type WorkflowEvent, type WorkflowStep } from "cloudflare:workers";
import { NonRetryableError } from "cloudflare:workflows";
import type { Env } from "../env";
import type { LifecycleParams, ProvisionParams } from "./cloud-account";
import {
  QUIESCE_BUSY_EXIT,
  QUIESCE_ENGINE_COMMAND,
  RESTART_ENGINE_COMMAND,
  START_ENGINE_COMMAND,
  STOP_ENGINE_COMMAND,
  installCommand,
  type SessionEnv
} from "./install-script";
import { cloudAccountName, parseMachine, parseTemplate, parseTtlSeconds } from "./policy";
import { sandboxProvider } from "./providers";
import { MAX_WAKE_KICKS, fastWake, slowWakeMs, type WakeStages } from "./wake";
import {
  SandboxError,
  classifyFailure,
  effectiveTtl,
  stopRetryable,
  type SandboxFailure,
  type SandboxMachine,
  type SandboxProvider,
  type SandboxState
} from "./sandbox-provider";

type StepConfig = Parameters<WorkflowStep["do"]>[1] & object;

const PROVIDER_STEP = {
  retries: { limit: 6, delay: "5 seconds", backoff: "exponential" },
  timeout: "2 minutes"
} as const satisfies StepConfig;

const FAST_WAKE_STEP = {
  retries: { limit: 3, delay: "2 seconds", backoff: "exponential" },
  timeout: "2 minutes"
} as const satisfies StepConfig;

const DO_STEP = {
  retries: { limit: 10, delay: "2 seconds", backoff: "exponential" },
  timeout: "30 seconds"
} as const satisfies StepConfig;

const STOP_STEP = {
  retries: { limit: 8, delay: "30 seconds", backoff: "exponential" },
  timeout: "2 minutes"
} as const satisfies StepConfig;

const providerCall = async <T>(doing: string, run: () => Promise<T>): Promise<T> => {
  try {
    return await run();
  } catch (e) {
    const failure = classifyFailure(e, doing);
    throw failure.retryable ? new Error(failure.message) : new NonRetryableError(failure.message);
  }
};

const failureMessage = (e: unknown): string => {
  const message = (e instanceof Error ? e.message : String(e)).replace(/^(?:[A-Za-z]*Error: )+/, "");
  return (message || "Cloud setup failed.").slice(0, 300);
};

const tail = (text: string): string => text.trim().split("\n").slice(-5).join(" | ").slice(-300);

const pollDelay = (attempt: number) => (attempt <= 5 ? "2 seconds" : "10 seconds");

const readState = (step: WorkflowStep, provider: SandboxProvider, sandboxId: string, name: string) =>
  step.do(name, PROVIDER_STEP, async () =>
    (await providerCall("check the Cloud sandbox", () => provider.get(sandboxId))).state
  );

const gone = (state: SandboxState): never => {
  throw new NonRetryableError(
    state === "deleted"
      ? "The Cloud sandbox no longer exists. Delete Cloud and enable it again."
      : "The Cloud sandbox is in an error state."
  );
};

const pollSandbox = async (
  step: WorkflowStep,
  provider: SandboxProvider,
  sandboxId: string,
  label: string,
  done: (state: SandboxState) => boolean,
  maxPolls: number
): Promise<SandboxState> => {
  let state: SandboxState = "provisioning";
  for (let i = 1; i <= maxPolls; i++) {
    state = await readState(step, provider, sandboxId, `${label}-poll-${i}`);
    if (done(state)) return state;
    if (state === "error" || state === "deleted") gone(state);
    if (i < maxPolls) await step.sleep(`${label}-wait-${i}`, pollDelay(i));
  }
  return state;
};

const ensureRunning = async (
  step: WorkflowStep,
  provider: SandboxProvider,
  sandboxId: string,
  ttlSeconds: number | null,
  label: string,
  machine?: SandboxMachine
): Promise<SandboxFailure | undefined> => {
  let state = await readState(step, provider, sandboxId, `${label}-state`);
  if (state === "deleted") gone(state);
  if (state === "stopping") {
    state = await pollSandbox(step, provider, sandboxId, `${label}-stopped`, (s) => s === "stopped", 40);
  }
  if (state === "stopped" || state === "error") {
    const refused = await step.do(`${label}-resume`, PROVIDER_STEP, async (): Promise<SandboxFailure | null> => {
      try {
        await provider.resume(sandboxId, { ttlSeconds, ...(machine ? { machine } : {}) });
        return null;
      } catch (e) {
        if (e instanceof SandboxError && e.failure) return e.failure;
        const failure = classifyFailure(e, "wake the Cloud sandbox");
        throw failure.retryable ? new Error(failure.message) : new NonRetryableError(failure.message);
      }
    });
    if (refused) return refused;
  }
  if (state !== "ready") {
    const final = await pollSandbox(step, provider, sandboxId, `${label}-ready`, (s) => s === "ready", 60);
    if (final !== "ready") throw new NonRetryableError("The Cloud sandbox didn't start in time.");
  }
  return undefined;
};

const stopSandbox = async (
  step: WorkflowStep,
  provider: SandboxProvider,
  sandboxId: string,
  doing: string
): Promise<"stopped" | "error"> => {
  for (let round = 1; round <= 3; round++) {
    const state = await readState(step, provider, sandboxId, `state-${round}`);
    if (state === "stopped" || state === "error") return state;
    if (state === "deleted") gone(state);
    if (state !== "stopping") {
      await step.do(`stop-${round}`, STOP_STEP, async () => {
        try {
          await provider.stop(sandboxId);
        } catch (e) {
          const { message } = classifyFailure(e, doing);
          throw stopRetryable(e) ? new Error(message) : new NonRetryableError(message);
        }
        return true;
      });
    }
    if ((await pollSandbox(step, provider, sandboxId, `stopped-${round}`, (s) => s === "stopped", 30)) === "stopped") {
      return "stopped";
    }
  }
  throw new NonRetryableError(`Couldn't ${doing}: the Cloud sandbox didn't stop.`);
};

const awaitSignal = async (
  step: WorkflowStep,
  type: "enrolled" | "online",
  suffix: string,
  check: () => Promise<boolean>,
  timeout: "90 seconds" | "5 minutes" | "10 minutes" | number
): Promise<boolean> => {
  if (await step.do(`check-${type}${suffix}`, DO_STEP, check)) return true;
  try {
    await step.waitForEvent(`wait-${type}${suffix}`, { type, timeout });
    return true;
  } catch {
    return step.do(`recheck-${type}${suffix}`, DO_STEP, check);
  }
};

const accountStub = (env: Env, p: { orgId: string; userId: string }) => {
  const ns = env.CLOUD_ACCOUNTS;
  if (!ns) throw new NonRetryableError("Cloud is not configured on this server.");
  return ns.get(ns.idFromName(cloudAccountName(p.orgId, p.userId)));
};

const requireProvider = (env: Env, name: string): SandboxProvider => {
  const provider = sandboxProvider(env, name);
  if (!provider) throw new NonRetryableError(`Cloud is not configured on this server (no "${name}" sandbox provider).`);
  return provider;
};

const ttlFor = (env: Env, provider: SandboxProvider) =>
  effectiveTtl(provider.capabilities, parseTtlSeconds(env.CLOUD_TTL_SECONDS));

const sessionEnv = (p: ProvisionParams): SessionEnv => ({
  ZERON_RUNNER_ENROLL: `${p.orgId}.${p.userId}.${p.deviceId}.${p.enrollCode}`,
  ZERON_EDGE_URL: p.edgeUrl,
  ZERON_DEVICE_NAME: "Cloud session",
  ZERON_DEVICE_PLATFORM: "cloud",
  ZERON_CLOUD_ACCOUNT: p.accountDeviceId,
  ZERON_CLOUD_CHAT: p.chatId,
  ZERON_CLOUD_REPO: p.project.cloneUrl,
  ZERON_CLOUD_PATH: p.project.path,
  ZERON_CLOUD_BRANCH: p.project.defaultBranch
});

export class ProvisionWorkflow extends WorkflowEntrypoint<Env, ProvisionParams> {
  async run(event: WorkflowEvent<ProvisionParams>, step: WorkflowStep): Promise<void> {
    const p = event.payload;
    const account = accountStub(this.env, p);
    try {
      const provider = requireProvider(this.env, p.provider);
      const ttlSeconds = ttlFor(this.env, provider);
      const machine = p.machine ?? parseMachine(this.env.CLOUD_MACHINE);
      const template = parseTemplate(this.env.CLOUD_TEMPLATE);
      const env = sessionEnv(p);
      let sandboxId = p.sandboxId;
      if (!sandboxId) {
        const created = await step.do("create-sandbox", { ...PROVIDER_STEP, sensitive: "output" }, async () => {
          const sandbox = await providerCall("create the Cloud sandbox", () =>
            provider.create({
              idempotencyKey: `${p.deviceId}-g${p.generation}`,
              machine,
              ttlSeconds,
              env: { ...env },
              ...(template ? { from: template } : {})
            })
          );
          return { id: sandbox.sandboxId, createdAt: sandbox.createdAt ?? Date.now() };
        });
        sandboxId = created.id;
        const current = await step.do("record-sandbox", DO_STEP, () =>
          account.wfSandboxCreated(p.chatId, p.generation, p.provider, created.id, machine, created.createdAt)
        );
        if (!current) {
          const adopted = await step.do("sandbox-adopted", DO_STEP, () => account.wfSandboxAdopted(created.id));
          if (!adopted) {
            await stopSandbox(step, provider, created.id, "stop a superseded Cloud sandbox");
            await step.do("drop-superseded-sandbox", PROVIDER_STEP, async () => {
              try {
                await provider.delete(created.id);
              } catch (e) {
                if (e instanceof SandboxError && e.kind === "notFound") return {};
                const failure = classifyFailure(e, "delete a superseded Cloud sandbox");
                throw failure.retryable ? new Error(failure.message) : new NonRetryableError(failure.message);
              }
              return {};
            });
          }
          return;
        }
      }
      const id = sandboxId;
      const refused = await ensureRunning(step, provider, id, ttlSeconds, "boot");
      if (refused) throw new NonRetryableError(refused.kind === "data_expired" ? "The Cloud sandbox's data was deleted." : "The Cloud sandbox's disk doesn't fit its machine size.");
      await step.do(
        "install-engine",
        { retries: { limit: 3, delay: "15 seconds", backoff: "exponential" }, timeout: "11 minutes", sensitive: "output" },
        async () => {
          const result = await providerCall("install the Cloud engine", () =>
            provider.exec(id, { command: installCommand(env), timeoutSeconds: 600 })
          );
          if (result.exitCode !== 0) {
            throw new Error(
              `Cloud engine install failed (exit ${result.exitCode ?? "?"}${result.timedOut ? ", timed out" : ""}): ${tail(result.stderr || result.stdout)}`
            );
          }
          return { installed: true };
        }
      );
      if (!(await awaitSignal(step, "enrolled", "", () => account.wfEnrolled(p.chatId, p.generation), "10 minutes"))) {
        throw new NonRetryableError("The Cloud engine didn't come online (no enrollment within 10 minutes).");
      }
      await step.do("mark-ready", DO_STEP, () => account.wfReady(p.chatId, p.generation));
    } catch (e) {
      await step.do("mark-error", DO_STEP, () => account.wfFailed(p.chatId, p.generation, failureMessage(e)));
    }
  }
}

export class WakeWorkflow extends WorkflowEntrypoint<Env, LifecycleParams> {
  async run(event: WorkflowEvent<LifecycleParams>, step: WorkflowStep): Promise<void> {
    const p = event.payload;
    const account = accountStub(this.env, p);
    try {
      const provider = requireProvider(this.env, p.provider);
      const ttlSeconds = ttlFor(this.env, provider);
      const machine = p.machine;
      if (machine) await stopSandbox(step, provider, p.sandboxId, "change the machine's size");
      const slowMs = slowWakeMs(this.env.CLOUD_WAKE_SLOW_SECONDS);
      const wakeUp = (name: string) =>
        step.do(name, FAST_WAKE_STEP, () =>
          providerCall("wake the Cloud sandbox", () =>
            fastWake(provider, p.sandboxId, {
              ttlSeconds,
              startCommand: START_ENGINE_COMMAND,
              deadlineMs: slowMs,
              ...(machine ? { machine } : {})
            })
          )
        );
      let wake = await wakeUp("wake-up");
      if (wake.state === "error" || wake.state === "deleted") gone(wake.state);
      const slow: Pick<WakeStages, "slow" | "slowReason" | "kickedAt" | "kicks"> = {};
      for (let kick = 1; !wake.refused && wake.state !== "ready" && kick <= MAX_WAKE_KICKS; kick++) {
        if (slow.slow === undefined) {
          const reason = `resume still ${wake.state} after ${Math.round(slowMs / 1000)} s`;
          slow.slow = await step.do("say-slow", DO_STEP, () => account.wfSlowWake(p.chatId, p.generation, reason));
          slow.slowReason = reason;
        }
        const stopped = await step.do(`kick-stop-${kick}`, PROVIDER_STEP, async () => {
          try {
            await provider.stop(p.sandboxId);
            return true;
          } catch (e) {
            console.warn("cloud wake: stopping a stuck resume failed", failureMessage(e));
            return false;
          }
        });
        if (!stopped) break;
        const state = await pollSandbox(step, provider, p.sandboxId, `kick-stopped-${kick}`, (s) => s === "stopped", 30);
        if (state !== "stopped") break;
        wake = await wakeUp(`wake-up-kick-${kick}`);
        slow.kickedAt = wake.stages.started;
        slow.kicks = kick;
        if (wake.state === "error" || wake.state === "deleted") gone(wake.state);
      }
      const refused =
        wake.refused ??
        (wake.state === "ready" ? undefined : await ensureRunning(step, provider, p.sandboxId, ttlSeconds, "wake", machine));
      if (refused) {
        await step.do("mark-refused", DO_STEP, () => account.wfWakeRefused(p.chatId, p.generation, refused));
        return;
      }
      if (machine) {
        await step.do("record-size", DO_STEP, () => account.wfResumedOn(p.chatId, p.generation, machine));
      }
      const online = () => account.wfOnline(p.chatId, p.generation);
      const stages: WakeStages = { ...wake.stages, ...slow };
      if (wake.stages.engineExit !== 0 && !(await step.do("check-online-first", DO_STEP, online))) {
        stages.engineRetried = await step.do(
          "start-engine",
          { retries: { limit: 2, delay: "5 seconds", backoff: "constant" }, timeout: "2 minutes" },
          async () => {
            try {
              await provider.exec(p.sandboxId, { command: START_ENGINE_COMMAND, timeoutSeconds: 60 });
            } catch (e) {
              console.warn("cloud wake: starting the engine failed", String(e));
            }
            return Date.now();
          }
        );
      }
      const onlineMs = 90_000;
      let up = await awaitSignal(step, "online", "", online, Math.min(slowMs, onlineMs));
      if (!up) {
        const reason = `machine up, engine not heard from after ${Math.round(Math.min(slowMs, onlineMs) / 1000)} s`;
        if (stages.slow === undefined) {
          stages.slow = await step.do("say-slow-engine", DO_STEP, () => account.wfSlowWake(p.chatId, p.generation, reason));
          stages.slowReason = reason;
        }
        up = await awaitSignal(step, "online", "-slow", online, Math.max(onlineMs - slowMs, 30_000));
      }
      if (!up) {
        await step.do(
          "restart-engine",
          { retries: { limit: 2, delay: "10 seconds", backoff: "constant" }, timeout: "2 minutes" },
          async () => {
            const result = await providerCall("restart the Cloud engine", () =>
              provider.exec(p.sandboxId, { command: RESTART_ENGINE_COMMAND, timeoutSeconds: 60 })
            );
            return { exitCode: result.exitCode };
          }
        );
        up = await awaitSignal(step, "online", "-2", online, "5 minutes");
      }
      if (!up) {
        throw new NonRetryableError("The Cloud engine didn't come back after waking (no contact within 7 minutes).");
      }
      await step.do("mark-ready", DO_STEP, () => account.wfReady(p.chatId, p.generation, stages));
    } catch (e) {
      const refused = await step.do("read-refusal", PROVIDER_STEP, async (): Promise<SandboxFailure | null> => {
        try {
          return (await requireProvider(this.env, p.provider).get(p.sandboxId)).failure ?? null;
        } catch {
          return null;
        }
      });
      if (refused) {
        await step.do("mark-refused", DO_STEP, () => account.wfWakeRefused(p.chatId, p.generation, refused));
        return;
      }
      await step.do("stop-after-failure", PROVIDER_STEP, async () => {
        try {
          await requireProvider(this.env, p.provider).stop(p.sandboxId);
        } catch (stop) {
          console.warn("cloud wake: stopping after a failed wake failed", String(stop));
        }
        return true;
      });
      await step.do("mark-error", DO_STEP, () => account.wfFailed(p.chatId, p.generation, failureMessage(e)));
    }
  }
}

export class SleepWorkflow extends WorkflowEntrypoint<Env, LifecycleParams> {
  async run(event: WorkflowEvent<LifecycleParams>, step: WorkflowStep): Promise<void> {
    const p = event.payload;
    const account = accountStub(this.env, p);
    try {
      const provider = requireProvider(this.env, p.provider);
      const before = await step.do("state-before", PROVIDER_STEP, async (): Promise<SandboxState | null> => {
        try {
          return (await provider.get(p.sandboxId)).state;
        } catch {
          return null;
        }
      });
      if (before === "stopped" || before === "stopping") {
        if ((await stopSandbox(step, provider, p.sandboxId, "put Cloud to sleep")) === "error") {
          throw new NonRetryableError("The Cloud sandbox is in an error state.");
        }
        await step.do("mark-sleeping", DO_STEP, () => account.wfStopped(p.chatId, p.generation));
        return;
      }
      const quiesce = await step.do(
        "quiesce-engine",
        { retries: { limit: 1, delay: "5 seconds", backoff: "constant" }, timeout: "2 minutes" },
        async () => {
          try {
            const result = await provider.exec(p.sandboxId, { command: QUIESCE_ENGINE_COMMAND, timeoutSeconds: 60 });
            return { exitCode: result.exitCode, output: tail(result.stderr || result.stdout) };
          } catch (e) {
            return { exitCode: null, output: failureMessage(e) };
          }
        }
      );
      if (quiesce.exitCode === QUIESCE_BUSY_EXIT && !p.force) {
        await step.do("decline-sleep", DO_STEP, () => account.wfSleepDeclined(p.chatId, p.generation, quiesce.output));
        return;
      }
      if (quiesce.exitCode !== 0) {
        console.warn("cloud sleep: the engine didn't quiesce; stopping it anyway", quiesce.exitCode, quiesce.output);
      }
      await step.do("stop-engine", { retries: { limit: 1, delay: "5 seconds", backoff: "constant" }, timeout: "2 minutes" }, async () => {
        try {
          const result = await provider.exec(p.sandboxId, { command: STOP_ENGINE_COMMAND, timeoutSeconds: 60 });
          return { exitCode: result.exitCode };
        } catch (e) {
          console.warn("cloud sleep: stopping the engine failed; stopping the sandbox anyway", failureMessage(e));
          return { exitCode: null };
        }
      });
      if ((await stopSandbox(step, provider, p.sandboxId, "put Cloud to sleep")) === "error") {
        throw new NonRetryableError("The Cloud sandbox is in an error state.");
      }
      await step.do("mark-sleeping", DO_STEP, () => account.wfStopped(p.chatId, p.generation));
    } catch (e) {
      await step.do("mark-error", DO_STEP, () => account.wfFailed(p.chatId, p.generation, failureMessage(e)));
    }
  }
}

export class DeleteWorkflow extends WorkflowEntrypoint<Env, LifecycleParams> {
  async run(event: WorkflowEvent<LifecycleParams>, step: WorkflowStep): Promise<void> {
    const p = event.payload;
    const account = accountStub(this.env, p);
    const ref = { provider: p.provider, sandboxId: p.sandboxId };
    try {
      const provider = requireProvider(this.env, p.provider);
      if ((await readState(step, provider, p.sandboxId, "initial-state")) === "deleted") {
        await step.do("final-usage-gone", DO_STEP, () => account.wfCaptureFinalUsage(p.chatId, p.generation, ref, true));
        await step.do("mark-deleted", DO_STEP, () => account.wfDeleted(p.chatId, p.generation, ref));
        return;
      }
      await stopSandbox(step, provider, p.sandboxId, "stop Cloud before deleting it");
      for (let attempt = 1; attempt <= 6; attempt++) {
        const outcome = await step.do(`final-usage-${attempt}`, { ...DO_STEP, timeout: "2 minutes" }, () =>
          account.wfCaptureFinalUsage(p.chatId, p.generation, ref, attempt === 6)
        );
        if (outcome === "stale") return;
        if (outcome === "final" || attempt === 6) break;
        await step.sleep(`final-usage-wait-${attempt}`, "10 seconds");
      }
      const deleted = await step.do("delete-sandbox", PROVIDER_STEP, async () => {
        try {
          return await provider.delete(p.sandboxId);
        } catch (e) {
          if (e instanceof SandboxError && e.kind === "notFound") return {};
          const failure = classifyFailure(e, "delete the Cloud sandbox");
          throw failure.retryable ? new Error(failure.message) : new NonRetryableError(failure.message);
        }
      });
      await step.do("mark-deleted", DO_STEP, () => account.wfDeleted(p.chatId, p.generation, ref, deleted.operationId));
    } catch (e) {
      await step.do("mark-error", DO_STEP, () => account.wfDeleteFailed(p.chatId, p.generation, failureMessage(e)));
    }
  }
}
