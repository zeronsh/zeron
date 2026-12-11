import type { Verified } from "./auth";
import type { Env } from "./env";
import { deviceParam, forward } from "./forward";
import { json } from "./http";
import { orgRoomName } from "./org-room";
import { callUserDirectory, type OrgMembershipStatus } from "./user-directory";
import { listOrgs, WorkOsAuthFailed } from "./workos";

const ID_RE = /^[A-Za-z0-9_-]{1,128}$/;

const orgGone = (): Response =>
  json({ error: "gone", message: "This organization was deleted." }, 410);

/** Check org access via `UserDirectory` and/or WorkOS, keeping dev/test mode
 * without seeded rows working for reads while always verifying admin on writes
 * and respecting `OrgRoom` revocations and deletions. */
const verifyOrgAccess = async (
  env: Env,
  auth: Verified,
  orgId: string,
  requireAdmin: boolean
): Promise<Response | undefined> => {
  if (auth.kind === "runner") return json({ error: "forbidden" }, 403);

  let status: OrgMembershipStatus | undefined;
  if (env.USER_DIRECTORY) {
    status = await callUserDirectory(env, (d) => d.orgMembershipStatus(orgId, auth.userId), {
      safeToRetry: true
    });
    if (status.orgDeleted) return orgGone();
  }

  const apiKey = env.WORKOS_API_KEY;
  if (apiKey) {
    let memberships: Awaited<ReturnType<typeof listOrgs>>;
    try {
      memberships = await listOrgs(apiKey, auth.userId);
    } catch (e) {
      if (e instanceof WorkOsAuthFailed) {
        return json({ error: e.message }, e.status === 401 ? 401 : 502);
      }
      return json({ error: "upstream" }, 502);
    }
    const found = memberships.find((m) => m.organizationId === orgId);
    if (!found) return json({ error: "forbidden" }, 403);
    if (requireAdmin && found.role !== "admin") return json({ error: "forbidden" }, 403);
    return undefined;
  }

  if (status?.anyMembersRecorded) {
    if (status.memberDeleted || status.memberStatus !== "active") {
      return json({ error: "forbidden" }, 403);
    }
    if (requireAdmin && status.memberRole !== "admin") {
      return json({ error: "forbidden" }, 403);
    }
    return undefined;
  }

  if (requireAdmin) return json({ error: "forbidden" }, 403);
  if (auth.orgId !== orgId) return json({ error: "forbidden" }, 403);
  return undefined;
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

  if (parts.length === 3 && parts[2] === "ws") {
    if (auth.kind === "runner") return json({ error: "forbidden" }, 403);
    if (auth.orgId !== orgId) return json({ error: "forbidden" }, 403);
    if (request.headers.get("upgrade")?.toLowerCase() !== "websocket") {
      return json({ error: "expected websocket" }, 426);
    }
    const denied = await verifyOrgAccess(env, auth, orgId, false);
    if (denied) return denied;
    return forward(
      env.ORG_ROOMS,
      orgRoomName(orgId),
      request,
      auth,
      "/ws",
      `?orgId=${encodeURIComponent(orgId)}${deviceParam(url)}`
    );
  }

  if (parts.length === 3 && parts[2] === "policies") {
    if (request.method === "GET") {
      const denied = await verifyOrgAccess(env, auth, orgId, false);
      if (denied) return denied;
      return forward(env.ORG_ROOMS, orgRoomName(orgId), request, auth, "/policies", "");
    }
    if (request.method === "PATCH") {
      const denied = await verifyOrgAccess(env, auth, orgId, true);
      if (denied) return denied;
      return forward(env.ORG_ROOMS, orgRoomName(orgId), request, auth, "/policies", "");
    }
  }

  return undefined;
};
