import { LoroDoc, EphemeralStore, VersionVector } from "loro-crdt";
import {
  CrdtType,
  JoinErrorCode,
  MAX_MESSAGE_SIZE,
  MessageType,
  UpdateStatusCode,
  bytesToHex,
  decode,
  encode,
  type DocUpdate,
  type DocUpdateFragmentHeader,
  type JoinRequest,
  type ProtocolMessage
} from "loro-protocol";
import {
  COMPACT_LOG_BYTES,
  COMPACT_LOG_ROWS,
  DO_FLUSH_MS,
  RETAIN_DAYS,
  materializeTail
} from "./session-doc";
import { createBlobStore, getJsonBlob, putJsonBlob, type BlobStore } from "./blobs";
import { appendUpdateRow, ensureUpdateLog, readUpdateRows } from "./update-log";
import { AUTH_USER_HEADER, ROOM_KIND_HEADER, type Env } from "./env";
import { isPurged, PURGE_PATH, purgedResponse, wipeRoom } from "./room-purge";

const DAY_MS = 24 * 60 * 60 * 1000;
const RETAIN_MS = RETAIN_DAYS * DAY_MS;
const REPLAY_CRASH_LIMIT = 3;
const FRAGMENT_BYTES = 200_000;
const MAX_REASSEMBLED_BYTES = 32 * 1024 * 1024;
const MAX_FRAGMENT_COUNT = 4096;
const MAX_CHECKPOINTS = 36;
let wasmPoisonStrikes = 0;
const WASM_POISON_ABORT_AFTER = 3;
const DOC_IDLE_RELEASE_MS = 60_000;
const TRIM_FORCE_BYTES = 512 * 1024;
const IMPORT_PENALTY_STRIKES = 3;
const IMPORT_PENALTY_MS = 10 * 60 * 1000;
const PENALTY_PROBE_MAX_BYTES = 4096;
const isLive = (obj: unknown): boolean =>
  (obj as { __wbg_ptr?: number } | undefined)?.__wbg_ptr !== 0;
const isWasmUseAfterFree = (e: unknown): boolean =>
  e instanceof Error && /null pointer passed to rust|detached ArrayBuffer/i.test(e.message);

interface SocketState {
  userId: string;
  rooms: string[];
  workspace?: boolean;
  deviceId?: string;
}

interface FragmentBatch {
  parts: Uint8Array[];
  received: number;
  totalSize: number;
  header: DocUpdateFragmentHeader;
}

interface FrontierCheckpoint {
  at: number;
  frontiers: { peer: string; counter: number }[];
}

export class SessionRoom implements DurableObject {
  private readonly ctx: DurableObjectState;
  private readonly env: Env;
  private readonly blobs: BlobStore;
  private doc: LoroDoc | undefined;
  private eph: EphemeralStore | undefined;
  private pending: Uint8Array[] = [];
  private pendingBytes = 0;
  private flushTimer: ReturnType<typeof setTimeout> | undefined;
  private readonly fragments = new Map<WebSocket, Map<string, FragmentBatch>>();
  private readonly importPenalty = new Map<string, { strikes: number; until: number }>();
  private readonly pushOutcomes = new Map<
    string,
    { ok: number; rejected: number; lastOkAt: number; lastRejectAt: number }
  >();
  private docIdleTimer: ReturnType<typeof setTimeout> | undefined;
  private lastDocUse = 0;

