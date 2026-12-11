import {
  AUTH_ORG_HEADER,
  AUTH_USER_HEADER,
  ROOM_KIND_HEADER,
  RUNNER_ACCOUNT_HEADER,
  RUNNER_DEVICE_HEADER,
  RUNNER_EPOCH_HEADER,
  type Env
} from "./env";
import { fetchDurableObject } from "./forward";
import type { RunnerDrop } from "./runner-revocation";

export function chatRoute(
  request: Request,
  env: Pick<Env, "CHAT_ROOMS">,
  userId: string,
  orgId?: string,
  runner?: RunnerDrop
): Promise<Response> | Response | undefined {
  const url = new URL(request.url);
  const parts = url.pathname.split("/").filter(Boolean);
  const id = /^[A-Za-z0-9_-]{1,128}$/;
  if (parts[0] !== "chat2" || !parts[1] || !id.test(parts[1]) || !parts[2]) return;
  const chat = parts[1];
  const route = parts[2];
  let targetPath = `/${route}`;
  if (parts.length === 4 && route === "comments" && id.test(parts[3]!)) {
    if (request.method !== "PATCH" && request.method !== "DELETE") {
      return new Response("not found", { status: 404 });
    }
    targetPath = `/comments/${parts[3]}`;
  } else {
    if (parts.length !== 3) return new Response("not found", { status: 404 });
    if (route === "ws") {
      if (request.headers.get("upgrade")?.toLowerCase() !== "websocket") {
        return new Response("expected websocket", { status: 426 });
      }
      const device = url.searchParams.get("device") ?? "";
      const host = url.searchParams.get("hostDevice");
      url.search = "";
      if (id.test(device)) url.searchParams.set("device", device);
      if (host !== null) url.searchParams.set("hostDevice", host);
    } else {
      const routes: Record<string, string[]> = {
        checkpoint: ["GET", "POST"],
        "checkpoint-part": ["POST"],
        "checkpoint-upload-part": ["POST"],
        "checkpoint-upload-commit": ["POST"],
        rows: ["GET", "POST"],
        comments: ["GET", "POST"],
        tail: ["GET", "PUT"], diff: ["GET", "PUT"], stats: ["GET"], reset: ["POST"]
      };
      if (!routes[route]?.includes(request.method)) return new Response("not found", { status: 404 });
    }
  }
  url.searchParams.set("chatId", chat);
  url.pathname = targetPath;
  const headers = new Headers(request.headers);
  headers.delete(ROOM_KIND_HEADER);
  headers.delete(RUNNER_DEVICE_HEADER);
  headers.delete(RUNNER_ACCOUNT_HEADER);
  headers.delete(RUNNER_EPOCH_HEADER);
  if (runner) {
    headers.set(RUNNER_DEVICE_HEADER, runner.device);
    headers.set(RUNNER_EPOCH_HEADER, String(runner.epoch));
  }
  headers.set(AUTH_USER_HEADER, userId);
  headers.delete(AUTH_ORG_HEADER);
  if (orgId) headers.set(AUTH_ORG_HEADER, orgId);
  const target = url.toString();
  const isRead =
    (request.method === "GET" || request.method === "HEAD") &&
    request.headers.get("upgrade")?.toLowerCase() !== "websocket";
  return fetchDurableObject(
    env.CHAT_ROOMS,
    `chat2/${chat}`,
    request,
    () =>
      isRead
        ? new Request(target, { method: request.method, headers })
        : new Request(target, { method: request.method, body: request.body, headers }),
    route === "rows" ? { safeToRetry: false } : undefined
  );
}
