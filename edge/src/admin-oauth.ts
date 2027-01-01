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
  clearCookie,
  consentCookieName,
  constantTimeEqualStrings,
  errorPage,
  formatCookie,
  GENERIC_UNAUTHORIZED_OAUTH_DESC,
  isAdminAllowed,
  MCP_CODE_PREFIX,
  MCP_CODE_TTL_SECONDS,
  mcpCallbackRedirect,
  parseCookies,
  randomToken,
  renderMcpConsentResponse,
  sessionCookieName,
  signCookiePayload,
  signingSecret,
  STATE_TTL_SECONDS,
  stateCookieName,
  verifyAdminAllowedLive,
  verifyCookiePayload,
  WORKOS_AUTHORIZE_URL,
  type AdminAuthResult,
  type AdminMcpAuthCodePayload,
  type AdminMcpAuthState,
  type AdminMcpConsentPayload,
  type AdminSession
} from "./admin-auth";
import { openAdminSecret, sealAdminSecret } from "./admin-crypto";
import { AdminSchemaNotReadyError, assertAdminHardeningSchemaReady } from "./admin-schema";
import type { Env } from "./env";
import { getUser, listOrgs, WorkOsAuthFailed } from "./workos";

const MCP_CLIENT_PREFIX = "zmc_";
const MCP_ACCESS_PREFIX = "zmat_";
const MCP_REFRESH_PREFIX = "zmrt_";

const ACCESS_TOKEN_TTL_SECONDS = 60 * 60; // 1 hour
const REFRESH_TOKEN_TTL_SECONDS = 30 * 24 * 60 * 60; // 30 days
const MAX_REDIRECT_URIS = 10;
const MAX_REDIRECT_URI_LENGTH = 2048;
const MAX_MCP_CLIENT_ID_LENGTH = 8192;
const MAX_CLIENT_STATE_LENGTH = 256;
const MAX_OAUTH_STATE_COOKIE_BYTES = 4096;
const OAUTH_UNAUTH_RATE_WINDOW_MS = 60_000;
const OAUTH_UNAUTH_RATE_MAX_PER_IP = 15;
const OAUTH_UNAUTH_RATE_MAX_BUCKETS = 2_000;

interface LocalRateBucket {
  windowStart: number;
  count: number;
}
const unauthOauthStateRateBuckets = new Map<string, LocalRateBucket>();

const extractOauthCallerKey = (request: Request): string => {
  const cfIp = request.headers.get("cf-connecting-ip")?.trim();
  if (cfIp) return cfIp.slice(0, 96);
  const xff = request.headers.get("x-forwarded-for")?.split(",")[0]?.trim();
  if (xff) return xff.slice(0, 96);
  return "unknown";
};

const checkUnauthOauthStateRateLimit = async (
  request: Request,
  env: Env,
  nowMs: number
): Promise<boolean> => {
  const callerKey = extractOauthCallerKey(request);
  // 1) Cloudflare edge rate limiter (per caller IP, independent of registered client_id).
  if (env.ERROR_INGEST) {
    const edgeLimit = await env.ERROR_INGEST.limit({ key: `mcp-oauth-auth:${callerKey}` }).catch(() => ({
      success: true
    }));
    if (!edgeLimit.success) {
      return false;
    }
  }
  // 2) Tighter bounded per-isolate caller-IP window cap before any D1 write.
  if (unauthOauthStateRateBuckets.size >= OAUTH_UNAUTH_RATE_MAX_BUCKETS) {
    for (const [key, bucket] of unauthOauthStateRateBuckets) {
      if (nowMs - bucket.windowStart >= OAUTH_UNAUTH_RATE_WINDOW_MS) {
        unauthOauthStateRateBuckets.delete(key);
      }
      if (unauthOauthStateRateBuckets.size < OAUTH_UNAUTH_RATE_MAX_BUCKETS) break;
    }
    if (unauthOauthStateRateBuckets.size >= OAUTH_UNAUTH_RATE_MAX_BUCKETS) {
      const oldestKey = unauthOauthStateRateBuckets.keys().next().value;
      if (oldestKey !== undefined) unauthOauthStateRateBuckets.delete(oldestKey);
    }
  }
  const existing = unauthOauthStateRateBuckets.get(callerKey);
  if (!existing || nowMs - existing.windowStart >= OAUTH_UNAUTH_RATE_WINDOW_MS) {
    unauthOauthStateRateBuckets.set(callerKey, { windowStart: nowMs, count: 1 });
    return true;
  }
  if (existing.count >= OAUTH_UNAUTH_RATE_MAX_PER_IP) {
    return false;
  }
  existing.count += 1;
  return true;
};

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
  readonly familyId: string;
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
  readonly jti: string;
  readonly familyId: string;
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

/**
 * Compact collision-resistant client identifier key (`cid_<sha256>`, 47 bytes) so huge signed
 * DCR `client_id` blobs never bloat cookies, consent forms, or OAuth tokens.
 */
