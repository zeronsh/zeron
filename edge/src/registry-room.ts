import { applyOp, validateKindFields, validateShape, type Op, type Row } from "./registry-core";
import {
  NO_SCOPE,
  chatHost,
  isRunnerReach,
  parentOf,
  runnerCanSee,
  runnerOpRefusal,
  type RunnerReach,
  type RunnerScope
} from "./registry-runner";
import { CLOUD_DEVICE_PREFIX } from "./cloud/policy";
import { RUNNER_DROP_PATH, type RunnerDrop } from "./runner-revocation";
import { AUTH_USER_HEADER, RUNNER_ACCOUNT_HEADER, RUNNER_DEVICE_HEADER, apnsConfig, type Env } from "./env";
import { isDeadToken, sendApns, type ApnsEnvironment } from "./apns";
import { WriteMeter } from "./write-meter";
import { isPurged, PURGE_INVENTORY_PATH, PURGE_PATH, purgedResponse, wipeRoom } from "./room-purge";
import {
  apnsPayload,
  chatForNotification,
  notificationFor,
  parsePrefs,
  type Category,
  type PushPrefs
} from "./push-notify";

const RUNNER_FULL_TRIES = 3;
const runnerSentKey = (device: string): string => `runnerSentAll:${device}`;
const runnerReachKey = (device: string): string => `runnerReach:${device}`;
const runnerEpochKey = (device: string): string => `runnerEpoch:${device}`;
const MAX_DROPS_PER_CALL = 200;
const REACH_CHANGED = 1012;

const DAY_MS = 24 * 60 * 60 * 1000;
const TOMBSTONE_RETAIN_MS = 30 * DAY_MS;
const MAX_BATCH_OPS = 500;
const MAX_FRAME_BYTES = 1_000_000;
const BOOKKEEPING_FLUSH_MS = 5 * 60_000;

interface SocketState {
  userId: string;
  device: string;
  ready?: boolean;
  runner?: string;
  runnerAccount?: string;
}

interface RejectedOp {
  kind: string;
  id: string;
  error: string;
}

interface WireOp extends Op {}

interface PushRefusal {
  ok: false;
  code: string;
  message: string;
  batch?: string;
  permanent?: true;
}

const refusedBatch = (refusal: PushRefusal): { batch?: string; permanent?: true } =>
  refusal.permanent ? { batch: refusal.batch, permanent: true } : {};

interface RunnerView {
  reach: RunnerReach;
  scope: RunnerScope;
}

interface PushOutcome {
  ok: number;
  rejected: number;
  lastOkAt: number;
}

interface PushTarget {
  device: string;
  token: string;
  environment: ApnsEnvironment;
  prefs: PushPrefs;
}

interface Notification {
  chatId: string;
  title: string;
  category: Category;
}

interface PushLogEntry {
  at: number;
  chatId: string;
  category: Category;
  device: string;
  result: string;
}

const TOKEN_RE = /^[0-9a-fA-F]{32,512}$/;
const ID_RE = /^[A-Za-z0-9_-]{1,128}$/;
const PUSH_LOG_MAX = 30;

export class RegistryRoom implements DurableObject {
  private readonly ctx: DurableObjectState;
  private readonly env: Env;
  private readonly presence = new Map<string, number>();
  private readonly sql: WriteMeter;
  private readonly unflushedOutcomes = new Map<string, PushOutcome>();
  private flushAt?: number;

  constructor(ctx: DurableObjectState, env: Env) {
    this.ctx = ctx;
    this.env = env;
    this.sql = new WriteMeter(ctx.storage.sql);
    this.sql.exec(
      "CREATE TABLE IF NOT EXISTS rows (kind TEXT NOT NULL, id TEXT NOT NULL, seq INTEGER NOT NULL, deleted INTEGER NOT NULL, del_hlc TEXT, fields TEXT NOT NULL, clocks TEXT NOT NULL, PRIMARY KEY (kind, id))"
    );
    this.sql.exec("CREATE INDEX IF NOT EXISTS rows_seq ON rows (seq)");
    this.sql.exec(
      "CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL)"
    );
    this.sql.exec(
      "CREATE TABLE IF NOT EXISTS push_targets (device TEXT PRIMARY KEY, token TEXT NOT NULL, environment TEXT NOT NULL, prefs TEXT NOT NULL, updated_at INTEGER NOT NULL)"
    );
    this.sql.exec(
      "CREATE TABLE IF NOT EXISTS runner_rooms (device TEXT NOT NULL, room TEXT NOT NULL, PRIMARY KEY (device, room))"
    );
    ctx.setWebSocketAutoResponse(new WebSocketRequestResponsePair("ping", "pong"));
  }

