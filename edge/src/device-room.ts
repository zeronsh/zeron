import { ensureNudges, enqueueNudge, pendingNudges, pendingTailNudges, acknowledgeNudge, NUDGE_PAGE, type PendingNudge } from "./device-nudges";
import { BytesReader, BytesWriter } from "loro-protocol";
import { createBlobStore, getJsonBlob, putJsonBlob, type BlobStore } from "./blobs";
import { AUTH_USER_HEADER, CALLER_DEVICE_HEADER, type Env } from "./env";
import { isPurged, PURGE_PATH, PURGED_CLOSE_CODE, purgedResponse, wipeRoom } from "./room-purge";
import { RUNNER_DROP_PATH, admittedRunner, applyDrop, parseDrop, revoked, runnerDroppedKey, type RunnerDrop } from "./runner-revocation";

export interface DeviceFrameHeader {
  s: string;
  k: string;
  to?: string;
  from?: string;
  fromDevice?: string;
}

export const encodeDeviceFrame = (header: DeviceFrameHeader, payload: Uint8Array): Uint8Array => {
  const writer = new BytesWriter();
  writer.pushVarString(JSON.stringify(header));
  writer.pushBytes(payload);
  return writer.finalize();
};

export const decodeDeviceFrame = (
  bytes: Uint8Array
): { header: DeviceFrameHeader; payload: Uint8Array } => {
  const reader = new BytesReader(bytes);
  const header = JSON.parse(reader.readVarString()) as DeviceFrameHeader;
  const payload = reader.readBytes(reader.remaining);
  return { header, payload };
};

interface SocketState {
  userId: string;
  role: "host" | "client";
  connId: string;
  socketId?: string;
  callerDevice?: string;
  runner?: RunnerDrop;
  joinedAt?: number;
  nudgeAck?: boolean;
}

const socketKey = (state: SocketState): string => state.socketId ?? state.connId;

const HOST_TAG = "host";
const clientTag = (connId: string) => `client:${connId}`;

const HOST_LIVENESS_MS = 75_000;

const RELAY_KIND = " relay";

export const NUDGE_KIND = "nudge";
const NUDGE_ACK_KIND = "nudgeAck";
const NUDGE_RETRY_MS = 5000;
export const FRESH_NUDGE_RESERVE = 8;
export const MAX_FAST_NUDGE_RETRIES = 6;
export const NUDGE_SLOW_BACKOFF_BASE_MS = 30_000;
export const NUDGE_MAX_BACKOFF_MS = 15 * 60_000;
const MAX_STORED_NUDGE_RETRIES = 12;
const NUDGE_RETRIES_META_KEY = "nudge_retries";
const CHAT_ID_RE = /^[A-Za-z0-9_-]{1,64}$/;

/** Retry interval for unacknowledged nudges: 5s for the first
 * `MAX_FAST_NUDGE_RETRIES` attempts, then exponential backoff starting at 30s
 * and capped at 15 minutes so a stalled host never sustains a hot 5s loop while
 * durable wakes can still recover automatically once host admission recovers. */
export const nudgeRetryDelayMs = (retries: number): number => {
  if (retries < MAX_FAST_NUDGE_RETRIES) return NUDGE_RETRY_MS;
  const step = Math.min(retries - MAX_FAST_NUDGE_RETRIES, 6);
  return Math.min(NUDGE_SLOW_BACKOFF_BASE_MS * 2 ** step, NUDGE_MAX_BACKOFF_MS);
};

export class DeviceRoom implements DurableObject {
  private readonly ctx: DurableObjectState;
  private readonly blobs: BlobStore;
  private readonly nudgeInflight = new Map<string, Map<string, string>>();
  private readonly hostLastSeenAt = new Map<string, number>();
  private currentHostSocketId?: string;
  private owner?: string | null;
  private purged?: boolean;
  private purgeFlight?: Promise<void>;
  private alarmAt?: number | null;
  private alarmEpoch = 0;
  private alarmChain?: Promise<void>;
  private nudgeRetries?: number;
  private retryTailOffset = 0;

