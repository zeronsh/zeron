import { env } from "cloudflare:test";
import { beforeAll, beforeEach, describe, expect, it } from "vitest";
import errorsMigrationSql from "../../migrations/0001_errors.sql?raw";
import pagesMigrationSql from "../../migrations/0002_pages.sql?raw";
import oauthAssetsMigrationSql from "../../migrations/0004_admin_oauth_and_assets.sql?raw";
import hardeningMigrationSql from "../../migrations/0009_admin_hardening.sql?raw";
import wranglerConfigRaw from "../../wrangler.jsonc?raw";
import { handleAdminDashboard } from "../../src/admin-ui";
import type { Env } from "../../src/env";
import { handlePublicPagesHost, isPublicPagesHost } from "../../src/public-pages";

const applySql = async (db: D1Database, sql: string) => {
  const statements: string[] = [];
  let buf = "";
  let inTrigger = false;
  for (const rawLine of sql.split(/\r?\n/)) {
    const line = rawLine.trim();
    if (!line || line.startsWith("--")) continue;
    buf += `${rawLine}\n`;
    if (/^CREATE\s+TRIGGER\b/i.test(line)) inTrigger = true;
    if (inTrigger) {
      if (/\bEND;\s*$/i.test(line)) {
        statements.push(buf.trim());
        buf = "";
        inTrigger = false;
      }
    } else if (line.endsWith(";")) {
      statements.push(buf.trim());
      buf = "";
    }
  }
  if (buf.trim()) statements.push(buf.trim());
  for (const stmt of statements) {
    await db.prepare(stmt).run();
  }
};

const clearPageTables = async (db: D1Database) => {
  await db.batch([
    db.prepare("DELETE FROM admin_page_audit"),
    db.prepare("DELETE FROM admin_page_versions"),
    db.prepare("DELETE FROM admin_page_version_assets"),
    db.prepare("DELETE FROM admin_page_asset_links"),
    db.prepare("DELETE FROM admin_page_assets"),
    db.prepare("DELETE FROM admin_pages")
  ]);
};

const makeEnv = (): Env => ({
  ...(env as unknown as Env),
  ADMIN_TOKEN: "test-admin-token-secret",
  ADMIN_ACCESS: "alice@zeron.sh",
  AUTH_MODE: "workos"
});

const callAdmin = (url: string, init: RequestInit | undefined, customEnv: Env, nowMs?: number) =>
  handleAdminDashboard(new Request(url, init), customEnv, new URL(url), nowMs);

const callPublic = (url: string, init: RequestInit | undefined, customEnv: Env) =>
  handlePublicPagesHost(new Request(url, init), customEnv, new URL(url));

const mcpCall = async (
  customEnv: Env,
  name: string,
  args: Record<string, unknown> = {},
  nowMs?: number
) => {
  const res = await callAdmin(
    "https://admin.zeron.sh/mcp",
    {
      method: "POST",
      headers: {
        authorization: "Bearer test-admin-token-secret",
        "content-type": "application/json",
        accept: "application/json"
      },
      body: JSON.stringify({
        jsonrpc: "2.0",
        id: 1,
        method: "tools/call",
        params: { name, arguments: args }
      })
    },
    customEnv,
    nowMs
  );
  expect(res.status).toBe(200);
  const body = (await res.json()) as {
    result?: { isError?: boolean; structuredContent?: Record<string, unknown>; content?: { text: string }[] };
    error?: { code: number; message: string };
  };
  return body;
};