  constructor(ctx: DurableObjectState, env: Env) {
    this.ctx = ctx;
    this.env = env;
    ensureUpdateLog(ctx.storage.sql);
    ctx.storage.sql.exec(
      "CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL)"
    );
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

  async fetch(request: Request): Promise<Response> {
    const url = new URL(request.url);
    const userId = request.headers.get(AUTH_USER_HEADER);
    if (!userId) return new Response("unauthenticated", { status: 401 });
    const workspace = request.headers.get(ROOM_KIND_HEADER) === "workspace";
    if (isPurged(this.ctx.storage.sql)) return url.pathname === PURGE_PATH ? json({ ok: true }) : purgedResponse();

    if (url.pathname === PURGE_PATH && request.method === "POST") {
      const owner = this.getMeta("owner");
      if (!workspace && owner && owner !== userId) return json({ error: "forbidden" }, 403);
      const chatId = this.getMeta("chatId");
      if (chatId) await this.env.BLOBS.delete(`backup/${chatId}/latest.loro`);
      await wipeRoom(this.ctx);
      this.doc?.free();
      this.doc = undefined;
      return json({ ok: true });
    }

    if (url.pathname === "/ws") {
      const chatId = url.searchParams.get("chatId") ?? "";
      if (chatId && !this.getMeta("chatId")) this.setMeta("chatId", chatId);
      const deviceId = url.searchParams.get("device") ?? undefined;
      const pair = new WebSocketPair();
      this.ctx.acceptWebSocket(pair[1]);
      const state: SocketState = {
        userId,
        rooms: [],
        ...(workspace ? { workspace } : {}),
        ...(deviceId ? { deviceId } : {})
      };
      pair[1].serializeAttachment(state);
      console.log(
        "socket accepted",
        `room=${this.getMeta("chatId") ?? "?"}`,
        `device=${deviceId ?? "unattributed"}`,
        `sockets=${this.ctx.getWebSockets().length}`
      );
      return new Response(null, { status: 101, webSocket: pair[0] });
    }

    const owner = this.getMeta("owner");
    if (url.pathname === "/stats" && request.method === "GET") {
      if (!workspace) {
        if (!owner) return json({ error: "not_found" }, 404);
        if (owner !== userId) return json({ error: "forbidden" }, 403);
      }
      try {
      await this.flush();
      const updateRows = [...this.ctx.storage.sql.exec("SELECT COUNT(*) AS n FROM updates")][0]
        ?.n as number;
      const snapshot = this.blobs.get("snapshot");
      return json({
        chatId: this.getMeta("chatId") ?? null,
        connectedSockets: this.ctx.getWebSockets().length,
        updateRows,
        updateLogBytes: Number(this.getMeta("updateBytes") ?? "0"),
        snapshotBytes: snapshot?.length ?? 0,
        lastReplayMs: Number(this.getMeta("lastReplayMs") ?? "0"),
        lastReplayRows: Number(this.getMeta("lastReplayRows") ?? "0"),
        postReset: this.getMeta("postReset") === "1",
        tailCached: this.getMeta("tailDirty") !== "1" && this.blobs.get("tail") !== undefined,
        diffPublished: this.blobs.get("diff") !== undefined,
        checkpoints: (JSON.parse(this.getMeta("checkpoints") ?? "[]") as unknown[]).length,
        lastTrimAt: this.getMeta("lastTrimAt") ?? null,
        backupDirty: this.getMeta("backupDirty") === "1",
        replayAttempts: Number(this.getMeta("replayAttempts") ?? "0"),
        importPenalty: [...this.importPenalty].map(([device, e]) => ({ device, ...e })),
        pushOutcomes: [...this.pushOutcomes].map(([device, e]) => ({ device, ...e }))
      });
      } catch (e) {
        console.error("stats failed", `room=${this.getMeta("chatId") ?? "?"}`, String(e));
        this.escalateWasmPoisoning(e);
        return json({ error: "stats_failed", message: String(e) }, 500);
      }
    }
    if (url.pathname === "/tail" && request.method === "GET") {
      if (!workspace) {
        if (!owner) return json({ error: "not_found" }, 404);
        if (owner !== userId) return json({ error: "forbidden" }, 403);
      }
      try {
        return json(await this.currentTail());
      } catch (e) {
        console.error("tail materialization failed", `room=${this.getMeta("chatId") ?? "?"}`, String(e));
        this.escalateWasmPoisoning(e);
        return json({ error: "tail_failed", message: String(e) }, 500);
      }
    }
    if (url.pathname === "/diff" && request.method === "GET") {
      if (!workspace) {
        if (!owner) return json({ error: "not_found" }, 404);
        if (owner !== userId) return json({ error: "forbidden" }, 403);
      }
      const diff = getJsonBlob<unknown>(this.blobs, "diff");
      return diff === undefined ? json({ error: "not_found" }, 404) : json(diff);
    }
    if (url.pathname === "/diff" && request.method === "POST") {
      if (!workspace) {
        if (!owner) this.setMeta("owner", userId);
        else if (owner !== userId) return json({ error: "forbidden" }, 403);
      }
      putJsonBlob(this.blobs, "diff", await request.json());
      return json({ ok: true });
    }
    if (url.pathname === "/snapshot" && request.method === "GET") {
      if (!workspace) {
        if (!owner) return json({ error: "not_found" }, 404);
        if (owner !== userId) return json({ error: "forbidden" }, 403);
      }
      try {
        await this.flush();
        const doc = await this.ensureDoc();
        const bytes = doc.export({ mode: "snapshot" });
        return new Response(bytes as unknown as BodyInit, {
          headers: { "content-type": "application/octet-stream" }
        });
      } catch (e) {
        console.error("snapshot export failed", `room=${this.getMeta("chatId") ?? "?"}`, String(e));
        this.escalateWasmPoisoning(e);
        return json({ error: "snapshot_failed", message: String(e) }, 500);
      }
    }
    if (url.pathname === "/append" && request.method === "POST") {
      if (!workspace) {
        if (!owner) return json({ error: "not_found" }, 404);
        if (owner !== userId) return json({ error: "forbidden" }, 403);
      }
      const body = new Uint8Array(await request.arrayBuffer());
      const doc = await this.ensureDoc();
      try {
        if (body.length > 0) doc.import(body);
      } catch {
        return json({ error: "invalid_update" }, 400);
      }
      this.recordLoroUpdates([body]);
      const roomId = this.getMeta("chatId") ?? "";
      for (const ws of this.ctx.getWebSockets()) {
        const state = ws.deserializeAttachment() as SocketState | null;
        if (!state?.rooms.includes(CrdtType.Loro)) continue;
        this.sendUpdates(ws, CrdtType.Loro, roomId, [body]);
      }
      return json({ ok: true });
    }
    if (url.pathname === "/reset-log" && request.method === "POST") {
      if (!workspace) {
        if (!owner) return json({ error: "not_found" }, 404);
        if (owner !== userId) return json({ error: "forbidden" }, 403);
      }
      const before = [...this.ctx.storage.sql.exec("SELECT COUNT(*) AS n FROM updates")][0]?.n as
        | number
        | undefined;
      this.dropLog();
      this.doc?.free();
      this.doc = undefined;
      for (const sock of this.ctx.getWebSockets()) {
        try {
          sock.close(4410, "room reset");
        } catch {
        }
      }
      return json({ ok: true, clearedUpdateRows: before ?? 0 });
    }
    return new Response("not found", { status: 404 });
  }

  async webSocketMessage(ws: WebSocket, message: ArrayBuffer | string): Promise<void> {
    if (isPurged(this.ctx.storage.sql)) {
      ws.close(4410, "account deleted");
      return;
    }
    if (typeof message === "string") return;
    let decoded: ProtocolMessage;
    try {
      decoded = decode(new Uint8Array(message));
    } catch {
      ws.close(1002, "Protocol error");
      return;
    }
    const state = ws.deserializeAttachment() as SocketState;
    try {
      switch (decoded.type) {
        case MessageType.JoinRequest:
          await this.handleJoin(ws, state, decoded);
          break;
        case MessageType.DocUpdate:
          await this.handleDocUpdate(ws, state, decoded);
          break;
        case MessageType.DocUpdateFragmentHeader:
          this.handleFragmentHeader(ws, state, decoded);
          break;
        case MessageType.DocUpdateFragment:
          await this.handleFragment(ws, state, decoded);
          break;
        case MessageType.Leave:
          state.rooms = state.rooms.filter((r) => r !== decoded.crdt);
          ws.serializeAttachment(state);
          break;
        case MessageType.Ack:
        case MessageType.RoomError:
          break;
        default:
          ws.close(1002, "Unsupported message");
      }
    } catch (e) {
      console.error(
        "ws message handler failed",
        `room=${this.getMeta("chatId") ?? "?"}`,
        `device=${state?.deviceId ?? "unattributed"}`,
        `type=${decoded.type}`,
        String(e)
      );
      if (decoded.type === MessageType.JoinRequest) {
        this.send(ws, {
          type: MessageType.JoinError,
          crdt: decoded.crdt,
          roomId: decoded.roomId,
          code: JoinErrorCode.AppError,
          message: "internal error"
        });
      }
      this.escalateWasmPoisoning(e);
    }
  }

  async webSocketClose(ws: WebSocket): Promise<void> {
    this.fragments.delete(ws);
    if (isPurged(this.ctx.storage.sql)) return;
    this.logSocketEnd(ws, "closed");
    try {
      await this.flush();
    } catch (e) {
      console.error("flush on socket close failed", `room=${this.getMeta("chatId") ?? "?"}`, String(e));
      this.escalateWasmPoisoning(e);
    }
  }

  async webSocketError(ws: WebSocket): Promise<void> {
    this.fragments.delete(ws);
    if (isPurged(this.ctx.storage.sql)) return;
    this.logSocketEnd(ws, "errored");
    try {
      await this.flush();
    } catch (e) {
      console.error("flush on socket error failed", `room=${this.getMeta("chatId") ?? "?"}`, String(e));
      this.escalateWasmPoisoning(e);
    }
  }

  private escalateWasmPoisoning(e: unknown): void {
    if (!(e instanceof RangeError || e instanceof WebAssembly.RuntimeError || isWasmUseAfterFree(e))) {
      return;
    }
    wasmPoisonStrikes++;
    if (wasmPoisonStrikes < WASM_POISON_ABORT_AFTER) return;
    console.error(`wasm heap poisoned (${wasmPoisonStrikes} strikes); aborting isolate for a fresh heap`);
    try {
      this.doc?.free();
    } catch {
    }
    this.doc = undefined;
    this.ctx.abort("loro-wasm heap exhausted; recycling isolate");
  }

  private logSocketEnd(ws: WebSocket, how: string): void {
    const state = ws.deserializeAttachment() as SocketState | null;
    console.log(
      `socket ${how}`,
      `room=${this.getMeta("chatId") ?? "?"}`,
      `device=${state?.deviceId ?? "unattributed"}`,
      `sockets=${Math.max(0, this.ctx.getWebSockets().length - 1)}`
    );
  }

  private async handleJoin(ws: WebSocket, state: SocketState, message: JoinRequest): Promise<void> {
    if (!state.workspace) {
      const owner = this.getMeta("owner");
      if (!owner) this.setMeta("owner", state.userId);
      else if (owner !== state.userId) {
        this.send(ws, {
          type: MessageType.JoinError,
          crdt: message.crdt,
          roomId: message.roomId,
          code: JoinErrorCode.AuthFailed,
          message: "not the room owner"
        });
        return;
      }
    }
    if (!this.getMeta("chatId") && message.roomId) this.setMeta("chatId", message.roomId);

    if (message.crdt === CrdtType.Loro) {
      const doc = await this.ensureDoc();
      if (!state.rooms.includes(message.crdt)) state.rooms.push(message.crdt);
      ws.serializeAttachment(state);
      const vv = doc.version();
      try {
        this.send(ws, {
          type: MessageType.JoinResponseOk,
          crdt: message.crdt,
          roomId: message.roomId,
          permission: "write",
          version: vv.encode()
        });
      } finally {
        vv.free();
      }
      let backfill: Uint8Array;
      if (message.version.length > 0) {
        let from: VersionVector | undefined;
        try {
          from = VersionVector.decode(message.version);
          let stale = false;
          if (doc.isShallow()) {
            const since = doc.shallowSinceVV();
            try {
              const cmp = from.compare(since);
              stale = cmp === undefined || cmp < 0;
            } finally {
              since.free();
            }
          }
          backfill = stale
            ? doc.export({ mode: "snapshot" })
            : doc.export({ mode: "update", from });
        } catch {
          backfill = doc.export({ mode: "snapshot" });
        } finally {
          from?.free();
        }
      } else {
        backfill = doc.export({ mode: "snapshot" });
      }
      if (backfill.length > 0) {
        this.sendUpdates(ws, message.crdt, message.roomId, [backfill]);
      }
      wasmPoisonStrikes = 0;
      return;
    }

    if (message.crdt === CrdtType.LoroEphemeralStore) {
      const eph = this.ensureEph();
      if (!state.rooms.includes(message.crdt)) state.rooms.push(message.crdt);
      ws.serializeAttachment(state);
      this.send(ws, {
        type: MessageType.JoinResponseOk,
        crdt: message.crdt,
        roomId: message.roomId,
        permission: "write",
        version: new Uint8Array()
      });
      const all = eph.encodeAll();
      if (all.length > 0) this.sendUpdates(ws, message.crdt, message.roomId, [all]);
      return;
    }

    this.send(ws, {
      type: MessageType.JoinError,
      crdt: message.crdt,
      roomId: message.roomId,
      code: JoinErrorCode.Unknown,
      message: "unsupported crdt"
    });
  }

  private async handleDocUpdate(ws: WebSocket, state: SocketState, message: DocUpdate): Promise<void> {
    if (message.updates.some((u) => u.length > MAX_MESSAGE_SIZE)) {
      this.ack(ws, message, UpdateStatusCode.PayloadTooLarge);
      return;
    }
    if (!state.rooms.includes(message.crdt)) {
      console.warn(
        "update from non-member socket",
        `room=${this.getMeta("chatId") ?? "?"}`,
        `device=${state.deviceId ?? "unattributed"}`,
        `crdt=${message.crdt}`
      );
      this.ack(ws, message, UpdateStatusCode.PermissionDenied);
      return;
    }
    await this.applyUpdates(ws, state, message.crdt, message.roomId, message.batchId, message.updates);
  }

  private importPenalized(deviceId: string | undefined, now: number): boolean {
    if (!deviceId) return false;
    const entry = this.importPenalty.get(deviceId);
    return !!entry && entry.strikes >= IMPORT_PENALTY_STRIKES && entry.until > now;
  }

  private notePush(deviceId: string | undefined, ok: boolean, now: number): void {
    if (!deviceId) return;
    const entry =
      this.pushOutcomes.get(deviceId) ?? { ok: 0, rejected: 0, lastOkAt: 0, lastRejectAt: 0 };
    if (ok) {
      entry.ok++;
      entry.lastOkAt = now;
    } else {
      entry.rejected++;
      entry.lastRejectAt = now;
    }
    this.pushOutcomes.set(deviceId, entry);
  }

  private async applyUpdates(
    ws: WebSocket,
    state: SocketState,
    crdt: CrdtType,
    roomId: string,
    batchId: `0x${string}`,
    updates: Uint8Array[]
  ): Promise<void> {
    if (crdt === CrdtType.Loro) {
      const now = Date.now();
      const totalBytes = updates.reduce((n, u) => n + u.length, 0);
      if (this.importPenalized(state.deviceId, now) && totalBytes > PENALTY_PROBE_MAX_BYTES) {
        this.notePush(state.deviceId, false, now);
        this.ack(ws, { crdt, roomId }, UpdateStatusCode.InvalidUpdate, batchId);
        return;
      }
      const doc = await this.ensureDoc();
      const imported: Uint8Array[] = [];
      let failed = false;
      try {
        for (const update of updates)
          if (update.length > 0) {
            doc.import(update);
            imported.push(update);
          }
      } catch (e) {
        if (e instanceof RangeError || e instanceof WebAssembly.RuntimeError || isWasmUseAfterFree(e)) {
          throw e;
        }
        failed = true;
        imported.length = 0;
        for (const update of updates) {
          if (update.length === 0) continue;
          try {
            doc.import(update);
            imported.push(update);
          } catch {
          }
        }
      }
      if (failed) {
        if (state.deviceId) {
          const entry = this.importPenalty.get(state.deviceId) ?? { strikes: 0, until: 0 };
          entry.strikes++;
          entry.until = now + IMPORT_PENALTY_MS;
          this.importPenalty.set(state.deviceId, entry);
          if (entry.strikes === IMPORT_PENALTY_STRIKES) {
            console.warn(
              "device entered import penalty box",
              `room=${this.getMeta("chatId") ?? "?"}`,
              `device=${state.deviceId}`
            );
          }
        }
        this.notePush(state.deviceId, false, now);
        if (imported.length > 0) {
          this.recordLoroUpdates(imported);
          this.relay(ws, crdt, roomId, imported);
        }
        this.ack(ws, { crdt, roomId }, UpdateStatusCode.InvalidUpdate, batchId);
        return;
      }
      if (state.deviceId) this.importPenalty.delete(state.deviceId);
      this.notePush(state.deviceId, true, now);
      this.recordLoroUpdates(updates);
      this.ack(ws, { crdt, roomId }, UpdateStatusCode.Ok, batchId);
      this.relay(ws, crdt, roomId, updates);
      return;
    }
    if (crdt === CrdtType.LoroEphemeralStore) {
      const eph = this.ensureEph();
      try {
        for (const update of updates) if (update.length > 0) eph.apply(update);
      } catch {
        this.ack(ws, { crdt, roomId }, UpdateStatusCode.InvalidUpdate, batchId);
        return;
      }
      this.ack(ws, { crdt, roomId }, UpdateStatusCode.Ok, batchId);
      this.relay(ws, crdt, roomId, updates);
      return;
    }
    this.ack(ws, { crdt, roomId }, UpdateStatusCode.Unknown, batchId);
  }

  private recordLoroUpdates(updates: Uint8Array[]): void {
    let real = false;
    for (const update of updates) {
      if (update.length === 0) continue;
      real = true;
      this.pending.push(update);
      this.pendingBytes += update.length;
    }
    if (!real) return;
    this.setMeta("tailDirty", "1");
    this.setMeta("backupDirty", "1");
    this.setMeta("postReset", "0");
    this.scheduleFlush();
    this.markActivity();
  }

  private handleFragmentHeader(
    ws: WebSocket,
    state: SocketState,
    message: DocUpdateFragmentHeader
  ): void {
    if (!state.rooms.includes(message.crdt)) {
      this.ack(ws, message, UpdateStatusCode.PermissionDenied, message.batchId);
      return;
    }
    if (
      message.totalSizeBytes > MAX_REASSEMBLED_BYTES ||
      message.fragmentCount > MAX_FRAGMENT_COUNT
    ) {
      console.warn(
        "rejecting oversized fragment batch",
        `room=${this.getMeta("chatId") ?? "?"}`,
        `device=${state.deviceId ?? "unattributed"}`,
        `totalSizeBytes=${message.totalSizeBytes}`,
        `fragmentCount=${message.fragmentCount}`
      );
      this.ack(ws, message, UpdateStatusCode.PayloadTooLarge, message.batchId);
      return;
    }
    if (
      message.crdt === CrdtType.Loro &&
      message.totalSizeBytes > PENALTY_PROBE_MAX_BYTES &&
      this.importPenalized(state.deviceId, Date.now())
    ) {
      this.notePush(state.deviceId, false, Date.now());
      this.ack(ws, message, UpdateStatusCode.InvalidUpdate, message.batchId);
      return;
    }
    let batches = this.fragments.get(ws);
    if (!batches) {
      batches = new Map();
      this.fragments.set(ws, batches);
    }
    batches.set(message.batchId, {
      parts: Array.from({ length: message.fragmentCount }, () => new Uint8Array()),
      received: 0,
      totalSize: message.totalSizeBytes,
      header: message
    });
  }

  private async handleFragment(
    ws: WebSocket,
    state: SocketState,
    message: { crdt: CrdtType; roomId: string; batchId: `0x${string}`; index: number; fragment: Uint8Array }
  ): Promise<void> {
    const batch = this.fragments.get(ws)?.get(message.batchId);
    if (!batch) {
      if (message.crdt === CrdtType.Loro && this.importPenalized(state.deviceId, Date.now())) {
        return;
      }
      this.ack(ws, message, UpdateStatusCode.FragmentTimeout, message.batchId);
      return;
    }
    batch.parts[message.index] = message.fragment;
    batch.received++;
    if (batch.received < batch.parts.length) return;
    this.fragments.get(ws)?.delete(message.batchId);
    const total = new Uint8Array(batch.totalSize);
    let off = 0;
    for (const part of batch.parts) {
      total.set(part, off);
      off += part.length;
    }
    await this.applyUpdates(ws, state, message.crdt, message.roomId, message.batchId, [total]);
  }

  private async ensureDoc(): Promise<LoroDoc> {
    this.touchDoc();
    if (this.doc) {
      if (isLive(this.doc)) return this.doc;
      console.error(
        "cached doc was freed (dangling wrapper); rematerializing",
        `room=${this.getMeta("chatId") ?? "?"}`
      );
      this.doc = undefined;
    }
    const attempts = Number(this.getMeta("replayAttempts") ?? "0");
    if (attempts >= REPLAY_CRASH_LIMIT) {
      this.dropLog();
      for (const sock of this.ctx.getWebSockets()) {
        try {
          sock.close(4410, "room reset");
        } catch {
        }
      }
    }
    this.setMeta("replayAttempts", String(attempts + 1));
    await this.ctx.storage.sync();
    const started = Date.now();
    const doc = new LoroDoc();
    const snapshot = this.blobs.get("snapshot");
    if (snapshot && snapshot.length > 0) doc.import(snapshot);
    let rows = 0;
    for (const update of readUpdateRows(this.ctx.storage.sql)) {
      rows++;
      try {
        doc.import(update);
      } catch {
      }
    }
    for (const update of this.pending) {
      try {
        doc.import(update);
      } catch {
      }
    }
    this.setMeta("replayAttempts", "0");
    await this.ctx.storage.sync();
    const replayMs = Date.now() - started;
    this.setMeta("lastReplayMs", String(replayMs));
    this.setMeta("lastReplayRows", String(rows));
    console.log(
      `cold replay: ${replayMs}ms, ${rows} rows, snapshot ${snapshot?.length ?? 0}B, attempt ${attempts + 1}`,
      `room=${this.getMeta("chatId") ?? "?"}`
    );
    this.doc = doc;
    const checkpoints = JSON.parse(this.getMeta("checkpoints") ?? "[]") as FrontierCheckpoint[];
    const newest = checkpoints[checkpoints.length - 1];
    if (!newest || Date.now() - newest.at >= DAY_MS) {
      checkpoints.push({
        at: Date.now(),
        frontiers: doc.frontiers().map((f) => ({ peer: String(f.peer), counter: f.counter }))
      });
      while (checkpoints.length > MAX_CHECKPOINTS) checkpoints.shift();
      this.setMeta("checkpoints", JSON.stringify(checkpoints));
    }
    if (await this.trimHistoryIfDue(doc, Date.now())) {
      console.log(`history trimmed on cold start room=${this.getMeta("chatId") ?? "?"}`);
    }
    return this.doc;
  }

  private touchDoc(): void {
    this.lastDocUse = Date.now();
    if (this.docIdleTimer) return;
    this.docIdleTimer = setTimeout(() => this.releaseIdleDoc(), DOC_IDLE_RELEASE_MS + 500);
  }

  private releaseIdleDoc(): void {
    this.docIdleTimer = undefined;
    if (!this.doc) return;
    const idle = Date.now() - this.lastDocUse;
    if (idle < DOC_IDLE_RELEASE_MS) {
      this.docIdleTimer = setTimeout(
        () => this.releaseIdleDoc(),
        Math.max(DOC_IDLE_RELEASE_MS - idle, 1_000) + 500
      );
      return;
    }
    this.doc.free();
    this.doc = undefined;
  }

  private dropLog(): void {
    this.ctx.storage.sql.exec("DELETE FROM updates");
    this.blobs.delete("snapshot");
    this.setMeta("updateBytes", "0");
    this.setMeta("checkpoints", "[]");
    this.setMeta("lastTrimAt", "");
    this.pending = [];
    this.pendingBytes = 0;
    this.setMeta("postReset", "1");
  }

  private ensureEph(): EphemeralStore {
    if (!this.eph) this.eph = new EphemeralStore(30_000);
    return this.eph;
  }

  private scheduleFlush(): void {
    if (this.flushTimer) return;
    this.flushTimer = setTimeout(() => {
      this.flushTimer = undefined;
      this.flush().catch((e) => {
        console.error("debounced flush failed", `room=${this.getMeta("chatId") ?? "?"}`, String(e));
        this.escalateWasmPoisoning(e);
      });
    }, DO_FLUSH_MS);
  }

  private async flush(): Promise<void> {
    if (this.flushTimer) {
      clearTimeout(this.flushTimer);
      this.flushTimer = undefined;
    }
    if (this.pending.length === 0) return;
    const now = Date.now();
    for (const update of this.pending) {
      appendUpdateRow(this.ctx.storage.sql, update, now);
    }
    const logBytes = Number(this.getMeta("updateBytes") ?? "0") + this.pendingBytes;
    this.setMeta("updateBytes", String(logBytes));
    this.pending = [];
    this.pendingBytes = 0;
    if (logBytes > COMPACT_LOG_BYTES) {
      await this.foldLog();
      return;
    }
    const rows = [...this.ctx.storage.sql.exec("SELECT COUNT(*) AS n FROM updates")][0]?.n as
      | number
      | undefined;
    if ((rows ?? 0) > COMPACT_LOG_ROWS) await this.foldLog();
  }

  private async foldLog(): Promise<void> {
    const doc = await this.ensureDoc();
    if (await this.trimHistoryIfDue(doc, Date.now())) return;
    const live = await this.ensureDoc();
    this.blobs.put("snapshot", live.export({ mode: "snapshot" }));
    this.ctx.storage.sql.exec("DELETE FROM updates");
    this.setMeta("updateBytes", "0");
  }

  private async trimHistoryIfDue(doc: LoroDoc, now: number): Promise<boolean> {
    const checkpoints = JSON.parse(this.getMeta("checkpoints") ?? "[]") as FrontierCheckpoint[];
    const cutoff = checkpoints.filter((c) => now - c.at >= RETAIN_MS).pop();
    let frontiers: { peer: `${number}`; counter: number }[];
    if (cutoff && this.getMeta("lastTrimAt") !== String(cutoff.at)) {
      frontiers = cutoff.frontiers.map((f) => ({ peer: f.peer as `${number}`, counter: f.counter }));
    } else if (
      (this.blobs.get("snapshot")?.length ?? 0) + Number(this.getMeta("updateBytes") ?? "0") >
      TRIM_FORCE_BYTES
    ) {
      if (/^ws\d+\//.test(this.getMeta("chatId") ?? "")) {
        const aged = checkpoints.filter((c) => now - c.at >= DAY_MS).pop();
        if (!aged) return false;
        frontiers = aged.frontiers.map((f) => ({ peer: f.peer as `${number}`, counter: f.counter }));
      } else {
        frontiers = doc.frontiers().map((f) => ({ peer: String(f.peer) as `${number}`, counter: f.counter }));
      }
    } else {
      return false;
    }
    try {
      const shallow = doc.export({
        mode: "shallow-snapshot",
        frontiers
      });
      this.blobs.put("snapshot", shallow);
      this.ctx.storage.sql.exec("DELETE FROM updates");
      this.setMeta("updateBytes", "0");
      this.setMeta("lastTrimAt", String(cutoff?.at ?? now));
      await this.ctx.storage.sync();
      const fresh = new LoroDoc();
      fresh.import(shallow);
      const old = this.doc;
      this.doc = fresh;
      if (old && old !== fresh && isLive(old)) old.free();
      if (doc !== fresh && doc !== old && isLive(doc)) doc.free();
      return true;
    } catch {
      return false;
    }
  }

  async alarm(): Promise<void> {
    if (isPurged(this.ctx.storage.sql)) return;
    await this.flush();
    if (this.getMeta("backupDirty") !== "1") return;
    const doc = await this.ensureDoc();
    const now = Date.now();

    const checkpoints = JSON.parse(this.getMeta("checkpoints") ?? "[]") as FrontierCheckpoint[];
    checkpoints.push({
      at: now,
      frontiers: doc.frontiers().map((f) => ({ peer: String(f.peer), counter: f.counter }))
    });
    while (checkpoints.length > MAX_CHECKPOINTS) checkpoints.shift();

    this.setMeta("checkpoints", JSON.stringify(checkpoints));
    await this.trimHistoryIfDue(doc, now);

    const chatId = this.getMeta("chatId");
    if (chatId && this.getMeta("postReset") !== "1") {
      const current = await this.ensureDoc();
      const prevVV = this.getMeta("backupVV");
      let advances = true;
      if (prevVV) {
        let prev: VersionVector | undefined;
        let cur: VersionVector | undefined;
        try {
          prev = VersionVector.decode(Uint8Array.from(atob(prevVV), (c) => c.charCodeAt(0)));
          cur = current.version();
          const cmp = cur.compare(prev);
          advances = cmp !== undefined && cmp >= 0;
        } catch {
        } finally {
          prev?.free();
          cur?.free();
        }
      }
      if (advances) {
        const snapshot = current.export({ mode: "snapshot" });
        const vv = current.version();
        let vvB64: string;
        try {
          vvB64 = btoa(String.fromCharCode(...vv.encode()));
        } finally {
          vv.free();
        }
        await this.env.BLOBS.put(`backup/${chatId}/latest.loro`, snapshot);
        this.setMeta("backupVV", vvB64);
        this.setMeta("backupDirty", "0");
      }
    }
  }

  private markActivity(): void {
    void this.ctx.storage.getAlarm().then((existing) => {
      if (existing === null) void this.ctx.storage.setAlarm(Date.now() + DAY_MS);
    });
  }

  private async currentTail(): Promise<unknown> {
    await this.flush();
    if (this.getMeta("tailDirty") !== "1") {
      const cached = getJsonBlob<unknown>(this.blobs, "tail");
      if (cached !== undefined) return cached;
    }
    const doc = await this.ensureDoc();
    const tail = materializeTail(doc, Date.now());
    putJsonBlob(this.blobs, "tail", tail);
    this.setMeta("tailDirty", "0");
    return tail;
  }

  private send(ws: WebSocket, message: ProtocolMessage): boolean {
    const bytes = encode(message);
    try {
      ws.send(bytes);
      return true;
    } catch {
      return false;
    }
  }

  private sendUpdates(ws: WebSocket, crdt: CrdtType, roomId: string, updates: Uint8Array[]): boolean {
    let ok = true;
    let batch: Uint8Array[] = [];
    let batchBytes = 0;
    const flushBatch = () => {
      if (batch.length === 0) return;
      ok =
        this.send(ws, {
          type: MessageType.DocUpdate,
          crdt,
          roomId,
          updates: batch,
          batchId: this.newBatchId()
        }) && ok;
      batch = [];
      batchBytes = 0;
    };
    for (const u of updates) {
      if (u.length > FRAGMENT_BYTES) continue;
      if (batchBytes + u.length > FRAGMENT_BYTES) flushBatch();
      batch.push(u);
      batchBytes += u.length;
    }
    flushBatch();
    for (const update of updates) {
      if (update.length <= FRAGMENT_BYTES) continue;
      const batchId = this.newBatchId();
      const fragmentCount = Math.ceil(update.length / FRAGMENT_BYTES);
      ok =
        this.send(ws, {
          type: MessageType.DocUpdateFragmentHeader,
          crdt,
          roomId,
          batchId,
          fragmentCount,
          totalSizeBytes: update.length
        }) && ok;
      for (let i = 0; i < fragmentCount; i++) {
        ok =
          this.send(ws, {
            type: MessageType.DocUpdateFragment,
            crdt,
            roomId,
            batchId,
            index: i,
            fragment: update.subarray(
              i * FRAGMENT_BYTES,
              Math.min((i + 1) * FRAGMENT_BYTES, update.length)
            )
          }) && ok;
      }
    }
    return ok;
  }

  private relay(from: WebSocket, crdt: CrdtType, roomId: string, updates: Uint8Array[]): void {
    for (const ws of this.ctx.getWebSockets()) {
      if (ws === from) continue;
      const state = ws.deserializeAttachment() as SocketState | null;
      if (!state?.rooms.includes(crdt)) continue;
      if (!this.sendUpdates(ws, crdt, roomId, updates)) {
        console.warn(
          "relay send failed; closing socket",
          `room=${this.getMeta("chatId") ?? "?"}`,
          `device=${state.deviceId ?? "unattributed"}`
        );
        try {
          ws.close(1011, "broadcast delivery failed");
        } catch {
        }
      }
    }
  }

  private ack(
    ws: WebSocket,
    message: { crdt: CrdtType; roomId: string; batchId?: `0x${string}` },
    status: UpdateStatusCode,
    refId?: `0x${string}`
  ): void {
    this.send(ws, {
      type: MessageType.Ack,
      crdt: message.crdt,
      roomId: message.roomId,
      refId: refId ?? message.batchId ?? "0x0000000000000000",
      status
    });
  }

  private newBatchId(): `0x${string}` {
    const bytes = new Uint8Array(8);
    crypto.getRandomValues(bytes);
    return bytesToHex(bytes);
  }
}

const json = (value: unknown, status = 200): Response =>
  new Response(JSON.stringify(value), {
    status,
    headers: { "content-type": "application/json" }
  });
