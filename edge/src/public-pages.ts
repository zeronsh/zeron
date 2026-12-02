/**
 * Public Pages host router served exclusively on `pages.zeron.sh`
 * (and `pages-staging.zeron.sh`, `pages.localhost` for local dev).
 *
 * Completely isolated from `admin.zeron.sh`:
 * - Never mentions `admin.zeron.sh`, admin auth routes, author emails, or
 *   version history.
 * - Private and nonexistent pages return the exact same 404 response (no
 *   existence oracle).
 * - Renders a clean, standalone Zeron viewer chrome around a strictly
 *   sandboxed iframe (`/r/<slug>`).
 */
import { pageAssetKey, pageBlobKey, publicPagesOrigin, serveSandboxedPageHtml } from "./admin-pages";
import type { Env } from "./env";
import { servePagesKit } from "./pages-kit";

const PUBLIC_PAGES_HOSTS = new Set(["pages.zeron.sh", "pages-staging.zeron.sh", "pages.localhost"]);

/** Whether `url` targets the dedicated public pages origin (`pages.zeron.sh`). */
export const isPublicPagesHost = (url: URL): boolean => {
  const host = url.hostname.toLowerCase();
  return PUBLIC_PAGES_HOSTS.has(host) || (host.startsWith("pages.") && host.endsWith(".localhost"));
};

interface PublicPageRow {
  id: string;
  slug: string;
  title: string;
  description: string | null;
  current_hash: string;
  updated_at: number;
}

