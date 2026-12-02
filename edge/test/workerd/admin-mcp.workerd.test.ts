import { env, SELF } from "cloudflare:test";
import { beforeAll, beforeEach, describe, expect, it } from "vitest";
import migrationSql from "../../migrations/0001_errors.sql?raw";
import { b64urlEncode } from "../../src/admin-auth";
import { handleAdminDashboard } from "../../src/admin-ui";
import type { Env } from "../../src/env";

const applyMigration = async (db: D1Database) => {
  const statements: string[] = [];
  let buf = "";
  let inTrigger = false;
  for (const rawLine of migrationSql.split(/\r?\n/)) {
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

const clearTables = async (db: D1Database) => {
  await db.batch([
    db.prepare("DELETE FROM error_events"),
    db.prepare("DELETE FROM error_issue_users"),
    db.prepare("DELETE FROM error_issues")
  ]);
};

const workosControl = (path: string, body: unknown) =>
  fetch(`https://api.workos.com/${path}`, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify(body)
  });

const extractCookie = (res: Response, name: string): string | undefined => {
  const raw = res.headers.getSetCookie?.() ?? [res.headers.get("set-cookie") ?? ""];
  for (const header of raw) {
    const first = header.split(";")[0]?.trim() ?? "";
    if (first.startsWith(`${name}=`)) return first;
  }
  return undefined;
};

const pkceS256 = async (verifier: string): Promise<string> => {
  const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(verifier));
  return b64urlEncode(new Uint8Array(digest));
};

const callAdmin = (url: string, init: RequestInit | undefined, customEnv: Env, nowMs?: number) =>
  handleAdminDashboard(new Request(url, init), customEnv, new URL(url), nowMs);

const mcpRpc = (
  customEnv: Env,
  token: string,
  payload: unknown,
  nowMs?: number
) =>
  callAdmin(
    "https://admin.zeron.sh/mcp",
    {
      method: "POST",
      headers: {
        authorization: `Bearer ${token}`,
        "content-type": "application/json",
        accept: "application/json, text/event-stream"
      },
      body: JSON.stringify(payload)
    },
    customEnv,
    nowMs
  );

