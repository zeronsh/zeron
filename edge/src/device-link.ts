import type { Verified } from "./auth";
import { parseEd25519PublicKey, verifyEd25519 } from "./cloud/crypto";
import type { Env } from "./env";
import { forward } from "./forward";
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
  runnerEpoch?: number
): Promise<Response> => {
  const role = url.searchParams.get("role") === "host" ? "host" : "client";
  const connId = url.searchParams.get("connId") ?? crypto.randomUUID();
  const nudgeAck = role === "host" && url.searchParams.get("nudgeAck") === "1" ? "&nudgeAck=1" : "";
  const caller = role === "client" ? await callerDevice(env, auth, url, deviceId, connId) : undefined;
  return forward(
    env.DEVICE_ROOMS,
    `d2/${deviceId}`,
    request,
    auth,
    "/ws",
    `?role=${role}&connId=${encodeURIComponent(connId)}${nudgeAck}`,
    undefined,
    caller,
    runnerEpoch
  );
};