  constructor(ctx: DurableObjectState, env: Env) {
    this.ctx = ctx;
    void env;
    ctx.storage.sql.exec(
      "CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL)"
    );
    ensureNudges(ctx.storage.sql);
    this.blobs = createBlobStore(ctx.storage.sql);
    ctx.setWebSocketAutoResponse(new WebSocketRequestResponsePair("ping", "pong"));
  }

  private getMeta(key: string): string | undefined {
    const rows = [...this.ctx.storage.sql.exec("SELECT value FROM meta WHERE key = ?", key)];
    return rows[0]?.value as string | undefined;
  }

  private setMeta(key: string, value: string): void {
    this.ctx.storage.sql.exec(
      "INSERT INTO meta (key, value) VALUES (?, ?) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
      key,
      value
    );
  }

  private checkPurged(): boolean {
    if (this.purged === undefined) {
      this.purged = isPurged(this.ctx.storage.sql);
    }
    return this.purged;
  }

  private getOwner(): string | undefined {
    if (this.owner === undefined) {
      this.owner = this.getMeta("owner") ?? null;
    }
    return this.owner ?? undefined;
  }

  private setOwner(userId: string): void {
    this.setMeta("owner", userId);
    this.owner = userId;
  }

  private enqueueAlarmOp(target: number | null, propagateError = false): Promise<void> {
    if (this.purged || this.purgeFlight) return Promise.resolve();
    const epoch = ++this.alarmEpoch;
    this.alarmAt = target;
    let opErr: unknown;
    const run = async (): Promise<void> => {
      if (this.alarmEpoch !== epoch || this.purged || this.purgeFlight) return;
      try {
        if (target === null) await this.ctx.storage.deleteAlarm();
        else await this.ctx.storage.setAlarm(target);
      } catch (err) {
        if (this.alarmEpoch === epoch) this.alarmAt = undefined;
        if (propagateError) {
          opErr = err;
        } else {
          console.warn("device-room: alarm storage op failed", target === null ? "delete" : "set", String(err));
        }
      }
    };
    const prev = this.alarmChain;
    const chain = (prev ? prev.then(run, run) : run()).finally(() => {
      if (this.alarmChain === chain) this.alarmChain = undefined;
    });
    this.alarmChain = chain;
    if (!propagateError) {
      this.ctx.waitUntil(chain);
      return chain;
    }
    return chain.then(() => {
      if (opErr !== undefined) throw opErr;
    });
  }

  private getNudgeRetries(): number {
    if (this.nudgeRetries === undefined) {
      const raw = this.getMeta(NUDGE_RETRIES_META_KEY);
      const parsed = raw ? Number.parseInt(raw, 10) : 0;
      this.nudgeRetries = Number.isFinite(parsed) && parsed > 0 ? parsed : 0;
    }
    return this.nudgeRetries;
  }

  private setNudgeRetries(count: number): void {
    const normalized = Math.min(MAX_STORED_NUDGE_RETRIES, Math.max(0, Math.floor(count)));
    if (this.nudgeRetries === normalized) return;
    if (normalized === 0) {
      this.ctx.storage.sql.exec("DELETE FROM meta WHERE key = ?", NUDGE_RETRIES_META_KEY);
    } else {
      this.setMeta(NUDGE_RETRIES_META_KEY, String(normalized));
    }
    this.nudgeRetries = normalized;
  }

  private resetNudgeRetries(): void {
    this.retryTailOffset = 0;
    if (this.getNudgeRetries() > 0) {
      this.setNudgeRetries(0);
    }
  }

  private ensureNudgeAlarm(respectRetryBudget = true, propagateError = false): Promise<void> {
    const delayMs = respectRetryBudget ? nudgeRetryDelayMs(this.getNudgeRetries()) : NUDGE_RETRY_MS;
    const target = Date.now() + delayMs;
    if (this.alarmAt !== undefined && this.alarmAt !== null && this.alarmAt <= target) {
      return Promise.resolve();
    }
    return this.enqueueAlarmOp(target, propagateError);
  }