const escapeHtml = (input: string): string =>
  input
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;")
    .replace(/'/g, "&#39;");

const formatPublicDate = (ms: number): string => {
  try {
    return new Date(ms).toLocaleDateString("en-US", {
      month: "short",
      day: "numeric",
      year: "numeric",
      timeZone: "UTC"
    });
  } catch {
    return "";
  }
};

const ZERON_MARK_SVG = `<svg width="20" height="12" viewBox="0 0 49 29" fill="currentColor" aria-hidden="true" style="display:block;flex:none"><rect x="0" y="0" width="9" height="9" rx="2.7"/><rect x="10" y="0" width="9" height="9" rx="2.7"/><rect x="20" y="0" width="9" height="9" rx="2.7"/><rect x="40" y="0" width="9" height="9" rx="2.7"/><rect x="0" y="10" width="9" height="9" rx="2.7"/><rect x="10" y="10" width="9" height="9" rx="2.7"/><rect x="30" y="10" width="9" height="9" rx="2.7"/><rect x="40" y="10" width="9" height="9" rx="2.7"/><rect x="0" y="20" width="9" height="9" rx="2.7"/><rect x="20" y="20" width="9" height="9" rx="2.7"/><rect x="30" y="20" width="9" height="9" rx="2.7"/><rect x="40" y="20" width="9" height="9" rx="2.7"/></svg>`;

const SHELL_SECURITY_HEADERS: Record<string, string> = {
  "content-type": "text/html; charset=utf-8",
  "x-frame-options": "DENY",
  "x-content-type-options": "nosniff",
  "referrer-policy": "no-referrer",
  "content-security-policy":
    "default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; frame-src 'self'; img-src 'self' data:; frame-ancestors 'none'"
};

const renderNotFoundHtml = (): string => `<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width,initial-scale=1">
  <meta name="robots" content="noindex,nofollow">
  <title>Page not found · Zeron</title>
  <style>
    :root { color-scheme: dark; }
    * { box-sizing: border-box; }
    html, body { height: 100%; margin: 0; background: #09090b; color: #f4f4f6; font-family: -apple-system, BlinkMacSystemFont, "Inter", "Segoe UI", sans-serif; -webkit-font-smoothing: antialiased; }
    body { display: grid; place-items: center; padding: 24px; }
    .card { width: 100%; max-width: 400px; padding: 28px; border-radius: 14px; border: 1px solid rgba(255,255,255,0.085); background: #111114; }
    .brand { display: inline-flex; align-items: center; gap: 8px; color: #f4f4f6; text-decoration: none; font-size: 13.5px; font-weight: 580; letter-spacing: -0.02em; }
    h1 { margin: 20px 0 8px; font-size: 17px; font-weight: 580; letter-spacing: -0.02em; }
    p { margin: 0; font-size: 13.5px; line-height: 1.55; color: rgba(244,244,246,0.62); }
  </style>
</head>
<body>
  <div class="card">
    <a class="brand" href="https://zeron.sh" rel="noopener noreferrer">${ZERON_MARK_SVG}<span>Zeron</span></a>
    <h1>Page not found</h1>
    <p>This link may have expired, moved, or is no longer publicly shared.</p>
  </div>
</body>
</html>`;

const renderPublicViewerHtml = (page: PublicPageRow): string => {
  const safeTitle = escapeHtml(page.title);
  const safeDesc = escapeHtml(page.description || page.title);
  const encodedSlug = encodeURIComponent(page.slug);
  const updatedLabel = formatPublicDate(page.updated_at);

  return `<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width,initial-scale=1">
  <meta name="robots" content="noindex,nofollow">
  <title>${safeTitle} · Zeron</title>
  <meta name="description" content="${safeDesc}">
  <meta property="og:type" content="article">
  <meta property="og:title" content="${safeTitle}">
  <meta property="og:description" content="${safeDesc}">
  <meta name="twitter:card" content="summary">
  <meta name="twitter:title" content="${safeTitle}">
  <meta name="twitter:description" content="${safeDesc}">
  <style>
    :root { color-scheme: dark; }
    * { box-sizing: border-box; }
    html, body { height: 100%; margin: 0; background: #09090b; color: #f4f4f6; font-family: -apple-system, BlinkMacSystemFont, "Inter", "Segoe UI", sans-serif; -webkit-font-smoothing: antialiased; overflow: hidden; }
    .shell { display: flex; flex-direction: column; height: 100vh; height: 100dvh; width: 100%; }
    .bar { flex: none; height: 46px; padding: 0 14px; display: flex; align-items: center; justify-content: space-between; gap: 12px; border-bottom: 1px solid rgba(255,255,255,0.08); background: #0b0b0e; }
    .bar-left { display: flex; align-items: center; gap: 10px; min-width: 0; }
    .brand { display: inline-flex; align-items: center; gap: 7px; color: #f4f4f6; text-decoration: none; font-size: 13px; font-weight: 560; letter-spacing: -0.02em; flex: none; opacity: 0.92; transition: opacity 120ms ease; }
    .brand:hover { opacity: 1; }
    .sep { width: 1px; height: 14px; background: rgba(255,255,255,0.12); flex: none; }
    .title { font-size: 13px; font-weight: 500; color: rgba(244,244,246,0.88); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
    .bar-right { display: flex; align-items: center; gap: 8px; flex: none; }
    .date { font-size: 11.5px; color: rgba(244,244,246,0.44); font-variant-numeric: tabular-nums; }
    .btn { height: 28px; padding: 0 10px; border-radius: 6px; border: 1px solid rgba(255,255,255,0.10); background: rgba(255,255,255,0.04); color: rgba(244,244,246,0.82); font-family: inherit; font-size: 12px; font-weight: 500; cursor: pointer; display: inline-flex; align-items: center; gap: 5px; transition: background-color 120ms ease, border-color 120ms ease, color 120ms ease; }
    .btn:hover { background: rgba(255,255,255,0.09); border-color: rgba(255,255,255,0.18); color: #fff; }
    .frame-wrap { flex: 1; min-height: 0; position: relative; background: #09090b; }
    iframe { width: 100%; height: 100%; border: 0; display: block; background: #09090b; }
    .shell.zen .bar { display: none; }
    .zen-exit { display: none; position: fixed; top: 12px; right: 12px; z-index: 20; height: 28px; padding: 0 10px; border-radius: 999px; border: 1px solid rgba(255,255,255,0.14); background: rgba(11,11,14,0.86); color: rgba(244,244,246,0.86); font-family: inherit; font-size: 11.5px; cursor: pointer; backdrop-filter: blur(8px); }
    .shell.zen .zen-exit { display: inline-flex; align-items: center; }
    @media (max-width: 600px) {
      .date { display: none; }
      .bar { padding: 0 10px; }
    }
  </style>
</head>
<body>
  <div class="shell" id="shell">
    <header class="bar">
      <div class="bar-left">
        <a class="brand" href="https://zeron.sh" rel="noopener noreferrer" aria-label="Zeron">${ZERON_MARK_SVG}<span>Zeron</span></a>
        <span class="sep" aria-hidden="true"></span>
        <span class="title">${safeTitle}</span>
      </div>
      <div class="bar-right">
        ${updatedLabel ? `<span class="date">Updated ${escapeHtml(updatedLabel)}</span>` : ""}
        <button type="button" class="btn" id="copyBtn">Copy link</button>
        <button type="button" class="btn" id="zenBtn" title="Hide top bar">Expand</button>
      </div>
    </header>
    <button type="button" class="zen-exit" id="zenExitBtn">Show header</button>
    <div class="frame-wrap">
      <iframe
        src="/r/${encodedSlug}"
        title="${safeTitle}"
        sandbox="allow-scripts allow-popups allow-popups-to-escape-sandbox"
        referrerpolicy="no-referrer"
      ></iframe>
    </div>
  </div>
  <script>
    (function(){
      var shell = document.getElementById("shell");
      var copyBtn = document.getElementById("copyBtn");
      var zenBtn = document.getElementById("zenBtn");
      var zenExitBtn = document.getElementById("zenExitBtn");
      if (copyBtn) {
        copyBtn.addEventListener("click", function(){
          if (!navigator.clipboard) return;
          navigator.clipboard.writeText(window.location.href).then(function(){
            copyBtn.textContent = "Copied";
            setTimeout(function(){ copyBtn.textContent = "Copy link"; }, 1400);
          }).catch(function(){});
        });
      }
      if (zenBtn) {
        zenBtn.addEventListener("click", function(){ shell.classList.add("zen"); });
      }
      if (zenExitBtn) {
        zenExitBtn.addEventListener("click", function(){ shell.classList.remove("zen"); });
      }
    })();
  </script>
</body>
</html>`;
};

const findPublicPage = async (db: D1Database, slugOrId: string): Promise<PublicPageRow | null> =>
  db
    .prepare(
      `SELECT id, slug, title, description, current_hash, updated_at
       FROM admin_pages
       WHERE deleted_at IS NULL AND visibility = 'public' AND (slug = ?1 OR id = ?1)
       LIMIT 1`
    )
    .bind(slugOrId)
    .first<PublicPageRow>();

/** Exclusive router for the `pages.zeron.sh` public sharing origin. */
export const handlePublicPagesHost = async (
  request: Request,
  env: Env,
  url: URL
): Promise<Response> => {
  if (url.pathname === "/health" && (request.method === "GET" || request.method === "HEAD")) {
    return new Response(request.method === "HEAD" ? null : JSON.stringify({ ok: true, surface: "pages" }), {
      headers: { "content-type": "application/json; charset=utf-8", "cache-control": "no-store" }
    });
  }

  if (url.pathname === "/robots.txt" && (request.method === "GET" || request.method === "HEAD")) {
    return new Response(request.method === "HEAD" ? null : "User-agent: *\nDisallow: /\n", {
      headers: { "content-type": "text/plain; charset=utf-8", "cache-control": "public, max-age=3600" }
    });
  }

  const kit = servePagesKit(url.pathname, request.method);
  if (kit) return kit;

  if (request.method !== "GET" && request.method !== "HEAD") {
    return new Response("Method Not Allowed", { status: 405, headers: { allow: "GET, HEAD" } });
  }

  const parts = url.pathname.split("/").filter(Boolean);

  // GET /a/:assetId — immutable uploaded media assets
  if (parts.length === 2 && parts[0] === "a" && parts[1] && /^as_[a-f0-9]{12,32}$/.test(parts[1])) {
    const obj = await env.BLOBS.get(pageAssetKey(parts[1]));
    if (!obj) {
      return new Response("Not Found", { status: 404, headers: { "content-type": "text/plain; charset=utf-8" } });
    }
    const contentType = obj.httpMetadata?.contentType || "application/octet-stream";
    const headers: Record<string, string> = {
      "content-type": contentType,
      "cache-control": "public, max-age=31536000, immutable",
      "x-content-type-options": "nosniff",
      "access-control-allow-origin": "*"
    };
    if (contentType === "image/svg+xml") {
      headers["content-security-policy"] = "default-src 'none'; sandbox";
    }
    return new Response(request.method === "HEAD" ? null : obj.body, { status: 200, headers });
  }

  if (!env.ERRORS_DB) {
    return new Response(request.method === "HEAD" ? null : renderNotFoundHtml(), {
      status: 404,
      headers: { ...SHELL_SECURITY_HEADERS, "cache-control": "no-store" }
    });
  }

  // GET /r/:slug — sandboxed raw HTML for the public viewer iframe
  if (parts.length === 2 && parts[0] === "r" && parts[1]) {
    let slug: string;
    try {
      slug = decodeURIComponent(parts[1]);
    } catch {
      return serveSandboxedPageHtml(renderNotFoundHtml(), 404, publicPagesOrigin(url), "no-store", request.method);
    }
    const page = await findPublicPage(env.ERRORS_DB, slug);
    if (!page) {
      return serveSandboxedPageHtml(renderNotFoundHtml(), 404, publicPagesOrigin(url), "no-store", request.method);
    }
    const blob = await env.BLOBS.get(pageBlobKey(page.current_hash));
    if (!blob) {
      return serveSandboxedPageHtml(renderNotFoundHtml(), 404, publicPagesOrigin(url), "no-store", request.method);
    }
    const html = await blob.text();
    return serveSandboxedPageHtml(html, 200, publicPagesOrigin(url), "public, max-age=60, must-revalidate", request.method);
  }

  // GET /:slug — clean public Zeron viewer shell
  if (parts.length === 1 && parts[0]) {
    let slug: string;
    try {
      slug = decodeURIComponent(parts[0]);
    } catch {
      return new Response(request.method === "HEAD" ? null : renderNotFoundHtml(), {
        status: 404,
        headers: { ...SHELL_SECURITY_HEADERS, "cache-control": "no-store" }
      });
    }
    const page = await findPublicPage(env.ERRORS_DB, slug);
    if (!page) {
      return new Response(request.method === "HEAD" ? null : renderNotFoundHtml(), {
        status: 404,
        headers: { ...SHELL_SECURITY_HEADERS, "cache-control": "no-store" }
      });
    }
    return new Response(request.method === "HEAD" ? null : renderPublicViewerHtml(page), {
      status: 200,
      headers: { ...SHELL_SECURITY_HEADERS, "cache-control": "public, max-age=60, must-revalidate" }
    });
  }

  // Root `/` or unknown paths: never list pages, never hint at admin
  return new Response(request.method === "HEAD" ? null : renderNotFoundHtml(), {
    status: 404,
    headers: { ...SHELL_SECURITY_HEADERS, "cache-control": "no-store" }
  });
};
