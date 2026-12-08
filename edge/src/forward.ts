import type { Verified } from "./auth";
import { AUTH_USER_HEADER, CALLER_DEVICE_HEADER, ROOM_KIND_HEADER, RUNNER_ACCOUNT_HEADER, RUNNER_DEVICE_HEADER, RUNNER_EPOCH_HEADER } from "./env";
import {
  isOverloadedDurableObjectError,
  isTransientDurableObjectError,
  OverloadedDurableObjectError,
  TransientDurableObjectError
} from "./errors";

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
      if (isOverloadedDurableObjectError(err)) {
        throw new OverloadedDurableObjectError(err);
      }
      if (isTransientDurableObjectError(err)) {
        throw new TransientDurableObjectError(err, { safeToRetry: false, afterRetry: false });
      }
      throw err;
    }
  }
  try {
    return await call(getStub());
  } catch (err) {
    if (isOverloadedDurableObjectError(err)) {
      throw new OverloadedDurableObjectError(err);
    }
    if (!isTransientDurableObjectError(err)) throw err;
    try {
      return await call(getStub());
    } catch (retryErr) {
      if (isOverloadedDurableObjectError(retryErr)) {
        throw new OverloadedDurableObjectError(retryErr);
      }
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
 *   once; on a transient DO disconnect/reset, throws
 *   `TransientDurableObjectError({ safeToRetry: false, afterRetry: false })`
 *   so neither the Worker nor the client replays a potentially state-changing
 *   write or WebSocket handshake.
 * - Non-transient errors are rethrown untouched. */
export const fetchDurableObject = async (
  ns: DurableObjectNamespace,
  name: string,
  request: Request,
  makeRequest: () => Request,
  options?: { readonly safeToRetry?: boolean }
): Promise<Response> => {
  const stub = ns.get(ns.idFromName(name));
  const safeToRetry = options?.safeToRetry ?? isSafeIdempotentRead(request);
  if (!safeToRetry) {
    try {
      return await stub.fetch(makeRequest());
    } catch (err) {
      if (isOverloadedDurableObjectError(err)) {
        throw new OverloadedDurableObjectError(err);
      }
      if (isTransientDurableObjectError(err)) {
        throw new TransientDurableObjectError(err, { safeToRetry: false, afterRetry: false });
      }
      throw err;
    }
  }
  try {
    return await stub.fetch(makeRequest());
  } catch (err) {
    if (isOverloadedDurableObjectError(err)) {
      throw new OverloadedDurableObjectError(err);
    }
    if (!isTransientDurableObjectError(err)) throw err;
    try {
      return await ns.get(ns.idFromName(name)).fetch(makeRequest());
    } catch (retryErr) {
      if (isOverloadedDurableObjectError(retryErr)) {
        throw new OverloadedDurableObjectError(retryErr);
      }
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
  runnerEpoch?: number,
  options?: { readonly safeToRetry?: boolean }
): Promise<Response> => {
  const url = new URL(request.url);
  url.pathname = path;
  if (search !== undefined) url.search = search;
  const headers = new Headers(request.headers);
  headers.delete(ROOM_KIND_HEADER);
  headers.delete(RUNNER_DEVICE_HEADER);
  headers.delete(RUNNER_ACCOUNT_HEADER);
  headers.delete(RUNNER_EPOCH_HEADER);
  headers.delete(CALLER_DEVICE_HEADER);
  headers.set(AUTH_USER_HEADER, auth.userId);
  if (callerDevice) headers.set(CALLER_DEVICE_HEADER, callerDevice);
  if (roomKind) headers.set(ROOM_KIND_HEADER, roomKind);
  if (auth.kind === "runner") {
    headers.set(RUNNER_DEVICE_HEADER, auth.deviceId ?? "-");
    if (auth.accountDeviceId) headers.set(RUNNER_ACCOUNT_HEADER, auth.accountDeviceId);
    if (runnerEpoch !== undefined) headers.set(RUNNER_EPOCH_HEADER, String(runnerEpoch));
  }
  const makeRequest = () =>
    isSafeIdempotentRead(request)
      ? new Request(url.toString(), { method: request.method, headers })
      : new Request(url.toString(), { method: request.method, body: request.body, headers });
  return fetchDurableObject(ns, name, request, makeRequest, options);
};

export const isRegistryRowsSafeToRetry = (url: URL, auth: Verified): boolean =>
  url.searchParams.get("beat") !== "1" && auth.kind !== "runner";

export const deviceParam = (url: URL): string => {
  const device = url.searchParams.get("device") ?? "";
  return ID_RE.test(device) ? `&device=${device}` : "";
};
