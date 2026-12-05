export type SandboxMachine = "small" | "default" | "large" | "xlarge";

export type SandboxState = "provisioning" | "ready" | "stopping" | "stopped" | "error" | "deleted";

export interface SandboxCapabilities {
  readonly ttlRequired: boolean;
  readonly maxTtlSeconds: number | null;
  readonly stoppedRetentionMs?: number;
  readonly diskOverheadGiB?: number;
}

export type SandboxFailure =
  | { readonly kind: "disk_too_small"; readonly neededGiB?: number }
  | { readonly kind: "data_expired" };

export interface CreateSandbox {
  readonly idempotencyKey: string;
  readonly env: Record<string, string>;
  readonly machine: SandboxMachine;
  readonly ttlSeconds: number | null;
  readonly from?: string;
}

export interface SandboxInfo {
  readonly state: SandboxState;
  readonly error?: string;
  readonly failure?: SandboxFailure;
  readonly stoppedAt?: number;
  readonly hydrated?: boolean;
}

export interface ExecResult {
  readonly exitCode: number | null;
  readonly stdout: string;
  readonly stderr: string;
  readonly timedOut?: boolean;
}

export interface SandboxUsage {
  readonly seconds: number;
  readonly dollars: number;
  readonly machine: string;
  readonly running: boolean;
}

export interface ListedSandbox {
  readonly sandboxId: string;
  readonly state: SandboxState;
  readonly createdAt?: number;
}

export type SandboxAction =
  | "create"
  | "read"
  | "update"
  | "stop"
  | "resume"
  | "delete"
  | "exec"
  | "usage"
  | "list";

export interface SandboxProvider {
  readonly name: string;
  readonly capabilities: SandboxCapabilities;
  create(request: CreateSandbox): Promise<{ readonly sandboxId: string; readonly createdAt?: number }>;
  get(sandboxId: string): Promise<SandboxInfo>;
  stop(sandboxId: string): Promise<void>;
  resume(
    sandboxId: string,
    options: { readonly ttlSeconds: number | null; readonly machine?: SandboxMachine }
  ): Promise<void>;
  delete(sandboxId: string): Promise<{ readonly operationId?: string }>;
  extendTtl(sandboxId: string, ttlSeconds: number | null): Promise<void>;
  exec(sandboxId: string, options: { readonly command: string; readonly timeoutSeconds: number }): Promise<ExecResult>;
  usage(sandboxId: string, window: { readonly since: number; readonly until: number }): Promise<SandboxUsage>;
  list(): AsyncIterable<ListedSandbox>;
}

export type SandboxErrorKind = "retryable" | "config" | "notFound" | "conflict" | "fatal";

export class SandboxError extends Error {
  constructor(
    readonly kind: SandboxErrorKind,
    message: string,
    readonly providerCode: string,
    readonly provider: string,
    readonly action?: SandboxAction,
    readonly failure?: SandboxFailure
  ) {
    super(message);
    this.name = "SandboxError";
  }
}

const VERBS: Record<SandboxAction, string> = {
  create: "create",
  read: "read",
  update: "update",
  stop: "stop",
  resume: "wake",
  delete: "delete",
  exec: "run commands in",
  usage: "meter",
  list: "list"
};

export const sandboxUserMessage = (error: unknown, doing: string): string => {
  if (!(error instanceof SandboxError)) {
    return `Couldn't ${doing}: ${error instanceof Error ? error.message : String(error)}`;
  }
  switch (error.kind) {
    case "config":
      return error.action
        ? `Cloud isn't configured to ${VERBS[error.action]} sandboxes (${error.message}).`
        : `Cloud is misconfigured (${error.message}).`;
    case "notFound":
      return "The Cloud sandbox no longer exists. Delete Cloud and enable it again.";
    default:
      return `Couldn't ${doing}: ${error.message}`;
  }
};

export const classifyFailure = (
  error: unknown,
  doing: string
): { readonly retryable: boolean; readonly message: string } => ({
  retryable: !(error instanceof SandboxError) || error.kind === "retryable",
  message: sandboxUserMessage(error, doing)
});

export const stopRetryable = (error: unknown): boolean =>
  !(error instanceof SandboxError && (error.kind === "config" || error.kind === "notFound"));

export const effectiveTtl = (capabilities: SandboxCapabilities, configured: number | null): number | null => {
  if (configured === null) return capabilities.ttlRequired ? capabilities.maxTtlSeconds : null;
  return capabilities.maxTtlSeconds === null ? configured : Math.min(configured, capabilities.maxTtlSeconds);
};
