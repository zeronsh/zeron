import { DurableObject } from "cloudflare:workers";
import { AUTH_ORG_HEADER, AUTH_USER_HEADER, type Env } from "./env";
import { callDurableObjectRpc } from "./forward";
import { json, readJsonBody } from "./http";
import {
  ALL_POLICY_KEYS,
  DEFAULT_ORG_POLICIES,
  orgRoomName,
  parseOrgPolicyPatch,
  type OrgPolicies
} from "./org-policies";
import { isPurged, PURGE_PATH, purgedResponse, wipeRoom } from "./room-purge";

export { DEFAULT_ORG_POLICIES, orgRoomName, parseOrgPolicyPatch, type OrgPolicies } from "./org-policies";

const REVOCATION_EPOCH_META_KEY = "revocation_epoch";
const ORG_ID_META_KEY = "org_id";

interface OrgSocketState {
  readonly userId: string;
  readonly device?: string;
  readonly orgId: string;
}

export const orgRoomStub = (env: Pick<Env, "ORG_ROOMS">, orgId: string) =>
  env.ORG_ROOMS ? env.ORG_ROOMS.get(env.ORG_ROOMS.idFromName(orgRoomName(orgId))) : undefined;

export const callOrgRoom = <R>(
  env: Pick<Env, "ORG_ROOMS">,
  orgId: string,
  call: (room: DurableObjectStub<OrgRoom>) => R,
  options: { readonly safeToRetry: boolean }
): Promise<Awaited<R>> =>
  callDurableObjectRpc(
    () => {
      const stub = orgRoomStub(env, orgId);
      if (!stub) throw new Error("ORG_ROOMS binding unavailable");
      return stub;
    },
    call,
    options
  );

export class OrgRoom extends DurableObject<Env> {
  private purged?: boolean;

  constructor(ctx: DurableObjectState, env: Env) {
    super(ctx, env);
    ctx.storage.sql.exec("CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL)");
    ctx.storage.sql.exec(
      "CREATE TABLE IF NOT EXISTS policies (key TEXT PRIMARY KEY, value_json TEXT NOT NULL, updated_by TEXT, updated_at INTEGER NOT NULL)"
    );
    ctx.storage.sql.exec(
      "CREATE TABLE IF NOT EXISTS revocations (user_id TEXT PRIMARY KEY, revoked_at INTEGER NOT NULL, epoch INTEGER NOT NULL)"
    );
    ctx.setWebSocketAutoResponse(new WebSocketRequestResponsePair("ping", "pong"));
  }

  private checkPurged(): boolean {
    if (this.purged === undefined) {
      this.purged = isPurged(this.ctx.storage.sql);
    }
    return this.purged;
  }

  private getMeta(key: string): string | undefined {
    const row = this.ctx.storage.sql.exec("SELECT value FROM meta WHERE key = ?", key).toArray()[0];
    return row?.value as string | undefined;
  }

  private setMeta(key: string, value: string): void {
    this.ctx.storage.sql.exec(
      "INSERT INTO meta (key, value) VALUES (?, ?) ON CONFLICT (key) DO UPDATE SET value = excluded.value",
      key,
      value
    );
  }

  private getRevocationEpoch(): number {
    const raw = this.getMeta(REVOCATION_EPOCH_META_KEY);
    if (!raw) return 0;
    const parsed = Number.parseInt(raw, 10);
    return Number.isFinite(parsed) && parsed >= 0 ? parsed : 0;
  }

  private isRevoked(userId: string): boolean {
    return (
      this.ctx.storage.sql.exec("SELECT 1 FROM revocations WHERE user_id = ?", userId).toArray().length > 0
    );
  }

  private readPolicies(): OrgPolicies {
    const out: OrgPolicies = { ...DEFAULT_ORG_POLICIES };
    for (const row of this.ctx.storage.sql.exec("SELECT key, value_json FROM policies")) {
      const key = row.key as string;
      if (!ALL_POLICY_KEYS.has(key)) continue;
      try {
        const parsed: unknown = JSON.parse(row.value_json as string);
        if (key === "orgCloudMemberMonthlyCreditCap") {
          if (parsed === null || (typeof parsed === "number" && Number.isFinite(parsed) && parsed >= 0)) {
            out.orgCloudMemberMonthlyCreditCap = parsed;
          }
        } else if (typeof parsed === "boolean") {
          (out as unknown as Record<string, boolean>)[key] = parsed;
        }
      } catch {
      }
    }
    return out;
  }

  private updatePolicies(patch: Partial<OrgPolicies>, updatedBy: string): OrgPolicies {
    const now = Date.now();
    this.ctx.storage.transactionSync(() => {
      for (const [key, value] of Object.entries(patch)) {
        if (value === undefined) continue;
        this.ctx.storage.sql.exec(
          `INSERT INTO policies (key, value_json, updated_by, updated_at) VALUES (?, ?, ?, ?)
           ON CONFLICT (key) DO UPDATE SET value_json = excluded.value_json, updated_by = excluded.updated_by, updated_at = excluded.updated_at`,
          key,
          JSON.stringify(value),
          updatedBy,
          now
        );
      }
    });
    return this.readPolicies();
  }