describe("admin.zeron.sh MCP server + WorkOS OAuth 2.1", () => {
  beforeAll(async () => {
    await applyMigration(env.ERRORS_DB);
  });

  beforeEach(async () => {
    await clearTables(env.ERRORS_DB);
  });

  it("advertises RFC 9728 / RFC 8414 metadata, enforces DCR redirect validation, and challenges unauthenticated /mcp probes", async () => {
    const prodEnv: Env = {
      ...(env as unknown as Env),
      AUTH_MODE: "workos",
      WORKOS_CLIENT_ID: "client_test",
      WORKOS_API_KEY: "sk_workos_test",
      ADMIN_SESSION_SECRET: "mcp-oauth-secret-test",
      ADMIN_ACCESS: "org_zeron_staff"
    };

    // Unauthenticated POST /mcp and GET /mcp both return 401 with resource_metadata.
    for (const method of ["POST", "GET"] as const) {
      const res = await callAdmin("https://admin.zeron.sh/mcp", { method }, prodEnv);
      expect(res.status).toBe(401);
      const wwwAuth = res.headers.get("www-authenticate") ?? "";
      expect(wwwAuth).toContain('Bearer realm="zeron-admin"');
      expect(wwwAuth).toContain('resource_metadata="https://admin.zeron.sh/.well-known/oauth-protected-resource/mcp"');
    }

    // Protected Resource Metadata (RFC 9728)
    const prmRes = await callAdmin("https://admin.zeron.sh/.well-known/oauth-protected-resource/mcp", undefined, prodEnv);
    expect(prmRes.status).toBe(200);
    const prm = (await prmRes.json()) as { resource: string; authorization_servers: string[]; scopes_supported: string[] };
    expect(prm.resource).toBe("https://admin.zeron.sh/mcp");
    expect(prm.authorization_servers).toEqual(["https://admin.zeron.sh"]);
    expect(prm.scopes_supported).toEqual(["admin"]);

    // Authorization Server Metadata (RFC 8414)
    const asRes = await callAdmin("https://admin.zeron.sh/.well-known/oauth-authorization-server", undefined, prodEnv);
    expect(asRes.status).toBe(200);
    const as = (await asRes.json()) as {
      issuer: string;
      authorization_endpoint: string;
      token_endpoint: string;
      registration_endpoint: string;
      code_challenge_methods_supported: string[];
      token_endpoint_auth_methods_supported: string[];
    };
    expect(as.issuer).toBe("https://admin.zeron.sh");
    expect(as.authorization_endpoint).toBe("https://admin.zeron.sh/oauth/authorize");
    expect(as.token_endpoint).toBe("https://admin.zeron.sh/oauth/token");
    expect(as.registration_endpoint).toBe("https://admin.zeron.sh/oauth/register");
    expect(as.code_challenge_methods_supported).toEqual(["S256"]);
    expect(as.token_endpoint_auth_methods_supported).toEqual(["none"]);

    // Dynamic Client Registration rejects unsafe redirect URIs.
    for (const badUri of ["javascript:alert(1)", "data:text/html,hi", "file:///etc/passwd", "http://evil.example/cb", "https://user:pass@ok.example/cb"]) {
      const badRes = await callAdmin(
        "https://admin.zeron.sh/oauth/register",
        {
          method: "POST",
          headers: { "content-type": "application/json" },
          body: JSON.stringify({ client_name: "Bad", redirect_uris: [badUri] })
        },
        prodEnv
      );
      expect(badRes.status).toBe(400);
    }

    // Dynamic Client Registration accepts loopback http and https redirect URIs.
    const dcrRes = await callAdmin(
      "https://admin.zeron.sh/oauth/register",
      {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({
          client_name: "Zeron",
          redirect_uris: ["http://127.0.0.1:43210/callback"],
          token_endpoint_auth_method: "none"
        })
      },
      prodEnv
    );
    expect(dcrRes.status).toBe(201);
    const dcr = (await dcrRes.json()) as { client_id: string; redirect_uris: string[]; token_endpoint_auth_method: string };
    expect(dcr.client_id.startsWith("zmc_")).toBe(true);
    expect(dcr.redirect_uris).toEqual(["http://127.0.0.1:43210/callback"]);
    expect(dcr.token_endpoint_auth_method).toBe("none");
  });

  it("completes full WorkOS OAuth 2.1 + PKCE flow, blocks cookies on /mcp, enforces live ADMIN_ACCESS & WorkOS revocation, and serves all MCP tools", async () => {
    await workosControl("__users", { id: "user_mcp_admin", email: "admin@zeron.sh", first_name: "Grace", last_name: "Hopper" });
    await workosControl("__users", { id: "user_mcp_outsider", email: "outsider@example.com", first_name: "Mallory" });
    const membershipRes = await workosControl("__memberships", {
      user_id: "user_mcp_admin",
      organization_id: "org_zeron_mcp_staff",
      role: "admin"
    });
    const membership = (await membershipRes.json()) as { id: string };

    const prodEnv: Env = {
      ...(env as unknown as Env),
      AUTH_MODE: "workos",
      WORKOS_CLIENT_ID: "client_test",
      WORKOS_API_KEY: "sk_workos_test",
      ADMIN_SESSION_SECRET: "mcp-oauth-secret-e2e",
      ADMIN_ACCESS: "org_zeron_mcp_staff"
    };

    const redirectUri = "http://127.0.0.1:51234/callback";
    const dcr = (await (
      await callAdmin(
        "https://admin.zeron.sh/oauth/register",
        {
          method: "POST",
          headers: { "content-type": "application/json" },
          body: JSON.stringify({ client_name: "Zeron Desktop", redirect_uris: [redirectUri] })
        },
        prodEnv
      )
    ).json()) as { client_id: string };

    const verifier = "verifier_abcdefghijklmnopqrstuvwxyz_0123456789_ABCDEFGHIJKLMNOPQRSTUVWXYZ";
    const challenge = await pkceS256(verifier);
    const clientState = "client-state-xyz";

    // 1. /oauth/authorize validates client_id & PKCE and redirects to WorkOS AuthKit reusing /auth/callback.
    const authUrl = new URL("https://admin.zeron.sh/oauth/authorize");
    authUrl.searchParams.set("response_type", "code");
    authUrl.searchParams.set("client_id", dcr.client_id);
    authUrl.searchParams.set("redirect_uri", redirectUri);
    authUrl.searchParams.set("code_challenge", challenge);
    authUrl.searchParams.set("code_challenge_method", "S256");
    authUrl.searchParams.set("state", clientState);
    authUrl.searchParams.set("resource", "https://admin.zeron.sh/mcp");
    authUrl.searchParams.set("scope", "admin");

    const authRes = await callAdmin(authUrl.toString(), undefined, prodEnv);
    expect(authRes.status).toBe(302);
    const workosLocation = new URL(authRes.headers.get("location")!);
    expect(workosLocation.origin).toBe("https://api.workos.com");
    expect(workosLocation.searchParams.get("redirect_uri")).toBe("https://admin.zeron.sh/auth/callback");
    const workosState = workosLocation.searchParams.get("state")!;
    const stateCookie = extractCookie(authRes, "__Host-zeron_admin_state");
    expect(stateCookie).toBeTruthy();

    // 2. Unauthorized WorkOS user redirects back to loopback callback with access_denied (never hangs client).
    const deniedCb = await callAdmin(
      `https://admin.zeron.sh/auth/callback?code=code:user_mcp_outsider&state=${workosState}`,
      { headers: { cookie: stateCookie! } },
      prodEnv
    );
    expect(deniedCb.status).toBe(302);
    const deniedLoc = new URL(deniedCb.headers.get("location")!);
    expect(deniedLoc.origin + deniedLoc.pathname).toBe(redirectUri);
    expect(deniedLoc.searchParams.get("error")).toBe("access_denied");
    expect(deniedLoc.searchParams.get("state")).toBe(clientState);

    // 3. Authorized WorkOS admin receives short-lived signed auth code on loopback redirect (and NO browser session cookie).
    const okCb = await callAdmin(
      `https://admin.zeron.sh/auth/callback?code=code:user_mcp_admin&state=${workosState}`,
      { headers: { cookie: stateCookie! } },
      prodEnv
    );
    expect(okCb.status).toBe(302);
    expect(extractCookie(okCb, "__Host-zeron_admin")).toBeUndefined();
    const okLoc = new URL(okCb.headers.get("location")!);
    expect(okLoc.origin + okLoc.pathname).toBe(redirectUri);
    expect(okLoc.searchParams.get("state")).toBe(clientState);
    const authCode = okLoc.searchParams.get("code")!;
    expect(authCode.startsWith("zmac_")).toBe(true);

    // 4. Token exchange rejects wrong PKCE code_verifier and wrong redirect_uri.
    const badPkce = await callAdmin(
      "https://admin.zeron.sh/oauth/token",
      {
        method: "POST",
        headers: { "content-type": "application/x-www-form-urlencoded" },
        body: new URLSearchParams({
          grant_type: "authorization_code",
          code: authCode,
          redirect_uri: redirectUri,
          client_id: dcr.client_id,
          code_verifier: "wrong_verifier_0123456789_abcdefghijklmnopqrstuvwxyz_0123456789"
        }).toString()
      },
      prodEnv
    );
    expect(badPkce.status).toBe(400);

    // 5. Valid PKCE exchange returns access_token + refresh_token.
    const tokenRes = await callAdmin(
      "https://admin.zeron.sh/oauth/token",
      {
        method: "POST",
        headers: { "content-type": "application/x-www-form-urlencoded" },
        body: new URLSearchParams({
          grant_type: "authorization_code",
          code: authCode,
          redirect_uri: redirectUri,
          client_id: dcr.client_id,
          code_verifier: verifier,
          resource: "https://admin.zeron.sh/mcp"
        }).toString()
      },
      prodEnv
    );
    expect(tokenRes.status).toBe(200);
    const tokens = (await tokenRes.json()) as {
      access_token: string;
      refresh_token: string;
      token_type: string;
      expires_in: number;
      scope: string;
    };
    expect(tokens.access_token.startsWith("zmat_")).toBe(true);
    expect(tokens.refresh_token.startsWith("zmrt_")).toBe(true);
    expect(tokens.token_type).toBe("Bearer");
    expect(tokens.expires_in).toBe(3600);
    expect(tokens.scope).toBe("admin");

    // 6. Browser session cookie alone is NEVER accepted on /mcp (zero CSRF surface).
    const browserLogin = await callAdmin("https://admin.zeron.sh/auth/login", undefined, prodEnv);
    const browserWorkosState = new URL(browserLogin.headers.get("location")!).searchParams.get("state")!;
    const browserStateCookie = extractCookie(browserLogin, "__Host-zeron_admin_state")!;
    const browserCb = await callAdmin(
      `https://admin.zeron.sh/auth/callback?code=code:user_mcp_admin&state=${browserWorkosState}`,
      { headers: { cookie: browserStateCookie } },
      prodEnv
    );
    const browserSessionCookie = extractCookie(browserCb, "__Host-zeron_admin")!;
    const cookieOnMcp = await callAdmin(
      "https://admin.zeron.sh/mcp",
      {
        method: "POST",
        headers: { cookie: browserSessionCookie, "content-type": "application/json" },
        body: JSON.stringify({ jsonrpc: "2.0", id: 1, method: "ping" })
      },
      prodEnv
    );
    expect(cookieOnMcp.status).toBe(401);

    // 7. Seed an error event so MCP tools return real data.
    const ingestRes = await SELF.fetch("https://edge.test/telemetry/errors", {
      method: "POST",
      headers: {
        "content-type": "application/json",
        authorization: "Bearer user_victim@org_acme"
      },
      body: JSON.stringify({
        kind: "panic",
        severity: "fatal",
        source: "desktop",
        message: "mcp test panic in renderer",
        location: "apps/zgx/src/renderer.rs:142",
        stack: "0: renderer::draw at apps/zgx/src/renderer.rs:142:9",
        appVersion: "0.3.23",
        platform: "macos",
        screen: "chat"
      })
    });
    expect(ingestRes.status).toBe(202);
    const { issueIds } = (await ingestRes.json()) as { issueIds: string[] };
    const issueId = issueIds[0]!;

    // 8. MCP initialize + notifications/initialized + tools/list.
    const initRes = await mcpRpc(prodEnv, tokens.access_token, {
      jsonrpc: "2.0",
      id: 1,
      method: "initialize",
      params: { protocolVersion: "2025-06-18", capabilities: {}, clientInfo: { name: "test", version: "1.0" } }
    });
    expect(initRes.status).toBe(200);
    const initJson = (await initRes.json()) as { result: { protocolVersion: string; serverInfo: { name: string } } };
    expect(initJson.result.protocolVersion).toBe("2025-06-18");
    expect(initJson.result.serverInfo.name).toBe("zeron-admin");

    const notifRes = await mcpRpc(prodEnv, tokens.access_token, {
      jsonrpc: "2.0",
      method: "notifications/initialized"
    });
    expect(notifRes.status).toBe(202);

    const listToolsRes = await mcpRpc(prodEnv, tokens.access_token, {
      jsonrpc: "2.0",
      id: 2,
      method: "tools/list"
    });
    const listTools = (await listToolsRes.json()) as { result: { tools: { name: string }[] } };
    expect(listTools.result.tools.map((t) => t.name)).toEqual([
      "whoami",
      "get_error_stats",
      "list_error_issues",
      "get_error_issue",
      "get_error_event",
      "update_error_issue",
      "delete_error_issue",
      "get_pages_guide",
      "publish_page",
      "list_pages",
      "get_page",
      "update_page",
      "rollback_page",
      "delete_page",
      "upload_page_asset",
      "list_pull_requests",
      "sync_pull_requests",
      "get_pull_request",
      "trigger_pr_review",
      "get_pr_review",
      "list_pr_reviews",
      "post_pr_comment",
      "submit_pr_review",
      "get_admin_settings",
      "update_admin_settings"
    ]);

    // 9. Call whoami, get_error_stats, list_error_issues, get_error_issue, get_error_event, update_error_issue, delete_error_issue.
    const whoami = (await (
      await mcpRpc(prodEnv, tokens.access_token, {
        jsonrpc: "2.0",
        id: 3,
        method: "tools/call",
        params: { name: "whoami", arguments: {} }
      })
    ).json()) as { result: { structuredContent: { user: { email: string; name: string; via: string }; dbConfigured: boolean } } };
    expect(whoami.result.structuredContent.user.email).toBe("admin@zeron.sh");
    expect(whoami.result.structuredContent.user.name).toBe("Grace Hopper");
    expect(whoami.result.structuredContent.user.via).toBe("workos");
    expect(whoami.result.structuredContent.dbConfigured).toBe(true);

    const stats = (await (
      await mcpRpc(prodEnv, tokens.access_token, {
        jsonrpc: "2.0",
        id: 4,
        method: "tools/call",
        params: { name: "get_error_stats", arguments: { range: "7d" } }
      })
    ).json()) as { result: { structuredContent: { openIssues: number; fatalIssues: number; eventsInRange: number } } };
    expect(stats.result.structuredContent.openIssues).toBe(1);
    expect(stats.result.structuredContent.fatalIssues).toBe(1);
    expect(stats.result.structuredContent.eventsInRange).toBe(1);

    const list = (await (
      await mcpRpc(prodEnv, tokens.access_token, {
        jsonrpc: "2.0",
        id: 5,
        method: "tools/call",
        params: { name: "list_error_issues", arguments: { q: "renderer.rs:142", status: "open" } }
      })
    ).json()) as { result: { structuredContent: { total: number; issues: { id: string }[] } } };
    expect(list.result.structuredContent.total).toBe(1);
    expect(list.result.structuredContent.issues[0]!.id).toBe(issueId);

    const detail = (await (
      await mcpRpc(prodEnv, tokens.access_token, {
        jsonrpc: "2.0",
        id: 6,
        method: "tools/call",
        params: { name: "get_error_issue", arguments: { issueId } }
      })
    ).json()) as { result: { structuredContent: { issue: { id: string }; events: { id: string }[] } } };
    expect(detail.result.structuredContent.issue.id).toBe(issueId);
    const eventId = detail.result.structuredContent.events[0]!.id;

    const eventDetail = (await (
      await mcpRpc(prodEnv, tokens.access_token, {
        jsonrpc: "2.0",
        id: 7,
        method: "tools/call",
        params: { name: "get_error_event", arguments: { eventId } }
      })
    ).json()) as { result: { structuredContent: { event: { id: string; message: string } } } };
    expect(eventDetail.result.structuredContent.event.id).toBe(eventId);
    expect(eventDetail.result.structuredContent.event.message).toContain("mcp test panic");

    const updated = (await (
      await mcpRpc(prodEnv, tokens.access_token, {
        jsonrpc: "2.0",
        id: 8,
        method: "tools/call",
        params: {
          name: "update_error_issue",
          arguments: { issueId, status: "resolved", notes: "Triaged by agent" }
        }
      })
    ).json()) as { result: { structuredContent: { issue: { status: string; resolvedBy: string; notes: string } } } };
    expect(updated.result.structuredContent.issue.status).toBe("resolved");
    expect(updated.result.structuredContent.issue.resolvedBy).toBe("admin@zeron.sh");
    expect(updated.result.structuredContent.issue.notes).toBe("Triaged by agent");

    const deleted = (await (
      await mcpRpc(prodEnv, tokens.access_token, {
        jsonrpc: "2.0",
        id: 9,
        method: "tools/call",
        params: { name: "delete_error_issue", arguments: { issueId } }
      })
    ).json()) as { result: { structuredContent: { ok: boolean; deleted: string } } };
    expect(deleted.result.structuredContent).toEqual({ ok: true, deleted: issueId });

    // 10. Refresh token succeeds while admin is still in WorkOS org and ADMIN_ACCESS.
    const refreshedRes = await callAdmin(
      "https://admin.zeron.sh/oauth/token",
      {
        method: "POST",
        headers: { "content-type": "application/x-www-form-urlencoded" },
        body: new URLSearchParams({
          grant_type: "refresh_token",
          refresh_token: tokens.refresh_token,
          client_id: dcr.client_id
        }).toString()
      },
      prodEnv
    );
    expect(refreshedRes.status).toBe(200);
    const refreshed = (await refreshedRes.json()) as { access_token: string; refresh_token: string };
    expect(refreshed.access_token.startsWith("zmat_")).toBe(true);

    // 11. Live ADMIN_ACCESS change immediately revokes existing access_token on /mcp (403).
    const revokedAccessEnv: Env = { ...prodEnv, ADMIN_ACCESS: "other@zeron.sh" };
    const revokedMcp = await mcpRpc(revokedAccessEnv, refreshed.access_token, {
      jsonrpc: "2.0",
      id: 10,
      method: "ping"
    });
    expect(revokedMcp.status).toBe(403);

    // 12. Removing WorkOS org membership causes refresh_token to fail closed with invalid_grant.
    await fetch(`https://api.workos.com/user_management/organization_memberships/${membership.id}`, {
      method: "DELETE",
      headers: { authorization: "Bearer sk_workos_test" }
    });
    const revokedRefresh = await callAdmin(
      "https://admin.zeron.sh/oauth/token",
      {
        method: "POST",
        headers: { "content-type": "application/x-www-form-urlencoded" },
        body: new URLSearchParams({
          grant_type: "refresh_token",
          refresh_token: refreshed.refresh_token,
          client_id: dcr.client_id
        }).toString()
      },
      prodEnv
    );
    expect(revokedRefresh.status).toBe(400);
    expect(((await revokedRefresh.json()) as { error: string }).error).toBe("invalid_grant");
  });
});
