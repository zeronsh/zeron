// Account deletion, as promised in the privacy policy (apps/landing/src/pages/privacy.astro):
// the account, profile and organization membership; chats, projects, devices
// and their backups; connected agent and GitHub accounts; cloud machines.
// Billing records (Cloud metering, credits, Stripe) are kept as long as tax
// and accounting law requires.
//
// The WorkOS user is deleted synchronously by the caller (admin or the user)
// so sign-in stops at once. Everything else runs in AccountPurgeWorkflow: a
// heavy user can own thousands of chat rooms, which is more subrequests than
// one Worker invocation may make, and every step must be retried until done.
//
// Durable Object storage is wiped with deleteAll(); Cloudflare's point-in-time
// recovery for it lapses after 30 days, which is the backup window the policy
// states. Each wiped room keeps a bare purge marker so a device that still
// holds an unexpired access token can't sync the chats back.

import { WorkflowEntrypoint, type WorkflowEvent, type WorkflowStep } from "cloudflare:workers";
import { forgetCard } from "./card-cache";
import { cloudAccountName } from "./cloud/policy";
import { AUTH_USER_HEADER, ROOM_KIND_HEADER, type Env } from "./env";
import { deletePrefix, PURGE_INVENTORY_PATH, PURGE_PATH } from "./room-purge";
import { userDirectoryStub, type AccountDeletionSource } from "./user-directory";
import { deleteUserBlobs } from "./user-images";
import { orgRoomName } from "./org-room";

export interface AccountPurgeParams {
  readonly deletionId: string;
  readonly userId: string;
  readonly orgIds: readonly string[];
}

export interface OrgPurgeParams {
  readonly orgId: string;
  readonly memberUserIds: readonly string[];
  readonly requestedBy: string;
}

export interface PurgeInventory {
  readonly chats: readonly string[];
  readonly devices: readonly string[];
  readonly orgs: readonly string[];
}

export type PurgeReport = {
  chats: number;
  chatsSkipped: number;
  devices: number;
  devicesSkipped: number;
  orgs: number;
  blobs: number;
  cloudSessionsLeft: number;
  vaultPendingRevocations: number;
  errorEvents: number;
};

type PurgeEnv = Pick<
  Env,
  | "CHAT_ROOMS"
  | "SESSION_ROOMS"
  | "DEVICE_ROOMS"
  | "PREVIEW_ROOMS"
  | "REGISTRY_ROOMS"
  | "ORG_ROOMS"
  | "CLOUD_ACCOUNTS"
  | "USER_DIRECTORY"
  | "VAULT"
  | "BLOBS"
  | "CARD_IMAGES"
  | "ERRORS_DB"
>;

const CHAT_CHUNK = 50;
const CLOUD_WAIT_ROUNDS = 20;

const roomCall = async (
  ns: DurableObjectNamespace | undefined,
  name: string,
  userId: string,
  path: string,
  init: { method?: string; workspace?: boolean } = {}
): Promise<Response | undefined> => {
  if (!ns) return undefined;
  const headers = new Headers({ [AUTH_USER_HEADER]: userId });
  if (init.workspace) headers.set(ROOM_KIND_HEADER, "workspace");
  return ns.get(ns.idFromName(name)).fetch(`https://room${path}`, { method: init.method ?? "POST", headers });
};

/** "purged" (or already purged), "foreign" (owned by someone else: left alone). Throws on anything else so the step retries. */
const purgeRoom = async (
  ns: DurableObjectNamespace | undefined,
  name: string,
  userId: string,
  workspace = false
): Promise<"purged" | "foreign" | "absent"> => {
  const res = await roomCall(ns, name, userId, PURGE_PATH, { workspace });
  if (!res) return "absent";
  if (res.ok) return "purged";
  if (res.status === 403) return "foreign";
  throw new Error(`purging ${name.split("/")[0]} failed: HTTP ${res.status}`);
};

export const purgeInventory = async (env: PurgeEnv, userId: string, orgIds: readonly string[]): Promise<PurgeInventory> => {
  const chats = new Set<string>();
  const devices = new Set<string>();
  for (const orgId of orgIds) {
    const res = await roomCall(env.REGISTRY_ROOMS, `reg1/${orgId}/${userId}`, userId, PURGE_INVENTORY_PATH, { method: "GET" });
    if (!res) continue;
    if (!res.ok) throw new Error(`reading the ${orgId} registry failed: HTTP ${res.status}`);
    const body = (await res.json()) as { chats?: string[]; devices?: string[] };
    for (const id of body.chats ?? []) chats.add(id);
    for (const id of body.devices ?? []) devices.add(id);
  }
  return { chats: [...chats], devices: [...devices], orgs: [...orgIds] };
};