const canonicalClientIdKey = async (rawClientId: string): Promise<string> =>
  `cid_${await sha256B64Url(rawClientId)}`;

const MAX_OAUTH_TOKEN_BODY_BYTES = 16 * 1024;
const MAX_OAUTH_CONSENT_BODY_BYTES = 64 * 1024;

const readBoundedRequestBytes = async (
  request: Request,
  maxBytes: number
): Promise<{ readonly ok: true; readonly bytes: Uint8Array } | { readonly ok: false; readonly tooLarge: boolean }> => {
  const clHeader = request.headers.get("content-length");
  if (clHeader !== null) {
    const declared = Number(clHeader.trim());
    if (Number.isFinite(declared) && declared > maxBytes) {
      return { ok: false, tooLarge: true };
    }
  }
  if (!request.body) {
    return { ok: true, bytes: new Uint8Array(0) };
  }
  const reader = request.body.getReader();
  const chunks: Uint8Array[] = [];
  let total = 0;
  try {
    while (true) {
      const { done, value } = await reader.read();
      if (done) break;
      if (!value || value.byteLength === 0) continue;
      total += value.byteLength;
      if (total > maxBytes) {
        await reader.cancel().catch(() => undefined);
        return { ok: false, tooLarge: true };
      }
      chunks.push(value);
    }
  } catch {
    return { ok: false, tooLarge: false };
  }
  const merged = new Uint8Array(total);
  let offset = 0;
  for (const chunk of chunks) {
    merged.set(chunk, offset);
    offset += chunk.byteLength;
  }
  return { ok: true, bytes: merged };
};

const parseTokenParams = async (
  request: Request,
  maxBytes = MAX_OAUTH_TOKEN_BODY_BYTES
): Promise<
  | { readonly ok: true; readonly params: Record<string, string> }
  | { readonly ok: false; readonly tooLarge: boolean }
> => {
  const ct = (request.headers.get("content-type") ?? "").toLowerCase();
  const bounded = await readBoundedRequestBytes(request, maxBytes);
  if (!bounded.ok) return bounded;
  try {
    const text = new TextDecoder("utf-8", { fatal: true, ignoreBOM: false }).decode(bounded.bytes);
    if (ct.includes("application/json")) {
      const body = JSON.parse(text) as Record<string, unknown>;
      if (!body || typeof body !== "object" || Array.isArray(body)) {
        return { ok: false, tooLarge: false };
      }
      const out: Record<string, string> = {};
      for (const [k, v] of Object.entries(body)) {
        if (typeof v === "string") out[k] = v;
      }
      return { ok: true, params: out };
    }
    const params = new URLSearchParams(text);
    const out: Record<string, string> = {};
    for (const [k, v] of params.entries()) out[k] = v;
    return { ok: true, params: out };
  } catch {
    return { ok: false, tooLarge: false };
  }
};

const mintTokenPair = async (
  secret: string,
  identity: {
    readonly familyId: string;
    readonly refreshJti: string;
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
    familyId: identity.familyId,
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
    jti: identity.refreshJti,
    familyId: identity.familyId,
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
    signCookiePayload(secret, accessPayload, "mcp_access"),
    signCookiePayload(secret, refreshPayload, "mcp_refresh")
  ]);
  return {
    access_token: `${MCP_ACCESS_PREFIX}${accessSig}`,
    token_type: "Bearer",
    expires_in: ACCESS_TOKEN_TTL_SECONDS,
    refresh_token: `${MCP_REFRESH_PREFIX}${refreshSig}`,
    scope: identity.scope
  };
};

const revokeRefreshFamily = async (
  db: D1Database,
  familyId: string,
  nowMs: number,
  clientId = "",
  userId = ""
): Promise<void> => {
  await db.batch([
    db
      .prepare(
        `INSERT INTO admin_oauth_refresh_families (family_id, client_id, user_id, revoked_at, created_at)
         VALUES (?1, ?2, ?3, ?4, ?4)
         ON CONFLICT(family_id) DO UPDATE SET
           revoked_at = COALESCE(admin_oauth_refresh_families.revoked_at, excluded.revoked_at)`
      )
      .bind(familyId, clientId, userId, nowMs),
    db
      .prepare(
        `UPDATE admin_oauth_refresh_tokens
         SET revoked_at = ?1
         WHERE family_id = ?2 AND revoked_at IS NULL`
      )
      .bind(nowMs, familyId)
  ]);
};

