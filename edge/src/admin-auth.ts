/**
 * WorkOS AuthKit browser authentication and Cloudflare-side authorization
 * (`ADMIN_ACCESS`) for the admin dashboard (`admin.zeron.sh`).
 *
 * Permissions live entirely on Cloudflare: `ADMIN_ACCESS` (a Worker secret or
 * var) holds a comma/space-separated allowlist of WorkOS user ids (`user_…`),
 * emails (`alice@zeron.sh`), email domains (`@zeron.sh`), and/or WorkOS org
 * ids (`org_…`). Access is re-checked against live `env.ADMIN_ACCESS` on
 * every API request, so revoking an account takes effect immediately without
 * redeploying.
 */
import type { Env } from "./env";
import { exchange, getUser, listOrgs, WorkOsAuthFailed } from "./workos";

export const adminBearerMatches = async (request: Request, adminToken: string): Promise<boolean> => {
  const header = request.headers.get("authorization") ?? "";
  const token = header.toLowerCase().startsWith("bearer ") ? header.slice(7).trim() : "";
  if (!token) return false;
  return constantTimeEqualStrings(token, adminToken);
};

export const constantTimeEqualStrings = async (left: string, right: string): Promise<boolean> => {
  const enc = new TextEncoder();
  const [a, b] = await Promise.all([
    crypto.subtle.digest("SHA-256", enc.encode(left)),
    crypto.subtle.digest("SHA-256", enc.encode(right))
  ]);
  const av = new Uint8Array(a);
  const bv = new Uint8Array(b);
  let diff = av.length ^ bv.length;
  for (let i = 0; i < av.length; i++) diff |= av[i]! ^ bv[i]!;
  return diff === 0;
};

export type CookiePurpose =
  | "admin_session"
  | "admin_state"
  | "mcp_login_state"
  | "mcp_consent"
  | "mcp_client"
  | "mcp_code"
  | "mcp_access"
  | "mcp_refresh"
  | "gh_device_flow"
  | "chatgpt_pkce"
  | "chatgpt_siwc"
  | "admin_asset_preview";

export interface AdminSession {
  readonly v: 1;
  readonly typ: "admin_session";
  readonly userId: string;
  readonly email: string;
  readonly name: string | null;
  readonly orgIds: readonly string[];
  readonly exp: number;
}

export interface AdminMcpAuthState {
  readonly clientId: string;
  readonly clientName: string;
  readonly redirectUri: string;
  readonly clientState: string;
  readonly codeChallenge: string;
  readonly resource: string;
  readonly scope: string;
}

export interface AdminMcpConsentPayload {
  readonly v: 1;
  readonly typ: "mcp_consent";
  readonly csrfNonce: string;
  readonly clientId: string;
  readonly clientName: string;
  readonly redirectUri: string;
  readonly clientState: string;
  readonly codeChallenge: string;
  readonly resource: string;
  readonly scope: string;
  readonly userId: string;
  readonly email: string;
  readonly name: string | null;
  readonly orgIds: readonly string[];
  readonly exp: number;
}

export interface AdminMcpAuthCodePayload {
  readonly v: 1;
  readonly typ: "mcp_code";
  readonly jti: string;
  readonly clientId: string;
  readonly redirectUri: string;
  readonly codeChallenge: string;
  readonly resource: string;
  readonly scope: string;
  readonly userId: string;
  readonly email: string;
  readonly name: string | null;
  readonly orgIds: readonly string[];
  readonly exp: number;
}

export interface AdminActor {
  readonly via: "workos" | "token";
  readonly userId: string;
  readonly email: string;
  readonly name: string | null;
  /** Listed in ZERON_SUPERADMIN: may delete user accounts. Never true for the operator token. */
  readonly superadmin: boolean;
  /** MCP can delegate credit grants independently of account deletion. */
  readonly canGrantCredits?: boolean;
}

export type AdminAuthResult =
  | { readonly ok: true; readonly actor: AdminActor }
  | {
      readonly ok: false;
      readonly status: 401 | 403 | 503;
      readonly reason: "unauthenticated" | "forbidden" | "upstream_unavailable";
      readonly email?: string;
      readonly userId?: string;
    };

const SESSION_TTL_SECONDS = 12 * 60 * 60;
export const STATE_TTL_SECONDS = 10 * 60;
export const MCP_CONSENT_TTL_SECONDS = 5 * 60;
export const MCP_CODE_TTL_SECONDS = 120;
export const MCP_CODE_PREFIX = "zmac_";
export const WORKOS_AUTHORIZE_URL = "https://api.workos.com/user_management/authorize";
export const GENERIC_UNAUTHORIZED_OAUTH_DESC = "This account is not authorized for Zeron Admin access.";

export const b64urlEncode = (bytes: Uint8Array): string => {
  let binary = "";
  for (const b of bytes) binary += String.fromCharCode(b);
  return btoa(binary).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
};

export const b64urlDecode = (str: string): Uint8Array | undefined => {
  try {
    const padded = str.replace(/-/g, "+").replace(/_/g, "/") + "=".repeat((4 - (str.length % 4)) % 4);
    const binary = atob(padded);
    const out = new Uint8Array(binary.length);
    for (let i = 0; i < binary.length; i++) out[i] = binary.charCodeAt(i);
    return out;
  } catch {
    return undefined;
  }
};

export const randomToken = (bytes = 32): string => {
  const buf = new Uint8Array(bytes);
  crypto.getRandomValues(buf);
  return b64urlEncode(buf);
};

