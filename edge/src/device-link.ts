import type { Verified } from "./auth";
import { parseEd25519PublicKey, verifyEd25519 } from "./cloud/crypto";
import { autoWakeCloudDevice } from "./cloud/routes";
import type { Env } from "./env";
import { forward } from "./forward";
import { json } from "./http";
import { callOrgRoom } from "./org-room";
import { runnerDeviceGate } from "./runner-access";
import { userDirectoryStub } from "./user-directory";

export const DEVICE_LINK_PREFIX = "zeron-device-link:v1:";
export const MAX_SKEW_MS = 5 * 60_000;

const ID_RE = /^[A-Za-z0-9_-]{1,128}$/;

export const deviceLinkMessage = (target: string, connId: string, ts: number): string =>
  `${DEVICE_LINK_PREFIX}${target}:${connId}:${ts}`;

export const callerDevice = async (
  env: Env,
  auth: Verified,
  url: URL,
  target: string,
  connId: string
): Promise<string | undefined> => {
  if (auth.kind === "runner") return auth.deviceId && ID_RE.test(auth.deviceId) ? auth.deviceId : undefined;
  const device = url.searchParams.get("callerDevice");
  const key = url.searchParams.get("callerKey");
  const tsRaw = url.searchParams.get("callerTs");
  const proof = url.searchParams.get("callerProof");
  if (!device || !ID_RE.test(device) || !key || !parseEd25519PublicKey(key) || !tsRaw || !proof) return undefined;
  if (!/^\d{1,16}$/.test(tsRaw) || !ID_RE.test(connId)) return undefined;
  const ts = Number(tsRaw);
  if (Math.abs(Date.now() - ts) > MAX_SKEW_MS) return undefined;
  if (!(await verifyEd25519(key, deviceLinkMessage(target, connId, ts), proof))) return undefined;
  const directory = userDirectoryStub(env);
  if (!directory) return undefined;
  try {
    return (await directory.pluginKeyDevice(key, auth.userId)) === device ? device : undefined;
  } catch (e) {
    console.warn("device link: key check failed", e instanceof Error ? e.name : "error");
    return undefined;
  }
};

export const dialDeviceRoom = async (
  env: Env,
  auth: Verified,
  request: Request,
  url: URL,
  deviceId: string,
  runnerEpoch?: number,
  roomName = `d2/${deviceId}`
): Promise<Response> => {
  const role = url.searchParams.get("role") === "host" ? "host" : "client";
  const connId = url.searchParams.get("connId") ?? crypto.randomUUID();
  const nudgeAck = role === "host" && url.searchParams.get("nudgeAck") === "1" ? "&nudgeAck=1" : "";
  const caller = role === "client" ? await callerDevice(env, auth, url, deviceId, connId) : undefined;
  return forward(
    env.DEVICE_ROOMS,
    roomName,
    request,
    auth,
    "/ws",
    `?role=${role}&connId=${encodeURIComponent(connId)}${nudgeAck}`,
    undefined,
    caller,
    runnerEpoch
  );
};

const SIDECAR_RE = /^[a-z0-9-]{1,64}$/;

export const handleDeviceRoute = async (
  request: Request,
  env: Env,
  ctx: ExecutionContext,
  auth: Verified,
  url: URL
): Promise<Response | undefined> => {
  const parts = url.pathname.split("/").filter(Boolean);
  let deviceId: string | undefined;
  let roomName: string | undefined;
  let action: string | undefined;
  let sub: string | undefined;
  let extra: string | undefined;

  let orgIdForCheck: string | undefined;
  if (parts[0] === "org" && parts[1] && ID_RE.test(parts[1]) && parts[2] === "device" && parts[3] && ID_RE.test(parts[3])) {
    const orgId = parts[1];
    if (auth.orgId !== orgId) return json({ error: "forbidden" }, 403);
    orgIdForCheck = orgId;
    deviceId = parts[3];
    roomName = `d3/${orgId}/${deviceId}`;
    action = parts[4];
    sub = parts[5];
    extra = parts[6];
  } else if (parts[0] === "device" && parts[1] && ID_RE.test(parts[1])) {
    deviceId = parts[1];
    orgIdForCheck = auth.orgId;
    const wantsOrgScope =
      request.headers.get("x-zeron-device-v3") === "1" || url.searchParams.get("scope") === "org";
    if (wantsOrgScope) {
      if (!auth.orgId) return json({ error: "forbidden", message: "Organization scope required." }, 403);
      roomName = `d3/${auth.orgId}/${deviceId}`;
    } else {
      roomName = `d2/${deviceId}`;
    }
    action = parts[2];
    sub = parts[3];
    extra = parts[4];
  }

  if (!deviceId || !roomName || !action) return undefined;

  if (env.ORG_ROOMS && orgIdForCheck) {
    const chatIdParam = url.searchParams.get("chatId");
    if (chatIdParam && ID_RE.test(chatIdParam)) {
      const detail = await callOrgRoom(
        env,
        orgIdForCheck,
        (room) => room.resolveChatAccessDetail(chatIdParam, auth.userId),
        { safeToRetry: true }
      );
      if (detail.revoked) return json({ error: "membership_revoked" }, 403);
      if (detail.shareExists && !detail.access) return json({ error: "forbidden" }, 403);
      if (detail.access?.role === "viewer") return json({ error: "forbidden" }, 403);
      if (
        action === "ws" &&
        url.searchParams.get("role") === "host" &&
        detail.access &&
        detail.access.role !== "owner"
      ) {
        return json({ error: "forbidden" }, 403);
      }
    }
    const blocked = await callOrgRoom(
      env,
      orgIdForCheck,
      (room) => room.isDeviceBlockedForUser(deviceId!, auth.userId),
      { safeToRetry: true }
    );
    if (blocked) return json({ error: "forbidden" }, 403);
  }

  let runnerEpoch: number | undefined;
  if (action === "ws" || action === "nudge") {
    const admission = await runnerDeviceGate(env, auth, deviceId);
    if (admission.refused) return admission.refused;
    runnerEpoch = admission.epoch;
  }

  if (action === "ws" && !sub) {
    if (request.headers.get("upgrade")?.toLowerCase() !== "websocket") {
      return json({ error: "expected websocket" }, 426);
    }
    return dialDeviceRoom(env, auth, request, url, deviceId, runnerEpoch, roomName);
  }
  if (action === "sidecar" && sub && !extra && SIDECAR_RE.test(sub)) {
    return forward(env.DEVICE_ROOMS, roomName, request, auth, `/sidecar/${sub}`, "");
  }
  if (action === "status" && !sub) {
    return forward(env.DEVICE_ROOMS, roomName, request, auth, "/status", "");
  }
  if (action === "nudge" && !sub && request.method === "POST") {
    autoWakeCloudDevice(env, ctx, auth, deviceId, env.CLOUD_EDGE_URL ?? url.origin);
    return forward(env.DEVICE_ROOMS, roomName, request, auth, "/nudge", "");
  }

  return undefined;
};