export const purgeChats = async (env: PurgeEnv, userId: string, chatIds: readonly string[]) => {
  let purged = 0;
  let skipped = 0;
  for (const chatId of chatIds) {
    const chat = await purgeRoom(env.CHAT_ROOMS, `chat2/${chatId}`, userId);
    const legacy = await purgeRoom(env.SESSION_ROOMS, `s2/${chatId}`, userId);
    if (chat === "foreign" || legacy === "foreign") skipped++;
    else purged++;
  }
  return { purged, skipped };
};

export const purgeDevices = async (
  env: PurgeEnv,
  userId: string,
  deviceIds: readonly string[],
  orgIds: readonly string[] = [],
  includeLegacy = true
) => {
  let purged = 0;
  let skipped = 0;
  for (const deviceId of deviceIds) {
    let deviceForeign = false;
    let anyPurged = false;
    if (includeLegacy) {
      const legacy = await purgeRoom(env.DEVICE_ROOMS, `d2/${deviceId}`, userId);
      if (legacy === "foreign") deviceForeign = true;
      else if (legacy === "purged") anyPurged = true;
    }
    for (const orgId of orgIds) {
      const scoped = await purgeRoom(env.DEVICE_ROOMS, `d3/${orgId}/${deviceId}`, userId);
      if (scoped === "foreign") deviceForeign = true;
      else if (scoped === "purged") anyPurged = true;
    }
    if (deviceForeign) skipped++;
    else if (anyPurged) purged++;
  }
  return { purged, skipped };
};

/** Tear down Cloud for every org. Returns how many sessions are still being deleted. */
export const destroyCloud = async (env: PurgeEnv, userId: string, orgIds: readonly string[]): Promise<number> => {
  const ns = env.CLOUD_ACCOUNTS;
  if (!ns) return 0;
  let left = 0;
  for (const orgId of orgIds) {
    const stub = ns.get(ns.idFromName(cloudAccountName(orgId, userId)));
    const caller = { orgId, userId };
    const destroyed = await stub.destroy(caller);
    if (!destroyed.ok && destroyed.status !== 403) throw new Error(`deleting Cloud failed: ${destroyed.message}`);
    left += (await stub.forgetPersonalData(caller)).sessionsLeft;
  }
  return left;
};

export const purgeProfile = async (env: PurgeEnv, userId: string): Promise<number> => {
  const directory = userDirectoryStub(env);
  if (!directory) return 0;
  const usernames = await directory.usernamesOf(userId);
  const photoKey = await directory.photoKey(userId);
  const images = await directory.takeImages(userId);
  const now = new Date().toISOString();
  const live = await directory.remove(
    { id: userId, email: "", first_name: null, last_name: null, profile_picture_url: null, created_at: now, updated_at: now },
    now
  );
  for (const username of new Set([...usernames, ...(live ? [live] : [])])) await forgetCard(username).catch(() => undefined);
  await deleteUserBlobs(env, userId, photoKey, images);
  let deleted = 0;
  if (env.CARD_IMAGES) for (const username of usernames) deleted += await deletePrefix(env.CARD_IMAGES, `cards/${username}/`);
  return deleted;
};

export const purgeBlobs = async (env: PurgeEnv, userId: string): Promise<number> =>
  (await deletePrefix(env.BLOBS, `attachments/${userId}/`)) + (await deletePrefix(env.BLOBS, `blob/${userId}/`));

export const purgeVault = async (env: PurgeEnv, userId: string): Promise<number> => {
  if (!env.VAULT) return 0;
  const result = await env.VAULT.purgeUser(userId);
  if (!result.ok) throw new Error(`vault purge failed: ${result.error}: ${result.message}`);
  return result.value.pendingRevocations;
};

