import { ensureNudges, enqueueNudge, pendingNudges, acknowledgeNudge, NUDGE_PAGE } from "./device-nudges";
import { BytesReader, BytesWriter } from "loro-protocol";
import { createBlobStore, getJsonBlob, putJsonBlob, type BlobStore } from "./blobs";
import { AUTH_USER_HEADER, CALLER_DEVICE_HEADER, type Env } from "./env";
import { isPurged, PURGE_PATH, purgedResponse, wipeRoom } from "./room-purge";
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
  callerDevice?: string;
  runner?: RunnerDrop;
  joinedAt?: number;
  nudgeAck?: boolean;
  nudgeInflight?: string[];
}

const HOST_TAG = "host";
const clientTag = (connId: string) => `client:${connId}`;

const HOST_LIVENESS_MS = 75_000;

const RELAY_KIND = " relay";

export const NUDGE_KIND = "nudge";
const NUDGE_ACK_KIND = "nudgeAck";
const CHAT_ID_RE = /^[A-Za-z0-9_-]{1,64}$/;

export class DeviceRoom implements DurableObject {
  private readonly ctx: DurableObjectState;
  private readonly blobs: BlobStore;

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

  private liveHost(exclude?: WebSocket): WebSocket | undefined {
    return pickLiveHost(
      this.ctx.getWebSockets(HOST_TAG).map((ws) => ({
        ws,
        lastSeenAt: Math.max(
          this.ctx.getWebSocketAutoResponseTimestamp(ws)?.getTime() ?? 0,
          (ws.deserializeAttachment() as SocketState | null)?.joinedAt ?? 0
        )
      })),
      Date.now(),
      exclude
    );
  }

  async fetch(request: Request): Promise<Response> {
    const url = new URL(request.url);
    const userId = request.headers.get(AUTH_USER_HEADER);
    if (!userId) return new Response("unauthenticated", { status: 401 });
    if (isPurged(this.ctx.storage.sql)) return url.pathname === PURGE_PATH ? json({ ok: true }) : purgedResponse();
    const owner = this.getMeta("owner");

    if (url.pathname === PURGE_PATH && request.method === "POST") {
      if (owner && owner !== userId) return new Response("forbidden", { status: 403 });
      await wipeRoom(this.ctx);
      return json({ ok: true });
    }

    if (url.pathname === "/ws") {
      const role = url.searchParams.get("role") === "host" ? "host" : "client";
      if (role === "host") {
        if (!owner) this.setMeta("owner", userId);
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
      if (role === "host") {
        for (const stale of this.ctx.getWebSockets(HOST_TAG)) {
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
      const state: SocketState = {
        userId,
        role,
        connId,
        ...(callerDevice ? { callerDevice } : {}),
        ...(runner ? { runner } : {}),
        joinedAt: Date.now(),
        nudgeAck: url.searchParams.get("nudgeAck") === "1",
        nudgeInflight: []
      };
      pair[1].serializeAttachment(state);
      if (role === "host") this.replayNudges(pair[1]);
      const headers = callerDevice ? { [CALLER_DEVICE_HEADER]: callerDevice } : undefined;
      return new Response(null, { status: 101, webSocket: pair[0], headers });
    }

    if (url.pathname === RUNNER_DROP_PATH && request.method === "POST") {
      if (owner && owner !== userId) return new Response("forbidden", { status: 403 });
      const drop = parseDrop(await request.json().catch(() => null));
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
        putJsonBlob(this.blobs, `sidecar:${name}`, await request.json());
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
      if (!owner) this.setMeta("owner", userId);
      else if (owner !== userId) return json({ error: "forbidden" }, 403);
      return json({ ok: true });
    }

    if (url.pathname === "/nudge" && request.method === "POST") {
      if (!owner || owner !== userId) return json({ error: "forbidden" }, owner ? 403 : 404);
      const body = (await request.json().catch(() => null)) as { chatId?: string } | null;
      const chatId = body?.chatId;
      if (!chatId || !CHAT_ID_RE.test(chatId)) return json({ error: "bad_chat_id" }, 400);
      const queued = enqueueNudge(this.ctx.storage.sql, chatId);
      const host = this.liveHost();
      if (host) this.replayNudges(host);
      if (!queued) return json({ error: "nudge_queue_full", retryable: true }, 503);
      return json({ delivered: !!host, queued: true });
    }

    return new Response("not found", { status: 404 });
  }

  private replayNudges(host: WebSocket): void {
    const state = host.deserializeAttachment() as SocketState;
    const inflight = new Set(state.nudgeInflight ?? []);
    let sent = 0;
    for (const row of pendingNudges(this.ctx.storage.sql)) {
      if (state.nudgeAck && inflight.has(row.token)) continue;
      if (state.nudgeAck ? inflight.size >= NUDGE_PAGE : sent >= NUDGE_PAGE) break;
      if (row.chat_id === "*" && !state.nudgeAck) continue;
      this.deliver(host, { s: row.chat_id, k: NUDGE_KIND },
        new TextEncoder().encode(JSON.stringify({ chatId: row.chat_id, token: row.token })));
      if (state.nudgeAck) inflight.add(row.token);
      else acknowledgeNudge(this.ctx.storage.sql, row.chat_id, row.token);
      sent++;
    }
    state.nudgeInflight = [...inflight];
    host.serializeAttachment(state);
    if (sent || inflight.size) this.ctx.waitUntil(this.ctx.storage.setAlarm(Date.now() + 5000));
  }

  async alarm(): Promise<void> {
    if (isPurged(this.ctx.storage.sql)) return;
    const host = this.liveHost();
    if (!host) return;
    const state = host.deserializeAttachment() as SocketState;
    state.nudgeInflight = [];
    host.serializeAttachment(state);
    this.replayNudges(host);
  }

  webSocketMessage(ws: WebSocket, message: ArrayBuffer | string): void {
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
    if (frame.header.k === NUDGE_ACK_KIND && state.nudgeAck) {
      try {
        const ack = JSON.parse(new TextDecoder().decode(frame.payload)) as { chatId?: string; token?: string };
        if (typeof ack.chatId === "string" && typeof ack.token === "string") {
          acknowledgeNudge(this.ctx.storage.sql, ack.chatId, ack.token);
          state.nudgeInflight = (state.nudgeInflight ?? []).filter((t) => t !== ack.token);
          ws.serializeAttachment(state);
          this.replayNudges(ws);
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
    if (state.role === "client") {
      const host = this.liveHost();
      if (host) {
        this.deliver(host, { s: "", k: RELAY_KIND, from: state.connId }, encodeRelayError("client_closed"));
      }
      return;
    }
    if (this.liveHost(ws)) return;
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
