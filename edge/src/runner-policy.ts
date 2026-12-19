import type { Verified } from "./auth";

const LEGACY_ROOTS = new Set(["session", "tail", "stats", "diff", "snapshot", "append", "workspace"]);

export const runnerRefusal = (auth: Verified, method: string, url: URL): string | undefined => {
  if (auth.kind !== "runner") return undefined;
  const parts = url.pathname.split("/").filter(Boolean);
  const root = parts[0] ?? "";
  if (root === "auth") return "runner tokens cannot manage the account";
  if (root === "cloud") {
    const sessions = parts[2] === "sessions";
    if (sessions && parts.length === 3 && method === "POST") return undefined;
    if (sessions && parts.length === 4 && method === "DELETE") return undefined;
    if (sessions && parts.length === 5 && method === "POST" && (parts[4] === "wake" || parts[4] === "sleep")) return undefined;
    return "runner tokens cannot manage the account";
  }
  if (LEGACY_ROOTS.has(root)) return "runner tokens cannot use the legacy rooms";
  switch (root) {
    case "vault":
      if (method === "POST" && parts.length === 3 && (parts[2] === "grant" || parts[2] === "grants")) return undefined;
      if (method === "GET" && parts.length === 3 && parts[2] === "connections") return undefined;
      if (
        method === "POST" &&
        parts.length === 4 &&
        parts[2] === "connections" &&
        (parts[3] === "grant" || parts[3] === "grants")
      ) {
        return undefined;
      }
      return "runner tokens may only request vault grants";
    case "device":
      if (parts[1] === auth.deviceId) return undefined;
      if (parts[2] === "status" && parts.length === 3 && method === "GET") return undefined;
      if (parts[2] === "ws" && parts.length === 3 && (url.searchParams.get("role") ?? "client") === "client") return undefined;
      if (parts[2] === "nudge" && parts.length === 3 && method === "POST") return undefined;
      return "a runner reaches another device's room only as a client";
    case "registry":
      if (parts[2] === "ws" || (parts[2] === "rows" && method === "GET") || (parts[2] === "push" && method === "POST")) {
        return undefined;
      }
      return "runner tokens may only sync registry rows";
    case "preview":
      if (parts.length === 3 && parts[2] === "ws") return undefined;
      return "runner tokens cannot use this route";
    case "chat2":
    case "blob":
      return undefined;
    case "runner":
      return undefined;
    case "attachments":
      return undefined;
    case "plugin-keys":
      if (method === "GET" && parts.length === 2) return undefined;
      return "runner tokens may only look up plugin keys";
    default:
      return "runner tokens cannot use this route";
  }
};
