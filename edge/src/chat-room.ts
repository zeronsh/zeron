import { createBlobStore, type BlobStore } from "./blobs";
import { textDecoder, textEncoder } from "./blobs";
import { readCapped } from "./read-capped";
import { isPurged, PURGE_PATH, purgedResponse, wipeRoom } from "./room-purge";
import {
  appendRow,
  CHECKPOINT_BLOB,
  commitCheckpoint,
  commitStagedCheckpoint,
  ensureChatLog,
  flushHeadSeq,
  FRONTIER_BLOB,
  getMeta,
  headSeq,
  logStats,
  MAX_ROW_BYTES,
  rowsAfter,
  seqFloor,
  setMeta,
  stagedCheckpointBlob
} from "./chat-log";
import { decodeFrame, encodeFrame, FRAME, RELAY_FRAME_TYPES } from "./chat-frames";
import {
  decodeVersion, drainQueueIntoRows, enqueueRow, ensureRelayQueue, hasRelayQueue, markDelivered,
  markDeliveredByOthers, queueHolds, queueLength, queueRows, versionIncludes
} from "./chat-relay";
import { AUTH_ORG_HEADER, AUTH_USER_HEADER, type Env } from "./env";
import { callOrgRoom } from "./org-room";
import {
  isHostKind,
  isOrgShareRole,
  isPresenceState,
  isShareMemberRole,
  type AclSyncPayload,
  type HostKind,
  type OrgShareRole,
  type PresenceMember,
  type PresenceState,
  type ResolvedChatAccess,
  type SessionComment,
  type ShareMemberRole,
  type ShareRole
} from "./share-types";
import { RUNNER_DROP_PATH, admittedRunner, applyDrop, parseDrop, revoked, runnerDroppedKey, type RunnerDrop } from "./runner-revocation";
import {
  ensureChatWakes, finishChatWake, MAX_WAKE_ATTEMPTS, PERMANENT_WAKE_REJECTIONS,
  pendingChatWake, queueChatWake, retryChatWake, validWakeRoute
} from "./chat-wakes";

const DAY_MS = 24 * 60 * 60 * 1000;
const MAX_FRAME_BYTES = MAX_ROW_BYTES + 8192;
const MAX_SIDECAR_BYTES = 4 * 1024 * 1024;
const MAX_COMMENT_BYTES = 16 * 1024;
const MAX_COMMENT_MENTIONS = 100;
const COMMENT_ID_RE = /^[A-Za-z0-9_-]{1,128}$/;
const USER_ID_RE = /^[A-Za-z0-9_.:-]{1,128}$/;
export const MAX_CHECKPOINT_BYTES = 32 * 1024 * 1024;
export const MAX_CHECKPOINT_PART_BYTES = 8 * 1024 * 1024;
export const MAX_STAGED_CHECKPOINT_BYTES = 256 * 1024 * 1024;
const BACKUP_INLINE_CHECKPOINT_BYTES = 8 * 1024 * 1024;
const PRESENCE_TTL_MS = 30_000;
const QUOTA_WINDOW_MS = 60_000;
const QUOTA_MAX_PUSHES = 300;
const QUOTA_MAX_BYTES = 8 * 1024 * 1024;
const BOOKKEEPING_FLUSH_MS = 5 * 60_000;
const RELAY_QUOTA_MAX_FRAMES = 6000;
const RELAY_QUOTA_MAX_BYTES = 256 * 1024 * 1024;
const LEGACY_READ_SIGNAL_MS = 30_000;
const LEGACY_READ_TTL_MS = 2 * 60_000;
const MAX_DELIVERED_IDS = 100;
const HOST_WAKE_MIN_MS = 60_000;
const RELAY_DIRTY = "relayDirty";
const STAGED_UPLOADS_META = "stagedUploads";
const STAGED_UPLOAD_TTL_MS = 15 * 60_000;
const MAX_STAGED_UPLOADS = 8;
const ACL_STATE_META = "aclState";

interface CachedAclState {
  orgId: string;
  rootChatId: string;
  ownerUserId: string;
  hostKind: HostKind;
  orgRole: OrgShareRole;
  frozen: boolean;
  aclVersion: number;
  deleted: boolean;
  revokedUserIds?: string[];
}

interface CallerAccess {
  role: ShareRole;
  frozen: boolean;
  isShared: boolean;
  orgId?: string;
  ownerUserId: string;
  isOrgAdmin: boolean;
}

interface CommentRow {
  seq: number;
  id: string;
  chat_id: string;
  author_user_id: string;
  body: string;
  reply_to_message_id: string | null;
  mentions_json: string;
  created_at: number;
  edited_at: number | null;
  deleted_at: number | null;
}

interface SocketState {
  userId: string;
  device: string;
  ready?: boolean;
  chatId?: string;
  hostDevice?: string;
  relay?: boolean;
  orgId?: string;
  runner?: RunnerDrop;
  role?: ShareRole;
  frozen?: boolean;
  isShared?: boolean;
  isOrgAdmin?: boolean;
}

interface PushOutcome {
  ok: number;
  rejected: number;
  lastOkAt: number;
}

interface QuotaWindow {
  since: number;
  pushes: number;
  bytes: number;
}

export class ChatRoom implements DurableObject {
  private readonly ctx: DurableObjectState;
  private readonly env: Env;
  private readonly blobs: BlobStore;
  private readonly presence = new Map<string, number>();
  private readonly presenceMembers = new Map<string, PresenceMember>();
  private readonly presenceAnnounced = new Set<WebSocket>();
  private readonly quotas = new Map<string, QuotaWindow>();
  private readonly unflushedOutcomes = new Map<string, PushOutcome>();
  private flushAt?: number;
  private alarmAt?: number | null;
  private alarmEpoch = 0;
  private roomGeneration = 0;
  private backupDueAt?: number | null;
  private wakeNextAt?: number | null;
  private stagedUploadExpiry?: number;
  private wakeFlight?: Promise<void>;
  private readonly relayQuotas = new Map<string, QuotaWindow>();
  private relayQueueReady = false;
  private legacyReadAt = 0;
  private legacySignaledAt = 0;
  private hostWokenAt = 0;
  private relayDirtyMarked = false;
  private staleQueueChecked = false;

  constructor(ctx: DurableObjectState, env: Env) {
    this.ctx = ctx;
    this.env = env;
    ensureChatLog(ctx.storage.sql);
    ensureChatWakes(ctx.storage.sql);
    ensureChatMultiplayer(ctx.storage.sql);
    this.blobs = createBlobStore(ctx.storage.sql);
    ctx.setWebSocketAutoResponse(new WebSocketRequestResponsePair("ping", "pong"));
  }

