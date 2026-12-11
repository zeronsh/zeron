import { DurableObject } from "cloudflare:workers";
import { AUTH_ORG_ADMIN_HEADER, AUTH_ORG_HEADER, AUTH_USER_HEADER, type Env } from "./env";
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
import {
  isHostKind,
  isOrgShareRole,
  isShareMemberRole,
  type AclSyncPayload,
  type ChatAccessDetail,
  type HostKind,
  type MentionNotificationInput,
  type OrgNotification,
  type OrgShareRole,
  type ResolvedChatAccess,
  type ShareMemberRecord,
  type ShareMemberRole,
  type ShareRecord,
  type ShareRole
} from "./share-types";
import { callUserDirectory, type OrgMembershipStatus } from "./user-directory";

export { DEFAULT_ORG_POLICIES, orgRoomName, parseOrgPolicyPatch, type OrgPolicies } from "./org-policies";
export type {
  AclSyncPayload,
  ChatAccessDetail,
  HostKind,
  MentionNotificationInput,
  OrgNotification,
  OrgShareRole,
  ResolvedChatAccess,
  ShareMemberRecord,
  ShareMemberRole,
  ShareRecord,
  ShareRole
} from "./share-types";

const REVOCATION_EPOCH_META_KEY = "revocation_epoch";
const ORG_ID_META_KEY = "org_id";
const ID_RE = /^[A-Za-z0-9_-]{1,128}$/;
const USER_ID_RE = /^[A-Za-z0-9_.:-]{1,128}$/;
const MAX_SHARE_BODY_BYTES = 64 * 1024;
const MAX_SHARE_MEMBERS = 500;
const MAX_CHILD_DEPTH = 16;

interface OrgSocketState {
  readonly userId: string;
  readonly device?: string;
  readonly orgId: string;
  readonly isAdmin?: boolean;
}

interface ShareRow {
  chat_id: string;
  root_chat_id: string;
  owner_user_id: string;
  host_device_id: string;
  host_kind: HostKind;
  space_id: string | null;
  repo_id: string | null;
  github_repo: string | null;
  branch: string | null;
  title: string;
  org_role: OrgShareRole;
  local_terminal_opt_in: number;
  local_write_opt_in: number;
  owner_only_approvals: number;
  frozen: number;
  acl_version: number;
  updated_at: number;
  deleted_at: number | null;
}

interface ShareMemberRow {
  chat_id: string;
  user_id: string;
  role: ShareMemberRole;
  invited_by: string;
  created_at: number;
}

interface NotificationRow {
  id: string;
  recipient_user_id: string;
  kind: string;
  chat_id: string | null;
  actor_user_id: string;
  payload_json: string;
  created_at: number;
  read_at: number | null;
}

const isPlainObject = (value: unknown): value is Record<string, unknown> =>
  typeof value === "object" && value !== null && !Array.isArray(value);

const parseOptionalNullableString = (
  value: unknown,
  maxLen = 512
): { ok: true; value: string | null | undefined } | { ok: false } => {
  if (value === undefined) return { ok: true, value: undefined };
  if (value === null) return { ok: true, value: null };
  if (typeof value === "string" && value.length <= maxLen) return { ok: true, value };
  return { ok: false };
};

const toMemberRecord = (row: ShareMemberRow): ShareMemberRecord => ({
  userId: row.user_id,
  role: row.role,
  invitedBy: row.invited_by,
  createdAt: row.created_at
});

const toShareRecord = (
  row: ShareRow,
  orgId: string,
  members: readonly ShareMemberRecord[],
  role: ShareRole
): ShareRecord => ({
  chatId: row.chat_id,
  rootChatId: row.root_chat_id,
  orgId,
  ownerUserId: row.owner_user_id,
  hostDeviceId: row.host_device_id,
  hostKind: row.host_kind,
  spaceId: row.space_id,
  repoId: row.repo_id,
  githubRepo: row.github_repo,
  branch: row.branch,
  title: row.title,
  orgRole: row.org_role,
  localTerminalOptIn: row.local_terminal_opt_in !== 0,
  localWriteOptIn: row.local_write_opt_in !== 0,
  ownerOnlyApprovals: row.owner_only_approvals !== 0,
  frozen: row.frozen !== 0,
  aclVersion: row.acl_version,
  updatedAt: row.updated_at,
  role,
  members: [...members]
});

