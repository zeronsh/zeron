import { RUNNER_DEVICE_HEADER, RUNNER_EPOCH_HEADER } from "./env";

export const RUNNER_DROP_PATH = "/drop-runner";

export const REACH_REVOKED = 4403;

export interface RunnerDrop {
  readonly device: string;
  readonly epoch: number;
}

const ID_RE = /^[A-Za-z0-9_-]{1,128}$/;

export const runnerDroppedKey = (device: string): string => `runnerDropped:${device}`;

export const admittedRunner = (request: Request): RunnerDrop | undefined => {
  const device = request.headers.get(RUNNER_DEVICE_HEADER);
  const raw = request.headers.get(RUNNER_EPOCH_HEADER);
  if (!device || raw === null || !/^\d{1,15}$/.test(raw)) return undefined;
  return { device, epoch: Number(raw) };
};

export const parseDrop = (body: unknown): RunnerDrop | undefined => {
  const { device, epoch } = (body ?? {}) as Record<string, unknown>;
  if (typeof device !== "string" || !ID_RE.test(device)) return undefined;
  if (typeof epoch !== "number" || !Number.isSafeInteger(epoch) || epoch < 0) return undefined;
  return { device, epoch };
};

export const revoked = (admitted: RunnerDrop, dropped: string | undefined): boolean =>
  dropped !== undefined && admitted.epoch < Number(dropped);

export const applyDrop = (
  drop: RunnerDrop,
  meta: {
    get(key: string): string | undefined;
    set(key: string, value: string): void;
  },
  sockets: Iterable<WebSocket>,
  admissionOf: (socket: WebSocket) => RunnerDrop | undefined
): number => {
  const key = runnerDroppedKey(drop.device);
  const before = meta.get(key);
  if (before === undefined || Number(before) < drop.epoch) meta.set(key, String(drop.epoch));
  let closed = 0;
  for (const socket of sockets) {
    const admitted = admissionOf(socket);
    if (admitted?.device !== drop.device || admitted.epoch >= drop.epoch) continue;
    try {
      socket.close(REACH_REVOKED, "this Cloud chat no longer reaches here");
    } catch {
    }
    closed += 1;
  }
  return closed;
};
