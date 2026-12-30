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
import { AdminSchemaNotReadyError, assertAdminHardeningSchemaReady } from "./admin-schema";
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

const SUN_SVG = `<svg width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><circle cx="8" cy="8" r="2.75"/><path d="M8 2v1.25M8 12.75V14M2 8h1.25M12.75 8H14M3.76 3.76l.88.88M11.36 11.36l.88.88M12.24 3.76l-.88.88M4.64 11.36l-.88.88"/></svg>`;
const MOON_SVG = `<svg width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M12.75 9.85A5.25 5.25 0 0 1 6.15 3.25a5.25 5.25 0 1 0 6.6 6.6Z"/></svg>`;

const renderPublicViewerHtml = (page: PublicPageRow): string => {
  const safeTitle = escapeHtml(page.title);
  const safeDesc = escapeHtml(page.description || page.title);
  const encodedSlug = encodeURIComponent(page.slug);
  const updatedLabel = formatPublicDate(page.updated_at);

  return `<!doctype html>
<html lang="en" data-theme="dark">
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
    :root {
      color-scheme: dark;
      --bg: #09090b;
      --bar-bg: #0b0b0e;
      --border: rgba(255,255,255,0.08);
      --border-strong: rgba(255,255,255,0.16);
      --ink: #f4f4f6;
      --ink-2: rgba(244,244,246,0.82);
      --ink-3: rgba(244,244,246,0.44);
      --btn-bg: rgba(255,255,255,0.04);
      --btn-hover: rgba(255,255,255,0.09);
      --zen-bg: rgba(11,11,14,0.86);
    }
    :root[data-theme="light"] {
      color-scheme: light;
      --bg: #fafaf9;
      --bar-bg: #ffffff;
      --border: rgba(17,17,20,0.09);
      --border-strong: rgba(17,17,20,0.18);
      --ink: #111114;
      --ink-2: rgba(17,17,20,0.78);
      --ink-3: rgba(17,17,20,0.48);
      --btn-bg: rgba(17,17,20,0.03);
      --btn-hover: rgba(17,17,20,0.07);
      --zen-bg: rgba(255,255,255,0.88);
    }
    * { box-sizing: border-box; }
    html, body { height: 100%; margin: 0; background: var(--bg); color: var(--ink); font-family: -apple-system, BlinkMacSystemFont, "Inter", "Segoe UI", sans-serif; -webkit-font-smoothing: antialiased; overflow: hidden; }
    .shell { display: flex; flex-direction: column; height: 100vh; height: 100dvh; width: 100%; }
    .bar { flex: none; height: 46px; padding: 0 14px; display: flex; align-items: center; justify-content: space-between; gap: 12px; border-bottom: 1px solid var(--border); background: var(--bar-bg); transition: background-color 140ms ease, border-color 140ms ease; }
    .bar-left { display: flex; align-items: center; gap: 10px; min-width: 0; }
    .brand { display: inline-flex; align-items: center; gap: 7px; color: var(--ink); text-decoration: none; font-size: 13px; font-weight: 560; letter-spacing: -0.02em; flex: none; opacity: 0.92; transition: opacity 120ms ease; }
    .brand:hover { opacity: 1; }
    .sep { width: 1px; height: 14px; background: var(--border-strong); flex: none; }
    .title { font-size: 13px; font-weight: 500; color: var(--ink-2); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
    .bar-right { display: flex; align-items: center; gap: 6px; flex: none; }
    .date { font-size: 11.5px; color: var(--ink-3); font-variant-numeric: tabular-nums; margin-right: 4px; }
    .btn { height: 28px; padding: 0 10px; border-radius: 6px; border: 1px solid var(--border); background: var(--btn-bg); color: var(--ink-2); font-family: inherit; font-size: 12px; font-weight: 500; cursor: pointer; display: inline-flex; align-items: center; justify-content: center; gap: 5px; transition: background-color 120ms ease, border-color 120ms ease, color 120ms ease; }
    .btn:hover { background: var(--btn-hover); border-color: var(--border-strong); color: var(--ink); }
    .btn-icon { width: 28px; padding: 0; }
    .icon-moon { display: none; }
    :root[data-theme="light"] .icon-sun { display: none; }
    :root[data-theme="light"] .icon-moon { display: inline-flex; }
    .frame-wrap { flex: 1; min-height: 0; position: relative; background: var(--bg); transition: background-color 140ms ease; }
    iframe { width: 100%; height: 100%; border: 0; display: block; background: transparent; }
    .shell.zen .bar { display: none; }
    .zen-exit { display: none; position: fixed; top: 12px; right: 12px; z-index: 20; height: 28px; padding: 0 10px; border-radius: 999px; border: 1px solid var(--border-strong); background: var(--zen-bg); color: var(--ink); font-family: inherit; font-size: 11.5px; cursor: pointer; backdrop-filter: blur(8px); }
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
        <button type="button" class="btn btn-icon" id="themeBtn" aria-label="Switch color mode" title="Toggle light/dark mode"><span class="icon-sun">${SUN_SVG}</span><span class="icon-moon">${MOON_SVG}</span></button>
        <button type="button" class="btn" id="copyBtn">Copy link</button>
        <button type="button" class="btn" id="zenBtn" title="Hide top bar">Expand</button>
      </div>
    </header>
    <button type="button" class="zen-exit" id="zenExitBtn">Show header</button>
    <div class="frame-wrap">
      <iframe
        id="pageFrame"
        src="/r/${encodedSlug}"
        title="${safeTitle}"
        sandbox="allow-scripts allow-popups allow-popups-to-escape-sandbox"
        referrerpolicy="no-referrer"
      ></iframe>
    </div>
  </div>
  <script>
    (function(){
      var root = document.documentElement;
      var shell = document.getElementById("shell");
      var frame = document.getElementById("pageFrame");
      var themeBtn = document.getElementById("themeBtn");
      var copyBtn = document.getElementById("copyBtn");
      var zenBtn = document.getElementById("zenBtn");
      var zenExitBtn = document.getElementById("zenExitBtn");
      var theme = "dark";
      try {
        var saved = localStorage.getItem("zeron-page-theme");
        if (saved === "light" || saved === "dark") theme = saved;
      } catch (_) {}
      function applyTheme(next) {
        theme = next;
        root.dataset.theme = next;
        if (themeBtn) themeBtn.title = next === "light" ? "Switch to dark mode" : "Switch to light mode";
        if (frame && frame.contentWindow) {
          try { frame.contentWindow.postMessage({ type: "zeron-page-theme", theme: next, hostToggle: true }, "*"); } catch (_) {}
        }
      }
      applyTheme(theme);
      if (frame) {
        frame.addEventListener("load", function(){ applyTheme(theme); });
      }
      window.addEventListener("message", function(e){
        if (frame && e.source === frame.contentWindow && e.data && e.data.type === "zeron-page-ready") {
          applyTheme(theme);
        }
      });
      if (themeBtn) {
        themeBtn.addEventListener("click", function(){
          var next = theme === "light" ? "dark" : "light";
          try { localStorage.setItem("zeron-page-theme", next); } catch (_) {}
          applyTheme(next);
        });
      }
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

const etagMatches = (request: Request, etag: string): boolean => {
  const inm = request.headers.get("if-none-match");
  if (!inm) return false;
  const norm = etag.replace(/^W\//, "").trim();
  for (const raw of inm.split(",")) {
    const candidate = raw.trim();
    if (candidate === "*" || candidate.replace(/^W\//, "") === norm) return true;
  }
  return false;
};

const PUBLIC_REVALIDATE_CACHE_CONTROL = "public, max-age=0, must-revalidate";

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

  if (!env.ERRORS_DB) {
    return new Response(request.method === "HEAD" ? null : renderNotFoundHtml(), {
      status: 404,
      headers: { ...SHELL_SECURITY_HEADERS, "cache-control": "no-store" }
    });
  }

  // GET /a/:assetId — uploaded media assets, strictly gated by active public page's live version
  if (parts.length === 2 && parts[0] === "a" && parts[1] && /^as_[a-f0-9]{12,32}$/.test(parts[1])) {
    try {
      await assertAdminHardeningSchemaReady(env.ERRORS_DB);
    } catch (err) {
      if (err instanceof AdminSchemaNotReadyError) {
        return new Response("Service Unavailable", {
          status: 503,
          headers: { "content-type": "text/plain; charset=utf-8", "cache-control": "no-store" }
        });
      }
      throw err;
    }
    const assetRow = await env.ERRORS_DB.prepare(
      `SELECT a.id, a.content_type, a.r2_key, a.created_at
       FROM admin_page_assets a
       INNER JOIN admin_page_version_assets l ON l.asset_id = a.id
       INNER JOIN admin_pages p ON p.id = l.page_id AND p.current_version = l.version
       WHERE a.id = ?1 AND p.deleted_at IS NULL AND p.visibility = 'public'
       LIMIT 1`
    )
      .bind(parts[1])
      .first<{ id: string; content_type: string; r2_key: string; created_at: number }>();

    if (!assetRow) {
      return new Response("Not Found", {
        status: 404,
        headers: { "content-type": "text/plain; charset=utf-8", "cache-control": "no-store" }
      });
    }

    const obj = await env.BLOBS.get(assetRow.r2_key || pageAssetKey(parts[1]));
    if (!obj) {
      return new Response("Not Found", {
        status: 404,
        headers: { "content-type": "text/plain; charset=utf-8", "cache-control": "no-store" }
      });
    }

    const contentType = obj.httpMetadata?.contentType || assetRow.content_type || "application/octet-stream";
    const etag = obj.httpEtag || `"${assetRow.id}-${assetRow.created_at}"`;
    const headers: Record<string, string> = {
      "content-type": contentType,
      "cache-control": PUBLIC_REVALIDATE_CACHE_CONTROL,
      etag,
      "x-content-type-options": "nosniff",
      "access-control-allow-origin": "*"
    };
    if (contentType === "image/svg+xml") {
      headers["content-security-policy"] = "default-src 'none'; sandbox";
    }
    if (etagMatches(request, etag)) {
      return new Response(null, { status: 304, headers });
    }
    return new Response(request.method === "HEAD" ? null : obj.body, { status: 200, headers });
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
    const etag = `"${page.current_hash}"`;
    if (etagMatches(request, etag)) {
      return new Response(null, {
        status: 304,
        headers: {
          "cache-control": PUBLIC_REVALIDATE_CACHE_CONTROL,
          etag
        }
      });
    }
    const blob = await env.BLOBS.get(pageBlobKey(page.current_hash));
    if (!blob) {
      return serveSandboxedPageHtml(renderNotFoundHtml(), 404, publicPagesOrigin(url), "no-store", request.method);
    }
    const html = await blob.text();
    return serveSandboxedPageHtml(html, 200, publicPagesOrigin(url), PUBLIC_REVALIDATE_CACHE_CONTROL, request.method, {
      etag
    });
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
    const etag = `"shell-${page.id}-${page.current_hash}-${page.updated_at}"`;
    if (etagMatches(request, etag)) {
      return new Response(null, {
        status: 304,
        headers: {
          ...SHELL_SECURITY_HEADERS,
          "cache-control": PUBLIC_REVALIDATE_CACHE_CONTROL,
          etag
        }
      });
    }
    return new Response(request.method === "HEAD" ? null : renderPublicViewerHtml(page), {
      status: 200,
      headers: {
        ...SHELL_SECURITY_HEADERS,
        "cache-control": PUBLIC_REVALIDATE_CACHE_CONTROL,
        etag
      }
    });
  }

  // Root `/` or unknown paths: never list pages, never hint at admin
  return new Response(request.method === "HEAD" ? null : renderNotFoundHtml(), {
    status: 404,
    headers: { ...SHELL_SECURITY_HEADERS, "cache-control": "no-store" }
  });
};
