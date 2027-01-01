/**
 * Admin Errors Dashboard router served on `admin.zeron.sh`
 * (and `admin-staging.zeron.sh`, `admin.localhost` for local dev).
 *
 * Host-isolated from `edge.zeron.sh`: requests arriving on the admin host only
 * reach `/`, `/errors`, `/admin/*` (static Solid 2.0 + `@ui-sdk/solid` bundle
 * built from `apps/admin-web`), `/auth/*`, `/api/me`, `/api/errors/*`, and
 * `/health`, so admin session cookies never share an origin with user
 * sync/relay routes.
 */
import { handleAdminCreditsApi } from "./admin-credits";
import { handleAdminAuthRoute, resolveAdminAuth } from "./admin-auth";
import { handleAdminChatGptApi } from "./admin-chatgpt";
import { handleAdminContributorsApi } from "./admin-contributors";
import { handleAdminErrorsApi } from "./admin-errors";
import { handleAdminGithubConnectionApi } from "./admin-github";
import { handleAdminMcpRoute } from "./admin-mcp";
import { handleAdminOAuthRoute } from "./admin-oauth";
import { handleAdminPagesApi, toSummary, type PageRow } from "./admin-pages";
import { handleAdminPrsApi } from "./admin-prs";
import { handleAdminSettingsApi } from "./admin-settings";
import { handleAdminUsersApi } from "./admin-users";
import type { Env } from "./env";

const ADMIN_HOSTS = new Set(["admin.zeron.sh", "admin-staging.zeron.sh", "admin.localhost"]);

/** Whether `url` targets the dedicated admin dashboard origin. */
export const isAdminHost = (url: URL): boolean => {
  const host = url.hostname.toLowerCase();
  return ADMIN_HOSTS.has(host) || (host.startsWith("admin.") && host.endsWith(".localhost"));
};

const DASHBOARD_SECURITY_HEADERS: Record<string, string> = {
  "content-type": "text/html; charset=utf-8",
  "cache-control": "no-store",
  "x-frame-options": "DENY",
  "x-content-type-options": "nosniff",
  "referrer-policy": "no-referrer",
  "content-security-policy":
    "default-src 'self'; style-src 'self' 'unsafe-inline'; script-src 'self'; font-src 'self'; img-src 'self' data: https:; connect-src 'self'; frame-src 'self'; frame-ancestors 'none'"
};

const FALLBACK_HTML = `<!doctype html>
<html lang="en" class="dark">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>Zeron Admin</title>
</head>
<body style="margin:0;background:#08080a;color:#ededef;font-family:-apple-system,BlinkMacSystemFont,sans-serif;display:grid;place-items:center;min-height:100vh">
<div style="max-width:420px;padding:24px;border:1px solid rgba(255,255,255,.1);border-radius:10px;background:#0e0e10">
  <h1 style="margin:0 0 8px;font-size:15px">Zeron Admin</h1>
  <p style="margin:0;font-size:13px;color:rgba(237,237,239,.64)">Admin web assets are not attached to this environment. Run <code>npm run admin-assets</code> in <code>edge/</code>.</p>
</div>
</body>
</html>`;

const serveDashboardHtml = async (env: Env, url: URL): Promise<Response> => {
  if (env.ASSETS) {
    const assetReq = new Request(new URL("/admin/index.html", url.origin), { method: "GET" });
    const assetRes = await env.ASSETS.fetch(assetReq);
    if (assetRes.ok) {
      return new Response(assetRes.body, {
        status: 200,
        headers: DASHBOARD_SECURITY_HEADERS
      });
    }
  }
  return new Response(FALLBACK_HTML, {
    status: 200,
    headers: DASHBOARD_SECURITY_HEADERS
  });
};

const isAdminSpaPath = (pathname: string): boolean => {
  if (
    pathname === "/" ||
    pathname === "/errors" ||
    pathname === "/users" ||
    pathname === "/credits" ||
    pathname === "/admin" ||
    pathname === "/pages" ||
    pathname === "/prs" ||
    pathname === "/contributors" ||
    pathname === "/settings" ||
    pathname === "/connections/chatgpt" ||
    pathname === "/connections/github"
  ) {
    return true;
  }
  return (
    pathname.startsWith("/pages/") ||
    pathname.startsWith("/prs/") ||
    pathname.startsWith("/contributors/") ||
    pathname.startsWith("/settings/")
  );
};

