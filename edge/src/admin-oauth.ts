/**
 * OAuth 2.1 + PKCE (S256) + Dynamic Client Registration (RFC 7591) +
 * Protected Resource Metadata (RFC 9728) broker for the Zeron Admin MCP
 * server (`https://admin.zeron.sh/mcp`).
 *
 * Delegates human sign-in to WorkOS AuthKit via the existing `/auth/callback`
 * redirect URI (zero extra WorkOS redirect URIs needed) and enforces
 * Cloudflare's live `ADMIN_ACCESS` allowlist on every MCP request and every
 * token refresh.
 */
import {
  adminAccessUsesOrgs,
  adminBearerMatches,
  b64urlEncode,
  constantTimeEqualStrings,
  errorPage,
  formatCookie,
  isAdminAllowed,
  MCP_CODE_PREFIX,
  MCP_CODE_TTL_SECONDS,
  mcpCallbackRedirect,
  randomToken,
  signCookiePayload,
  signingSecret,
  STATE_TTL_SECONDS,
  stateCookieName,
  verifyCookiePayload,
  WORKOS_AUTHORIZE_URL,
  type AdminAuthResult,
  type AdminMcpAuthCodePayload,
  type AdminMcpAuthState
} from "./admin-auth";
import type { Env } from "./env";
import { getUser, listOrgs, WorkOsAuthFailed } from "./workos";

const MCP_CLIENT_PREFIX = "zmc_";
const MCP_ACCESS_PREFIX = "zmat_";
const MCP_REFRESH_PREFIX = "zmrt_";

const ACCESS_TOKEN_TTL_SECONDS = 60 * 60; // 1 hour
const REFRESH_TOKEN_TTL_SECONDS = 30 * 24 * 60 * 60; // 30 days
const MAX_REDIRECT_URIS = 10;
const MAX_REDIRECT_URI_LENGTH = 2048;

const FORBIDDEN_REDIRECT_SCHEMES = new Set([
  "javascript:",
  "data:",
  "vbscript:",
  "file:",
  "blob:",
  "about:",
  "ftp:",
  "ws:",
  "wss:"
]);

const LOOPBACK_HOSTS = new Set(["127.0.0.1", "localhost", "[::1]", "::1"]);

interface McpClientPayload {
  readonly v: 1;
  readonly typ: "mcp_client";
  readonly redirectUris: readonly string[];
  readonly clientName: string;
  readonly iat: number;
}

interface McpAccessPayload {
  readonly v: 1;
  readonly typ: "mcp_access";
  readonly userId: string;
  readonly email: string;
  readonly name: string | null;
  readonly orgIds: readonly string[];
  readonly resource: string;
  readonly scope: string;
  readonly exp: number;
}

interface McpRefreshPayload {
  readonly v: 1;
  readonly typ: "mcp_refresh";
  readonly clientId: string;
  readonly userId: string;
  readonly email: string;
  readonly name: string | null;
  readonly orgIds: readonly string[];
  readonly resource: string;
  readonly scope: string;
  readonly exp: number;
}

const CORS_HEADERS: Record<string, string> = {
  "access-control-allow-origin": "*",
  "access-control-allow-methods": "GET, POST, OPTIONS",
  "access-control-allow-headers": "authorization, content-type, accept, mcp-protocol-version, mcp-session-id",
  "access-control-max-age": "86400"
};

const oauthJson = (value: unknown, status = 200, extraHeaders: HeadersInit = {}): Response => {
  const headers = new Headers({
    "content-type": "application/json; charset=utf-8",
    "cache-control": "no-store",
    pragma: "no-cache",
    ...CORS_HEADERS
  });
  for (const [k, v] of new Headers(extraHeaders).entries()) headers.set(k, v);
  return new Response(JSON.stringify(value), { status, headers });
};

const oauthError = (error: string, description: string, status = 400): Response =>
  oauthJson({ error, error_description: description }, status);

const normalizeResource = (value: string): string => value.trim().replace(/\/+$/, "");

export const mcpResourceUrl = (url: URL): string => `${url.origin}/mcp`;

