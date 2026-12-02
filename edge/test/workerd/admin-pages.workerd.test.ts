import { env } from "cloudflare:test";
import { beforeAll, beforeEach, describe, expect, it } from "vitest";
import errorsMigrationSql from "../../migrations/0001_errors.sql?raw";
import pagesMigrationSql from "../../migrations/0002_pages.sql?raw";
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
    expect(guide.result?.structuredContent?.cssUrl).toBe("https://pages.zeron.sh/kit/v1/zeron-page.css");
    expect(guide.result?.structuredContent?.jsUrl).toBe("https://pages.zeron.sh/kit/v1/zeron-page.js");
    expect(String(guide.result?.structuredContent?.baseHtml)).toContain("zeron-page.css");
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

    // Toggle visibility to public via admin HTTP API
    const patchRes = await callAdmin(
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
    expect(patchRes.status).toBe(200);
    const patched = (await patchRes.json()) as { page: { visibility: string; publicUrl: string } };
    expect(patched.page.visibility).toBe("public");
    expect(patched.page.publicUrl).toBe("https://pages.zeron.sh/latency-bench");

    // Public viewer shell now renders cleanly on pages.zeron.sh with ZERO admin references
    const pubViewer = await callPublic("https://pages.zeron.sh/latency-bench", { method: "GET" }, customEnv);
    expect(pubViewer.status).toBe(200);
    const pubHtml = await pubViewer.text();
    expect(pubHtml).toContain("Latency Benchmark");
    expect(pubHtml).toContain('src="/r/latency-bench"');
    expect(pubHtml).toContain('sandbox="allow-scripts allow-popups allow-popups-to-escape-sandbox"');
    expect(pubHtml).not.toContain("admin.zeron.sh");
    expect(pubHtml).not.toContain("operator@token");
    expect(pubHtml).not.toContain("/auth/login");

    // Public sandboxed raw HTML route serves content with strict CSP
    const pubRaw = await callPublic("https://pages.zeron.sh/r/latency-bench", { method: "GET" }, customEnv);
    expect(pubRaw.status).toBe(200);
    const pubCsp = pubRaw.headers.get("content-security-policy") ?? "";
    expect(pubCsp).toContain("sandbox allow-scripts allow-popups allow-popups-to-escape-sandbox");
    expect(pubCsp).not.toContain("allow-same-origin");
    expect(pubCsp).toContain("connect-src 'none'");

    // Kit CSS/JS serve on pages.zeron.sh
    const kitCss = await callPublic("https://pages.zeron.sh/kit/v1/zeron-page.css", { method: "GET" }, customEnv);
    expect(kitCss.status).toBe(200);
    expect(kitCss.headers.get("content-type")).toContain("text/css");
    expect(await kitCss.text()).toContain("--accent:");

    // Uploaded assets serve on pages.zeron.sh/a/<id> with safe SVG sandbox header
    const svgBase64 = btoa('<svg xmlns="http://www.w3.org/2000/svg"><rect width="10" height="10"/></svg>');
    const upload = await mcpCall(customEnv, "upload_page_asset", {
      contentType: "image/svg+xml",
      dataBase64: svgBase64
    });
    const assetUrl = String(upload.result?.structuredContent?.url ?? "");
    expect(assetUrl).toMatch(/^https:\/\/pages\.zeron\.sh\/a\/as_[a-f0-9]+$/);
    const assetRes = await callPublic(assetUrl, { method: "GET" }, customEnv);
    expect(assetRes.status).toBe(200);
    expect(assetRes.headers.get("content-type")).toBe("image/svg+xml");
    expect(assetRes.headers.get("content-security-policy")).toBe("default-src 'none'; sandbox");

    // Flipping back to private immediately cuts off public access
    await mcpCall(customEnv, "update_page", { pageId: "latency-bench", visibility: "private" });
    const revokedViewer = await callPublic("https://pages.zeron.sh/latency-bench", { method: "GET" }, customEnv);
    const revokedRaw = await callPublic("https://pages.zeron.sh/r/latency-bench", { method: "GET" }, customEnv);
    expect(revokedViewer.status).toBe(404);
    expect(revokedRaw.status).toBe(404);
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
});