  private clearNudgeAlarm(propagateError = false): Promise<void> {
    if (this.alarmAt === null) return Promise.resolve();
    return this.enqueueAlarmOp(null, propagateError);
  }

  private openCurrentHost(exclude?: WebSocket): WebSocket | undefined {
    let latest: WebSocket | undefined;
    let latestJoinedAt = -1;
    for (const host of this.ctx.getWebSockets(HOST_TAG)) {
      if (host === exclude || host.readyState !== WebSocket.OPEN) continue;
      const state = host.deserializeAttachment() as SocketState | null;
      if (this.currentHostSocketId !== undefined) {
        if (state && socketKey(state) === this.currentHostSocketId) return host;
        continue;
      }
      const joinedAt = state?.joinedAt ?? 0;
      if (latest === undefined || joinedAt >= latestJoinedAt) {
        latest = host;
        latestJoinedAt = joinedAt;
      }
    }
    return latest;
  }

  private hasOpenHost(exclude?: WebSocket): boolean {
    return this.openCurrentHost(exclude) !== undefined;
  }

  private liveHost(exclude?: WebSocket): WebSocket | undefined {
    const hosts: Array<{ ws: WebSocket; lastSeenAt: number }> = [];
    for (const ws of this.ctx.getWebSockets(HOST_TAG)) {
      if (ws === exclude || ws.readyState !== WebSocket.OPEN) continue;
      const state = ws.deserializeAttachment() as SocketState | null;
      if (this.currentHostSocketId !== undefined && (!state || socketKey(state) !== this.currentHostSocketId)) {
        continue;
      }
      hosts.push({
        ws,
        lastSeenAt: Math.max(
          this.ctx.getWebSocketAutoResponseTimestamp(ws)?.getTime() ?? 0,
          state?.joinedAt ?? 0,
          state ? (this.hostLastSeenAt.get(socketKey(state)) ?? 0) : 0
        )
      });
    }
    return pickLiveHost(hosts, Date.now(), exclude);
  }

  /** Identify the non-superseded open host socket independently of heartbeat age. */
  private isCurrentHost(ws: WebSocket, state: SocketState): boolean {
    if (this.currentHostSocketId !== undefined) {
      return socketKey(state) === this.currentHostSocketId;
    }
    let latest: WebSocket | undefined;
    let latestJoinedAt = -1;
    for (const host of this.ctx.getWebSockets(HOST_TAG)) {
      if (host.readyState !== WebSocket.OPEN) continue;
      const joinedAt = (host.deserializeAttachment() as SocketState | null)?.joinedAt ?? 0;
      if (latest === undefined || joinedAt >= latestJoinedAt) {
        latest = host;
        latestJoinedAt = joinedAt;
      }
    }
    return latest === ws;
  }

