import type { Verified } from "./auth";
import {
  AUTH_ORG_ADMIN_HEADER,
  AUTH_ORG_HEADER,
  AUTH_USER_HEADER,
  CALLER_DEVICE_HEADER,
  ROOM_KIND_HEADER,
  RUNNER_ACCOUNT_HEADER,
  RUNNER_DEVICE_HEADER,
  RUNNER_EPOCH_HEADER
} from "./env";
import {
  CloudflareInternalDurableObjectError,
  isCloudflareInternalDurableObjectError,
  isExplicitlyNonRetryableDurableObjectError,
  isOverloadedDurableObjectError,
  isTransientDurableObjectError,
  OverloadedDurableObjectError,
  TransientDurableObjectError
} from "./errors";

const ID_RE = /^[A-Za-z0-9_-]{1,128}$/;
const CLOUDFLARE_INTERNAL_RETRY_DELAY_MS = 50;

const isSafeIdempotentRead = (request: Request): boolean =>
  (request.method === "GET" || request.method === "HEAD") &&
  request.headers.get("upgrade")?.toLowerCase() !== "websocket";

const waitRetryDelay = (ms: number): Promise<void> =>
  ms > 0 ? new Promise((resolve) => setTimeout(resolve, ms)) : Promise.resolve();

const classifyDurableObjectError = (
  err: unknown,
  opts: { readonly safeToRetry: boolean; readonly afterRetry: boolean }
): unknown => {
  if (isOverloadedDurableObjectError(err)) {
    return new OverloadedDurableObjectError(err);
  }
  const allowRetryAdvice = opts.safeToRetry && !isExplicitlyNonRetryableDurableObjectError(err);
  if (isTransientDurableObjectError(err)) {
    return new TransientDurableObjectError(err, {
      safeToRetry: allowRetryAdvice,
      afterRetry: opts.afterRetry
    });
  }
  if (isCloudflareInternalDurableObjectError(err)) {
    return new CloudflareInternalDurableObjectError(err, {
      safeToRetry: allowRetryAdvice,
      afterRetry: opts.afterRetry
    });
  }
  return err;
};

/** Call a Durable Object RPC method with DO-boundary error handling:
 * - Overloaded DO errors (`err.overloaded === true`, per-DO or account-level
 *   overload messages) are NEVER retried and throw `OverloadedDurableObjectError`.
 * - Safe idempotent reads (`safeToRetry: true`) retry once with a fresh stub
 *   on known transient Cloudflare DO disconnects/resets (immediately) or
 *   opaque Cloudflare internal DO errors (`internal error; reference = ...`,
 *   after a short bounded backoff), unless explicitly flagged `retryable: false`.
 * - Non-idempotent writes (`safeToRetry: false`) run once and never advertise
 *   client-side replay.
 * - Genuine non-DO / application errors are rethrown untouched. */
export const callDurableObjectRpc = async <Stub, R>(
  getStub: () => Stub,
  call: (stub: Stub) => R,
  options: { readonly safeToRetry: boolean; readonly internalRetryDelayMs?: number }
): Promise<Awaited<R>> => {
  if (!options.safeToRetry) {
    try {
      return await call(getStub());
    } catch (err) {
      throw classifyDurableObjectError(err, { safeToRetry: false, afterRetry: false });
    }
  }
  try {
    return await call(getStub());
  } catch (err) {
    if (isOverloadedDurableObjectError(err)) {
      throw new OverloadedDurableObjectError(err);
    }
    const isTransient = isTransientDurableObjectError(err);
    const isCfInternal = !isTransient && isCloudflareInternalDurableObjectError(err);
    if (!isTransient && !isCfInternal) throw err;
    if (isExplicitlyNonRetryableDurableObjectError(err)) {
      throw classifyDurableObjectError(err, { safeToRetry: false, afterRetry: false });
    }
    if (isCfInternal) {
      await waitRetryDelay(options.internalRetryDelayMs ?? CLOUDFLARE_INTERNAL_RETRY_DELAY_MS);
    }
    try {
      return await call(getStub());
    } catch (retryErr) {
      throw classifyDurableObjectError(retryErr, { safeToRetry: true, afterRetry: true });
    }
  }
};

/** Fetch a Durable Object stub with DO-boundary error classification:
 * - Overloaded DO errors are NEVER retried and throw `OverloadedDurableObjectError`.
 * - Safe idempotent non-WebSocket reads (`GET`/`HEAD`) retry once with a fresh
 *   stub on known transient Cloudflare DO disconnects/resets or opaque
 *   Cloudflare internal DO errors (with short bounded backoff), unless flagged
 *   `retryable: false`.
 * - Non-idempotent writes (`POST`/`PUT`/`DELETE`), WebSocket upgrades, and
 *   explicitly non-retryable reads run once and never advertise replay.
 * - Genuine non-DO / application errors are rethrown untouched. */
export const fetchDurableObject = async (
  ns: DurableObjectNamespace,
  name: string,
  request: Request,
  makeRequest: () => Request,
  options?: { readonly safeToRetry?: boolean; readonly internalRetryDelayMs?: number }
): Promise<Response> => {
  const stub = ns.get(ns.idFromName(name));
  const safeToRetry = isSafeIdempotentRead(request) && options?.safeToRetry !== false;
  if (!safeToRetry) {
    try {
      return await stub.fetch(makeRequest());
    } catch (err) {
      throw classifyDurableObjectError(err, { safeToRetry: false, afterRetry: false });
    }
  }
  try {
    return await stub.fetch(makeRequest());
  } catch (err) {
    if (isOverloadedDurableObjectError(err)) {
      throw new OverloadedDurableObjectError(err);
    }
    const isTransient = isTransientDurableObjectError(err);
    const isCfInternal = !isTransient && isCloudflareInternalDurableObjectError(err);
    if (!isTransient && !isCfInternal) throw err;
    if (isExplicitlyNonRetryableDurableObjectError(err)) {
      throw classifyDurableObjectError(err, { safeToRetry: false, afterRetry: false });
    }
    if (isCfInternal) {
      await waitRetryDelay(options?.internalRetryDelayMs ?? CLOUDFLARE_INTERNAL_RETRY_DELAY_MS);
    }
    try {
      return await ns.get(ns.idFromName(name)).fetch(makeRequest());
    } catch (retryErr) {
      throw classifyDurableObjectError(retryErr, { safeToRetry: true, afterRetry: true });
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
  options?: { readonly safeToRetry?: boolean; readonly orgId?: string; readonly isOrgAdmin?: boolean }
): Promise<Response> => {
  const url = new URL(request.url);
  url.pathname = path;
  if (search !== undefined) url.search = search;
  const headers = new Headers(request.headers);
  headers.delete(AUTH_ORG_HEADER);
  headers.delete(AUTH_ORG_ADMIN_HEADER);
  headers.delete(ROOM_KIND_HEADER);
  headers.delete(RUNNER_DEVICE_HEADER);
  headers.delete(RUNNER_ACCOUNT_HEADER);
  headers.delete(RUNNER_EPOCH_HEADER);
  headers.delete(CALLER_DEVICE_HEADER);
  headers.set(AUTH_USER_HEADER, auth.userId);
  if (options?.orgId) headers.set(AUTH_ORG_HEADER, options.orgId);
  if (options?.isOrgAdmin !== undefined) headers.set(AUTH_ORG_ADMIN_HEADER, options.isOrgAdmin ? "1" : "0");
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