export const purgeErrorReports = async (env: PurgeEnv, userId: string, email?: string): Promise<number> => {
  const db = env.ERRORS_DB;
  if (!db) return 0;
  const byId = await db.batch([
    db.prepare("DELETE FROM error_events WHERE user_id = ?").bind(userId),
    db.prepare("DELETE FROM error_issue_users WHERE user_id = ?").bind(userId)
  ]);
  let deleted = byId[0]?.meta.changes ?? 0;
  const lower = email?.trim().toLowerCase();
  if (lower) {
    const byEmail = await db.batch([
      db.prepare("DELETE FROM error_events WHERE lower(user_email) = ?").bind(lower),
      db.prepare("DELETE FROM error_issue_users WHERE lower(user_email) = ?").bind(lower)
    ]);
    deleted += byEmail[0]?.meta.changes ?? 0;
  }
  return deleted;
};

/** The per-user rooms that index everything else; purged last so a retried run can still find the chats. */
export const purgeUserRooms = async (env: PurgeEnv, userId: string, orgIds: readonly string[]): Promise<void> => {
  for (const orgId of orgIds) {
    await purgeRoom(env.SESSION_ROOMS, `ws4/${orgId}/${userId}`, userId, true);
    await purgeRoom(env.PREVIEW_ROOMS, `preview1/${orgId}/${userId}`, userId);
    await purgeRoom(env.REGISTRY_ROOMS, `reg1/${orgId}/${userId}`, userId);
  }
};

const STEP = {
  retries: { limit: 10, delay: "5 seconds", backoff: "exponential" },
  timeout: "5 minutes"
} as const;

const errorText = (e: unknown): string => (e instanceof Error ? e.message : String(e)).slice(0, 500);

export class AccountPurgeWorkflow extends WorkflowEntrypoint<Env, AccountPurgeParams> {
  async run(event: WorkflowEvent<AccountPurgeParams>, step: WorkflowStep): Promise<PurgeReport> {
    const { deletionId, userId } = event.payload;
    const env = this.env;
    const report: PurgeReport = {
      chats: 0, chatsSkipped: 0, devices: 0, devicesSkipped: 0, orgs: 0,
      blobs: 0, cloudSessionsLeft: 0, vaultPendingRevocations: 0, errorEvents: 0
    };
    try {
      const orgIds = await step.do("orgs", STEP, async () => {
        const known = (await userDirectoryStub(env)?.knownOrgIds(userId)) ?? [];
        return [...new Set([...event.payload.orgIds, ...known])].sort();
      });
      report.orgs = orgIds.length;
      const inventory = await step.do("inventory", STEP, () => purgeInventory(env, userId, orgIds));

      report.cloudSessionsLeft = await step.do("cloud", STEP, () => destroyCloud(env, userId, orgIds));
      for (let round = 1; report.cloudSessionsLeft > 0 && round <= CLOUD_WAIT_ROUNDS; round++) {
        await step.sleep(`cloud-wait-${round}`, "30 seconds");
        report.cloudSessionsLeft = await step.do(`cloud-${round}`, STEP, () => destroyCloud(env, userId, orgIds));
      }

      for (let i = 0; i < inventory.chats.length; i += CHAT_CHUNK) {
        const chunk = inventory.chats.slice(i, i + CHAT_CHUNK);
        const done = await step.do(`chats-${i / CHAT_CHUNK}`, STEP, () => purgeChats(env, userId, chunk));
        report.chats += done.purged;
        report.chatsSkipped += done.skipped;
      }
      const devices = await step.do("devices", STEP, () => purgeDevices(env, userId, inventory.devices, orgIds));
      report.devices = devices.purged;
      report.devicesSkipped = devices.skipped;

      report.blobs += await step.do("blobs", STEP, () => purgeBlobs(env, userId));
      report.blobs += await step.do("profile", STEP, () => purgeProfile(env, userId));
      report.vaultPendingRevocations = await step.do("vault", STEP, () => purgeVault(env, userId));
      report.errorEvents = await step.do("error-reports", STEP, () => purgeErrorReports(env, userId));
      await step.do("user-rooms", STEP, async () => {
        await purgeUserRooms(env, userId, orgIds);
        return true;
      });

      await step.do("finish", STEP, async () => {
        await userDirectoryStub(env)?.finishDeletion(deletionId, "done", report);
        return true;
      });
      return report;
    } catch (e) {
      const message = errorText(e);
      await step.do("mark-failed", STEP, async () => {
        await userDirectoryStub(env)?.finishDeletion(deletionId, "failed", report, message);
        return true;
      });
      throw e;
    }
  }
}

/**
 * Start a purge unless one for this user is already running or finished
 * (a retried request, or the WorkOS `user.deleted` webhook that follows our
 * own delete). A failed run is started again.
 */