  private getMeta(key: string): string | undefined {
    const rows = [...this.sql.exec("SELECT value FROM meta WHERE key = ?", key)];
    return rows[0]?.value as string | undefined;
  }

  private setMeta(key: string, value: string): void {
    this.sql.exec(
      "INSERT INTO meta (key, value) VALUES (?, ?) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
      key,
      value
    );
  }

  private seq(): number {
    const top = [...this.sql.exec("SELECT MAX(seq) AS top FROM rows")][0]?.top as number | null;
    return Math.max(top ?? 0, this.gcFloor(), Number(this.getMeta("seq") ?? "0"));
  }

  private gcFloor(): number {
    return Number(this.getMeta("gcFloor") ?? "0");
  }

  private loadRow(kind: string, id: string): Row | undefined {
    const rows = [
      ...this.sql.exec(
        "SELECT seq, deleted, del_hlc, fields, clocks FROM rows WHERE kind = ? AND id = ?",
        kind,
        id
      )
    ];
    const raw = rows[0];
    if (!raw) return undefined;
    return {
      kind,
      id,
      seq: raw.seq as number,
      deleted: (raw.deleted as number) === 1,
      ...(raw.del_hlc ? { delHlc: raw.del_hlc as string } : {}),
      fields: JSON.parse(raw.fields as string) as Row["fields"],
      clocks: JSON.parse(raw.clocks as string) as Row["clocks"]
    };
  }

  private saveRow(row: Row): void {
    this.sql.exec(
      "INSERT INTO rows (kind, id, seq, deleted, del_hlc, fields, clocks) VALUES (?, ?, ?, ?, ?, ?, ?) ON CONFLICT(kind, id) DO UPDATE SET seq = excluded.seq, deleted = excluded.deleted, del_hlc = excluded.del_hlc, fields = excluded.fields, clocks = excluded.clocks",
      row.kind,
      row.id,
      row.seq,
      row.deleted ? 1 : 0,
      row.delHlc ?? null,
      JSON.stringify(row.fields),
      JSON.stringify(row.clocks)
    );
  }

  private visible(rows: Row[], runner: string | undefined, view = runner === undefined ? undefined : this.runnerView(runner)): Row[] {
    if (runner === undefined || view === undefined) return rows;
    return rows.filter((row) => runnerCanSee(runner, row, view.reach, view.scope));
  }

  private runnerReach(device: string): RunnerReach {
    return this.getMeta(runnerReachKey(device)) === "isolated" ? "isolated" : "devices";
  }

  private runnerView(device: string): RunnerView {
    const reach = this.runnerReach(device);
    return { reach, scope: reach === "isolated" ? this.runnerScope(device) : NO_SCOPE };
  }

  private runnerEpoch(device: string): number {
    return Number(this.getMeta(runnerEpochKey(device)) ?? "0");
  }

  private runnerBehind(device: string | undefined, cursor: number | null, full: boolean): boolean {
    if (device === undefined) return full;
    const key = runnerSentKey(device);
    const raw = this.getMeta(key);
    if (full) {
      if (raw === undefined) this.setMeta(key, JSON.stringify({ from: -1, sent: 0 }));
      return true;
    }
    if (cursor === null) return true;
    const record = raw === undefined ? undefined : (JSON.parse(raw) as { from: number; sent: number });
    if (record !== undefined && (cursor > record.from || record.sent >= RUNNER_FULL_TRIES)) return false;
    this.setMeta(key, JSON.stringify({ from: record?.from ?? cursor, sent: (record?.sent ?? 0) + 1 }));
    return true;
  }

  private runnerScope(device: string): RunnerScope {
    const spaces = new Set<string>();
    const hosted = new Set<string>();
    const parents: [string, string][] = [];
    for (const raw of this.sql.exec<{ id: string; fields: string }>(
      "SELECT id, fields FROM rows WHERE kind = 'chats' AND deleted = 0"
    )) {
      try {
        const fields = JSON.parse(raw.fields) as Record<string, unknown>;
        if (fields.deviceId === device) {
          hosted.add(raw.id);
          if (typeof fields.spaceId === "string") spaces.add(fields.spaceId);
        }
        if (typeof fields.parentChatId === "string") parents.push([raw.id, fields.parentChatId]);
      } catch {
      }
    }
    const children = new Set(parents.filter(([, parent]) => hosted.has(parent)).map(([id]) => id));
    return { spaces, children };
  }

  private delegatesTo(device: string, target: string): boolean {
    if (!target.startsWith(CLOUD_DEVICE_PREFIX)) return false;
    for (const raw of this.sql.exec<{ fields: string }>(
      "SELECT fields FROM rows WHERE kind = 'chats' AND deleted = 0"
    )) {
      try {
        const fields = JSON.parse(raw.fields) as Record<string, unknown>;
        if (fields.deviceId !== target || typeof fields.parentChatId !== "string") continue;
        if (chatHost(this.loadRow("chats", fields.parentChatId)) === device) return true;
      } catch {
      }
    }
    return false;
  }

