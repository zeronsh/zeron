import type { Env } from "./env";
import { json } from "./http";

export async function releaseRoute(request: Request, env: Env, url: URL): Promise<Response | null> {
  const parts = url.pathname.split("/").filter(Boolean);
  if (parts[0] !== "releases" || parts.length < 2 || (request.method !== "GET" && request.method !== "HEAD")) {
    return null;
  }
  const key = decodeURIComponent(url.pathname.slice("/releases/".length));
  if (key.length === 0 || key.includes("..")) return json({ error: "bad request" }, 400);
  // Resolve stable download links only after the publisher has uploaded every artifact.
  const latest = /^zeron-latest-(macos-arm64\.dmg|windows-x86_64(?:-setup\.exe|\.zip)|linux-(?:x86_64|aarch64)\.tar\.gz)$/.exec(key);
  if (latest) {
    const pointer = await env.RELEASES.get("latest.txt");
    const version = (await pointer?.text())?.trim();
    if (!version || !/^\d+\.\d+\.\d+$/.test(version)) return json({ error: "release_unavailable" }, 503);
    return new Response(null, {
      status: 302,
      headers: { location: `/releases/zeron-${version}-${latest[1]}`, "cache-control": "no-store" }
    });
  }
  const object = await env.RELEASES.get(key);
  if (!object) return json({ error: "not_found" }, 404);
  const mutable = key.endsWith(".txt") || key.endsWith(".json");
  const headers = new Headers({
    "content-type": key.endsWith(".txt")
      ? "text/plain; charset=utf-8"
      : key.endsWith(".json")
        ? "application/json"
        : key.endsWith(".apk")
          ? "application/vnd.android.package-archive"
          : "application/octet-stream",
    "content-length": String(object.size),
    "cache-control":
      object.httpMetadata?.cacheControl ??
      (mutable ? "public, max-age=60" : "public, max-age=86400, immutable"),
    etag: object.httpEtag
  });
  return new Response(request.method === "HEAD" ? null : object.body, { headers });
}