export const ensureAccountPurge = async (
  env: Env,
  request: Parameters<typeof startAccountPurge>[1]
): Promise<{ deletionId: string; existing: boolean } | undefined> => {
  const directory = userDirectoryStub(env);
  const last = directory ? (await directory.deletions(1, request.userId))[0] : undefined;
  if (last && last.status !== "failed") return { deletionId: last.id, existing: true };
  const started = await startAccountPurge(env, request);
  return started ? { ...started, existing: false } : undefined;
};

/**
 * Record the deletion and start the workflow. The caller has already deleted
 * the WorkOS user. Returns undefined when this deployment has no workflow
 * binding (the caller decides whether that is an error).
 */
export const startAccountPurge = async (
  env: Env,
  request: { userId: string; orgIds: readonly string[]; source: AccountDeletionSource; requestedBy: string; email?: string }
): Promise<{ deletionId: string } | undefined> => {
  if (!env.ACCOUNT_PURGE) return undefined;
  const deletionId = `del_${crypto.randomUUID().replace(/-/g, "")}`;
  await userDirectoryStub(env)?.recordDeletion({
    id: deletionId,
    userId: request.userId,
    source: request.source,
    requestedBy: request.requestedBy
  });
  // Error reports are matched by email too (some were filed before sign-in
  // finished). The email is used here once and never handed to the workflow.
  if (request.email) {
    await purgeErrorReports(env, request.userId, request.email).catch((e) =>
      console.warn("account purge: error report cleanup failed", errorText(e))
    );
  }
  await env.ACCOUNT_PURGE.create({
    id: deletionId,
    params: { deletionId, userId: request.userId, orgIds: [...new Set(request.orgIds)] }
  });
  return { deletionId };
};

export interface OrgPurgeReport {
  readonly orgId: string;
  readonly orgRoomPurged: boolean;
  readonly membersProcessed: number;
  readonly chats: number;
  readonly devices: number;
  readonly cloudSessionsLeft: number;
}

export class OrgPurgeWorkflow extends WorkflowEntrypoint<Env, OrgPurgeParams> {
  async run(event: WorkflowEvent<OrgPurgeParams>, step: WorkflowStep): Promise<OrgPurgeReport> {
    const { orgId } = event.payload;
    const env = this.env;

    const orgRoomPurged = await step.do("org-room", STEP, async () => {
      if (!env.ORG_ROOMS) return false;
      const stub = env.ORG_ROOMS.get(env.ORG_ROOMS.idFromName(orgRoomName(orgId)));
      await stub.purgeOrg();
      return true;
    });

    const memberUserIds = await step.do("members", STEP, async () => {
      const known = (await userDirectoryStub(env)?.orgMemberIds(orgId)) ?? [];
      return [...new Set([...event.payload.memberUserIds, ...known])].sort();
    });

    let chats = 0;
    let devices = 0;
    let cloudSessionsLeft = 0;

    for (let idx = 0; idx < memberUserIds.length; idx++) {
      const userId = memberUserIds[idx]!;
      const inventory = await step.do(`inventory-${idx}`, STEP, () => purgeInventory(env, userId, [orgId]));
      let left = await step.do(`cloud-${idx}`, STEP, () => destroyCloud(env, userId, [orgId]));
      for (let round = 1; left > 0 && round <= CLOUD_WAIT_ROUNDS; round++) {
        await step.sleep(`cloud-wait-${idx}-${round}`, "30 seconds");
        left = await step.do(`cloud-${idx}-${round}`, STEP, () => destroyCloud(env, userId, [orgId]));
      }
      cloudSessionsLeft += left;

      for (let i = 0; i < inventory.chats.length; i += CHAT_CHUNK) {
        const chunk = inventory.chats.slice(i, i + CHAT_CHUNK);
        const done = await step.do(`chats-${idx}-${i / CHAT_CHUNK}`, STEP, () => purgeChats(env, userId, chunk));
        chats += done.purged;
      }

      const devDone = await step.do(`devices-${idx}`, STEP, () =>
        purgeDevices(env, userId, inventory.devices, [orgId], false)
      );
      devices += devDone.purged;

      await step.do(`user-rooms-${idx}`, STEP, async () => {
        await purgeUserRooms(env, userId, [orgId]);
        return true;
      });
    }

    return {
      orgId,
      orgRoomPurged,
      membersProcessed: memberUserIds.length,
      chats,
      devices,
      cloudSessionsLeft
    };
  }
}
