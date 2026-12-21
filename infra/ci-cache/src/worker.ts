interface Env {
  BUCKET: R2Bucket;
  WRITE_TOKEN: string;
}

const encoder = new TextEncoder();

function authorized(request: Request, expected: string): boolean {
  if (!expected) return false;
  const header = request.headers.get("Authorization");
  if (!header || !header.startsWith("Bearer ")) return false;
  const provided = header.slice("Bearer ".length);
  const a = encoder.encode(provided);
  const b = encoder.encode(expected);
  if (a.byteLength !== b.byteLength) return false;
  let diff = 0;
  for (let i = 0; i < a.byteLength; i++) {
    diff |= a[i] ^ b[i];
  }
  return diff === 0;
}

const SAFE_PATH = /^\/[A-Za-z0-9._/-]+$/;

function resolveKey(pathname: string): { key: string; isDir: boolean; immutable: boolean } | null {
  if (!SAFE_PATH.test(pathname) || pathname.includes("..")) {
    return null;
  }
  const normalized = pathname.replace(/\/{2,}/g, "/");
  if (normalized.startsWith("/sccache/")) {
    const rest = normalized.slice("/sccache/".length);
    if (!rest) return { key: "", isDir: true, immutable: false };
    const isDir = rest.endsWith("/");
    const key = isDir ? rest.slice(0, -1) : rest;
    const isCheck = key === ".sccache_check" || key.endsWith("/.sccache_check");
    return { key, isDir, immutable: !isCheck && !isDir };
  }
  if (normalized.startsWith("/tools/") || normalized.startsWith("/blobs/")) {
    const key = normalized.slice(1);
    if (!key || key.endsWith("/")) return null;
    return { key, isDir: false, immutable: false };
  }
  return null;
}

function propfindCollectionXml(href: string): string {
  const safeHref = href.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;");
  const now = new Date().toUTCString();
  return (
    `<?xml version="1.0" encoding="utf-8"?>` +
    `<D:multistatus xmlns:D="DAV:"><D:response>` +
    `<D:href>${safeHref}</D:href>` +
    `<D:propstat><D:prop>` +
    `<D:resourcetype><D:collection/></D:resourcetype>` +
    `<D:getlastmodified>${now}</D:getlastmodified>` +
    `<D:getcontentlength>0</D:getcontentlength>` +
    `</D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat>` +
    `</D:response></D:multistatus>`
  );
}

function propfindFileXml(href: string, obj: R2Object): string {
  const safeHref = href.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;");
  const modified = obj.uploaded.toUTCString();
  return (
    `<?xml version="1.0" encoding="utf-8"?>` +
    `<D:multistatus xmlns:D="DAV:"><D:response>` +
    `<D:href>${safeHref}</D:href>` +
    `<D:propstat><D:prop>` +
    `<D:resourcetype/>` +
    `<D:getlastmodified>${modified}</D:getlastmodified>` +
    `<D:getcontentlength>${obj.size}</D:getcontentlength>` +
    `</D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat>` +
    `</D:response></D:multistatus>`
  );
}

export default {
  async fetch(request: Request, env: Env): Promise<Response> {
    const url = new URL(request.url);
    if (url.pathname === "/health" && (request.method === "GET" || request.method === "HEAD")) {
      return new Response("ok\n", { status: 200, headers: { "Content-Type": "text/plain" } });
    }

    const target = resolveKey(url.pathname);
    if (!target) {
      return new Response("Not Found", { status: 404 });
    }

    switch (request.method) {
      case "GET": {
        if (target.isDir || !target.key) {
          return new Response("Not Found", { status: 404 });
        }
        const obj = await env.BUCKET.get(target.key);
        if (!obj) {
          return new Response("Not Found", { status: 404 });
        }
        const headers = new Headers();
        obj.writeHttpMetadata(headers);
        headers.set("ETag", obj.httpEtag);
        headers.set("Content-Length", String(obj.size));
        headers.set(
          "Cache-Control",
          target.immutable ? "public, max-age=31536000, immutable" : "no-cache",
        );
        return new Response(obj.body, { status: 200, headers });
      }

      case "HEAD": {
        if (target.isDir || !target.key) {
          return new Response(null, { status: 404 });
        }
        const obj = await env.BUCKET.head(target.key);
        if (!obj) {
          return new Response(null, { status: 404 });
        }
        const headers = new Headers();
        obj.writeHttpMetadata(headers);
        headers.set("ETag", obj.httpEtag);
        headers.set("Content-Length", String(obj.size));
        return new Response(null, { status: 200, headers });
      }

      case "PROPFIND": {
        if (target.isDir) {
          return new Response(propfindCollectionXml(url.pathname), {
            status: 207,
            headers: { "Content-Type": "application/xml; charset=utf-8" },
          });
        }
        const obj = await env.BUCKET.head(target.key);
        if (!obj) {
          return new Response("Not Found", { status: 404 });
        }
        return new Response(propfindFileXml(url.pathname, obj), {
          status: 207,
          headers: { "Content-Type": "application/xml; charset=utf-8" },
        });
      }

      case "MKCOL": {
        if (!authorized(request, env.WRITE_TOKEN)) {
          return new Response("Forbidden", { status: 403 });
        }
        return new Response(null, { status: 201 });
      }

      case "PUT": {
        if (!authorized(request, env.WRITE_TOKEN)) {
          return new Response("Forbidden", { status: 403 });
        }
        if (target.isDir || !target.key) {
          return new Response("Bad Request", { status: 400 });
        }
        if (request.headers.get("If-None-Match") === "*") {
          const result = await env.BUCKET.put(target.key, request.body ?? "", {
            onlyIf: { etagDoesNotMatch: "*" },
          });
          if (result === null) {
            return new Response("Precondition Failed", { status: 412 });
          }
          return new Response(null, { status: 201 });
        }
        await env.BUCKET.put(target.key, request.body ?? "");
        return new Response(null, { status: 201 });
      }

      case "DELETE": {
        if (!authorized(request, env.WRITE_TOKEN)) {
          return new Response("Forbidden", { status: 403 });
        }
        if (target.isDir || !target.key) {
          return new Response("Bad Request", { status: 400 });
        }
        await env.BUCKET.delete(target.key);
        return new Response(null, { status: 204 });
      }

      default:
        return new Response("Method Not Allowed", { status: 405 });
    }
  },
} satisfies ExportedHandler<Env>;