export const signingSecret = (
  env: Pick<Env, "ADMIN_SESSION_SECRET" | "WORKOS_API_KEY" | "ADMIN_TOKEN" | "AUTH_MODE">
): string | undefined => {
  if (env.ADMIN_SESSION_SECRET?.trim()) return `explicit:${env.ADMIN_SESSION_SECRET.trim()}`;
  if (env.WORKOS_API_KEY?.trim()) return `workos-derived-admin-session-v1:${env.WORKOS_API_KEY.trim()}`;
  if (env.ADMIN_TOKEN?.trim()) return `token-derived-admin-session-v1:${env.ADMIN_TOKEN.trim()}`;
  if (env.AUTH_MODE === "dev") return "dev-only-admin-session-key-v1";
  return undefined;
};

const hmacKey = async (secret: string, purpose: CookiePurpose): Promise<CryptoKey> =>
  crypto.subtle.importKey(
    "raw",
    new TextEncoder().encode(`zeron-admin-v1:${purpose}:${secret}`),
    { name: "HMAC", hash: "SHA-256" },
    false,
    ["sign", "verify"]
  );

export const signCookiePayload = async (
  secret: string,
  payload: unknown,
  purpose: CookiePurpose
): Promise<string> => {
  const encoded = b64urlEncode(new TextEncoder().encode(JSON.stringify(payload)));
  const sig = await crypto.subtle.sign("HMAC", await hmacKey(secret, purpose), new TextEncoder().encode(encoded));
  return `${encoded}.${b64urlEncode(new Uint8Array(sig))}`;
};

export const verifyCookiePayload = async <T>(
  secret: string,
  raw: string | undefined,
  purpose: CookiePurpose
): Promise<T | undefined> => {
  if (!raw) return undefined;
  const dot = raw.indexOf(".");
  if (dot <= 0 || dot !== raw.lastIndexOf(".")) return undefined;
  const encoded = raw.slice(0, dot);
  const sigBytes = b64urlDecode(raw.slice(dot + 1));
  if (!sigBytes) return undefined;
  const valid = await crypto.subtle.verify(
    "HMAC",
    await hmacKey(secret, purpose),
    sigBytes,
    new TextEncoder().encode(encoded)
  );
  if (!valid) return undefined;
  const jsonBytes = b64urlDecode(encoded);
  if (!jsonBytes) return undefined;
  try {
    return JSON.parse(new TextDecoder().decode(jsonBytes)) as T;
  } catch {
    return undefined;
  }
};

export const parseCookies = (header: string | null): Record<string, string> => {
  const out: Record<string, string> = {};
  if (!header) return out;
  for (const part of header.split(";")) {
    const eq = part.indexOf("=");
    if (eq <= 0) continue;
    const name = part.slice(0, eq).trim();
    const val = part.slice(eq + 1).trim();
    if (name) out[name] = val;
  }
  return out;
};

const isHttps = (url: URL): boolean => url.protocol === "https:";
export const sessionCookieName = (url: URL): string => (isHttps(url) ? "__Host-zeron_admin" : "zeron_admin");
export const stateCookieName = (url: URL): string => (isHttps(url) ? "__Host-zeron_admin_state" : "zeron_admin_state");
export const consentCookieName = (url: URL): string =>
  isHttps(url) ? "__Host-zeron_admin_consent" : "zeron_admin_consent";
export const siwcStateCookieName = (url: URL): string =>
  isHttps(url) ? "__Host-zeron_siwc_state" : "zeron_siwc_state";

export const formatCookie = (name: string, value: string, url: URL, maxAgeSeconds: number): string => {
  const parts = [`${name}=${value}`, "Path=/", "HttpOnly", "SameSite=Lax", `Max-Age=${maxAgeSeconds}`];
  if (isHttps(url)) parts.push("Secure");
  return parts.join("; ");
};

export const clearCookie = (name: string, url: URL): string => formatCookie(name, "", url, 0);

/** Parse `ADMIN_ACCESS` into normalized entries. */
export const parseAdminAccess = (raw: string | undefined): string[] =>
  (raw ?? "")
    .split(/[\s,]+/)
    .map((s) => s.trim())
    .filter(Boolean);

/** Whether `ADMIN_ACCESS` (or `ZERON_SUPERADMIN`) references any WorkOS organization ids (`org_…`). */
export const adminAccessUsesOrgs = (...raws: (string | undefined)[]): boolean =>
  raws.some((raw) => parseAdminAccess(raw).some((entry) => entry.startsWith("org_")));

type AdminIdentity = {
  readonly userId: string;
  readonly email: string;
  readonly emailVerified?: boolean;
  readonly orgIds?: readonly string[];
};

/**
 * ADMIN_ACCESS: who may open admin.zeron.sh (all maintainers).
 * ZERON_SUPERADMIN: the smaller group that may delete accounts and grant Cloud credits.
 * Both take the same entries (email, @domain, user_ id, org_ id, *), and a
 * superadmin is always an admin. Fail-closed when a list is unset outside
 * `AUTH_MODE=dev`. Exact-address and `@domain` rules require
 * `emailVerified === true`; `user_` and `org_` rules don't depend on it.
 */
export const isAdminAllowed = (env: Pick<Env, "ADMIN_ACCESS" | "ZERON_SUPERADMIN" | "AUTH_MODE">, identity: AdminIdentity): boolean =>
  matchesAccessList(env.ADMIN_ACCESS, env.AUTH_MODE, identity) ||
  (parseAdminAccess(env.ZERON_SUPERADMIN).length > 0 && isSuperadmin(env, identity));

