import type { Verified } from "./auth";
import { b64urlEncode, parseEd25519PublicKey, verifyEd25519 } from "./cloud/crypto";
import type { Env } from "./env";
import { jsonError, readJsonBody } from "./http";
import { stepUpHash, stepUpRequired } from "./step-up";
import { callUserDirectory } from "./user-directory";

export const PLUGIN_KEY_PROOF_PREFIX = "zeron-plugin-key:v1:";

const DEVICE_ID_RE = /^[A-Za-z0-9_-]{1,128}$/;
const MAX_BODY = 1024;

const parseKey = (key: unknown): string | undefined => {
  if (typeof key !== "string") return undefined;
  const raw = parseEd25519PublicKey(key);
  return raw && b64urlEncode(raw) === key ? key : undefined;
};

const fresh = (value: unknown, status = 200): Response =>
  new Response(JSON.stringify(value), {
    status,
    headers: { "content-type": "application/json", "cache-control": "no-store" }
  });

const unknownKey = (): Response => jsonError(404, "unknown_key", "No one has registered this key.");

export const handlePluginKeyRoute = async (
  request: Request,
  env: Env,
  auth: Verified,
  url: URL
): Promise<Response | undefined> => {
  const parts = url.pathname.split("/").filter(Boolean);
  if (parts[0] !== "plugin-keys" || parts.length > 2) return undefined;
  if (!env.USER_DIRECTORY) return jsonError(503, "unavailable", "The user directory isn't set up on this server.");

  if (parts.length === 1) {
    if (request.method === "GET") {
      const raw = url.searchParams.get("since");
      const since = raw === null ? undefined : Number(raw);
      if (since !== undefined && !(Number.isSafeInteger(since) && since >= 0)) {
        return jsonError(400, "invalid_since", "since must be epoch milliseconds.");
      }
      const now = Date.now();
      const keys = await callUserDirectory(env, (d) => d.pluginKeys(auth.userId, since), { safeToRetry: true });
      return fresh({ keys, now });
    }
    if (request.method !== "POST") return jsonError(405, "method_not_allowed", "GET or POST only.");
    const body = (await readJsonBody(request, MAX_BODY)) as
      | { key?: unknown; deviceId?: unknown; proof?: unknown; stepUp?: unknown }
      | undefined;
    const key = parseKey(body?.key);
    if (!key) return jsonError(400, "invalid_key", "The key must be a 32-byte ed25519 public key, base64url without padding.");
    const deviceId = body?.deviceId ?? null;
    if (deviceId !== null && !(typeof deviceId === "string" && DEVICE_ID_RE.test(deviceId))) {
      return jsonError(400, "invalid_device", "deviceId must be 1–128 letters, digits, _ or -.");
    }
    if (typeof body?.proof !== "string" || !(await verifyEd25519(key, PLUGIN_KEY_PROOF_PREFIX + key, body.proof))) {
      return jsonError(400, "invalid_proof", "The proof isn't this key's signature.");
    }
    const stepUp = await stepUpHash(body?.stepUp);
    const registered = await callUserDirectory(
      env,
      (d) => d.registerPluginKey(auth.userId, key, deviceId, stepUp),
      { safeToRetry: false }
    );
    switch (registered) {
      case "registered":
        return fresh({ key, registered: true }, 201);
      case "step_up_required":
        return stepUpRequired();
      case "key_taken":
        return jsonError(409, "key_taken", "Another account registered this key.");
      case "key_revoked":
        return jsonError(409, "key_revoked", "This key was revoked. Make a new one.");
      case "deleted_user":
        return jsonError(403, "deleted_user", "This account has been deleted.");
      case "rate_limited":
        return new Response(JSON.stringify({ error: "rate_limited", message: "Too many new keys today. Try again tomorrow." }), {
          status: 429,
          headers: { "content-type": "application/json", "retry-after": "3600" }
        });
    }
  }

  const key = parseKey(parts[1]);
  if (request.method === "GET") {
    const found = key
      ? await callUserDirectory(env, (d) => d.pluginKey(key, auth.userId), { safeToRetry: true })
      : undefined;
    return found ? fresh(found) : unknownKey();
  }
  if (request.method !== "DELETE") return jsonError(405, "method_not_allowed", "GET or DELETE only.");
  if (!key || !(await callUserDirectory(env, (d) => d.revokePluginKey(auth.userId, key), { safeToRetry: false }))) {
    return unknownKey();
  }
  return fresh({ revoked: true });
};