describe("Zeron Pages (MCP + Admin API + isolated pages.zeron.sh)", () => {
  beforeAll(async () => {
    await applySql(env.ERRORS_DB, errorsMigrationSql);
    await applySql(env.ERRORS_DB, pagesMigrationSql);
    await applySql(env.ERRORS_DB, oauthAssetsMigrationSql);
    await applySql(env.ERRORS_DB, hardeningMigrationSql);
  });

  beforeEach(async () => {
    await clearPageTables(env.ERRORS_DB);
  });

  it("recognizes dedicated public pages hostnames", () => {
    expect(isPublicPagesHost(new URL("https://pages.zeron.sh/hello"))).toBe(true);
    expect(isPublicPagesHost(new URL("https://pages-staging.zeron.sh/hello"))).toBe(true);
    expect(isPublicPagesHost(new URL("http://pages.localhost:8787/hello"))).toBe(true);
    expect(isPublicPagesHost(new URL("https://admin.zeron.sh/pages"))).toBe(false);
    expect(isPublicPagesHost(new URL("https://edge.zeron.sh/health"))).toBe(false);
  });

  it("exposes all Zeron Pages tools on /mcp and returns standardized kit in get_pages_guide", async () => {
    const customEnv = makeEnv();
    const listRes = await callAdmin(
      "https://admin.zeron.sh/mcp",
      {
        method: "POST",
        headers: {
          authorization: "Bearer test-admin-token-secret",
          "content-type": "application/json"
        },
        body: JSON.stringify({ jsonrpc: "2.0", id: 1, method: "tools/list", params: {} })
      },
      customEnv
    );
    const listBody = (await listRes.json()) as { result: { tools: { name: string }[] } };
    const names = listBody.result.tools.map((t) => t.name);
    for (const expected of [
      "get_pages_guide",
      "publish_page",
      "list_pages",
      "get_page",
      "update_page",
      "rollback_page",
      "delete_page",
      "upload_page_asset"
    ]) {
      expect(names).toContain(expected);
    }

    const guide = await mcpCall(customEnv, "get_pages_guide");
    expect(guide.result?.isError).toBeUndefined();
    expect(guide.result?.structuredContent?.kitVersion).toBe("v2");
    expect(guide.result?.structuredContent?.cssUrl).toBe("https://pages.zeron.sh/kit/v2/zeron-page.css");
    expect(guide.result?.structuredContent?.jsUrl).toBe("https://pages.zeron.sh/kit/v2/zeron-page.js");
    expect(guide.result?.structuredContent?.guideUrl).toBe("https://pages.zeron.sh/kit/v2/guide.md");
    expect(String(guide.result?.structuredContent?.baseHtml)).toContain("kit/v2/zeron-page.css");
    expect(String(guide.result?.structuredContent?.baseHtml)).toContain("kit/v2/zeron-page.js");
    expect(String(guide.result?.structuredContent?.guide)).toContain("Kit v2");
  });

  it("supports publish, idempotent republish, monotonic version history across rollbacks, and deletion", async () => {
    const customEnv = makeEnv();
    const v1Html = "<!doctype html><html><body><h1>Crash Report v1</h1><p>Initial draft</p></body></html>";
    const v2Html = "<!doctype html><html><body><h1>Crash Report v2</h1><p>Root cause confirmed</p></body></html>";
    const v3Html = "<!doctype html><html><body><h1>Crash Report v3</h1><p>Fix deployed</p></body></html>";

    // 1. Create page (private by default)
    const p1 = await mcpCall(
      customEnv,
      "publish_page",
      {
        title: "Q4 Crash Report",
        description: "Postmortem for desktop crash spike",
        html: v1Html,
        note: "Initial brief"
      },
      1_700_000_000_000
    );
    const created = p1.result?.structuredContent as {
      page: { id: string; slug: string; visibility: string; currentVersion: number; publicUrl: string | null; adminUrl: string; createdBy: { email: string } };
      version: number;
      created: boolean;
      unchanged: boolean;
    };
    expect(created.created).toBe(true);
    expect(created.unchanged).toBe(false);
    expect(created.version).toBe(1);
    expect(created.page.slug).toBe("q4-crash-report");
    expect(created.page.visibility).toBe("private");
    expect(created.page.publicUrl).toBeNull();
    expect(created.page.adminUrl).toBe("https://admin.zeron.sh/pages/q4-crash-report");
    expect(created.page.createdBy.email).toBe("operator@token");

    // 2. Idempotent republish with identical HTML bytes does NOT bump version
    const p1Dup = await mcpCall(
      customEnv,
      "publish_page",
      {
        pageId: created.page.id,
        title: "Q4 Crash Report",
        html: v1Html
      },
      1_700_000_010_000
    );
    expect(p1Dup.result?.structuredContent?.unchanged).toBe(true);
    expect(p1Dup.result?.structuredContent?.version).toBe(1);

    // 3. Publish v2 with changed HTML
    const p2 = await mcpCall(
      customEnv,
      "publish_page",
      {
        pageId: created.page.slug,
        title: "Q4 Crash Report (Updated)",
        html: v2Html,
        note: "Confirmed memory corruption in frame decode"
      },
      1_700_000_020_000
    );
    expect(p2.result?.structuredContent?.version).toBe(2);
    expect(p2.result?.structuredContent?.unchanged).toBe(false);

    // 4. Rollback to v1
    const rb = await mcpCall(
      customEnv,
      "rollback_page",
      { pageId: created.page.id, version: 1 },
      1_700_000_030_000
    );
    expect(rb.result?.structuredContent?.restoredVersion).toBe(1);

    // 5. Publishing new HTML after rollback advances monotonically to v3 (never overwrites v2!)
    const p3 = await mcpCall(
      customEnv,
      "publish_page",
      {
        pageId: created.page.id,
        title: "Q4 Crash Report (Final)",
        html: v3Html,
        note: "Shipped fix in 0.3.24"
      },
      1_700_000_040_000
    );
    expect(p3.result?.structuredContent?.version).toBe(3);

    // 6. Inspect detail & historical HTML (v2) + truncation
    const detail = await mcpCall(customEnv, "get_page", {
      pageId: created.page.slug,
      version: 2,
      includeHtml: true
    });
    const detailData = detail.result?.structuredContent as {
      page: { currentVersion: number };
      versions: { version: number; note: string | null; isCurrent: boolean }[];
      audit: { action: string }[];
      html: string;
      htmlVersion: number;
    };
    expect(detailData.page.currentVersion).toBe(3);
    expect(detailData.versions.map((v) => v.version)).toEqual([3, 2, 1]);
    expect(detailData.versions[0]?.isCurrent).toBe(true);
    expect(detailData.htmlVersion).toBe(2);
    expect(detailData.html).toContain("Root cause confirmed");
    expect(detailData.audit.some((a) => a.action === "rollback")).toBe(true);

    // 7. Delete frees slug immediately
    const del = await mcpCall(customEnv, "delete_page", { pageId: created.page.slug }, 1_700_000_050_000);
    expect(del.result?.isError).toBeUndefined();
    const listAfter = await mcpCall(customEnv, "list_pages", {});
    expect(listAfter.result?.structuredContent?.total).toBe(0);

    // Slug can now be reused
    const reused = await mcpCall(customEnv, "publish_page", {
      slug: "q4-crash-report",
      title: "Fresh Q4 Report",
      html: v1Html
    });
    expect(reused.result?.isError).toBeUndefined();
    expect((reused.result?.structuredContent as { page: { slug: string } }).page.slug).toBe("q4-crash-report");
  });

  it("enforces strict isolation on pages.zeron.sh (no admin leakage, no existence oracle) and sandbox CSP", async () => {
    const customEnv = makeEnv();
    const html = `<!doctype html><html><head><link rel="stylesheet" href="https://pages.zeron.sh/kit/v1/zeron-page.css"></head><body><h1>Latency Benchmark</h1><a href="https://example.com">Source</a></body></html>`;

    await mcpCall(customEnv, "publish_page", {
      slug: "latency-bench",
      title: "Latency Benchmark",
      description: "Edge p95 latency comparison",
      html
    });

    // Private page on pages.zeron.sh returns identical 404 to nonexistent slug (no existence oracle)
    const privRes = await callPublic("https://pages.zeron.sh/latency-bench", { method: "GET" }, customEnv);
    const missRes = await callPublic("https://pages.zeron.sh/does-not-exist", { method: "GET" }, customEnv);
    const rootRes = await callPublic("https://pages.zeron.sh/", { method: "GET" }, customEnv);
    expect(privRes.status).toBe(404);
    expect(missRes.status).toBe(404);
    expect(rootRes.status).toBe(404);
    const privBody = await privRes.text();
    const missBody = await missRes.text();
    expect(privBody).toBe(missBody);
    expect(privBody).not.toContain("admin.zeron.sh");
    expect(privBody).not.toContain("WorkOS");

    // Raw iframe route on pages.zeron.sh also 404s while private
    const privRaw = await callPublic("https://pages.zeron.sh/r/latency-bench", { method: "GET" }, customEnv);
    expect(privRaw.status).toBe(404);

    // Admin raw iframe route works with admin auth and enforces strict sandbox CSP
    const adminRaw = await callAdmin(
      "https://admin.zeron.sh/api/pages/latency-bench/raw",
      { headers: { authorization: "Bearer test-admin-token-secret" } },
      customEnv
    );
    expect(adminRaw.status).toBe(200);
    const adminCsp = adminRaw.headers.get("content-security-policy") ?? "";
    expect(adminCsp).toContain("sandbox allow-scripts allow-popups allow-popups-to-escape-sandbox");
    expect(adminCsp).not.toContain("allow-same-origin");
    expect(adminCsp).toContain("connect-src 'none'");
    expect(adminCsp).toContain("frame-ancestors 'self'");
    const adminRawText = await adminRaw.text();
    expect(adminRawText).toContain("Latency Benchmark");
    expect(adminRawText).toContain('setAttribute("target","_blank")');

    // Toggle visibility to public via admin HTTP API (requires explicit expectedVersion)
    const missingVerRes = await callAdmin(
      "https://admin.zeron.sh/api/pages/latency-bench",
      {
        method: "PATCH",
        headers: {
          authorization: "Bearer test-admin-token-secret",
          "content-type": "application/json"
        },
        body: JSON.stringify({ visibility: "public" })
      },
      customEnv
    );
    expect(missingVerRes.status).toBe(400);
    expect(((await missingVerRes.json()) as { error: string }).error).toBe("expected_version_required");

    const patchRes = await callAdmin(
      "https://admin.zeron.sh/api/pages/latency-bench",
      {
        method: "PATCH",
        headers: {
          authorization: "Bearer test-admin-token-secret",
          "content-type": "application/json"
        },
        body: JSON.stringify({ visibility: "public", expectedVersion: 1 })
      },
      customEnv
    );
    expect(patchRes.status).toBe(200);
    const patched = (await patchRes.json()) as { page: { visibility: string; publicUrl: string } };
    expect(patched.page.visibility).toBe("public");
    expect(patched.page.publicUrl).toBe("https://pages.zeron.sh/latency-bench");

    // Public viewer shell now renders cleanly on pages.zeron.sh with ZERO admin references + must-revalidate ETag
    const pubViewer = await callPublic("https://pages.zeron.sh/latency-bench", { method: "GET" }, customEnv);
    expect(pubViewer.status).toBe(200);
    expect(pubViewer.headers.get("cache-control")).toBe("public, max-age=0, must-revalidate");
    const viewerEtag = pubViewer.headers.get("etag");
    expect(viewerEtag).toBeTruthy();
    const viewer304 = await callPublic(
      "https://pages.zeron.sh/latency-bench",
      { method: "GET", headers: { "if-none-match": viewerEtag! } },
      customEnv
    );
    expect(viewer304.status).toBe(304);
    const pubHtml = await pubViewer.text();
    expect(pubHtml).toContain("Latency Benchmark");
    expect(pubHtml).toContain('src="/r/latency-bench"');
    expect(pubHtml).toContain('sandbox="allow-scripts allow-popups allow-popups-to-escape-sandbox"');
    expect(pubHtml).not.toContain("admin.zeron.sh");
    expect(pubHtml).not.toContain("operator@token");
    expect(pubHtml).not.toContain("/auth/login");

    // Public sandboxed raw HTML route serves content with strict CSP + must-revalidate ETag
    const pubRaw = await callPublic("https://pages.zeron.sh/r/latency-bench", { method: "GET" }, customEnv);
    expect(pubRaw.status).toBe(200);
    expect(pubRaw.headers.get("cache-control")).toBe("public, max-age=0, must-revalidate");
    const rawEtag = pubRaw.headers.get("etag");
    expect(rawEtag).toBeTruthy();
    const raw304 = await callPublic(
      "https://pages.zeron.sh/r/latency-bench",
      { method: "GET", headers: { "if-none-match": rawEtag! } },
      customEnv
    );
    expect(raw304.status).toBe(304);
    const pubCsp = pubRaw.headers.get("content-security-policy") ?? "";
    expect(pubCsp).toContain("sandbox allow-scripts allow-popups allow-popups-to-escape-sandbox");
    expect(pubCsp).not.toContain("allow-same-origin");
    expect(pubCsp).toContain("connect-src 'none'");

    // Kit CSS/JS serve on pages.zeron.sh
    const kitCss = await callPublic("https://pages.zeron.sh/kit/v1/zeron-page.css", { method: "GET" }, customEnv);
    expect(kitCss.status).toBe(200);
    expect(kitCss.headers.get("content-type")).toContain("text/css");
    expect(await kitCss.text()).toContain("--accent:");

    // Uploaded assets are PRIVATE by default until referenced by an active public page
    const svgBase64 = btoa('<svg xmlns="http://www.w3.org/2000/svg"><rect width="10" height="10"/></svg>');
    const upload = await mcpCall(customEnv, "upload_page_asset", {
      contentType: "image/svg+xml",
      dataBase64: svgBase64
    });
    const assetId = String(upload.result?.structuredContent?.id ?? "");
    const assetUrl = String(upload.result?.structuredContent?.url ?? "");
    expect(assetUrl).toMatch(/^https:\/\/pages\.zeron\.sh\/a\/as_[a-f0-9]+$/);

    // Unlinked asset returns 404 (no-store) on public host and 401 unauthenticated on admin host
    const unlinkedPublic = await callPublic(assetUrl, { method: "GET" }, customEnv);
    expect(unlinkedPublic.status).toBe(404);
    expect(unlinkedPublic.headers.get("cache-control")).toBe("no-store");
    const unauthAdminAsset = await callAdmin(`https://admin.zeron.sh/api/pages/assets/${assetId}`, undefined, customEnv);
    expect(unauthAdminAsset.status).toBe(401);

    // Embed asset inside a PRIVATE page: public host still 404s, while admin /raw rewrites to signed preview token
    await mcpCall(customEnv, "publish_page", {
      slug: "private-media-doc",
      title: "Private Media Doc",
      html: `<!doctype html><html><body><img src="${assetUrl}"></body></html>`
    });
    expect((await callPublic(assetUrl, { method: "GET" }, customEnv)).status).toBe(404);
    const privMediaRaw = await callAdmin(
      "https://admin.zeron.sh/api/pages/private-media-doc/raw",
      { headers: { authorization: "Bearer test-admin-token-secret" } },
      customEnv
    );
    expect(privMediaRaw.status).toBe(200);
    const privMediaHtml = await privMediaRaw.text();
    const previewMatch = /https:\/\/admin\.zeron\.sh\/api\/pages\/assets\/as_[a-f0-9]+\?token=[^"'\s>]+/.exec(privMediaHtml);
    expect(previewMatch?.[0]).toBeTruthy();
    const previewAssetRes = await callAdmin(previewMatch![0], undefined, customEnv);
    expect(previewAssetRes.status).toBe(200);
    expect(previewAssetRes.headers.get("cache-control")).toBe("private, no-store");
    expect(previewAssetRes.headers.get("content-security-policy")).toBe("default-src 'none'; sandbox");

    // Once referenced by an active PUBLIC page, pages.zeron.sh/a/<id> serves 200 with must-revalidate + ETag
    await mcpCall(customEnv, "publish_page", {
      pageId: "latency-bench",
      title: "Latency Benchmark",
      html: `<!doctype html><html><body><h1>Latency Benchmark</h1><img src="${assetUrl}"></body></html>`
    });
    const assetRes = await callPublic(assetUrl, { method: "GET" }, customEnv);
    expect(assetRes.status).toBe(200);
    expect(assetRes.headers.get("content-type")).toBe("image/svg+xml");
    expect(assetRes.headers.get("content-security-policy")).toBe("default-src 'none'; sandbox");
    expect(assetRes.headers.get("cache-control")).toBe("public, max-age=0, must-revalidate");
    const assetEtag = assetRes.headers.get("etag");
    expect(assetEtag).toBeTruthy();
    const asset304 = await callPublic(
      assetUrl,
      { method: "GET", headers: { "if-none-match": assetEtag! } },
      customEnv
    );
    expect(asset304.status).toBe(304);

    // Flipping back to private immediately cuts off public access for viewer, raw, and asset (even with If-None-Match)
    await mcpCall(customEnv, "update_page", { pageId: "latency-bench", visibility: "private" });
    const revokedViewer = await callPublic(
      "https://pages.zeron.sh/latency-bench",
      { method: "GET", headers: { "if-none-match": viewerEtag! } },
      customEnv
    );
    const revokedRaw = await callPublic(
      "https://pages.zeron.sh/r/latency-bench",
      { method: "GET", headers: { "if-none-match": rawEtag! } },
      customEnv
    );
    const revokedAsset = await callPublic(
      assetUrl,
      { method: "GET", headers: { "if-none-match": assetEtag! } },
      customEnv
    );
    expect(revokedViewer.status).toBe(404);
    expect(revokedRaw.status).toBe(404);
    expect(revokedAsset.status).toBe(404);
    expect(revokedAsset.headers.get("cache-control")).toBe("no-store");
  });

  it("preserves private visibility when publish_page updates content without explicitly passing visibility", async () => {
    const customEnv = makeEnv();
    const created = await mcpCall(customEnv, "publish_page", {
      slug: "race-safe-page",
      title: "Race Safe",
      visibility: "public",
      html: "<!doctype html><html><body><h1>v1</h1></body></html>"
    });
    const pageId = (created.result?.structuredContent as { page: { id: string } }).page.id;

    // Operator unpublishes the page to private
    await mcpCall(customEnv, "update_page", { pageId, visibility: "private" });

    // Content-only publish_page update (omitting visibility) must NOT flip it back to public
    const updated = await mcpCall(customEnv, "publish_page", {
      pageId,
      title: "Race Safe v2",
      html: "<!doctype html><html><body><h1>v2</h1></body></html>"
    });
    const updatedPage = (updated.result?.structuredContent as { page: { visibility: string } }).page;
    expect(updatedPage.visibility).toBe("private");
    expect((await callPublic("https://pages.zeron.sh/race-safe-page", { method: "GET" }, customEnv)).status).toBe(404);
  });

  it("binds public asset access atomically to the live page version across updates, rollbacks, and no-op republishes", async () => {
    const customEnv = makeEnv();
    const svgA = btoa('<svg xmlns="http://www.w3.org/2000/svg"><circle r="4"/></svg>');
    const svgB = btoa('<svg xmlns="http://www.w3.org/2000/svg"><rect width="8" height="8"/></svg>');

    const upA = await mcpCall(customEnv, "upload_page_asset", { contentType: "image/svg+xml", dataBase64: svgA });
    const upB = await mcpCall(customEnv, "upload_page_asset", { contentType: "image/svg+xml", dataBase64: svgB });
    const urlA = String(upA.result?.structuredContent?.url ?? "");
    const urlB = String(upB.result?.structuredContent?.url ?? "");

    // Publish v1 (public) referencing ONLY asset A
    const v1 = await mcpCall(customEnv, "publish_page", {
      slug: "versioned-assets",
      title: "Versioned Assets v1",
      visibility: "public",
      html: `<!doctype html><html><body><img src="${urlA}"></body></html>`
    });
    const pageId = (v1.result?.structuredContent as { page: { id: string } }).page.id;
    expect((await callPublic(urlA, { method: "GET" }, customEnv)).status).toBe(200);
    expect((await callPublic(urlB, { method: "GET" }, customEnv)).status).toBe(404);

    // Publish v2 referencing ONLY asset B -> asset A immediately becomes 404, asset B becomes 200
    await mcpCall(customEnv, "publish_page", {
      pageId,
      title: "Versioned Assets v2",
      html: `<!doctype html><html><body><img src="${urlB}"></body></html>`
    });
    expect((await callPublic(urlA, { method: "GET" }, customEnv)).status).toBe(404);
    expect((await callPublic(urlB, { method: "GET" }, customEnv)).status).toBe(200);

    // No-op republish with v2 HTML does not disturb live version's asset access
    const noop = await mcpCall(customEnv, "publish_page", {
      pageId,
      title: "Versioned Assets v2 (meta tweak)",
      html: `<!doctype html><html><body><img src="${urlB}"></body></html>`
    });
    expect(noop.result?.structuredContent?.unchanged).toBe(true);
    expect((await callPublic(urlA, { method: "GET" }, customEnv)).status).toBe(404);
    expect((await callPublic(urlB, { method: "GET" }, customEnv)).status).toBe(200);

    // Rollback to v1 immediately restores asset A and revokes asset B
    await mcpCall(customEnv, "rollback_page", { pageId, version: 1 });
    expect((await callPublic(urlA, { method: "GET" }, customEnv)).status).toBe(200);
    expect((await callPublic(urlB, { method: "GET" }, customEnv)).status).toBe(404);

    // Simulate legacy pre-migration v2 missing admin_page_version_assets rows -> rollback backfills atomically from R2
    await env.ERRORS_DB.prepare("DELETE FROM admin_page_version_assets WHERE page_id = ?1 AND version = 2")
      .bind(pageId)
      .run();
    await mcpCall(customEnv, "rollback_page", { pageId, version: 2 });
    expect((await callPublic(urlA, { method: "GET" }, customEnv)).status).toBe(404);
    expect((await callPublic(urlB, { method: "GET" }, customEnv)).status).toBe(200);
  });

  it("preserves disjoint metadata fields across concurrent partial PATCH updates", async () => {
    const customEnv = makeEnv();
    const created = await mcpCall(customEnv, "publish_page", {
      slug: "partial-patch-page",
      title: "Initial Title",
      description: "Initial Description",
      visibility: "private",
      html: "<!doctype html><html><body><h1>Hello</h1></body></html>"
    });
    const pageId = (created.result?.structuredContent as { page: { id: string } }).page.id;

    // Interleave a visibility-only PATCH with a description-only PATCH (and title-only PATCH)
    const [visRes, descRes] = await Promise.all([
      callAdmin(
        `https://admin.zeron.sh/api/pages/${pageId}`,
        {
          method: "PATCH",
          headers: { authorization: "Bearer test-admin-token-secret", "content-type": "application/json" },
          body: JSON.stringify({ visibility: "public", expectedVersion: 1 })
        },
        customEnv
      ),
      callAdmin(
        `https://admin.zeron.sh/api/pages/${pageId}`,
        {
          method: "PATCH",
          headers: { authorization: "Bearer test-admin-token-secret", "content-type": "application/json" },
          body: JSON.stringify({ description: "Updated Description" })
        },
        customEnv
      )
    ]);
    expect(visRes.status).toBe(200);
    expect(descRes.status).toBe(200);

    const detail = await mcpCall(customEnv, "get_page", { pageId });
    const page = detail.result?.structuredContent?.page as {
      visibility: string;
      description: string | null;
      title: string;
      slug: string;
    };
    expect(page.visibility).toBe("public");
    expect(page.description).toBe("Updated Description");
    expect(page.title).toBe("Initial Title");
    expect(page.slug).toBe("partial-patch-page");
  });

  it("serves admin SPA HTML with frame-src 'self' for /pages and /pages/:slug", async () => {
    const customEnv = makeEnv();
    const resDir = await callAdmin("https://admin.zeron.sh/pages", { method: "GET" }, customEnv);
    const resSlug = await callAdmin("https://admin.zeron.sh/pages/q4-report", { method: "GET" }, customEnv);
    expect(resDir.status).toBe(200);
    expect(resSlug.status).toBe(200);
    expect(resDir.headers.get("content-security-policy")).toContain("frame-src 'self'");
    expect(resSlug.headers.get("content-security-policy")).toContain("frame-src 'self'");
  });

  it("hardening v3: preserves concurrent slug/description edits during publish and fails closed (503) without DDL when migration 0009 is missing", async () => {
    const customEnv = makeEnv();

    // [f_7] Create a public page, then simulate a concurrent PATCH rename + description edit
    // landing while publish_page is awaiting R2 write (both content-changing and identical-content paths).
    const created = await mcpCall(customEnv, "publish_page", {
      slug: "orig-public-slug",
      title: "Original Title",
      description: "Original Description",
      visibility: "public",
      html: "<!doctype html><html><body><h1>Version 1</h1></body></html>"
    });
    const pageId = (created.result?.structuredContent as { page: { id: string } }).page.id;

    let renameTriggered = false;
    const realPut = customEnv.BLOBS.put.bind(customEnv.BLOBS);
    const racingEnv = {
      ...customEnv,
      BLOBS: {
        ...customEnv.BLOBS,
        get: customEnv.BLOBS.get.bind(customEnv.BLOBS),
        delete: customEnv.BLOBS.delete.bind(customEnv.BLOBS),
        put: async (key: string, value: unknown, options?: unknown) => {
          if (!renameTriggered && key.startsWith("admin-pages/")) {
            renameTriggered = true;
            // Concurrent PATCH renames slug and updates description AFTER publishPage read the initial row
            // and BEFORE publishPage commits its D1 batch!
            const patchRes = await callAdmin(
              `https://admin.zeron.sh/api/pages/${pageId}`,
              {
                method: "PATCH",
                headers: { authorization: "Bearer test-admin-token-secret", "content-type": "application/json" },
                body: JSON.stringify({ slug: "renamed-live-slug", description: "Renamed Live Description" })
              },
              customEnv
            );
            expect(patchRes.status).toBe(200);
          }
          return realPut(key, value as Parameters<typeof realPut>[1], options as Parameters<typeof realPut>[2]);
        }
      } as unknown as R2Bucket
    };

    // Content-changing publish omitting slug and description MUST keep the concurrent rename & description
    const pubV2 = await mcpCall(racingEnv, "publish_page", {
      pageId,
      title: "Version 2 Title",
      html: "<!doctype html><html><body><h1>Version 2 Content</h1></body></html>"
    });
    expect(renameTriggered).toBe(true);
    const pageAfterV2 = pubV2.result?.structuredContent?.page as {
      slug: string;
      description: string | null;
      title: string;
      currentVersion: number;
    };
    expect(pageAfterV2.slug).toBe("renamed-live-slug");
    expect(pageAfterV2.description).toBe("Renamed Live Description");
    expect(pageAfterV2.title).toBe("Version 2 Title");
    expect(pageAfterV2.currentVersion).toBe(2);

    // Public URL resolves under the renamed slug and NOT the stale pre-rename slug
    expect((await callPublic("https://pages.zeron.sh/renamed-live-slug", { method: "GET" }, customEnv)).status).toBe(200);
    expect((await callPublic("https://pages.zeron.sh/orig-public-slug", { method: "GET" }, customEnv)).status).toBe(404);

    // Immutable version 2 row also inherited the live concurrently updated description inside the same D1 batch
    const v2Row = await env.ERRORS_DB.prepare(
      "SELECT description FROM admin_page_versions WHERE page_id = ?1 AND version = 2"
    )
      .bind(pageId)
      .first<{ description: string | null }>();
    expect(v2Row?.description).toBe("Renamed Live Description");

    // Identical-content publish changing ONLY title also preserves slug & description (even if renamed concurrently)
    const noopPub = await mcpCall(customEnv, "publish_page", {
      pageId,
      title: "Version 2 Retitled",
      html: "<!doctype html><html><body><h1>Version 2 Content</h1></body></html>"
    });
    const pageAfterNoop = noopPub.result?.structuredContent?.page as {
      slug: string;
      description: string | null;
      title: string;
    };
    expect(pageAfterNoop.slug).toBe("renamed-live-slug");
    expect(pageAfterNoop.description).toBe("Renamed Live Description");
    expect(pageAfterNoop.title).toBe("Version 2 Retitled");

    // [f_5] & [f_10] Unmigrated D1 (missing migration 0009 schema) MUST return clean HTTP 503
    // WITHOUT executing any runtime CREATE TABLE / ALTER TABLE DDL statements!
    const executedSql: string[] = [];
    const unmigratedDb = {
      prepare: (sql: string) => {
        executedSql.push(sql);
        const stmt = {
          bind: () => stmt,
          first: async () => null,
          run: async () => ({ success: true }),
          all: async () => {
            // Simulate a database at migration 0008 (missing 0009 tables and encrypted_grant column)
            if (sql.includes("sqlite_master")) {
              return { results: [{ name: "admin_oauth_codes" }] };
            }
            if (sql.includes("PRAGMA table_info")) {
              return { results: [{ name: "code_hash" }] };
            }
            return { results: [] };
          }
        };
        return stmt;
      },
      batch: async () => {
        throw new Error("batch should not run when schema is not ready");
      }
    } as unknown as D1Database;

    const unmigratedEnv = { ...customEnv, ERRORS_DB: unmigratedDb };
    const pub503 = await callAdmin(
      "https://admin.zeron.sh/api/pages",
      {
        method: "POST",
        headers: { authorization: "Bearer test-admin-token-secret", "content-type": "application/json" },
        body: JSON.stringify({ title: "Should 503", html: "<h1>503</h1>" })
      },
      unmigratedEnv
    );
    expect(pub503.status).toBe(503);
    const pub503Body = (await pub503.json()) as { error: string; message?: string };
    expect(pub503Body.error).toBe("schema_not_ready");
    expect(pub503Body.message).toContain("0009_admin_hardening.sql");

    const asset503 = await callPublic("https://pages.zeron.sh/a/as_0123456789abcdef", { method: "GET" }, unmigratedEnv);
    expect(asset503.status).toBe(503);
    expect(executedSql.some((s) => /\b(CREATE|ALTER)\s+TABLE\b/i.test(s))).toBe(false);
  });

  it("hardening v4: guards unchanged-content visibility updates by version/hash and retries concurrent page version collisions", async () => {
    const customEnv = makeEnv();
    const htmlA = "<!doctype html><html><body><h1>Private Doc A</h1></body></html>";
    const htmlB = "<!doctype html><html><body><h1>Replacement Private Doc B</h1></body></html>";

    // [f_6] Page v1 starts private with HTML A.
    const created = await mcpCall(customEnv, "publish_page", {
      slug: "vis-race-page",
      title: "Doc A",
      visibility: "private",
      html: htmlA
    });
    const pageId = (created.result?.structuredContent as { page: { id: string } }).page.id;

    // Simulate Admin X publishing unchanged HTML A with visibility: "public" while Admin Y
    // concurrently commits HTML B with visibility: "private" right before X's UPDATE+audit batch runs!
    let injectedY = false;
    const realBatchVis = customEnv.ERRORS_DB!.batch.bind(customEnv.ERRORS_DB!);
    const racingVisDb = new Proxy(customEnv.ERRORS_DB!, {
      get(target, prop, receiver) {
        if (prop === "batch") {
          return async (stmts: D1PreparedStatement[]) => {
            if (!injectedY) {
              injectedY = true;
              // Admin Y publishes replacement HTML B as explicitly private!
              const resY = await mcpCall(customEnv, "publish_page", {
                pageId,
                title: "Doc B (Private)",
                visibility: "private",
                html: htmlB
              });
              expect(resY.result?.isError).toBeFalsy();
            }
            return realBatchVis(stmts);
          };
        }
        return Reflect.get(target, prop, receiver);
      }
    });

    const visRaceRes = await callAdmin(
      "https://admin.zeron.sh/api/pages",
      {
        method: "POST",
        headers: { authorization: "Bearer test-admin-token-secret", "content-type": "application/json" },
        body: JSON.stringify({ pageId, title: "Doc A", visibility: "public", html: htmlA })
      },
      { ...customEnv, ERRORS_DB: racingVisDb }
    );
    expect(injectedY).toBe(true);
    expect(visRaceRes.status).toBe(409);
    const visRaceBody = (await visRaceRes.json()) as { error: string };
    expect(visRaceBody.error).toBe("version_conflict");

    // HTML B MUST remain strictly private (404 on pages.zeron.sh) and current_version = 2!
    expect((await callPublic("https://pages.zeron.sh/vis-race-page", { method: "GET" }, customEnv)).status).toBe(404);
    const afterVisRace = await env.ERRORS_DB.prepare("SELECT current_version, visibility FROM admin_pages WHERE id = ?1")
      .bind(pageId)
      .first<{ current_version: number; visibility: string }>();
    expect(afterVisRace?.current_version).toBe(2);
    expect(afterVisRace?.visibility).toBe("private");

    // [f_7] Concurrent content publish version-key collision retries cleanly with fresh MAX(version) allocation!
    let injectedCollision = false;
    const realBatch = customEnv.ERRORS_DB!.batch.bind(customEnv.ERRORS_DB!);
    const collidingDb = {
      prepare: customEnv.ERRORS_DB!.prepare.bind(customEnv.ERRORS_DB!),
      batch: async (stmts: D1PreparedStatement[]) => {
        if (!injectedCollision) {
          injectedCollision = true;
          // Another publish steals version 3 right after this publish read MAX(version) = 2!
          await mcpCall(customEnv, "publish_page", {
            pageId,
            title: "Concurrent v3 Winner",
            html: "<!doctype html><html><body><h1>Concurrent v3</h1></body></html>"
          });
        }
        return realBatch(stmts);
      }
    } as unknown as D1Database;

    const retryRes = await callAdmin(
      "https://admin.zeron.sh/api/pages",
      {
        method: "POST",
        headers: { authorization: "Bearer test-admin-token-secret", "content-type": "application/json" },
        body: JSON.stringify({
          pageId,
          title: "Retried v4 Publish",
          html: "<!doctype html><html><body><h1>Retried v4</h1></body></html>"
        })
      },
      { ...customEnv, ERRORS_DB: collidingDb }
    );
    expect(injectedCollision).toBe(true);
    expect(retryRes.status).toBe(200);
    const retryBody = (await retryRes.json()) as { version: number; page: { currentVersion: number; title: string } };
    expect(retryBody.version).toBe(4);
    expect(retryBody.page.currentVersion).toBe(4);
    expect(retryBody.page.title).toBe("Retried v4 Publish");

    // [f_7] Promoting a page to public via PATCH /api/pages/:id MUST honor expectedVersion and return
    // 409 version_conflict when a newer version is live so private replacement HTML is never exposed!
    const stalePublicPatch = await callAdmin(
      `https://admin.zeron.sh/api/pages/${pageId}`,
      {
        method: "PATCH",
        headers: { authorization: "Bearer test-admin-token-secret", "content-type": "application/json" },
        body: JSON.stringify({ visibility: "public", expectedVersion: 1 })
      },
      customEnv
    );
    expect(stalePublicPatch.status).toBe(409);
    const stalePublicBody = (await stalePublicPatch.json()) as { error: string };
    expect(stalePublicBody.error).toBe("version_conflict");
    expect((await callPublic("https://pages.zeron.sh/vis-race-page", { method: "GET" }, customEnv)).status).toBe(404);

    // Matching expectedVersion === 4 succeeds and makes v4 public
    const validPublicPatch = await callAdmin(
      `https://admin.zeron.sh/api/pages/${pageId}`,
      {
        method: "PATCH",
        headers: { authorization: "Bearer test-admin-token-secret", "content-type": "application/json" },
        body: JSON.stringify({ visibility: "public", expectedVersion: 4 })
      },
      customEnv
    );
    expect(validPublicPatch.status).toBe(200);
    expect((await callPublic("https://pages.zeron.sh/vis-race-page", { method: "GET" }, customEnv)).status).toBe(200);

    // [f_1] MCP update_page MUST also require expectedVersion when setting visibility='public'
    await callAdmin(
      `https://admin.zeron.sh/api/pages/${pageId}`,
      {
        method: "PATCH",
        headers: { authorization: "Bearer test-admin-token-secret", "content-type": "application/json" },
        body: JSON.stringify({ visibility: "private" })
      },
      customEnv
    );
    const mcpMissingVer = await mcpCall(customEnv, "update_page", {
      pageId,
      visibility: "public"
    });
    expect(mcpMissingVer.result?.isError).toBe(true);

    // [f_6] Staging an asset upload with pageId pointing to an already-PUBLIC page MUST NOT expose
    // the asset publicly until a new version referencing that asset is actually published!
    const pubAgain = await callAdmin(
      `https://admin.zeron.sh/api/pages/${pageId}`,
      {
        method: "PATCH",
        headers: { authorization: "Bearer test-admin-token-secret", "content-type": "application/json" },
        body: JSON.stringify({ visibility: "public", expectedVersion: 4 })
      },
      customEnv
    );
    expect(pubAgain.status).toBe(200);
    const stagedUpload = await mcpCall(customEnv, "upload_page_asset", {
      pageId,
      contentType: "image/svg+xml",
      dataBase64: btoa('<svg xmlns="http://www.w3.org/2000/svg"><text>draft-only</text></svg>')
    });
    const stagedAssetUrl = String(stagedUpload.result?.structuredContent?.url ?? "");
    expect(stagedAssetUrl).toMatch(/^https:\/\/pages\.zeron\.sh\/a\/as_[a-f0-9]+$/);
    // Must stay 404 on public host before being published in a version!
    expect((await callPublic(stagedAssetUrl, { method: "GET" }, customEnv)).status).toBe(404);

    // [f_10] Concurrent PATCH carrying visibility='private' + title edit while another PATCH flips
    // private->public MUST retry from fresh snapshot and audit the real public->private transition!
    await callAdmin(
      `https://admin.zeron.sh/api/pages/${pageId}`,
      {
        method: "PATCH",
        headers: { authorization: "Bearer test-admin-token-secret", "content-type": "application/json" },
        body: JSON.stringify({ visibility: "private" })
      },
      customEnv
    );
    const origAuditVisDb = customEnv.ERRORS_DB!;
    let injectedVisFlip = false;
    const racingAuditVisDb = new Proxy(origAuditVisDb, {
      get(target, prop, receiver) {
        if (prop === "batch") {
          return async (stmts: D1PreparedStatement[]) => {
            if (!injectedVisFlip) {
              injectedVisFlip = true;
              // Interleave a concurrent private -> public flip before this UPDATE+audit batch commits!
              await origAuditVisDb
                .prepare("UPDATE admin_pages SET visibility = 'public' WHERE id = ?")
                .bind(pageId)
                .run();
            }
            return target.batch(stmts);
          };
        }
        return Reflect.get(target, prop, receiver);
      }
    });
    const auditBefore = await origAuditVisDb
      .prepare("SELECT COUNT(*) AS cnt FROM admin_page_audit WHERE page_id = ? AND action = 'set_visibility'")
      .bind(pageId)
      .first<{ cnt: number }>();
    const auditVisRaceRes = await callAdmin(
      `https://admin.zeron.sh/api/pages/${pageId}`,
      {
        method: "PATCH",
        headers: { authorization: "Bearer test-admin-token-secret", "content-type": "application/json" },
        body: JSON.stringify({ title: "Retried Visibility Title", visibility: "private" })
      },
      { ...customEnv, ERRORS_DB: racingAuditVisDb }
    );
    expect(injectedVisFlip).toBe(true);
    expect(auditVisRaceRes.status).toBe(200);
    const auditAfter = await origAuditVisDb
      .prepare("SELECT action, detail_json FROM admin_page_audit WHERE page_id = ? AND action = 'set_visibility' ORDER BY created_at DESC, id DESC LIMIT 1")
      .bind(pageId)
      .first<{ action: string; detail_json: string }>();
    const auditCountAfter = await origAuditVisDb
      .prepare("SELECT COUNT(*) AS cnt FROM admin_page_audit WHERE page_id = ? AND action = 'set_visibility'")
      .bind(pageId)
      .first<{ cnt: number }>();
    expect(auditCountAfter?.cnt).toBe((auditBefore?.cnt ?? 0) + 1);
    expect(JSON.parse(auditAfter?.detail_json ?? "{}")).toEqual({ from: "public", to: "private" });

    // [f_2] /api/pages/:id/raw?v=N&_n=<nonce> emits the version+nonce ready bridge ONLY on HTTP 200,
    // and NEVER on HTTP 404 error documents (so broken previews cannot enable Make Public)!
    const nonce = "a1b2c3d4e5f60718293a4b5c";
    const okPreviewRes = await callAdmin(
      `https://admin.zeron.sh/api/pages/${pageId}/raw?v=4&_n=${nonce}`,
      { headers: { authorization: "Bearer test-admin-token-secret" } },
      customEnv
    );
    expect(okPreviewRes.status).toBe(200);
    const okPreviewHtml = await okPreviewRes.text();
    expect(okPreviewHtml).toContain('"type":"zeron-page-ready"');
    expect(okPreviewHtml).toContain(`"pageId":"${pageId}"`);
    expect(okPreviewHtml).toContain('"version":4');
    expect(okPreviewHtml).toContain(`"nonce":"${nonce}"`);

    const missingVerPreview = await callAdmin(
      `https://admin.zeron.sh/api/pages/${pageId}/raw?v=999&_n=${nonce}`,
      { headers: { authorization: "Bearer test-admin-token-secret" } },
      customEnv
    );
    expect(missingVerPreview.status).toBe(404);
    expect(await missingVerPreview.text()).not.toContain("zeron-page-ready");

    // [f_8] Rollback MUST reject with 409 visibility_conflict when the page was made public after rollback began!
    let injectedRollbackShare = false;
    const racingRollbackVisDb = new Proxy(origAuditVisDb, {
      get(target, prop, receiver) {
        if (prop === "batch") {
          return async (stmts: D1PreparedStatement[]) => {
            if (!injectedRollbackShare) {
              injectedRollbackShare = true;
              await origAuditVisDb
                .prepare("UPDATE admin_pages SET visibility = 'public' WHERE id = ?")
                .bind(pageId)
                .run();
            }
            return target.batch(stmts);
          };
        }
        return Reflect.get(target, prop, receiver);
      }
    });
    const rollbackConflictRes = await callAdmin(
      `https://admin.zeron.sh/api/pages/${pageId}/rollback`,
      {
        method: "POST",
        headers: { authorization: "Bearer test-admin-token-secret", "content-type": "application/json" },
        body: JSON.stringify({ version: 1, expectedVisibility: "private", expectedCurrentVersion: 4 })
      },
      { ...customEnv, ERRORS_DB: racingRollbackVisDb }
    );
    expect(injectedRollbackShare).toBe(true);
    expect(rollbackConflictRes.status).toBe(409);
    expect(((await rollbackConflictRes.json()) as { error: string }).error).toBe("visibility_conflict");
    const pageAfterBlockedRollback = await origAuditVisDb
      .prepare("SELECT current_version, visibility FROM admin_pages WHERE id = ?")
      .bind(pageId)
      .first<{ current_version: number; visibility: string }>();
    expect(pageAfterBlockedRollback?.current_version).toBe(4);
    expect(pageAfterBlockedRollback?.visibility).toBe("public");

    // [f_7] Concurrent rollback (without expectedCurrentVersion) retries against the live version and
    // audits the exact intermediate version it actually replaced (v2 -> v1, NOT stale v4 -> v1)!
    let injectedConcurrentRollback = false;
    const racingConcurrentRollbackDb = new Proxy(origAuditVisDb, {
      get(target, prop, receiver) {
        if (prop === "batch") {
          return async (stmts: D1PreparedStatement[]) => {
            if (!injectedConcurrentRollback) {
              injectedConcurrentRollback = true;
              await origAuditVisDb
                .prepare("UPDATE admin_pages SET current_version = 2 WHERE id = ?")
                .bind(pageId)
                .run();
            }
            return target.batch(stmts);
          };
        }
        return Reflect.get(target, prop, receiver);
      }
    });
    const concurrentRollbackRes = await callAdmin(
      `https://admin.zeron.sh/api/pages/${pageId}/rollback`,
      {
        method: "POST",
        headers: { authorization: "Bearer test-admin-token-secret", "content-type": "application/json" },
        body: JSON.stringify({ version: 1, expectedVisibility: "public" })
      },
      { ...customEnv, ERRORS_DB: racingConcurrentRollbackDb }
    );
    expect(injectedConcurrentRollback).toBe(true);
    expect(concurrentRollbackRes.status).toBe(200);
    const rollbackAudit = await origAuditVisDb
      .prepare("SELECT detail_json FROM admin_page_audit WHERE page_id = ? AND action = 'rollback' ORDER BY created_at DESC, id DESC LIMIT 1")
      .bind(pageId)
      .first<{ detail_json: string }>();
    expect(JSON.parse(rollbackAudit?.detail_json ?? "{}")).toEqual({ fromVersion: 2, toVersion: 1 });

    // [f_7] Rollback MUST verify the historical HTML object exists in R2 BEFORE switching current_version,
    // even when admin_page_version_assets already has rows for that version!
    const v2Row = await origAuditVisDb
      .prepare("SELECT content_hash FROM admin_page_versions WHERE page_id = ? AND version = 2")
      .bind(pageId)
      .first<{ content_hash: string }>();
    expect(v2Row?.content_hash).toBeTruthy();
    await origAuditVisDb
      .prepare("INSERT OR IGNORE INTO admin_page_version_assets (page_id, version, asset_id, created_at) VALUES (?, 2, 'as_dummy_existing', ?)")
      .bind(pageId, Date.now())
      .run();
    await customEnv.BLOBS!.delete(`admin-pages/blobs/${v2Row!.content_hash}.html`);
    const missingBlobRollback = await callAdmin(
      `https://admin.zeron.sh/api/pages/${pageId}/rollback`,
      {
        method: "POST",
        headers: { authorization: "Bearer test-admin-token-secret", "content-type": "application/json" },
        body: JSON.stringify({ version: 2, expectedVisibility: "public", expectedCurrentVersion: 1 })
      },
      customEnv
    );
    expect(missingBlobRollback.status).toBe(404);
    expect(((await missingBlobRollback.json()) as { error: string }).error).toBe("content_missing");
    const pageStillAtV1 = await origAuditVisDb
      .prepare("SELECT current_version FROM admin_pages WHERE id = ?")
      .bind(pageId)
      .first<{ current_version: number }>();
    expect(pageStillAtV1?.current_version).toBe(1);

    // [f_9] Identical-content publish with visibility change MUST commit the guarded UPDATE and
    // conditional set_visibility audit in ONE atomic D1 batch (0 false audits on conflict; atomic commit on success).
    const atomicHtml = "<!doctype html><html><body><h1>Atomic Visibility</h1></body></html>";
    const createAtomic = await callAdmin(
      "https://admin.zeron.sh/api/pages",
      {
        method: "POST",
        headers: { authorization: "Bearer test-admin-token-secret", "content-type": "application/json" },
        body: JSON.stringify({ title: "Atomic Page", slug: "atomic-vis-page", html: atomicHtml, visibility: "private" })
      },
      customEnv
    );
    expect(createAtomic.status).toBe(201);
    const { page: atomicPage } = (await createAtomic.json()) as { page: { id: string } };
    const visAuditsBefore = await origAuditVisDb
      .prepare("SELECT COUNT(*) AS cnt FROM admin_page_audit WHERE page_id = ? AND action = 'set_visibility'")
      .bind(atomicPage.id)
      .first<{ cnt: number }>();
    expect(visAuditsBefore?.cnt).toBe(0);

    // 1) Conflict on identical-content publish (concurrent version bump) -> 409 AND 0 false audit rows!
    let conflictInjected = false;
    const conflictBatchDb = new Proxy(origAuditVisDb, {
      get(target, prop, receiver) {
        if (prop === "batch") {
          return async (stmts: D1PreparedStatement[]) => {
            if (!conflictInjected) {
              conflictInjected = true;
              await origAuditVisDb
                .prepare("UPDATE admin_pages SET current_version = 9 WHERE id = ?")
                .bind(atomicPage.id)
                .run();
            }
            return target.batch(stmts);
          };
        }
        return Reflect.get(target, prop, receiver);
      }
    });
    const conflictPublish = await callAdmin(
      "https://admin.zeron.sh/api/pages",
      {
        method: "POST",
        headers: { authorization: "Bearer test-admin-token-secret", "content-type": "application/json" },
        body: JSON.stringify({ pageId: atomicPage.id, title: "Atomic Page", html: atomicHtml, visibility: "public" })
      },
      { ...customEnv, ERRORS_DB: conflictBatchDb }
    );
    expect(conflictInjected).toBe(true);
    expect(conflictPublish.status).toBe(409);
    const visAuditsAfterConflict = await origAuditVisDb
      .prepare("SELECT COUNT(*) AS cnt FROM admin_page_audit WHERE page_id = ? AND action = 'set_visibility'")
      .bind(atomicPage.id)
      .first<{ cnt: number }>();
    expect(visAuditsAfterConflict?.cnt).toBe(0);

    // 2) Matching version succeeds in ONE batch committing BOTH visibility='public' AND the audit entry!
    await origAuditVisDb
      .prepare("UPDATE admin_pages SET current_version = 1 WHERE id = ?")
      .bind(atomicPage.id)
      .run();
    let batchCount = 0;
    let separateAuditRunCount = 0;
    const countedDb = new Proxy(origAuditVisDb, {
      get(target, prop, receiver) {
        if (prop === "batch") {
          return async (stmts: D1PreparedStatement[]) => {
            batchCount += 1;
            return target.batch(stmts);
          };
        }
        if (prop === "prepare") {
          return (query: string) => {
            const stmt = target.prepare(query);
            if (query.includes("INSERT INTO admin_page_audit")) {
              return new Proxy(stmt, {
                get(sTarget, sProp, sReceiver) {
                  if (sProp === "bind") {
                    return (...args: unknown[]) => {
                      const bound = sTarget.bind(...args);
                      return new Proxy(bound, {
                        get(bTarget, bProp, bReceiver) {
                          if (bProp === "run") {
                            return () => {
                              separateAuditRunCount += 1;
                              return bTarget.run();
                            };
                          }
                          return Reflect.get(bTarget, bProp, bReceiver);
                        }
                      });
                    };
                  }
                  return Reflect.get(sTarget, sProp, sReceiver);
                }
              });
            }
            return stmt;
          };
        }
        return Reflect.get(target, prop, receiver);
      }
    });
    const atomicPublish = await callAdmin(
      "https://admin.zeron.sh/api/pages",
      {
        method: "POST",
        headers: { authorization: "Bearer test-admin-token-secret", "content-type": "application/json" },
        body: JSON.stringify({ pageId: atomicPage.id, title: "Atomic Page", html: atomicHtml, visibility: "public" })
      },
      { ...customEnv, ERRORS_DB: countedDb }
    );
    expect(atomicPublish.status).toBe(200);
    expect(batchCount).toBe(1);
    expect(separateAuditRunCount).toBe(0);
    const visAuditsAfterCommit = await origAuditVisDb
      .prepare("SELECT detail_json FROM admin_page_audit WHERE page_id = ? AND action = 'set_visibility'")
      .bind(atomicPage.id)
      .all<{ detail_json: string }>();
    expect(visAuditsAfterCommit.results).toHaveLength(1);
    expect(JSON.parse(visAuditsAfterCommit.results[0]!.detail_json)).toEqual({ from: "private", to: "public" });

    // [f_2] Publishing changed HTML with an explicit description when a concurrent delete wins before
    // the batch MUST return 404 AND commit ZERO version/asset rows to D1!
    const delRaceAssetUpload = await mcpCall(customEnv, "upload_page_asset", {
      pageId: atomicPage.id,
      contentType: "image/svg+xml",
      dataBase64: btoa('<svg xmlns="http://www.w3.org/2000/svg"><text>del-race</text></svg>')
    });
    const delRaceAssetUrl = String(delRaceAssetUpload.result?.structuredContent?.url ?? "");
    const delRaceHtml = `<!doctype html><html><body><img src="${delRaceAssetUrl}"/></body></html>`;
    let injectedDelete = false;
    const deleteRaceDb = new Proxy(origAuditVisDb, {
      get(target, prop, receiver) {
        if (prop === "batch") {
          return async (stmts: D1PreparedStatement[]) => {
            if (!injectedDelete) {
              injectedDelete = true;
              await origAuditVisDb
                .prepare("UPDATE admin_pages SET deleted_at = ? WHERE id = ?")
                .bind(Date.now(), atomicPage.id)
                .run();
            }
            return target.batch(stmts);
          };
        }
        return Reflect.get(target, prop, receiver);
      }
    });
    const versionsBeforeDelRace = await origAuditVisDb
      .prepare("SELECT COUNT(*) AS cnt FROM admin_page_versions WHERE page_id = ?")
      .bind(atomicPage.id)
      .first<{ cnt: number }>();
    const assetsBeforeDelRace = await origAuditVisDb
      .prepare("SELECT COUNT(*) AS cnt FROM admin_page_version_assets WHERE page_id = ?")
      .bind(atomicPage.id)
      .first<{ cnt: number }>();
    const delRaceRes = await callAdmin(
      "https://admin.zeron.sh/api/pages",
      {
        method: "POST",
        headers: { authorization: "Bearer test-admin-token-secret", "content-type": "application/json" },
        body: JSON.stringify({
          pageId: atomicPage.id,
          title: "Atomic Page v2",
          description: "Explicit description during delete race",
          html: delRaceHtml
        })
      },
      { ...customEnv, ERRORS_DB: deleteRaceDb }
    );
    expect(injectedDelete).toBe(true);
    expect(delRaceRes.status).toBe(404);
    const versionsAfterDelRace = await origAuditVisDb
      .prepare("SELECT COUNT(*) AS cnt FROM admin_page_versions WHERE page_id = ?")
      .bind(atomicPage.id)
      .first<{ cnt: number }>();
    const assetsAfterDelRace = await origAuditVisDb
      .prepare("SELECT COUNT(*) AS cnt FROM admin_page_version_assets WHERE page_id = ?")
      .bind(atomicPage.id)
      .first<{ cnt: number }>();
    expect(versionsAfterDelRace?.cnt).toBe(versionsBeforeDelRace?.cnt);
    expect(assetsAfterDelRace?.cnt).toBe(assetsBeforeDelRace?.cnt);

    // [f_7] PATCH supplying observed title + new description while another admin concurrently changes
    // title MUST CAS-detect the stale title, retry against the live row, and audit BOTH title & description!
    const metaCasCreate = await callAdmin(
      "https://admin.zeron.sh/api/pages",
      {
        method: "POST",
        headers: { authorization: "Bearer test-admin-token-secret", "content-type": "application/json" },
        body: JSON.stringify({
          title: "Original Title",
          description: "Original Desc",
          slug: "meta-cas-audit-page",
          html: "<!doctype html><html><body><h1>Meta CAS</h1></body></html>",
          visibility: "private"
        })
      },
      customEnv
    );
    expect(metaCasCreate.status).toBe(201);
    const { page: metaCasPage } = (await metaCasCreate.json()) as { page: { id: string } };
    let injectedTitleEdit = false;
    const racingMetaDb = new Proxy(origAuditVisDb, {
      get(target, prop, receiver) {
        if (prop === "batch") {
          return async (stmts: D1PreparedStatement[]) => {
            if (!injectedTitleEdit) {
              injectedTitleEdit = true;
              await origAuditVisDb
                .prepare("UPDATE admin_pages SET title = 'Concurrent New Title' WHERE id = ?")
                .bind(metaCasPage.id)
                .run();
            }
            return target.batch(stmts);
          };
        }
        return Reflect.get(target, prop, receiver);
      }
    });
    const metaCasPatch = await callAdmin(
      `https://admin.zeron.sh/api/pages/${metaCasPage.id}`,
      {
        method: "PATCH",
        headers: { authorization: "Bearer test-admin-token-secret", "content-type": "application/json" },
        body: JSON.stringify({ title: "Original Title", description: "Updated Desc" })
      },
      { ...customEnv, ERRORS_DB: racingMetaDb }
    );
    expect(injectedTitleEdit).toBe(true);
    expect(metaCasPatch.status).toBe(200);
    const metaAudit = await origAuditVisDb
      .prepare("SELECT detail_json FROM admin_page_audit WHERE page_id = ? AND action = 'update_meta' ORDER BY created_at DESC, id DESC LIMIT 1")
      .bind(metaCasPage.id)
      .first<{ detail_json: string }>();
    expect(JSON.parse(metaAudit?.detail_json ?? "{}")).toEqual({
      title: "Original Title",
      description: "Updated Desc"
    });

    // [f_1] Unversioned PATCH changing visibility to private when a concurrent publish bumped v1 -> v2
    // MUST record live current_version = 2 (NOT stale v1) in admin_page_audit!
    const v1Public = await callAdmin(
      "https://admin.zeron.sh/api/pages",
      {
        method: "POST",
        headers: { authorization: "Bearer test-admin-token-secret", "content-type": "application/json" },
        body: JSON.stringify({
          title: "Live Ver Page",
          slug: "live-ver-audit-page",
          html: "<!doctype html><html><body><h1>v1</h1></body></html>",
          visibility: "public"
        })
      },
      customEnv
    );
    expect(v1Public.status).toBe(201);
    const { page: liveVerPage } = (await v1Public.json()) as { page: { id: string } };
    let bumpedToV2 = false;
    const liveVerRaceDb = new Proxy(origAuditVisDb, {
      get(target, prop, receiver) {
        if (prop === "batch") {
          return async (stmts: D1PreparedStatement[]) => {
            if (!bumpedToV2) {
              bumpedToV2 = true;
              await mcpCall(customEnv, "publish_page", {
                pageId: liveVerPage.id,
                title: "Live Ver Page",
                html: "<!doctype html><html><body><h1>v2</h1></body></html>"
              });
            }
            return target.batch(stmts);
          };
        }
        return Reflect.get(target, prop, receiver);
      }
    });
    const unpubLiveRes = await callAdmin(
      `https://admin.zeron.sh/api/pages/${liveVerPage.id}`,
      {
        method: "PATCH",
        headers: { authorization: "Bearer test-admin-token-secret", "content-type": "application/json" },
        body: JSON.stringify({ visibility: "private" })
      },
      { ...customEnv, ERRORS_DB: liveVerRaceDb }
    );
    expect(bumpedToV2).toBe(true);
    expect(unpubLiveRes.status).toBe(200);
    const liveVerAudit = await origAuditVisDb
      .prepare("SELECT version, detail_json FROM admin_page_audit WHERE page_id = ? AND action = 'set_visibility' ORDER BY created_at DESC, id DESC LIMIT 1")
      .bind(liveVerPage.id)
      .first<{ version: number; detail_json: string }>();
    expect(liveVerAudit?.version).toBe(2);
    expect(JSON.parse(liveVerAudit?.detail_json ?? "{}")).toEqual({ from: "public", to: "private" });

    // [f_2] Concurrent PATCH slug rename hitting admin_pages.slug UNIQUE constraint MUST return 409 slug_taken!
    const slugRaceB = await callAdmin(
      "https://admin.zeron.sh/api/pages",
      {
        method: "POST",
        headers: { authorization: "Bearer test-admin-token-secret", "content-type": "application/json" },
        body: JSON.stringify({
          title: "Slug Race B",
          slug: "slug-race-b-orig",
          html: "<!doctype html><html><body><h1>B</h1></body></html>",
          visibility: "private"
        })
      },
      customEnv
    );
    expect(slugRaceB.status).toBe(201);
    const { page: slugRacePageB } = (await slugRaceB.json()) as { page: { id: string } };
    let slugClaimedConcurrently = false;
    const slugRaceDb = new Proxy(origAuditVisDb, {
      get(target, prop, receiver) {
        if (prop === "batch") {
          return async (stmts: D1PreparedStatement[]) => {
            if (!slugClaimedConcurrently) {
              slugClaimedConcurrently = true;
              await origAuditVisDb
                .prepare("UPDATE admin_pages SET slug = 'contested-slug-r15' WHERE id = ?")
                .bind(liveVerPage.id)
                .run();
            }
            return target.batch(stmts);
          };
        }
        return Reflect.get(target, prop, receiver);
      }
    });
    const slugConflictPatch = await callAdmin(
      `https://admin.zeron.sh/api/pages/${slugRacePageB.id}`,
      {
        method: "PATCH",
        headers: { authorization: "Bearer test-admin-token-secret", "content-type": "application/json" },
        body: JSON.stringify({ slug: "contested-slug-r15" })
      },
      { ...customEnv, ERRORS_DB: slugRaceDb }
    );
    expect(slugClaimedConcurrently).toBe(true);
    expect(slugConflictPatch.status).toBe(409);
    expect(((await slugConflictPatch.json()) as { error: string }).error).toBe("slug_taken");

    // [f_3] True no-op publish MUST NOT report a concurrent replacement version as unchanged: true!
    const noopHtml1 = "<!doctype html><html><body><h1>Noop V1</h1></body></html>";
    const noopHtml2 = "<!doctype html><html><body><h1>Replaced V2</h1></body></html>";
    const noopCreate = await callAdmin(
      "https://admin.zeron.sh/api/pages",
      {
        method: "POST",
        headers: { authorization: "Bearer test-admin-token-secret", "content-type": "application/json" },
        body: JSON.stringify({ title: "Noop Page", slug: "noop-race-page", html: noopHtml1, visibility: "private" })
      },
      customEnv
    );
    expect(noopCreate.status).toBe(201);
    const { page: noopPage } = (await noopCreate.json()) as { page: { id: string } };
    let noopReads = 0;
    const noopRaceDb = new Proxy(origAuditVisDb, {
      get(target, prop, receiver) {
        if (prop === "prepare") {
          return (query: string) => {
            const stmt = target.prepare(query);
            if (query.includes("FROM admin_pages WHERE deleted_at IS NULL AND (id = ?1 OR slug = ?1)")) {
              return new Proxy(stmt, {
                get(sTarget, sProp, sReceiver) {
                  if (sProp === "bind") {
                    return (...args: unknown[]) => {
                      const bound = sTarget.bind(...args);
                      return new Proxy(bound, {
                        get(bTarget, bProp, bReceiver) {
                          if (bProp === "first") {
                            return async () => {
                              noopReads += 1;
                              if (noopReads === 2) {
                                // Before the no-op final read, another publish commits V2!
                                await mcpCall(customEnv, "publish_page", {
                                  pageId: noopPage.id,
                                  title: "Noop Page",
                                  html: noopHtml2
                                });
                              }
                              return bTarget.first();
                            };
                          }
                          return Reflect.get(bTarget, bProp, bReceiver);
                        }
                      });
                    };
                  }
                  return Reflect.get(sTarget, sProp, sReceiver);
                }
              });
            }
            return stmt;
          };
        }
        return Reflect.get(target, prop, receiver);
      }
    });
    const noopRaceRes = await callAdmin(
      "https://admin.zeron.sh/api/pages",
      {
        method: "POST",
        headers: { authorization: "Bearer test-admin-token-secret", "content-type": "application/json" },
        body: JSON.stringify({ pageId: noopPage.id, title: "Noop Page", html: noopHtml1 })
      },
      { ...customEnv, ERRORS_DB: noopRaceDb }
    );
    expect(noopRaceRes.status).toBe(409);
    expect(((await noopRaceRes.json()) as { error: string }).error).toBe("version_conflict");

    // [f_4] New-content publish with explicit visibility='public' when another admin unpublishes the
    // page before the batch commits MUST retry against the live private visibility and audit the transition!
    const visPubCreate = await callAdmin(
      "https://admin.zeron.sh/api/pages",
      {
        method: "POST",
        headers: { authorization: "Bearer test-admin-token-secret", "content-type": "application/json" },
        body: JSON.stringify({
          title: "Vis Pub Audit",
          slug: "vis-pub-audit-page",
          html: "<!doctype html><html><body><h1>Public v1</h1></body></html>",
          visibility: "public"
        })
      },
      customEnv
    );
    expect(visPubCreate.status).toBe(201);
    const { page: visPubPage } = (await visPubCreate.json()) as { page: { id: string } };
    let unpublishedMidPublish = false;
    const visPubRaceDb = new Proxy(origAuditVisDb, {
      get(target, prop, receiver) {
        if (prop === "batch") {
          return async (stmts: D1PreparedStatement[]) => {
            if (!unpublishedMidPublish) {
              unpublishedMidPublish = true;
              await origAuditVisDb
                .prepare("UPDATE admin_pages SET visibility = 'private' WHERE id = ?")
                .bind(visPubPage.id)
                .run();
            }
            return target.batch(stmts);
          };
        }
        return Reflect.get(target, prop, receiver);
      }
    });
    const visPubRes = await callAdmin(
      "https://admin.zeron.sh/api/pages",
      {
        method: "POST",
        headers: { authorization: "Bearer test-admin-token-secret", "content-type": "application/json" },
        body: JSON.stringify({
          pageId: visPubPage.id,
          title: "Vis Pub Audit",
          visibility: "public",
          html: "<!doctype html><html><body><h1>Public v2</h1></body></html>"
        })
      },
      { ...customEnv, ERRORS_DB: visPubRaceDb }
    );
    expect(unpublishedMidPublish).toBe(true);
    expect(visPubRes.status).toBe(200);
    const visPubAudit = await origAuditVisDb
      .prepare("SELECT version, detail_json FROM admin_page_audit WHERE page_id = ? AND action = 'publish' ORDER BY version DESC LIMIT 1")
      .bind(visPubPage.id)
      .first<{ version: number; detail_json: string }>();
    expect(visPubAudit?.version).toBe(2);
    expect(JSON.parse(visPubAudit?.detail_json ?? "{}")).toMatchObject({
      visibility: "public",
      fromVisibility: "private"
    });

    // [f_1] Losing private publish MUST NOT attach its secret assets to a concurrent winning public v2!
    const leakBase = await callAdmin(
      "https://admin.zeron.sh/api/pages",
      {
        method: "POST",
        headers: { authorization: "Bearer test-admin-token-secret", "content-type": "application/json" },
        body: JSON.stringify({
          title: "Asset Leak Guard",
          slug: "asset-leak-guard-r16",
          html: "<!doctype html><html><body><h1>Private v1</h1></body></html>",
          visibility: "private"
        })
      },
      customEnv
    );
    expect(leakBase.status).toBe(201);
    const { page: leakPage } = (await leakBase.json()) as { page: { id: string } };
    const secretUpload = await mcpCall(customEnv, "upload_page_asset", {
      pageId: leakPage.id,
      contentType: "image/svg+xml",
      dataBase64: btoa('<svg xmlns="http://www.w3.org/2000/svg"><text>TOP_SECRET_PRIVATE_ONLY</text></svg>')
    });
    const secretAssetUrl = String(secretUpload.result?.structuredContent?.url ?? "");
    const secretAssetId = secretAssetUrl.split("/").pop()!;
    let winningPublicCommitted = false;
    const losingAssetRaceDb = new Proxy(origAuditVisDb, {
      get(target, prop, receiver) {
        if (prop === "batch") {
          return async (stmts: D1PreparedStatement[]) => {
            if (!winningPublicCommitted) {
              winningPublicCommitted = true;
              // Winning public publish commits v2 BEFORE the losing private publish's batch runs!
              await mcpCall(customEnv, "publish_page", {
                pageId: leakPage.id,
                title: "Public v2 Winner",
                visibility: "public",
                html: "<!doctype html><html><body><h1>Public v2 (NO secret asset)</h1></body></html>"
              });
            }
            return target.batch(stmts);
          };
        }
        return Reflect.get(target, prop, receiver);
      }
    });
    const losingPrivPublish = await callAdmin(
      "https://admin.zeron.sh/api/pages",
      {
        method: "POST",
        headers: { authorization: "Bearer test-admin-token-secret", "content-type": "application/json" },
        body: JSON.stringify({
          pageId: leakPage.id,
          title: "Private Draft v2",
          visibility: "private",
          html: `<!doctype html><html><body><img src="${secretAssetUrl}"/></body></html>`
        })
      },
      { ...customEnv, ERRORS_DB: losingAssetRaceDb }
    );
    expect(winningPublicCommitted).toBe(true);
    // Even if retry commits v3 as private, v2 MUST NEVER have secretAssetId linked!
    const v2SecretLink = await origAuditVisDb
      .prepare("SELECT asset_id FROM admin_page_version_assets WHERE page_id = ? AND version = 2 AND asset_id = ?")
      .bind(leakPage.id, secretAssetId)
      .first<{ asset_id: string }>();
    expect(v2SecretLink).toBeNull();
    // Roll back to public v2 (or if still at v2) and verify secretAssetUrl stays strictly 404 on pages.zeron.sh!
    expect(losingPrivPublish.status).toBe(200);
    await origAuditVisDb
      .prepare("UPDATE admin_pages SET current_version = 2, visibility = 'public' WHERE id = ?")
      .bind(leakPage.id)
      .run();
    expect((await callPublic(secretAssetUrl, { method: "GET" }, customEnv)).status).toBe(404);

    // [f_2] Unchanged-content metadata update MUST return the exact updated v1 snapshot via RETURNING *
    // (NOT a subsequent v2's summary paired with version: 1 and unchanged: true)!
    const retHtml = "<!doctype html><html><body><h1>Consistent v1</h1></body></html>";
    const retCreate = await callAdmin(
      "https://admin.zeron.sh/api/pages",
      {
        method: "POST",
        headers: { authorization: "Bearer test-admin-token-secret", "content-type": "application/json" },
        body: JSON.stringify({ title: "Old Title", slug: "consistent-ret-r16", html: retHtml, visibility: "private" })
      },
      customEnv
    );
    expect(retCreate.status).toBe(201);
    const { page: retPage } = (await retCreate.json()) as { page: { id: string } };
    let publishedV2AfterBatch = false;
    const afterBatchV2Db = new Proxy(origAuditVisDb, {
      get(target, prop, receiver) {
        if (prop === "batch") {
          return async (stmts: D1PreparedStatement[]) => {
            const res = await target.batch(stmts);
            if (!publishedV2AfterBatch) {
              publishedV2AfterBatch = true;
              await mcpCall(customEnv, "publish_page", {
                pageId: retPage.id,
                title: "Later V2",
                html: "<!doctype html><html><body><h1>Different v2</h1></body></html>"
              });
            }
            return res;
          };
        }
        return Reflect.get(target, prop, receiver);
      }
    });
    const consistentRes = await callAdmin(
      "https://admin.zeron.sh/api/pages",
      {
        method: "POST",
        headers: { authorization: "Bearer test-admin-token-secret", "content-type": "application/json" },
        body: JSON.stringify({ pageId: retPage.id, title: "Updated V1 Title", html: retHtml })
      },
      { ...customEnv, ERRORS_DB: afterBatchV2Db }
    );
    expect(publishedV2AfterBatch).toBe(true);
    expect(consistentRes.status).toBe(200);
    const consistentBody = (await consistentRes.json()) as {
      unchanged: boolean;
      version: number;
      page: { currentVersion: number; title: string };
    };
    expect(consistentBody.unchanged).toBe(true);
    expect(consistentBody.version).toBe(1);
    expect(consistentBody.page.currentVersion).toBe(1);
    expect(consistentBody.page.title).toBe("Updated V1 Title");

    // [f_3] Content-changing publish observing a private page and omitting visibility MUST return
    // 409 visibility_conflict if another admin promotes v1 to public before commit!
    const implicitBase = await callAdmin(
      "https://admin.zeron.sh/api/pages",
      {
        method: "POST",
        headers: { authorization: "Bearer test-admin-token-secret", "content-type": "application/json" },
        body: JSON.stringify({
          title: "Implicit Private",
          slug: "implicit-priv-r16",
          html: "<!doctype html><html><body><h1>Approved v1</h1></body></html>",
          visibility: "private"
        })
      },
      customEnv
    );
    expect(implicitBase.status).toBe(201);
    const { page: implicitPage } = (await implicitBase.json()) as { page: { id: string } };
    let promotedDuringPublish = false;
    const implicitPromoDb = new Proxy(origAuditVisDb, {
      get(target, prop, receiver) {
        if (prop === "batch") {
          return async (stmts: D1PreparedStatement[]) => {
            if (!promotedDuringPublish) {
              promotedDuringPublish = true;
              await origAuditVisDb
                .prepare("UPDATE admin_pages SET visibility = 'public' WHERE id = ?")
                .bind(implicitPage.id)
                .run();
            }
            return target.batch(stmts);
          };
        }
        return Reflect.get(target, prop, receiver);
      }
    });
    const implicitRes = await callAdmin(
      "https://admin.zeron.sh/api/pages",
      {
        method: "POST",
        headers: { authorization: "Bearer test-admin-token-secret", "content-type": "application/json" },
        body: JSON.stringify({
          pageId: implicitPage.id,
          title: "Unapproved Draft v2",
          html: "<!doctype html><html><body><h1>Unapproved Draft v2</h1></body></html>"
        })
      },
      { ...customEnv, ERRORS_DB: implicitPromoDb }
    );
    expect(promotedDuringPublish).toBe(true);
    expect(implicitRes.status).toBe(409);
    expect(((await implicitRes.json()) as { error: string }).error).toBe("visibility_conflict");
    const liveAfterImplicitReject = await origAuditVisDb
      .prepare("SELECT current_version, visibility FROM admin_pages WHERE id = ?")
      .bind(implicitPage.id)
      .first<{ current_version: number; visibility: string }>();
    expect(liveAfterImplicitReject?.current_version).toBe(1);
    expect(liveAfterImplicitReject?.visibility).toBe("public");

    // [f_1] Content-changing publish MUST return the exact committed v2 snapshot via RETURNING *
    // even if a concurrent publish commits v3 (or deletes the page) immediately after v2's batch!
    const snapBase = await callAdmin(
      "https://admin.zeron.sh/api/pages",
      {
        method: "POST",
        headers: { authorization: "Bearer test-admin-token-secret", "content-type": "application/json" },
        body: JSON.stringify({
          title: "Snapshot Base V1",
          slug: "snapshot-r17-v1",
          html: "<!doctype html><html><body><h1>V1</h1></body></html>",
          visibility: "private"
        })
      },
      customEnv
    );
    expect(snapBase.status).toBe(201);
    const { page: snapPage } = (await snapBase.json()) as { page: { id: string } };
    let racedV3AfterV2 = false;
    const afterV2RaceDb = new Proxy(origAuditVisDb, {
      get(target, prop, receiver) {
        if (prop === "batch") {
          return async (stmts: D1PreparedStatement[]) => {
            const res = await target.batch(stmts);
            if (!racedV3AfterV2) {
              racedV3AfterV2 = true;
              await mcpCall(customEnv, "publish_page", {
                pageId: snapPage.id,
                title: "Later V3 Overwrite",
                html: "<!doctype html><html><body><h1>V3 Overwrite</h1></body></html>",
                visibility: "public"
              });
            }
            return res;
          };
        }
        return Reflect.get(target, prop, receiver);
      }
    });
    const v2SnapRes = await callAdmin(
      "https://admin.zeron.sh/api/pages",
      {
        method: "POST",
        headers: { authorization: "Bearer test-admin-token-secret", "content-type": "application/json" },
        body: JSON.stringify({
          pageId: snapPage.id,
          title: "Committed V2 Title",
          html: "<!doctype html><html><body><h1>V2</h1></body></html>",
          visibility: "private"
        })
      },
      { ...customEnv, ERRORS_DB: afterV2RaceDb }
    );
    expect(racedV3AfterV2).toBe(true);
    expect(v2SnapRes.status).toBe(200);
    const v2SnapBody = (await v2SnapRes.json()) as {
      unchanged: boolean;
      version: number;
      page: { currentVersion: number; title: string; visibility: string };
    };
    expect(v2SnapBody.unchanged).toBe(false);
    expect(v2SnapBody.version).toBe(2);
    expect(v2SnapBody.page.currentVersion).toBe(2);
    expect(v2SnapBody.page.title).toBe("Committed V2 Title");
    expect(v2SnapBody.page.visibility).toBe("private");

    // [f_6] Wrangler configures run_worker_first for /admin and /admin/* so pages.zeron.sh
    // never serves the Admin SPA static bundle, while admin.zeron.sh serves /admin/* with headers!
    expect(wranglerConfigRaw).toMatch(/"run_worker_first"\s*:\s*\[\s*"\/admin"\s*,\s*"\/admin\/\*"\s*\]/);
    const fakeAssets: Fetcher = {
      fetch: async (input: RequestInfo | URL) => {
        const u = new URL(typeof input === "string" ? input : input instanceof URL ? input.toString() : input.url);
        if (u.pathname === "/admin/index.html" || u.pathname === "/admin/") {
          return new Response("<!doctype html><html><body><div id='admin-root'></div></body></html>", {
            status: 200,
            headers: { "content-type": "text/html; charset=utf-8" }
          });
        }
        if (u.pathname === "/admin/assets/app.js") {
          return new Response("console.log('admin-bundle');", {
            status: 200,
            headers: { "content-type": "application/javascript; charset=utf-8" }
          });
        }
        return new Response("not found", { status: 404 });
      }
    } as unknown as Fetcher;
    const assetsEnv: Env = { ...customEnv, ASSETS: fakeAssets };
    for (const blockedPath of ["/admin", "/admin/", "/admin/index.html", "/admin/assets/app.js"]) {
      const pagesAdminRes = await callPublic(`https://pages.zeron.sh${blockedPath}`, { method: "GET" }, assetsEnv);
      expect(pagesAdminRes.status).toBe(404);
      const bodyText = await pagesAdminRes.text();
      expect(bodyText).not.toContain("admin-root");
      expect(bodyText).not.toContain("admin-bundle");
    }
    for (const spaPath of ["/admin", "/admin/", "/admin/index.html"]) {
      const adminSpaRes = await callAdmin(`https://admin.zeron.sh${spaPath}`, { method: "GET" }, assetsEnv);
      expect(adminSpaRes.status).toBe(200);
      expect(adminSpaRes.headers.get("x-frame-options")).toBe("DENY");
      expect(adminSpaRes.headers.get("content-security-policy")).toContain("frame-ancestors 'none'");
      expect(await adminSpaRes.text()).toContain("admin-root");
    }
    const adminJsRes = await callAdmin("https://admin.zeron.sh/admin/assets/app.js", { method: "GET" }, assetsEnv);
    expect(adminJsRes.status).toBe(200);
    expect(await adminJsRes.text()).toContain("admin-bundle");
  });

  it("serves both frozen kit/v1 and Air x Metal kit/v2 assets and returns advisory lint warnings on publish_page", async () => {
    const customEnv = makeEnv();

    // Kit v1 remains frozen and reachable for existing pages
    const v1Css = await callPublic("https://pages.zeron.sh/kit/v1/zeron-page.css", { method: "GET" }, customEnv);
    expect(v1Css.status).toBe(200);
    expect(await v1Css.text()).toContain("Zeron Pages Kit v1");

    // Kit v2 serves Air x Metal CSS, JS runtime, base HTML, and guide on both hosts
    const v2Css = await callPublic("https://pages.zeron.sh/kit/v2/zeron-page.css", { method: "GET" }, customEnv);
    expect(v2Css.status).toBe(200);
    expect(await v2Css.text()).toContain("Zeron Pages Kit v2");

    const v2Js = await callPublic("https://pages.zeron.sh/kit/v2/zeron-page.js", { method: "GET" }, customEnv);
    expect(v2Js.status).toBe(200);
    const v2JsText = await v2Js.text();
    expect(v2JsText).toContain("zeron-page-theme");
    expect(v2JsText).toContain("window.ZeronPage");

    const adminV2Css = await callAdmin("https://admin.zeron.sh/pages-kit/v2/zeron-page.css", { method: "GET" }, customEnv);
    expect(adminV2Css.status).toBe(200);
    expect(await adminV2Css.text()).toContain("--metal-hero-wash");

    const missingKit = await callPublic("https://pages.zeron.sh/kit/v2/does-not-exist.css", { method: "GET" }, customEnv);
    expect(missingKit.status).toBe(404);

    // Clean Kit v2 page publishes with zero warnings
    const guide = await mcpCall(customEnv, "get_pages_guide");
    const baseHtml = String(guide.result?.structuredContent?.baseHtml ?? "");
    const cleanRes = await mcpCall(customEnv, "publish_page", {
      slug: "clean-v2-page",
      title: "Clean v2 page",
      html: baseHtml
    });
    expect(cleanRes.result?.isError).toBeUndefined();
    expect(cleanRes.result?.structuredContent?.warnings).toEqual([]);

    // Noisy legacy page still publishes (non-blocking) and surfaces exact advisory warnings
    const longProse = Array.from({ length: 520 }, () => "word").join(" ");
    const noisyHtml = `<!doctype html><html><head>
      <link rel="stylesheet" href="https://pages.zeron.sh/kit/v1/zeron-page.css">
      <style>body { font-variant-numeric: tabular-nums; }</style>
    </head><body>
      <h1>Why did latency spike?</h1>
      <p>Summary \u2014 see https://admin.zeron.sh/pages/other for context. ${longProse}</p>
    </body></html>`;
    const noisyRes = await mcpCall(customEnv, "publish_page", {
      slug: "noisy-page",
      title: "Noisy page",
      html: noisyHtml
    });
    expect(noisyRes.result?.isError).toBeUndefined();
    expect(noisyRes.result?.structuredContent?.created).toBe(true);
    const warnings = (noisyRes.result?.structuredContent?.warnings ?? []) as { code: string; message: string }[];
    const codes = warnings.map((w) => w.code);
    expect(codes).toContain("em-dash");
    expect(codes).toContain("prose-word-budget");
    expect(codes).toContain("question-in-heading");
    expect(codes).toContain("tabular-nums-on-body");
    expect(codes).toContain("admin-url-embedded");
    expect(codes).toContain("legacy-kit-v1");
    expect(codes).toContain("missing-agent-context");
  });
});