  async fetch(request: Request): Promise<Response> {
    const url = new URL(request.url);
    const userId = request.headers.get(AUTH_USER_HEADER);
    if (!userId) return new Response("unauthenticated", { status: 401 });
    if (this.checkPurged()) {
      return url.pathname === PURGE_PATH && request.method === "POST" ? json({ ok: true }) : purgedResponse();
    }

    if (url.pathname === PURGE_PATH && request.method === "POST") {
      const owner = this.getOwner();
      if (owner && owner !== userId) return new Response("forbidden", { status: 403 });
      if (!this.purgeFlight) {
        this.alarmEpoch += 1;
        this.alarmAt = null;
        this.purgeFlight = (async () => {
          try {
            while (this.alarmChain) await this.alarmChain;
            await wipeRoom(this.ctx);
            this.nudgeInflight.clear();
            this.hostLastSeenAt.clear();
            this.currentHostSocketId = undefined;
            this.nudgeRetries = 0;
            this.retryTailOffset = 0;
            this.purged = true;
            this.owner = null;
          } catch (err) {
            this.purged = undefined;
            this.owner = undefined;
            this.alarmAt = undefined;
            this.nudgeRetries = undefined;
            throw err;
          } finally {
            this.purgeFlight = undefined;
          }
        })();
      }
      await this.purgeFlight;
      return json({ ok: true });
    }

    if (this.purgeFlight) return purgedResponse();
    const owner = this.getOwner();

    if (url.pathname === "/ws") {
      const role = url.searchParams.get("role") === "host" ? "host" : "client";
      if (role === "host") {
        if (!owner) this.setOwner(userId);
        else if (owner !== userId) return new Response("forbidden", { status: 403 });
      } else {
        if (!owner || owner !== userId) return new Response("forbidden", { status: 403 });
      }
      const runner = role === "client" ? admittedRunner(request) : undefined;
      if (runner && revoked(runner, this.getMeta(runnerDroppedKey(runner.device)))) {
        return new Response("forbidden", { status: 403 });
      }
      const connId = url.searchParams.get("connId") ?? crypto.randomUUID();
      const pair = new WebSocketPair();
      let replacedHost = false;
      if (role === "host") {
        this.nudgeInflight.clear();
        this.hostLastSeenAt.clear();
        for (const stale of this.ctx.getWebSockets(HOST_TAG)) {
          replacedHost = true;
          try {
            stale.close(4409, "superseded by new host connection");
          } catch {
          }
        }
        this.ctx.acceptWebSocket(pair[1], [HOST_TAG]);
      } else {
        this.ctx.acceptWebSocket(pair[1], [clientTag(connId)]);
      }
      const callerDevice = role === "client" ? request.headers.get(CALLER_DEVICE_HEADER) ?? undefined : undefined;
      const socketId = crypto.randomUUID();
      const state: SocketState = {
        userId,
        role,
        connId,
        socketId,
        ...(callerDevice ? { callerDevice } : {}),
        ...(runner ? { runner } : {}),
        joinedAt: Date.now(),
        nudgeAck: role === "host" && url.searchParams.get("nudgeAck") === "1"
      };
      pair[1].serializeAttachment(state);
      if (role === "host") {
        this.currentHostSocketId = socketId;
        this.resetNudgeRetries();
        this.replayNudges(pair[1], state, replacedHost ? "always-clear" : "reconcile-if-pending");
      }
      const headers = callerDevice ? { [CALLER_DEVICE_HEADER]: callerDevice } : undefined;
      return new Response(null, { status: 101, webSocket: pair[0], headers });
    }

    if (url.pathname === RUNNER_DROP_PATH && request.method === "POST") {
      if (owner && owner !== userId) return new Response("forbidden", { status: 403 });
      const drop = parseDrop(await request.json().catch(() => null));
      if (this.purgeFlight || this.checkPurged()) return purgedResponse();
      if (!drop) return json({ error: "bad_request" }, 400);
      const closed = applyDrop(
        drop,
        { get: (key) => this.getMeta(key), set: (key, value) => this.setMeta(key, value) },
        this.ctx.getWebSockets(),
        (socket) => (socket.deserializeAttachment() as SocketState | null)?.runner
      );
      return json({ closed });
    }

    const sidecar = url.pathname.match(/^\/sidecar\/([a-z0-9-]{1,64})$/);
    if (sidecar) {
      const name = sidecar[1]!;
      if (!owner || owner !== userId) return json({ error: "forbidden" }, owner ? 403 : 404);
      if (request.method === "GET") {
        const value = getJsonBlob<unknown>(this.blobs, `sidecar:${name}`);
        return value === undefined ? json({ error: "not_found" }, 404) : json(value);
      }
      if (request.method === "POST") {
        const payload = await request.json();
        if (this.purgeFlight || this.checkPurged()) return purgedResponse();
        putJsonBlob(this.blobs, `sidecar:${name}`, payload);
        return json({ ok: true });
      }
    }

    if (url.pathname === "/status" && request.method === "GET") {
      if (!owner || owner !== userId) return json({ error: "forbidden" }, owner ? 403 : 404);
      return json({
        hostConnected: this.liveHost() !== undefined,
        hostSockets: this.ctx.getWebSockets(HOST_TAG).length
      });
    }

    if (url.pathname === "/claim" && request.method === "POST") {
      if (!owner) this.setOwner(userId);
      else if (owner !== userId) return json({ error: "forbidden" }, 403);
      return json({ ok: true });
    }

    if (url.pathname === "/nudge" && request.method === "POST") {
      if (!owner || owner !== userId) return json({ error: "forbidden" }, owner ? 403 : 404);
      const body = (await request.json().catch(() => null)) as { chatId?: string } | null;
      if (this.purgeFlight || this.checkPurged()) return purgedResponse();
      const chatId = body?.chatId;
      if (!chatId || !CHAT_ID_RE.test(chatId)) return json({ error: "bad_chat_id" }, 400);
      const token = crypto.randomUUID();
      const queued = enqueueNudge(this.ctx.storage.sql, chatId, token);
      const host = this.liveHost();
      let delivered = false;
      if (host) {
        const state = host.deserializeAttachment() as SocketState;
        void this.replayNudges(host, state, "reconcile-if-pending");
        if (!state.nudgeAck) {
          delivered = true;
        } else if (queued) {
          const key = socketKey(state);
          const inflight = this.nudgeInflight.get(key) ?? new Map<string, string>();
          if (inflight.get(chatId) === token) {
            delivered = true;
          } else if (inflight.has(chatId) || inflight.size < NUDGE_PAGE + FRESH_NUDGE_RESERVE) {
            // Bounded fresh-wake reserve (at most 1 outstanding slot per chat) so
            // newly queued chats reach a recovered host immediately even when the
            // 64-slot page is filled by stalled earlier receipts in slow backoff,
            // without resetting their retry deadline.
            this.deliver(
              host,
              { s: chatId, k: NUDGE_KIND },
              new TextEncoder().encode(JSON.stringify({ chatId, token }))
            );
            inflight.set(chatId, token);
            this.nudgeInflight.set(key, inflight);
            void this.ensureNudgeAlarm(true);
            delivered = true;
          }
        }
      } else {
        // If the current host socket is still OPEN with a stale heartbeat, arm a
        // bounded recovery alarm so the wake is not stranded once pings resume.
        if (this.openCurrentHost()) {
          void this.ensureNudgeAlarm(true);
        }
      }
      if (!queued) return json({ error: "nudge_queue_full", retryable: true }, 503);
      return json({ delivered, queued: true });
    }

    return new Response("not found", { status: 404 });
  }