export const isSuperadmin = (env: Pick<Env, "ADMIN_ACCESS" | "ZERON_SUPERADMIN" | "AUTH_MODE">, identity: AdminIdentity): boolean =>
  matchesAccessList(env.ZERON_SUPERADMIN, env.AUTH_MODE, identity);

const matchesAccessList = (raw: string | undefined, authMode: string, identity: AdminIdentity): boolean => {
  const entries = parseAdminAccess(raw);
  if (entries.length === 0) return authMode === "dev";
  const emailLower = identity.email.trim().toLowerCase();
  const emailVerified = identity.emailVerified === true;
  const orgs = new Set(identity.orgIds ?? []);
  for (const entry of entries) {
    if (entry === "*") return true;
    if (entry.startsWith("user_") && entry === identity.userId) return true;
    if (entry.startsWith("org_") && orgs.has(entry)) return true;
    if (
      emailVerified &&
      entry.startsWith("@") &&
      emailLower.endsWith(entry.toLowerCase()) &&
      emailLower.length > entry.length
    ) {
      return true;
    }
    if (emailVerified && entry.includes("@") && !entry.startsWith("@") && entry.toLowerCase() === emailLower) {
      return true;
    }
  }
  return false;
};

/**
 * Evaluate `ADMIN_ACCESS` against the current live WorkOS user profile (and live org
 * memberships when `ADMIN_ACCESS` references `org_` entries) whenever `WORKOS_API_KEY`
 * is configured. Rejects deleted accounts (404 → 403), evaluates email/domain rules
 * against the live WorkOS email rather than stale cookie/token claims, and fails closed
 * (`upstream_unavailable` 503) if WorkOS cannot be reached.
 */
export const verifyAdminAllowedLive = async (
  env: Env,
  identity: {
    readonly userId: string;
    readonly email: string;
    readonly name?: string | null;
    readonly orgIds?: readonly string[];
  }
): Promise<
  | {
      readonly allowed: true;
      readonly email: string;
      readonly name: string | null;
      readonly orgIds: readonly string[];
      /** Listed in ZERON_SUPERADMIN, judged against the same live identity. */
      readonly superadmin: boolean;
    }
  | { readonly allowed: false; readonly status: 403 | 503; readonly reason: "forbidden" | "upstream_unavailable" }
> => {
  if (env.WORKOS_API_KEY) {
    let liveEmail: string;
    let liveEmailVerified: boolean;
    let liveName: string | null;
    try {
      const profile = await getUser(env.WORKOS_API_KEY, identity.userId);
      liveEmail = profile.email;
      liveEmailVerified = profile.email_verified === true;
      liveName = [profile.first_name, profile.last_name].filter(Boolean).join(" ").trim() || null;
    } catch (e) {
      if (e instanceof WorkOsAuthFailed && e.status === 404) {
        return { allowed: false, status: 403, reason: "forbidden" };
      }
      return { allowed: false, status: 503, reason: "upstream_unavailable" };
    }

    const usesOrgs = adminAccessUsesOrgs(env.ADMIN_ACCESS, env.ZERON_SUPERADMIN);
    const live = { userId: identity.userId, email: liveEmail, emailVerified: liveEmailVerified, orgIds: [] };
    // Without org rules, a non-superadmin answer here is final. With them, an
    // admin may still be a superadmin through an org, so look orgs up first.
    if (isAdminAllowed(env, live) && (!usesOrgs || isSuperadmin(env, live))) {
      return {
        allowed: true,
        email: liveEmail,
        name: liveName,
        orgIds: identity.orgIds ?? [],
        superadmin: isSuperadmin(env, live)
      };
    }
    if (!usesOrgs) {
      return { allowed: false, status: 403, reason: "forbidden" };
    }
    try {
      const orgs = await listOrgs(env.WORKOS_API_KEY, identity.userId);
      const liveOrgIds = orgs.map((o) => o.organizationId);
      const withOrgs = { ...live, orgIds: liveOrgIds };
      if (isAdminAllowed(env, withOrgs)) {
        return {
          allowed: true,
          email: liveEmail,
          name: liveName,
          orgIds: liveOrgIds,
          superadmin: isSuperadmin(env, withOrgs)
        };
      }
      return { allowed: false, status: 403, reason: "forbidden" };
    } catch {
      return { allowed: false, status: 503, reason: "upstream_unavailable" };
    }
  }

  // Outside explicit dev mode, NEVER trust stale session/org claims without live WorkOS verification.
  if (env.AUTH_MODE !== "dev") {
    return { allowed: false, status: 503, reason: "upstream_unavailable" };
  }

  const devIdentity = { ...identity, emailVerified: true };
  return isAdminAllowed(env, devIdentity)
    ? {
        allowed: true,
        email: identity.email,
        name: identity.name ?? null,
        orgIds: identity.orgIds ?? [],
        superadmin: isSuperadmin(env, devIdentity)
      }
    : { allowed: false, status: 403, reason: "forbidden" };
};

const MCP_LOGIN_STATE_USER_SENTINEL = "__mcp_login_state__";

const sha256B64UrlLocal = async (input: string): Promise<string> => {
  const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(input));
  return b64urlEncode(new Uint8Array(digest));
};

export const MAX_PENDING_MCP_LOGIN_STATES = 500;
const BOUNDED_EXPIRED_LOGIN_STATE_DELETE_LIMIT = 100;

export class PendingMcpLoginStateCapacityError extends Error {
  constructor() {
    super("Too many pending MCP login sessions are active. Please retry shortly.");
    this.name = "PendingMcpLoginStateCapacityError";
  }
}