  private knownDevice(device: string): boolean {
    const row = this.loadRow("devices", device);
    if (row && !row.deleted) return true;
    for (const raw of this.sql.exec<{ fields: string }>(
      "SELECT fields FROM rows WHERE kind = 'chats' AND deleted = 0"
    )) {
      try {
        if ((JSON.parse(raw.fields) as Record<string, unknown>).deviceId === device) return true;
      } catch {
      }
    }
    return false;
  }

  private admitRunner(device: string, ask: { chat: string } | { target: string }): { ok: boolean; epoch?: number } {
    if ("chat" in ask) {
      const row = this.loadRow("chats", ask.chat);
      const host = chatHost(row);
      if (host === undefined) return { ok: false };
      const parent = parentOf(row);
      if (host === device || (parent !== undefined && chatHost(this.loadRow("chats", parent)) === device)) return { ok: true };
      if (this.runnerReach(device) === "isolated") return { ok: false };
    } else {
      if (this.delegatesTo(device, ask.target)) return { ok: true };
      if (this.runnerReach(device) === "isolated" || !this.knownDevice(ask.target)) return { ok: false };
    }
    const room = "chat" in ask ? `chat:${ask.chat}` : `device:${ask.target}`;
    this.sql.exec("INSERT OR IGNORE INTO runner_rooms (device, room) VALUES (?, ?)", device, room);
    return { ok: true, epoch: this.runnerEpoch(device) };
  }

  private async setRunnerReach(userId: string, device: string, reach: RunnerReach): Promise<number> {
    if (this.runnerReach(device) !== reach) {
      if (reach === "isolated") {
        this.setMeta(runnerReachKey(device), reach);
        this.setMeta(runnerEpochKey(device), String(this.runnerEpoch(device) + 1));
      } else {
        this.sql.exec("DELETE FROM meta WHERE key = ?", runnerReachKey(device));
      }
      this.setMeta(runnerSentKey(device), JSON.stringify({ from: this.seq(), sent: 0 }));
      for (const socket of this.ctx.getWebSockets()) {
        if ((socket.deserializeAttachment() as SocketState | null)?.runner !== device) continue;
        try {
          socket.close(REACH_CHANGED, "this Cloud chat's reach changed");
        } catch {
        }
      }
    }
    if (reach !== "isolated") return 0;
    const drop: RunnerDrop = { device, epoch: this.runnerEpoch(device) };
    const rooms = [
      ...this.sql.exec<{ room: string }>(
        "SELECT room FROM runner_rooms WHERE device = ? LIMIT ?",
        device,
        MAX_DROPS_PER_CALL
      )
    ].map((raw) => raw.room);
    const results = await Promise.allSettled(rooms.map((room) => this.dropRunner(userId, room, drop)));
    rooms.forEach((room, i) => {
      if (results[i]?.status === "fulfilled") this.sql.exec("DELETE FROM runner_rooms WHERE device = ? AND room = ?", device, room);
      else console.warn("registry: closing a runner out of a room failed", room, String((results[i] as PromiseRejectedResult).reason));
    });
    return [...this.sql.exec<{ n: number }>("SELECT COUNT(*) AS n FROM runner_rooms WHERE device = ?", device)][0]?.n ?? 0;
  }

  private async dropRunner(userId: string, room: string, drop: RunnerDrop): Promise<void> {
    const [kind, id] = [room.slice(0, room.indexOf(":")), room.slice(room.indexOf(":") + 1)];
    const ns = kind === "chat" ? this.env.CHAT_ROOMS : this.env.DEVICE_ROOMS;
    const stub = ns.get(ns.idFromName(kind === "chat" ? `chat2/${id}` : `d2/${id}`));
    const reply = await stub.fetch(
      new Request(`https://room${RUNNER_DROP_PATH}`, {
        method: "POST",
        headers: { [AUTH_USER_HEADER]: userId, "content-type": "application/json" },
        body: JSON.stringify(drop)
      })
    );
    if (!reply.ok) throw new Error(`room ${reply.status}`);
  }

  private forgetRunner(device: string): void {
    for (const key of [runnerReachKey(device), runnerEpochKey(device), runnerSentKey(device)]) {
      this.sql.exec("DELETE FROM meta WHERE key = ?", key);
    }
    this.sql.exec("DELETE FROM runner_rooms WHERE device = ?", device);
  }