  private broadcast(payload: unknown): void {
    const encoded = JSON.stringify(payload);
    for (const ws of this.ctx.getWebSockets()) {
      if (ws.readyState !== WebSocket.OPEN) continue;
      try {
        ws.send(encoded);
      } catch {
      }
    }
  }

  onMemberRevoked(userId: string): number {
    if (this.checkPurged()) return this.getRevocationEpoch();
    const now = Date.now();
    const nextEpoch = this.ctx.storage.transactionSync(() => {
      const epoch = this.getRevocationEpoch() + 1;
      this.setMeta(REVOCATION_EPOCH_META_KEY, String(epoch));
      this.ctx.storage.sql.exec(
        `INSERT INTO revocations (user_id, revoked_at, epoch) VALUES (?, ?, ?)
         ON CONFLICT (user_id) DO UPDATE SET revoked_at = excluded.revoked_at, epoch = excluded.epoch`,
        userId,
        now,
        epoch
      );
      return epoch;
    });
    for (const ws of this.ctx.getWebSockets()) {
      const state = ws.deserializeAttachment() as OrgSocketState | null;
      if (state?.userId !== userId) continue;
      try {
        ws.close(4403, "membership_revoked");
      } catch {
      }
    }
    return nextEpoch;
  }

  clearRevocation(userId: string): void {
    if (this.checkPurged()) return;
    this.ctx.storage.sql.exec("DELETE FROM revocations WHERE user_id = ?", userId);
  }

  async purgeOrg(): Promise<void> {
    if (this.checkPurged()) return;
    await wipeRoom(this.ctx, "org_deleted", 4403);
    this.purged = true;
  }

  getPolicies(): OrgPolicies | null {
    if (this.checkPurged()) return null;
    return this.readPolicies();
  }

  async fetch(request: Request): Promise<Response> {
    const url = new URL(request.url);
    if (this.checkPurged()) {
      return url.pathname === PURGE_PATH && request.method === "POST" ? json({ ok: true }) : purgedResponse();
    }
    if (url.pathname === PURGE_PATH && request.method === "POST") {
      await this.purgeOrg();
      return json({ ok: true });
    }
    const userId = request.headers.get(AUTH_USER_HEADER);
    if (!userId) return json({ error: "unauthenticated" }, 401);
    if (this.isRevoked(userId)) return json({ error: "membership_revoked" }, 403);

    if (url.pathname === "/ws") {
      if (request.headers.get("upgrade")?.toLowerCase() !== "websocket") {
        return json({ error: "expected websocket" }, 426);
      }
      const orgId = url.searchParams.get("orgId") ?? request.headers.get(AUTH_ORG_HEADER) ?? this.getMeta(ORG_ID_META_KEY) ?? "";
      if (orgId && !this.getMeta(ORG_ID_META_KEY)) this.setMeta(ORG_ID_META_KEY, orgId);
      const device = url.searchParams.get("device") ?? undefined;
      const pair = new WebSocketPair();
      const state: OrgSocketState = { userId, ...(device ? { device } : {}), orgId };
      this.ctx.acceptWebSocket(pair[1], [`user:${userId}`]);
      pair[1].serializeAttachment(state);
      pair[1].send(
        JSON.stringify({
          type: "hello",
          orgId,
          policies: this.readPolicies(),
          revocationEpoch: this.getRevocationEpoch()
        })
      );
      return new Response(null, { status: 101, webSocket: pair[0] });
    }

    if (url.pathname === "/policies" && request.method === "GET") {
      return json({ policies: this.readPolicies() });
    }

    if (url.pathname === "/policies" && request.method === "PATCH") {
      const raw = await readJsonBody(request, 16 * 1024);
      const patch = parseOrgPolicyPatch(raw);
      if (!patch) return json({ error: "invalid" }, 400);
      const policies = this.updatePolicies(patch, userId);
      this.broadcast({ type: "policy_update", policies });
      return json({ policies });
    }

    return json({ error: "not_found" }, 404);
  }

  webSocketMessage(ws: WebSocket, _message: ArrayBuffer | string): void {
    if (this.checkPurged()) {
      try {
        ws.close(4403, "org_deleted");
      } catch {
      }
      return;
    }
    const state = ws.deserializeAttachment() as OrgSocketState | null;
    if (state && this.isRevoked(state.userId)) {
      try {
        ws.close(4403, "membership_revoked");
      } catch {
      }
    }
  }

  webSocketClose(ws: WebSocket): void {
    try {
      ws.close();
    } catch {
    }
  }

  webSocketError(ws: WebSocket): void {
    this.webSocketClose(ws);
  }
}