  private selectAlarmRetryRows(rows: readonly PendingNudge[]): PendingNudge[] {
    if (rows.length <= NUDGE_PAGE) {
      this.retryTailOffset = 0;
      return [...rows];
    }
    const headLimit = NUDGE_PAGE - FRESH_NUDGE_RESERVE;
    const head = rows.slice(0, headLimit);
    const seen = new Set(head.map((r) => r.chat_id));
    const sqlHeadCount = head.filter((r) => r.chat_id !== "*").length;
    const tail: PendingNudge[] = [];
    const page = pendingTailNudges(this.ctx.storage.sql, sqlHeadCount + this.retryTailOffset, FRESH_NUDGE_RESERVE);
    for (const row of page) {
      if (!seen.has(row.chat_id)) {
        seen.add(row.chat_id);
        tail.push(row);
      }
    }
    if (page.length < FRESH_NUDGE_RESERVE) {
      this.retryTailOffset = 0;
      const remaining = FRESH_NUDGE_RESERVE - tail.length;
      if (remaining > 0) {
        for (const row of pendingTailNudges(this.ctx.storage.sql, sqlHeadCount, remaining)) {
          if (!seen.has(row.chat_id)) {
            seen.add(row.chat_id);
            tail.push(row);
          }
        }
      }
    } else {
      this.retryTailOffset += FRESH_NUDGE_RESERVE;
    }
    return [...head, ...tail];
  }