  private rowsSince(cursor: number): Row[] {
    const out: Row[] = [];
    for (const raw of this.sql.exec(
      "SELECT kind, id, seq, deleted, del_hlc, fields, clocks FROM rows WHERE seq > ? ORDER BY seq",
      cursor
    )) {
      out.push({
        kind: raw.kind as string,
        id: raw.id as string,
        seq: raw.seq as number,
        deleted: (raw.deleted as number) === 1,
        ...(raw.del_hlc ? { delHlc: raw.del_hlc as string } : {}),
        fields: JSON.parse(raw.fields as string) as Row["fields"],
        clocks: JSON.parse(raw.clocks as string) as Row["clocks"]
      });
    }
    return out;
  }

  async fetch(request: Request): Promise<Response> {
    const url = new URL(request.url);
    const userId = request.headers.get(AUTH_USER_HEADER);
    if (!userId) return json({ error: "unauthenticated" }, 401);
    const runner = request.headers.get(RUNNER_DEVICE_HEADER) || undefined;
    const runnerAccount = runner === undefined ? undefined : request.headers.get(RUNNER_ACCOUNT_HEADER) || undefined;
    if (runner !== undefined && !["/ws", "/rows", "/push"].includes(url.pathname)) {
      return json({ error: "forbidden" }, 403);
    }
    if (isPurged(this.ctx.storage.sql)) {
      if (url.pathname === PURGE_INVENTORY_PATH) return json({ purged: true, chats: [], devices: [] });
      return url.pathname === PURGE_PATH ? json({ ok: true }) : purgedResponse();
    }

    if (url.pathname === PURGE_INVENTORY_PATH && request.method === "GET") {
      const ids = (kind: string): string[] =>
        [...this.sql.exec("SELECT id FROM rows WHERE kind = ?", kind)].map((r) => r.id as string);
      return json({ purged: false, chats: ids("chats"), devices: ids("devices") });
    }

    if (url.pathname === PURGE_PATH && request.method === "POST") {
      await this.env.BLOBS.delete(`backup/registry/${this.ctx.id.toString()}/latest.json`);
      await wipeRoom(this.ctx);
      this.presence.clear();
      this.unflushedOutcomes.clear();
      this.flushAt = undefined;
      return json({ ok: true });
    }

    if (url.pathname === "/ws") {
      const device = runner ?? url.searchParams.get("device") ?? "";
      const pair = new WebSocketPair();
      this.ctx.acceptWebSocket(pair[1]);
      const state: SocketState = {
        userId,
        device,
        ...(runner ? { runner } : {}),
        ...(runnerAccount ? { runnerAccount } : {})
      };
      pair[1].serializeAttachment(state);
      return new Response(null, { status: 101, webSocket: pair[0] });
    }

    if (url.pathname === "/stats" && request.method === "GET") {
      const rowCount = [...this.sql.exec("SELECT COUNT(*) AS n FROM rows")][0]
        ?.n as number;
      const tombstones = [
        ...this.sql.exec("SELECT COUNT(*) AS n FROM rows WHERE deleted = 1")
      ][0]?.n as number;
      return json({
        seq: this.seq(),
        gcFloor: this.gcFloor(),
        rowCount,
        tombstones,
        connectedSockets: this.ctx.getWebSockets().length,
        pushOutcomes: this.mergedOutcomes(),
        lastBackupSeq: Number(this.getMeta("backupSeq") ?? "0"),
        lastGcAt: Number(this.getMeta("lastGcAt") ?? "0"),
        pushTargets: this.pushTargets().map((t) => ({ device: t.device, environment: t.environment, prefs: t.prefs })),
        pushConfigured: apnsConfig(this.env) !== undefined,
        pushLog: JSON.parse(this.getMeta("pushLog") ?? "[]") as PushLogEntry[],
        writesSinceStart: this.sql.snapshot()
      });
    }

    if (url.pathname === "/push-target") {
      const device = url.searchParams.get("device") ?? "";
      if (device === "") return json({ error: "bad_request", message: "device required" }, 400);
      if (request.method === "DELETE") {
        this.sql.exec("DELETE FROM push_targets WHERE device = ?", device);
        return json({ ok: true });
      }
      if (request.method === "POST") {
        let body: Record<string, unknown>;
        try {
          body = (await request.json()) as Record<string, unknown>;
        } catch {
          return json({ error: "bad_request", message: "malformed body" }, 400);
        }
        const token = typeof body.token === "string" ? body.token : "";
        const environment = body.environment === "sandbox" ? "sandbox" : body.environment === "production" ? "production" : undefined;
        if (!TOKEN_RE.test(token) || environment === undefined) {
          return json({ error: "bad_request", message: "token and environment required" }, 400);
        }
        this.sql.exec(
          "INSERT INTO push_targets (device, token, environment, prefs, updated_at) VALUES (?, ?, ?, ?, ?) ON CONFLICT(device) DO UPDATE SET token = excluded.token, environment = excluded.environment, prefs = excluded.prefs, updated_at = excluded.updated_at",
          device,
          token,
          environment,
          JSON.stringify(parsePrefs(body.prefs)),
          Date.now()
        );
        return json({ ok: true });
      }
    }

    if (url.pathname === "/rows" && request.method === "GET") {
      const sinceRaw = url.searchParams.get("since");
      const sinceNum = sinceRaw === null ? NaN : Number(sinceRaw);
      const cursor = Number.isInteger(sinceNum) && sinceNum >= 0 ? sinceNum : null;
      const device = runner ?? url.searchParams.get("device") ?? "";
      if (device !== "" && url.searchParams.get("beat") === "1") {
        const at = Date.now();
        this.presence.set(device, at);
        for (const socket of this.ctx.getWebSockets()) {
          const socketState = socket.deserializeAttachment() as SocketState | null;
          if (!socketState?.ready) continue;
          send(socket, { t: "presence", device, at });
        }
      }
      const seq = this.seq();
      const gcFloor = this.gcFloor();
      const full = this.runnerBehind(runner, cursor, cursor === null || cursor < gcFloor || cursor > seq);
      return json({
        seq,
        full,
        gcFloor,
        rows: this.visible(full || cursor === null ? this.rowsSince(0) : this.rowsSince(cursor), runner),
        presence: Object.fromEntries(this.presence)
      });
    }

    if (url.pathname === "/chat-host" && request.method === "GET") {
      const chat = url.searchParams.get("chat") ?? "";
      const row = this.loadRow("chats", chat);
      return json({
        deviceId: chatHost(row) ?? null,
        known: row !== undefined
      });
    }

    if (url.pathname === "/runner-reach" && request.method === "POST") {
      const body = (await request.json().catch(() => null)) as { device?: unknown; reach?: unknown } | null;
      const device = typeof body?.device === "string" ? body.device : "";
      if (!ID_RE.test(device) || !isRunnerReach(body?.reach)) return json({ error: "bad_request" }, 400);
      return json({ pending: await this.setRunnerReach(userId, device, body.reach) });
    }
    if (url.pathname === "/runner-forget" && request.method === "POST") {
      const body = (await request.json().catch(() => null)) as { device?: unknown } | null;
      const device = typeof body?.device === "string" ? body.device : "";
      if (!ID_RE.test(device)) return json({ error: "bad_request" }, 400);
      this.forgetRunner(device);
      return json({ ok: true });
    }

    if (url.pathname === "/runner-admit" && request.method === "GET") {
      const device = url.searchParams.get("device") ?? "";
      const chat = url.searchParams.get("chat");
      const target = url.searchParams.get("target");
      if (!ID_RE.test(device) || (chat === null) === (target === null)) return json({ error: "bad_request" }, 400);
      return json(this.admitRunner(device, chat !== null ? { chat } : { target: target! }));
    }

    if (url.pathname === "/push" && request.method === "POST") {
      const device = runner ?? url.searchParams.get("device") ?? "";
      const declared = Number(request.headers.get("content-length") ?? "0");
      if (declared > 2 * 1024 * 1024) return json({ error: "too_large" }, 413);
      let frame: Record<string, unknown>;
      try {
        frame = (await request.json()) as Record<string, unknown>;
      } catch {
        return json({ error: "bad_push", message: "malformed body" }, 400);
      }
      const outcome = this.applyPushBatch(device, frame, runner);
      if (!outcome.ok) return json({ error: outcome.code, message: outcome.message, ...refusedBatch(outcome) }, 400);
      return json({
        batch: outcome.batch,
        seq: outcome.seq,
        applied: outcome.applied,
        ...(outcome.rejected.length > 0 ? { rejected: outcome.rejected } : {})
      });
    }

    if (url.pathname === "/reset" && request.method === "POST") {
      this.sql.exec("DELETE FROM rows");
      this.sql.exec("DELETE FROM meta");
      this.unflushedOutcomes.clear();
      this.flushAt = undefined;
      for (const ws of this.ctx.getWebSockets()) {
        try {
          ws.close(4410, "registry reset");
        } catch {
        }
      }
      return json({ ok: true });
    }

    return json({ error: "not found" }, 404);
  }