/** Exclusive router for the `admin.zeron.sh` origin. */
export const handleAdminDashboard = async (
  request: Request,
  env: Env,
  url: URL,
  nowMs = Date.now()
): Promise<Response> => {
  if (url.pathname === "/health" && request.method === "GET") {
    return new Response(
      JSON.stringify({ ok: true, surface: "admin", dbConfigured: Boolean(env.ERRORS_DB) }),
      { headers: { "content-type": "application/json", "cache-control": "no-store" } }
    );
  }

  const oauth = await handleAdminOAuthRoute(request, env, url, nowMs);
  if (oauth) return oauth;

  const mcp = await handleAdminMcpRoute(request, env, url, nowMs);
  if (mcp) return mcp;

  const auth = await handleAdminAuthRoute(request, env, url, nowMs);
  if (auth) return auth;

  // One small read for the navigation rail. Opening a page should never
  // start the event analytics, issue search and PR review services together.
  if (url.pathname === "/api/sidebar" && request.method === "GET") {
    const auth = await resolveAdminAuth(request, env, url, nowMs);
    if (!auth.ok) return Response.json({ error: auth.reason }, { status: auth.status });
    const db = env.ERRORS_DB;
    if (!db) return Response.json({ error: "db_not_configured" }, { status: 503 });
    const [issues, prs, pages, total] = await db.batch<Record<string, unknown>>([
      db.prepare("SELECT COUNT(*) AS totalIssues, COUNT(*) FILTER (WHERE status = 'open') AS openIssues FROM error_issues"),
      db.prepare(`SELECT COUNT(*) FILTER (WHERE state = 'open') AS open,
        COUNT(*) FILTER (WHERE state = 'open' AND latest_review_id IS NULL) AS needsReview,
        COUNT(*) FILTER (WHERE state = 'open' AND (open_p0_count > 0 OR open_p1_count > 0)) AS blockingP0P1,
        COUNT(*) FILTER (WHERE latest_review_id IS NOT NULL) AS reviewed FROM admin_pull_requests`),
      db.prepare("SELECT * FROM admin_pages WHERE deleted_at IS NULL ORDER BY updated_at DESC, id DESC LIMIT 5"),
      db.prepare("SELECT COUNT(*) AS total FROM admin_pages WHERE deleted_at IS NULL")
    ]);
    return Response.json({
      issues: issues?.results[0], prs: prs?.results[0],
      pages: (pages?.results ?? []).map(row => toSummary(row as unknown as PageRow, url)),
      total: total?.results[0]?.total
    }, { headers: { "cache-control": "no-store" } });
  }

  const errorsApi = await handleAdminErrorsApi(request, env, url, nowMs);
  if (errorsApi) return errorsApi;

  const pagesApi = await handleAdminPagesApi(request, env, url, nowMs);
  if (pagesApi) return pagesApi;

  const settingsApi = await handleAdminSettingsApi(request, env, url, nowMs);
  if (settingsApi) return settingsApi;

  const chatGptApi = await handleAdminChatGptApi(request, env, url, nowMs);
  if (chatGptApi) return chatGptApi;

  const githubConnApi = await handleAdminGithubConnectionApi(request, env, url, nowMs);
  if (githubConnApi) return githubConnApi;

  const prsApi = await handleAdminPrsApi(request, env, url, nowMs);
  if (prsApi) return prsApi;

  const contributorsApi = await handleAdminContributorsApi(request, env, url, nowMs);
  if (contributorsApi) return contributorsApi;

  if (
    (request.method === "GET" || request.method === "HEAD") &&
    (url.pathname === "/admin/" || url.pathname === "/admin/index.html")
  ) {
    return serveDashboardHtml(env, url);
  }

  const credits = await handleAdminCreditsApi(request, env, url, nowMs);
  if (credits) return credits;

  const users = await handleAdminUsersApi(request, env, url, nowMs);
  if (users) return users;

  if ((request.method === "GET" || request.method === "HEAD") && url.pathname.startsWith("/admin/") && env.ASSETS) {
    const assetRes = await env.ASSETS.fetch(request);
    if (assetRes.status !== 404) return assetRes;
  }

  if (isAdminSpaPath(url.pathname) && (request.method === "GET" || request.method === "HEAD")) {
    return serveDashboardHtml(env, url);
  }

  return new Response(JSON.stringify({ error: "not_found" }), {
    status: 404,
    headers: { "content-type": "application/json", "cache-control": "no-store" }
  });
};