/**
 * Authenticate an incoming `/mcp` request using strictly `Authorization: Bearer`.
 * Never accepts browser session cookies so `/mcp` has zero CSRF surface.
 * Re-checks live `env.ADMIN_ACCESS` (including live WorkOS org memberships) and
 * token family revocation on every request so revocations take effect immediately.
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
      actor: { via: "token", userId: "admin-token", email: "operator@token", name: "Operator Token", superadmin: false }
    };
  }
  const header = request.headers.get("authorization") ?? "";
  const token = header.toLowerCase().startsWith("bearer ") ? header.slice(7).trim() : "";
  if (!token || !token.startsWith(MCP_ACCESS_PREFIX)) {
    return { ok: false, status: 401, reason: "unauthenticated" };
  }
  const secret = signingSecret(env);
  if (!secret) return { ok: false, status: 401, reason: "unauthenticated" };

  const payload = await verifyCookiePayload<McpAccessPayload>(
    secret,
    token.slice(MCP_ACCESS_PREFIX.length),
    "mcp_access"
  );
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

  // Require authoritative D1 revocation check before accepting any OAuth-issued MCP access token.
  // Fail closed with 503 if D1 is unavailable or the revocation lookup fails.
  if (!payload.familyId) {
    return { ok: false, status: 401, reason: "unauthenticated" };
  }
  if (!env.ERRORS_DB) {
    return { ok: false, status: 503, reason: "upstream_unavailable" };
  }
  let revoked: { revoked: number } | null;
  try {
    await assertAdminHardeningSchemaReady(env.ERRORS_DB);
    revoked = await env.ERRORS_DB.prepare(
      `SELECT 1 AS revoked FROM admin_oauth_refresh_families
       WHERE family_id = ?1 AND revoked_at IS NOT NULL
       UNION ALL
       SELECT 1 AS revoked FROM admin_oauth_refresh_tokens
       WHERE family_id = ?1 AND revoked_at IS NOT NULL
       LIMIT 1`
    )
      .bind(payload.familyId)
      .first<{ revoked: number }>();
  } catch (err) {
    console.error("admin/oauth: token revocation check failed", err instanceof Error ? err.message : String(err));
    return { ok: false, status: 503, reason: "upstream_unavailable" };
  }
  if (revoked) {
    return { ok: false, status: 401, reason: "unauthenticated" };
  }

  const access = await verifyAdminAllowedLive(env, payload);
  if (!access.allowed) {
    return {
      ok: false,
      status: access.status,
      reason: access.reason,
      email: payload.email,
      userId: payload.userId
    };
  }

  return {
    ok: true,
    actor: {
      via: "workos",
      userId: payload.userId,
      email: access.email,
      name: access.name,
      canGrantCredits: access.superadmin,
      // MCP access tokens never carry account-deletion rights, even for a superadmin.
      superadmin: false
    }
  };
};

/** Handle OAuth 2.1 discovery, DCR, authorize, consent, and token routes on the admin host. */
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
    const bounded = await readBoundedRequestBytes(request, MAX_OAUTH_TOKEN_BODY_BYTES);
    if (!bounded.ok) {
      if (bounded.tooLarge) {
        return oauthError("invalid_client_metadata", "Registration payload exceeds maximum allowed size.", 413);
      }
      return oauthError("invalid_client_metadata", "Request body could not be read.");
    }
    try {
      const text = new TextDecoder("utf-8", { fatal: true, ignoreBOM: false }).decode(bounded.bytes);
      body = JSON.parse(text) as typeof body;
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
    const clientId = `${MCP_CLIENT_PREFIX}${await signCookiePayload(secret, payload, "mcp_client")}`;
    if (clientId.length > MAX_MCP_CLIENT_ID_LENGTH) {
      return oauthError(
        "invalid_client_metadata",
        "Registered client metadata produces a client_id that exceeds the maximum supported URL budget; reduce the number or length of redirect_uris."
      );
    }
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

  // OAuth 2.1 Authorization Endpoint → brokers through WorkOS AuthKit + /auth/callback + interactive consent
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
    const client = await verifyCookiePayload<McpClientPayload>(
      secret,
      clientId.slice(MCP_CLIENT_PREFIX.length),
      "mcp_client"
    );
    if (!client || client.v !== 1 || client.typ !== "mcp_client") {
      return errorPage("Invalid OAuth client", "The client_id signature is invalid.", 400);
    }
    if (!redirectUri || !client.redirectUris.includes(redirectUri)) {
      return errorPage("Invalid redirect_uri", "The redirect_uri does not match this registered client.", 400);
    }

    // Dynamically registered clients are unverified before WorkOS sign-in and explicit consent,
    // so render pre-consent OAuth protocol errors locally rather than redirecting visitors from
    // the trusted admin origin to an unverified external callback URL.
    const clientState = url.searchParams.get("state") ?? "";
    if (clientState.length > MAX_CLIENT_STATE_LENGTH) {
      return errorPage(
        "Invalid state parameter",
        `OAuth state parameter exceeds maximum length of ${MAX_CLIENT_STATE_LENGTH} characters.`,
        400
      );
    }
    const responseType = url.searchParams.get("response_type");
    if (responseType !== "code") {
      return errorPage("Unsupported response_type", "Only response_type=code is supported.", 400);
    }

    const codeChallenge = url.searchParams.get("code_challenge")?.trim() ?? "";
    const codeChallengeMethod = url.searchParams.get("code_challenge_method")?.trim() ?? "";
    if (codeChallengeMethod !== "S256" || !/^[A-Za-z0-9_-]{43,128}$/.test(codeChallenge)) {
      return errorPage("Invalid PKCE request", "PKCE with code_challenge_method=S256 is required.", 400);
    }

    const resource = isAllowedResource(url.searchParams.get("resource"), url);
    if (!resource) {
      return errorPage("Invalid resource", `resource must be ${mcpResourceUrl(url)}`, 400);
    }

    const rawScope = url.searchParams.get("scope");
    let scope = "admin";
    if (rawScope !== null && rawScope.trim() !== "") {
      const requestedScopes = rawScope.trim().split(/\s+/).filter(Boolean);
      const unsupported = requestedScopes.filter((s) => s !== "admin");
      if (unsupported.length > 0) {
        return errorPage(
          "Invalid OAuth scope",
          `Unsupported scope(s): ${unsupported.join(", ")}. Only the 'admin' scope is supported.`,
          400
        );
      }
      scope = "admin";
    }

    const clientIdKey = await canonicalClientIdKey(clientId);
    const mcpState: AdminMcpAuthState = {
      clientId: clientIdKey,
      clientName: client.clientName,
      redirectUri,
      clientState,
      codeChallenge,
      resource,
      scope
    };

    // Local dev convenience when AUTH_MODE=dev and WORKOS_API_KEY is unset.
    // Still renders interactive consent before issuing an authorization code.
    if (env.AUTH_MODE === "dev" && !env.WORKOS_API_KEY) {
      const email = url.searchParams.get("email")?.trim() || "dev@zeron.sh";
      const userId = url.searchParams.get("userId")?.trim() || "user_dev_admin";
      const orgId = url.searchParams.get("orgId")?.trim();
      const orgIds = orgId ? [orgId] : [];
      if (!isAdminAllowed(env, { userId, email, emailVerified: true, orgIds })) {
        return mcpCallbackRedirect(
          redirectUri,
          {
            error: "access_denied",
            error_description: GENERIC_UNAUTHORIZED_OAUTH_DESC,
            state: clientState
          },
          url,
          false
        );
      }
      return renderMcpConsentResponse(
        secret,
        url,
        mcpState,
        { userId, email, name: "Dev Admin", orgIds },
        nowMs,
        false
      );
    }

    if (!env.WORKOS_API_KEY || !env.WORKOS_CLIENT_ID) {
      return errorPage("WorkOS not configured", "WORKOS_CLIENT_ID and WORKOS_API_KEY must be configured on the Worker.", 503);
    }

    // If the browser already holds a valid, live-verified Zeron Admin session cookie,
    // re-check the live WorkOS user profile + allowlist before skipping to interactive consent.
    const existingCookies = parseCookies(request.headers.get("cookie"));
    const existingSession = await verifyCookiePayload<AdminSession>(
      secret,
      existingCookies[sessionCookieName(url)],
      "admin_session"
    );
    if (
      existingSession &&
      existingSession.v === 1 &&
      existingSession.typ === "admin_session" &&
      typeof existingSession.exp === "number" &&
      existingSession.exp > nowMs
    ) {
      const liveAccess = await verifyAdminAllowedLive(env, existingSession);
      if (!liveAccess.allowed && liveAccess.status === 503) {
        return errorPage(
          "Unable to verify admin access",
          "Could not reach WorkOS to verify your account status. Please retry in a moment.",
          503,
          "",
          {},
          { href: "/", label: "Return to Zeron Admin" }
        );
      }
      if (liveAccess.allowed) {
        return renderMcpConsentResponse(
          secret,
          url,
          mcpState,
          {
            userId: existingSession.userId,
            email: liveAccess.email,
            name: liveAccess.name,
            orgIds: liveAccess.orgIds
          },
          nowMs,
          false
        );
      }
    }

    // Rate-limit unauthenticated OAuth authorization starts per caller IP.
    if (!(await checkUnauthOauthStateRateLimit(request, env, nowMs))) {
      return errorPage(
        "Too many sign-in attempts",
        "Too many authorization requests from this network. Wait a minute and try again.",
        429,
        "",
        { "retry-after": "60" }
      );
    }

    // Carry the pending MCP authorization request in a size-bounded, HMAC-authenticated browser
    // cookie bound to `workosState` with ZERO D1 writes before WorkOS authentication succeeds, so
    // anonymous callers can neither exhaust D1 capacity nor lock out legitimate admin sign-ins.
    const workosState = randomToken(24);
    const stateCookie = await signCookiePayload(
      secret,
      {
        state: workosState,
        exp: nowMs + STATE_TTL_SECONDS * 1000,
        mcp: mcpState
      },
      "admin_state"
    );
    const setCookieHeader = formatCookie(stateCookieName(url), stateCookie, url, STATE_TTL_SECONDS);
    if (new TextEncoder().encode(setCookieHeader).byteLength > MAX_OAUTH_STATE_COOKIE_BYTES) {
      return errorPage(
        "Authorization request too large",
        "The OAuth authorization parameters exceed the maximum supported cookie size.",
        400
      );
    }
    const authorize = new URL(WORKOS_AUTHORIZE_URL);
    authorize.searchParams.set("response_type", "code");
    authorize.searchParams.set("client_id", env.WORKOS_CLIENT_ID);
    authorize.searchParams.set("redirect_uri", `${url.origin}/auth/callback`);
    authorize.searchParams.set("provider", "authkit");
    authorize.searchParams.set("state", workosState);

    const headers = new Headers({ location: authorize.toString(), "cache-control": "no-store" });
    headers.append("set-cookie", setCookieHeader);
    return new Response(null, { status: 302, headers });
  }

  // OAuth 2.1 Interactive Consent Submission
  if (path === "/oauth/consent" && request.method === "POST") {
    const secret = signingSecret(env);
    if (!secret) {
      return errorPage("Admin auth not configured", "Admin auth secret is not configured on this Worker.", 503);
    }
    const clearConsentHeader = clearCookie(consentCookieName(url), url);
    const origin = request.headers.get("origin");
    const secFetchSite = request.headers.get("sec-fetch-site");
    if (secFetchSite && secFetchSite !== "same-origin") {
      // Do NOT emit Set-Cookie on cross-site rejections so an unrelated origin cannot clear
      // an admin's active consent cookie via a top-level cross-site POST navigation.
      return errorPage(
        "Cross-site request blocked",
        "Consent form must be submitted directly from Zeron Admin.",
        403,
        "",
        {},
        { href: "/", label: "Return to Zeron Admin" }
      );
    }
    const originValid =
      !origin ||
      origin === url.origin ||
      (origin === "null" && secFetchSite === "same-origin");
    if (!originValid) {
      return errorPage(
        "Invalid request origin",
        "Consent form must be submitted from Zeron Admin.",
        403,
        "",
        {},
        { href: "/", label: "Return to Zeron Admin" }
      );
    }

    const parsed = await parseTokenParams(request, MAX_OAUTH_CONSENT_BODY_BYTES);
    if (!parsed.ok && parsed.tooLarge) {
      return errorPage(
        "Request too large",
        "Consent submission exceeded maximum allowed size.",
        413,
        "",
        {},
        { href: "/", label: "Return to Zeron Admin" }
      );
    }
    const params = parsed.ok ? parsed.params : undefined;
    const cookies = parseCookies(request.headers.get("cookie"));
    const cookieNonce = cookies[consentCookieName(url)];
    const consentToken = params?.consent_token;
    const formCsrf = params?.csrf;
    const decision = params?.decision;

    const payload = await verifyCookiePayload<AdminMcpConsentPayload>(secret, consentToken, "mcp_consent");
    const payloadUnexpired = Boolean(
      payload && payload.v === 1 && payload.typ === "mcp_consent" && typeof payload.exp === "number" && payload.exp > nowMs
    );
    const csrfMatches = Boolean(
      payloadUnexpired &&
        payload &&
        cookieNonce &&
        formCsrf &&
        (await constantTimeEqualStrings(cookieNonce, payload.csrfNonce)) &&
        (await constantTimeEqualStrings(formCsrf, payload.csrfNonce))
    );
    if (!payloadUnexpired || !payload || !csrfMatches) {
      // Only clear the cookie when the consent session itself is expired/absent, not when an
      // unverified submission fails the CSRF/token check against a potentially valid pending flow.
      const clearHeaders: Record<string, string> =
        !cookieNonce || (payload && typeof payload.exp === "number" && payload.exp <= nowMs)
          ? { "set-cookie": clearConsentHeader }
          : {};
      return errorPage(
        "Authorization session expired",
        "Your consent session expired or could not be verified. Please restart sign-in from your MCP client.",
        400,
        "",
        clearHeaders,
        { href: "/", label: "Return to Zeron Admin" }
      );
    }

    if (decision !== "approve") {
      return mcpCallbackRedirect(
        payload.redirectUri,
        {
          error: "access_denied",
          error_description: "The administrator denied the authorization request.",
          state: payload.clientState
        },
        url,
        false,
        [clearConsentHeader]
      );
    }

    const access = await verifyAdminAllowedLive(env, payload);
    if (!access.allowed) {
      if (access.status === 503) {
        return errorPage(
          "Verification temporarily unavailable",
          "Could not verify administrator permissions with WorkOS right now. Please try again in a moment.",
          503,
          "",
          undefined,
          { href: "/", label: "Return to Zeron Admin" }
        );
      }
      return mcpCallbackRedirect(
        payload.redirectUri,
        {
          error: "access_denied",
          error_description: GENERIC_UNAUTHORIZED_OAUTH_DESC,
          state: payload.clientState
        },
        url,
        false,
        [clearConsentHeader]
      );
    }

    if (!env.ERRORS_DB) {
      return errorPage("Database unavailable", "ERRORS_DB is required to issue single-use OAuth codes.", 503, "", {
        "set-cookie": clearConsentHeader
      });
    }
    try {
      await assertAdminHardeningSchemaReady(env.ERRORS_DB);
    } catch (err) {
      const msg = err instanceof AdminSchemaNotReadyError ? err.message : "Database schema is not ready.";
      return errorPage("Database migration required", msg, 503, "", { "set-cookie": clearConsentHeader });
    }

    // Issue a purely random opaque authorization code; store only its SHA-256 digest
    // and AES-256-GCM sealed grant payload in D1 so WorkOS identity PII never appears in callback URLs.
    const rawCode = `${MCP_CODE_PREFIX}${randomToken(32)}`;
    const codeDigest = await sha256B64Url(rawCode);
    const codeExp = nowMs + MCP_CODE_TTL_SECONDS * 1000;
    const mcpCodePayload: AdminMcpAuthCodePayload = {
      v: 1,
      typ: "mcp_code",
      jti: codeDigest,
      clientId: payload.clientId,
      redirectUri: payload.redirectUri,
      codeChallenge: payload.codeChallenge,
      resource: payload.resource,
      scope: payload.scope,
      userId: payload.userId,
      email: access.email,
      name: access.name,
      orgIds: access.orgIds,
      exp: codeExp
    };
    const encryptedGrant = await sealAdminSecret(env, `oauth_code||${codeDigest}`, mcpCodePayload);
    await env.ERRORS_DB.prepare(
      `INSERT INTO admin_oauth_codes (jti, client_id, user_id, expires_at, consumed_at, created_at, encrypted_grant)
       VALUES (?1, ?2, ?3, ?4, NULL, ?5, ?6)`
    )
      .bind(codeDigest, payload.clientId, payload.userId, codeExp, nowMs, encryptedGrant)
      .run();

    return mcpCallbackRedirect(
      payload.redirectUri,
      { code: rawCode, state: payload.clientState },
      url,
      false,
      [clearConsentHeader]
    );
  }

  // OAuth 2.1 Token Endpoint (single-use authorization_code + rotating refresh_token)
  if (path === "/oauth/token") {
    if (request.method !== "POST") return oauthError("invalid_request", "POST required", 405);
    const secret = signingSecret(env);
    if (!secret) {
      return oauthError("server_error", "Admin auth secret is not configured on this Worker.", 503);
    }
    if (!env.ERRORS_DB) {
      return oauthError("server_error", "ERRORS_DB is not configured on this Worker.", 503);
    }
    try {
      await assertAdminHardeningSchemaReady(env.ERRORS_DB);
    } catch (err) {
      const msg = err instanceof AdminSchemaNotReadyError ? err.message : "Database schema is not ready.";
      return oauthError("temporarily_unavailable", msg, 503);
    }
    const parsed = await parseTokenParams(request, MAX_OAUTH_TOKEN_BODY_BYTES);
    if (!parsed.ok) {
      if (parsed.tooLarge) {
        return oauthError("invalid_request", "Token request body exceeds maximum size.", 413);
      }
      return oauthError("invalid_request", "Could not parse token request body.");
    }
    const params = parsed.params;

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
      const codeDigest = await sha256B64Url(code);
      const codeRow = await env.ERRORS_DB.prepare(
        `SELECT jti, client_id, user_id, expires_at, consumed_at, encrypted_grant
         FROM admin_oauth_codes
         WHERE jti = ?1`
      )
        .bind(codeDigest)
        .first<{
          jti: string;
          client_id: string;
          user_id: string;
          expires_at: number;
          consumed_at: number | null;
          encrypted_grant: string | null;
        }>();
      if (
        !codeRow ||
        codeRow.consumed_at !== null ||
        codeRow.expires_at <= nowMs ||
        !codeRow.encrypted_grant
      ) {
        return oauthError("invalid_grant", "Authorization code is invalid, already used, or expired.");
      }
      const payload = await openAdminSecret<AdminMcpAuthCodePayload>(
        env,
        `oauth_code||${codeDigest}`,
        codeRow.encrypted_grant
      );
      if (
        !payload ||
        payload.v !== 1 ||
        payload.typ !== "mcp_code" ||
        payload.jti !== codeDigest ||
        typeof payload.exp !== "number" ||
        payload.exp <= nowMs
      ) {
        return oauthError("invalid_grant", "Authorization code is invalid or expired.");
      }
      const clientIdKey = await canonicalClientIdKey(clientId);
      const clientMatches =
        (payload.clientId === clientIdKey || payload.clientId === clientId) &&
        codeRow.client_id === payload.clientId;
      if (!clientMatches || payload.redirectUri !== redirectUri || codeRow.user_id !== payload.userId) {
        return oauthError("invalid_grant", "client_id or redirect_uri mismatch.");
      }
      if (params.resource && normalizeResource(params.resource) !== normalizeResource(payload.resource)) {
        return oauthError("invalid_target", "resource does not match the authorized target.");
      }
      const computedChallenge = await sha256B64Url(codeVerifier);
      if (!(await constantTimeEqualStrings(computedChallenge, payload.codeChallenge))) {
        return oauthError("invalid_grant", "PKCE code_verifier verification failed.");
      }
      const access = await verifyAdminAllowedLive(env, payload);
      if (!access.allowed) {
        return access.status === 503
          ? oauthError("temporarily_unavailable", "Could not verify WorkOS organization memberships.", 503)
          : oauthError("invalid_grant", "Admin access has been revoked.");
      }

      // Atomically consume the single-use authorization code, scrub its sealed grant payload,
      // and create the refresh token family + initial refresh token in ONE D1 batch transaction
      // so a transient D1 failure can never invalidate an authorization code without issuing tokens.
      const familyId = randomToken(18);
      const refreshJti = randomToken(24);
      const refreshExp = nowMs + REFRESH_TOKEN_TTL_SECONDS * 1000;
      let exchangeBatch: D1Result[];
      try {
        exchangeBatch = await env.ERRORS_DB.batch([
          env.ERRORS_DB.prepare(
            `UPDATE admin_oauth_codes
             SET consumed_at = ?1, encrypted_grant = NULL
             WHERE jti = ?2 AND client_id = ?3 AND user_id = ?4
               AND consumed_at IS NULL AND expires_at > ?1`
          ).bind(nowMs, codeDigest, payload.clientId, payload.userId),
          env.ERRORS_DB.prepare(
            `INSERT INTO admin_oauth_refresh_families (family_id, client_id, user_id, revoked_at, created_at)
             SELECT ?1, ?2, ?3, NULL, ?4
             WHERE changes() > 0`
          ).bind(familyId, payload.clientId, payload.userId, nowMs),
          env.ERRORS_DB.prepare(
            `INSERT INTO admin_oauth_refresh_tokens
               (jti, family_id, client_id, user_id, expires_at, rotated_at, revoked_at, replaced_by, created_at)
             SELECT ?1, ?2, ?3, ?4, ?5, NULL, NULL, NULL, ?6
             WHERE EXISTS (
               SELECT 1 FROM admin_oauth_refresh_families
               WHERE family_id = ?2 AND client_id = ?3 AND user_id = ?4
             )`
          ).bind(refreshJti, familyId, payload.clientId, payload.userId, refreshExp, nowMs)
        ]);
      } catch {
        return oauthError(
          "temporarily_unavailable",
          "Temporary database error while exchanging authorization code. Please retry.",
          503
        );
      }
      if (
        (exchangeBatch[0]?.meta?.changes ?? 0) !== 1 ||
        (exchangeBatch[1]?.meta?.changes ?? 0) !== 1 ||
        (exchangeBatch[2]?.meta?.changes ?? 0) !== 1
      ) {
        return oauthError("invalid_grant", "Authorization code has already been used or expired.");
      }

      return oauthJson(
        await mintTokenPair(
          secret,
          {
            familyId,
            refreshJti,
            clientId: payload.clientId,
            userId: payload.userId,
            email: access.email,
            name: access.name,
            orgIds: access.orgIds,
            resource: payload.resource,
            scope: payload.scope
          },
          nowMs
        )
      );
    }

    if (grantType === "refresh_token") {
      const refreshToken = params.refresh_token ?? "";
      if (!refreshToken.startsWith(MCP_REFRESH_PREFIX)) {
        return oauthError("invalid_grant", "Invalid refresh_token.");
      }
      const payload = await verifyCookiePayload<McpRefreshPayload>(
        secret,
        refreshToken.slice(MCP_REFRESH_PREFIX.length),
        "mcp_refresh"
      );
      if (
        !payload ||
        payload.v !== 1 ||
        payload.typ !== "mcp_refresh" ||
        !payload.jti ||
        !payload.familyId ||
        typeof payload.exp !== "number" ||
        payload.exp <= nowMs
      ) {
        return oauthError("invalid_grant", "Refresh token is invalid or expired.");
      }
      if (params.client_id) {
        const presentedClientIdKey = await canonicalClientIdKey(params.client_id);
        if (params.client_id !== payload.clientId && presentedClientIdKey !== payload.clientId) {
          return oauthError("invalid_grant", "client_id mismatch.");
        }
      }
      if (params.resource && normalizeResource(params.resource) !== normalizeResource(payload.resource)) {
        return oauthError("invalid_target", "resource does not match the authorized target.");
      }

      let email = payload.email;
      let emailVerified = env.AUTH_MODE === "dev" && !env.WORKOS_API_KEY;
      let name = payload.name;
      let orgIds = payload.orgIds;

      // Re-verify live WorkOS account + org memberships when WorkOS is configured.
      if (env.WORKOS_API_KEY) {
        try {
          const profile = await getUser(env.WORKOS_API_KEY, payload.userId);
          email = profile.email;
          emailVerified = profile.email_verified === true;
          name = [profile.first_name, profile.last_name].filter(Boolean).join(" ").trim() || null;
        } catch (e) {
          if (e instanceof WorkOsAuthFailed && e.status === 404) {
            await revokeRefreshFamily(env.ERRORS_DB, payload.familyId, nowMs, payload.clientId, payload.userId);
            return oauthError("invalid_grant", "WorkOS account no longer exists.");
          }
          return oauthError("temporarily_unavailable", "Could not verify account with WorkOS.", 503);
        }
        if (adminAccessUsesOrgs(env.ADMIN_ACCESS, env.ZERON_SUPERADMIN)) {
          try {
            const orgs = await listOrgs(env.WORKOS_API_KEY, payload.userId);
            orgIds = orgs.map((o) => o.organizationId);
          } catch {
            return oauthError("temporarily_unavailable", "Could not verify WorkOS organization memberships.", 503);
          }
        }
      } else if (env.AUTH_MODE !== "dev") {
        return oauthError("temporarily_unavailable", "WorkOS verification is not configured.", 503);
      }

      if (!isAdminAllowed(env, { userId: payload.userId, email, emailVerified, orgIds })) {
        await revokeRefreshFamily(env.ERRORS_DB, payload.familyId, nowMs, payload.clientId, payload.userId);
        return oauthError("invalid_grant", "Admin access has been revoked.");
      }

      // Atomically rotate the presented refresh token AND insert its successor in one D1 transaction,
      // verifying authoritative family revocation state inside the same transaction so replay revocation
      // can never interleave and leave an unrevoked successor redeemable.
      const nextRefreshJti = randomToken(24);
      const nextRefreshExp = nowMs + REFRESH_TOKEN_TTL_SECONDS * 1000;
      const [rotated, inserted] = await env.ERRORS_DB.batch([
        env.ERRORS_DB.prepare(
          `UPDATE admin_oauth_refresh_tokens
           SET rotated_at = ?1, replaced_by = ?2
           WHERE jti = ?3 AND family_id = ?4 AND client_id = ?5 AND user_id = ?6
             AND rotated_at IS NULL AND revoked_at IS NULL AND expires_at > ?1
             AND NOT EXISTS (
               SELECT 1 FROM admin_oauth_refresh_families
               WHERE family_id = ?4 AND revoked_at IS NOT NULL
             )
             AND NOT EXISTS (
               SELECT 1 FROM admin_oauth_refresh_tokens
               WHERE family_id = ?4 AND revoked_at IS NOT NULL
             )`
        ).bind(nowMs, nextRefreshJti, payload.jti, payload.familyId, payload.clientId, payload.userId),
        env.ERRORS_DB.prepare(
          `INSERT INTO admin_oauth_refresh_tokens
             (jti, family_id, client_id, user_id, expires_at, rotated_at, revoked_at, replaced_by, created_at)
           SELECT ?1, ?2, ?3, ?4, ?5, NULL, NULL, NULL, ?6
           WHERE EXISTS (
             SELECT 1 FROM admin_oauth_refresh_tokens
             WHERE jti = ?7 AND family_id = ?2 AND rotated_at = ?6 AND replaced_by = ?1 AND revoked_at IS NULL
           )
           AND NOT EXISTS (
             SELECT 1 FROM admin_oauth_refresh_families
             WHERE family_id = ?2 AND revoked_at IS NOT NULL
           )
           AND NOT EXISTS (
             SELECT 1 FROM admin_oauth_refresh_tokens
             WHERE family_id = ?2 AND revoked_at IS NOT NULL
           )`
        ).bind(
          nextRefreshJti,
          payload.familyId,
          payload.clientId,
          payload.userId,
          nextRefreshExp,
          nowMs,
          payload.jti
        )
      ]);

      if ((rotated?.meta?.changes ?? 0) !== 1 || (inserted?.meta?.changes ?? 0) !== 1) {
        await revokeRefreshFamily(env.ERRORS_DB, payload.familyId, nowMs, payload.clientId, payload.userId);
        return oauthError("invalid_grant", "Refresh token has already been used or revoked.");
      }

      return oauthJson(
        await mintTokenPair(
          secret,
          {
            familyId: payload.familyId,
            refreshJti: nextRefreshJti,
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
