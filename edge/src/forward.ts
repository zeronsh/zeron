/**
 * Forwarding into Durable Objects. DOs trust the identity headers stamped
 * here blindly — they are only reachable through the Worker (design §2: "DO
 * never sees an unauthenticated frame") — so every Worker-controlled header
 * is cleared from the inbound request before the verified values are set.
 */
import type { Verified } from "./auth";
import { AUTH_USER_HEADER, CALLER_DEVICE_HEADER, ROOM_KIND_HEADER, RUNNER_ACCOUNT_HEADER, RUNNER_DEVICE_HEADER, RUNNER_EPOCH_HEADER } from "./env";
import { isTransientDurableObjectError, TransientDurableObjectError } from "./errors";

const ID_RE = /^[A-Za-z0-9_-]{1,128}$/;

const isSafeIdempotentRead = (request: Request): boolean =>
  (request.method === "GET" || request.method === "HEAD") &&
  request.headers.get("upgrade")?.toLowerCase() !== "websocket";

/** Call a Durable Object RPC method with DO-boundary transient error handling:
 * - Safe idempotent reads (`safeToRetry: true`) retry once with a fresh stub
 *   on a known transient Cloudflare DO disconnect/reset; if the retry also
 *   fails transiently, throws `TransientDurableObjectError({ safeToRetry: true, afterRetry: true })`.
 * - Non-idempotent writes (`safeToRetry: false`) run once; on a transient DO
 *   disconnect/reset, throws `TransientDurableObjectError({ safeToRetry: false, afterRetry: false })`
 *   so the outer Worker boundary returns 503 without `retryable: true` / `Retry-After`
 *   and records a grouped `warning`.
 * - Non-transient errors (including Cloudflare overload errors) are rethrown untouched. */
export const callDurableObjectRpc = async <Stub, R>(
  getStub: () => Stub,
  call: (stub: Stub) => R,
  options: { readonly safeToRetry: boolean }
): Promise<Awaited<R>> => {
  if (!options.safeToRetry) {
    try {
      return await call(getStub());
    } catch (err) {
      if (isTransientDurableObjectError(err)) {
        throw new TransientDurableObjectError(err, { safeToRetry: false, afterRetry: false });
      }
      throw err;
    }
  }
  try {
    return await call(getStub());
  } catch (err) {
    if (!isTransientDurableObjectError(err)) throw err;
    try {
      return await call(getStub());
    } catch (retryErr) {
      if (isTransientDurableObjectError(retryErr)) {
        throw new TransientDurableObjectError(retryErr, { safeToRetry: true, afterRetry: true });
      }
      throw retryErr;
    }
  }
};

/** Fetch a Durable Object stub with DO-boundary transient error classification:
 * - Safe idempotent non-WebSocket reads (`GET`/`HEAD`) retry once with a fresh
 *   stub on a known transient Cloudflare DO disconnect/reset; if the retry also
 *   fails transiently, throws `TransientDurableObjectError({ safeToRetry: true, afterRetry: true })`.
 * - Non-idempotent writes (`POST`/`PUT`/`DELETE`) and WebSocket upgrades run
 *   once; on a transient DO disconnect/reset, throws `TransientDurableObjectError`
 *   with `safeToRetry: false` for writes (unknown commit outcome) and `true` for
 *   GET/HEAD (including pre-handshake WebSocket upgrades).
 * - Non-transient errors are rethrown untouched. */
export const fetchDurableObject = async (
  ns: DurableObjectNamespace,
  name: string,
  request: Request,
  makeRequest: () => Request
): Promise<Response> => {
  const stub = ns.get(ns.idFromName(name));
  if (!isSafeIdempotentRead(request)) {
    try {
      return await stub.fetch(makeRequest());
    } catch (err) {
      if (isTransientDurableObjectError(err)) {
        const safeToRetry = request.method === "GET" || request.method === "HEAD";
        throw new TransientDurableObjectError(err, { safeToRetry, afterRetry: false });
      }
      throw err;
    }
  }
  try {
    return await stub.fetch(makeRequest());
  } catch (err) {
    if (!isTransientDurableObjectError(err)) throw err;
    try {
      return await ns.get(ns.idFromName(name)).fetch(makeRequest());
    } catch (retryErr) {
      if (isTransientDurableObjectError(retryErr)) {
        throw new TransientDurableObjectError(retryErr, { safeToRetry: true, afterRetry: true });
      }
      throw retryErr;
    }
  }
};

/** Forward into a DO with the verified caller stamped on the request.
 * Safe idempotent non-WebSocket reads (GET/HEAD) retry once on transient
 * Cloudflare DO disconnects / deploy-time resets with a fresh stub. */
export const forward = async (
  ns: DurableObjectNamespace,
  name: string,
  request: Request,
  auth: Verified,
  path: string,
  search?: string,
  roomKind?: "workspace",
  callerDevice?: string,
  runnerEpoch?: number
): Promise<Response> => {
  const url = new URL(request.url);
  url.pathname = path;
  if (search !== undefined) url.search = search;
  const headers = new Headers(request.headers);
  // room-kind is a Worker-controlled signal (the DO relaxes owner gating for
  // workspace rooms): clear any inbound value so only the explicit set below —
  // reached solely on workspace forwards, after the org-membership check —
  // can assert it. Do not drop this line; passthrough would let a caller
  // choose their own room kind.
  headers.delete(ROOM_KIND_HEADER);
  // Same discipline for the runner device: only a verified runner JWT sets
  // it (RegistryRoom narrows such callers to the rows their device hosts).
  headers.delete(RUNNER_DEVICE_HEADER);
  headers.delete(RUNNER_ACCOUNT_HEADER);
  headers.delete(RUNNER_EPOCH_HEADER);
  // And the calling device: only a dial the Worker verified (device-link.ts).
  headers.delete(CALLER_DEVICE_HEADER);
  headers.set(AUTH_USER_HEADER, auth.userId);
  if (callerDevice) headers.set(CALLER_DEVICE_HEADER, callerDevice);
  if (roomKind) headers.set(ROOM_KIND_HEADER, roomKind);
  // A runner without a device id (never minted) owns nothing: fail closed.
  if (auth.kind === "runner") {
    headers.set(RUNNER_DEVICE_HEADER, auth.deviceId ?? "-");
    if (auth.accountDeviceId) headers.set(RUNNER_ACCOUNT_HEADER, auth.accountDeviceId);
    // Admitted by its reach alone: revocable (runner-revocation.ts).
    if (runnerEpoch !== undefined) headers.set(RUNNER_EPOCH_HEADER, String(runnerEpoch));
  }
  const makeRequest = () =>
    isSafeIdempotentRead(request)
      ? new Request(url.toString(), { method: request.method, headers })
      : new Request(url.toString(), { method: request.method, body: request.body, headers });
  return fetchDurableObject(ns, name, request, makeRequest);
};

/** Carry the dialing engine's `&device=` through to the DO (socket
 * attribution in logs — the 2026-08-04 deaf socket was only identifiable by
 * reverse-engineering rotating IPv6 privacy addresses). Validated so a
 * hand-crafted value can't inject into log lines or the DO's query. */
export const deviceParam = (url: URL): string => {
  const device = url.searchParams.get("device") ?? "";
  return ID_RE.test(device) ? `&device=${device}` : "";
};
