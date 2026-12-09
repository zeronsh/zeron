// Admin user deletion (admin.zeron.sh → Users). Superadmins listed in
// ZERON_SUPERADMIN (not every ADMIN_ACCESS maintainer, and never the operator
// token) can look a user up by email or WorkOS user ID, see what
// deleting them would remove, and delete the account in line with the
// privacy policy. The actual purge is AccountPurgeWorkflow (account-purge.ts).

import { checkAdminCsrf, resolveAdminAuth } from "./admin-auth";
import { ensureAccountPurge, purgeInventory } from "./account-purge";
import type { Env } from "./env";
import { userDirectoryStub, type AccountDeletion } from "./user-directory";
import {
  deleteOrg,
  deleteUser,
  findUserByEmail,
  getUser,
  listOrgMembers,
  listOrgs,
  WorkOsAuthFailed,
  type OrgMembership
} from "./workos";

const USER_ID_RE = /^[A-Za-z0-9_-]{1,128}$/;

const json = (value: unknown, status = 200): Response =>
  new Response(JSON.stringify(value), {
    status,
    headers: { "content-type": "application/json", "cache-control": "no-store" }
  });

interface LookupUser {
  readonly id: string;
  readonly email: string | null;
  readonly name: string | null;
  readonly createdAt: string | null;
}

interface LookupOrg {
  readonly id: string;
  readonly name: string;
  readonly role: string | null;
  /** True when this user is its only member, so deleting them deletes the organization too. */
  readonly soleMember: boolean;
  /** True when they are its only admin and others remain: the org is left without an admin. */
  readonly lastAdmin: boolean;
}

interface Resolved {
  readonly user: LookupUser | null;
  readonly inWorkOs: boolean;
  readonly memberships: readonly OrgMembership[];
}

const workosKey = (env: Env): string | undefined => env.WORKOS_API_KEY?.trim() || undefined;

const notFound = (e: unknown): boolean => e instanceof WorkOsAuthFailed && e.status === 404;

const resolveUser = async (env: Env, query: string): Promise<Resolved | undefined> => {
  const apiKey = workosKey(env);
  const q = query.trim();
  const directory = userDirectoryStub(env);
  let profile: Awaited<ReturnType<typeof getUser>> | undefined;
  if (apiKey) {
    try {
      profile = q.includes("@") ? await findUserByEmail(apiKey, q) : USER_ID_RE.test(q) ? await getUser(apiKey, q) : undefined;
    } catch (e) {
      if (!notFound(e)) throw e;
    }
  }
  if (profile) {
    const memberships = apiKey ? await listOrgs(apiKey, profile.id) : [];
    const name = [profile.first_name, profile.last_name].filter(Boolean).join(" ").trim() || null;
    return {
      user: { id: profile.id, email: profile.email, name, createdAt: profile.created_at },
      inWorkOs: true,
      memberships
    };
  }
  // Already gone from WorkOS (deleted from its dashboard, or a half-finished
  // run): a user ID is still enough to purge what we hold.
  if (!q.includes("@") && USER_ID_RE.test(q) && directory) {
    const known = (await directory.profiles([q]))[q];
    const deletions = await directory.deletions(1, q);
    const orgs = await directory.knownOrgIds(q);
    if (known || deletions.length > 0 || orgs.length > 0) {
      return {
        user: {
          id: q,
          email: known?.email ?? null,
          name: [known?.firstName, known?.lastName].filter(Boolean).join(" ").trim() || null,
          createdAt: null
        },
        inWorkOs: false,
        memberships: []
      };
    }
  }
  return undefined;
};

const describeOrgs = async (env: Env, userId: string, memberships: readonly OrgMembership[]): Promise<LookupOrg[]> => {
  const apiKey = workosKey(env);
  const out: LookupOrg[] = [];
  for (const m of memberships) {
    const others = apiKey ? (await listOrgMembers(apiKey, m.organizationId)).filter((x) => x.userId !== userId) : [];
    out.push({
      id: m.organizationId,
      name: m.name,
      role: m.role,
      soleMember: others.length === 0,
      lastAdmin: m.role === "admin" && others.length > 0 && !others.some((x) => x.role === "admin")
    });
  }
  return out;
};

const withWorkflowStatus = async (env: Env, deletions: readonly AccountDeletion[]) =>
  Promise.all(
    deletions.map(async (d) => {
      if (d.status !== "running" || !env.ACCOUNT_PURGE) return { ...d, workflow: null };
      try {
        const status = await (await env.ACCOUNT_PURGE.get(d.id)).status();
        return { ...d, workflow: status.status };
      } catch {
        return { ...d, workflow: "unknown" };
      }
    })
  );

