import type { Verified } from "./auth";
import { AUTH_USER_HEADER, CALLER_DEVICE_HEADER, ROOM_KIND_HEADER, RUNNER_ACCOUNT_HEADER, RUNNER_DEVICE_HEADER, RUNNER_EPOCH_HEADER } from "./env";

const ID_RE = /^[A-Za-z0-9_-]{1,128}$/;

export const forward = (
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
  const stub = ns.get(ns.idFromName(name));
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
  return stub.fetch(new Request(url.toString(), { method: request.method, body: request.body, headers }));
};

export const deviceParam = (url: URL): string => {
  const device = url.searchParams.get("device") ?? "";
  return ID_RE.test(device) ? `&device=${device}` : "";
};