const toNotification = (row: NotificationRow): OrgNotification => {
  let payload: Record<string, unknown> = {};
  try {
    const parsed: unknown = JSON.parse(row.payload_json);
    if (isPlainObject(parsed)) payload = parsed;
  } catch {
  }
  return {
    id: row.id,
    recipientUserId: row.recipient_user_id,
    kind: row.kind,
    chatId: row.chat_id,
    actorUserId: row.actor_user_id,
    payload,
    createdAt: row.created_at,
    readAt: row.read_at
  };
};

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
    ctx.storage.sql.exec(
      `CREATE TABLE IF NOT EXISTS shares (
        chat_id TEXT PRIMARY KEY,
        root_chat_id TEXT NOT NULL,
        owner_user_id TEXT NOT NULL,
        host_device_id TEXT NOT NULL,
        host_kind TEXT NOT NULL,
        space_id TEXT,
        repo_id TEXT,
        github_repo TEXT,
        branch TEXT,
        title TEXT NOT NULL DEFAULT '',
        org_role TEXT NOT NULL,
        local_terminal_opt_in INTEGER NOT NULL,
        local_write_opt_in INTEGER NOT NULL,
        owner_only_approvals INTEGER NOT NULL,
        frozen INTEGER NOT NULL DEFAULT 0,
        acl_version INTEGER NOT NULL DEFAULT 1,
        updated_at INTEGER NOT NULL,
        deleted_at INTEGER
      )`
    );
    ctx.storage.sql.exec(
      `CREATE TABLE IF NOT EXISTS share_members (
        chat_id TEXT NOT NULL,
        user_id TEXT NOT NULL,
        role TEXT NOT NULL,
        invited_by TEXT NOT NULL,
        created_at INTEGER NOT NULL,
        PRIMARY KEY (chat_id, user_id)
      )`
    );
    ctx.storage.sql.exec("CREATE INDEX IF NOT EXISTS share_members_user ON share_members (user_id)");
    ctx.storage.sql.exec(
      `CREATE TABLE IF NOT EXISTS share_children (
        child_chat_id TEXT PRIMARY KEY,
        parent_chat_id TEXT NOT NULL,
        root_chat_id TEXT NOT NULL,
        created_at INTEGER NOT NULL
      )`
    );
    ctx.storage.sql.exec("CREATE INDEX IF NOT EXISTS share_children_root ON share_children (root_chat_id)");
    ctx.storage.sql.exec("CREATE INDEX IF NOT EXISTS share_children_parent ON share_children (parent_chat_id)");
    ctx.storage.sql.exec(
      `CREATE TABLE IF NOT EXISTS org_notifications (
        id TEXT PRIMARY KEY,
        recipient_user_id TEXT NOT NULL,
        kind TEXT NOT NULL,
        chat_id TEXT,
        actor_user_id TEXT NOT NULL,
        payload_json TEXT NOT NULL,
        created_at INTEGER NOT NULL,
        read_at INTEGER
      )`
    );
    ctx.storage.sql.exec(
      "CREATE INDEX IF NOT EXISTS org_notifications_recipient ON org_notifications (recipient_user_id, created_at DESC)"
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

  private ensureOrgId(candidate?: string | null): string {
    const existing = this.getMeta(ORG_ID_META_KEY);
    if (candidate && candidate.length > 0 && !existing) {
      this.setMeta(ORG_ID_META_KEY, candidate);
      return candidate;
    }
    return existing ?? candidate ?? "";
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

  private listRevokedUserIds(): string[] {
    return this.ctx.storage.sql
      .exec("SELECT user_id FROM revocations")
      .toArray()
      .map((r) => r.user_id as string);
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

  private readShareRow(chatId: string): ShareRow | undefined {
    const row = this.ctx.storage.sql
      .exec("SELECT * FROM shares WHERE chat_id = ?", chatId)
      .toArray()[0] as unknown as ShareRow | undefined;
    return row;
  }

  private readShareMembers(chatId: string): ShareMemberRecord[] {
    return (
      this.ctx.storage.sql
        .exec("SELECT * FROM share_members WHERE chat_id = ? ORDER BY created_at ASC, user_id ASC", chatId)
        .toArray() as unknown as ShareMemberRow[]
    ).map(toMemberRecord);
  }

  private resolveRoleForShareRow(
    share: ShareRow,
    members: readonly ShareMemberRecord[],
    userId: string,
    isAdmin: boolean
  ): ShareRole | null {
    if (share.deleted_at !== null) return null;
    if (this.isRevoked(userId)) return null;
    if (share.owner_user_id === userId) return "owner";
    if (share.host_kind === "org_cloud" && isAdmin) return "owner";
    const member = members.find((m) => m.userId === userId);
    const memberRole = member?.role;
    const orgRole = share.org_role;
    if (!memberRole && orgRole === "none") return null;
    return memberRole === "driver" || orgRole === "driver" ? "driver" : "viewer";
  }

  private canManageShare(share: ShareRow, userId: string, isAdmin: boolean): boolean {
    if (share.owner_user_id === userId) return true;
    return share.host_kind === "org_cloud" && isAdmin;
  }

  private async directoryMembership(orgId: string, userId: string): Promise<OrgMembershipStatus | undefined> {
    if (!orgId || !this.env.USER_DIRECTORY) return undefined;
    try {
      return await callUserDirectory(this.env, (d) => d.orgMembershipStatus(orgId, userId), {
        safeToRetry: true
      });
    } catch {
      return undefined;
    }
  }

  private async resolveIsAdmin(orgId: string, userId: string, hinted?: boolean): Promise<{ active: boolean; isAdmin: boolean; deletedOrg: boolean }> {
    if (hinted !== undefined) {
      return { active: true, isAdmin: hinted, deletedOrg: false };
    }
    const status = await this.directoryMembership(orgId, userId);
    if (!status) return { active: true, isAdmin: false, deletedOrg: false };
    if (status.orgDeleted) return { active: false, isAdmin: false, deletedOrg: true };
    if (status.anyMembersRecorded) {
      const active = !status.memberDeleted && status.memberStatus === "active";
      return { active, isAdmin: active && status.memberRole === "admin", deletedOrg: false };
    }
    return { active: true, isAdmin: false, deletedOrg: false };
  }

  private listVisibleShares(userId: string, isAdmin: boolean, orgId: string): ShareRecord[] {
    const shareRows = this.ctx.storage.sql
      .exec("SELECT * FROM shares WHERE deleted_at IS NULL ORDER BY updated_at DESC, chat_id ASC")
      .toArray() as unknown as ShareRow[];
    if (shareRows.length === 0) return [];
    const membersByChat = new Map<string, ShareMemberRecord[]>();
    for (const raw of this.ctx.storage.sql.exec(
      "SELECT * FROM share_members ORDER BY created_at ASC, user_id ASC"
    )) {
      const m = raw as unknown as ShareMemberRow;
      const list = membersByChat.get(m.chat_id) ?? [];
      list.push(toMemberRecord(m));
      membersByChat.set(m.chat_id, list);
    }
    const out: ShareRecord[] = [];
    for (const row of shareRows) {
      const members = membersByChat.get(row.chat_id) ?? [];
      const role = this.resolveRoleForShareRow(row, members, userId, isAdmin);
      if (role !== null) {
        out.push(toShareRecord(row, orgId, members, role));
      }
    }
    return out;
  }

  private resolveRootFromChildren(chatId: string): { root: string | null; cycle: boolean } {
    const visited = new Set<string>();
    let cur = chatId;
    let lastRoot: string | null = null;
    for (let depth = 0; depth < MAX_CHILD_DEPTH; depth++) {
      if (visited.has(cur)) return { root: null, cycle: true };
      visited.add(cur);
      const row = this.ctx.storage.sql
        .exec("SELECT parent_chat_id, root_chat_id FROM share_children WHERE child_chat_id = ?", cur)
        .toArray()[0] as { parent_chat_id: string; root_chat_id: string } | undefined;
      if (!row) {
        return { root: lastRoot, cycle: false };
      }
      lastRoot = row.root_chat_id;
      cur = row.parent_chat_id;
    }
    return { root: null, cycle: true };
  }

  private listChildIdsForRoot(rootChatId: string): string[] {
    return this.ctx.storage.sql
      .exec("SELECT child_chat_id FROM share_children WHERE root_chat_id = ?", rootChatId)
      .toArray()
      .map((r) => r.child_chat_id as string);
  }

  private snapshotSocketRoles(share: ShareRow | undefined, members: readonly ShareMemberRecord[]): Map<string, ShareRole | null> {
    const roles = new Map<string, ShareRole | null>();
    if (!share || share.deleted_at !== null) return roles;
    for (const ws of this.ctx.getWebSockets()) {
      const state = ws.deserializeAttachment() as OrgSocketState | null;
      if (!state || roles.has(state.userId)) continue;
      roles.set(state.userId, this.resolveRoleForShareRow(share, members, state.userId, Boolean(state.isAdmin)));
    }
    return roles;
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

  private sendNotificationToUser(notification: OrgNotification): void {
    const encoded = JSON.stringify({ type: "notification", notification });
    for (const ws of this.ctx.getWebSockets()) {
      if (ws.readyState !== WebSocket.OPEN) continue;
      const state = ws.deserializeAttachment() as OrgSocketState | null;
      if (!state || state.userId !== notification.recipientUserId) continue;
      try {
        ws.send(encoded);
      } catch {
      }
    }
  }

  private broadcastShareDelta(
    chatId: string,
    orgId: string,
    beforeRoles: Map<string, ShareRole | null>,
    afterShare: ShareRow | undefined,
    afterMembers: readonly ShareMemberRecord[]
  ): void {
    for (const ws of this.ctx.getWebSockets()) {
      if (ws.readyState !== WebSocket.OPEN) continue;
      const state = ws.deserializeAttachment() as OrgSocketState | null;
      if (!state || this.isRevoked(state.userId)) continue;
      const beforeRole = beforeRoles.get(state.userId) ?? null;
      const afterRole =
        afterShare && afterShare.deleted_at === null
          ? this.resolveRoleForShareRow(afterShare, afterMembers, state.userId, Boolean(state.isAdmin))
          : null;
      try {
        if (afterRole !== null) {
          ws.send(
            JSON.stringify({
              type: "share_upsert",
              share: toShareRecord(afterShare!, orgId, afterMembers, afterRole)
            })
          );
        } else if (beforeRole !== null) {
          ws.send(JSON.stringify({ type: "share_remove", chatId }));
        }
      } catch {
      }
    }
  }

  private async pushChatAclSync(
    chatIds: readonly string[],
    orgId: string,
    payload: Omit<AclSyncPayload, "chatId" | "orgId">
  ): Promise<void> {
    if (!this.env.CHAT_ROOMS || chatIds.length === 0) return;
    const unique = [...new Set(chatIds)];
    await Promise.allSettled(
      unique.map(async (targetChatId) => {
        const stub = this.env.CHAT_ROOMS.get(this.env.CHAT_ROOMS.idFromName(`chat2/${targetChatId}`));
        const body: AclSyncPayload = { ...payload, orgId, chatId: targetChatId };
        const res = await stub.fetch("https://chat/acl-sync", {
          method: "POST",
          headers: {
            [AUTH_USER_HEADER]: payload.ownerUserId,
            ...(orgId ? { [AUTH_ORG_HEADER]: orgId } : {}),
            "content-type": "application/json"
          },
          body: JSON.stringify(body)
        });
        await res.arrayBuffer().catch(() => {});
      })
    );
  }

  private syncPayloadForShare(
    share: ShareRow,
    members: readonly ShareMemberRecord[],
    revokedUserId?: string
  ): Omit<AclSyncPayload, "chatId" | "orgId"> {
    return {
      rootChatId: share.root_chat_id,
      ownerUserId: share.owner_user_id,
      hostKind: share.host_kind,
      orgRole: share.org_role,
      frozen: share.frozen !== 0,
      aclVersion: share.acl_version,
      deleted: share.deleted_at !== null,
      members: members.map((m) => ({ userId: m.userId, role: m.role })),
      ...(revokedUserId ? { revokedUserId } : {}),
      revokedUserIds: this.listRevokedUserIds()
    };
  }

  async resolveChatAccessDetail(chatId: string, userId: string): Promise<ChatAccessDetail> {
    if (this.checkPurged()) return { shareExists: false, revoked: false, access: null };
    const orgId = this.getMeta(ORG_ID_META_KEY) ?? "";
    const revokedInRoom = this.isRevoked(userId);
    const membership = await this.resolveIsAdmin(orgId, userId);
    if (membership.deletedOrg) return { shareExists: false, revoked: true, access: null };

    const gated = chatId.split("--sub--", 1)[0] || chatId;
    let rootChatId: string | null = null;
    const direct = this.readShareRow(chatId) ?? (gated !== chatId ? this.readShareRow(gated) : undefined);
    if (direct) {
      if (direct.deleted_at !== null) {
        return { shareExists: false, revoked: revokedInRoom, access: null };
      }
      rootChatId = direct.chat_id;
    } else {
      const childCheck = this.resolveRootFromChildren(chatId);
      const resolved =
        childCheck.root ??
        (!childCheck.cycle && gated !== chatId ? this.resolveRootFromChildren(gated).root : null);
      if (resolved) rootChatId = resolved;
    }

    if (!rootChatId) {
      return { shareExists: false, revoked: revokedInRoom, access: null };
    }
    const share = this.readShareRow(rootChatId);
    if (!share || share.deleted_at !== null) {
      return { shareExists: false, revoked: revokedInRoom, access: null };
    }
    if (revokedInRoom || !membership.active) {
      return { shareExists: true, revoked: revokedInRoom, access: null };
    }
    const members = this.readShareMembers(share.chat_id);
    const role = this.resolveRoleForShareRow(share, members, userId, membership.isAdmin);
    if (role === null) {
      return { shareExists: true, revoked: false, access: null };
    }
    return {
      shareExists: true,
      revoked: false,
      access: {
        chatId: share.chat_id,
        rootChatId: share.root_chat_id,
        orgId,
        ownerUserId: share.owner_user_id,
        hostDeviceId: share.host_device_id,
        hostKind: share.host_kind,
        orgRole: share.org_role,
        role,
        frozen: share.frozen !== 0,
        localTerminalOptIn: share.local_terminal_opt_in !== 0,
        localWriteOptIn: share.local_write_opt_in !== 0,
        ownerOnlyApprovals: share.owner_only_approvals !== 0,
        aclVersion: share.acl_version,
        members
      }
    };
  }

  async resolveChatAccess(chatId: string, userId: string): Promise<ResolvedChatAccess | null> {
    const detail = await this.resolveChatAccessDetail(chatId, userId);
    return detail.access;
  }

  resolveChildRoot(chatId: string): string | null {
    if (this.checkPurged()) return null;
    const direct = this.resolveRootFromChildren(chatId);
    if (direct.cycle) return null;
    if (direct.root) return direct.root;
    const gated = chatId.split("--sub--", 1)[0] || chatId;
    if (gated !== chatId) {
      const sub = this.resolveRootFromChildren(gated);
      return sub.cycle ? null : sub.root;
    }
    return null;
  }

  isDeviceBlockedForUser(deviceId: string, userId: string): boolean {
    if (this.checkPurged()) return false;
    if (this.isRevoked(userId)) return true;
    const rows = this.ctx.storage.sql
      .exec("SELECT owner_user_id FROM shares WHERE host_device_id = ? AND deleted_at IS NULL", deviceId)
      .toArray();
    if (rows.length === 0) return false;
    return rows.some((r) => r.owner_user_id !== userId);
  }

  async recordMentionNotifications(input: MentionNotificationInput): Promise<number> {
    if (this.checkPurged()) return 0;
    const orgId = this.getMeta(ORG_ID_META_KEY) ?? "";
    const recipients = [...new Set(input.mentions)]
      .filter((id) => typeof id === "string" && USER_ID_RE.test(id) && id !== input.actorUserId);
    if (recipients.length === 0) return 0;

    const gated = input.chatId.split("--sub--", 1)[0] || input.chatId;
    const hasShare =
      this.readShareRow(input.chatId)?.deleted_at === null ||
      this.readShareRow(gated)?.deleted_at === null ||
      this.resolveChildRoot(input.chatId) !== null;

    const now = Date.now();
    const created: OrgNotification[] = [];
    for (const recipient of recipients) {
      if (this.isRevoked(recipient)) continue;
      if (hasShare) {
        const access = await this.resolveChatAccess(input.chatId, recipient);
        if (!access) continue;
      } else if (orgId) {
        const membership = await this.resolveIsAdmin(orgId, recipient);
        if (!membership.active) continue;
      }
      const id = `notif_${crypto.randomUUID().replaceAll("-", "")}`;
      const payload: Record<string, unknown> = {
        commentId: input.commentId,
        ...(input.bodyPreview !== undefined ? { bodyPreview: input.bodyPreview } : {}),
        ...(input.replyToMessageId !== undefined ? { replyToMessageId: input.replyToMessageId } : {})
      };
      this.ctx.storage.sql.exec(
        `INSERT INTO org_notifications (id, recipient_user_id, kind, chat_id, actor_user_id, payload_json, created_at, read_at)
         VALUES (?, ?, 'mention', ?, ?, ?, ?, NULL)`,
        id,
        recipient,
        input.chatId,
        input.actorUserId,
        JSON.stringify(payload),
        now
      );
      created.push({
        id,
        recipientUserId: recipient,
        kind: "mention",
        chatId: input.chatId,
        actorUserId: input.actorUserId,
        payload,
        createdAt: now,
        readAt: null
      });
    }
    for (const note of created) {
      this.sendNotificationToUser(note);
    }
    return created.length;
  }

  async onMemberRevoked(userId: string): Promise<number> {
    if (this.checkPurged()) return this.getRevocationEpoch();
    const now = Date.now();
    const orgId = this.getMeta(ORG_ID_META_KEY) ?? "";

    const { nextEpoch, modifiedChatIds, allAffectedChatIds } = this.ctx.storage.transactionSync(() => {
      const epoch = this.getRevocationEpoch() + 1;
      this.setMeta(REVOCATION_EPOCH_META_KEY, String(epoch));
      this.ctx.storage.sql.exec(
        `INSERT INTO revocations (user_id, revoked_at, epoch) VALUES (?, ?, ?)
         ON CONFLICT (user_id) DO UPDATE SET revoked_at = excluded.revoked_at, epoch = excluded.epoch`,
        userId,
        now,
        epoch
      );

      const memberChats = this.ctx.storage.sql
        .exec("SELECT DISTINCT chat_id FROM share_members WHERE user_id = ?", userId)
        .toArray()
        .map((r) => r.chat_id as string);
      const ownedRows = this.ctx.storage.sql
        .exec("SELECT chat_id, host_kind FROM shares WHERE owner_user_id = ? AND deleted_at IS NULL", userId)
        .toArray() as Array<{ chat_id: string; host_kind: HostKind }>;
      const wholeOrgChats = this.ctx.storage.sql
        .exec("SELECT chat_id FROM shares WHERE org_role != 'none' AND deleted_at IS NULL")
        .toArray()
        .map((r) => r.chat_id as string);

      this.ctx.storage.sql.exec("DELETE FROM share_members WHERE user_id = ?", userId);

      const modified = new Set<string>(memberChats);
      for (const owned of ownedRows) {
        modified.add(owned.chat_id);
        if (owned.host_kind === "local" || owned.host_kind === "personal_cloud") {
          this.ctx.storage.sql.exec(
            "UPDATE shares SET frozen = 1, acl_version = acl_version + 1, updated_at = ? WHERE chat_id = ? AND deleted_at IS NULL",
            now,
            owned.chat_id
          );
        } else {
          this.ctx.storage.sql.exec(
            "UPDATE shares SET acl_version = acl_version + 1, updated_at = ? WHERE chat_id = ? AND deleted_at IS NULL",
            now,
            owned.chat_id
          );
        }
      }
      for (const chatId of memberChats) {
        if (ownedRows.some((o) => o.chat_id === chatId)) continue;
        this.ctx.storage.sql.exec(
          "UPDATE shares SET acl_version = acl_version + 1, updated_at = ? WHERE chat_id = ? AND deleted_at IS NULL",
          now,
          chatId
        );
      }

      const allAffected = new Set<string>([...modified, ...wholeOrgChats]);
      return {
        nextEpoch: epoch,
        modifiedChatIds: [...modified],
        allAffectedChatIds: [...allAffected]
      };
    });

    for (const ws of this.ctx.getWebSockets()) {
      const state = ws.deserializeAttachment() as OrgSocketState | null;
      if (state?.userId !== userId) continue;
      try {
        ws.close(4403, "membership_revoked");
      } catch {
      }
    }

    this.broadcast({ type: "member_revoked", userId, epoch: nextEpoch });

    for (const chatId of modifiedChatIds) {
      const share = this.readShareRow(chatId);
      if (!share || share.deleted_at !== null) continue;
      const members = this.readShareMembers(chatId);
      for (const ws of this.ctx.getWebSockets()) {
        if (ws.readyState !== WebSocket.OPEN) continue;
        const state = ws.deserializeAttachment() as OrgSocketState | null;
        if (!state || this.isRevoked(state.userId)) continue;
        const role = this.resolveRoleForShareRow(share, members, state.userId, Boolean(state.isAdmin));
        if (role !== null) {
          try {
            ws.send(JSON.stringify({ type: "share_upsert", share: toShareRecord(share, orgId, members, role) }));
          } catch {
          }
        }
      }
    }

    const syncTasks: Promise<void>[] = [];
    for (const chatId of allAffectedChatIds) {
      const share = this.readShareRow(chatId);
      if (!share || share.deleted_at !== null) continue;
      const members = this.readShareMembers(chatId);
      const targets = [chatId, ...this.listChildIdsForRoot(chatId)];
      syncTasks.push(this.pushChatAclSync(targets, orgId, this.syncPayloadForShare(share, members, userId)));
    }
    await Promise.allSettled(syncTasks);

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

    const headerOrgId = url.searchParams.get("orgId") ?? request.headers.get(AUTH_ORG_HEADER);
    const orgId = this.ensureOrgId(headerOrgId);
    const adminHeader = request.headers.get(AUTH_ORG_ADMIN_HEADER);
    const hintedAdmin = adminHeader === "1" ? true : adminHeader === "0" ? false : undefined;

    if (url.pathname === "/ws") {
      if (request.headers.get("upgrade")?.toLowerCase() !== "websocket") {
        return json({ error: "expected websocket" }, 426);
      }
      const { isAdmin } = await this.resolveIsAdmin(orgId, userId, hintedAdmin);
      const device = url.searchParams.get("device") ?? undefined;
      const pair = new WebSocketPair();
      const state: OrgSocketState = { userId, ...(device ? { device } : {}), orgId, isAdmin };
      this.ctx.acceptWebSocket(pair[1], [`user:${userId}`]);
      pair[1].serializeAttachment(state);
      pair[1].send(
        JSON.stringify({
          type: "hello",
          orgId,
          policies: this.readPolicies(),
          revocationEpoch: this.getRevocationEpoch(),
          shares: this.listVisibleShares(userId, isAdmin, orgId)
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

    if (url.pathname === "/shares" && request.method === "GET") {
      const { isAdmin } = await this.resolveIsAdmin(orgId, userId, hintedAdmin);
      return json({ shares: this.listVisibleShares(userId, isAdmin, orgId) });
    }

    if (url.pathname === "/shares/children" && request.method === "POST") {
      return this.handleRegisterChild(request, userId, orgId, hintedAdmin);
    }

    const shareMemberMatch = url.pathname.match(/^\/shares\/([A-Za-z0-9_-]{1,128})\/members\/([A-Za-z0-9_.:-]{1,128})$/);
    if (shareMemberMatch && request.method === "DELETE") {
      return this.handleRemoveShareMember(
        shareMemberMatch[1]!,
        shareMemberMatch[2]!,
        userId,
        orgId,
        hintedAdmin
      );
    }

    const shareMembersMatch = url.pathname.match(/^\/shares\/([A-Za-z0-9_-]{1,128})\/members$/);
    if (shareMembersMatch && request.method === "POST") {
      return this.handleAddShareMember(request, shareMembersMatch[1]!, userId, orgId, hintedAdmin);
    }

    const shareMatch = url.pathname.match(/^\/shares\/([A-Za-z0-9_-]{1,128})$/);
    if (shareMatch) {
      const chatId = shareMatch[1]!;
      if (request.method === "GET") {
        return this.handleGetShare(chatId, userId, orgId, hintedAdmin);
      }
      if (request.method === "PUT") {
        return this.handlePutShare(request, chatId, userId, orgId, hintedAdmin);
      }
      if (request.method === "DELETE") {
        return this.handleDeleteShare(chatId, userId, orgId, hintedAdmin);
      }
    }

    if (url.pathname === "/notifications" && request.method === "GET") {
      const rows = this.ctx.storage.sql
        .exec(
          "SELECT * FROM org_notifications WHERE recipient_user_id = ? ORDER BY created_at DESC LIMIT 100",
          userId
        )
        .toArray() as unknown as NotificationRow[];
      return json({ notifications: rows.map(toNotification) });
    }

    const notifReadMatch = url.pathname.match(/^\/notifications\/([A-Za-z0-9_-]{1,128})\/read$/);
    if (notifReadMatch && request.method === "POST") {
      const id = notifReadMatch[1]!;
      const updated = this.ctx.storage.sql
        .exec(
          "UPDATE org_notifications SET read_at = COALESCE(read_at, ?) WHERE id = ? AND recipient_user_id = ? RETURNING id",
          Date.now(),
          id,
          userId
        )
        .toArray();
      if (updated.length === 0) return json({ error: "not_found" }, 404);
      return json({ ok: true });
    }

    return json({ error: "not_found" }, 404);
  }

  private async handleGetShare(
    chatId: string,
    userId: string,
    orgId: string,
    hintedAdmin?: boolean
  ): Promise<Response> {
    const share = this.readShareRow(chatId);
    if (!share || share.deleted_at !== null) return json({ error: "not_found" }, 404);
    const { isAdmin } = await this.resolveIsAdmin(orgId, userId, hintedAdmin);
    const members = this.readShareMembers(chatId);
    const role = this.resolveRoleForShareRow(share, members, userId, isAdmin);
    if (role === null) return json({ error: "forbidden" }, 403);
    return json({ share: toShareRecord(share, orgId, members, role) });
  }

  private async handlePutShare(
    request: Request,
    chatId: string,
    userId: string,
    orgId: string,
    hintedAdmin?: boolean
  ): Promise<Response> {
    const raw = await readJsonBody(request, MAX_SHARE_BODY_BYTES);
    if (!isPlainObject(raw)) return json({ error: "invalid", message: "Expected JSON object." }, 400);

    const { isAdmin } = await this.resolveIsAdmin(orgId, userId, hintedAdmin);
    const existing = this.readShareRow(chatId);
    if (existing && !this.canManageShare(existing, userId, isAdmin)) {
      return json({ error: "forbidden" }, 403);
    }

    const activeExisting = existing && existing.deleted_at === null ? existing : undefined;

    if (raw.hostKind !== undefined && !isHostKind(raw.hostKind)) {
      return json({ error: "invalid", message: "Invalid hostKind." }, 400);
    }
    const hostKind: HostKind = (raw.hostKind as HostKind | undefined) ?? activeExisting?.host_kind ?? "local";

    if (!existing && hostKind !== "org_cloud" && this.env.CHAT_ROOMS) {
      try {
        const chatStub = this.env.CHAT_ROOMS.get(this.env.CHAT_ROOMS.idFromName(`chat2/${chatId}`));
        const ownerRes = await chatStub.fetch("https://chat/acl-owner", {
          headers: { [AUTH_USER_HEADER]: userId }
        });
        if (ownerRes.status === 410) return json({ error: "gone" }, 410);
        if (ownerRes.ok) {
          const { owner } = (await ownerRes.json()) as { owner?: string | null };
          if (owner && owner !== userId) {
            return json({ error: "forbidden" }, 403);
          }
        }
      } catch {
      }
    }

    if (raw.rootChatId !== undefined && (typeof raw.rootChatId !== "string" || !ID_RE.test(raw.rootChatId))) {
      return json({ error: "invalid", message: "Invalid rootChatId." }, 400);
    }
    const rootChatId = (raw.rootChatId as string | undefined) ?? activeExisting?.root_chat_id ?? chatId;

    if (raw.hostDeviceId !== undefined && (typeof raw.hostDeviceId !== "string" || raw.hostDeviceId.length > 128)) {
      return json({ error: "invalid", message: "Invalid hostDeviceId." }, 400);
    }
    const hostDeviceId = (raw.hostDeviceId as string | undefined) ?? activeExisting?.host_device_id ?? "";

    const spaceIdParsed = parseOptionalNullableString(raw.spaceId);
    const repoIdParsed = parseOptionalNullableString(raw.repoId);
    const githubRepoParsed = parseOptionalNullableString(raw.githubRepo);
    const branchParsed = parseOptionalNullableString(raw.branch);
    if (!spaceIdParsed.ok || !repoIdParsed.ok || !githubRepoParsed.ok || !branchParsed.ok) {
      return json({ error: "invalid", message: "Invalid metadata field." }, 400);
    }
    const spaceId = spaceIdParsed.value !== undefined ? spaceIdParsed.value : (activeExisting?.space_id ?? null);
    const repoId = repoIdParsed.value !== undefined ? repoIdParsed.value : (activeExisting?.repo_id ?? null);
    const githubRepo = githubRepoParsed.value !== undefined ? githubRepoParsed.value : (activeExisting?.github_repo ?? null);
    const branch = branchParsed.value !== undefined ? branchParsed.value : (activeExisting?.branch ?? null);

    if (raw.title !== undefined && (typeof raw.title !== "string" || raw.title.length > 512)) {
      return json({ error: "invalid", message: "Invalid title." }, 400);
    }
    const title = (raw.title as string | undefined) ?? activeExisting?.title ?? "";

    if (raw.orgRole !== undefined && !isOrgShareRole(raw.orgRole)) {
      return json({ error: "invalid", message: "Invalid orgRole." }, 400);
    }
    const orgRole: OrgShareRole = (raw.orgRole as OrgShareRole | undefined) ?? activeExisting?.org_role ?? "none";

    for (const key of ["localTerminalOptIn", "localWriteOptIn", "ownerOnlyApprovals", "frozen"] as const) {
      if (raw[key] !== undefined && typeof raw[key] !== "boolean") {
        return json({ error: "invalid", message: `Invalid ${key}.` }, 400);
      }
    }

    const policies = this.readPolicies();
    const localTerminalOptIn =
      (raw.localTerminalOptIn as boolean | undefined) ??
      (activeExisting ? activeExisting.local_terminal_opt_in !== 0 : false);
    const localWriteOptIn =
      (raw.localWriteOptIn as boolean | undefined) ??
      (activeExisting ? activeExisting.local_write_opt_in !== 0 : false);
    const ownerOnlyApprovals =
      (raw.ownerOnlyApprovals as boolean | undefined) ??
      (activeExisting
        ? activeExisting.owner_only_approvals !== 0
        : hostKind === "local"
          ? policies.defaultLocalApprovalOwnerOnly
          : false);
    const frozen =
      (raw.frozen as boolean | undefined) ?? (activeExisting ? activeExisting.frozen !== 0 : false);

    const ownerUserId = activeExisting?.owner_user_id ?? userId;

    let validatedMembers: Array<{ userId: string; role: ShareMemberRole }> | undefined;
    if (raw.members !== undefined) {
      if (!Array.isArray(raw.members) || raw.members.length > MAX_SHARE_MEMBERS) {
        return json({ error: "invalid", message: "Invalid members list." }, 400);
      }
      const seen = new Set<string>();
      validatedMembers = [];
      for (const entry of raw.members) {
        if (!isPlainObject(entry)) {
          return json({ error: "invalid", message: "Invalid member entry." }, 400);
        }
        const memberUserId = entry.userId;
        const memberRole = entry.role;
        if (
          typeof memberUserId !== "string" ||
          !USER_ID_RE.test(memberUserId) ||
          !isShareMemberRole(memberRole)
        ) {
          return json({ error: "invalid", message: "Invalid member userId or role." }, 400);
        }
        if (seen.has(memberUserId)) {
          return json({ error: "invalid", message: "Duplicate member userId." }, 400);
        }
        seen.add(memberUserId);
        if (this.isRevoked(memberUserId)) {
          return json({ error: "membership_revoked", message: "Cannot add revoked user." }, 403);
        }
        if (memberUserId === ownerUserId) continue;
        validatedMembers.push({ userId: memberUserId, role: memberRole });
      }
    }

    if (orgRole !== "none" && !policies.allowWholeOrgShare) {
      return json(
        { error: "policy_denied", message: "Whole-organization sharing is disabled by organization policy." },
        403
      );
    }

    const existingMembers = this.readShareMembers(chatId);
    const effectiveMemberRoles = validatedMembers ?? existingMembers;
    if (
      hostKind === "local" &&
      !policies.allowLocalHostDrivers &&
      (orgRole === "driver" || effectiveMemberRoles.some((m) => m.role === "driver"))
    ) {
      return json(
        { error: "policy_denied", message: "Local host drivers are disabled by organization policy." },
        403
      );
    }

    const beforeRoles = this.snapshotSocketRoles(activeExisting, existingMembers);
    const now = Date.now();
    const nextAclVersion = (existing?.acl_version ?? 0) + 1;

    const createdNotifications: OrgNotification[] = [];
    this.ctx.storage.transactionSync(() => {
      this.ctx.storage.sql.exec(
        `INSERT INTO shares (
           chat_id, root_chat_id, owner_user_id, host_device_id, host_kind,
           space_id, repo_id, github_repo, branch, title, org_role,
           local_terminal_opt_in, local_write_opt_in, owner_only_approvals,
           frozen, acl_version, updated_at, deleted_at
         ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, NULL)
         ON CONFLICT (chat_id) DO UPDATE SET
           root_chat_id = excluded.root_chat_id,
           host_device_id = excluded.host_device_id,
           host_kind = excluded.host_kind,
           space_id = excluded.space_id,
           repo_id = excluded.repo_id,
           github_repo = excluded.github_repo,
           branch = excluded.branch,
           title = excluded.title,
           org_role = excluded.org_role,
           local_terminal_opt_in = excluded.local_terminal_opt_in,
           local_write_opt_in = excluded.local_write_opt_in,
           owner_only_approvals = excluded.owner_only_approvals,
           frozen = excluded.frozen,
           acl_version = excluded.acl_version,
           updated_at = excluded.updated_at,
           deleted_at = NULL`,
        chatId,
        rootChatId,
        ownerUserId,
        hostDeviceId,
        hostKind,
        spaceId,
        repoId,
        githubRepo,
        branch,
        title,
        orgRole,
        localTerminalOptIn ? 1 : 0,
        localWriteOptIn ? 1 : 0,
        ownerOnlyApprovals ? 1 : 0,
        frozen ? 1 : 0,
        nextAclVersion,
        now
      );

      if (validatedMembers !== undefined) {
        const prevMap = new Map(existingMembers.map((m) => [m.userId, m]));
        this.ctx.storage.sql.exec("DELETE FROM share_members WHERE chat_id = ?", chatId);
        for (const m of validatedMembers) {
          const prev = prevMap.get(m.userId);
          const invitedBy = prev?.invitedBy ?? userId;
          const createdAt = prev?.createdAt ?? now;
          this.ctx.storage.sql.exec(
            "INSERT INTO share_members (chat_id, user_id, role, invited_by, created_at) VALUES (?, ?, ?, ?, ?)",
            chatId,
            m.userId,
            m.role,
            invitedBy,
            createdAt
          );
          if (!prev && m.userId !== userId) {
            const notifId = `notif_${crypto.randomUUID().replaceAll("-", "")}`;
            const payload = { role: m.role, title };
            this.ctx.storage.sql.exec(
              `INSERT INTO org_notifications (id, recipient_user_id, kind, chat_id, actor_user_id, payload_json, created_at, read_at)
               VALUES (?, ?, 'share_invited', ?, ?, ?, ?, NULL)`,
              notifId,
              m.userId,
              chatId,
              userId,
              JSON.stringify(payload),
              now
            );
            createdNotifications.push({
              id: notifId,
              recipientUserId: m.userId,
              kind: "share_invited",
              chatId,
              actorUserId: userId,
              payload,
              createdAt: now,
              readAt: null
            });
          }
        }
      }
    });

    const saved = this.readShareRow(chatId)!;
    const savedMembers = this.readShareMembers(chatId);
    const callerRole = this.resolveRoleForShareRow(saved, savedMembers, userId, isAdmin) ?? "owner";

    this.broadcastShareDelta(chatId, orgId, beforeRoles, saved, savedMembers);
    for (const note of createdNotifications) {
      this.sendNotificationToUser(note);
    }

    const targets = [chatId, ...this.listChildIdsForRoot(chatId)];
    await this.pushChatAclSync(targets, orgId, this.syncPayloadForShare(saved, savedMembers));

    return json({ share: toShareRecord(saved, orgId, savedMembers, callerRole) });
  }

  private async handleDeleteShare(
    chatId: string,
    userId: string,
    orgId: string,
    hintedAdmin?: boolean
  ): Promise<Response> {
    const share = this.readShareRow(chatId);
    if (!share || share.deleted_at !== null) return json({ error: "not_found" }, 404);
    const { isAdmin } = await this.resolveIsAdmin(orgId, userId, hintedAdmin);
    if (!this.canManageShare(share, userId, isAdmin)) return json({ error: "forbidden" }, 403);

    const existingMembers = this.readShareMembers(chatId);
    const beforeRoles = this.snapshotSocketRoles(share, existingMembers);
    const now = Date.now();
    const nextAclVersion = share.acl_version + 1;

    this.ctx.storage.transactionSync(() => {
      this.ctx.storage.sql.exec(
        "UPDATE shares SET deleted_at = ?, acl_version = ?, updated_at = ? WHERE chat_id = ?",
        now,
        nextAclVersion,
        now,
        chatId
      );
      this.ctx.storage.sql.exec("DELETE FROM share_members WHERE chat_id = ?", chatId);
    });

    const updated = this.readShareRow(chatId)!;
    this.broadcastShareDelta(chatId, orgId, beforeRoles, updated, []);
    const targets = [chatId, ...this.listChildIdsForRoot(chatId)];
    await this.pushChatAclSync(targets, orgId, this.syncPayloadForShare(updated, []));

    return json({ ok: true });
  }

  private async handleAddShareMember(
    request: Request,
    chatId: string,
    userId: string,
    orgId: string,
    hintedAdmin?: boolean
  ): Promise<Response> {
    const share = this.readShareRow(chatId);
    if (!share || share.deleted_at !== null) return json({ error: "not_found" }, 404);
    const { isAdmin } = await this.resolveIsAdmin(orgId, userId, hintedAdmin);
    if (!this.canManageShare(share, userId, isAdmin)) return json({ error: "forbidden" }, 403);

    const raw = await readJsonBody(request, 16 * 1024);
    if (!isPlainObject(raw)) return json({ error: "invalid", message: "Expected JSON object." }, 400);
    const targetUserId = raw.userId;
    const role = raw.role;
    if (typeof targetUserId !== "string" || !USER_ID_RE.test(targetUserId) || !isShareMemberRole(role)) {
      return json({ error: "invalid", message: "Expected { userId, role: 'viewer'|'driver' }." }, 400);
    }
    if (targetUserId === share.owner_user_id) {
      return json({ error: "invalid", message: "Cannot add owner as share member." }, 400);
    }
    if (this.isRevoked(targetUserId)) {
      return json({ error: "membership_revoked", message: "Cannot add revoked user." }, 403);
    }

    const policies = this.readPolicies();
    if (share.host_kind === "local" && role === "driver" && !policies.allowLocalHostDrivers) {
      return json(
        { error: "policy_denied", message: "Local host drivers are disabled by organization policy." },
        403
      );
    }

    const existingMembers = this.readShareMembers(chatId);
    const beforeRoles = this.snapshotSocketRoles(share, existingMembers);
    const now = Date.now();
    const nextAclVersion = share.acl_version + 1;
    let notification: OrgNotification | undefined;

    this.ctx.storage.transactionSync(() => {
      this.ctx.storage.sql.exec(
        `INSERT INTO share_members (chat_id, user_id, role, invited_by, created_at) VALUES (?, ?, ?, ?, ?)
         ON CONFLICT (chat_id, user_id) DO UPDATE SET role = excluded.role`,
        chatId,
        targetUserId,
        role,
        userId,
        now
      );
      this.ctx.storage.sql.exec(
        "UPDATE shares SET acl_version = ?, updated_at = ? WHERE chat_id = ?",
        nextAclVersion,
        now,
        chatId
      );
      if (targetUserId !== userId) {
        const notifId = `notif_${crypto.randomUUID().replaceAll("-", "")}`;
        const payload = { role, title: share.title };
        this.ctx.storage.sql.exec(
          `INSERT INTO org_notifications (id, recipient_user_id, kind, chat_id, actor_user_id, payload_json, created_at, read_at)
           VALUES (?, ?, 'share_invited', ?, ?, ?, ?, NULL)`,
          notifId,
          targetUserId,
          chatId,
          userId,
          JSON.stringify(payload),
          now
        );
        notification = {
          id: notifId,
          recipientUserId: targetUserId,
          kind: "share_invited",
          chatId,
          actorUserId: userId,
          payload,
          createdAt: now,
          readAt: null
        };
      }
    });

    const saved = this.readShareRow(chatId)!;
    const savedMembers = this.readShareMembers(chatId);
    const callerRole = this.resolveRoleForShareRow(saved, savedMembers, userId, isAdmin) ?? "owner";

    this.broadcastShareDelta(chatId, orgId, beforeRoles, saved, savedMembers);
    if (notification) this.sendNotificationToUser(notification);

    const targets = [chatId, ...this.listChildIdsForRoot(chatId)];
    await this.pushChatAclSync(targets, orgId, this.syncPayloadForShare(saved, savedMembers));

    return json({ share: toShareRecord(saved, orgId, savedMembers, callerRole) });
  }

  private async handleRemoveShareMember(
    chatId: string,
    memberUserId: string,
    userId: string,
    orgId: string,
    hintedAdmin?: boolean
  ): Promise<Response> {
    const share = this.readShareRow(chatId);
    if (!share || share.deleted_at !== null) return json({ error: "not_found" }, 404);
    const { isAdmin } = await this.resolveIsAdmin(orgId, userId, hintedAdmin);
    if (!this.canManageShare(share, userId, isAdmin)) return json({ error: "forbidden" }, 403);

    const existingMembers = this.readShareMembers(chatId);
    const beforeRoles = this.snapshotSocketRoles(share, existingMembers);
    const now = Date.now();
    const nextAclVersion = share.acl_version + 1;

    this.ctx.storage.transactionSync(() => {
      this.ctx.storage.sql.exec(
        "DELETE FROM share_members WHERE chat_id = ? AND user_id = ?",
        chatId,
        memberUserId
      );
      this.ctx.storage.sql.exec(
        "UPDATE shares SET acl_version = ?, updated_at = ? WHERE chat_id = ?",
        nextAclVersion,
        now,
        chatId
      );
    });

    const saved = this.readShareRow(chatId)!;
    const savedMembers = this.readShareMembers(chatId);
    const callerRole = this.resolveRoleForShareRow(saved, savedMembers, userId, isAdmin) ?? "owner";

    this.broadcastShareDelta(chatId, orgId, beforeRoles, saved, savedMembers);

    const targets = [chatId, ...this.listChildIdsForRoot(chatId)];
    await this.pushChatAclSync(targets, orgId, this.syncPayloadForShare(saved, savedMembers));

    return json({ share: toShareRecord(saved, orgId, savedMembers, callerRole) });
  }

  private async handleRegisterChild(
    request: Request,
    userId: string,
    orgId: string,
    hintedAdmin?: boolean
  ): Promise<Response> {
    const raw = await readJsonBody(request, 16 * 1024);
    if (!isPlainObject(raw)) return json({ error: "invalid", message: "Expected JSON object." }, 400);
    const { childChatId, parentChatId, rootChatId } = raw;
    if (
      typeof childChatId !== "string" ||
      !ID_RE.test(childChatId) ||
      typeof parentChatId !== "string" ||
      !ID_RE.test(parentChatId)
    ) {
      return json({ error: "invalid", message: "Invalid childChatId or parentChatId." }, 400);
    }
    if (rootChatId !== undefined && (typeof rootChatId !== "string" || !ID_RE.test(rootChatId))) {
      return json({ error: "invalid", message: "Invalid rootChatId." }, 400);
    }
    if (childChatId === parentChatId || rootChatId === childChatId) {
      return json({ error: "cycle", message: "A chat cannot be its own child." }, 400);
    }

    // Walk up parentChatId's ancestry bounded & cycle-safe while ensuring childChatId is not an ancestor.
    const visited = new Set<string>([childChatId]);
    let cur = parentChatId;
    let ancestorRoot: string | null = null;
    for (let depth = 0; depth < MAX_CHILD_DEPTH; depth++) {
      if (visited.has(cur)) {
        return json({ error: "cycle", message: "Cycle detected in share_children." }, 400);
      }
      visited.add(cur);
      const row = this.ctx.storage.sql
        .exec("SELECT parent_chat_id, root_chat_id FROM share_children WHERE child_chat_id = ?", cur)
        .toArray()[0] as { parent_chat_id: string; root_chat_id: string } | undefined;
      if (!row) break;
      ancestorRoot = row.root_chat_id;
      cur = row.parent_chat_id;
      if (depth === MAX_CHILD_DEPTH - 1) {
        return json({ error: "too_deep", message: "Delegation depth limit exceeded." }, 400);
      }
    }

    const parentShare = this.readShareRow(parentChatId);
    let resolvedRoot: string | null = null;
    if (parentShare && parentShare.deleted_at === null) {
      if (rootChatId !== undefined && rootChatId !== parentChatId) {
        return json({ error: "invalid_root", message: "rootChatId must match shared parentChatId." }, 400);
      }
      resolvedRoot = parentChatId;
    } else if (ancestorRoot) {
      if (rootChatId !== undefined && rootChatId !== ancestorRoot) {
        return json({ error: "invalid_root", message: "rootChatId does not match parent lineage." }, 400);
      }
      resolvedRoot = ancestorRoot;
    } else if (rootChatId !== undefined) {
      const explicitRoot = this.readShareRow(rootChatId);
      if (explicitRoot && explicitRoot.deleted_at === null) {
        resolvedRoot = rootChatId;
      }
    }

    if (!resolvedRoot) {
      return json({ error: "not_found", message: "Parent or root share not found." }, 404);
    }

    const rootShare = this.readShareRow(resolvedRoot);
    if (!rootShare || rootShare.deleted_at !== null) {
      return json({ error: "not_found", message: "Root share not found." }, 404);
    }

    const { isAdmin } = await this.resolveIsAdmin(orgId, userId, hintedAdmin);
    const members = this.readShareMembers(resolvedRoot);
    const role = this.resolveRoleForShareRow(rootShare, members, userId, isAdmin);
    if (role !== "owner" && role !== "driver") {
      return json({ error: "forbidden" }, 403);
    }
    if (rootShare.frozen !== 0) {
      return json({ error: "frozen", message: "Share is frozen." }, 403);
    }

    const childOwnShare = this.readShareRow(childChatId);
    if (childOwnShare && childOwnShare.deleted_at === null && childOwnShare.owner_user_id !== rootShare.owner_user_id) {
      return json({ error: "forbidden" }, 403);
    }

    const now = Date.now();
    this.ctx.storage.transactionSync(() => {
      this.ctx.storage.sql.exec(
        `INSERT INTO share_children (child_chat_id, parent_chat_id, root_chat_id, created_at)
         VALUES (?, ?, ?, ?)
         ON CONFLICT (child_chat_id) DO UPDATE SET
           parent_chat_id = excluded.parent_chat_id,
           root_chat_id = excluded.root_chat_id`,
        childChatId,
        parentChatId,
        resolvedRoot,
        now
      );
      this.ctx.storage.sql.exec(
        "UPDATE share_children SET root_chat_id = ? WHERE root_chat_id = ?",
        resolvedRoot,
        childChatId
      );
    });

    await this.pushChatAclSync([childChatId], orgId, this.syncPayloadForShare(rootShare, members));

    return json({ childChatId, parentChatId, rootChatId: resolvedRoot });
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