const isAllowedResource = (requested: string | null | undefined, url: URL): string | undefined => {
  const canonical = mcpResourceUrl(url);
  if (!requested || !requested.trim()) return canonical;
  const norm = normalizeResource(requested);
  if (norm === canonical || norm === normalizeResource(url.origin)) return canonical;
  return undefined;
};

/** RFC 9728 `WWW-Authenticate` header for `/mcp` auth challenges. */
export const mcpWwwAuthenticate = (url: URL, error?: string, description?: string): string => {
  const parts = [
    `Bearer realm="zeron-admin"`,
    `resource_metadata="${url.origin}/.well-known/oauth-protected-resource/mcp"`
  ];
  if (error) parts.push(`error="${error.replace(/"/g, "")}"`);
  if (description) parts.push(`error_description="${description.replace(/"/g, "'")}"`);
  return parts.join(", ");
};

const isValidRedirectUri = (raw: string): boolean => {
  if (!raw || raw.length > MAX_REDIRECT_URI_LENGTH) return false;
  let parsed: URL;
  try {
    parsed = new URL(raw);
  } catch {
    return false;
  }
  if (parsed.username || parsed.password || parsed.hash) return false;
  const proto = parsed.protocol.toLowerCase();
  if (FORBIDDEN_REDIRECT_SCHEMES.has(proto)) return false;
  if (proto === "https:") return parsed.hostname.length > 0;
  if (proto === "http:") return LOOPBACK_HOSTS.has(parsed.hostname.toLowerCase());
  // Allow native desktop custom URI schemes (e.g. cursor://, vscode://, zeron://)
  // while blocking malformed or 1-char schemes.
  return /^[a-z][a-z0-9+.-]{2,31}:$/.test(proto) && parsed.hostname.length > 0;
};

const sha256B64Url = async (input: string): Promise<string> => {
  const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(input));
  return b64urlEncode(new Uint8Array(digest));
};

const parseTokenParams = async (request: Request): Promise<Record<string, string> | undefined> => {
  const ct = (request.headers.get("content-type") ?? "").toLowerCase();
  try {
    if (ct.includes("application/json")) {
      const body = (await request.json()) as Record<string, unknown>;
      if (!body || typeof body !== "object" || Array.isArray(body)) return undefined;
      const out: Record<string, string> = {};
      for (const [k, v] of Object.entries(body)) {
        if (typeof v === "string") out[k] = v;
      }
      return out;
    }
    const text = new TextDecoder().decode(await request.arrayBuffer());
    const params = new URLSearchParams(text);
    const out: Record<string, string> = {};
    for (const [k, v] of params.entries()) out[k] = v;
    return out;
  } catch {
    return undefined;
  }
};

const mintTokenPair = async (
  secret: string,
  identity: {
    readonly clientId: string;
    readonly userId: string;
    readonly email: string;
    readonly name: string | null;
    readonly orgIds: readonly string[];
    readonly resource: string;
    readonly scope: string;
  },
  nowMs: number
) => {
  const accessPayload: McpAccessPayload = {
    v: 1,
    typ: "mcp_access",
    userId: identity.userId,
    email: identity.email,
    name: identity.name,
    orgIds: identity.orgIds,
    resource: identity.resource,
    scope: identity.scope,
    exp: nowMs + ACCESS_TOKEN_TTL_SECONDS * 1000
  };
  const refreshPayload: McpRefreshPayload = {
    v: 1,
    typ: "mcp_refresh",
    clientId: identity.clientId,
    userId: identity.userId,
    email: identity.email,
    name: identity.name,
    orgIds: identity.orgIds,
    resource: identity.resource,
    scope: identity.scope,
    exp: nowMs + REFRESH_TOKEN_TTL_SECONDS * 1000
  };
  const [accessSig, refreshSig] = await Promise.all([
    signCookiePayload(secret, accessPayload),
    signCookiePayload(secret, refreshPayload)
  ]);
  return {
    access_token: `${MCP_ACCESS_PREFIX}${accessSig}`,
    token_type: "Bearer",
    expires_in: ACCESS_TOKEN_TTL_SECONDS,
    refresh_token: `${MCP_REFRESH_PREFIX}${refreshSig}`,
    scope: identity.scope
  };
};