  async webSocketMessage(ws: WebSocket, message: ArrayBuffer | string): Promise<void> {
    if (isPurged(this.ctx.storage.sql)) {
      ws.close(4410, "account deleted");
      return;
    }
    if (typeof message !== "string") {
      ws.close(1003, "text frames only");
      return;
    }
    if (message.length > MAX_FRAME_BYTES) {
      ws.close(1009, "frame too large");
      return;
    }
    let frame: Record<string, unknown>;
    try {
      frame = JSON.parse(message) as Record<string, unknown>;
    } catch {
      ws.close(1002, "bad json");
      return;
    }
    const state = ws.deserializeAttachment() as SocketState;
    switch (frame.t) {
      case "hello":
        this.handleHello(ws, state, frame);
        return;
      case "push":
        this.handlePush(ws, state, frame);
        return;
      case "presence":
        this.handlePresence(ws, state, frame);
        return;
      case "probe":
        send(ws, { t: "probe-ok", seq: this.seq() });
        return;
      default:
        send(ws, { t: "error", code: "bad_frame", message: `unknown frame: ${String(frame.t)}` });
    }
  }

  async webSocketClose(): Promise<void> {
  }

  async webSocketError(): Promise<void> {
  }

  private handleHello(ws: WebSocket, state: SocketState, frame: Record<string, unknown>): void {
    const cursor = typeof frame.cursor === "number" && frame.cursor >= 0 ? frame.cursor : null;
    if (state.runner === undefined && typeof frame.device === "string" && frame.device.length > 0) {
      state.device = frame.device;
    }
    state.ready = true;
    ws.serializeAttachment(state);
    const seq = this.seq();
    const gcFloor = this.gcFloor();
    const full = this.runnerBehind(state.runner, cursor, cursor === null || cursor < gcFloor || cursor > seq);
    const rows = this.visible(full || cursor === null ? this.rowsSince(0) : this.rowsSince(cursor), state.runner);
    send(ws, {
      t: "state",
      seq,
      full,
      gcFloor,
      rows,
      presence: Object.fromEntries(this.presence)
    });
  }