  private replayNudges(
    host: WebSocket,
    preloadedState?: SocketState,
    alarmPolicy: "known" | "reconcile-if-pending" | "always-clear" = "known",
    isAlarmRetry = false,
    propagateAlarmError = false
  ): Promise<void> {
    const state = preloadedState ?? (host.deserializeAttachment() as SocketState);
    const key = socketKey(state);
    const inflight = this.nudgeInflight.get(key) ?? new Map<string, string>();
    const pending = pendingNudges(this.ctx.storage.sql);
    const rows = isAlarmRetry && state.nudgeAck ? this.selectAlarmRetryRows(pending) : pending;
    let sawPending = pending.length > 0;
    let sent = 0;
    let moreLegacyPending = false;
    for (const row of rows) {
      sawPending = true;
      const prevToken = inflight.get(row.chat_id);
      if (state.nudgeAck && prevToken === row.token) continue;
      if (row.chat_id === "*" && !state.nudgeAck) continue;
      if (state.nudgeAck ? prevToken === undefined && inflight.size >= NUDGE_PAGE : sent >= NUDGE_PAGE) {
        if (!state.nudgeAck) moreLegacyPending = true;
        break;
      }
      this.deliver(
        host,
        { s: row.chat_id, k: NUDGE_KIND },
        new TextEncoder().encode(JSON.stringify({ chatId: row.chat_id, token: row.token }))
      );
      if (state.nudgeAck) {
        inflight.set(row.chat_id, row.token);
      } else {
        acknowledgeNudge(this.ctx.storage.sql, row.chat_id, row.token);
      }
      sent++;
    }
    if (!state.nudgeAck && sent > 0) {
      this.resetNudgeRetries();
    }
    if (state.nudgeAck && inflight.size > 0) {
      this.nudgeInflight.set(key, inflight);
    } else {
      this.nudgeInflight.delete(key);
    }
    const needAlarm = state.nudgeAck ? inflight.size > 0 : moreLegacyPending;
    if (needAlarm) {
      if (isAlarmRetry && state.nudgeAck) {
        this.setNudgeRetries(this.getNudgeRetries() + 1);
      }
      return this.ensureNudgeAlarm(Boolean(state.nudgeAck), propagateAlarmError);
    }
    if (
      alarmPolicy === "always-clear" ||
      (alarmPolicy === "reconcile-if-pending" && sawPending) ||
      (this.alarmAt !== undefined && this.alarmAt !== null)
    ) {
      return this.clearNudgeAlarm(propagateAlarmError);
    }
    return Promise.resolve();
  }

  async alarm(): Promise<void> {
    if (this.purgeFlight || this.checkPurged()) return;
    this.alarmEpoch += 1;
    this.alarmAt = null;
    this.nudgeInflight.clear();
    const host = this.liveHost();
    if (!host) {
      // If the current host socket is still OPEN (e.g., temporary heartbeat lapse)
      // and deliverable nudges remain, rearm at the bounded backoff interval
      // (regardless of ACK capability) so stale hosts never spin every 5s while
      // backlog still recovers once pings resume.
      const openHost = this.openCurrentHost();
      if (openHost) {
        const state = openHost.deserializeAttachment() as SocketState;
        const hasDeliverable = pendingNudges(this.ctx.storage.sql).some(
          (row) => state.nudgeAck || row.chat_id !== "*"
        );
        if (hasDeliverable) {
          this.setNudgeRetries(this.getNudgeRetries() + 1);
          await this.ensureNudgeAlarm(true, true);
        }
      }
      return;
    }
    const state = host.deserializeAttachment() as SocketState;
    await this.replayNudges(host, state, "known", Boolean(state.nudgeAck), true);
  }