/**
 * Authenticate an incoming `/mcp` request using strictly `Authorization: Bearer`.
 * Never accepts browser session cookies so `/mcp` has zero CSRF surface.
 * Re-checks live `env.ADMIN_ACCESS` on every request so revocations take effect immediately.
 */
export const resolveAdminMcpAuth = async (
  request: Request,
  env: Env,
  url: URL,
  nowMs = Date.now()
): Promise<AdminAuthResult> => {
  if (env.ADMIN_TOKEN && (await adminBearerMatches(request, env.ADMIN_TOKEN))) {
    return {
      ok: true,
      actor: { via: "token", userId: "admin-token", email: "operator@token", name: "Operator Token" }
    };
  }
  const header = request.headers.get("authorization") ?? "";
  const token = header.toLowerCase().startsWith("bearer ") ? header.slice(7).trim() : "";
  if (!token || !token.startsWith(MCP_ACCESS_PREFIX)) {
    return { ok: false, status: 401, reason: "unauthenticated" };
  }
  const secret = signingSecret(env);
  if (!secret) return { ok: false, status: 401, reason: "unauthenticated" };

  const payload = await verifyCookiePayload<McpAccessPayload>(secret, token.slice(MCP_ACCESS_PREFIX.length));
  if (
    !payload ||
    payload.v !== 1 ||
    payload.typ !== "mcp_access" ||
    typeof payload.exp !== "number" ||
    payload.exp <= nowMs ||
    normalizeResource(payload.resource) !== normalizeResource(mcpResourceUrl(url))
  ) {
    return { ok: false, status: 401, reason: "unauthenticated" };
  }
  if (!isAdminAllowed(env, payload)) {
    return {
      ok: false,
      status: 403,
      reason: "forbidden",
      email: payload.email,
      userId: payload.userId
    };
  }
  return {
    ok: true,
    actor: {
      via: "workos",
      userId: payload.userId,
      email: payload.email,
      name: payload.name
    }
  };
};