  private handlePush(ws: WebSocket, state: SocketState, frame: Record<string, unknown>): void {
    if (!state.ready) {
      this.recordPush(state.device, false);
      send(ws, { t: "error", code: "bad_push", message: "hello first / malformed push" });
      return;
    }
    const outcome = this.applyPushBatch(state.device, frame, state.runner);
    if (!outcome.ok) {
      send(ws, { t: "error", code: outcome.code, message: outcome.message, ...refusedBatch(outcome) });
      return;
    }
    for (const rejected of outcome.rejected.slice(0, 20)) {
      send(ws, { t: "error", code: "not_owner", message: `${rejected.kind}/${rejected.id}: ${rejected.error}` });
    }
    send(ws, {
      t: "ack",
      batch: outcome.batch,
      seq: outcome.seq,
      applied: outcome.applied,
      ...(outcome.rejected.length > 0 ? { rejected: outcome.rejected } : {})
    });
  }

  private applyPushBatch(
    device: string,
    frame: Record<string, unknown>,
    runner?: string
  ): PushRefusal | { ok: true; batch: string; seq: number; applied: number; rejected: RejectedOp[] } {
    const batch = typeof frame.batch === "string" ? frame.batch : "";
    if (batch === "" || !Array.isArray(frame.ops)) {
      this.recordPush(device, false);
      return { ok: false, code: "bad_push", message: "malformed push" };
    }
    const ops = frame.ops as WireOp[];
    // From here on the refusal is about the batch's own content, so no
    // replay of it can ever pass: say which batch, and that it is for good,
    // so the client stops queueing it instead of re-sending it forever.
    if (ops.length === 0 || ops.length > MAX_BATCH_OPS) {
      this.recordPush(device, false);
      return { ok: false, code: "bad_push", message: `batch of ${ops.length} ops`, batch, permanent: true };
    }
    for (const op of ops) {
      const shape = validateShape(op);
      const invalid = shape ?? validateKindFields(op);
      if (invalid) {
        this.recordPush(device, false);
        const message = `${op.kind}/${op.id}: ${invalid}`;
        return shape
          ? { ok: false, code: "invalid_op", message, batch, permanent: true }
          : { ok: false, code: "invalid_op", message };
      }
    }

    const nextSeq = this.seq() + 1;
    const touched = new Map<string, Row>();
    const sessionsBefore = new Map<string, Row | undefined>();
    let applied = 0;
    const rejected: RejectedOp[] = [];
    const reach = runner === undefined ? undefined : this.runnerReach(runner);
    const children = runner === undefined ? undefined : this.runnerScope(runner).children;
    for (const op of ops) {
      const key = `${op.kind} ${op.id}`;
      const before = touched.get(key) ?? this.loadRow(op.kind, op.id);
      if (runner !== undefined) {
        const refusal = runnerOpRefusal(runner, before, op, reach!, children);
        if (refusal !== null) {
          rejected.push({ kind: op.kind, id: op.id, error: refusal });
          continue;
        }
      }
      if (op.kind === "sessions" && !sessionsBefore.has(op.id)) sessionsBefore.set(op.id, before);
      const { row, changed } = applyOp(before, op);
      if (!changed || row === undefined) continue;
      applied += 1;
      row.seq = nextSeq;
      touched.set(key, row);
    }
    if (applied > 0) {
      for (const row of touched.values()) {
        this.saveRow(row);
        if (row.kind === "devices" && row.deleted) this.sql.exec("DELETE FROM meta WHERE key = ?", runnerSentKey(row.id));
      }
      if (this.env.REGISTRY_ROOM_WRITE_THROUGH === "1") this.setMeta("seq", String(nextSeq));
      this.markBackupDirty();
    }
    this.recordPush(device, true);
    if (rejected.length > 0) this.recordPush(device, false);
    const seq = applied > 0 ? nextSeq : this.seq();
    if (applied > 0) {
      const rows = [...touched.values()];
      const views = new Map<string, RunnerView>();
      for (const socket of this.ctx.getWebSockets()) {
        const socketState = socket.deserializeAttachment() as SocketState | null;
        if (!socketState?.ready) continue;
        const runner = socketState.runner;
        let view: RunnerView | undefined;
        if (runner !== undefined) {
          view = views.get(runner) ?? this.runnerView(runner);
          views.set(runner, view);
        }
        send(socket, { t: "rows", seq, rows: this.visible(rows, runner, view) });
      }
      this.notifySessions(sessionsBefore, touched);
    }
    return { ok: true, batch, seq, applied, rejected };
  }