/**
 * Bounded off-path cleanup of expired server-side MCP login state rows (called from the
 * hourly Worker cron and opportunistically only when the pending-state cap is reached).
 */
export const cleanupExpiredMcpLoginStates = async (
  env: Env,
  nowMs = Date.now(),
  limit = 500
): Promise<number> => {
  if (!env.ERRORS_DB) return 0;
  const boundedLimit = Math.max(1, Math.min(1000, Math.floor(limit)));
  const res = await env.ERRORS_DB.prepare(
    `DELETE FROM admin_oauth_codes
     WHERE jti IN (
       SELECT jti FROM admin_oauth_codes
       WHERE user_id = ?1 AND expires_at <= ?2
       LIMIT ?3
     )`
  )
    .bind(MCP_LOGIN_STATE_USER_SENTINEL, nowMs, boundedLimit)
    .run();
  return res.meta?.changes ?? 0;
};

/**
 * Store pending MCP authorization state server-side in `admin_oauth_codes` under a domain-separated
 * `mcp_state:` key so the browser `admin_state` cookie stays compact (< 400 bytes) even when a
 * dynamically registered client has long redirect URIs.
 *
 * Enforces a hard active-row capacity cap and avoids unbounded expired-row DELETE scans on the
 * hot request path (expired rows are purged in the scheduled cron, or via one bounded reclaim pass
 * only if the cap is reached).
 */
export const storePendingMcpLoginState = async (
  db: D1Database,
  secret: string,
  mcp: AdminMcpAuthState,
  nowMs = Date.now(),
  maxActive = MAX_PENDING_MCP_LOGIN_STATES
): Promise<string> => {
  const rawRef = randomToken(24);
  const digest = await sha256B64UrlLocal(rawRef);
  const jti = `mcp_state:${digest}`;
  const signedPayload = await signCookiePayload(secret, mcp, "mcp_login_state");
  const expiresAt = nowMs + STATE_TTL_SECONDS * 1000;
  const cap = Math.max(1, Math.floor(maxActive));

  const tryInsert = () =>
    db
      .prepare(
        `INSERT INTO admin_oauth_codes (jti, client_id, user_id, expires_at, consumed_at, created_at, encrypted_grant)
         SELECT ?1, ?2, ?3, ?4, NULL, ?5, ?6
         WHERE (
           SELECT COUNT(*) FROM admin_oauth_codes
           WHERE user_id = ?3 AND expires_at > ?5
         ) < ?7`
      )
      .bind(jti, mcp.clientName.slice(0, 128), MCP_LOGIN_STATE_USER_SENTINEL, expiresAt, nowMs, signedPayload, cap)
      .run();

  const firstAttempt = await tryInsert();
  if ((firstAttempt.meta?.changes ?? 0) > 0) {
    return rawRef;
  }

  // Capacity reached: perform ONE bounded expired-row reclaim and retry insert once.
  await db
    .prepare(
      `DELETE FROM admin_oauth_codes
       WHERE jti IN (
         SELECT jti FROM admin_oauth_codes
         WHERE user_id = ?1 AND expires_at <= ?2
         LIMIT ?3
       )`
    )
    .bind(MCP_LOGIN_STATE_USER_SENTINEL, nowMs, BOUNDED_EXPIRED_LOGIN_STATE_DELETE_LIMIT)
    .run();

  const secondAttempt = await tryInsert();
  if ((secondAttempt.meta?.changes ?? 0) > 0) {
    return rawRef;
  }
  throw new PendingMcpLoginStateCapacityError();
};

/**
 * Atomically record a stateless WorkOS callback `state` nonce as consumed AFTER WorkOS
 * authenticates the callback code, preventing replay of an already-used MCP login state
 * cookie while keeping unauthenticated `/oauth/authorize` 100% free of D1 writes.
 */
const consumeStatelessMcpStateNonce = async (
  db: D1Database,
  workosState: string,
  expiresAt: number,
  nowMs: number
): Promise<boolean> => {
  const digest = await sha256B64UrlLocal(workosState);
  const jti = `mcp_state_used:${digest}`;
  const res = await db
    .prepare(
      `INSERT OR IGNORE INTO admin_oauth_codes (jti, client_id, user_id, expires_at, consumed_at, created_at, encrypted_grant)
       VALUES (?1, 'mcp_state_used', ?2, ?3, ?4, ?4, NULL)`
    )
    .bind(jti, MCP_LOGIN_STATE_USER_SENTINEL, expiresAt, nowMs)
    .run();
  return (res.meta?.changes ?? 0) === 1;
};

/** Atomically consume and scrub a server-side pending MCP login state reference during `/auth/callback`. */
export const consumePendingMcpLoginState = async (
  db: D1Database,
  secret: string,
  rawRef: string,
  nowMs = Date.now()
): Promise<AdminMcpAuthState | null> => {
  if (!rawRef) return null;
  const digest = await sha256B64UrlLocal(rawRef);
  const jti = `mcp_state:${digest}`;
  const row = await db
    .prepare(
      `DELETE FROM admin_oauth_codes
       WHERE jti = ?1 AND user_id = ?2 AND consumed_at IS NULL AND expires_at > ?3
       RETURNING encrypted_grant`
    )
    .bind(jti, MCP_LOGIN_STATE_USER_SENTINEL, nowMs)
    .first<{ encrypted_grant: string | null }>()
    .catch(() => null);
  if (!row?.encrypted_grant) return null;
  const parsed = await verifyCookiePayload<AdminMcpAuthState>(secret, row.encrypted_grant, "mcp_login_state");
  if (!parsed || !parsed.clientId || !parsed.redirectUri || !parsed.codeChallenge) return null;
  return parsed;
};