/** Handle OAuth 2.1 discovery, DCR, authorize, and token routes on the admin host. */
export const handleAdminOAuthRoute = async (
  request: Request,
  env: Env,
  url: URL,
  nowMs = Date.now()
): Promise<Response | undefined> => {
  const path = url.pathname;

  // CORS preflight for metadata, DCR, and token endpoints.
  if (
    request.method === "OPTIONS" &&
    (path.startsWith("/.well-known/oauth-") ||
      path === "/.well-known/openid-configuration" ||
      path === "/oauth/register" ||
      path === "/oauth/token")
  ) {
    return new Response(null, { status: 204, headers: CORS_HEADERS });
  }

  // RFC 9728 Protected Resource Metadata
  if (
    request.method === "GET" &&
    (path === "/.well-known/oauth-protected-resource" || path === "/.well-known/oauth-protected-resource/mcp")
  ) {
    return oauthJson({
      resource: mcpResourceUrl(url),
      authorization_servers: [url.origin],
      bearer_methods_supported: ["header"],
      scopes_supported: ["admin"]
    });
  }

  // RFC 8414 Authorization Server Metadata (+ OpenID fallback)
  if (
    request.method === "GET" &&
    (path === "/.well-known/oauth-authorization-server" ||
      path === "/.well-known/oauth-authorization-server/mcp" ||
      path === "/.well-known/openid-configuration")
  ) {
    return oauthJson({
      issuer: url.origin,
      authorization_endpoint: `${url.origin}/oauth/authorize`,
      token_endpoint: `${url.origin}/oauth/token`,
      registration_endpoint: `${url.origin}/oauth/register`,
      response_types_supported: ["code"],
      grant_types_supported: ["authorization_code", "refresh_token"],
      code_challenge_methods_supported: ["S256"],
      token_endpoint_auth_methods_supported: ["none"],
      scopes_supported: ["admin"]
    });
  }

  // RFC 7591 Dynamic Client Registration (stateless HMAC-signed client_id)
  if (path === "/oauth/register") {
    if (request.method !== "POST") return oauthError("invalid_request", "POST required", 405);
    const secret = signingSecret(env);
    if (!secret) {
      return oauthError("server_error", "Admin auth secret is not configured on this Worker.", 503);
    }
    let body: {
      client_name?: unknown;
      redirect_uris?: unknown;
      token_endpoint_auth_method?: unknown;
    };
    try {
      body = (await request.json()) as typeof body;
    } catch {
      return oauthError("invalid_client_metadata", "Request body must be valid JSON.");
    }
    if (!body || typeof body !== "object" || Array.isArray(body)) {
      return oauthError("invalid_client_metadata", "Request body must be a JSON object.");
    }
    if (!Array.isArray(body.redirect_uris) || body.redirect_uris.length === 0 || body.redirect_uris.length > MAX_REDIRECT_URIS) {
      return oauthError("invalid_redirect_uri", "redirect_uris must be a non-empty array of up to 10 URIs.");
    }
    const redirectUris: string[] = [];
    for (const raw of body.redirect_uris) {
      if (typeof raw !== "string" || !isValidRedirectUri(raw)) {
        return oauthError(
          "invalid_redirect_uri",
          "Each redirect_uri must be https://, loopback http://, or a valid desktop app URI scheme without credentials or fragments."
        );
      }
      if (!redirectUris.includes(raw)) redirectUris.push(raw);
    }
    if (body.token_endpoint_auth_method !== undefined && body.token_endpoint_auth_method !== "none") {
      return oauthError("invalid_client_metadata", "Only public PKCE clients (token_endpoint_auth_method=none) are supported.");
    }
    const clientName =
      typeof body.client_name === "string" && body.client_name.trim()
        ? body.client_name.trim().slice(0, 128)
        : "MCP Client";
    const iat = Math.floor(nowMs / 1000);
    const payload: McpClientPayload = {
      v: 1,
      typ: "mcp_client",
      redirectUris,
      clientName,
      iat
    };
    const clientId = `${MCP_CLIENT_PREFIX}${await signCookiePayload(secret, payload)}`;
    return oauthJson(
      {
        client_id: clientId,
        client_id_issued_at: iat,
        client_name: clientName,
        redirect_uris: redirectUris,
        grant_types: ["authorization_code", "refresh_token"],
        response_types: ["code"],
        token_endpoint_auth_method: "none"
      },
      201
    );
  }

  // OAuth 2.1 Authorization Endpoint → brokers through WorkOS AuthKit + /auth/callback
  if (path === "/oauth/authorize" && request.method === "GET") {
    const secret = signingSecret(env);
    if (!secret) {
      return errorPage("Admin auth not configured", "Set WORKOS_API_KEY and ADMIN_ACCESS on the Cloudflare Worker.", 503);
    }

    const clientId = url.searchParams.get("client_id")?.trim() ?? "";
    const redirectUri = url.searchParams.get("redirect_uri")?.trim() ?? "";
    if (!clientId.startsWith(MCP_CLIENT_PREFIX)) {
      return errorPage("Invalid OAuth client", "Unknown or unsigned client_id. Register via /oauth/register first.", 400);
    }
    const client = await verifyCookiePayload<McpClientPayload>(secret, clientId.slice(MCP_CLIENT_PREFIX.length));
    if (!client || client.v !== 1 || client.typ !== "mcp_client") {
      return errorPage("Invalid OAuth client", "The client_id signature is invalid.", 400);
    }
    if (!redirectUri || !client.redirectUris.includes(redirectUri)) {
      return errorPage("Invalid redirect_uri", "The redirect_uri does not match this registered client.", 400);
    }

    const clientState = url.searchParams.get("state") ?? "";
    const responseType = url.searchParams.get("response_type");
    if (responseType !== "code") {
      return mcpCallbackRedirect(
        redirectUri,
        { error: "unsupported_response_type", error_description: "Only response_type=code is supported.", state: clientState },
        url,
        false
      );
    }

    const codeChallenge = url.searchParams.get("code_challenge")?.trim() ?? "";
    const codeChallengeMethod = url.searchParams.get("code_challenge_method")?.trim() ?? "";
    if (codeChallengeMethod !== "S256" || !/^[A-Za-z0-9_-]{43,128}$/.test(codeChallenge)) {
      return mcpCallbackRedirect(
        redirectUri,
        {
          error: "invalid_request",
          error_description: "PKCE with code_challenge_method=S256 is required.",
          state: clientState
        },
        url,
        false
      );
    }

    const resource = isAllowedResource(url.searchParams.get("resource"), url);
    if (!resource) {
      return mcpCallbackRedirect(
        redirectUri,
        { error: "invalid_target", error_description: `resource must be ${mcpResourceUrl(url)}`, state: clientState },
        url,
        false
      );
    }

    const requestedScope = url.searchParams.get("scope")?.trim() || "admin";
    const scope = requestedScope
      .split(/\s+/)
      .filter((s) => s === "admin")
      .join(" ") || "admin";

    // Local dev convenience when AUTH_MODE=dev and WORKOS_API_KEY is unset.
    if (env.AUTH_MODE === "dev" && !env.WORKOS_API_KEY) {
      const email = url.searchParams.get("email")?.trim() || "dev@zeron.sh";
      const userId = url.searchParams.get("userId")?.trim() || "user_dev_admin";
      const orgId = url.searchParams.get("orgId")?.trim();
      const orgIds = orgId ? [orgId] : [];
      if (!isAdminAllowed(env, { userId, email, orgIds })) {
        return mcpCallbackRedirect(
          redirectUri,
          {
            error: "access_denied",
            error_description: `Dev account ${email} is not listed in ADMIN_ACCESS.`,
            state: clientState
          },
          url,
          false
        );
      }
      const codePayload: AdminMcpAuthCodePayload = {
        v: 1,
        typ: "mcp_code",
        clientId,
        redirectUri,
        codeChallenge,
        resource,
        scope,
        userId,
        email,
        name: "Dev Admin",
        orgIds,
        exp: nowMs + MCP_CODE_TTL_SECONDS * 1000
      };
      const signedCode = `${MCP_CODE_PREFIX}${await signCookiePayload(secret, codePayload)}`;
      return mcpCallbackRedirect(redirectUri, { code: signedCode, state: clientState }, url, false);
    }

    if (!env.WORKOS_API_KEY || !env.WORKOS_CLIENT_ID) {
      return errorPage("WorkOS not configured", "WORKOS_CLIENT_ID and WORKOS_API_KEY must be configured on the Worker.", 503);
    }

    const workosState = randomToken(24);
    const mcpState: AdminMcpAuthState = {
      clientId,
      redirectUri,
      clientState,
      codeChallenge,
      resource,
      scope
    };
    const stateCookie = await signCookiePayload(secret, {
      state: workosState,
      exp: nowMs + STATE_TTL_SECONDS * 1000,
      mcp: mcpState
    });
    const authorize = new URL(WORKOS_AUTHORIZE_URL);
    authorize.searchParams.set("response_type", "code");
    authorize.searchParams.set("client_id", env.WORKOS_CLIENT_ID);
    authorize.searchParams.set("redirect_uri", `${url.origin}/auth/callback`);
    authorize.searchParams.set("provider", "authkit");
    authorize.searchParams.set("state", workosState);

    const headers = new Headers({ location: authorize.toString(), "cache-control": "no-store" });
    headers.append("set-cookie", formatCookie(stateCookieName(url), stateCookie, url, STATE_TTL_SECONDS));
    return new Response(null, { status: 302, headers });
  }

  // OAuth 2.1 Token Endpoint (authorization_code + refresh_token)
  if (path === "/oauth/token") {
    if (request.method !== "POST") return oauthError("invalid_request", "POST required", 405);
    const secret = signingSecret(env);
    if (!secret) {
      return oauthError("server_error", "Admin auth secret is not configured on this Worker.", 503);
    }
    const params = await parseTokenParams(request);
    if (!params) {
      return oauthError("invalid_request", "Could not parse token request body.");
    }

    const grantType = params.grant_type ?? "";
    if (grantType === "authorization_code") {
      const code = params.code ?? "";
      const redirectUri = params.redirect_uri ?? "";
      const clientId = params.client_id ?? "";
      const codeVerifier = params.code_verifier ?? "";
      if (!code.startsWith(MCP_CODE_PREFIX) || !redirectUri || !clientId || !codeVerifier) {
        return oauthError("invalid_request", "code, redirect_uri, client_id, and code_verifier are required.");
      }
      if (!/^[A-Za-z0-9\-._~]{43,128}$/.test(codeVerifier)) {
        return oauthError("invalid_grant", "Invalid PKCE code_verifier format.");
      }
      const payload = await verifyCookiePayload<AdminMcpAuthCodePayload>(secret, code.slice(MCP_CODE_PREFIX.length));
      if (!payload || payload.v !== 1 || payload.typ !== "mcp_code" || typeof payload.exp !== "number" || payload.exp <= nowMs) {
        return oauthError("invalid_grant", "Authorization code is invalid or expired.");
      }
      if (payload.clientId !== clientId || payload.redirectUri !== redirectUri) {
        return oauthError("invalid_grant", "client_id or redirect_uri mismatch.");
      }
      if (params.resource && normalizeResource(params.resource) !== normalizeResource(payload.resource)) {
        return oauthError("invalid_target", "resource does not match the authorized target.");
      }
      const computedChallenge = await sha256B64Url(codeVerifier);
      if (!(await constantTimeEqualStrings(computedChallenge, payload.codeChallenge))) {
        return oauthError("invalid_grant", "PKCE code_verifier verification failed.");
      }
      if (!isAdminAllowed(env, payload)) {
        return oauthError("invalid_grant", "Admin access has been revoked.");
      }

      return oauthJson(await mintTokenPair(secret, payload, nowMs));
    }

    if (grantType === "refresh_token") {
      const refreshToken = params.refresh_token ?? "";
      if (!refreshToken.startsWith(MCP_REFRESH_PREFIX)) {
        return oauthError("invalid_grant", "Invalid refresh_token.");
      }
      const payload = await verifyCookiePayload<McpRefreshPayload>(secret, refreshToken.slice(MCP_REFRESH_PREFIX.length));
      if (
        !payload ||
        payload.v !== 1 ||
        payload.typ !== "mcp_refresh" ||
        typeof payload.exp !== "number" ||
        payload.exp <= nowMs
      ) {
        return oauthError("invalid_grant", "Refresh token is invalid or expired.");
      }
      if (params.client_id && params.client_id !== payload.clientId) {
        return oauthError("invalid_grant", "client_id mismatch.");
      }
      if (params.resource && normalizeResource(params.resource) !== normalizeResource(payload.resource)) {
        return oauthError("invalid_target", "resource does not match the authorized target.");
      }

      let email = payload.email;
      let name = payload.name;
      let orgIds = payload.orgIds;

      // Re-verify live WorkOS account + org memberships when WorkOS is configured.
      if (env.WORKOS_API_KEY) {
        try {
          const profile = await getUser(env.WORKOS_API_KEY, payload.userId);
          email = profile.email;
          name = [profile.first_name, profile.last_name].filter(Boolean).join(" ").trim() || null;
        } catch (e) {
          if (e instanceof WorkOsAuthFailed && e.status === 404) {
            return oauthError("invalid_grant", "WorkOS account no longer exists.");
          }
          return oauthError("temporarily_unavailable", "Could not verify account with WorkOS.", 503);
        }
        if (adminAccessUsesOrgs(env.ADMIN_ACCESS)) {
          try {
            const orgs = await listOrgs(env.WORKOS_API_KEY, payload.userId);
            orgIds = orgs.map((o) => o.organizationId);
          } catch {
            return oauthError("temporarily_unavailable", "Could not verify WorkOS organization memberships.", 503);
          }
        }
      }

      if (!isAdminAllowed(env, { userId: payload.userId, email, orgIds })) {
        return oauthError("invalid_grant", "Admin access has been revoked.");
      }

      return oauthJson(
        await mintTokenPair(
          secret,
          {
            clientId: payload.clientId,
            userId: payload.userId,
            email,
            name,
            orgIds,
            resource: payload.resource,
            scope: payload.scope
          },
          nowMs
        )
      );
    }

    return oauthError("unsupported_grant_type", `Unsupported grant_type: ${grantType || "(empty)"}`);
  }

  return undefined;
};