  async fetch(request: Request): Promise<Response> {
    const url = new URL(request.url);
    const userId = request.headers.get(AUTH_USER_HEADER);
    if (!userId) return json({ error: "unauthenticated" }, 401);

    const sql = this.ctx.storage.sql;
    if (isPurged(sql)) return url.pathname === PURGE_PATH ? json({ ok: true }) : purgedResponse();
    const owner = getMeta(sql, "owner");

    if (url.pathname === PURGE_PATH && request.method === "POST") {
      if (owner && owner !== userId) return json({ error: "forbidden" }, 403);
      this.roomGeneration += 1;
      const prefix = `backup/chat2/${this.ctx.id.toString()}`;
      await this.env.BLOBS.delete([`${prefix}/latest.json`, `${prefix}/checkpoint.bin`]);
      await wipeRoom(this.ctx);
      this.relayQueueReady = false;
      this.relayDirtyMarked = false;
      this.staleQueueChecked = false;
      this.unflushedOutcomes.clear();
      this.presence.clear();
      this.presenceMembers.clear();
      this.presenceAnnounced.clear();
      this.flushAt = undefined;
      this.alarmEpoch += 1;
      this.alarmAt = null;
      this.backupDueAt = null;
      this.wakeNextAt = null;
      this.stagedUploadExpiry = Infinity;
      return json({ ok: true });
    }

    if (url.pathname === "/acl-owner" && request.method === "GET") {
      return json({ owner: owner ?? null });
    }

    if (url.pathname === "/acl-sync" && request.method === "POST") {
      return this.handleAclSync(request);
    }

    if (url.pathname === RUNNER_DROP_PATH && request.method === "POST") {
      if (owner && owner !== userId) return json({ error: "forbidden" }, 403);
      const drop = parseDrop(await request.json().catch(() => null));
      if (!drop) return json({ error: "bad_request" }, 400);
      const closed = applyDrop(
        drop,
        { get: (key) => getMeta(sql, key), set: (key, value) => setMeta(sql, key, value) },
        this.ctx.getWebSockets(),
        (socket) => (socket.deserializeAttachment() as SocketState | null)?.runner
      );
      return json({ closed });
    }

    const requestChatId = url.searchParams.get("chatId") ?? getMeta(sql, "chatId") ?? "";
    const resolved = await this.resolveCallerAccess(
      userId,
      request.headers.get(AUTH_ORG_HEADER) ?? undefined,
      requestChatId,
      url.pathname === "/ws"
    );
    if (resolved.denied) return resolved.denied;
    const access = resolved.access;
    if (requestChatId && !getMeta(sql, "chatId")) setMeta(sql, "chatId", requestChatId);

    if (url.pathname === "/ws") {
      const runner = admittedRunner(request);
      if (runner && revoked(runner, getMeta(sql, runnerDroppedKey(runner.device)))) return json({ error: "forbidden" }, 403);
      const device = url.searchParams.get("device") ?? "";
      const chatId = requestChatId;
      const hint = url.searchParams.get("hostDevice") ?? "";
      const hostDevice = hint && validWakeRoute(chatId, hint) ? hint : "";
      const pair = new WebSocketPair();
      this.ctx.acceptWebSocket(pair[1]);
      const state: SocketState = {
        userId,
        device,
        chatId,
        hostDevice,
        role: access.role,
        frozen: access.frozen,
        isShared: access.isShared,
        isOrgAdmin: access.isOrgAdmin,
        ...(runner ? { runner } : {}),
        ...(access.orgId ? { orgId: access.orgId } : {})
      };
      pair[1].serializeAttachment(state);
      return new Response(null, { status: 101, webSocket: pair[0] });
    }

    if (url.pathname === "/comments") {
      if (request.method === "GET") return this.handleGetCommentsHttp(url);
      if (request.method === "POST") return this.handlePostCommentHttp(request, access, requestChatId);
    }

    const commentMatch = url.pathname.match(/^\/comments\/([A-Za-z0-9_-]{1,128})$/);
    if (commentMatch) {
      const commentId = commentMatch[1]!;
      if (request.method === "PATCH") return this.handlePatchCommentHttp(request, commentId, access);
      if (request.method === "DELETE") return this.handleDeleteCommentHttp(request, commentId, access);
    }

    const readOnly = this.isAccessReadOnly(access);

    if (
      (url.pathname === "/checkpoint" || url.pathname === "/checkpoint-upload-commit")
      && request.method === "POST"
    ) {
      if (readOnly) return json({ error: "forbidden", message: "Read-only session access." }, 403);
      const seqCovered = Number(url.searchParams.get("seqCovered") ?? "");
      if (!Number.isInteger(seqCovered) || seqCovered < 0) {
        return json({ error: "bad_seq_covered" }, 400);
      }
      const frontier = decodeBase64(request.headers.get("x-chat2-frontier") ?? "");
      if (frontier === undefined) return json({ error: "bad_frontier" }, 400);
      if (frontier.byteLength === 0 && seqCovered > 0) {
        return json({ error: "bad_frontier", message: "empty frontier on a content checkpoint" }, 400);
      }
      const versionedCommit = url.pathname === "/checkpoint-upload-commit";
      const relayEra = url.searchParams.get("atFloor") === "1";
      const staged = url.searchParams.get("staged");
      let outcome: ReturnType<typeof commitCheckpoint>;
      if (versionedCommit || staged !== null) {
        const size = Number(staged ?? "");
        if (!Number.isSafeInteger(size) || size <= 0) return json({ error: "bad_staged" }, 400);
        const uploadParam = url.searchParams.get("upload");
        if (versionedCommit && uploadParam === null) return json({ error: "bad_upload" }, 400);
        const stagedBlob = stagedCheckpointBlob(uploadParam);
        if (!stagedBlob) return json({ error: "bad_upload" }, 400);
        const isolated = uploadParam !== null;
        if (!this.checkpointMovesForward(frontier)) {
          if (isolated) {
            this.dropStagedUpload(stagedBlob);
            await this.syncStagedUploadAlarm();
          }
          return json({ error: "stale" }, 409);
        }
        const atFloor = this.relayEnabled() && relayEra;
        const covered = atFloor ? seqFloor(sql) : seqCovered;
        outcome = commitStagedCheckpoint(sql, this.blobs, covered, frontier, size, Date.now(), stagedBlob);
        if (outcome.ok) {
          this.finishStagedUpload(stagedBlob);
        } else if (isolated && (outcome.error === "floor_regression" || outcome.error === "ahead_of_head")) {
          this.dropStagedUpload(stagedBlob);
          await this.syncStagedUploadAlarm();
        }
      } else {
        const body = await readCapped(request, MAX_CHECKPOINT_BYTES);
        if (!body) return json({ error: "too_large" }, 413);
        if (!this.checkpointMovesForward(frontier)) {
          return json({ error: "stale" }, 409);
        }
        const atFloor = this.relayEnabled() && relayEra;
        const covered = atFloor ? seqFloor(sql) : seqCovered;
        outcome = commitCheckpoint(sql, this.blobs, covered, frontier, body, Date.now());
      }
      if (!outcome.ok) return json({ error: outcome.error }, 409);
      await this.markBackupDirty();
      if (versionedCommit || staged !== null) await this.syncStagedUploadAlarm();
      const atFloor = this.relayEnabled() && relayEra;
      if (relayEra && url.searchParams.get("heal") === "1") this.healed();
      else if (url.searchParams.get("notify") === "1") {
        this.resyncSockets(url.searchParams.get("device") ?? undefined);
      } else if (atFloor) this.resyncLegacySockets();
      return json({ ok: true, seqFloor: outcome.seqFloor, pruned: outcome.pruned });
    }

    if (
      (url.pathname === "/checkpoint-part" || url.pathname === "/checkpoint-upload-part")
      && request.method === "POST"
    ) {
      if (readOnly) return json({ error: "forbidden", message: "Read-only session access." }, 403);
      const offset = Number(url.searchParams.get("offset") ?? "");
      if (!Number.isSafeInteger(offset) || offset < 0) return json({ error: "bad_offset" }, 400);
      const uploadParam = url.searchParams.get("upload");
      if (url.pathname === "/checkpoint-upload-part" && uploadParam === null) {
        return json({ error: "bad_upload" }, 400);
      }
      const stagedBlob = stagedCheckpointBlob(uploadParam);
      if (!stagedBlob) return json({ error: "bad_upload" }, 400);
      const body = await readCapped(request, MAX_CHECKPOINT_PART_BYTES);
      if (!body) return json({ error: "too_large" }, 413);
      if (body.byteLength === 0) return json({ error: "empty" }, 400);
      const now = Date.now();
      const uploads = this.loadStagedUploads();
      const pruned = this.pruneExpiredStagedUploads(uploads, now);
      if (offset === 0) {
        if (!(stagedBlob in uploads)) {
          this.evictExcessStagedUploads(uploads);
        }
        this.blobs.delete(stagedBlob);
      }
      const staged = this.blobs.size(stagedBlob) ?? 0;
      if (offset !== staged) {
        if (pruned) {
          this.saveStagedUploads(uploads);
          await this.syncStagedUploadAlarm();
        }
        return json({ error: "offset", staged }, 409);
      }
      if (staged + body.byteLength > MAX_STAGED_CHECKPOINT_BYTES) {
        this.blobs.delete(stagedBlob);
        delete uploads[stagedBlob];
        this.saveStagedUploads(uploads);
        await this.syncStagedUploadAlarm();
        return json({ error: "too_large" }, 413);
      }
      this.blobs.append(stagedBlob, body);
      uploads[stagedBlob] = now;
      this.saveStagedUploads(uploads);
      await this.syncStagedUploadAlarm();
      return json({
        ok: true,
        staged: staged + body.byteLength,
        ...(uploadParam !== null ? { upload: uploadParam } : {})
      });
    }

    if (url.pathname === "/checkpoint" && request.method === "GET") {
      const size = this.blobs.size(CHECKPOINT_BLOB);
      if (size === undefined) return json({ error: "not_found" }, 404);
      const rev = this.currentCheckpointRev(size);
      const etag = `"${rev}"`;
      const ifRange = request.headers.get("if-range")?.trim();
      const bareRangeSafe = getMeta(sql, "checkpointSameSeqReplaced") !== "1";
      const rangeAllowed = ifRange !== undefined ? ifRange === etag : bareRangeSafe;
      const range = rangeAllowed ? parseRangeStart(request.headers.get("range")) : null;
      if (range !== null && range >= size) {
        return new Response(null, {
          status: 416,
          headers: { "content-range": `bytes */${size}`, etag }
        });
      }
      const headers = new Headers({
        "content-type": "application/octet-stream",
        "content-length": String(size - (range ?? 0)),
        "accept-ranges": "bytes",
        etag,
        "x-chat2-checkpoint-seq": getMeta(sql, "checkpointSeq") ?? "0"
      });
      if (range !== null) {
        headers.set("content-range", `bytes ${range}-${size - 1}/${size}`);
      }
      const body = this.blobs
        .stream(CHECKPOINT_BLOB, range ?? 0, () => this.currentCheckpointRev() === rev)
        .pipeThrough(new FixedLengthStream(size - (range ?? 0)));
      return new Response(body, { status: range !== null ? 206 : 200, headers });
    }

    if (url.pathname === "/rows" && request.method === "GET") {
      const afterRaw = Number(url.searchParams.get("after") ?? "0");
      const after = Number.isInteger(afterRaw) && afterRaw >= 0 ? afterRaw : 0;
      const device = url.searchParams.get("device") ?? "";
      const exclude =
        url.searchParams.get("excludeOwn") === "1" && device !== "" ? device : undefined;
      if (url.searchParams.get("relay") !== "1" || url.searchParams.get("fallback") === "1") {
        this.noteLegacyRead(device);
        const orgId = request.headers.get(AUTH_ORG_HEADER);
        if (orgId && this.relayEnabled() && this.relayDirty()) {
          this.wakeAbsentHost({ userId, device, chatId: url.searchParams.get("chatId") ?? "", orgId });
        }
      } else {
        this.drainStaleQueue();
      }
      const stats = logStats(sql);
      const frontier = this.blobs.get(FRONTIER_BLOB) ?? new Uint8Array(0);
      const includeRole = Boolean(
        access.isShared || access.orgId || access.role !== "owner" || access.frozen
      );
      const frames: Uint8Array[] = [
        encodeFrame(
          FRAME.state,
          {
            headSeq: stats.headSeq,
            seqFloor: stats.seqFloor,
            checkpointSeq: stats.checkpointSeq,
            checkpointSize: stats.checkpointSize,
            rowCount: stats.rowCount,
            rowBytes: stats.rowBytes,
            ...(includeRole ? { role: access.role, frozen: access.frozen } : {})
          },
          frontier
        )
      ];
      const ROWS_BODY_CAP = 4 * 1024 * 1024;
      let bodyBytes = 0;
      let truncated = false;
      for (const row of rowsAfter(sql, after, exclude)) {
        const frame = encodeFrame(
          FRAME.row,
          { seq: row.seq, device: row.device, batchId: row.batchId },
          row.bytes
        );
        bodyBytes += 4 + frame.length;
        if (bodyBytes > ROWS_BODY_CAP) {
          truncated = true;
          break;
        }
        frames.push(frame);
      }
      if (!truncated) {
        frames.push(encodeFrame(FRAME.rowsDone, { headSeq: headSeq(sql) }));
      }
      const total = frames.reduce((n, f) => n + 4 + f.length, 0);
      const body = new Uint8Array(total);
      const view = new DataView(body.buffer);
      let off = 0;
      for (const f of frames) {
        view.setUint32(off, f.length, true);
        body.set(f, off + 4);
        off += 4 + f.length;
      }
      return new Response(body, {
        headers: { "content-type": "application/octet-stream" }
      });
    }

    if (url.pathname === "/rows" && request.method === "POST") {
      if (readOnly) return json({ error: "forbidden", message: "Read-only session access." }, 403);
      const device = url.searchParams.get("device") ?? "";
      const batchId = url.searchParams.get("batchId") ?? "";
      const chatId = url.searchParams.get("chatId") ?? "";
      const hint = url.searchParams.get("hostDevice") ?? "";
      const hostDevice = hint && validWakeRoute(chatId, hint) ? hint : "";
      if (batchId === "" || batchId.length > 128) {
        this.recordPush(device, false);
        return json({ error: "bad_push" }, 400);
      }
      const declared = Number(request.headers.get("content-length") ?? "0");
      if (declared > MAX_ROW_BYTES + 4096) {
        this.recordPush(device, false);
        return json({ error: "too_large" }, 413);
      }
      const payload = new Uint8Array(await request.arrayBuffer());
      if (!this.admitQuota(device, payload.byteLength)) {
        this.recordPush(device, false);
        return json({ error: "quota" }, 429);
      }
      const outcome = await this.acceptRow(device, batchId, payload, userId, chatId, hostDevice);
      if (!outcome.ok) {
        this.recordPush(device, false);
        return json({ error: outcome.error }, outcome.error === "too_large" ? 413 : 400);
      }
      this.recordPush(device, true);
      if (!outcome.dup) {
        for (const socket of this.ctx.getWebSockets()) {
          const socketState = socket.deserializeAttachment() as SocketState | null;
          if (!socketState?.ready) continue;
          send(socket, FRAME.row, { seq: outcome.seq, device, batchId }, payload);
        }
      }
      return json({ batchId, seq: outcome.seq, dup: outcome.dup });
    }

    if ((url.pathname === "/tail" || url.pathname === "/diff") && request.method === "PUT") {
      if (readOnly) return json({ error: "forbidden", message: "Read-only session access." }, 403);
      const name = url.pathname === "/tail" ? "sidecar-tail" : "sidecar-diff";
      const body = new Uint8Array(await request.arrayBuffer());
      if (body.byteLength > MAX_SIDECAR_BYTES) return json({ error: "too_large" }, 413);
      this.blobs.put(name, body);
      setMeta(sql, `${name}-type`, request.headers.get("content-type") ?? "application/json");
      return json({ ok: true, bytes: body.byteLength });
    }

    if ((url.pathname === "/tail" || url.pathname === "/diff") && request.method === "GET") {
      const name = url.pathname === "/tail" ? "sidecar-tail" : "sidecar-diff";
      const bytes = this.blobs.get(name);
      if (!bytes) return json({ error: "not_found" }, 404);
      return new Response(bytes, {
        headers: {
          "content-type": getMeta(sql, `${name}-type`) ?? "application/json",
          "content-length": String(bytes.byteLength)
        }
      });
    }

    if (url.pathname === "/stats" && request.method === "GET") {
      this.sweepPresence();
      return json({
        ...logStats(sql),
        ...(this.relayEnabled()
          ? { relayQueue: queueLength(this.relaySql()), relayDirty: this.relayDirty() }
          : {}),
        connectedSockets: this.ctx.getWebSockets().length,
        presence: Object.fromEntries(this.presence),
        ...(this.presenceMembers.size > 0 ? { presenceMembers: [...this.presenceMembers.values()] } : {}),
        pushOutcomes: this.mergedOutcomes(),
        lastBackupSeq: Number(getMeta(sql, "backupSeq") ?? "0")
      });
    }

    if (url.pathname === "/reset" && request.method === "POST") {
      if (readOnly || access.role !== "owner") {
        return json({ error: "forbidden", message: "Only the session owner can reset." }, 403);
      }
      const savedAcl = getMeta(sql, ACL_STATE_META);
      const savedOwner = getMeta(sql, "owner");
      const savedChatId = getMeta(sql, "chatId");
      this.ctx.storage.transactionSync(() => {
        const prevCheckpointSeq =
          this.blobs.size(CHECKPOINT_BLOB) !== undefined ? getMeta(sql, "checkpointSeq") : undefined;
        const existingResetSeq = getMeta(sql, "resetCheckpointSeq");
        const nextResetSeq =
          prevCheckpointSeq !== undefined && existingResetSeq !== undefined
            ? String(Math.max(Number(prevCheckpointSeq), Number(existingResetSeq)))
            : prevCheckpointSeq ?? existingResetSeq;
        sql.exec("DELETE FROM rows");
        sql.exec("DELETE FROM meta");
        sql.exec("DELETE FROM blobs");
        sql.exec("DELETE FROM chat_wake");
        sql.exec("DROP TABLE IF EXISTS relay_queue");
        if (nextResetSeq !== undefined) setMeta(sql, "resetCheckpointSeq", nextResetSeq);
        if (savedAcl !== undefined) {
          setMeta(sql, ACL_STATE_META, savedAcl);
          if (savedOwner !== undefined) setMeta(sql, "owner", savedOwner);
          if (savedChatId !== undefined) setMeta(sql, "chatId", savedChatId);
        }
      });
      this.relayQueueReady = false;
      this.relayDirtyMarked = false;
      this.staleQueueChecked = false;
      this.unflushedOutcomes.clear();
      this.presence.clear();
      this.presenceMembers.clear();
      this.presenceAnnounced.clear();
      this.flushAt = undefined;
      this.roomGeneration += 1;
      this.backupDueAt = null;
      this.wakeNextAt = null;
      this.stagedUploadExpiry = Infinity;
      const epoch = ++this.alarmEpoch;
      try {
        await this.ctx.storage.deleteAlarm();
        this.alarmAt = this.alarmEpoch === epoch ? null : undefined;
      } catch (err) {
        this.alarmAt = undefined;
        throw err;
      }
      for (const ws of this.ctx.getWebSockets()) {
        try {
          ws.close(4410, "chat room reset");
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
    if (typeof message === "string") {
      ws.close(1003, "binary frames only");
      return;
    }
    if (message.byteLength > MAX_FRAME_BYTES) {
      ws.close(1009, "frame too large");
      return;
    }
    const frame = decodeFrame(new Uint8Array(message));
    const state = ws.deserializeAttachment() as SocketState;
    const readOnly = this.isSocketReadOnly(state);
    if (
      frame &&
      readOnly &&
      (frame.type === FRAME.push || RELAY_FRAME_TYPES.has(frame.type))
    ) {
      const batchId = typeof frame.header.batchId === "string" ? frame.header.batchId : undefined;
      send(ws, FRAME.error, {
        code: "read_only",
        message: state.frozen ? "Session is frozen (read-only)." : "Viewers have read-only access.",
        ...(batchId ? { batchId } : {})
      });
      return;
    }
    if (frame && state.relay && !this.relayEnabled()) {
      ws.close(1012, "relay layer off");
      return;
    }
    if (!frame || (RELAY_FRAME_TYPES.has(frame.type) && !this.relayEnabled())) {
      send(ws, FRAME.error, { code: "bad_frame", message: "malformed frame" });
      return;
    }
    switch (frame.type) {
      case FRAME.hello:
        this.handleHello(ws, state, frame.header);
        return;
      case FRAME.rowsReq:
        this.handleRowsReq(ws, state, frame.header);
        return;
      case FRAME.push:
        await this.handlePush(ws, state, frame.header, frame.payload);
        return;
      case FRAME.presence:
        this.handlePresence(ws, state, frame.header, frame.payload);
        return;
      case FRAME.probe:
        send(ws, FRAME.probeOk, { headSeq: headSeq(this.ctx.storage.sql) });
        return;
      case FRAME.commentPost:
        await this.handleCommentPostWs(ws, state, frame.header, frame.payload);
        return;
      case FRAME.commentsSync:
        this.handleCommentsSyncWs(ws, state, frame.header);
        return;
      case FRAME.relay:
      case FRAME.announce:
      case FRAME.syncReq:
      case FRAME.syncData:
        this.handleRelayFrame(ws, state, frame.type, frame.header, frame.payload);
        return;
      case FRAME.enqueue:
        await this.handleEnqueue(ws, state, frame.header, frame.payload);
        return;
      case FRAME.queueReq:
        this.handleQueueReq(ws, state);
        return;
      case FRAME.queueDone:
        send(ws, FRAME.error, { code: "bad_frame", message: `unexpected type ${frame.type}` });
        return;
      case FRAME.delivered:
        await this.handleDelivered(state, frame.header);
        return;
      default:
        send(ws, FRAME.error, { code: "bad_frame", message: `unexpected type ${frame.type}` });
    }
  }

  async webSocketClose(ws: WebSocket): Promise<void> {
    if (this.presenceAnnounced.delete(ws)) {
      const state = ws.deserializeAttachment() as SocketState | null;
      if (state?.ready && state.device) {
        const key = `${state.userId}:${state.device}`;
        this.presenceMembers.delete(key);
        const at = Date.now();
        const role: ShareRole = state.role ?? "owner";
        for (const socket of this.ctx.getWebSockets()) {
          if (socket === ws) continue;
          const peer = socket.deserializeAttachment() as SocketState | null;
          if (!peer?.ready) continue;
          send(socket, FRAME.presence, {
            userId: state.userId,
            device: state.device,
            state: "left",
            role,
            at
          });
        }
      }
    }
  }

  async webSocketError(ws: WebSocket): Promise<void> {
    await this.webSocketClose(ws);
  }

  private handleHello(ws: WebSocket, state: SocketState, header: Record<string, unknown>): void {
    if (typeof header.device === "string" && header.device.length > 0) {
      state.device = header.device;
    }
    state.ready = true;
    const readOnly = this.isSocketReadOnly(state);
    const layer = this.relayEnabled();
    state.relay = !readOnly && layer && header.relay === 1;
    if (!state.relay) delete state.relay;
    ws.serializeAttachment(state);
    if (state.relay && header.relaying === 1) this.markRelayDirty();
    if (!readOnly && layer && !state.relay) {
      this.drainQueueForLegacy();
      this.signalLegacyPeer(state.device);
    } else if (!layer) {
      this.drainStaleQueue();
    }
    if (!readOnly && !state.relay) this.drainForLegacyHost(state);
    if (!readOnly && layer && (header.gen === 3 || this.relayDirty())) this.wakeAbsentHost(state);
    const sql = this.ctx.storage.sql;
    const stats = logStats(sql);
    const frontier = this.blobs.get(FRONTIER_BLOB) ?? new Uint8Array(0);
    const includeRole = Boolean(
      state.isShared ||
        state.orgId ||
        (state.role && state.role !== "owner") ||
        state.frozen
    );
    send(
      ws,
      FRAME.state,
      {
        headSeq: stats.headSeq,
        seqFloor: stats.seqFloor,
        checkpointSeq: stats.checkpointSeq,
        checkpointSize: stats.checkpointSize,
        rowCount: stats.rowCount,
        rowBytes: stats.rowBytes,
        ...(includeRole ? { role: state.role ?? "owner", frozen: Boolean(state.frozen) } : {}),
        ...(state.relay
          ? {
              relay: 1,
              legacyPeers: this.legacyPeerCount(),
              ...(this.relayDirty() ? { relayDirty: 1 } : {})
            }
          : {})
      },
      frontier
    );
  }

  private relayEnabled(): boolean {
    const flag = this.env.CHAT_RELAY_LAYER ?? "";
    if (flag === "" || flag === "1") return flag === "1";
    const owner = getMeta(this.ctx.storage.sql, "owner");
    return !!owner && flag.split(",").some((id) => id.trim() === owner);
  }

  private relaySql(): SqlStorage {
    const sql = this.ctx.storage.sql;
    if (!this.relayQueueReady) {
      ensureRelayQueue(sql);
      this.relayQueueReady = true;
    }
    return sql;
  }

  private relaySockets(except?: WebSocket): Array<{ socket: WebSocket; device: string }> {
    const sockets: Array<{ socket: WebSocket; device: string }> = [];
    for (const socket of this.ctx.getWebSockets()) {
      if (socket === except) continue;
      const peer = socket.deserializeAttachment() as SocketState | null;
      if (peer?.ready && peer.relay) sockets.push({ socket, device: peer.device });
    }
    return sockets;
  }

  private legacyPeerCount(): number {
    let count = Date.now() - this.legacyReadAt < LEGACY_READ_TTL_MS ? 1 : 0;
    for (const socket of this.ctx.getWebSockets()) {
      const peer = socket.deserializeAttachment() as SocketState | null;
      if (peer?.ready && !peer.relay && !this.isSocketReadOnly(peer)) count += 1;
    }
    return count;
  }

  private signalLegacyPeer(device: string): void {
    for (const { socket } of this.relaySockets()) send(socket, FRAME.legacyPeer, { device });
  }

  private wakeAbsentHost(state: SocketState): void {
    const hint = state.hostDevice ?? "";
    if (hint) {
      this.wakeIfAbsent(state, hint);
      return;
    }
    if (state.relay || !state.orgId) return;
    this.ctx.waitUntil(
      this.chatHost(state).then(host => {
        if (host) this.wakeIfAbsent(state, host);
      })
    );
  }

  private wakeIfAbsent(state: SocketState, host: string): void {
    const chat = state.chatId ?? "";
    if (host === state.device || !validWakeRoute(chat, host)) return;
    const now = Date.now();
    if (now - this.hostWokenAt < HOST_WAKE_MIN_MS) return;
    for (const socket of this.ctx.getWebSockets()) {
      const peer = socket.deserializeAttachment() as SocketState | null;
      if (peer?.ready && peer.device === host) return;
    }
    this.hostWokenAt = now;
    const sql = this.ctx.storage.sql;
    const wakeUser = getMeta(sql, "owner") ?? state.userId;
    this.wakeNextAt = this.ctx.storage.transactionSync(() => queueChatWake(sql, chat, host, wakeUser, now));
    const alarm = this.scheduleAlarm();
    this.ctx.waitUntil(alarm ? alarm.then(() => this.flushWake()) : this.flushWake());
  }

  private relayDirty(): boolean {
    return getMeta(this.ctx.storage.sql, RELAY_DIRTY) === "1";
  }

  private markRelayDirty(): void {
    if (this.relayDirtyMarked) return;
    this.relayDirtyMarked = true;
    if (!this.relayDirty()) setMeta(this.ctx.storage.sql, RELAY_DIRTY, "1");
  }

  private healed(): void {
    this.relayDirtyMarked = false;
    this.ctx.storage.sql.exec("DELETE FROM meta WHERE key = ?", RELAY_DIRTY);
    if (this.relayEnabled()) {
      if (this.legacyPeerCount() > 0) this.drainQueueForLegacy();
    } else {
      this.staleQueueChecked = false;
      this.drainStaleQueue();
    }
    this.resyncLegacySockets();
  }

  private checkpointMovesForward(frontier: Uint8Array): boolean {
    const held = this.blobs.get(FRONTIER_BLOB);
    if (!held || held.byteLength === 0) return true;
    const next = decodeVersion(frontier);
    if (frontier.byteLength === 0 || next?.size === 0) return false;
    const previous = decodeVersion(held);
    if (!previous) return true;
    return next !== null && versionIncludes(next, previous);
  }

  private loadStagedUploads(): Record<string, number> {
    const raw = getMeta(this.ctx.storage.sql, STAGED_UPLOADS_META);
    if (!raw) return {};
    try {
      const parsed = JSON.parse(raw) as unknown;
      if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) return {};
      const out: Record<string, number> = {};
      for (const [blob, touchedAt] of Object.entries(parsed as Record<string, unknown>)) {
        if (typeof touchedAt === "number" && Number.isFinite(touchedAt)) out[blob] = touchedAt;
      }
      return out;
    } catch {
      return {};
    }
  }

  private saveStagedUploads(uploads: Record<string, number>): void {
    const values = Object.values(uploads);
    if (values.length === 0) {
      this.ctx.storage.sql.exec("DELETE FROM meta WHERE key = ?", STAGED_UPLOADS_META);
      this.stagedUploadExpiry = Infinity;
    } else {
      setMeta(this.ctx.storage.sql, STAGED_UPLOADS_META, JSON.stringify(uploads));
      let earliest = Infinity;
      for (const touchedAt of values) {
        const expiresAt = touchedAt + STAGED_UPLOAD_TTL_MS;
        if (expiresAt < earliest) earliest = expiresAt;
      }
      this.stagedUploadExpiry = earliest;
    }
  }

  private pruneExpiredStagedUploads(uploads: Record<string, number>, now: number): boolean {
    let changed = false;
    for (const [blob, touchedAt] of Object.entries(uploads)) {
      if (now - touchedAt >= STAGED_UPLOAD_TTL_MS) {
        this.blobs.delete(blob);
        delete uploads[blob];
        changed = true;
      }
    }
    return changed;
  }

  private sweepExpiredStagedUploads(): void {
    const uploads = this.loadStagedUploads();
    if (this.pruneExpiredStagedUploads(uploads, Date.now())) {
      this.saveStagedUploads(uploads);
    }
  }

  private nextStagedUploadExpiry(): number {
    if (this.stagedUploadExpiry !== undefined) return this.stagedUploadExpiry;
    const uploads = this.loadStagedUploads();
    let earliest = Infinity;
    for (const touchedAt of Object.values(uploads)) {
      const expiresAt = touchedAt + STAGED_UPLOAD_TTL_MS;
      if (expiresAt < earliest) earliest = expiresAt;
    }
    this.stagedUploadExpiry = earliest;
    return earliest;
  }

  private evictExcessStagedUploads(uploads: Record<string, number>): void {
    const entries = Object.entries(uploads).sort((a, b) => a[1] - b[1]);
    while (entries.length >= MAX_STAGED_UPLOADS) {
      const [oldest] = entries.shift()!;
      this.blobs.delete(oldest);
      delete uploads[oldest];
    }
  }

  private dropStagedUpload(blob: string): void {
    this.blobs.delete(blob);
    const uploads = this.loadStagedUploads();
    const had = blob in uploads;
    delete uploads[blob];
    const pruned = this.pruneExpiredStagedUploads(uploads, Date.now());
    if (had || pruned) this.saveStagedUploads(uploads);
  }

  private finishStagedUpload(blob: string): void {
    const uploads = this.loadStagedUploads();
    const had = blob in uploads;
    delete uploads[blob];
    const pruned = this.pruneExpiredStagedUploads(uploads, Date.now());
    if (had || pruned) this.saveStagedUploads(uploads);
  }

  private drainQueueForLegacy(): void {
    if (this.relayDirty()) return;
    const sql = this.relaySql();
    this.storeDrained(drainQueueIntoRows(sql, Date.now()));
  }

  private drainForLegacyHost(state: SocketState): void {
    if (!this.relayDirty() || !state.orgId) return;
    const sql = this.ctx.storage.sql;
    if (!hasRelayQueue(sql)) return;
    this.ctx.waitUntil(
      this.chatHost(state).then(host => {
        if (host !== state.device || !hasRelayQueue(sql)) return;
        this.storeDrained(drainQueueIntoRows(sql, Date.now()));
        if (!this.relayEnabled()) {
          sql.exec("DROP TABLE relay_queue");
          this.relayQueueReady = false;
        }
      })
    );
  }

  private drainStaleQueue(): void {
    if (this.relayEnabled() || this.staleQueueChecked) return;
    this.staleQueueChecked = true;
    const sql = this.ctx.storage.sql;
    if (!hasRelayQueue(sql) || this.relayDirty()) return;
    this.storeDrained(drainQueueIntoRows(sql, Date.now()));
    sql.exec("DROP TABLE relay_queue");
    this.relayQueueReady = false;
  }

  private storeDrained(rows: ReturnType<typeof drainQueueIntoRows>): void {
    if (rows.length === 0) return;
    if (this.env.CHAT_ROOM_WRITE_THROUGH === "1") flushHeadSeq(this.ctx.storage.sql);
    this.flushAt ??= Date.now() + BOOKKEEPING_FLUSH_MS;
    this.ctx.waitUntil(this.markBackupDirty());
    for (const socket of this.ctx.getWebSockets()) {
      const peer = socket.deserializeAttachment() as SocketState | null;
      if (!peer?.ready) continue;
      for (const row of rows) {
        send(socket, FRAME.row, { seq: row.seq, device: row.device, batchId: row.batchId }, row.bytes);
      }
    }
  }

  private resyncLegacySockets(): void {
    for (const socket of this.ctx.getWebSockets()) {
      const peer = socket.deserializeAttachment() as SocketState | null;
      if (peer?.ready && !peer.relay) {
        try {
          socket.close(1012, "checkpoint updated");
        } catch {
        }
      }
    }
  }

  private resyncSockets(excludeDevice?: string): void {
    for (const socket of this.ctx.getWebSockets()) {
      const peer = socket.deserializeAttachment() as SocketState | null;
      if (!peer?.ready) continue;
      if (excludeDevice && peer.device === excludeDevice) continue;
      try {
        socket.close(1012, "checkpoint updated");
      } catch {
      }
    }
  }

  private noteLegacyRead(device: string): void {
    if (!this.relayEnabled()) {
      this.drainStaleQueue();
      return;
    }
    const now = Date.now();
    this.legacyReadAt = now;
    this.drainQueueForLegacy();
    if (now - this.legacySignaledAt < LEGACY_READ_SIGNAL_MS) return;
    this.legacySignaledAt = now;
    this.signalLegacyPeer(device);
  }

  private handleRelayFrame(
    ws: WebSocket,
    state: SocketState,
    type: typeof FRAME.relay | typeof FRAME.announce | typeof FRAME.syncReq | typeof FRAME.syncData,
    header: Record<string, unknown>,
    payload: Uint8Array
  ): void {
    if (!state.ready || !state.relay) {
      send(ws, FRAME.error, { code: "hello_first", message: "relay before a relay hello" });
      return;
    }
    if (!this.admitRelay(state.device, payload.byteLength)) return;
    if (type === FRAME.relay) this.markRelayDirty();
    const { to, ...rest } = header;
    const forwarded = { ...rest, device: state.device };
    if (type === FRAME.syncReq || type === FRAME.syncData) {
      if (typeof to !== "string") return;
      let delivered = false;
      for (const peer of this.relaySockets(ws)) {
        if (peer.device === to) {
          send(peer.socket, type, forwarded, payload);
          delivered = true;
        }
      }
      if (!delivered && type === FRAME.syncReq && to === state.hostDevice) this.wakeIfAbsent(state, to);
      return;
    }
    for (const peer of this.relaySockets(ws)) send(peer.socket, type, forwarded, payload);
    if (type === FRAME.announce && this.legacyPeerCount() > 0) {
      send(ws, FRAME.legacyPeer, { device: "" });
    }
  }

  private admitRelay(device: string, bytes: number): boolean {
    const now = Date.now();
    let window = this.relayQuotas.get(device);
    if (!window || now - window.since > QUOTA_WINDOW_MS) {
      window = { since: now, pushes: 0, bytes: 0 };
      this.relayQuotas.set(device, window);
    }
    window.pushes += 1;
    window.bytes += bytes;
    return window.pushes <= RELAY_QUOTA_MAX_FRAMES && window.bytes <= RELAY_QUOTA_MAX_BYTES;
  }

  private async handleEnqueue(
    ws: WebSocket,
    state: SocketState,
    header: Record<string, unknown>,
    payload: Uint8Array
  ): Promise<void> {
    const batchId = typeof header.batchId === "string" ? header.batchId : "";
    if (!state.ready || !state.relay || batchId === "" || batchId.length > 128) {
      this.recordPush(state.device, false);
      send(ws, FRAME.error, { code: "bad_push", message: "relay hello first / malformed enqueue", batchId });
      return;
    }
    if (!this.admitQuota(state.device, payload.byteLength)) {
      this.recordPush(state.device, false);
      send(ws, FRAME.error, { code: "quota", message: "per-device push quota exceeded", batchId });
      return;
    }
    const sql = this.ctx.storage.sql;
    const early =
      payload.byteLength > 0 &&
      payload.byteLength <= MAX_ROW_BYTES &&
      !((this.relayQueueReady || hasRelayQueue(sql)) && queueHolds(sql, batchId));
    if (early) {
      for (const peer of this.relaySockets(ws)) {
        send(peer.socket, FRAME.relay, { device: state.device, queued: true, batchId }, payload);
      }
    }
    this.relaySql();
    const host = state.hostDevice ?? "";
    const chat = state.chatId ?? "";
    const now = Date.now();
    const tx = this.ctx.storage.transactionSync(() => {
      const result = enqueueRow(sql, state.device, batchId, payload, now);
      if (!result.ok) return { result, wakeAt: undefined as number | undefined };
      const wakeUser = getMeta(sql, "owner") ?? state.userId;
      const wakeAt = host && host !== state.device ? queueChatWake(sql, chat, host, wakeUser, now) : undefined;
      return { result, wakeAt };
    });
    const outcome = tx.result;
    if (!outcome.ok) {
      this.recordPush(state.device, false);
      send(ws, FRAME.error, { code: outcome.error, message: `push rejected: ${outcome.error}`, batchId });
      return;
    }
    this.flushAt ??= now + BOOKKEEPING_FLUSH_MS;
    if (tx.wakeAt !== undefined) this.wakeNextAt = tx.wakeAt;
    const alarm = this.scheduleAlarm();
    if (alarm) await alarm;
    if (host && host !== state.device) this.ctx.waitUntil(this.flushWake());
    this.recordPush(state.device, true);
    if (!outcome.dup) {
      if (!early) {
        for (const peer of this.relaySockets(ws)) {
          send(peer.socket, FRAME.relay, { device: state.device, queued: true, batchId }, payload);
        }
      }
      if (this.hasLegacySocket()) this.drainQueueForLegacy();
    }
    send(ws, FRAME.queued, { batchId, dup: outcome.dup });
  }

  private handleQueueReq(ws: WebSocket, state: SocketState): void {
    if (!state.ready || !state.relay) {
      send(ws, FRAME.error, { code: "hello_first", message: "queue before a relay hello" });
      return;
    }
    let count = 0;
    for (const row of queueRows(this.relaySql())) {
      send(ws, FRAME.relay, { device: row.device, queued: true, batchId: row.batchId }, row.bytes);
      count += 1;
    }
    send(ws, FRAME.queueDone, { count });
  }

  private hasLegacySocket(): boolean {
    return this.ctx.getWebSockets().some(socket => {
      const peer = socket.deserializeAttachment() as SocketState | null;
      return peer?.ready === true && !peer.relay && !this.isSocketReadOnly(peer);
    });
  }

  private async handleDelivered(state: SocketState, header: Record<string, unknown>): Promise<void> {
    if (!state.ready || !state.relay || !Array.isArray(header.batchIds)) return;
    const ids = header.batchIds
      .filter((id): id is string => typeof id === "string")
      .slice(0, MAX_DELIVERED_IDS);
    if (!state.orgId) {
      markDeliveredByOthers(this.relaySql(), state.device, ids);
      return;
    }
    const host = await this.chatHost(state);
    if (host === undefined) return;
    if (host === null) {
      markDeliveredByOthers(this.relaySql(), state.device, ids);
    } else if (host === state.device) {
      markDelivered(this.relaySql(), ids);
    } else {
      console.warn("chat relay: delivered from a device that doesn't host this chat", state.device);
    }
  }

  private async chatHost(state: SocketState): Promise<string | null | undefined> {
    try {
      const room = this.env.REGISTRY_ROOMS.get(
        this.env.REGISTRY_ROOMS.idFromName(`reg1/${state.orgId}/${state.userId}`)
      );
      const reply = await room.fetch(`https://registry/chat-host?chat=${encodeURIComponent(state.chatId ?? "")}`, {
        headers: { [AUTH_USER_HEADER]: state.userId }
      });
      if (!reply.ok) return undefined;
      const { deviceId } = (await reply.json()) as { deviceId?: string | null };
      return deviceId ?? null;
    } catch (error) {
      console.warn("chat relay: registry unavailable", String(error));
      return undefined;
    }
  }

  private handleRowsReq(ws: WebSocket, state: SocketState, header: Record<string, unknown>): void {
    if (!state.ready) {
      send(ws, FRAME.error, { code: "hello_first", message: "rows before hello" });
      return;
    }
    const after = typeof header.after === "number" && header.after >= 0 ? header.after : 0;
    const exclude = header.excludeOwn === true ? state.device : undefined;
    const sql = this.ctx.storage.sql;
    for (const row of rowsAfter(sql, after, exclude)) {
      send(ws, FRAME.row, { seq: row.seq, device: row.device, batchId: row.batchId }, row.bytes);
    }
    send(ws, FRAME.rowsDone, { headSeq: headSeq(sql) });
  }

  private async handlePush(
    ws: WebSocket,
    state: SocketState,
    header: Record<string, unknown>,
    payload: Uint8Array
  ): Promise<void> {
    const batchId = typeof header.batchId === "string" ? header.batchId : "";
    if (!state.ready || batchId === "" || batchId.length > 128) {
      this.recordPush(state.device, false);
      send(ws, FRAME.error, { code: "bad_push", message: "hello first / malformed push", batchId });
      return;
    }
    if (!this.admitQuota(state.device, payload.byteLength)) {
      this.recordPush(state.device, false);
      send(ws, FRAME.error, { code: "quota", message: "per-device push quota exceeded", batchId });
      return;
    }
    const outcome = await this.acceptRow(state.device, batchId, payload, state.userId, state.chatId ?? "", state.hostDevice ?? "");
    if (!outcome.ok) {
      this.recordPush(state.device, false);
      send(ws, FRAME.error, {
        code: outcome.error,
        message: `push rejected: ${outcome.error}`,
        batchId
      });
      return;
    }
    this.recordPush(state.device, true);
    if (!outcome.dup) {
      for (const socket of this.ctx.getWebSockets()) {
        if (socket === ws) continue;
        const socketState = socket.deserializeAttachment() as SocketState | null;
        if (!socketState?.ready) continue;
        send(
          socket,
          FRAME.row,
          { seq: outcome.seq, device: state.device, batchId },
          payload
        );
      }
    }
    send(ws, FRAME.ack, { batchId, seq: outcome.seq, dup: outcome.dup });
  }

  private handlePresence(
    ws: WebSocket,
    state: SocketState,
    header: Record<string, unknown>,
    payload: Uint8Array
  ): void {
    if (!state.ready || state.device === "") return;
    const now = Date.now();
    const at = typeof header.at === "number" && Number.isFinite(header.at) ? header.at : now;
    let rawState: unknown = header.state;
    if (!isPresenceState(rawState) && payload.byteLength > 0 && payload.byteLength <= 4096) {
      try {
        const parsed = JSON.parse(textDecoder.decode(payload)) as unknown;
        if (isPlainObject(parsed)) rawState = parsed.state;
      } catch {
      }
    }
    const presenceState: PresenceState = isPresenceState(rawState) ? rawState : "viewing";
    const effectiveRole: ShareRole = state.role ?? "owner";

    this.presence.set(state.device, at);
    const memberKey = `${state.userId}:${state.device}`;
    if (presenceState === "left") {
      this.presenceMembers.delete(memberKey);
      this.presenceAnnounced.delete(ws);
    } else {
      this.presenceMembers.set(memberKey, {
        userId: state.userId,
        deviceId: state.device,
        state: presenceState,
        role: effectiveRole,
        updatedAt: now
      });
      this.presenceAnnounced.add(ws);
    }
    this.sweepPresence();

    const broadcastHeader = {
      userId: state.userId,
      device: state.device,
      state: presenceState,
      role: effectiveRole,
      at
    };
    for (const socket of this.ctx.getWebSockets()) {
      if (socket === ws) continue;
      const socketState = socket.deserializeAttachment() as SocketState | null;
      if (!socketState?.ready) continue;
      send(socket, FRAME.presence, broadcastHeader, payload);
    }
  }

  private sweepPresence(): void {
    const horizon = Date.now() - PRESENCE_TTL_MS;
    for (const [device, at] of this.presence) {
      if (at < horizon) this.presence.delete(device);
    }
    for (const [key, member] of this.presenceMembers) {
      if (member.updatedAt < horizon) this.presenceMembers.delete(key);
    }
  }

  private isAccessReadOnly(access: CallerAccess): boolean {
    return access.role === "viewer" || access.frozen;
  }

  private isSocketReadOnly(state: SocketState | null | undefined): boolean {
    return state?.role === "viewer" || state?.frozen === true;
  }

  private readAclState(): CachedAclState | undefined {
    const raw = getMeta(this.ctx.storage.sql, ACL_STATE_META);
    if (!raw) return undefined;
    try {
      const parsed = JSON.parse(raw) as unknown;
      return isPlainObject(parsed) ? (parsed as unknown as CachedAclState) : undefined;
    } catch {
      return undefined;
    }
  }

  private cacheResolvedAcl(access: ResolvedChatAccess): void {
    const sql = this.ctx.storage.sql;
    this.ctx.storage.transactionSync(() => {
      if (!getMeta(sql, "owner")) setMeta(sql, "owner", access.ownerUserId);
      setMeta(
        sql,
        ACL_STATE_META,
        JSON.stringify({
          orgId: access.orgId,
          rootChatId: access.rootChatId,
          ownerUserId: access.ownerUserId,
          hostKind: access.hostKind,
          orgRole: access.orgRole,
          frozen: access.frozen,
          aclVersion: access.aclVersion,
          deleted: false,
          revokedUserIds: []
        } satisfies CachedAclState)
      );
      sql.exec("DELETE FROM acl_members");
      for (const m of access.members) {
        sql.exec("INSERT INTO acl_members (user_id, role) VALUES (?, ?)", m.userId, m.role);
      }
    });
  }

  private async resolveCallerAccess(
    userId: string,
    requestOrgId: string | undefined,
    chatId: string,
    isWsUpgrade: boolean
  ): Promise<{ readonly denied: Response; readonly access?: undefined } | { readonly denied?: undefined; readonly access: CallerAccess }> {
    const sql = this.ctx.storage.sql;
    const owner = getMeta(sql, "owner");
    const aclState = this.readAclState();
    const effectiveOrgId = requestOrgId ?? (aclState?.orgId || undefined);

    if (!owner) {
      if (effectiveOrgId && this.env.ORG_ROOMS && chatId) {
        const detail = await callOrgRoom(
          this.env,
          effectiveOrgId,
          (room) => room.resolveChatAccessDetail(chatId, userId),
          { safeToRetry: true }
        );
        if (detail.revoked) return { denied: json({ error: "membership_revoked" }, 403) };
        if (detail.access) {
          this.cacheResolvedAcl(detail.access);
          return {
            access: {
              role: detail.access.role,
              frozen: detail.access.frozen,
              isShared: true,
              orgId: effectiveOrgId,
              ownerUserId: detail.access.ownerUserId,
              isOrgAdmin:
                detail.access.hostKind === "org_cloud" &&
                detail.access.role === "owner" &&
                detail.access.ownerUserId !== userId
            }
          };
        }
        if (detail.shareExists) {
          return { denied: json({ error: "forbidden" }, 403) };
        }
      }
      setMeta(sql, "owner", userId);
      return {
        access: {
          role: "owner",
          frozen: false,
          isShared: false,
          orgId: effectiveOrgId,
          ownerUserId: userId,
          isOrgAdmin: false
        }
      };
    }

    if (owner === userId) {
      if (isWsUpgrade && effectiveOrgId && this.env.ORG_ROOMS && chatId) {
        const detail = await callOrgRoom(
          this.env,
          effectiveOrgId,
          (room) => room.resolveChatAccessDetail(chatId, userId),
          { safeToRetry: true }
        );
        if (detail.revoked) return { denied: json({ error: "membership_revoked" }, 403) };
        if (detail.access) {
          this.cacheResolvedAcl(detail.access);
          return {
            access: {
              role: detail.access.role,
              frozen: detail.access.frozen,
              isShared: true,
              orgId: effectiveOrgId,
              ownerUserId: detail.access.ownerUserId,
              isOrgAdmin: false
            }
          };
        }
        if (detail.shareExists) {
          return { denied: json({ error: "forbidden" }, 403) };
        }
        if (aclState && !aclState.deleted) {
          setMeta(sql, ACL_STATE_META, JSON.stringify({ ...aclState, frozen: false, deleted: true }));
          sql.exec("DELETE FROM acl_members");
        }
      } else if (aclState && !aclState.deleted) {
        if (aclState.revokedUserIds?.includes(userId)) {
          return { denied: json({ error: "membership_revoked" }, 403) };
        }
        return {
          access: {
            role: "owner",
            frozen: aclState.frozen,
            isShared: true,
            orgId: effectiveOrgId,
            ownerUserId: owner,
            isOrgAdmin: false
          }
        };
      }
      return {
        access: {
          role: "owner",
          frozen: false,
          isShared: false,
          orgId: effectiveOrgId,
          ownerUserId: owner,
          isOrgAdmin: false
        }
      };
    }

    if (effectiveOrgId && this.env.ORG_ROOMS && chatId) {
      const detail = await callOrgRoom(
        this.env,
        effectiveOrgId,
        (room) => room.resolveChatAccessDetail(chatId, userId),
        { safeToRetry: true }
      );
      if (detail.revoked) {
        sql.exec("DELETE FROM acl_members WHERE user_id = ?", userId);
        return { denied: json({ error: "membership_revoked" }, 403) };
      }
      if (detail.access) {
        this.cacheResolvedAcl(detail.access);
        return {
          access: {
            role: detail.access.role,
            frozen: detail.access.frozen,
            isShared: true,
            orgId: effectiveOrgId,
            ownerUserId: detail.access.ownerUserId,
            isOrgAdmin:
              detail.access.hostKind === "org_cloud" &&
              detail.access.role === "owner" &&
              detail.access.ownerUserId !== userId
          }
        };
      }
      sql.exec("DELETE FROM acl_members WHERE user_id = ?", userId);
      return { denied: json({ error: "forbidden" }, 403) };
    }

    if (!aclState || aclState.deleted) {
      return { denied: json({ error: "forbidden" }, 403) };
    }
    if (aclState.revokedUserIds?.includes(userId)) {
      return { denied: json({ error: "membership_revoked" }, 403) };
    }
    const memberRow = sql
      .exec("SELECT role FROM acl_members WHERE user_id = ?", userId)
      .toArray()[0] as { role: ShareMemberRole } | undefined;
    if (!memberRow && aclState.orgRole === "none") {
      return { denied: json({ error: "forbidden" }, 403) };
    }
    const role: ShareRole =
      memberRow?.role === "driver" || aclState.orgRole === "driver" ? "driver" : "viewer";
    return {
      access: {
        role,
        frozen: aclState.frozen,
        isShared: true,
        orgId: effectiveOrgId,
        ownerUserId: owner,
        isOrgAdmin: false
      }
    };
  }

  private async handleAclSync(request: Request): Promise<Response> {
    let raw: unknown;
    try {
      raw = await request.json();
    } catch {
      return json({ error: "invalid" }, 400);
    }
    if (!isPlainObject(raw)) return json({ error: "invalid" }, 400);
    const {
      orgId,
      chatId,
      rootChatId,
      ownerUserId,
      hostKind,
      orgRole,
      frozen,
      aclVersion,
      deleted,
      members,
      revokedUserId,
      revokedUserIds
    } = raw as unknown as Partial<AclSyncPayload>;
    if (
      typeof orgId !== "string" ||
      typeof chatId !== "string" ||
      typeof rootChatId !== "string" ||
      typeof ownerUserId !== "string" ||
      !isHostKind(hostKind) ||
      !isOrgShareRole(orgRole) ||
      typeof frozen !== "boolean" ||
      typeof aclVersion !== "number" ||
      !Number.isFinite(aclVersion) ||
      typeof deleted !== "boolean" ||
      !Array.isArray(members)
    ) {
      return json({ error: "invalid" }, 400);
    }

    const sql = this.ctx.storage.sql;
    const owner = getMeta(sql, "owner");
    if (owner && owner !== ownerUserId && hostKind !== "org_cloud") {
      return json({ error: "forbidden" }, 403);
    }

    const existingAcl = this.readAclState();
    if (existingAcl && existingAcl.orgId === orgId && aclVersion < existingAcl.aclVersion && !revokedUserId) {
      return json({ ok: true, stale: true });
    }

    const validMembers: Array<{ userId: string; role: ShareMemberRole }> = [];
    for (const m of members) {
      if (isPlainObject(m) && typeof m.userId === "string" && isShareMemberRole(m.role)) {
        validMembers.push({ userId: m.userId, role: m.role });
      }
    }
    const revokedList = Array.isArray(revokedUserIds)
      ? revokedUserIds.filter((id): id is string => typeof id === "string")
      : [];
    if (typeof revokedUserId === "string" && !revokedList.includes(revokedUserId)) {
      revokedList.push(revokedUserId);
    }

    this.ctx.storage.transactionSync(() => {
      if (!owner) setMeta(sql, "owner", ownerUserId);
      if (chatId && !getMeta(sql, "chatId")) setMeta(sql, "chatId", chatId);
      setMeta(
        sql,
        ACL_STATE_META,
        JSON.stringify({
          orgId,
          rootChatId,
          ownerUserId,
          hostKind,
          orgRole,
          frozen,
          aclVersion,
          deleted,
          revokedUserIds: revokedList
        } satisfies CachedAclState)
      );
      sql.exec("DELETE FROM acl_members");
      if (!deleted) {
        for (const m of validMembers) {
          sql.exec("INSERT INTO acl_members (user_id, role) VALUES (?, ?)", m.userId, m.role);
        }
      }
    });

    const revokedSet = new Set(revokedList);
    const memberRoleMap = new Map(validMembers.map((m) => [m.userId, m.role]));
    const stats = logStats(sql);
    const frontier = this.blobs.get(FRONTIER_BLOB) ?? new Uint8Array(0);

    for (const ws of this.ctx.getWebSockets()) {
      const sock = ws.deserializeAttachment() as SocketState | null;
      if (!sock) continue;
      if (revokedSet.has(sock.userId)) {
        try {
          ws.close(4403, "membership_revoked");
        } catch {
        }
        continue;
      }
      let nextRole: ShareRole | null = null;
      let nextFrozen = false;
      const nextShared = !deleted;
      if (deleted) {
        if (sock.userId === ownerUserId) {
          nextRole = "owner";
          nextFrozen = false;
        } else {
          nextRole = null;
        }
      } else {
        if (sock.userId === ownerUserId) {
          nextRole = "owner";
        } else if (hostKind === "org_cloud" && sock.isOrgAdmin) {
          nextRole = "owner";
        } else {
          const mr = memberRoleMap.get(sock.userId);
          if (mr || orgRole !== "none") {
            nextRole = mr === "driver" || orgRole === "driver" ? "driver" : "viewer";
          }
        }
        nextFrozen = frozen;
      }
      if (nextRole === null) {
        try {
          ws.close(4403, "access_revoked");
        } catch {
        }
        continue;
      }
      const changed = sock.role !== nextRole || Boolean(sock.frozen) !== nextFrozen;
      sock.role = nextRole;
      sock.frozen = nextFrozen;
      sock.isShared = nextShared;
      if (orgId) sock.orgId = orgId;
      if (nextRole === "viewer" || nextFrozen) {
        delete sock.relay;
      }
      ws.serializeAttachment(sock);
      if (sock.ready && changed) {
        send(
          ws,
          FRAME.state,
          {
            headSeq: stats.headSeq,
            seqFloor: stats.seqFloor,
            checkpointSeq: stats.checkpointSeq,
            checkpointSize: stats.checkpointSize,
            rowCount: stats.rowCount,
            rowBytes: stats.rowBytes,
            role: nextRole,
            frozen: nextFrozen
          },
          frontier
        );
      }
    }

    return json({ ok: true });
  }

  private commentsAfter(afterSeq: number): { comments: SessionComment[]; headSeq: number } {
    const sql = this.ctx.storage.sql;
    const rows = sql
      .exec(
        "SELECT * FROM comments WHERE seq > ? ORDER BY seq ASC",
        afterSeq
      )
      .toArray() as unknown as CommentRow[];
    const headRow = sql
      .exec("SELECT COALESCE(MAX(seq), 0) AS head FROM comments")
      .toArray()[0] as { head: number } | undefined;
    return {
      comments: rows.map(toSessionComment),
      headSeq: headRow?.head ?? 0
    };
  }

  private validateCommentCreateInput(raw: Record<string, unknown>):
    | { ok: true; body: string; replyToMessageId: string | null; mentions: string[]; clientId?: string }
    | { ok: false; message: string } {
    const body = raw.body;
    if (typeof body !== "string" || body.trim().length === 0 || body.length > MAX_COMMENT_BYTES) {
      return { ok: false, message: "Comment body must be a non-empty string up to 16 KiB." };
    }
    const replyRaw = raw.replyToMessageId;
    let replyToMessageId: string | null = null;
    if (replyRaw !== undefined && replyRaw !== null) {
      if (typeof replyRaw !== "string" || replyRaw.length === 0 || replyRaw.length > 128) {
        return { ok: false, message: "Invalid replyToMessageId." };
      }
      replyToMessageId = replyRaw;
    }
    const mentionsParsed = parseMentions(raw.mentions);
    if (!mentionsParsed.ok) return mentionsParsed;
    const clientId = typeof raw.clientId === "string" && raw.clientId.length <= 128 ? raw.clientId : undefined;
    return { ok: true, body, replyToMessageId, mentions: mentionsParsed.mentions, clientId };
  }

  private async createAndBroadcastComment(
    chatId: string,
    authorUserId: string,
    orgId: string | undefined,
    input: { body: string; replyToMessageId: string | null; mentions: string[]; clientId?: string }
  ): Promise<SessionComment> {
    const sql = this.ctx.storage.sql;
    const id = `cmt_${crypto.randomUUID().replaceAll("-", "")}`;
    const now = Date.now();
    const mentionsJson = JSON.stringify(input.mentions);
    const inserted = sql
      .exec(
        `INSERT INTO comments (id, chat_id, author_user_id, body, reply_to_message_id, mentions_json, created_at, edited_at, deleted_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, NULL, NULL) RETURNING *`,
        id,
        chatId,
        authorUserId,
        input.body,
        input.replyToMessageId,
        mentionsJson,
        now
      )
      .toArray()[0] as unknown as CommentRow;
    const comment = toSessionComment(inserted);

    this.broadcastCommentEvent("add", comment, input.clientId);

    if (input.mentions.length > 0 && orgId && this.env.ORG_ROOMS) {
      try {
        await callOrgRoom(
          this.env,
          orgId,
          (room) =>
            room.recordMentionNotifications({
              chatId,
              commentId: comment.id,
              actorUserId: authorUserId,
              mentions: comment.mentions,
              bodyPreview: comment.body.slice(0, 200),
              replyToMessageId: comment.replyToMessageId
            }),
          { safeToRetry: false }
        );
      } catch (err) {
        console.warn("chat2 mention notification failed", String(err));
      }
    }
    return comment;
  }

  private broadcastCommentEvent(op: "add" | "edit" | "delete", comment: SessionComment, clientId?: string): void {
    const payload = textEncoder.encode(JSON.stringify({ op, comment }));
    const header: Record<string, unknown> = {
      op,
      seq: comment.seq,
      id: comment.id,
      ...(clientId ? { clientId } : {})
    };
    for (const socket of this.ctx.getWebSockets()) {
      const peer = socket.deserializeAttachment() as SocketState | null;
      if (!peer?.ready) continue;
      send(socket, FRAME.commentEvent, header, payload);
    }
  }

  private handleGetCommentsHttp(url: URL): Response {
    const afterRaw = url.searchParams.get("afterSeq");
    let afterSeq = 0;
    if (afterRaw !== null) {
      if (!/^\d{1,15}$/.test(afterRaw)) return json({ error: "bad_after_seq" }, 400);
      afterSeq = Number(afterRaw);
    }
    return json(this.commentsAfter(afterSeq));
  }

  private async handlePostCommentHttp(
    request: Request,
    access: CallerAccess,
    chatId: string
  ): Promise<Response> {
    const rawText = await request.text();
    if (rawText.length > MAX_COMMENT_BYTES + 4096) return json({ error: "too_large" }, 413);
    let raw: unknown;
    try {
      raw = JSON.parse(rawText);
    } catch {
      return json({ error: "invalid" }, 400);
    }
    if (!isPlainObject(raw)) return json({ error: "invalid" }, 400);
    const parsed = this.validateCommentCreateInput(raw);
    if (!parsed.ok) return json({ error: "invalid", message: parsed.message }, 400);
    const comment = await this.createAndBroadcastComment(
      chatId,
      request.headers.get(AUTH_USER_HEADER)!,
      access.orgId,
      parsed
    );
    return json({ comment });
  }

  private async handlePatchCommentHttp(
    request: Request,
    commentId: string,
    access: CallerAccess
  ): Promise<Response> {
    if (!COMMENT_ID_RE.test(commentId)) return json({ error: "not_found" }, 404);
    const sql = this.ctx.storage.sql;
    const existing = sql
      .exec("SELECT * FROM comments WHERE id = ?", commentId)
      .toArray()[0] as unknown as CommentRow | undefined;
    if (!existing || existing.deleted_at !== null) return json({ error: "not_found" }, 404);

    const callerUserId = request.headers.get(AUTH_USER_HEADER)!;
    if (existing.author_user_id !== callerUserId && access.role !== "owner") {
      return json({ error: "forbidden" }, 403);
    }

    const rawText = await request.text();
    if (rawText.length > MAX_COMMENT_BYTES + 4096) return json({ error: "too_large" }, 413);
    let raw: unknown;
    try {
      raw = JSON.parse(rawText);
    } catch {
      return json({ error: "invalid" }, 400);
    }
    if (!isPlainObject(raw)) return json({ error: "invalid" }, 400);
    const body = raw.body;
    if (typeof body !== "string" || body.trim().length === 0 || body.length > MAX_COMMENT_BYTES) {
      return json({ error: "invalid", message: "Comment body must be a non-empty string up to 16 KiB." }, 400);
    }
    let mentionsJson = existing.mentions_json;
    if (raw.mentions !== undefined) {
      const parsed = parseMentions(raw.mentions);
      if (!parsed.ok) return json({ error: "invalid", message: parsed.message }, 400);
      mentionsJson = JSON.stringify(parsed.mentions);
    }
    const now = Date.now();
    const updated = sql
      .exec(
        "UPDATE comments SET body = ?, mentions_json = ?, edited_at = ? WHERE id = ? RETURNING *",
        body,
        mentionsJson,
        now,
        commentId
      )
      .toArray()[0] as unknown as CommentRow;
    const comment = toSessionComment(updated);
    this.broadcastCommentEvent("edit", comment);
    return json({ comment });
  }

  private handleDeleteCommentHttp(
    request: Request,
    commentId: string,
    access: CallerAccess
  ): Response {
    if (!COMMENT_ID_RE.test(commentId)) return json({ error: "not_found" }, 404);
    const sql = this.ctx.storage.sql;
    const existing = sql
      .exec("SELECT * FROM comments WHERE id = ?", commentId)
      .toArray()[0] as unknown as CommentRow | undefined;
    if (!existing) return json({ error: "not_found" }, 404);
    const callerUserId = request.headers.get(AUTH_USER_HEADER)!;
    if (existing.author_user_id !== callerUserId && access.role !== "owner") {
      return json({ error: "forbidden" }, 403);
    }
    if (existing.deleted_at !== null) {
      return json({ comment: toSessionComment(existing) });
    }
    const now = Date.now();
    const updated = sql
      .exec(
        "UPDATE comments SET body = '', deleted_at = ? WHERE id = ? RETURNING *",
        now,
        commentId
      )
      .toArray()[0] as unknown as CommentRow;
    const comment = toSessionComment(updated);
    this.broadcastCommentEvent("delete", comment);
    return json({ comment });
  }

  private async handleCommentPostWs(
    ws: WebSocket,
    state: SocketState,
    header: Record<string, unknown>,
    payload: Uint8Array
  ): Promise<void> {
    if (!state.ready) {
      send(ws, FRAME.error, { code: "hello_first", message: "commentPost before hello" });
      return;
    }
    if (payload.byteLength > MAX_COMMENT_BYTES + 4096) {
      send(ws, FRAME.error, { code: "bad_comment", message: "comment too large" });
      return;
    }
    let bodyObj: Record<string, unknown> = {};
    if (payload.byteLength > 0) {
      const decoded = textDecoder.decode(payload);
      try {
        const parsed = JSON.parse(decoded) as unknown;
        if (isPlainObject(parsed)) bodyObj = parsed;
        else if (typeof header.body !== "string") bodyObj = { body: decoded };
      } catch {
        if (typeof header.body !== "string") bodyObj = { body: decoded };
      }
    }
    const merged = { ...bodyObj, ...header };
    const validated = this.validateCommentCreateInput(merged);
    if (!validated.ok) {
      send(ws, FRAME.error, { code: "bad_comment", message: validated.message });
      return;
    }
    const chatId = state.chatId || getMeta(this.ctx.storage.sql, "chatId") || "";
    const orgId = state.orgId ?? this.readAclState()?.orgId;
    await this.createAndBroadcastComment(chatId, state.userId, orgId, validated);
  }

  private handleCommentsSyncWs(
    ws: WebSocket,
    state: SocketState,
    header: Record<string, unknown>
  ): void {
    if (!state.ready) {
      send(ws, FRAME.error, { code: "hello_first", message: "commentsSync before hello" });
      return;
    }
    const afterRaw = header.afterSeq ?? header.after ?? 0;
    const afterSeq =
      typeof afterRaw === "number" && Number.isInteger(afterRaw) && afterRaw >= 0 ? afterRaw : 0;
    const result = this.commentsAfter(afterSeq);
    send(
      ws,
      FRAME.commentsSync,
      { headSeq: result.headSeq, afterSeq, count: result.comments.length },
      textEncoder.encode(JSON.stringify(result))
    );
  }

  private admitQuota(device: string, bytes: number): boolean {
    const now = Date.now();
    const key = device === "" ? "(unknown)" : device;
    let window = this.quotas.get(key);
    if (!window || now - window.since > QUOTA_WINDOW_MS) {
      window = { since: now, pushes: 0, bytes: 0 };
      this.quotas.set(key, window);
    }
    window.pushes += 1;
    window.bytes += bytes;
    return window.pushes <= QUOTA_MAX_PUSHES && window.bytes <= QUOTA_MAX_BYTES;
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
    if (!ok && this.flushAt === undefined) {
      this.flushAt = Date.now() + BOOKKEEPING_FLUSH_MS;
      const alarm = this.scheduleAlarm();
      if (alarm) this.ctx.waitUntil(alarm);
    }
  }

  private mergedOutcomes(): Record<string, PushOutcome> {
    const outcomes = JSON.parse(getMeta(this.ctx.storage.sql, "pushOutcomes") ?? "{}") as Record<
      string,
      PushOutcome
    >;
    for (const [key, delta] of this.unflushedOutcomes) {
      const entry = outcomes[key] ?? { ok: 0, rejected: 0, lastOkAt: 0 };
      entry.ok += delta.ok;
      entry.rejected += delta.rejected;
      entry.lastOkAt = Math.max(entry.lastOkAt, delta.lastOkAt);
      outcomes[key] = entry;
    }
    return outcomes;
  }

  private flushBookkeeping(): void {
    const sql = this.ctx.storage.sql;
    flushHeadSeq(sql);
    if (this.unflushedOutcomes.size > 0) {
      setMeta(sql, "pushOutcomes", JSON.stringify(this.mergedOutcomes()));
      this.unflushedOutcomes.clear();
    }
    this.flushAt = undefined;
  }

  private async acceptRow(device: string, batch: string, payload: Uint8Array, user: string, chat: string, host: string) {
    const sql = this.ctx.storage.sql;
    const now = Date.now();
    const tx = this.ctx.storage.transactionSync(() => {
      const result = appendRow(sql, device, batch, payload, now);
      if (!result.ok) {
        return { result, backupDue: undefined as number | undefined, wakeAt: undefined as number | undefined };
      }
      let backupDue: number | undefined;
      if (!result.dup) {
        backupDue = this.ensureBackupDirty(now);
        if (this.env.CHAT_ROOM_WRITE_THROUGH === "1") flushHeadSeq(sql);
      }
      const wakeAt = host && host !== device ? queueChatWake(sql, chat, host, user, now) : undefined;
      return { result, backupDue, wakeAt };
    });
    const outcome = tx.result;
    if (!outcome.ok) return outcome;
    if (!outcome.dup) {
      if (tx.backupDue !== undefined) this.backupDueAt = tx.backupDue;
      this.flushAt ??= now + BOOKKEEPING_FLUSH_MS;
    }
    if (tx.wakeAt !== undefined) this.wakeNextAt = tx.wakeAt;
    const alarm = this.scheduleAlarm();
    if (alarm) await alarm;
    if (host && host !== device) this.ctx.waitUntil(this.flushWake());
    return outcome;
  }

  private ensureBackupDirty(now: number): number {
    if (this.backupDueAt !== undefined && this.backupDueAt !== null) {
      return this.backupDueAt;
    }
    const sql = this.ctx.storage.sql;
    const dueRaw = getMeta(sql, "backupDue");
    const parsedDue = dueRaw !== undefined && dueRaw !== "" ? Number(dueRaw) : NaN;
    if (getMeta(sql, "backupDirty") === "1" && Number.isFinite(parsedDue)) {
      return parsedDue;
    }
    setMeta(sql, "backupDirty", "1");
    if (Number.isFinite(parsedDue)) return parsedDue;
    const due = now + DAY_MS;
    setMeta(sql, "backupDue", String(due));
    return due;
  }

  private async markBackupDirty(): Promise<void> {
    const now = Date.now();
    const due = this.ctx.storage.transactionSync(() => this.ensureBackupDirty(now));
    this.backupDueAt = due;
    const alarm = this.scheduleAlarm();
    if (alarm) await alarm;
  }

  private nextAlarmAt(): number {
    const sql = this.ctx.storage.sql;
    if (this.wakeNextAt === undefined) {
      this.wakeNextAt = pendingChatWake(sql)?.next_at ?? null;
    }
    if (this.backupDueAt === undefined) {
      if (getMeta(sql, "backupDirty") === "1") {
        const dueRaw = getMeta(sql, "backupDue");
        const parsed = dueRaw !== undefined && dueRaw !== "" ? Number(dueRaw) : NaN;
        this.backupDueAt = Number.isFinite(parsed) ? parsed : Date.now() + DAY_MS;
      } else {
        this.backupDueAt = null;
      }
    }
    return Math.min(
      this.wakeNextAt ?? Infinity,
      this.backupDueAt ?? Infinity,
      this.flushAt ?? Infinity,
      this.nextStagedUploadExpiry()
    );
  }

  private scheduleAlarm(): Promise<void> | void {
    const next = this.nextAlarmAt();
    if (!Number.isFinite(next)) return;
    if (
      this.alarmAt !== undefined &&
      this.alarmAt !== null &&
      this.alarmAt > Date.now() &&
      next >= this.alarmAt
    ) {
      return;
    }
    return this.ensureAlarm(next);
  }

  private async ensureAlarm(next: number): Promise<void> {
    const epoch = this.alarmEpoch;
    try {
      let existing =
        this.alarmAt !== undefined && this.alarmAt !== null && this.alarmAt <= Date.now()
          ? undefined
          : this.alarmAt;
      if (existing === undefined) {
        existing = await this.ctx.storage.getAlarm();
        if (this.alarmEpoch !== epoch) {
          const latest = this.nextAlarmAt();
          if (
            Number.isFinite(latest) &&
            (this.alarmAt === undefined ||
              this.alarmAt === null ||
              this.alarmAt <= Date.now() ||
              latest < this.alarmAt)
          ) {
            await this.ensureAlarm(latest);
          }
          return;
        }
        this.alarmAt = existing;
      }
      if (existing === null || next < existing) {
        const target = Math.min(next, this.nextAlarmAt());
        const setEpoch = ++this.alarmEpoch;
        await this.ctx.storage.setAlarm(target);
        this.alarmAt = this.alarmEpoch === setEpoch ? target : undefined;
      }
    } catch (err) {
      this.alarmAt = undefined;
      throw err;
    }
  }

  private async syncStagedUploadAlarm(): Promise<void> {
    const next = this.nextAlarmAt();
    if (!Number.isFinite(next)) {
      if (this.alarmAt === null) return;
      const epoch = ++this.alarmEpoch;
      try {
        await this.ctx.storage.deleteAlarm();
        this.alarmAt = this.alarmEpoch === epoch ? null : undefined;
      } catch (err) {
        this.alarmAt = undefined;
        throw err;
      }
      return;
    }
    if (this.alarmAt === next && next > Date.now()) return;
    const epoch = this.alarmEpoch;
    try {
      const existing =
        this.alarmAt !== undefined && (this.alarmAt === null || this.alarmAt > Date.now())
          ? this.alarmAt
          : await this.ctx.storage.getAlarm();
      if (this.alarmEpoch === epoch) this.alarmAt = existing;
      const target = this.nextAlarmAt();
      if (!Number.isFinite(target)) {
        if (existing !== null) {
          const delEpoch = ++this.alarmEpoch;
          await this.ctx.storage.deleteAlarm();
          this.alarmAt = this.alarmEpoch === delEpoch ? null : undefined;
        }
        return;
      }
      if (existing !== target) {
        const setEpoch = ++this.alarmEpoch;
        await this.ctx.storage.setAlarm(target);
        this.alarmAt = this.alarmEpoch === setEpoch ? target : undefined;
      }
    } catch (err) {
      this.alarmAt = undefined;
      throw err;
    }
  }

  private flushWake(): Promise<void> {
    if (this.wakeFlight) return this.wakeFlight;
    this.wakeFlight = this.deliverWake().finally(() => { this.wakeFlight = undefined; });
    return this.wakeFlight;
  }

  private async deliverWake(): Promise<void> {
    const sql = this.ctx.storage.sql;
    const wake = pendingChatWake(sql);
    if (!wake) return;
    let accepted = false;
    let rejected = false;
    try {
      const room = this.env.DEVICE_ROOMS.get(this.env.DEVICE_ROOMS.idFromName(`d2/${wake.host_device}`));
      const response = await room.fetch("https://device/nudge", {
        method: "POST", headers: { [AUTH_USER_HEADER]: wake.user_id },
        body: JSON.stringify({ chatId: wake.chat_id }), signal: AbortSignal.timeout(5000)
      });
      accepted = response.ok;
      rejected = PERMANENT_WAKE_REJECTIONS.has(response.status);
      await response.arrayBuffer();
    } catch {
    }
    const exhausted = !accepted && wake.attempts + 1 >= MAX_WAKE_ATTEMPTS;
    if (rejected || exhausted) {
      console.warn("chat2 host wake dropped", {
        chat: wake.chat_id, host: wake.host_device, rejected, attempts: wake.attempts + 1
      });
    }
    this.ctx.storage.transactionSync(() => {
      if (accepted || rejected || exhausted) finishChatWake(sql, wake.token);
      else retryChatWake(sql, wake);
    });
    this.wakeNextAt = undefined;
    const alarm = this.scheduleAlarm();
    if (alarm) await alarm;
  }

  async alarm(): Promise<void> {
    if (isPurged(this.ctx.storage.sql)) return;
    this.alarmEpoch += 1;
    this.alarmAt = null;
    this.backupDueAt = undefined;
    this.wakeNextAt = undefined;
    this.stagedUploadExpiry = undefined;
    try {
      this.flushBookkeeping();
      this.sweepExpiredStagedUploads();
      const wake = pendingChatWake(this.ctx.storage.sql);
      if (wake && wake.next_at <= Date.now()) await this.flushWake();
      const due = Number(getMeta(this.ctx.storage.sql, "backupDue") ?? "0");
      if (due <= Date.now()) {
        const generation = this.roomGeneration;
        try { await this.backup(generation); }
        catch (error) {
          if (this.roomGeneration === generation && getMeta(this.ctx.storage.sql, "backupDirty") === "1") {
            const retryAt = Date.now() + 60_000;
            setMeta(this.ctx.storage.sql, "backupDue", String(retryAt));
            this.backupDueAt = retryAt;
          }
          console.warn("chat2 backup retrying", error);
        }
      }
    } finally {
      if (!isPurged(this.ctx.storage.sql)) {
        const alarm = this.scheduleAlarm();
        if (alarm) await alarm;
      }
    }
  }

  private currentCheckpointRev(knownSize?: number): string {
    const sql = this.ctx.storage.sql;
    const rev = getMeta(sql, "checkpointRev");
    if (rev !== undefined) return rev;
    const size = knownSize ?? this.blobs.size(CHECKPOINT_BLOB);
    if (size === undefined) return "";
    return `${getMeta(sql, "checkpointSeq") ?? "0"}-${getMeta(sql, "checkpointAt") ?? "0"}-${size}`;
  }

  private async backup(generation = this.roomGeneration): Promise<void> {
    const sql = this.ctx.storage.sql;
    if (getMeta(sql, "backupDirty") !== "1") return;
    const head = headSeq(sql);
    const rev = this.currentCheckpointRev();
    if (head > Number(getMeta(sql, "backupSeq") ?? "0") || rev !== (getMeta(sql, "backupRev") ?? "")) {
      const stats = logStats(sql);
      const rows = [...rowsAfter(sql, 0)].map((row) => ({
        seq: row.seq,
        device: row.device,
        batchId: row.batchId,
        bytes: encodeBase64(row.bytes)
      }));
      const size = this.blobs.size(CHECKPOINT_BLOB) ?? 0;
      const inline = size <= BACKUP_INLINE_CHECKPOINT_BYTES;
      const checkpoint = inline ? this.blobs.get(CHECKPOINT_BLOB) : undefined;
      const frontier = this.blobs.get(FRONTIER_BLOB);
      const prefix = `backup/chat2/${this.ctx.id.toString()}`;
      const prevObject = getMeta(sql, "backupCheckpointObject");
      const prevRev = getMeta(sql, "backupRev") ?? "";
      const alreadyUploaded = !inline && prevObject !== undefined && prevRev === rev;
      const checkpointObject = inline
        ? undefined
        : alreadyUploaded
          ? prevObject
          : `${prefix}/checkpoint-${rev}-${crypto.randomUUID()}.bin`;
      if (checkpointObject && !alreadyUploaded) {
        await this.env.BLOBS.put(
          checkpointObject,
          this.blobs
            .stream(CHECKPOINT_BLOB, 0, () => this.currentCheckpointRev() === rev)
            .pipeThrough(new FixedLengthStream(size))
        );
        if (this.roomGeneration !== generation) {
          await this.env.BLOBS.delete(checkpointObject).catch(() => {});
          return;
        }
        if (this.currentCheckpointRev() !== rev) {
          await this.env.BLOBS.delete(checkpointObject).catch(() => {});
          if (this.roomGeneration === generation && getMeta(sql, "backupDirty") === "1") {
            const retryAt = Date.now() + 60_000;
            setMeta(sql, "backupDue", String(retryAt));
            this.backupDueAt = retryAt;
          }
          return;
        }
      }
      await this.env.BLOBS.put(
        `${prefix}/latest.json`,
        JSON.stringify({
          at: Date.now(),
          ...stats,
          checkpoint: checkpoint ? encodeBase64(checkpoint) : null,
          ...(checkpointObject ? { checkpointObject } : {}),
          frontier: frontier ? encodeBase64(frontier) : null,
          rows
        })
      );
      if (this.roomGeneration !== generation) return;
      setMeta(sql, "backupSeq", String(head));
      setMeta(sql, "backupRev", rev);
      if (checkpointObject) {
        setMeta(sql, "backupCheckpointObject", checkpointObject);
      } else {
        sql.exec("DELETE FROM meta WHERE key = 'backupCheckpointObject'");
      }
      if (prevObject && prevObject !== checkpointObject) {
        await this.env.BLOBS.delete(prevObject).catch(() => {});
        if (this.roomGeneration !== generation) return;
      }
    }
    if (this.roomGeneration !== generation) return;
    if (headSeq(sql) === head && this.currentCheckpointRev() === rev) {
      setMeta(sql, "backupDirty", "0");
      sql.exec("DELETE FROM meta WHERE key='backupDue'");
      this.backupDueAt = null;
    } else if (getMeta(sql, "backupDirty") === "1") {
      const nextDue = Date.now() + DAY_MS;
      setMeta(sql, "backupDue", String(nextDue));
      this.backupDueAt = nextDue;
    }
  }
}

const send = (
  ws: WebSocket,
  type: (typeof FRAME)[keyof typeof FRAME],
  header: Record<string, unknown>,
  payload?: Uint8Array
): void => {
  try {
    const frame = encodeFrame(type, header, payload);
    ws.send(frame.buffer.slice(frame.byteOffset, frame.byteOffset + frame.byteLength) as ArrayBuffer);
  } catch {
  }
};

const json = (value: unknown, status = 200): Response =>
  new Response(JSON.stringify(value), {
    status,
    headers: { "content-type": "application/json" }
  });

const parseRangeStart = (header: string | null): number | null => {
  const match = header?.match(/^bytes=(\d+)-$/);
  if (!match) return null;
  const start = Number(match[1]);
  return Number.isSafeInteger(start) && start > 0 ? start : null;
};

const encodeBase64 = (bytes: Uint8Array): string => {
  let bin = "";
  for (let i = 0; i < bytes.length; i += 0x8000) {
    bin += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
  }
  return btoa(bin);
};

const ensureChatMultiplayer = (sql: SqlStorage): void => {
  sql.exec(
    "CREATE TABLE IF NOT EXISTS acl_members (user_id TEXT PRIMARY KEY, role TEXT NOT NULL)"
  );
  sql.exec(
    `CREATE TABLE IF NOT EXISTS comments (
      seq INTEGER PRIMARY KEY AUTOINCREMENT,
      id TEXT UNIQUE NOT NULL,
      chat_id TEXT NOT NULL,
      author_user_id TEXT NOT NULL,
      body TEXT NOT NULL,
      reply_to_message_id TEXT,
      mentions_json TEXT NOT NULL,
      created_at INTEGER NOT NULL,
      edited_at INTEGER,
      deleted_at INTEGER
    )`
  );
};

const isPlainObject = (value: unknown): value is Record<string, unknown> =>
  typeof value === "object" && value !== null && !Array.isArray(value);

const parseMentions = (
  raw: unknown
): { ok: true; mentions: string[] } | { ok: false; message: string } => {
  if (raw === undefined || raw === null) return { ok: true, mentions: [] };
  if (!Array.isArray(raw) || raw.length > MAX_COMMENT_MENTIONS) {
    return { ok: false, message: "Invalid mentions list." };
  }
  const unique: string[] = [];
  const seen = new Set<string>();
  for (const item of raw) {
    if (typeof item !== "string" || !USER_ID_RE.test(item)) {
      return { ok: false, message: "Invalid userId in mentions." };
    }
    if (!seen.has(item)) {
      seen.add(item);
      unique.push(item);
    }
  }
  return { ok: true, mentions: unique };
};

const toSessionComment = (row: CommentRow): SessionComment => {
  let mentions: string[] = [];
  try {
    const parsed = JSON.parse(row.mentions_json) as unknown;
    if (Array.isArray(parsed)) {
      mentions = parsed.filter((m): m is string => typeof m === "string");
    }
  } catch {
  }
  return {
    seq: row.seq,
    id: row.id,
    chatId: row.chat_id,
    authorUserId: row.author_user_id,
    body: row.body,
    replyToMessageId: row.reply_to_message_id,
    mentions,
    createdAt: row.created_at,
    editedAt: row.edited_at,
    deletedAt: row.deleted_at
  };
};

const decodeBase64 = (text: string): Uint8Array | undefined => {
  try {
    const bin = atob(text);
    const out = new Uint8Array(bin.length);
    for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
    return out;
  } catch {
    return undefined;
  }
};