  private pushTargets(): PushTarget[] {
    return [...this.sql.exec("SELECT device, token, environment, prefs FROM push_targets")].map((raw) => ({
      device: raw.device as string,
      token: raw.token as string,
      environment: (raw.environment as string) === "sandbox" ? "sandbox" : "production",
      prefs: parsePrefs(JSON.parse(raw.prefs as string))
    }));
  }

  private notifySessions(before: Map<string, Row | undefined>, touched: Map<string, Row>): void {
    if (before.size === 0) return;
    const now = Date.now();
    const notes: Notification[] = [];
    for (const [chatId, prev] of before) {
      const next = touched.get(`sessions ${chatId}`);
      if (!next) continue;
      const category = notificationFor(prev, next, now);
      if (category === null) continue;
      const chat = chatForNotification(touched.get(`chats ${chatId}`) ?? this.loadRow("chats", chatId));
      if (chat === null) continue;
      notes.push({ chatId, title: chat.title, category });
    }
    if (notes.length === 0) return;
    const targets = this.pushTargets();
    const config = apnsConfig(this.env);
    const log: PushLogEntry[] = [];
    const sends: Array<() => Promise<void>> = [];
    for (const note of notes) {
      for (const target of targets) {
        if (!target.prefs[note.category]) continue;
        const entry: PushLogEntry = { at: now, chatId: note.chatId, category: note.category, device: target.device, result: "pending" };
        log.push(entry);
        if (config === undefined) {
          entry.result = "not configured";
          continue;
        }
        sends.push(async () => {
          try {
            const r = await sendApns(config, target.environment, target.token, apnsPayload(note.chatId, note.title, note.category), note.chatId);
            entry.result = r.reason ? `${r.status} ${r.reason}` : String(r.status);
            if (isDeadToken(r)) {
              this.sql.exec("DELETE FROM push_targets WHERE device = ? AND token = ?", target.device, target.token);
            }
          } catch (err) {
            entry.result = `error ${(err as Error).message}`;
          }
        });
      }
    }
    if (targets.length === 0) {
      for (const note of notes) log.push({ at: now, chatId: note.chatId, category: note.category, device: "", result: "no targets" });
    }
    if (sends.length > 0) {
      this.ctx.waitUntil(Promise.all(sends.map((send) => send())).then(() => this.appendPushLog(log)));
    } else {
      this.appendPushLog(log);
    }
  }

  private appendPushLog(entries: PushLogEntry[]): void {
    const log = JSON.parse(this.getMeta("pushLog") ?? "[]") as PushLogEntry[];
    this.setMeta("pushLog", JSON.stringify([...log, ...entries].slice(-PUSH_LOG_MAX)));
  }

  private handlePresence(ws: WebSocket, state: SocketState, frame: Record<string, unknown>): void {
    if (!state.ready || state.device === "") return;
    const at = typeof frame.at === "number" ? frame.at : Date.now();
    this.presence.set(state.device, at);
    for (const socket of this.ctx.getWebSockets()) {
      if (socket === ws) continue;
      const socketState = socket.deserializeAttachment() as SocketState | null;
      if (!socketState?.ready) continue;
      send(socket, { t: "presence", device: state.device, at });
    }
  }