/** Verify either a WorkOS admin session cookie (with live `ADMIN_ACCESS` check)
 * or an operator `ADMIN_TOKEN` bearer. */
export const resolveAdminAuth = async (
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
  const secret = signingSecret(env);
  if (!secret) return { ok: false, status: 401, reason: "unauthenticated" };
  const cookies = parseCookies(request.headers.get("cookie"));
  const raw = cookies[sessionCookieName(url)];
  const session = await verifyCookiePayload<AdminSession>(secret, raw, "admin_session");
  if (
    !session ||
    session.v !== 1 ||
    session.typ !== "admin_session" ||
    typeof session.exp !== "number" ||
    session.exp <= nowMs
  ) {
    return { ok: false, status: 401, reason: "unauthenticated" };
  }
  const access = await verifyAdminAllowedLive(env, session);
  if (!access.allowed) {
    return {
      ok: false,
      status: access.status,
      reason: access.reason,
      email: session.email,
      userId: session.userId
    };
  }
  return {
    ok: true,
    actor: {
      via: "workos",
      userId: session.userId,
      email: access.email,
      name: access.name,
      superadmin: access.superadmin
    }
  };
};

/** Defense-in-depth CSRF check for cookie-authenticated mutations. */
export const checkAdminCsrf = (request: Request, url: URL, actor: AdminActor): boolean => {
  if (actor.via === "token") return true;
  if (request.method === "GET" || request.method === "HEAD") return true;
  const origin = request.headers.get("origin");
  if (origin && origin === url.origin) return true;
  if (request.headers.get("x-zeron-admin") === "1") return true;
  return false;
};

