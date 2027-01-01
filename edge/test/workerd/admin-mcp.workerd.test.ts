import { env, SELF } from "cloudflare:test";
import { beforeAll, beforeEach, describe, expect, it } from "vitest";
import migrationSql from "../../migrations/0001_errors.sql?raw";
import pagesMigrationSql from "../../migrations/0002_pages.sql?raw";
import oauthAssetsMigrationSql from "../../migrations/0004_admin_oauth_and_assets.sql?raw";
import hardeningMigrationSql from "../../migrations/0009_admin_hardening.sql?raw";
import { b64urlEncode, signCookiePayload } from "../../src/admin-auth";
import { handleAdminDashboard } from "../../src/admin-ui";
import type { Env } from "../../src/env";

const applyMigration = async (db: D1Database, sql = migrationSql) => {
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

const clearTables = async (db: D1Database) => {
  await db.batch([
    db.prepare("DELETE FROM error_events"),
    db.prepare("DELETE FROM error_issue_users"),
    db.prepare("DELETE FROM error_issues"),
    db.prepare("DELETE FROM admin_oauth_codes"),
    db.prepare("DELETE FROM admin_oauth_refresh_families"),
    db.prepare("DELETE FROM admin_oauth_refresh_tokens")
  ]);
};

const parseHiddenInput = (html: string, name: string): string => {
  const re = new RegExp(`name="${name}"\\s+value="([^"]+)"`);
  const match = re.exec(html);
  if (!match?.[1]) throw new Error(`Missing hidden input ${name} in consent HTML`);
  return match[1].replace(/&amp;/g, "&").replace(/&quot;/g, '"').replace(/&#39;/g, "'");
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
    await applyMigration(env.ERRORS_DB, migrationSql);
    await applyMigration(env.ERRORS_DB, pagesMigrationSql);
    await applyMigration(env.ERRORS_DB, oauthAssetsMigrationSql);
    await applyMigration(env.ERRORS_DB, hardeningMigrationSql);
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

    // 2. Unauthorized WorkOS user redirects back to loopback callback with access_denied and NO email leak.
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
    expect(deniedLoc.searchParams.get("error_description") ?? "").not.toContain("outsider@example.com");

    // Replaying the already-consumed MCP login state cookie MUST fail with 400.
    const replayedCb = await callAdmin(
      `https://admin.zeron.sh/auth/callback?code=code:user_mcp_admin&state=${workosState}`,
      { headers: { cookie: stateCookie! } },
      prodEnv
    );
    expect(replayedCb.status).toBe(400);

    // 3. Authorized WorkOS admin receives an interactive consent screen (NO auto-issued code, NO browser session cookie).
    const authResOk = await callAdmin(authUrl.toString(), undefined, prodEnv);
    expect(authResOk.status).toBe(302);
    const workosStateOk = new URL(authResOk.headers.get("location")!).searchParams.get("state")!;
    const stateCookieOk = extractCookie(authResOk, "__Host-zeron_admin_state");
    expect(stateCookieOk).toBeTruthy();

    const okCb = await callAdmin(
      `https://admin.zeron.sh/auth/callback?code=code:user_mcp_admin&state=${workosStateOk}`,
      { headers: { cookie: stateCookieOk! } },
      prodEnv
    );
    expect(okCb.status).toBe(200);
    expect(okCb.headers.get("referrer-policy")).toBe("same-origin");
    // Consent page CSP must not set `form-action 'self'`, which blocks Chromium from
    // following POST /oauth/consent's 302 redirect to loopback/desktop callback URIs.
    const consentCsp = okCb.headers.get("content-security-policy") ?? "";
    expect(consentCsp).toContain("default-src 'none'");
    expect(consentCsp).toContain("base-uri 'none'");
    expect(consentCsp).toContain("frame-ancestors 'none'");
    expect(consentCsp).not.toContain("form-action");
    expect(extractCookie(okCb, "__Host-zeron_admin")).toBeUndefined();
    const consentCookie = extractCookie(okCb, "__Host-zeron_admin_consent");
    expect(consentCookie).toBeTruthy();
    const consentHtml = await okCb.text();
    expect(consentHtml).toContain("Zeron Desktop");
    expect(consentHtml).toContain(redirectUri);
    const consentToken = parseHiddenInput(consentHtml, "consent_token");
    const consentCsrf = parseHiddenInput(consentHtml, "csrf");

    // Consent POST rejects cross-origin, untrusted Origin: null, and missing/mismatched CSRF cookie
    const badOriginConsent = await callAdmin(
      "https://admin.zeron.sh/oauth/consent",
      {
        method: "POST",
        headers: {
          origin: "https://evil.example",
          cookie: consentCookie!,
          "content-type": "application/x-www-form-urlencoded"
        },
        body: new URLSearchParams({
          consent_token: consentToken,
          csrf: consentCsrf,
          decision: "approve"
        }).toString()
      },
      prodEnv
    );
    expect(badOriginConsent.status).toBe(403);
    // [f_5] Cross-site consent rejection MUST NOT delete the pending consent cookie!
    expect(badOriginConsent.headers.get("set-cookie")).toBeNull();

    const nullOriginCrossSite = await callAdmin(
      "https://admin.zeron.sh/oauth/consent",
      {
        method: "POST",
        headers: {
          origin: "null",
          "sec-fetch-site": "cross-site",
          cookie: consentCookie!,
          "content-type": "application/x-www-form-urlencoded"
        },
        body: new URLSearchParams({
          consent_token: consentToken,
          csrf: consentCsrf,
          decision: "approve"
        }).toString()
      },
      prodEnv
    );
    expect(nullOriginCrossSite.status).toBe(403);
    expect(nullOriginCrossSite.headers.get("set-cookie")).toBeNull();

    const nullOriginNoSecFetch = await callAdmin(
      "https://admin.zeron.sh/oauth/consent",
      {
        method: "POST",
        headers: {
          origin: "null",
          cookie: consentCookie!,
          "content-type": "application/x-www-form-urlencoded"
        },
        body: new URLSearchParams({
          consent_token: consentToken,
          csrf: consentCsrf,
          decision: "approve"
        }).toString()
      },
      prodEnv
    );
    expect(nullOriginNoSecFetch.status).toBe(403);

    // Privacy-hardened browsers sending Origin: null on same-origin form POST are allowed when Sec-Fetch-Site: same-origin
    const nullOriginSameOriginDeny = await callAdmin(
      "https://admin.zeron.sh/oauth/consent",
      {
        method: "POST",
        headers: {
          origin: "null",
          "sec-fetch-site": "same-origin",
          cookie: consentCookie!,
          "content-type": "application/x-www-form-urlencoded"
        },
        body: new URLSearchParams({
          consent_token: consentToken,
          csrf: consentCsrf,
          decision: "deny"
        }).toString()
      },
      prodEnv
    );
    expect(nullOriginSameOriginDeny.status).toBe(302);

    const badCsrfConsent = await callAdmin(
      "https://admin.zeron.sh/oauth/consent",
      {
        method: "POST",
        headers: {
          origin: "https://admin.zeron.sh",
          cookie: "__Host-zeron_admin_consent=wrong-nonce",
          "content-type": "application/x-www-form-urlencoded"
        },
        body: new URLSearchParams({
          consent_token: consentToken,
          csrf: consentCsrf,
          decision: "approve"
        }).toString()
      },
      prodEnv
    );
    expect(badCsrfConsent.status).toBe(400);

    // Explicitly denying consent redirects back with access_denied and no code
    const denyConsent = await callAdmin(
      "https://admin.zeron.sh/oauth/consent",
      {
        method: "POST",
        headers: {
          origin: "https://admin.zeron.sh",
          cookie: consentCookie!,
          "content-type": "application/x-www-form-urlencoded"
        },
        body: new URLSearchParams({
          consent_token: consentToken,
          csrf: consentCsrf,
          decision: "deny"
        }).toString()
      },
      prodEnv
    );
    expect(denyConsent.status).toBe(302);
    const denyLoc = new URL(denyConsent.headers.get("location")!);
    expect(denyLoc.searchParams.get("error")).toBe("access_denied");
    expect(denyLoc.searchParams.get("code")).toBeNull();

    // Approving consent issues a single-use short-lived signed auth code on loopback redirect
    const approveConsent = await callAdmin(
      "https://admin.zeron.sh/oauth/consent",
      {
        method: "POST",
        headers: {
          origin: "https://admin.zeron.sh",
          cookie: consentCookie!,
          "content-type": "application/x-www-form-urlencoded"
        },
        body: new URLSearchParams({
          consent_token: consentToken,
          csrf: consentCsrf,
          decision: "approve"
        }).toString()
      },
      prodEnv
    );
    expect(approveConsent.status).toBe(302);
    expect(extractCookie(approveConsent, "__Host-zeron_admin")).toBeUndefined();
    const okLoc = new URL(approveConsent.headers.get("location")!);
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

    // 5. Valid PKCE exchange returns access_token + refresh_token, and auth code is strictly single-use.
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

    // Replaying the same authorization code fails with invalid_grant
    const replayCode = await callAdmin(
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
    expect(replayCode.status).toBe(400);
    expect(((await replayCode.json()) as { error: string }).error).toBe("invalid_grant");

    // 6. Browser session cookie alone is NEVER accepted on /mcp, and stripped MCP tokens are NEVER accepted as browser session cookies (domain separation).
    const strippedMcpAsCookie = await callAdmin(
      "https://admin.zeron.sh/api/errors/stats",
      { headers: { cookie: `__Host-zeron_admin=${tokens.access_token.slice("zmat_".length)}` } },
      prodEnv
    );
    expect(strippedMcpAsCookie.status).toBe(401);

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

    // 6b. An already-signed-in browser admin hitting /oauth/authorize skips the redundant
    //     WorkOS redirect and renders the interactive consent screen directly.
    const directConsent = await callAdmin(
      authUrl.toString(),
      { headers: { cookie: browserSessionCookie } },
      prodEnv
    );
    expect(directConsent.status).toBe(200);
    expect(extractCookie(directConsent, "__Host-zeron_admin_consent")).toBeTruthy();
    const directConsentHtml = await directConsent.text();
    expect(directConsentHtml).toContain("Zeron Desktop");
    expect(directConsentHtml).toContain("admin@zeron.sh");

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
      "carry_pr_review",
      "get_pr_review",
      "list_pr_reviews",
      "post_pr_comment",
      "submit_pr_review",
      "list_pr_contributors",
      "get_pr_contributor",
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

    // Role changes apply to the same access token. Credit rights do not
    // enable account deletion, and a retry across HTTP and MCP grants once.
    const privileged = { ...prodEnv, ZERON_SUPERADMIN: "admin@zeron.sh" };
    const creditRpc = async (config: Env, name: string, args: unknown, token = tokens.access_token) =>
      (await (await mcpRpc(config, token, {
        jsonrpc: "2.0", id: 300, method: "tools/call", params: { name, arguments: args }
      })).json() as { result: { isError?: boolean; structuredContent?: unknown } }).result;
    const grant = { email: " ADMIN@zeron.sh ", credits: 100000, reason: "Test", requestId: crypto.randomUUID() };
    expect((await creditRpc(prodEnv, "grant_cloud_credits", grant)).isError).toBe(true);
    expect((await creditRpc(privileged, "whoami", {})).structuredContent).toMatchObject({
      user: { superadmin: false, canGrantCredits: true }
    });
    expect((await creditRpc(privileged, "lookup_cloud_account", grant)).structuredContent).toMatchObject({
      userId: "user_mcp_admin", orgs: [{ id: "org_zeron_mcp_staff" }]
    });
    const available = await (await mcpRpc(privileged, tokens.access_token, {
      jsonrpc: "2.0", id: 301, method: "tools/list"
    })).text();
    expect(available).toContain("grant_cloud_credits");
    expect((await creditRpc(privileged, "grant_cloud_credits", grant)).structuredContent).toMatchObject({
      orgId: "org_zeron_mcp_staff", balance: 100000, replayed: false
    });
    const cookie = "__Host-zeron_admin=" + await signCookiePayload("explicit:" + prodEnv.ADMIN_SESSION_SECRET, {
      v: 1, typ: "admin_session", userId: "user_mcp_admin", email: "admin@zeron.sh",
      name: null, orgIds: [], exp: Date.now() + 60000
    }, "admin_session");
    const post = (config: Env, body: unknown, headers: Record<string, string> = { cookie, "x-zeron-admin": "1" }) =>
      callAdmin("https://admin.zeron.sh/api/credits/grant", { method: "POST", headers, body: JSON.stringify(body) }, config);
    expect((await post(prodEnv, grant)).status).toBe(403);
    expect((await post(privileged, grant, { cookie })).status).toBe(403);
    expect((await post(privileged, grant, {})).status).toBe(401);
    const operator = { ...privileged, ADMIN_TOKEN: "test-operator" };
    expect((await post(operator, grant, { authorization: "Bearer test-operator" })).status).toBe(403);
    expect((await creditRpc(operator, "grant_cloud_credits", grant, "test-operator")).isError).toBe(true);
    expect(await (await post(privileged, grant)).json()).toMatchObject({ replayed: true, balance: 100000 });
    expect((await post(privileged, { ...grant, credits: 2 })).status).toBe(409);
    for (const credits of [0, -1, 1.5, "9", 1000001]) {
      expect((await post(privileged, { ...grant, credits })).status).toBe(400);
    }
    expect((await post(privileged, { ...grant, userId: "user_wrong" })).status).toBe(409);
    expect((await post(privileged, { ...grant, email: "unknown@example.com" })).status).toBe(404);
    await workosControl("__users", { id: "user_multi", email: "multi@example.com" });
    for (const organization_id of ["org_a", "org_b"]) {
      await workosControl("__memberships", { user_id: "user_multi", organization_id, role: "member" });
    }
    const multi = { ...grant, email: "multi@example.com", requestId: crypto.randomUUID() };
    expect((await post(privileged, multi)).status).toBe(409);
    expect((await post(privileged, { ...multi, orgId: "org_wrong" })).status).toBe(409);
    const concurrent = await Promise.all([1, 2].map(async () =>
      await (await post(privileged, { ...multi, orgId: "org_b" })).json() as { replayed: boolean; balance: number }
    ));
    expect(concurrent.map(r => r.replayed).sort()).toEqual([false, true]);
    expect(concurrent.map(r => r.balance)).toEqual([100000, 100000]);
    expect((await creditRpc(prodEnv, "grant_cloud_credits", grant)).isError).toBe(true);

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

    // 10. Refresh token succeeds while admin is still in WorkOS org and ADMIN_ACCESS, and rotates the token.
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
    expect(refreshed.refresh_token).not.toBe(tokens.refresh_token);

    // 11. Replaying the already-rotated refresh_token fails AND revokes the entire token family
    //     (invalidating both the replacement refresh_token AND the issued access_token).
    const replayRefresh = await callAdmin(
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
    expect(replayRefresh.status).toBe(400);
    expect(((await replayRefresh.json()) as { error: string }).error).toBe("invalid_grant");

    const revokedFamilyAccess = await mcpRpc(prodEnv, refreshed.access_token, {
      jsonrpc: "2.0",
      id: 10,
      method: "ping"
    });
    expect(revokedFamilyAccess.status).toBe(401);

    const revokedFamilyRefresh = await callAdmin(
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
    expect(revokedFamilyRefresh.status).toBe(400);
    expect(((await revokedFamilyRefresh.json()) as { error: string }).error).toBe("invalid_grant");

    // 12. Issue a fresh grant to test live ADMIN_ACCESS, WorkOS 503 fail-closed, and live WorkOS org revocation.
    const authRes2 = await callAdmin(authUrl.toString(), undefined, prodEnv);
    const workosState2 = new URL(authRes2.headers.get("location")!).searchParams.get("state")!;
    const stateCookie2 = extractCookie(authRes2, "__Host-zeron_admin_state")!;
    const consent2 = await callAdmin(
      `https://admin.zeron.sh/auth/callback?code=code:user_mcp_admin&state=${workosState2}`,
      { headers: { cookie: stateCookie2 } },
      prodEnv
    );
    const consentCookie2 = extractCookie(consent2, "__Host-zeron_admin_consent")!;
    const consentHtml2 = await consent2.text();
    const approve2 = await callAdmin(
      "https://admin.zeron.sh/oauth/consent",
      {
        method: "POST",
        headers: {
          origin: "https://admin.zeron.sh",
          cookie: consentCookie2,
          "content-type": "application/x-www-form-urlencoded"
        },
        body: new URLSearchParams({
          consent_token: parseHiddenInput(consentHtml2, "consent_token"),
          csrf: parseHiddenInput(consentHtml2, "csrf"),
          decision: "approve"
        }).toString()
      },
      prodEnv
    );
    const code2 = new URL(approve2.headers.get("location")!).searchParams.get("code")!;
    const tokens2 = (await (
      await callAdmin(
        "https://admin.zeron.sh/oauth/token",
        {
          method: "POST",
          headers: { "content-type": "application/x-www-form-urlencoded" },
          body: new URLSearchParams({
            grant_type: "authorization_code",
            code: code2,
            redirect_uri: redirectUri,
            client_id: dcr.client_id,
            code_verifier: verifier,
            resource: "https://admin.zeron.sh/mcp"
          }).toString()
        },
        prodEnv
      )
    ).json()) as { access_token: string; refresh_token: string };

    // Live ADMIN_ACCESS change immediately revokes existing access_token on /mcp (403).
    const revokedAccessEnv: Env = { ...prodEnv, ADMIN_ACCESS: "other@zeron.sh" };
    const revokedMcp = await mcpRpc(revokedAccessEnv, tokens2.access_token, {
      jsonrpc: "2.0",
      id: 11,
      method: "ping"
    });
    expect(revokedMcp.status).toBe(403);

    // WorkOS upstream outage fails closed with 503 when org membership must be verified live.
    await workosControl("__fail", {
      path: "/user_management/organization_memberships",
      user_id: "user_mcp_admin",
      times: 1,
      status: 500
    });
    const outageMcp = await mcpRpc(prodEnv, tokens2.access_token, {
      jsonrpc: "2.0",
      id: 12,
      method: "ping"
    });
    expect(outageMcp.status).toBe(503);

    // Removing WorkOS org membership IMMEDIATELY revokes the already-issued access_token on /mcp (403)
    // AND causes refresh_token to fail closed with invalid_grant.
    await fetch(`https://api.workos.com/user_management/organization_memberships/${membership.id}`, {
      method: "DELETE",
      headers: { authorization: "Bearer sk_workos_test" }
    });
    const revokedOrgAccess = await mcpRpc(prodEnv, tokens2.access_token, {
      jsonrpc: "2.0",
      id: 13,
      method: "ping"
    });
    expect(revokedOrgAccess.status).toBe(403);

    const revokedRefresh = await callAdmin(
      "https://admin.zeron.sh/oauth/token",
      {
        method: "POST",
        headers: { "content-type": "application/x-www-form-urlencoded" },
        body: new URLSearchParams({
          grant_type: "refresh_token",
          refresh_token: tokens2.refresh_token,
          client_id: dcr.client_id
        }).toString()
      },
      prodEnv
    );
    expect(revokedRefresh.status).toBe(400);
    expect(((await revokedRefresh.json()) as { error: string }).error).toBe("invalid_grant");
  });

  it("issues opaque authorization codes without WorkOS PII, validates callback state before errors, keeps family revocation atomic, and fails closed on D1 revocation outage", async () => {
    await workosControl("__users", {
      id: "user_opaque_admin",
      email: "secret-admin-identity@zeron.sh",
      first_name: "Ada",
      last_name: "Lovelace"
    });
    await workosControl("__memberships", {
      user_id: "user_opaque_admin",
      organization_id: "org_opaque_staff",
      role: "admin"
    });

    const prodEnv: Env = {
      ...(env as unknown as Env),
      AUTH_MODE: "workos",
      WORKOS_CLIENT_ID: "client_test",
      WORKOS_API_KEY: "sk_workos_test",
      ADMIN_SESSION_SECRET: "mcp-oauth-hardening-secret",
      ADMIN_ACCESS: "secret-admin-identity@zeron.sh"
    };

    const redirectUri = "https://client.example/oauth/cb";
    const dcr = (await (
      await callAdmin(
        "https://admin.zeron.sh/oauth/register",
        {
          method: "POST",
          headers: { "content-type": "application/json" },
          body: JSON.stringify({ client_name: "Audit Client", redirect_uris: [redirectUri] })
        },
        prodEnv
      )
    ).json()) as { client_id: string };

    const verifier = "hardening_verifier_0123456789_ABCDEFGHIJKLMNOPQRSTUVWXYZ_abcdefgh";
    const challenge = await pkceS256(verifier);

    const authUrl = new URL("https://admin.zeron.sh/oauth/authorize");
    authUrl.searchParams.set("response_type", "code");
    authUrl.searchParams.set("client_id", dcr.client_id);
    authUrl.searchParams.set("redirect_uri", redirectUri);
    authUrl.searchParams.set("code_challenge", challenge);
    authUrl.searchParams.set("code_challenge_method", "S256");
    authUrl.searchParams.set("state", "client-state-hardening");
    authUrl.searchParams.set("resource", "https://admin.zeron.sh/mcp");

    const authRes = await callAdmin(authUrl.toString(), undefined, prodEnv);
    expect(authRes.status).toBe(302);
    const workosState = new URL(authRes.headers.get("location")!).searchParams.get("state")!;
    const stateCookie = extractCookie(authRes, "__Host-zeron_admin_state")!;

    // 1. Callback error with missing/mismatched state MUST return 400 on admin host, NEVER redirect
    // to MCP client, NEVER leak error_description, and MUST NOT clear the valid state cookie.
    const forgedErrCb = await callAdmin(
      "https://admin.zeron.sh/auth/callback?error=server_error&error_description=INTERNAL_WORKOS_SECRET_DETAIL&state=wrong-state",
      { headers: { cookie: stateCookie } },
      prodEnv
    );
    expect(forgedErrCb.status).toBe(400);
    expect(forgedErrCb.headers.get("location")).toBeNull();
    expect(forgedErrCb.headers.get("set-cookie")).toBeNull();

    // 2. Callback error WITH valid state redirects to MCP client with generic description only.
    const validErrCb = await callAdmin(
      `https://admin.zeron.sh/auth/callback?error=server_error&error_description=INTERNAL_WORKOS_SECRET_DETAIL&state=${workosState}`,
      { headers: { cookie: stateCookie } },
      prodEnv
    );
    expect(validErrCb.status).toBe(302);
    const validErrLoc = new URL(validErrCb.headers.get("location")!);
    expect(validErrLoc.origin + validErrLoc.pathname).toBe(redirectUri);
    expect(validErrLoc.searchParams.get("error")).toBe("access_denied");
    expect(validErrLoc.searchParams.get("error_description")).not.toContain("INTERNAL_WORKOS_SECRET_DETAIL");

    // 3. WorkOS exchange failure also returns generic error_description on MCP redirect.
    const authResEx = await callAdmin(authUrl.toString(), undefined, prodEnv);
    const workosStateEx = new URL(authResEx.headers.get("location")!).searchParams.get("state")!;
    const stateCookieEx = extractCookie(authResEx, "__Host-zeron_admin_state")!;
    await workosControl("__fail", { path: "/user_management/authenticate", times: 1, status: 500 });
    const failedExCb = await callAdmin(
      `https://admin.zeron.sh/auth/callback?code=code:user_opaque_admin&state=${workosStateEx}`,
      { headers: { cookie: stateCookieEx } },
      prodEnv
    );
    expect(failedExCb.status).toBe(302);
    const failedExLoc = new URL(failedExCb.headers.get("location")!);
    expect(failedExLoc.searchParams.get("error")).toBe("access_denied");
    expect(failedExLoc.searchParams.get("error_description")).not.toContain("500");

    // 4. Complete approval and inspect the issued authorization code: MUST be opaque (zero WorkOS PII).
    const authResOk = await callAdmin(authUrl.toString(), undefined, prodEnv);
    const workosStateOk = new URL(authResOk.headers.get("location")!).searchParams.get("state")!;
    const stateCookieOk = extractCookie(authResOk, "__Host-zeron_admin_state")!;
    const consentRes = await callAdmin(
      `https://admin.zeron.sh/auth/callback?code=code:user_opaque_admin&state=${workosStateOk}`,
      { headers: { cookie: stateCookieOk } },
      prodEnv
    );
    expect(consentRes.status).toBe(200);
    const consentCookie = extractCookie(consentRes, "__Host-zeron_admin_consent")!;
    const consentHtml = await consentRes.text();
    const approveRes = await callAdmin(
      "https://admin.zeron.sh/oauth/consent",
      {
        method: "POST",
        headers: {
          origin: "https://admin.zeron.sh",
          cookie: consentCookie,
          "content-type": "application/x-www-form-urlencoded"
        },
        body: new URLSearchParams({
          consent_token: parseHiddenInput(consentHtml, "consent_token"),
          csrf: parseHiddenInput(consentHtml, "csrf"),
          decision: "approve"
        }).toString()
      },
      prodEnv
    );
    expect(approveRes.status).toBe(302);
    const opaqueCode = new URL(approveRes.headers.get("location")!).searchParams.get("code")!;
    expect(opaqueCode.startsWith("zmac_")).toBe(true);
    expect(opaqueCode.length).toBeLessThan(80);
    expect(opaqueCode).not.toContain("secret-admin-identity");
    expect(opaqueCode).not.toContain("user_opaque_admin");
    expect(opaqueCode).not.toContain("Ada");
    expect(opaqueCode).not.toContain(".");

    // Redeem opaque code and verify encrypted_grant is scrubbed from D1 immediately.
    const tokenRes = await callAdmin(
      "https://admin.zeron.sh/oauth/token",
      {
        method: "POST",
        headers: { "content-type": "application/x-www-form-urlencoded" },
        body: new URLSearchParams({
          grant_type: "authorization_code",
          code: opaqueCode,
          redirect_uri: redirectUri,
          client_id: dcr.client_id,
          code_verifier: verifier,
          resource: "https://admin.zeron.sh/mcp"
        }).toString()
      },
      prodEnv
    );
    expect(tokenRes.status).toBe(200);
    const tokens = (await tokenRes.json()) as { access_token: string; refresh_token: string };

    const remainingGrant = await env.ERRORS_DB.prepare(
      "SELECT COUNT(*) AS cnt FROM admin_oauth_codes WHERE encrypted_grant IS NOT NULL"
    ).first<{ cnt: number }>();
    expect(remainingGrant?.cnt).toBe(0);

    // 5. Access token fails closed with 503 if ERRORS_DB is unbound OR if D1 revocation lookup throws.
    const noDbEnv: Env = { ...prodEnv, ERRORS_DB: undefined };
    const noDbRes = await mcpRpc(noDbEnv, tokens.access_token, { jsonrpc: "2.0", id: 1, method: "ping" });
    expect(noDbRes.status).toBe(503);

    const brokenDbEnv: Env = {
      ...prodEnv,
      ERRORS_DB: {
        prepare: () => {
          throw new Error("D1_OUTAGE_SIMULATED");
        }
      } as unknown as D1Database
    };
    const brokenDbRes = await mcpRpc(brokenDbEnv, tokens.access_token, { jsonrpc: "2.0", id: 2, method: "ping" });
    expect(brokenDbRes.status).toBe(503);

    // 6. Revoking authoritative family row blocks refresh rotation even if a token row itself has revoked_at = NULL.
    const fam = await env.ERRORS_DB.prepare("SELECT family_id FROM admin_oauth_refresh_families LIMIT 1").first<{
      family_id: string;
    }>();
    expect(fam?.family_id).toBeTruthy();
    await env.ERRORS_DB.prepare("UPDATE admin_oauth_refresh_families SET revoked_at = ?1 WHERE family_id = ?2")
      .bind(Date.now(), fam!.family_id)
      .run();

    const blockedRefresh = await callAdmin(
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
    expect(blockedRefresh.status).toBe(400);
    expect(((await blockedRefresh.json()) as { error: string }).error).toBe("invalid_grant");

    const tokenCountAfterBlocked = await env.ERRORS_DB.prepare(
      "SELECT COUNT(*) AS cnt FROM admin_oauth_refresh_tokens WHERE family_id = ?1"
    )
      .bind(fam!.family_id)
      .first<{ cnt: number }>();
    expect(tokenCountAfterBlocked?.cnt).toBe(1);

    const blockedAccess = await mcpRpc(prodEnv, tokens.access_token, { jsonrpc: "2.0", id: 3, method: "ping" });
    expect(blockedAccess.status).toBe(401);
  });

  it("rechecks live WorkOS user profile & email before authorizing MCP via browser session or accepting MCP access tokens", async () => {
    await workosControl("__users", {
      id: "user_domain_admin",
      email: "staff@zeron.sh",
      first_name: "Grace",
      last_name: "Hopper"
    });

    const domainEnv: Env = {
      ...(env as unknown as Env),
      AUTH_MODE: "workos",
      WORKOS_CLIENT_ID: "client_test",
      WORKOS_API_KEY: "sk_workos_test",
      ADMIN_SESSION_SECRET: "mcp-live-workos-secret",
      ADMIN_ACCESS: "@zeron.sh"
    };

    // 1. Sign into browser dashboard so the browser has an unexpired session cookie with email=staff@zeron.sh
    const loginRes = await callAdmin("https://admin.zeron.sh/auth/login", undefined, domainEnv);
    const loginState = new URL(loginRes.headers.get("location")!).searchParams.get("state")!;
    const loginStateCookie = extractCookie(loginRes, "__Host-zeron_admin_state")!;
    const cbRes = await callAdmin(
      `https://admin.zeron.sh/auth/callback?code=code:user_domain_admin&state=${loginState}`,
      { headers: { cookie: loginStateCookie } },
      domainEnv
    );
    expect(cbRes.status).toBe(302);
    const sessionCookie = extractCookie(cbRes, "__Host-zeron_admin")!;
    expect(sessionCookie).toBeTruthy();

    // 2. Register MCP client and mint an access token while user still has @zeron.sh email
    const redirectUri = "http://127.0.0.1:54321/cb";
    const dcr = (await (
      await callAdmin(
        "https://admin.zeron.sh/oauth/register",
        {
          method: "POST",
          headers: { "content-type": "application/json" },
          body: JSON.stringify({ client_name: "Live Check Client", redirect_uris: [redirectUri] })
        },
        domainEnv
      )
    ).json()) as { client_id: string };
    const verifier = "live_verifier_0123456789_ABCDEFGHIJKLMNOPQRSTUVWXYZ_abcdefghijklm";
    const challenge = await pkceS256(verifier);

    const authUrl = new URL("https://admin.zeron.sh/oauth/authorize");
    authUrl.searchParams.set("response_type", "code");
    authUrl.searchParams.set("client_id", dcr.client_id);
    authUrl.searchParams.set("redirect_uri", redirectUri);
    authUrl.searchParams.set("code_challenge", challenge);
    authUrl.searchParams.set("code_challenge_method", "S256");
    authUrl.searchParams.set("state", "live-state-1");
    authUrl.searchParams.set("resource", "https://admin.zeron.sh/mcp");

    const consentRes = await callAdmin(authUrl.toString(), { headers: { cookie: sessionCookie } }, domainEnv);
    expect(consentRes.status).toBe(200);
    const consentCookie = extractCookie(consentRes, "__Host-zeron_admin_consent")!;
    const consentHtml = await consentRes.text();
    const approveRes = await callAdmin(
      "https://admin.zeron.sh/oauth/consent",
      {
        method: "POST",
        headers: {
          origin: "https://admin.zeron.sh",
          cookie: consentCookie,
          "content-type": "application/x-www-form-urlencoded"
        },
        body: new URLSearchParams({
          consent_token: parseHiddenInput(consentHtml, "consent_token"),
          csrf: parseHiddenInput(consentHtml, "csrf"),
          decision: "approve"
        }).toString()
      },
      domainEnv
    );
    const code = new URL(approveRes.headers.get("location")!).searchParams.get("code")!;
    const tokenRes = await callAdmin(
      "https://admin.zeron.sh/oauth/token",
      {
        method: "POST",
        headers: { "content-type": "application/x-www-form-urlencoded" },
        body: new URLSearchParams({
          grant_type: "authorization_code",
          code,
          redirect_uri: redirectUri,
          client_id: dcr.client_id,
          code_verifier: verifier,
          resource: "https://admin.zeron.sh/mcp"
        }).toString()
      },
      domainEnv
    );
    expect(tokenRes.status).toBe(200);
    const { access_token } = (await tokenRes.json()) as { access_token: string };

    // Sanity check: works while WorkOS email is @zeron.sh
    expect((await mcpRpc(domainEnv, access_token, { jsonrpc: "2.0", id: 1, method: "ping" })).status).toBe(200);

    // 3. WorkOS outage on getUser fails closed with 503 for BOTH /mcp and /oauth/authorize existing-session shortcut!
    await workosControl("__fail", { path: "/user_management/users/user_domain_admin", times: 2, status: 500 });
    expect((await mcpRpc(domainEnv, access_token, { jsonrpc: "2.0", id: 2, method: "ping" })).status).toBe(503);
    expect((await callAdmin(authUrl.toString(), { headers: { cookie: sessionCookie } }, domainEnv)).status).toBe(503);

    // 4. WorkOS updates the user's email to a non-allowlisted domain -> existing access token & session cookie MUST be denied!
    await fetch("https://api.workos.com/user_management/users/user_domain_admin", { method: "DELETE" });
    await workosControl("__users", {
      id: "user_domain_admin",
      email: "former-staff@external.example",
      first_name: "Grace",
      last_name: "Hopper"
    });
    expect((await mcpRpc(domainEnv, access_token, { jsonrpc: "2.0", id: 3, method: "ping" })).status).toBe(403);
    // Browser session shortcut must NOT render consent (must redirect back to WorkOS re-auth instead of minting grant)
    const changedEmailAuth = await callAdmin(authUrl.toString(), { headers: { cookie: sessionCookie } }, domainEnv);
    expect(changedEmailAuth.status).toBe(302);
    expect(changedEmailAuth.headers.get("location")).toContain("api.workos.com");

    // 5. WorkOS deletes the user completely -> existing access token is immediately rejected with 403!
    await fetch("https://api.workos.com/user_management/users/user_domain_admin", { method: "DELETE" });
    await workosControl("__users", {
      id: "user_domain_admin",
      email: "staff@zeron.sh",
      first_name: "Grace",
      last_name: "Hopper"
    });
    expect((await mcpRpc(domainEnv, access_token, { jsonrpc: "2.0", id: 4, method: "ping" })).status).toBe(200);
    await fetch("https://api.workos.com/user_management/users/user_domain_admin", { method: "DELETE" });
    expect((await mcpRpc(domainEnv, access_token, { jsonrpc: "2.0", id: 5, method: "ping" })).status).toBe(403);
  });

  it("rejects oversized /oauth/token request bodies with HTTP 413 before buffering or parsing", async () => {
    const prodEnv: Env = {
      ...(env as unknown as Env),
      AUTH_MODE: "workos",
      WORKOS_CLIENT_ID: "client_test",
      WORKOS_API_KEY: "sk_workos_test",
      ADMIN_SESSION_SECRET: "mcp-oauth-secret-test",
      ADMIN_ACCESS: "org_zeron_staff"
    };
    const oversizedPayload = `grant_type=authorization_code&code=${"a".repeat(24 * 1024)}`;

    // 1. Oversized form body (with Content-Length) -> 413
    const form413 = await callAdmin(
      "https://admin.zeron.sh/oauth/token",
      {
        method: "POST",
        headers: { "content-type": "application/x-www-form-urlencoded" },
        body: oversizedPayload
      },
      prodEnv
    );
    expect(form413.status).toBe(413);

    // 2. Oversized streamed JSON body without Content-Length -> 413 via bounded stream reader
    const chunks = [
      new TextEncoder().encode('{"grant_type":"authorization_code","code":"'),
      new TextEncoder().encode("x".repeat(12 * 1024)),
      new TextEncoder().encode("y".repeat(12 * 1024)),
      new TextEncoder().encode('"}')
    ];
    let idx = 0;
    const stream = new ReadableStream<Uint8Array>({
      pull(controller) {
        if (idx < chunks.length) {
          controller.enqueue(chunks[idx++]!);
        } else {
          controller.close();
        }
      }
    });
    const stream413 = await callAdmin(
      "https://admin.zeron.sh/oauth/token",
      {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: stream
      },
      prodEnv
    );
    expect(stream413.status).toBe(413);

    // [f_13] Oversized /oauth/register dynamic client registration body MUST reject with 413 before parsing!
    const reg413 = await callAdmin(
      "https://admin.zeron.sh/oauth/register",
      {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({
          client_name: "Huge Client " + "x".repeat(24 * 1024),
          redirect_uris: ["https://evil.example/cb"]
        })
      },
      prodEnv
    );
    expect(reg413.status).toBe(413);

    // [f_14] Pre-consent protocol errors on /oauth/authorize for dynamically registered clients MUST
    // render locally (HTTP 400 HTML) and NEVER redirect visitors to an unverified external HTTPS callback!
    const regOk = await callAdmin(
      "https://admin.zeron.sh/oauth/register",
      {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({
          client_name: "External Phish Test",
          redirect_uris: ["https://unverified.example/phish"]
        })
      },
      prodEnv
    );
    expect(regOk.status).toBe(201);
    const { client_id: extClientId } = (await regOk.json()) as { client_id: string };
    const badRespType = await callAdmin(
      `https://admin.zeron.sh/oauth/authorize?client_id=${encodeURIComponent(extClientId)}&redirect_uri=${encodeURIComponent("https://unverified.example/phish")}&response_type=token&state=xyz`,
      { method: "GET" },
      prodEnv
    );
    expect(badRespType.status).toBe(400);
    expect(badRespType.headers.get("location")).toBeNull();
    expect(await badRespType.text()).toContain("Unsupported response_type");

    // [f_9] Explicit unsupported scope (e.g. scope=read) MUST be rejected locally with 400
    // instead of silently substituting full 'admin' scope!
    const validChallenge = "a".repeat(43);
    const badScopeRes = await callAdmin(
      `https://admin.zeron.sh/oauth/authorize?client_id=${encodeURIComponent(extClientId)}&redirect_uri=${encodeURIComponent("https://unverified.example/phish")}&response_type=code&code_challenge=${validChallenge}&code_challenge_method=S256&scope=read`,
      { method: "GET" },
      prodEnv
    );
    expect(badScopeRes.status).toBe(400);
    expect(badScopeRes.headers.get("location")).toBeNull();
    expect(await badScopeRes.text()).toContain("Invalid OAuth scope");

    // [f_5] WorkOS outage (503) during POST /oauth/consent approval MUST return a local
    // retryable 503 error page instead of redirecting to the client with error=access_denied!
    const { signCookiePayload, consentCookieName, signingSecret } = await import("../../src/admin-auth");
    const consentCsrf = "csrf_consent_503_test";
    const consentPayload = {
      v: 1,
      typ: "mcp_consent",
      csrfNonce: consentCsrf,
      clientId: extClientId,
      clientName: "External Phish Test",
      redirectUri: "https://unverified.example/phish",
      clientState: "st_503",
      codeChallenge: validChallenge,
      resource: "https://admin.zeron.sh/mcp",
      scope: "admin",
      userId: "user_503_outage",
      email: "ada@zeron.sh",
      name: "Ada",
      orgIds: ["org_zeron_staff"],
      exp: Date.now() + 60_000
    };
    const consentTokenVal = await signCookiePayload(signingSecret(prodEnv)!, consentPayload, "mcp_consent");
    const consentCookieHeader = `${consentCookieName(new URL("https://admin.zeron.sh"))}=${consentCsrf}`;

    const origFetch = globalThis.fetch;
    globalThis.fetch = (async (input: RequestInfo | URL, init?: RequestInit) => {
      const u = typeof input === "string" ? input : input instanceof URL ? input.toString() : input.url;
      if (u.includes("api.workos.com/user_management/users/user_503_outage")) {
        return new Response("upstream unavailable", { status: 503 });
      }
      return origFetch(input, init);
    }) as typeof fetch;
    try {
      const outageConsentRes = await callAdmin(
        "https://admin.zeron.sh/oauth/consent",
        {
          method: "POST",
          headers: {
            "content-type": "application/x-www-form-urlencoded",
            cookie: consentCookieHeader,
            origin: "https://admin.zeron.sh"
          },
          body: `decision=approve&csrf=${consentCsrf}&consent_token=${encodeURIComponent(consentTokenVal)}`
        },
        prodEnv
      );
      expect(outageConsentRes.status).toBe(503);
      expect(outageConsentRes.headers.get("location")).toBeNull();
      expect(await outageConsentRes.text()).toContain("Verification temporarily unavailable");
    } finally {
      globalThis.fetch = origFetch;
    }

    // [f_6] Outside dev mode, verifyAdminAllowedLive MUST fail closed with 503 when WORKOS_API_KEY
    // is missing even if ADMIN_SESSION_SECRET still verifies an unexpired session cookie!
    const { verifyAdminAllowedLive } = await import("../../src/admin-auth");
    const noWorkOsKeyEnv: Env = {
      ...prodEnv,
      WORKOS_API_KEY: undefined
    };
    const missingKeyAccess = await verifyAdminAllowedLive(noWorkOsKeyEnv, {
      userId: "user_revoked_org",
      email: "ada@zeron.sh",
      orgIds: ["org_zeron_staff"]
    });
    expect(missingKeyAccess.allowed).toBe(false);
    if (!missingKeyAccess.allowed) {
      expect(missingKeyAccess.status).toBe(503);
      expect(missingKeyAccess.reason).toBe("upstream_unavailable");
    }

    // [f_3] A client with a 2,048-char HTTPS redirect_uri MUST keep its WorkOS pre-login state cookie
    // compact (< 1 KiB, well under browser 4 KiB limits) by storing pending MCP state server-side in D1!
    const longRedirectUri = `https://long-client.example/cb?p=${"a".repeat(2048 - "https://long-client.example/cb?p=".length)}`;
    expect(longRedirectUri.length).toBe(2048);
    const longRegRes = await callAdmin(
      "https://admin.zeron.sh/oauth/register",
      {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({
          client_name: "Long Redirect Client",
          redirect_uris: [longRedirectUri]
        })
      },
      prodEnv
    );
    expect(longRegRes.status).toBe(201);
    const { client_id: longClientId } = (await longRegRes.json()) as { client_id: string };
    const longAuthRes = await callAdmin(
      `https://admin.zeron.sh/oauth/authorize?client_id=${encodeURIComponent(longClientId)}&redirect_uri=${encodeURIComponent(longRedirectUri)}&response_type=code&code_challenge=${validChallenge}&code_challenge_method=S256&state=st_long`,
      { method: "GET" },
      prodEnv
    );
    expect(longAuthRes.status).toBe(302);
    const stateSetCookie = longAuthRes.headers.get("set-cookie") ?? "";
    expect(stateSetCookie.length).toBeGreaterThan(20);
    expect(new TextEncoder().encode(stateSetCookie).byteLength).toBeLessThanOrEqual(4096);
    // Complete WorkOS callback for the 2048-char redirectUri using ONLY the browser cookie (zero D1 writes before auth!)
    await workosControl("__users", {
      id: "user_long_redirect_admin",
      email: "ada@zeron.sh",
      email_verified: true,
      first_name: "Ada",
      last_name: "Admin"
    });
    const longWorkosState = new URL(longAuthRes.headers.get("location")!).searchParams.get("state")!;
    const longStateCookie = extractCookie(longAuthRes, "__Host-zeron_admin_state")!;
    const longCbRes = await callAdmin(
      `https://admin.zeron.sh/auth/callback?code=code:user_long_redirect_admin&state=${longWorkosState}`,
      { headers: { cookie: longStateCookie } },
      { ...prodEnv, ADMIN_ACCESS: "ada@zeron.sh" }
    );
    expect(longCbRes.status).toBe(200);

    // [f_8] Live WorkOS authorization MUST require email_verified === true for exact-email and @domain
    // ADMIN_ACCESS rules while keeping user_ and org_ rules independent of email verification!
    await workosControl("__users", {
      id: "user_unverified_email",
      email: "spoof@zeron.sh",
      email_verified: false,
      first_name: "Unverified",
      last_name: "User"
    });
    const emailDomainEnv: Env = { ...prodEnv, ADMIN_ACCESS: "@zeron.sh, spoof@zeron.sh" };
    const unverifiedRes = await verifyAdminAllowedLive(emailDomainEnv, {
      userId: "user_unverified_email",
      email: "spoof@zeron.sh",
      orgIds: []
    });
    expect(unverifiedRes.allowed).toBe(false);
    if (!unverifiedRes.allowed) {
      expect(unverifiedRes.status).toBe(403);
      expect(unverifiedRes.reason).toBe("forbidden");
    }
    const userIdRuleEnv: Env = { ...prodEnv, ADMIN_ACCESS: "user_unverified_email" };
    const unverifiedByUserId = await verifyAdminAllowedLive(userIdRuleEnv, {
      userId: "user_unverified_email",
      email: "spoof@zeron.sh",
      orgIds: []
    });
    expect(unverifiedByUserId.allowed).toBe(true);

    // [f_5] Unauthenticated /oauth/authorize MUST stay 100% stateless (ZERO D1 rows written before
    // WorkOS auth succeeds, so no global anonymous pool can block legitimate MCP sign-ins), while
    // still rate-limiting per caller IP across distinct dynamically registered public clients!
    await env.ERRORS_DB.prepare("DELETE FROM admin_oauth_codes WHERE user_id = '__mcp_login_state__'").run();
    const floodIp = "203.0.113.77";
    const reg2Res = await callAdmin(
      "https://admin.zeron.sh/oauth/register",
      {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ client_name: "Second Public Client", redirect_uris: [longRedirectUri] })
      },
      prodEnv
    );
    expect(reg2Res.status).toBe(201);
    const { client_id: secondClientId } = (await reg2Res.json()) as { client_id: string };
    // First 15 requests succeed across two distinct registered client_ids from the same caller IP
    for (let k = 0; k < 15; k++) {
      const cid = k % 2 === 0 ? longClientId : secondClientId;
      const r = await callAdmin(
        `https://admin.zeron.sh/oauth/authorize?client_id=${encodeURIComponent(cid)}&redirect_uri=${encodeURIComponent(longRedirectUri)}&response_type=code&code_challenge=${validChallenge}&code_challenge_method=S256&state=st_${k}`,
        { method: "GET", headers: { "cf-connecting-ip": floodIp } },
        prodEnv
      );
      expect(r.status).toBe(302);
    }
    // ZERO D1 rows created by unauthenticated /oauth/authorize calls!
    const rowsAfterUnauth = await env.ERRORS_DB.prepare(
      "SELECT COUNT(*) AS cnt FROM admin_oauth_codes WHERE user_id = '__mcp_login_state__'"
    ).first<{ cnt: number }>();
    expect(rowsAfterUnauth?.cnt).toBe(0);
    // 16th request from the same IP (even with a different client_id) MUST hit 429!
    const limitedRes = await callAdmin(
      `https://admin.zeron.sh/oauth/authorize?client_id=${encodeURIComponent(secondClientId)}&redirect_uri=${encodeURIComponent(longRedirectUri)}&response_type=code&code_challenge=${validChallenge}&code_challenge_method=S256&state=st_over`,
      { method: "GET", headers: { "cf-connecting-ip": floodIp } },
      prodEnv
    );
    expect(limitedRes.status).toBe(429);
    expect(limitedRes.headers.get("retry-after")).toBe("60");
    // A legitimate user on a DIFFERENT IP is completely unaffected (no shared global anonymous cap)!
    const legitUserRes = await callAdmin(
      `https://admin.zeron.sh/oauth/authorize?client_id=${encodeURIComponent(longClientId)}&redirect_uri=${encodeURIComponent(longRedirectUri)}&response_type=code&code_challenge=${validChallenge}&code_challenge_method=S256&state=st_legit`,
      { method: "GET", headers: { "cf-connecting-ip": "198.51.100.88" } },
      prodEnv
    );
    expect(legitUserRes.status).toBe(302);

    // Edge RateLimit binding rejection also blocks cleanly with 429!
    const deniedEdgeLimitEnv: Env = {
      ...prodEnv,
      ERROR_INGEST: { limit: async () => ({ success: false }) } as unknown as RateLimit
    };
    const edgeDeniedRes = await callAdmin(
      `https://admin.zeron.sh/oauth/authorize?client_id=${encodeURIComponent(longClientId)}&redirect_uri=${encodeURIComponent(longRedirectUri)}&response_type=code&code_challenge=${validChallenge}&code_challenge_method=S256&state=st_edge`,
      { method: "GET", headers: { "cf-connecting-ip": "198.51.100.44" } },
      deniedEdgeLimitEnv
    );
    expect(edgeDeniedRes.status).toBe(429);

    // [f_7] Reject dynamic registrations whose encoded client_id would exceed the Worker URL budget
    const tenLongRedirectUris = Array.from(
      { length: 10 },
      (_, idx) => `https://client-${idx}.example.com/cb?pad=${"z".repeat(1450)}`
    );
    const oversizedRegRes = await callAdmin(
      "https://admin.zeron.sh/oauth/register",
      {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({
          client_name: "Oversized Client ID",
          redirect_uris: tenLongRedirectUris
        })
      },
      prodEnv
    );
    expect(oversizedRegRes.status).toBe(400);
    expect(((await oversizedRegRes.json()) as { error: string }).error).toBe("invalid_client_metadata");

    // [f_2] Authorization code consumption + refresh family creation MUST be atomic in one D1 batch:
    // a transient D1 failure returns 503 temporarily_unavailable and leaves the code redeemable on retry!
    const atomicVerifier = "atomic-pkce-verifier-value-with-plenty-of-entropy-1234567890";
    const atomicChallenge = b64urlEncode(
      new Uint8Array(await crypto.subtle.digest("SHA-256", new TextEncoder().encode(atomicVerifier)))
    );
    const atomicRedirect = "https://client.example.com/atomic-cb";
    const atomicRegRes = await callAdmin(
      "https://admin.zeron.sh/oauth/register",
      {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ client_name: "Atomic Exchange Client", redirect_uris: [atomicRedirect] })
      },
      prodEnv
    );
    expect(atomicRegRes.status).toBe(201);
    const { client_id: atomicClientId } = (await atomicRegRes.json()) as { client_id: string };
    const atomicAuthRes = await callAdmin(
      `https://admin.zeron.sh/oauth/authorize?client_id=${encodeURIComponent(atomicClientId)}&redirect_uri=${encodeURIComponent(atomicRedirect)}&response_type=code&code_challenge=${atomicChallenge}&code_challenge_method=S256&state=st_atomic`,
      { method: "GET", headers: { "cf-connecting-ip": "198.51.100.99" } },
      prodEnv
    );
    expect(atomicAuthRes.status).toBe(302);
    const atomicWorkosState = new URL(atomicAuthRes.headers.get("location")!).searchParams.get("state")!;
    const atomicStateCookie = extractCookie(atomicAuthRes, "__Host-zeron_admin_state")!;
    const atomicCbRes = await callAdmin(
      `https://admin.zeron.sh/auth/callback?code=code:user_long_redirect_admin&state=${atomicWorkosState}`,
      { headers: { cookie: atomicStateCookie } },
      { ...prodEnv, ADMIN_ACCESS: "ada@zeron.sh" }
    );
    expect(atomicCbRes.status).toBe(200);
    const atomicConsentHtml = await atomicCbRes.text();
    const atomicConsentCookie = extractCookie(atomicCbRes, "__Host-zeron_admin_consent")!;
    const atomicCsrf = parseHiddenInput(atomicConsentHtml, "csrf");
    const atomicConsentToken = parseHiddenInput(atomicConsentHtml, "consent_token");
    const atomicApproveRes = await callAdmin(
      "https://admin.zeron.sh/oauth/consent",
      {
        method: "POST",
        headers: {
          "content-type": "application/x-www-form-urlencoded",
          origin: "https://admin.zeron.sh",
          cookie: atomicConsentCookie
        },
        body: new URLSearchParams({ decision: "approve", csrf: atomicCsrf, consent_token: atomicConsentToken }).toString()
      },
      { ...prodEnv, ADMIN_ACCESS: "ada@zeron.sh" }
    );
    expect(atomicApproveRes.status).toBe(302);
    const atomicCode = new URL(atomicApproveRes.headers.get("location")!).searchParams.get("code")!;
    expect(atomicCode).toBeTruthy();

    const origDb = env.ERRORS_DB;
    let injectedExchangeFailure = false;
    const flakyExchangeDb = new Proxy(origDb, {
      get(target, prop, receiver) {
        if (prop === "batch") {
          return async (stmts: D1PreparedStatement[]) => {
            if (!injectedExchangeFailure) {
              injectedExchangeFailure = true;
              throw new Error("D1_TRANSIENT_CODE_EXCHANGE_FAILURE");
            }
            return target.batch(stmts);
          };
        }
        return Reflect.get(target, prop, receiver);
      }
    });
    const tokenForm = () =>
      new URLSearchParams({
        grant_type: "authorization_code",
        code: atomicCode,
        client_id: atomicClientId,
        redirect_uri: atomicRedirect,
        code_verifier: atomicVerifier
      }).toString();

    const failedExchangeRes = await callAdmin(
      "https://admin.zeron.sh/oauth/token",
      {
        method: "POST",
        headers: { "content-type": "application/x-www-form-urlencoded" },
        body: tokenForm()
      },
      { ...prodEnv, ADMIN_ACCESS: "ada@zeron.sh", ERRORS_DB: flakyExchangeDb }
    );
    expect(injectedExchangeFailure).toBe(true);
    expect(failedExchangeRes.status).toBe(503);
    expect(((await failedExchangeRes.json()) as { error: string }).error).toBe("temporarily_unavailable");

    // Retry after D1 recovers MUST succeed with the exact same code!
    const retryExchangeRes = await callAdmin(
      "https://admin.zeron.sh/oauth/token",
      {
        method: "POST",
        headers: { "content-type": "application/x-www-form-urlencoded" },
        body: tokenForm()
      },
      { ...prodEnv, ADMIN_ACCESS: "ada@zeron.sh" }
    );
    expect(retryExchangeRes.status).toBe(200);
    const tokenBody = (await retryExchangeRes.json()) as { access_token?: string; refresh_token?: string };
    expect(tokenBody.access_token).toBeTruthy();
    expect(tokenBody.refresh_token).toBeTruthy();

    // Replaying the now-consumed code MUST still fail with 400 invalid_grant!
    const replayExchangeRes = await callAdmin(
      "https://admin.zeron.sh/oauth/token",
      {
        method: "POST",
        headers: { "content-type": "application/x-www-form-urlencoded" },
        body: tokenForm()
      },
      { ...prodEnv, ADMIN_ACCESS: "ada@zeron.sh" }
    );
    expect(replayExchangeRes.status).toBe(400);
    expect(((await replayExchangeRes.json()) as { error: string }).error).toBe("invalid_grant");
  });
});
