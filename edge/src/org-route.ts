import type { Verified } from "./auth";
import type { Env } from "./env";
import { deviceParam, forward } from "./forward";
import { json } from "./http";
import { orgRoomName } from "./org-room";
import { runnerChatGate } from "./runner-access";
import { callUserDirectory, type OrgMembershipStatus } from "./user-directory";
import { listOrgs, WorkOsAuthFailed } from "./workos";

const ID_RE = /^[A-Za-z0-9_-]{1,128}$/;
const USER_ID_RE = /^[A-Za-z0-9_.:-]{1,128}$/;

const orgGone = (): Response =>
  json({ error: "gone", message: "This organization was deleted." }, 410);

type OrgAccessResult =
  | { readonly denied: Response; readonly isAdmin?: undefined }
  | { readonly denied?: undefined; readonly isAdmin: boolean };

/** Check org access via `UserDirectory` and/or WorkOS, keeping dev/test mode
 * without seeded rows working for reads while always verifying admin on writes
 * and respecting `OrgRoom` revocations and deletions. */
const verifyOrgAccess = async (
  env: Env,
  auth: Verified,
  orgId: string,
  requireAdmin: boolean,
  allowRunner = false
): Promise<OrgAccessResult> => {
  if (auth.kind === "runner" && !allowRunner) return { denied: json({ error: "forbidden" }, 403) };

  let status: OrgMembershipStatus | undefined;
  if (env.USER_DIRECTORY) {
    status = await callUserDirectory(env, (d) => d.orgMembershipStatus(orgId, auth.userId), {
      safeToRetry: true
    });
    if (status.orgDeleted) return { denied: orgGone() };
  }

  const apiKey = env.WORKOS_API_KEY;
  if (apiKey) {
    let memberships: Awaited<ReturnType<typeof listOrgs>>;
    try {
      memberships = await listOrgs(apiKey, auth.userId);
    } catch (e) {
      if (e instanceof WorkOsAuthFailed) {
        return { denied: json({ error: e.message }, e.status === 401 ? 401 : 502) };
      }
      return { denied: json({ error: "upstream" }, 502) };
    }
    const found = memberships.find((m) => m.organizationId === orgId);
    if (!found) return { denied: json({ error: "forbidden" }, 403) };
    if (requireAdmin && found.role !== "admin") return { denied: json({ error: "forbidden" }, 403) };
    return { isAdmin: found.role === "admin" };
  }

  if (status?.anyMembersRecorded) {
    if (status.memberDeleted || status.memberStatus !== "active") {
      return { denied: json({ error: "forbidden" }, 403) };
    }
    if (requireAdmin && status.memberRole !== "admin") {
      return { denied: json({ error: "forbidden" }, 403) };
    }
    return { isAdmin: status.memberRole === "admin" };
  }

  if (requireAdmin) return { denied: json({ error: "forbidden" }, 403) };
  if (auth.orgId !== orgId) return { denied: json({ error: "forbidden" }, 403) };
  return { isAdmin: false };
};