  webSocketMessage(ws: WebSocket, message: ArrayBuffer | string): void {
    if (this.purgeFlight || this.checkPurged()) {
      ws.close(PURGED_CLOSE_CODE, "account deleted");
      return;
    }
    if (typeof message === "string") return;
    const state = ws.deserializeAttachment() as SocketState;
    let frame: { header: DeviceFrameHeader; payload: Uint8Array };
    try {
      frame = decodeDeviceFrame(new Uint8Array(message));
    } catch {
      ws.close(1002, "Frame error");
      return;
    }
    if (state.role === "client") {
      const host = this.liveHost();
      if (!host) {
        this.deliver(ws, { s: frame.header.s, k: RELAY_KIND }, encodeRelayError("host_offline"));
        return;
      }
      this.deliver(
        host,
        { s: frame.header.s, k: frame.header.k, from: state.connId, ...(state.callerDevice ? { fromDevice: state.callerDevice } : {}) },
        frame.payload
      );
      return;
    }
    const currentHost = this.isCurrentHost(ws, state);
    if (currentHost) {
      this.hostLastSeenAt.set(socketKey(state), Date.now());
    }
    if (frame.header.k === NUDGE_ACK_KIND && state.nudgeAck) {
      try {
        const ack = JSON.parse(new TextDecoder().decode(frame.payload)) as { chatId?: string; token?: string };
        if (typeof ack.chatId === "string" && typeof ack.token === "string") {
          const retired = acknowledgeNudge(this.ctx.storage.sql, ack.chatId, ack.token);
          const inflight = this.nudgeInflight.get(socketKey(state));
          let freedInflight = false;
          if (inflight?.get(ack.chatId) === ack.token) {
            inflight.delete(ack.chatId);
            freedInflight = true;
          }
          if (retired) {
            this.resetNudgeRetries();
          }
          if (currentHost && (retired || freedInflight)) {
            void this.replayNudges(ws, state, "always-clear");
          }
        }
      } catch { }
      return;
    }
    const to = frame.header.to;
    if (!to) return;
    const target = this.ctx.getWebSockets(clientTag(to))[0];
    if (!target) {
      this.deliver(ws, { s: frame.header.s, k: RELAY_KIND, to }, encodeRelayError("client_gone"));
      return;
    }
    this.deliver(target, { s: frame.header.s, k: frame.header.k }, frame.payload);
  }

  webSocketClose(ws: WebSocket): void {
    const state = ws.deserializeAttachment() as SocketState | null;
    if (!state) return;
    if (state.role === "host") {
      const key = socketKey(state);
      this.nudgeInflight.delete(key);
      this.hostLastSeenAt.delete(key);
    }
    if (this.purgeFlight || this.checkPurged()) return;
    if (state.role === "client") {
      const host = this.liveHost();
      if (host) {
        this.deliver(host, { s: "", k: RELAY_KIND, from: state.connId }, encodeRelayError("client_closed"));
      }
      return;
    }
    if (this.currentHostSocketId !== undefined && socketKey(state) !== this.currentHostSocketId) {
      return;
    }
    if (this.hasOpenHost(ws)) return;
    this.clearNudgeAlarm();
    for (const client of this.ctx.getWebSockets()) {
      const cs = client.deserializeAttachment() as SocketState | null;
      if (cs?.role !== "client") continue;
      this.deliver(client, { s: "", k: RELAY_KIND }, encodeRelayError("host_closed"));
    }
  }

  webSocketError(ws: WebSocket): void {
    this.webSocketClose(ws);
  }

  private deliver(ws: WebSocket, header: DeviceFrameHeader, payload: Uint8Array): void {
    try {
      ws.send(encodeDeviceFrame(header, payload));
    } catch {
    }
  }
}

export const pickLiveHost = <T>(
  hosts: ReadonlyArray<{ ws: T; lastSeenAt: number }>,
  now: number,
  exclude?: T
): T | undefined => {
  let best: { ws: T; lastSeenAt: number } | undefined;
  for (const host of hosts) {
    if (host.ws === exclude) continue;
    if (!best || host.lastSeenAt > best.lastSeenAt) best = host;
  }
  return best && now - best.lastSeenAt <= HOST_LIVENESS_MS ? best.ws : undefined;
};

const encodeRelayError = (code: string): Uint8Array =>
  new TextEncoder().encode(JSON.stringify({ error: code }));

const json = (value: unknown, status = 200): Response =>
  new Response(JSON.stringify(value), {
    status,
    headers: { "content-type": "application/json" }
  });