  private recordPush(device: string, ok: boolean): void {
    const key = device === "" ? "(unknown)" : device;
    const entry = this.unflushedOutcomes.get(key) ?? { ok: 0, rejected: 0, lastOkAt: 0 };
    if (ok) {
      entry.ok += 1;
      entry.lastOkAt = Date.now();
    } else {
      entry.rejected += 1;
    }
    this.unflushedOutcomes.set(key, entry);
    if (ok) {
      this.armFlush();
    } else {
      this.setMeta("pushOutcomes", JSON.stringify(this.mergedOutcomes()));
      this.unflushedOutcomes.clear();
    }
  }

  private mergedOutcomes(): Record<string, PushOutcome> {
    const outcomes = JSON.parse(this.getMeta("pushOutcomes") ?? "{}") as Record<string, PushOutcome>;
    for (const [key, delta] of this.unflushedOutcomes) {
      const entry = outcomes[key] ?? { ok: 0, rejected: 0, lastOkAt: 0 };
      entry.ok += delta.ok;
      entry.rejected += delta.rejected;
      entry.lastOkAt = Math.max(entry.lastOkAt, delta.lastOkAt);
      outcomes[key] = entry;
    }
    return outcomes;
  }

  private armFlush(): void {
    if (this.flushAt !== undefined) return;
    this.flushAt = Date.now() + BOOKKEEPING_FLUSH_MS;
    void this.scheduleAlarm();
  }

  private flushBookkeeping(): void {
    const head = this.seq();
    if (head !== Number(this.getMeta("seq") ?? "0")) this.setMeta("seq", String(head));
    if (this.unflushedOutcomes.size > 0) {
      this.setMeta("pushOutcomes", JSON.stringify(this.mergedOutcomes()));
      this.unflushedOutcomes.clear();
    }
    this.flushAt = undefined;
  }

  private markBackupDirty(): void {
    if (this.getMeta("backupDirty") !== "1") this.setMeta("backupDirty", "1");
    if (this.getMeta("backupDue") === undefined) this.setMeta("backupDue", String(Date.now() + DAY_MS));
  }

  private async scheduleAlarm(): Promise<void> {
    const backup =
      this.getMeta("backupDirty") === "1" ? Number(this.getMeta("backupDue") ?? Date.now() + DAY_MS) : Infinity;
    const next = Math.min(backup, this.flushAt ?? Infinity);
    if (!Number.isFinite(next)) return;
    const existing = await this.ctx.storage.getAlarm();
    if (existing !== null && existing <= next) return;
    this.sql.alarm();
    await this.ctx.storage.setAlarm(next);
  }

  async alarm(): Promise<void> {
    if (isPurged(this.ctx.storage.sql)) return;
    this.flushBookkeeping();
    const due = Number(this.getMeta("backupDue") ?? "0");
    if (this.getMeta("backupDirty") === "1" && due <= Date.now()) await this.backup();
    await this.scheduleAlarm();
  }

  private async backup(): Promise<void> {
    const horizon = Date.now() - TOMBSTONE_RETAIN_MS;
    const horizonHlc = `${String(horizon).padStart(13, "0")}-`;
    let purgedMaxSeq = 0;
    for (const raw of this.sql.exec(
      "SELECT seq FROM rows WHERE deleted = 1 AND del_hlc < ?",
      horizonHlc
    )) {
      purgedMaxSeq = Math.max(purgedMaxSeq, raw.seq as number);
    }
    if (purgedMaxSeq > 0) {
      this.sql.exec("DELETE FROM rows WHERE deleted = 1 AND del_hlc < ?", horizonHlc);
      this.setMeta("gcFloor", String(Math.max(this.gcFloor(), purgedMaxSeq)));
      this.setMeta("lastGcAt", String(Date.now()));
    }

    const seq = this.seq();
    if (seq > Number(this.getMeta("backupSeq") ?? "0")) {
      const rows = this.rowsSince(0);
      await this.env.BLOBS.put(
        `backup/registry/${this.ctx.id.toString()}/latest.json`,
        JSON.stringify({ seq, at: Date.now(), rows })
      );
      this.setMeta("backupSeq", String(seq));
    }
    this.setMeta("backupDirty", "0");
    this.sql.exec("DELETE FROM meta WHERE key = 'backupDue'");
  }
}

const send = (ws: WebSocket, frame: Record<string, unknown>): void => {
  try {
    ws.send(JSON.stringify(frame));
  } catch {
  }
};

const json = (value: unknown, status = 200): Response =>
  new Response(JSON.stringify(value), {
    status,
    headers: { "content-type": "application/json" }
  });