export const handleOrgRoute = async (
  request: Request,
  env: Env,
  auth: Verified,
  url: URL
): Promise<Response | undefined> => {
  const parts = url.pathname.split("/").filter(Boolean);
  if (parts[0] !== "org") return undefined;
  const orgId = parts[1];
  if (!orgId || !ID_RE.test(orgId)) return json({ error: "not_found" }, 404);
  if (parts[2] === "device") return undefined;

  if (!env.ORG_ROOMS) return json({ error: "unavailable" }, 503);

  const forwardOrg = (
    targetRequest: Request,
    path: string,
    search: string,
    isOrgAdmin: boolean
  ): Promise<Response> =>
    forward(env.ORG_ROOMS, orgRoomName(orgId), targetRequest, auth, path, search, undefined, undefined, undefined, {
      orgId,
      isOrgAdmin
    });

  if (parts.length === 3 && parts[2] === "ws") {
    if (auth.kind === "runner") return json({ error: "forbidden" }, 403);
    if (auth.orgId !== orgId) return json({ error: "forbidden" }, 403);
    if (request.headers.get("upgrade")?.toLowerCase() !== "websocket") {
      return json({ error: "expected websocket" }, 426);
    }
    const access = await verifyOrgAccess(env, auth, orgId, false);
    if (access.denied) return access.denied;
    return forwardOrg(
      request,
      "/ws",
      `?orgId=${encodeURIComponent(orgId)}${deviceParam(url)}`,
      access.isAdmin
    );
  }

  if (parts.length === 3 && parts[2] === "policies") {
    if (request.method === "GET") {
      const access = await verifyOrgAccess(env, auth, orgId, false);
      if (access.denied) return access.denied;
      return forwardOrg(request, "/policies", "", access.isAdmin);
    }
    if (request.method === "PATCH") {
      const access = await verifyOrgAccess(env, auth, orgId, true);
      if (access.denied) return access.denied;
      return forwardOrg(request, "/policies", "", access.isAdmin);
    }
  }

  if (parts[2] === "shares") {
    if (parts.length === 3 && request.method === "GET") {
      const access = await verifyOrgAccess(env, auth, orgId, false);
      if (access.denied) return access.denied;
      return forwardOrg(request, "/shares", "", access.isAdmin);
    }

    if (parts.length === 4 && parts[3] === "children" && request.method === "POST") {
      if (auth.kind === "runner" && auth.orgId !== orgId) {
        return json({ error: "forbidden" }, 403);
      }
      const access = await verifyOrgAccess(env, auth, orgId, false, true);
      if (access.denied) return access.denied;
      if (auth.kind === "runner") {
        const rawText = await request.text();
        let parsed: Record<string, unknown> | null = null;
        try {
          parsed = JSON.parse(rawText) as Record<string, unknown>;
        } catch {
          return json({ error: "invalid" }, 400);
        }
        const parentChatId = typeof parsed?.parentChatId === "string" ? parsed.parentChatId : "";
        if (!ID_RE.test(parentChatId)) return json({ error: "invalid" }, 400);
        const admission = await runnerChatGate(env, auth, parentChatId);
        if (admission.refused) return admission.refused;
        const cloned = new Request(request.url, {
          method: request.method,
          headers: request.headers,
          body: rawText
        });
        return forwardOrg(cloned, "/shares/children", "", access.isAdmin);
      }
      return forwardOrg(request, "/shares/children", "", access.isAdmin);
    }

    const chatId = parts[3];
    if (parts.length === 4 && chatId && chatId !== "children" && ID_RE.test(chatId)) {
      if (request.method === "GET" || request.method === "PUT" || request.method === "DELETE") {
        const access = await verifyOrgAccess(env, auth, orgId, false);
        if (access.denied) return access.denied;
        return forwardOrg(request, `/shares/${chatId}`, "", access.isAdmin);
      }
    }

    if (parts.length === 5 && chatId && ID_RE.test(chatId) && parts[4] === "members" && request.method === "POST") {
      const access = await verifyOrgAccess(env, auth, orgId, false);
      if (access.denied) return access.denied;
      return forwardOrg(request, `/shares/${chatId}/members`, "", access.isAdmin);
    }

    const memberUserId = parts[5];
    if (
      parts.length === 6 &&
      chatId &&
      ID_RE.test(chatId) &&
      parts[4] === "members" &&
      memberUserId &&
      USER_ID_RE.test(memberUserId) &&
      request.method === "DELETE"
    ) {
      const access = await verifyOrgAccess(env, auth, orgId, false);
      if (access.denied) return access.denied;
      return forwardOrg(request, `/shares/${chatId}/members/${memberUserId}`, "", access.isAdmin);
    }
  }

  if (parts[2] === "notifications") {
    if (parts.length === 3 && request.method === "GET") {
      const access = await verifyOrgAccess(env, auth, orgId, false);
      if (access.denied) return access.denied;
      return forwardOrg(request, "/notifications", url.search, access.isAdmin);
    }
    const notifId = parts[3];
    if (parts.length === 5 && notifId && ID_RE.test(notifId) && parts[4] === "read" && request.method === "POST") {
      const access = await verifyOrgAccess(env, auth, orgId, false);
      if (access.denied) return access.denied;
      return forwardOrg(request, `/notifications/${notifId}/read`, "", access.isAdmin);
    }
  }

  return undefined;
};