const lookup = async (env: Env, url: URL): Promise<Response> => {
  const q = url.searchParams.get("q")?.trim() ?? "";
  if (q === "") return json({ error: "bad_request", message: "Search by email or WorkOS user ID." }, 400);
  const resolved = await resolveUser(env, q);
  if (!resolved?.user) return json({ error: "not_found", message: "No user matches that email or ID." }, 404);
  const { user, inWorkOs, memberships } = resolved;
  const directory = userDirectoryStub(env);
  const knownOrgs = directory ? await directory.knownOrgIds(user.id) : [];
  const orgIds = [...new Set([...memberships.map((m) => m.organizationId), ...knownOrgs])];
  const [orgs, inventory, usernames, deletions] = await Promise.all([
    describeOrgs(env, user.id, memberships),
    purgeInventory(env, user.id, orgIds),
    directory ? directory.usernamesOf(user.id) : Promise.resolve([] as string[]),
    directory ? directory.deletions(10, user.id) : Promise.resolve([] as AccountDeletion[])
  ]);
  return json({
    user,
    inWorkOs,
    orgs,
    usernames,
    inventory: { orgs: orgIds.length, chats: inventory.chats.length, devices: inventory.devices.length },
    deletions: await withWorkflowStatus(env, deletions)
  });
};

const deleteAccount = async (request: Request, env: Env, userId: string, actorEmail: string, actorUserId: string): Promise<Response> => {
  if (!USER_ID_RE.test(userId)) return json({ error: "bad_request", message: "Malformed user ID." }, 400);
  if (userId === actorUserId) {
    return json({ error: "self", message: "Delete your own account from the app's settings, not the admin dashboard." }, 409);
  }
  if (!env.ACCOUNT_PURGE) return json({ error: "unavailable", message: "Account purge isn't configured on this Worker." }, 503);
  const apiKey = workosKey(env);
  if (!apiKey && env.AUTH_MODE !== "dev") return json({ error: "unavailable", message: "WORKOS_API_KEY is not set." }, 503);

  let body: { confirm?: unknown } | null = null;
  try {
    body = (await request.json()) as { confirm?: unknown };
  } catch {
  }
  const confirm = typeof body?.confirm === "string" ? body.confirm.trim().toLowerCase() : "";

  const resolved = await resolveUser(env, userId);
  if (!resolved?.user) return json({ error: "not_found", message: "No user with that ID." }, 404);
  const expected = (resolved.user.email ?? resolved.user.id).trim().toLowerCase();
  if (confirm === "" || confirm !== expected) {
    return json(
      { error: "confirm_mismatch", message: `Type ${resolved.user.email ? "the user's email" : "the user ID"} to confirm.` },
      400
    );
  }

  const orgs = await describeOrgs(env, userId, resolved.memberships);
  const deletedOrgs: string[] = [];
  if (apiKey && resolved.inWorkOs) {
    for (const org of orgs) {
      if (!org.soleMember) continue;
      await deleteOrg(apiKey, org.id);
      deletedOrgs.push(org.id);
    }
    await deleteUser(apiKey, userId);
  }

  const started = await ensureAccountPurge(env, {
    userId,
    orgIds: orgs.map((o) => o.id),
    source: "admin",
    requestedBy: actorEmail,
    ...(resolved.user.email ? { email: resolved.user.email } : {})
  });
  console.log(JSON.stringify({ event: "admin.user_deleted", userId, by: actorEmail, deletionId: started?.deletionId }));
  return json({
    ok: true,
    deletionId: started?.deletionId ?? null,
    alreadyRunning: started?.existing ?? false,
    deletedOrgs
  });
};

export const handleAdminUsersApi = async (
  request: Request,
  env: Env,
  url: URL,
  nowMs = Date.now()
): Promise<Response | undefined> => {
  if (!url.pathname.startsWith("/api/users")) return undefined;
  const auth = await resolveAdminAuth(request, env, url, nowMs);
  if (!auth.ok) return json({ error: auth.reason }, auth.status);
  if (!checkAdminCsrf(request, url, auth.actor)) return json({ error: "csrf_rejected" }, 403);
  if (!auth.actor.superadmin) {
    return json({ error: "superadmin_required", message: "Only ZERON_SUPERADMIN members can manage user accounts." }, 403);
  }

  const parts = url.pathname.split("/").filter(Boolean);
  try {
    if (parts.length === 3 && parts[2] === "lookup" && request.method === "GET") return await lookup(env, url);
    if (parts.length === 3 && parts[2] === "deletions" && request.method === "GET") {
      const directory = userDirectoryStub(env);
      const userId = url.searchParams.get("userId") ?? undefined;
      const rows = directory ? await directory.deletions(Number(url.searchParams.get("limit") ?? "50") || 50, userId) : [];
      return json({ deletions: await withWorkflowStatus(env, rows) });
    }
    if (parts.length === 4 && parts[3] === "delete" && request.method === "POST") {
      return await deleteAccount(request, env, decodeURIComponent(parts[2]!), auth.actor.email, auth.actor.userId);
    }
  } catch (e) {
    const message = e instanceof Error ? e.message : String(e);
    console.error("admin/users failed", url.pathname, message);
    return json({ error: "upstream", message }, 502);
  }
  return json({ error: "not_found" }, 404);
};