const escapeHtml = (value: string): string =>
  value
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;")
    .replace(/'/g, "&#39;");

export const errorPage = (
  title: string,
  detail: string,
  status: number,
  extraHtml = "",
  headers: HeadersInit = {},
  action: { readonly href: string; readonly label: string } = { href: "/auth/logout", label: "Back to sign in" }
): Response => {
  const h = new Headers({
    "content-type": "text/html; charset=utf-8",
    "cache-control": "no-store",
    "x-frame-options": "DENY",
    "x-content-type-options": "nosniff",
    "content-security-policy": "default-src 'none'; style-src 'unsafe-inline'"
  });
  for (const [k, v] of new Headers(headers).entries()) h.append(k, v);
  const body = `<!doctype html>
<html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<title>${escapeHtml(title)} — Zeron Admin</title>
<style>
  body{margin:0;min-height:100vh;display:grid;place-items:center;background:#0b0c10;color:#e6e8ef;font-family:-apple-system,BlinkMacSystemFont,"Segoe UI",Inter,sans-serif}
  .card{max-width:460px;width:calc(100% - 32px);background:#12141b;border:1px solid #242836;border-radius:14px;padding:28px;box-shadow:0 16px 40px rgba(0,0,0,.45)}
  h1{margin:0 0 10px;font-size:18px;font-weight:600}
  p{margin:0 0 16px;color:#9aa1b2;font-size:14px;line-height:1.5}
  code{background:#1b1f2a;border:1px solid #2a3040;border-radius:6px;padding:2px 6px;font-family:ui-monospace,SFMono-Regular,Menlo,monospace;font-size:12px;color:#d6dcf0}
  .meta{background:#0e1016;border:1px solid #202432;border-radius:10px;padding:12px 14px;margin:0 0 18px;font-size:12.5px;color:#b8bfd0;line-height:1.6}
  a.btn{display:inline-block;padding:9px 16px;border-radius:8px;background:#262b3a;color:#fff;text-decoration:none;font-size:13px;font-weight:500}
  a.btn:hover{background:#32384b}
</style></head>
<body><div class="card">
  <h1>${escapeHtml(title)}</h1>
  <p>${escapeHtml(detail)}</p>
  ${extraHtml}
  <a class="btn" href="${escapeHtml(action.href)}">${escapeHtml(action.label)}</a>
</div></body></html>`;
  return new Response(body, { status, headers: h });
};

/**
 * Render an interactive OAuth consent screen before granting any MCP client
 * full `admin` access. Binds the approval form to an HttpOnly SameSite=Lax
 * CSRF cookie and a short-lived HMAC-signed consent token.
 */
export const renderMcpConsentResponse = async (
  secret: string,
  url: URL,
  mcp: AdminMcpAuthState,
  identity: {
    readonly userId: string;
    readonly email: string;
    readonly name: string | null;
    readonly orgIds: readonly string[];
  },
  nowMs: number,
  clearState = true
): Promise<Response> => {
  const csrfNonce = randomToken(24);
  const consentPayload: AdminMcpConsentPayload = {
    v: 1,
    typ: "mcp_consent",
    csrfNonce,
    clientId: mcp.clientId,
    clientName: mcp.clientName,
    redirectUri: mcp.redirectUri,
    clientState: mcp.clientState,
    codeChallenge: mcp.codeChallenge,
    resource: mcp.resource,
    scope: mcp.scope,
    userId: identity.userId,
    email: identity.email,
    name: identity.name,
    orgIds: identity.orgIds,
    exp: nowMs + MCP_CONSENT_TTL_SECONDS * 1000
  };
  const consentToken = await signCookiePayload(secret, consentPayload, "mcp_consent");

  const headers = new Headers({
    "content-type": "text/html; charset=utf-8",
    "cache-control": "no-store",
    pragma: "no-cache",
    "x-frame-options": "DENY",
    "x-content-type-options": "nosniff",
    "referrer-policy": "same-origin",
    // Intentionally omit `form-action`: Chromium enforces `form-action` on the
    // 302 redirect target returned by POST /oauth/consent (e.g. loopback
    // http://127.0.0.1:<port>/callback or custom desktop schemes), which
    // otherwise silently blocks OAuth callback completion after clearing the
    // CSRF consent cookie. Scripts and framing remain strictly disabled.
    "content-security-policy": "default-src 'none'; style-src 'unsafe-inline'; base-uri 'none'; frame-ancestors 'none'"
  });
  if (clearState) headers.append("set-cookie", clearCookie(stateCookieName(url), url));
  headers.append("set-cookie", formatCookie(consentCookieName(url), csrfNonce, url, MCP_CONSENT_TTL_SECONDS));

  const body = `<!doctype html>
<html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<title>Authorize MCP Client — Zeron Admin</title>
<style>
  body{margin:0;min-height:100vh;display:grid;place-items:center;background:#0b0c10;color:#e6e8ef;font-family:-apple-system,BlinkMacSystemFont,"Segoe UI",Inter,sans-serif;padding:16px}
  .card{max-width:480px;width:100%;background:#12141b;border:1px solid #242836;border-radius:14px;padding:28px;box-shadow:0 16px 40px rgba(0,0,0,.45)}
  h1{margin:0 0 8px;font-size:18px;font-weight:600}
  p{margin:0 0 18px;color:#9aa1b2;font-size:13.5px;line-height:1.55}
  .meta{background:#0e1016;border:1px solid #202432;border-radius:10px;padding:14px;margin:0 0 20px;font-size:12.5px;color:#b8bfd0;line-height:1.7;word-break:break-all}
  .row{display:flex;justify-content:space-between;gap:12px;margin:4px 0}
  .label{color:#7c8499;flex:none}
  code{background:#1b1f2a;border:1px solid #2a3040;border-radius:5px;padding:1px 6px;font-family:ui-monospace,SFMono-Regular,Menlo,monospace;font-size:12px;color:#d6dcf0}
  .actions{display:flex;gap:10px;justify-content:flex-end}
  button{padding:9px 16px;border-radius:8px;border:1px solid #2c3244;font-size:13px;font-weight:500;cursor:pointer;font-family:inherit}
  button.deny{background:#1b1f2a;color:#d6dcf0}
  button.deny:hover{background:#242938}
  button.approve{background:#ededef;color:#0b0c10;border-color:#ededef}
  button.approve:hover{background:#ffffff}
</style></head>
<body><div class="card">
  <h1>Authorize ${escapeHtml(mcp.clientName)}?</h1>
  <p>This MCP client is requesting full <code>${escapeHtml(mcp.scope)}</code> access to Zeron Admin on your behalf. For superadmins this includes granting Cloud credits. Approve only if you initiated this request.</p>
  <div class="meta">
    <div class="row"><span class="label">Client</span><strong>${escapeHtml(mcp.clientName)}</strong></div>
    <div class="row"><span class="label">Redirect URI</span><code>${escapeHtml(mcp.redirectUri)}</code></div>
    <div class="row"><span class="label">Resource</span><code>${escapeHtml(mcp.resource)}</code></div>
    <div class="row"><span class="label">Account</span><code>${escapeHtml(identity.email)}</code></div>
  </div>
  <form method="POST" action="/oauth/consent">
    <input type="hidden" name="consent_token" value="${escapeHtml(consentToken)}">
    <input type="hidden" name="csrf" value="${escapeHtml(csrfNonce)}">
    <div class="actions">
      <button type="submit" name="decision" value="deny" class="deny">Deny</button>
      <button type="submit" name="decision" value="approve" class="approve">Approve access</button>
    </div>
  </form>
</div></body></html>`;

  return new Response(body, { status: 200, headers });
};

export const mcpCallbackRedirect = (
  redirectUri: string,
  params: Record<string, string>,
  url: URL,
  clearStateCookie = true,
  extraCookies: readonly string[] = []
): Response => {
  const target = new URL(redirectUri);
  for (const [k, v] of Object.entries(params)) {
    if (v) target.searchParams.set(k, v);
  }
  const headers = new Headers({ location: target.toString(), "cache-control": "no-store" });
  if (clearStateCookie) headers.append("set-cookie", clearCookie(stateCookieName(url), url));
  for (const c of extraCookies) headers.append("set-cookie", c);
  return new Response(null, { status: 302, headers });
};

/** Handle `/auth/login`, `/auth/callback`, `/auth/logout`, and `/api/me` on the admin host. */
export const handleAdminAuthRoute = async (
  request: Request,
  env: Env,
  url: URL,
  nowMs = Date.now()
): Promise<Response | undefined> => {
  if (url.pathname === "/auth/login" && request.method === "GET") {
    const secret = signingSecret(env);
    if (!secret) {
      return errorPage("Admin auth not configured", "Set WORKOS_API_KEY and ADMIN_ACCESS on the Cloudflare Worker.", 503);
    }

    // Local dev convenience when AUTH_MODE=dev and WORKOS_API_KEY is unset.
    if (env.AUTH_MODE === "dev" && !env.WORKOS_API_KEY) {
      const email = url.searchParams.get("email")?.trim() || "dev@zeron.sh";
      const userId = url.searchParams.get("userId")?.trim() || "user_dev_admin";
      const orgId = url.searchParams.get("orgId")?.trim();
      const orgIds = orgId ? [orgId] : [];
      if (!isAdminAllowed(env, { userId, email, emailVerified: true, orgIds })) {
        return errorPage(
          "Access denied",
          "Your dev account is not listed in ADMIN_ACCESS.",
          403,
          `<div class="meta">Email: <code>${escapeHtml(email)}</code><br>User ID: <code>${escapeHtml(userId)}</code></div>`
        );
      }
      const session: AdminSession = {
        v: 1,
        typ: "admin_session",
        userId,
        email,
        name: "Dev Admin",
        orgIds,
        exp: nowMs + SESSION_TTL_SECONDS * 1000
      };
      const cookieVal = await signCookiePayload(secret, session, "admin_session");
      const headers = new Headers({ location: "/", "cache-control": "no-store" });
      headers.append("set-cookie", formatCookie(sessionCookieName(url), cookieVal, url, SESSION_TTL_SECONDS));
      return new Response(null, { status: 302, headers });
    }

    if (!env.WORKOS_API_KEY || !env.WORKOS_CLIENT_ID) {
      return errorPage("WorkOS not configured", "WORKOS_CLIENT_ID and WORKOS_API_KEY must be configured on the Worker.", 503);
    }

    const state = randomToken(24);
    const stateCookie = await signCookiePayload(
      secret,
      {
        state,
        exp: nowMs + STATE_TTL_SECONDS * 1000
      },
      "admin_state"
    );
    const redirectUri = `${url.origin}/auth/callback`;
    const authorize = new URL(WORKOS_AUTHORIZE_URL);
    authorize.searchParams.set("response_type", "code");
    authorize.searchParams.set("client_id", env.WORKOS_CLIENT_ID);
    authorize.searchParams.set("redirect_uri", redirectUri);
    authorize.searchParams.set("provider", "authkit");
    authorize.searchParams.set("state", state);

    const headers = new Headers({ location: authorize.toString(), "cache-control": "no-store" });
    headers.append("set-cookie", formatCookie(stateCookieName(url), stateCookie, url, STATE_TTL_SECONDS));
    return new Response(null, { status: 302, headers });
  }

  if (url.pathname === "/auth/callback" && request.method === "GET") {
    const secret = signingSecret(env);
    if (!secret || !env.WORKOS_API_KEY) {
      return errorPage("WorkOS not configured", "WORKOS_API_KEY is not set on this Worker.", 503);
    }
    const cookies = parseCookies(request.headers.get("cookie"));
    const saved = await verifyCookiePayload<{
      state?: string;
      exp?: number;
      mcp?: AdminMcpAuthState;
      mcpStateRef?: string;
    }>(
      secret,
      cookies[stateCookieName(url)],
      "admin_state"
    );
    const state = url.searchParams.get("state");
    const hasUnexpiredState = Boolean(saved?.state && saved.exp && saved.exp > nowMs);
    const stateMatches = Boolean(
      hasUnexpiredState && state && saved?.state && (await constantTimeEqualStrings(saved.state, state))
    );
    if (!stateMatches || !saved) {
      // Never clear a valid unexpired pending state cookie on a missing/mismatched callback state,
      // so an unrelated or forged error callback cannot disrupt an active sign-in flow.
      const headers: Record<string, string> = {};
      if (!hasUnexpiredState) {
        headers["set-cookie"] = clearCookie(stateCookieName(url), url);
      }
      return errorPage(
        "Sign-in expired",
        "The login state was missing, invalid, or expired. Please try signing in again.",
        400,
        "",
        headers
      );
    }

    let savedMcp: AdminMcpAuthState | undefined = saved.mcp;
    if (!savedMcp && saved.mcpStateRef) {
      if (!env.ERRORS_DB) {
        return errorPage("Database unavailable", "ERRORS_DB is required to complete MCP sign-in.", 503, "", {
          "set-cookie": clearCookie(stateCookieName(url), url)
        });
      }
      const loadedMcp = await consumePendingMcpLoginState(env.ERRORS_DB, secret, saved.mcpStateRef, nowMs);
      if (!loadedMcp) {
        return errorPage(
          "Sign-in expired",
          "The MCP login session expired or was already used. Please restart sign-in from your MCP client.",
          400,
          "",
          { "set-cookie": clearCookie(stateCookieName(url), url) }
        );
      }
      savedMcp = loadedMcp;
    }

    const errParam = url.searchParams.get("error");
    if (errParam) {
      if (savedMcp) {
        return mcpCallbackRedirect(
          savedMcp.redirectUri,
          { error: "access_denied", error_description: GENERIC_UNAUTHORIZED_OAUTH_DESC, state: savedMcp.clientState },
          url
        );
      }
      return errorPage("Sign-in cancelled", "Sign-in was cancelled or could not be completed.", 400, "", {
        "set-cookie": clearCookie(stateCookieName(url), url)
      });
    }
    const code = url.searchParams.get("code");
    if (!code) {
      if (savedMcp) {
        return mcpCallbackRedirect(
          savedMcp.redirectUri,
          { error: "access_denied", error_description: GENERIC_UNAUTHORIZED_OAUTH_DESC, state: savedMcp.clientState },
          url
        );
      }
      return errorPage("Sign-in expired", "The authorization code was missing. Please try signing in again.", 400, "", {
        "set-cookie": clearCookie(stateCookieName(url), url)
      });
    }

    let exchanged: Awaited<ReturnType<typeof exchange>>;
    try {
      exchanged = await exchange(env, env.WORKOS_API_KEY, code);
    } catch (e) {
      const msg = e instanceof WorkOsAuthFailed ? e.message : "Could not complete WorkOS sign-in.";
      console.warn("admin/auth: WorkOS exchange failed", msg);
      if (savedMcp) {
        return mcpCallbackRedirect(
          savedMcp.redirectUri,
          { error: "access_denied", error_description: GENERIC_UNAUTHORIZED_OAUTH_DESC, state: savedMcp.clientState },
          url
        );
      }
      return errorPage("Sign-in failed", msg, 401, "", { "set-cookie": clearCookie(stateCookieName(url), url) });
    }

    // For stateless browser-held MCP login state, atomically record the WorkOS state nonce as
    // single-use AFTER WorkOS identity verification succeeds so replaying the state cookie fails
    // closed with 400 while unauthenticated callers can never write to D1.
    if (saved.mcp && saved.state && saved.exp && env.ERRORS_DB) {
      let consumed = false;
      try {
        consumed = await consumeStatelessMcpStateNonce(env.ERRORS_DB, saved.state, saved.exp, nowMs);
      } catch {
        return errorPage(
          "Unable to complete sign-in",
          "Could not verify single-use login state. Please try signing in again.",
          503,
          "",
          { "set-cookie": clearCookie(stateCookieName(url), url) }
        );
      }
      if (!consumed) {
        return errorPage(
          "Sign-in expired",
          "The MCP login session expired or was already used. Please restart sign-in from your MCP client.",
          400,
          "",
          { "set-cookie": clearCookie(stateCookieName(url), url) }
        );
      }
    }

    let orgIds: string[] = [];
    if (adminAccessUsesOrgs(env.ADMIN_ACCESS, env.ZERON_SUPERADMIN)) {
      try {
        const orgs = await listOrgs(env.WORKOS_API_KEY, exchanged.user.id);
        orgIds = orgs.map((o) => o.organizationId);
      } catch (e) {
        console.warn("admin/auth: listOrgs failed", e instanceof Error ? e.message : String(e));
      }
    }

    const identity = {
      userId: exchanged.user.id,
      email: exchanged.user.email,
      emailVerified: exchanged.user.emailVerified,
      orgIds
    };
    if (!isAdminAllowed(env, identity)) {
      if (savedMcp) {
        return mcpCallbackRedirect(
          savedMcp.redirectUri,
          {
            error: "access_denied",
            error_description: GENERIC_UNAUTHORIZED_OAUTH_DESC,
            state: savedMcp.clientState
          },
          url
        );
      }
      const headers = new Headers();
      headers.append("set-cookie", clearCookie(stateCookieName(url), url));
      headers.append("set-cookie", clearCookie(sessionCookieName(url), url));
      return errorPage(
        "Access denied",
        "Your WorkOS account is not authorized to view the Zeron admin dashboard. An operator can grant access by adding your WorkOS user ID, email, or org ID to ADMIN_ACCESS in Cloudflare.",
        403,
        `<div class="meta">Email: <code>${escapeHtml(exchanged.user.email)}</code><br>User ID: <code>${escapeHtml(exchanged.user.id)}</code></div>`,
        headers
      );
    }

    const fullName = [exchanged.user.firstName, exchanged.user.lastName].filter(Boolean).join(" ").trim() || null;
    if (savedMcp) {
      return renderMcpConsentResponse(
        secret,
        url,
        savedMcp,
        {
          userId: exchanged.user.id,
          email: exchanged.user.email,
          name: fullName,
          orgIds
        },
        nowMs,
        true
      );
    }

    const session: AdminSession = {
      v: 1,
      typ: "admin_session",
      userId: exchanged.user.id,
      email: exchanged.user.email,
      name: fullName,
      orgIds,
      exp: nowMs + SESSION_TTL_SECONDS * 1000
    };
    const cookieVal = await signCookiePayload(secret, session, "admin_session");
    const headers = new Headers({ location: "/", "cache-control": "no-store" });
    headers.append("set-cookie", clearCookie(stateCookieName(url), url));
    headers.append("set-cookie", formatCookie(sessionCookieName(url), cookieVal, url, SESSION_TTL_SECONDS));
    return new Response(null, { status: 302, headers });
  }

  if (url.pathname === "/auth/logout" && (request.method === "GET" || request.method === "POST")) {
    const headers = new Headers({ location: "/", "cache-control": "no-store" });
    headers.append("set-cookie", clearCookie(sessionCookieName(url), url));
    headers.append("set-cookie", clearCookie(stateCookieName(url), url));
    headers.append("set-cookie", clearCookie(consentCookieName(url), url));
    return new Response(null, { status: 302, headers });
  }

  if (url.pathname === "/api/me" && request.method === "GET") {
    const auth = await resolveAdminAuth(request, env, url, nowMs);
    if (!auth.ok) {
      return new Response(
        JSON.stringify({
          authenticated: false,
          reason: auth.reason,
          ...(auth.email ? { email: auth.email } : {}),
          ...(auth.userId ? { userId: auth.userId } : {}),
          dbConfigured: Boolean(env.ERRORS_DB)
        }),
        { status: auth.status, headers: { "content-type": "application/json", "cache-control": "no-store" } }
      );
    }
    return new Response(
      JSON.stringify({
        authenticated: true,
        user: auth.actor,
        dbConfigured: Boolean(env.ERRORS_DB)
      }),
      { status: 200, headers: { "content-type": "application/json", "cache-control": "no-store" } }
    );
  }

  return undefined;
};
