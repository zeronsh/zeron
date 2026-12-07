/**
 * Multi-account ChatGPT / OpenAI OAuth connection & load-balancing pool for Zeron Admin.
 *
 * Supports:
 * 1. Official "Sign in with ChatGPT" (SIWC) OAuth 2.0 / OIDC + PKCE (`auth.openai.com/api/accounts/authorize`):
 *    - 1-click web redirect callback when `OPENAI_SIWC_CLIENT_ID` (`oaiapp_...`) is configured.
 *    - Official `dynamic_agent_client` registration flow out of the box (zero pre-registration required).
 *    - Grants `chatgpt.tokens.use.direct` for `https://api.openai.com/v1/responses`.
 * 2. Codex Device Code sign-in (`auth.openai.com/api/accounts/deviceauth/*`).
 * 3. Codex OAuth PKCE browser sign-in (`auth.openai.com/oauth/authorize`).
 * 4. Direct `~/.codex/auth.json` upload.
 * 5. Optional OpenAI Platform API key workspace fallback (`sk-...`).
 *
 * Multiple accounts across ALL admin users are encrypted at rest in D1 (`admin_connections`)
 * using AES-256-GCM (`admin-crypto.ts`) and balanced across PR reviews using least-recently-used
 * scheduling with per-account cooldown tracking (`admin_chatgpt_pool_stats`) and automatic failover.
 */
import {
  b64urlDecode,
  checkAdminCsrf,
  clearCookie,
  formatCookie,
  parseCookies,
  randomToken,
  resolveAdminAuth,
  signCookiePayload,
  signingSecret,
  siwcStateCookieName,
  verifyCookiePayload,
  type AdminActor
} from "./admin-auth";
import { openAdminSecret, sealAdminSecret, sha256Base64Url } from "./admin-crypto";
import { AdminSchemaNotReadyError, assertAdminHardeningSchemaReady } from "./admin-schema";
import type { Env } from "./env";

export const OPENAI_ISSUER = "https://auth.openai.com";
export const OPENAI_CLIENT_ID = "app_EMoamEEZ73f0CkXaXp7hrann";
export const OPENAI_REDIRECT_URI = "http://localhost:1455/auth/callback";
export const OPENAI_TOKEN_URL = `${OPENAI_ISSUER}/oauth/token`;
export const OPENAI_DEVICE_USERCODE_URL = `${OPENAI_ISSUER}/api/accounts/deviceauth/usercode`;
export const OPENAI_DEVICE_TOKEN_URL = `${OPENAI_ISSUER}/api/accounts/deviceauth/token`;
export const OPENAI_DEVICE_VERIFY_URL = `${OPENAI_ISSUER}/codex/device`;

/** Official "Sign in with ChatGPT" (SIWC) OIDC / OAuth 2.0 endpoints. */
export const SIWC_AUTHORIZE_URL = `${OPENAI_ISSUER}/api/accounts/authorize`;
export const SIWC_TOKEN_URL = `${OPENAI_ISSUER}/api/accounts/oauth/token`;
export const SIWC_USERINFO_URL = `${OPENAI_ISSUER}/api/accounts/oauth/userinfo`;
export const SIWC_REVOKE_URL = `${OPENAI_ISSUER}/api/accounts/oauth/revoke`;
export const SIWC_RESOURCE = "https://api.openai.com/v1";
export const SIWC_SCOPES = "openid profile email offline_access resource.invoke chatgpt.tokens.use.direct";
export const SIWC_DYNAMIC_CLIENT_ID = "dynamic_agent_client";
export const SIWC_LOOPBACK_REDIRECT_URI = "http://127.0.0.1:1455/auth/callback";
export const SIWC_WEB_CALLBACK_PATH = "/connections/chatgpt/siwc/callback";

export const CHATGPT_RESPONSES_URL = "https://chatgpt.com/backend-api/codex/responses";
export const OPENAI_RESPONSES_URL = "https://api.openai.com/v1/responses";

const WORKSPACE_CHATGPT_ID = "workspace:chatgpt";
const WORKSPACE_CHATGPT_AAD = "workspace||chatgpt";
const WORKSPACE_OPENAI_KEY_ID = "workspace:openai_api";
const WORKSPACE_OPENAI_KEY_AAD = "workspace||openai_api";
const SIWC_HOST_META_ID = "meta:chatgpt_siwc_host";
const REFRESH_SKEW_MS = 5 * 60_000;
const SIWC_STATE_TTL_SECONDS = 15 * 60;

export type ChatGptAuthMethod = "siwc" | "codex_oauth" | "codex_device" | "auth_json";

export interface ChatGptSealedPayload {
  readonly accessToken: string;
  readonly refreshToken?: string;
  readonly idToken?: string;
  readonly accountId?: string;
  readonly email?: string;
  readonly plan?: string;
  readonly expiresAt?: number;
  readonly lastRefresh: number;
  readonly authMethod?: ChatGptAuthMethod;
  readonly siwcClientId?: string;
  readonly siwcHostId?: string;
  readonly grantedScopes?: readonly string[];
}

export interface OpenAiKeySealedPayload {
  readonly apiKey: string;
  readonly keyHint: string;
}

export interface ChatGptPoolAccountItem {
  readonly id: string;
  readonly status: "connected" | "needs_reconnect" | "error";
  readonly email: string | null;
  readonly label: string;
  readonly accountId: string | null;
  readonly plan: string | null;
  readonly authMethod: ChatGptAuthMethod;
  readonly ownerUserId: string;
  readonly ownerEmail: string | null;
  readonly isMine: boolean;
  readonly enabled: boolean;
  readonly hasRefreshToken: boolean;
  readonly useCount: number;
  readonly errorCount: number;
  readonly lastUsedAt: number | null;
  readonly rateLimitedUntil: number | null;
  readonly expiresAt: number | null;
  readonly lastRefreshAt: number | null;
  readonly lastError: string | null;
  readonly updatedAt: number;
}

export interface ChatGptPoolSummary {
  readonly totalAccounts: number;
  readonly activeAccounts: number;
  readonly pausedAccounts: number;
  readonly coolingDownAccounts: number;
  readonly totalRequests: number;
  readonly siwcWebConfigured: boolean;
  readonly siwcCallbackUrl: string;
}

export interface ChatGptConnectionStatus {
  readonly connected: boolean;
  readonly status: "connected" | "needs_reconnect" | "error" | "disconnected";
  readonly email: string | null;
  readonly accountId: string | null;
  readonly plan: string | null;
  readonly expiresAt: number | null;
  readonly lastRefreshAt: number | null;
  readonly lastError: string | null;
  readonly updatedAt: number | null;
  readonly hasRefreshToken: boolean;
  readonly accounts: readonly ChatGptPoolAccountItem[];
  readonly poolSummary: ChatGptPoolSummary;
  readonly openaiApiKey: {
    readonly configured: boolean;
    readonly hint: string | null;
    readonly updatedAt: number | null;
  };
}

export type ResolvedLlmCredential =
  | {
      readonly kind: "chatgpt";
      readonly connectionId: string;
      readonly authMethod: ChatGptAuthMethod;
      readonly apiEndpoint: string;
      readonly accessToken: string;
      readonly accountId?: string;
      readonly email?: string;
      readonly ownerEmail?: string;
    }
  | {
      readonly kind: "openai_api";
      readonly apiKey: string;
    };

export interface ResolvedAdminLlmPool {
  readonly pool: readonly ResolvedLlmCredential[];
  readonly primary?: ResolvedLlmCredential;
  readonly fallback?: ResolvedLlmCredential;
}

const json = (body: unknown, status = 200, extraHeaders?: HeadersInit): Response => {
  const headers = new Headers({
    "content-type": "application/json; charset=utf-8",
    "cache-control": "no-store"
  });
  if (extraHeaders) {
    for (const [k, v] of new Headers(extraHeaders).entries()) headers.append(k, v);
  }
  return new Response(JSON.stringify(body), { status, headers });
};

const aadForChatGptRow = (rowId: string): string =>
  rowId === WORKSPACE_CHATGPT_ID ? WORKSPACE_CHATGPT_AAD : `chatgpt||${rowId}`;

const slugifyKey = (raw: string): string =>
  raw
    .trim()
    .toLowerCase()
    .replace(/[^a-z0-9._-]+/g, "_")
    .replace(/^_+|_+$/g, "")
    .slice(0, 48);

const buildChatGptRowId = (ownerUserId: string, payload: ChatGptSealedPayload): string => {
  const ownerPart = slugifyKey(ownerUserId || "workspace") || "workspace";
  if (payload.accountId) {
    return `chatgpt:${ownerPart}:acc_${slugifyKey(payload.accountId)}`;
  }
  if (payload.email) {
    return `chatgpt:${ownerPart}:em_${slugifyKey(payload.email)}`;
  }
  return `chatgpt:${ownerPart}:id_${randomToken(8).toLowerCase()}`;
};

let ensuredPoolStatsDb: WeakSet<D1Database> | undefined;

const REFRESH_LEASE_MS = 30_000;
const REFRESH_FETCH_TIMEOUT_MS = 12_000;
const REFRESH_BODY_TIMEOUT_MS = 4_000;
const REFRESH_UNKNOWN_HOLD_MS = 5_000;
const REFRESH_WAIT_POLL_MS = 250;
const REFRESH_WAIT_MAX_ATTEMPTS = 16;

const waitMs = (ms: number): Promise<void> => new Promise((resolve) => setTimeout(resolve, ms));

const readJsonWithTimeout = async (
  resp: Response,
  timeoutMs: number
): Promise<Record<string, unknown> | undefined> => {
  let timer: ReturnType<typeof setTimeout> | undefined;
  try {
    const timed = await Promise.race([
      resp.json().catch(() => undefined) as Promise<Record<string, unknown> | undefined>,
      new Promise<never>((_, reject) => {
        timer = setTimeout(() => reject(new Error("REFRESH_BODY_TIMEOUT")), timeoutMs);
      })
    ]);
    return timed;
  } finally {
    if (timer !== undefined) clearTimeout(timer);
  }
};

const ensureRefreshLocksTable = async (env: Env): Promise<void> => {
  if (!env.ERRORS_DB) return;
  await assertAdminHardeningSchemaReady(env.ERRORS_DB);
};

const tryAcquireRefreshLease = async (
  db: D1Database,
  connectionId: string,
  ownerId: string,
  nowMs: number,
  leaseMs = REFRESH_LEASE_MS
): Promise<boolean> => {
  const res = await db
    .prepare(
      `INSERT INTO admin_refresh_locks (connection_id, owner_id, expires_at)
       VALUES (?1, ?2, ?3)
       ON CONFLICT(connection_id) DO UPDATE SET
         owner_id = excluded.owner_id,
         expires_at = excluded.expires_at
       WHERE admin_refresh_locks.expires_at <= ?4`
    )
    .bind(connectionId, ownerId, nowMs + leaseMs, nowMs)
    .run();
  if ((res.meta?.changes ?? 0) < 1) return false;
  const check = await db
    .prepare(`SELECT owner_id FROM admin_refresh_locks WHERE connection_id = ?1`)
    .bind(connectionId)
    .first<{ owner_id: string }>();
  return check?.owner_id === ownerId;
};

const renewRefreshLease = async (
  db: D1Database,
  connectionId: string,
  ownerId: string,
  nowMs: number,
  leaseMs = REFRESH_LEASE_MS
): Promise<boolean> => {
  const res = await db
    .prepare(
      `UPDATE admin_refresh_locks
       SET expires_at = ?1
       WHERE connection_id = ?2 AND owner_id = ?3 AND expires_at > ?4`
    )
    .bind(nowMs + leaseMs, connectionId, ownerId, nowMs)
    .run();
  return (res.meta?.changes ?? 0) === 1;
};

const releaseRefreshLease = async (db: D1Database, connectionId: string, ownerId: string): Promise<void> => {
  await db
    .prepare(`DELETE FROM admin_refresh_locks WHERE connection_id = ?1 AND owner_id = ?2`)
    .bind(connectionId, ownerId)
    .run()
    .catch(() => undefined);
};

const ensurePoolStatsTable = async (env: Env): Promise<void> => {
  if (!env.ERRORS_DB) return;
  if (!ensuredPoolStatsDb) ensuredPoolStatsDb = new WeakSet<D1Database>();
  if (ensuredPoolStatsDb.has(env.ERRORS_DB)) return;
  try {
    await assertAdminHardeningSchemaReady(env.ERRORS_DB);
    ensuredPoolStatsDb.add(env.ERRORS_DB);
  } catch {
    // Read-only readiness check: callers handle missing table gracefully or return 503.
  }
};

/** Decode JWT payload claims (display / expiry extraction only). */
export const decodeJwtClaims = (token: string | undefined): Record<string, unknown> | undefined => {
  if (!token) return undefined;
  const parts = token.split(".");
  if (parts.length < 2) return undefined;
  const bytes = b64urlDecode(parts[1]!);
  if (!bytes) return undefined;
  try {
    const parsed = JSON.parse(new TextDecoder().decode(bytes)) as unknown;
    return typeof parsed === "object" && parsed !== null ? (parsed as Record<string, unknown>) : undefined;
  } catch {
    return undefined;
  }
};

const extractChatGptIdentity = (idToken?: string, accessToken?: string): {
  readonly email?: string;
  readonly accountId?: string;
  readonly plan?: string;
  readonly expiresAt?: number;
} => {
  const idClaims = decodeJwtClaims(idToken);
  const accessClaims = decodeJwtClaims(accessToken);
  const authClaim =
    (idClaims?.["https://api.openai.com/auth"] as Record<string, unknown> | undefined) ??
    (accessClaims?.["https://api.openai.com/auth"] as Record<string, unknown> | undefined);
  const profileClaim = accessClaims?.["https://api.openai.com/profile"] as Record<string, unknown> | undefined;

  const email =
    (typeof idClaims?.email === "string" && idClaims.email) ||
    (typeof profileClaim?.email === "string" && profileClaim.email) ||
    (typeof accessClaims?.email === "string" && accessClaims.email) ||
    undefined;
  const accountId =
    (typeof authClaim?.chatgpt_account_id === "string" && authClaim.chatgpt_account_id) ||
    (typeof idClaims?.chatgpt_account_id === "string" && idClaims.chatgpt_account_id) ||
    (typeof idClaims?.sub === "string" && idClaims.sub) ||
    undefined;
  const plan =
    (typeof authClaim?.chatgpt_plan_type === "string" && authClaim.chatgpt_plan_type) || undefined;
  const expSec = typeof accessClaims?.exp === "number" ? accessClaims.exp : undefined;

  return {
    ...(email ? { email } : {}),
    ...(accountId ? { accountId } : {}),
    ...(plan ? { plan } : {}),
    ...(expSec && Number.isFinite(expSec) ? { expiresAt: expSec * 1000 } : {})
  };
};

interface ConnectionWithStatsRow {
  id: string;
  scope: string;
  owner_user_id: string;
  status: string;
  account_label: string | null;
  account_email: string | null;
  account_id: string | null;
  plan: string | null;
  encrypted_payload: string;
  expires_at: number | null;
  last_refresh_at: number | null;
  last_error: string | null;
  updated_at: number;
  stats_owner_email: string | null;
  stats_auth_method: string | null;
  stats_enabled: number | null;
  stats_last_used_at: number | null;
  stats_use_count: number | null;
  stats_error_count: number | null;
  stats_rate_limited_until: number | null;
}

const normalizeAuthMethod = (raw: string | null | undefined): ChatGptAuthMethod => {
  if (raw === "siwc" || raw === "codex_oauth" || raw === "codex_device" || raw === "auth_json") {
    return raw;
  }
  return "codex_oauth";
};

const listAllChatGptConnectionRows = async (env: Env): Promise<ConnectionWithStatsRow[]> => {
  if (!env.ERRORS_DB) return [];
  await ensurePoolStatsTable(env);
  try {
    const res = await env.ERRORS_DB.prepare(
      `SELECT c.id, c.scope, c.owner_user_id, c.status, c.account_label, c.account_email, c.account_id,
              c.plan, c.encrypted_payload, c.expires_at, c.last_refresh_at, c.last_error, c.updated_at,
              s.owner_email AS stats_owner_email,
              s.auth_method AS stats_auth_method,
              s.enabled AS stats_enabled,
              s.last_used_at AS stats_last_used_at,
              s.use_count AS stats_use_count,
              s.error_count AS stats_error_count,
              s.rate_limited_until AS stats_rate_limited_until
       FROM admin_connections c
       LEFT JOIN admin_chatgpt_pool_stats s ON s.connection_id = c.id
       WHERE c.provider = 'chatgpt' AND c.scope IN ('workspace', 'user')
       ORDER BY CASE WHEN c.status = 'connected' THEN 0 ELSE 1 END ASC,
                COALESCE(s.enabled, 1) DESC,
                c.updated_at DESC`
    ).all<ConnectionWithStatsRow>();
    return res.results ?? [];
  } catch {
    // Fallback if stats table does not exist
    const res = await env.ERRORS_DB.prepare(
      `SELECT id, scope, owner_user_id, status, account_label, account_email, account_id,
              plan, encrypted_payload, expires_at, last_refresh_at, last_error, updated_at,
              NULL AS stats_owner_email, NULL AS stats_auth_method, 1 AS stats_enabled,
              0 AS stats_last_used_at, 0 AS stats_use_count, 0 AS stats_error_count,
              0 AS stats_rate_limited_until
       FROM admin_connections
       WHERE provider = 'chatgpt' AND scope IN ('workspace', 'user')
       ORDER BY CASE WHEN status = 'connected' THEN 0 ELSE 1 END ASC, updated_at DESC`
    )
      .all<ConnectionWithStatsRow>()
      .catch(() => ({ results: [] as ConnectionWithStatsRow[] }));
    return res.results ?? [];
  }
};

export const getChatGptConnectionStatus = async (
  env: Env,
  viewerUserId?: string,
  origin = "https://admin.zeron.sh",
  nowMs = Date.now()
): Promise<ChatGptConnectionStatus> => {
  const siwcWebConfigured = Boolean(env.OPENAI_SIWC_CLIENT_ID?.trim());
  const siwcCallbackUrl = `${origin.replace(/\/+$/, "")}${SIWC_WEB_CALLBACK_PATH}`;
  const emptySummary: ChatGptPoolSummary = {
    totalAccounts: 0,
    activeAccounts: 0,
    pausedAccounts: 0,
    coolingDownAccounts: 0,
    totalRequests: 0,
    siwcWebConfigured,
    siwcCallbackUrl
  };

  if (!env.ERRORS_DB) {
    return {
      connected: false,
      status: "disconnected",
      email: null,
      accountId: null,
      plan: null,
      expiresAt: null,
      lastRefreshAt: null,
      lastError: null,
      updatedAt: null,
      hasRefreshToken: false,
      accounts: [],
      poolSummary: emptySummary,
      openaiApiKey: { configured: false, hint: null, updatedAt: null }
    };
  }

  const [rows, keyRow] = await Promise.all([
    listAllChatGptConnectionRows(env),
    env.ERRORS_DB.prepare(
      `SELECT id, status, account_label, updated_at FROM admin_connections WHERE id = ?`
    )
      .bind(WORKSPACE_OPENAI_KEY_ID)
      .first<{ id: string; status: string; account_label: string | null; updated_at: number }>()
      .catch(() => null)
  ]);

  const accounts: ChatGptPoolAccountItem[] = [];
  let activeAccounts = 0;
  let pausedAccounts = 0;
  let coolingDownAccounts = 0;
  let totalRequests = 0;

  for (const row of rows) {
    const opened = row.encrypted_payload
      ? await openAdminSecret<ChatGptSealedPayload>(env, aadForChatGptRow(row.id), row.encrypted_payload)
      : undefined;
    const enabled = row.stats_enabled === null ? true : row.stats_enabled !== 0;
    const rateLimitedUntil =
      row.stats_rate_limited_until && row.stats_rate_limited_until > nowMs
        ? row.stats_rate_limited_until
        : null;
    const useCount = Number(row.stats_use_count ?? 0) || 0;
    const errorCount = Number(row.stats_error_count ?? 0) || 0;
    const lastUsedAt = row.stats_last_used_at && row.stats_last_used_at > 0 ? row.stats_last_used_at : null;
    const authMethod = normalizeAuthMethod(opened?.authMethod ?? row.stats_auth_method);
    const status: ChatGptPoolAccountItem["status"] =
      row.status === "connected" ? "connected" : row.status === "needs_reconnect" ? "needs_reconnect" : "error";

    totalRequests += useCount;
    if (status === "connected") {
      if (!enabled) {
        pausedAccounts++;
      } else if (rateLimitedUntil) {
        coolingDownAccounts++;
      } else {
        activeAccounts++;
      }
    }

    accounts.push({
      id: row.id,
      status,
      email: row.account_email ?? opened?.email ?? null,
      label: row.account_label ?? row.account_email ?? row.account_id ?? "ChatGPT Account",
      accountId: row.account_id ?? opened?.accountId ?? null,
      plan: row.plan ?? opened?.plan ?? null,
      authMethod,
      ownerUserId: row.owner_user_id || "",
      ownerEmail: row.stats_owner_email ?? null,
      isMine: Boolean(viewerUserId && row.owner_user_id === viewerUserId) || row.scope === "workspace",
      enabled,
      hasRefreshToken: Boolean(opened?.refreshToken),
      useCount,
      errorCount,
      lastUsedAt,
      rateLimitedUntil,
      expiresAt: row.expires_at ?? opened?.expiresAt ?? null,
      lastRefreshAt: row.last_refresh_at ?? null,
      lastError: row.last_error ?? null,
      updatedAt: row.updated_at
    });
  }

  const primary =
    accounts.find((a) => a.status === "connected" && a.enabled && !a.rateLimitedUntil) ??
    accounts.find((a) => a.status === "connected") ??
    accounts[0];

  const anyConnected = accounts.some((a) => a.status === "connected");

  return {
    connected: anyConnected,
    status: primary ? primary.status : "disconnected",
    email: primary?.email ?? null,
    accountId: primary?.accountId ?? null,
    plan: primary?.plan ?? null,
    expiresAt: primary?.expiresAt ?? null,
    lastRefreshAt: primary?.lastRefreshAt ?? null,
    lastError: primary?.lastError ?? null,
    updatedAt: primary?.updatedAt ?? null,
    hasRefreshToken: primary?.hasRefreshToken ?? false,
    accounts,
    poolSummary: {
      totalAccounts: accounts.length,
      activeAccounts,
      pausedAccounts,
      coolingDownAccounts,
      totalRequests,
      siwcWebConfigured,
      siwcCallbackUrl
    },
    openaiApiKey: {
      configured: Boolean(keyRow && keyRow.status === "connected"),
      hint: keyRow?.account_label ?? null,
      updatedAt: keyRow?.updated_at ?? null
    }
  };
};

const findMatchingExistingRowId = async (
  env: Env,
  actor: Pick<AdminActor, "userId">,
  payload: ChatGptSealedPayload
): Promise<{ readonly id: string; readonly scope: "workspace" | "user"; readonly ownerUserId: string }> => {
  const defaultId = buildChatGptRowId(actor.userId, payload);
  if (!env.ERRORS_DB) return { id: defaultId, scope: "user", ownerUserId: actor.userId };

  // Check if the legacy workspace:chatgpt row matches this exact account (update in place to avoid duplicates)
  const legacy = await env.ERRORS_DB.prepare(
    `SELECT id, account_id, account_email FROM admin_connections WHERE id = ?`
  )
    .bind(WORKSPACE_CHATGPT_ID)
    .first<{ id: string; account_id: string | null; account_email: string | null }>()
    .catch(() => null);
  if (legacy) {
    const sameAcc = Boolean(payload.accountId && legacy.account_id && payload.accountId === legacy.account_id);
    const sameEmail = Boolean(
      payload.email &&
        legacy.account_email &&
        payload.email.toLowerCase() === legacy.account_email.toLowerCase()
    );
    if (sameAcc || sameEmail) {
      return { id: WORKSPACE_CHATGPT_ID, scope: "workspace", ownerUserId: "" };
    }
  }

  // Also check if this admin already connected this exact account under another row id (e.g. email vs accountId)
  if (payload.accountId || payload.email) {
    const existingMine = await env.ERRORS_DB.prepare(
      `SELECT id, account_id, account_email FROM admin_connections
       WHERE provider = 'chatgpt' AND scope = 'user' AND owner_user_id = ?`
    )
      .bind(actor.userId)
      .all<{ id: string; account_id: string | null; account_email: string | null }>()
      .catch(() => ({ results: [] as { id: string; account_id: string | null; account_email: string | null }[] }));
    for (const row of existingMine.results ?? []) {
      const sameAcc = Boolean(payload.accountId && row.account_id && payload.accountId === row.account_id);
      const sameEmail = Boolean(
        payload.email &&
          row.account_email &&
          payload.email.toLowerCase() === row.account_email.toLowerCase()
      );
      if (sameAcc || sameEmail) {
        return { id: row.id, scope: "user", ownerUserId: actor.userId };
      }
    }
  }

  return { id: defaultId, scope: "user", ownerUserId: actor.userId };
};

const saveChatGptPayload = async (
  env: Env,
  actor: Pick<AdminActor, "userId" | "email">,
  payload: ChatGptSealedPayload,
  authMethod: ChatGptAuthMethod,
  nowMs: number
): Promise<string> => {
  if (!env.ERRORS_DB) throw new Error("D1 ERRORS_DB is not configured.");
  await ensurePoolStatsTable(env);

  const fullPayload: ChatGptSealedPayload = {
    ...payload,
    authMethod
  };
  const target = await findMatchingExistingRowId(env, actor, fullPayload);
  const sealed = await sealAdminSecret(env, aadForChatGptRow(target.id), fullPayload);

  await env.ERRORS_DB.batch([
    env.ERRORS_DB.prepare(
      `INSERT INTO admin_connections
         (id, scope, owner_user_id, provider, status, account_label, account_email, account_id, plan, encrypted_payload, expires_at, last_refresh_at, last_error, created_at, updated_at)
       VALUES (?, ?, ?, 'chatgpt', 'connected', ?, ?, ?, ?, ?, ?, ?, NULL, ?, ?)
       ON CONFLICT(id) DO UPDATE SET
         status = 'connected',
         account_label = excluded.account_label,
         account_email = excluded.account_email,
         account_id = excluded.account_id,
         plan = excluded.plan,
         encrypted_payload = excluded.encrypted_payload,
         expires_at = excluded.expires_at,
         last_refresh_at = excluded.last_refresh_at,
         last_error = NULL,
         updated_at = excluded.updated_at`
    ).bind(
      target.id,
      target.scope,
      target.ownerUserId,
      fullPayload.email ?? fullPayload.accountId ?? "ChatGPT Account",
      fullPayload.email ?? null,
      fullPayload.accountId ?? null,
      fullPayload.plan ?? null,
      sealed,
      fullPayload.expiresAt ?? null,
      fullPayload.lastRefresh,
      nowMs,
      nowMs
    ),
    env.ERRORS_DB.prepare(
      `INSERT INTO admin_chatgpt_pool_stats
         (connection_id, owner_user_id, owner_email, auth_method, enabled, last_used_at, use_count, error_count, rate_limited_until, last_status_code, updated_at)
       VALUES (?, ?, ?, ?, 1, 0, 0, 0, 0, NULL, ?)
       ON CONFLICT(connection_id) DO UPDATE SET
         owner_user_id = CASE WHEN excluded.owner_user_id != '' THEN excluded.owner_user_id ELSE admin_chatgpt_pool_stats.owner_user_id END,
         owner_email = COALESCE(excluded.owner_email, admin_chatgpt_pool_stats.owner_email),
         auth_method = excluded.auth_method,
         enabled = 1,
         rate_limited_until = 0,
         updated_at = excluded.updated_at`
    ).bind(target.id, actor.userId, actor.email || null, authMethod, nowMs)
  ]);

  return target.id;
};

/** Record that a pooled ChatGPT account was selected/used for an LLM call (drives cross-admin LRU balancing). */
export const recordChatGptAccountUsage = async (
  env: Env,
  connectionId: string,
  nowMs = Date.now()
): Promise<void> => {
  if (!env.ERRORS_DB || !connectionId) return;
  await ensurePoolStatsTable(env);
  await env.ERRORS_DB.prepare(
    `INSERT INTO admin_chatgpt_pool_stats
       (connection_id, owner_user_id, owner_email, auth_method, enabled, last_used_at, use_count, error_count, rate_limited_until, last_status_code, updated_at)
     VALUES (?, '', NULL, 'codex_oauth', 1, ?, 1, 0, 0, 200, ?)
     ON CONFLICT(connection_id) DO UPDATE SET
       last_used_at = MAX(admin_chatgpt_pool_stats.last_used_at, excluded.last_used_at),
       use_count = admin_chatgpt_pool_stats.use_count + 1,
       last_status_code = 200,
       rate_limited_until = CASE WHEN admin_chatgpt_pool_stats.rate_limited_until <= excluded.last_used_at THEN 0 ELSE admin_chatgpt_pool_stats.rate_limited_until END,
       updated_at = excluded.updated_at`
  )
    .bind(connectionId, nowMs, nowMs)
    .run()
    .catch(() => undefined);
};

/** Place a pooled ChatGPT account into cooldown after HTTP 429 / plan quota limit so other admins' accounts take over. */
export const recordChatGptAccountCooldown = async (
  env: Env,
  connectionId: string,
  cooldownMs: number,
  statusCode: number,
  errorMessage?: string,
  nowMs = Date.now()
): Promise<void> => {
  if (!env.ERRORS_DB || !connectionId) return;
  await ensurePoolStatsTable(env);
  const until = nowMs + Math.max(15_000, Math.min(cooldownMs, 60 * 60_000));
  await env.ERRORS_DB.prepare(
    `INSERT INTO admin_chatgpt_pool_stats
       (connection_id, owner_user_id, owner_email, auth_method, enabled, last_used_at, use_count, error_count, rate_limited_until, last_status_code, updated_at)
     VALUES (?, '', NULL, 'codex_oauth', 1, ?, 0, 1, ?, ?, ?)
     ON CONFLICT(connection_id) DO UPDATE SET
       last_used_at = MAX(admin_chatgpt_pool_stats.last_used_at, excluded.last_used_at),
       error_count = admin_chatgpt_pool_stats.error_count + 1,
       rate_limited_until = MAX(admin_chatgpt_pool_stats.rate_limited_until, excluded.rate_limited_until),
       last_status_code = excluded.last_status_code,
       updated_at = excluded.updated_at`
  )
    .bind(connectionId, nowMs, until, statusCode, nowMs)
    .run()
    .catch(() => undefined);

  if (errorMessage) {
    await env.ERRORS_DB.prepare(
      `UPDATE admin_connections SET last_error = ?1 WHERE id = ?2`
    )
      .bind(errorMessage.slice(0, 320), connectionId)
      .run()
      .catch(() => undefined);
  }
};

export const refreshStoredChatGptToken = async (
  env: Env,
  nowMs = Date.now(),
  connectionId?: string,
  options?: {
    readonly force?: boolean;
    readonly staleAccessToken?: string;
    readonly waitPollMs?: number;
    readonly waitMaxAttempts?: number;
  }
): Promise<
  | { readonly ok: true; readonly connectionId: string; readonly payload: ChatGptSealedPayload }
  | { readonly ok: false; readonly error: string }
> => {
  if (!env.ERRORS_DB) return { ok: false, error: "ERRORS_DB not configured" };
  try {
    await ensureRefreshLocksTable(env);
  } catch (err) {
    return {
      ok: false,
      error: err instanceof AdminSchemaNotReadyError ? err.message : "Database schema is not ready."
    };
  }

  let targetId = connectionId?.trim();
  if (!targetId) {
    const rows = await listAllChatGptConnectionRows(env);
    const firstConnected =
      rows.find((r) => r.id === WORKSPACE_CHATGPT_ID && r.status === "connected") ??
      rows.find((r) => r.status === "connected");
    targetId = firstConnected?.id ?? WORKSPACE_CHATGPT_ID;
  }

  const readConnectionRow = () =>
    env.ERRORS_DB!.prepare(
      `SELECT id, status, encrypted_payload, last_error, updated_at
       FROM admin_connections
       WHERE id = ? AND provider = 'chatgpt'`
    )
      .bind(targetId)
      .first<{
        id: string;
        status: string;
        encrypted_payload: string;
        last_error: string | null;
        updated_at: number;
      }>();

  const initialRow = await readConnectionRow();
  if (!initialRow || initialRow.status !== "connected") {
    return { ok: false, error: "ChatGPT account is not connected" };
  }

  const aad = aadForChatGptRow(initialRow.id);
  const ownerId = randomToken(16);
  const pollMs = options?.waitPollMs ?? REFRESH_WAIT_POLL_MS;
  const maxWaits = options?.waitMaxAttempts ?? REFRESH_WAIT_MAX_ATTEMPTS;
  const startedRealMs = Date.now();
  const currentNowMs = () => nowMs + Math.max(0, Date.now() - startedRealMs);

  const isFreshEnough = (payload: ChatGptSealedPayload, refNowMs: number): boolean => {
    if (options?.staleAccessToken && payload.accessToken !== options.staleAccessToken) {
      return true;
    }
    if (!options?.force && payload.expiresAt !== undefined && payload.expiresAt - refNowMs >= REFRESH_SKEW_MS) {
      return true;
    }
    return false;
  };

  let leaseAcquired = await tryAcquireRefreshLease(env.ERRORS_DB, initialRow.id, ownerId, currentNowMs());
  if (!leaseAcquired) {
    // Another worker is currently refreshing this connection; wait for its committed update
    // rather than submitting a duplicate refresh token to OpenAI.
    for (let attempt = 0; attempt < maxWaits; attempt++) {
      await waitMs(pollMs);
      const latest = await readConnectionRow();
      if (!latest || latest.status !== "connected") {
        return {
          ok: false,
          error: latest?.last_error || "ChatGPT account is not connected"
        };
      }
      const tickNow = currentNowMs();
      if (latest.updated_at !== initialRow.updated_at) {
        if (latest.encrypted_payload === initialRow.encrypted_payload) {
          // Owner recorded a transient error without replacing credentials; propagate failure
          // instead of returning the unchanged stale token as a successful refresh.
          return {
            ok: false,
            error: latest.last_error || "ChatGPT token refresh failed temporarily"
          };
        }
        const latestPayload = await openAdminSecret<ChatGptSealedPayload>(env, aad, latest.encrypted_payload);
        if (latestPayload && isFreshEnough(latestPayload, tickNow)) {
          return { ok: true, connectionId: latest.id, payload: latestPayload };
        }
      }
      leaseAcquired = await tryAcquireRefreshLease(env.ERRORS_DB, initialRow.id, ownerId, tickNow);
      if (leaseAcquired) break;
    }
  }

  if (!leaseAcquired) {
    const latest = await readConnectionRow();
    if (latest && latest.status === "connected" && latest.updated_at !== initialRow.updated_at) {
      if (latest.encrypted_payload === initialRow.encrypted_payload) {
        return {
          ok: false,
          error: latest.last_error || "ChatGPT token refresh failed temporarily"
        };
      }
      const latestPayload = await openAdminSecret<ChatGptSealedPayload>(env, aad, latest.encrypted_payload);
      if (latestPayload && isFreshEnough(latestPayload, currentNowMs())) {
        return { ok: true, connectionId: latest.id, payload: latestPayload };
      }
    }
    return { ok: false, error: "ChatGPT token refresh is already in progress; please retry." };
  }

  let holdLeaseOnUnknownOutcome = false;
  try {
    // Re-read authoritative row under the per-connection lease so we never use a stale refresh token.
    const row = await readConnectionRow();
    if (!row || row.status !== "connected") {
      return { ok: false, error: "ChatGPT account is not connected" };
    }

    const current = await openAdminSecret<ChatGptSealedPayload>(env, aad, row.encrypted_payload);
    if (!current) return { ok: false, error: "Stored ChatGPT credentials could not be decrypted" };

    // If another worker already committed a refreshed token right before we acquired the lease, reuse it.
    if (row.updated_at !== initialRow.updated_at && isFreshEnough(current, currentNowMs())) {
      return { ok: true, connectionId: row.id, payload: current };
    }
    if (options?.staleAccessToken && current.accessToken !== options.staleAccessToken) {
      return { ok: true, connectionId: row.id, payload: current };
    }
    if (!current.refreshToken) return { ok: false, error: "No refresh token available; sign in again" };

    // Ensure full lease budget right before dispatching the bounded provider refresh request.
    const preFetchNow = currentNowMs();
    if (!(await renewRefreshLease(env.ERRORS_DB, row.id, ownerId, preFetchNow, REFRESH_LEASE_MS))) {
      return { ok: false, error: "ChatGPT refresh lease expired before provider exchange; please retry." };
    }

    const isSiwc = current.authMethod === "siwc";
    let resp: Response;
    let body: Record<string, unknown> | undefined;
    try {
      if (isSiwc) {
        const clientId = current.siwcClientId?.trim() || env.OPENAI_SIWC_CLIENT_ID?.trim();
        if (!clientId) {
          return { ok: false, error: "Sign in with ChatGPT client_id is missing; reconnect this account." };
        }
        const form = new URLSearchParams({
          grant_type: "refresh_token",
          refresh_token: current.refreshToken,
          client_id: clientId,
          resource: SIWC_RESOURCE
        });
        if (env.OPENAI_SIWC_CLIENT_SECRET?.trim() && env.OPENAI_SIWC_CLIENT_ID?.trim() === clientId) {
          form.set("client_secret", env.OPENAI_SIWC_CLIENT_SECRET.trim());
        }
        resp = await fetch(SIWC_TOKEN_URL, {
          method: "POST",
          headers: { "content-type": "application/x-www-form-urlencoded", accept: "application/json" },
          body: form.toString(),
          signal: AbortSignal.timeout(REFRESH_FETCH_TIMEOUT_MS)
        });
      } else {
        resp = await fetch(OPENAI_TOKEN_URL, {
          method: "POST",
          headers: { "content-type": "application/json", accept: "application/json" },
          body: JSON.stringify({
            client_id: OPENAI_CLIENT_ID,
            grant_type: "refresh_token",
            refresh_token: current.refreshToken,
            scope: "openid profile email"
          }),
          signal: AbortSignal.timeout(REFRESH_FETCH_TIMEOUT_MS)
        });
      }
      body = await readJsonWithTimeout(resp, REFRESH_BODY_TIMEOUT_MS);
    } catch (err) {
      // Provider outcome is unknown (timeout / transport reset). Do NOT mark needs_reconnect
      // and hold the lease briefly so another caller doesn't immediately submit the same rotating token.
      holdLeaseOnUnknownOutcome = true;
      await renewRefreshLease(env.ERRORS_DB, row.id, ownerId, currentNowMs(), REFRESH_UNKNOWN_HOLD_MS).catch(
        () => undefined
      );
      const detail = err instanceof Error ? err.message : String(err);
      return { ok: false, error: `OpenAI token refresh timed out or failed transiently (${detail})` };
    }

    const commitNow = currentNowMs();
    const stillOwnsLease = await renewRefreshLease(env.ERRORS_DB, row.id, ownerId, commitNow, REFRESH_LEASE_MS);
    if (!stillOwnsLease) {
      // Lease lapsed while in flight; never clobber a newer owner's state.
      const latest = await readConnectionRow();
      if (
        latest &&
        latest.status === "connected" &&
        latest.updated_at !== row.updated_at &&
        latest.encrypted_payload !== row.encrypted_payload
      ) {
        const latestPayload = await openAdminSecret<ChatGptSealedPayload>(env, aad, latest.encrypted_payload);
        if (latestPayload && isFreshEnough(latestPayload, commitNow)) {
          return { ok: true, connectionId: row.id, payload: latestPayload };
        }
      }
      return { ok: false, error: "ChatGPT refresh lease was superseded; please retry." };
    }

    const nextUpdatedAt = Math.max(commitNow, row.updated_at + 1);
    if (!resp.ok || !body || typeof body.access_token !== "string") {
      const errMsg =
        (typeof body?.error_description === "string" && body.error_description) ||
        (typeof body?.error === "string" && body.error) ||
        `OpenAI token refresh failed (HTTP ${resp.status})`;
      const permanent = resp.status === 400 || resp.status === 401;
      if (permanent) {
        await env.ERRORS_DB.prepare(
          `UPDATE admin_connections
           SET status = 'needs_reconnect', last_error = ?1, updated_at = ?2
           WHERE id = ?3 AND status = 'connected' AND updated_at = ?4
             AND EXISTS (
               SELECT 1 FROM admin_refresh_locks
               WHERE connection_id = ?3 AND owner_id = ?5 AND expires_at > ?6
             )`
        )
          .bind(errMsg, nextUpdatedAt, row.id, row.updated_at, ownerId, commitNow)
          .run();
      } else {
        // Temporary provider failure (429 / 5xx / transient malformed body): keep the connection
        // in `connected` so future refreshes can recover automatically once the provider heals,
        // while recording the error and placing the pool entry into cooldown so other accounts take over.
        await ensurePoolStatsTable(env);
        const retryAfterSec = Number(resp.headers.get("retry-after") ?? "");
        const cooldownMs =
          Number.isFinite(retryAfterSec) && retryAfterSec > 0
            ? Math.min(Math.max(retryAfterSec * 1000, 15_000), 5 * 60_000)
            : resp.status === 429
              ? 60_000
              : 30_000;
        const cooldownUntil = commitNow + cooldownMs;
        await env.ERRORS_DB.batch([
          env.ERRORS_DB.prepare(
            `UPDATE admin_connections
             SET last_error = ?1, updated_at = ?2
             WHERE id = ?3 AND status = 'connected' AND updated_at = ?4
               AND EXISTS (
                 SELECT 1 FROM admin_refresh_locks
                 WHERE connection_id = ?3 AND owner_id = ?5 AND expires_at > ?6
               )`
          ).bind(errMsg.slice(0, 320), nextUpdatedAt, row.id, row.updated_at, ownerId, commitNow),
          env.ERRORS_DB.prepare(
            `INSERT INTO admin_chatgpt_pool_stats
               (connection_id, owner_user_id, owner_email, auth_method, enabled, last_used_at, use_count, error_count, rate_limited_until, last_status_code, updated_at)
             SELECT ?1, '', NULL, ?2, 1, ?3, 0, 1, ?4, ?5, ?3
             FROM (SELECT 1)
             WHERE changes() > 0
             ON CONFLICT(connection_id) DO UPDATE SET
               error_count = admin_chatgpt_pool_stats.error_count + 1,
               rate_limited_until = MAX(admin_chatgpt_pool_stats.rate_limited_until, excluded.rate_limited_until),
               last_status_code = excluded.last_status_code,
               updated_at = excluded.updated_at`
          ).bind(row.id, normalizeAuthMethod(current.authMethod), commitNow, cooldownUntil, resp.status || 503)
        ]);
      }
      return { ok: false, error: errMsg };
    }

    const nextIdToken = typeof body.id_token === "string" ? body.id_token : current.idToken;
    const nextAccessToken = body.access_token;
    const nextRefreshToken = typeof body.refresh_token === "string" ? body.refresh_token : current.refreshToken;
    const id = extractChatGptIdentity(nextIdToken, nextAccessToken);
    const expiresIn = typeof body.expires_in === "number" ? body.expires_in * 1000 : undefined;
    const grantedScopes =
      typeof body.scope === "string" && body.scope.trim()
        ? body.scope.trim().split(/\s+/)
        : current.grantedScopes;
    const next: ChatGptSealedPayload = {
      accessToken: nextAccessToken,
      refreshToken: nextRefreshToken,
      ...(nextIdToken ? { idToken: nextIdToken } : {}),
      accountId: id.accountId ?? current.accountId,
      email: id.email ?? current.email,
      plan: id.plan ?? current.plan,
      expiresAt: id.expiresAt ?? (expiresIn ? commitNow + expiresIn : current.expiresAt),
      lastRefresh: nextUpdatedAt,
      ...(current.authMethod ? { authMethod: current.authMethod } : {}),
      ...(current.siwcClientId ? { siwcClientId: current.siwcClientId } : {}),
      ...(current.siwcHostId ? { siwcHostId: current.siwcHostId } : {}),
      ...(grantedScopes ? { grantedScopes } : {})
    };
    const sealed = await sealAdminSecret(env, aad, next);
    const updated = await env.ERRORS_DB.prepare(
      `UPDATE admin_connections
       SET account_label = ?1,
           account_email = ?2,
           account_id = ?3,
           plan = ?4,
           encrypted_payload = ?5,
           expires_at = ?6,
           last_refresh_at = ?7,
           last_error = NULL,
           updated_at = ?8
       WHERE id = ?9 AND status = 'connected' AND updated_at = ?10
         AND EXISTS (
           SELECT 1 FROM admin_refresh_locks
           WHERE connection_id = ?9 AND owner_id = ?11 AND expires_at > ?12
         )`
    )
      .bind(
        next.email ?? next.accountId ?? "ChatGPT Account",
        next.email ?? null,
        next.accountId ?? null,
        next.plan ?? null,
        sealed,
        next.expiresAt ?? null,
        next.lastRefresh,
        nextUpdatedAt,
        row.id,
        row.updated_at,
        ownerId,
        commitNow
      )
      .run();

    if ((updated.meta?.changes ?? 0) === 0) {
      const latest = await env.ERRORS_DB.prepare(
        `SELECT status, encrypted_payload FROM admin_connections WHERE id = ?`
      )
        .bind(row.id)
        .first<{ status: string; encrypted_payload: string }>()
        .catch(() => null);
      if (!latest || latest.status !== "connected") {
        return { ok: false, error: "ChatGPT account was disconnected during token refresh" };
      }
      const latestPayload = await openAdminSecret<ChatGptSealedPayload>(env, aad, latest.encrypted_payload);
      if (latestPayload) {
        return { ok: true, connectionId: row.id, payload: latestPayload };
      }
    }
    return { ok: true, connectionId: row.id, payload: next };
  } finally {
    if (!holdLeaseOnUnknownOutcome) {
      await releaseRefreshLease(env.ERRORS_DB, initialRow.id, ownerId);
    }
  }
};

/**
 * Resolve the balanced pool of ALL connected ChatGPT accounts across ALL admin users,
 * ordered by least-recently-used healthy accounts first (with rate-limited accounts
 * deferred to the tail), plus the optional workspace OpenAI API key fallback.
 */
export const resolveAdminLlmPool = async (
  env: Env,
  nowMs = Date.now(),
  preferred?: "chatgpt" | "openai_api"
): Promise<ResolvedAdminLlmPool> => {
  if (!env.ERRORS_DB) return { pool: [] };

  const [rows, keyRow] = await Promise.all([
    listAllChatGptConnectionRows(env),
    env.ERRORS_DB.prepare(
      `SELECT status, encrypted_payload FROM admin_connections WHERE id = ?`
    )
      .bind(WORKSPACE_OPENAI_KEY_ID)
      .first<{ status: string; encrypted_payload: string }>()
      .catch(() => null)
  ]);

  // Filter to connected & enabled rows across ALL admins, then sort LRU (healthy first)
  const eligibleRows = rows
    .filter((r) => r.status === "connected" && (r.stats_enabled === null || r.stats_enabled !== 0))
    .sort((a, b) => {
      const aCooling = (a.stats_rate_limited_until ?? 0) > nowMs ? 1 : 0;
      const bCooling = (b.stats_rate_limited_until ?? 0) > nowMs ? 1 : 0;
      if (aCooling !== bCooling) return aCooling - bCooling;
      if (aCooling === 1) {
        // Both cooling down: pick the one expiring soonest
        return (a.stats_rate_limited_until ?? 0) - (b.stats_rate_limited_until ?? 0);
      }
      const aLast = Number(a.stats_last_used_at ?? 0) || 0;
      const bLast = Number(b.stats_last_used_at ?? 0) || 0;
      if (aLast !== bLast) return aLast - bLast;
      const aUses = Number(a.stats_use_count ?? 0) || 0;
      const bUses = Number(b.stats_use_count ?? 0) || 0;
      if (aUses !== bUses) return aUses - bUses;
      return a.id.localeCompare(b.id);
    });

  const healthyPool: ResolvedLlmCredential[] = [];
  const coolingPool: ResolvedLlmCredential[] = [];

  for (const row of eligibleRows) {
    let payload = await openAdminSecret<ChatGptSealedPayload>(env, aadForChatGptRow(row.id), row.encrypted_payload);
    if (!payload) continue;
    const isCooling = (row.stats_rate_limited_until ?? 0) > nowMs;
    const expiringSoon = payload.expiresAt !== undefined && payload.expiresAt - nowMs < REFRESH_SKEW_MS;
    if (expiringSoon) {
      if (isCooling) {
        // Honor recorded provider cooldown: skip redundant token-endpoint calls during cooldown,
        // and omit the cooling row entirely if its access token is already expired.
        if (payload.expiresAt !== undefined && payload.expiresAt <= nowMs) {
          continue;
        }
      } else if (payload.refreshToken) {
        const refreshed = await refreshStoredChatGptToken(env, nowMs, row.id);
        if (refreshed.ok) {
          payload = refreshed.payload;
        } else {
          // Skip broken account so another healthy admin's account handles the review
          continue;
        }
      }
    }
    const authMethod = normalizeAuthMethod(payload.authMethod ?? row.stats_auth_method);
    const cred: ResolvedLlmCredential = {
      kind: "chatgpt",
      connectionId: row.id,
      authMethod,
      apiEndpoint: authMethod === "siwc" ? OPENAI_RESPONSES_URL : CHATGPT_RESPONSES_URL,
      accessToken: payload.accessToken,
      ...(payload.accountId ? { accountId: payload.accountId } : {}),
      ...(payload.email ? { email: payload.email } : {}),
      ...(row.stats_owner_email ? { ownerEmail: row.stats_owner_email } : {})
    };
    if (isCooling) {
      coolingPool.push(cred);
    } else {
      healthyPool.push(cred);
    }
  }

  // Only include cooling accounts at the very end if we have any, so healthy accounts always take priority
  const chatgptPool = healthyPool.length > 0 ? healthyPool : coolingPool;

  let openaiApi: ResolvedLlmCredential | undefined;
  if (keyRow && keyRow.status === "connected") {
    const opened = await openAdminSecret<OpenAiKeySealedPayload>(
      env,
      WORKSPACE_OPENAI_KEY_AAD,
      keyRow.encrypted_payload
    );
    if (opened?.apiKey) {
      openaiApi = { kind: "openai_api", apiKey: opened.apiKey };
    }
  }

  if (preferred === "openai_api") {
    const combined = [...(openaiApi ? [openaiApi] : []), ...chatgptPool];
    return {
      pool: combined,
      primary: combined[0],
      fallback: combined[1]
    };
  }

  return {
    pool: chatgptPool,
    primary: chatgptPool[0] ?? openaiApi,
    fallback: chatgptPool.length > 0 ? openaiApi : undefined
  };
};

/** Resolve active LLM credentials for the PR reviewer (balanced ChatGPT pool preferred, OpenAI API key fallback). */
export const resolveAdminLlmCredentials = async (
  env: Env,
  nowMs = Date.now(),
  preferred?: "chatgpt" | "openai_api"
): Promise<{ readonly primary?: ResolvedLlmCredential; readonly fallback?: ResolvedLlmCredential }> => {
  const { primary, fallback } = await resolveAdminLlmPool(env, nowMs, preferred);
  return { primary, fallback };
};

interface PkceStatePayload {
  readonly v: 1;
  readonly typ: "chatgpt_pkce";
  readonly verifier: string;
  readonly state: string;
  readonly exp: number;
}

interface SiwcStatePayload {
  readonly v: 1;
  readonly typ: "chatgpt_siwc";
  readonly mode: "web_redirect" | "dynamic_loopback";
  readonly verifier: string;
  readonly state: string;
  readonly nonce: string;
  readonly redirectUri: string;
  readonly clientId: string;
  readonly hostId?: string;
  readonly ownerUserId: string;
  readonly ownerEmail: string;
  readonly exp: number;
}

const getOrCreateSiwcHostId = async (env: Env, nowMs: number): Promise<string> => {
  if (!env.ERRORS_DB) return `urn:uuid:${crypto.randomUUID()}`;
  const existing = await env.ERRORS_DB.prepare(
    `SELECT account_id FROM admin_connections WHERE id = ?`
  )
    .bind(SIWC_HOST_META_ID)
    .first<{ account_id: string | null }>()
    .catch(() => null);
  if (existing?.account_id?.startsWith("urn:uuid:")) {
    return existing.account_id;
  }
  const fresh = `urn:uuid:${crypto.randomUUID()}`;
  await env.ERRORS_DB.prepare(
    `INSERT INTO admin_connections
       (id, scope, owner_user_id, provider, status, account_label, account_id, encrypted_payload, created_at, updated_at)
     VALUES (?, 'meta', '', 'chatgpt_meta', 'connected', 'SIWC Host ID', ?, '', ?, ?)
     ON CONFLICT(id) DO NOTHING`
  )
    .bind(SIWC_HOST_META_ID, fresh, nowMs, nowMs)
    .run()
    .catch(() => undefined);
  const reread = await env.ERRORS_DB.prepare(
    `SELECT account_id FROM admin_connections WHERE id = ?`
  )
    .bind(SIWC_HOST_META_ID)
    .first<{ account_id: string | null }>()
    .catch(() => null);
  return reread?.account_id?.startsWith("urn:uuid:") ? reread.account_id : fresh;
};

const parseCallbackCode = (
  rawInput: string
): { readonly code: string; readonly state?: string; readonly clientId?: string } | { readonly error: string } => {
  const trimmed = rawInput.trim();
  if (!trimmed) return { error: "Paste the callback URL or authorization code." };
  if (trimmed.startsWith("http://") || trimmed.startsWith("https://")) {
    try {
      const parsed = new URL(trimmed);
      const err = parsed.searchParams.get("error");
      if (err) {
        return { error: parsed.searchParams.get("error_description") || err };
      }
      const code = parsed.searchParams.get("code")?.trim();
      const state = parsed.searchParams.get("state")?.trim() || undefined;
      const clientId = parsed.searchParams.get("client_id")?.trim() || undefined;
      if (!code) return { error: "Callback URL does not contain a `code` query parameter." };
      return {
        code,
        ...(state ? { state } : {}),
        ...(clientId ? { clientId } : {})
      };
    } catch {
      return { error: "Invalid callback URL." };
    }
  }
  return { code: trimmed };
};

const exchangeOpenAiAuthCode = async (
  code: string,
  codeVerifier: string,
  authMethod: ChatGptAuthMethod
): Promise<
  | { readonly ok: true; readonly payload: ChatGptSealedPayload }
  | { readonly ok: false; readonly error: string }
> => {
  const form = new URLSearchParams({
    grant_type: "authorization_code",
    code,
    redirect_uri: OPENAI_REDIRECT_URI,
    client_id: OPENAI_CLIENT_ID,
    code_verifier: codeVerifier
  });
  const resp = await fetch(OPENAI_TOKEN_URL, {
    method: "POST",
    headers: { "content-type": "application/x-www-form-urlencoded", accept: "application/json" },
    body: form.toString()
  });
  const body = (await resp.json().catch(() => undefined)) as Record<string, unknown> | undefined;
  if (!resp.ok || !body || typeof body.access_token !== "string") {
    const msg =
      (typeof body?.error_description === "string" && body.error_description) ||
      (typeof body?.error === "string" && body.error) ||
      `OpenAI token exchange failed (HTTP ${resp.status})`;
    return { ok: false, error: msg };
  }
  const nowMs = Date.now();
  const idToken = typeof body.id_token === "string" ? body.id_token : undefined;
  const refreshToken = typeof body.refresh_token === "string" ? body.refresh_token : undefined;
  const id = extractChatGptIdentity(idToken, body.access_token);
  const expiresIn = typeof body.expires_in === "number" ? body.expires_in * 1000 : undefined;
  return {
    ok: true,
    payload: {
      accessToken: body.access_token,
      ...(refreshToken ? { refreshToken } : {}),
      ...(idToken ? { idToken } : {}),
      ...(id.accountId ? { accountId: id.accountId } : {}),
      ...(id.email ? { email: id.email } : {}),
      ...(id.plan ? { plan: id.plan } : {}),
      expiresAt: id.expiresAt ?? (expiresIn ? nowMs + expiresIn : nowMs + 3600_000),
      lastRefresh: nowMs,
      authMethod
    }
  };
};

const exchangeSiwcAuthCode = async (
  env: Env,
  params: {
    readonly code: string;
    readonly codeVerifier: string;
    readonly redirectUri: string;
    readonly clientId: string;
    readonly hostId?: string;
  }
): Promise<
  | { readonly ok: true; readonly payload: ChatGptSealedPayload }
  | { readonly ok: false; readonly error: string }
> => {
  const form = new URLSearchParams({
    grant_type: "authorization_code",
    code: params.code,
    redirect_uri: params.redirectUri,
    client_id: params.clientId,
    code_verifier: params.codeVerifier,
    resource: SIWC_RESOURCE
  });
  if (
    env.OPENAI_SIWC_CLIENT_SECRET?.trim() &&
    env.OPENAI_SIWC_CLIENT_ID?.trim() === params.clientId
  ) {
    form.set("client_secret", env.OPENAI_SIWC_CLIENT_SECRET.trim());
  }

  const resp = await fetch(SIWC_TOKEN_URL, {
    method: "POST",
    headers: { "content-type": "application/x-www-form-urlencoded", accept: "application/json" },
    body: form.toString()
  });
  const body = (await resp.json().catch(() => undefined)) as Record<string, unknown> | undefined;
  if (!resp.ok || !body || typeof body.access_token !== "string") {
    const msg =
      (typeof body?.error_description === "string" && body.error_description) ||
      (typeof body?.error === "string" && body.error) ||
      `Sign in with ChatGPT token exchange failed (HTTP ${resp.status})`;
    return { ok: false, error: msg };
  }

  const nowMs = Date.now();
  const accessToken = body.access_token;
  const idToken = typeof body.id_token === "string" ? body.id_token : undefined;
  const refreshToken = typeof body.refresh_token === "string" ? body.refresh_token : undefined;
  const grantedScopes =
    typeof body.scope === "string" && body.scope.trim() ? body.scope.trim().split(/\s+/) : undefined;

  let id = extractChatGptIdentity(idToken, accessToken);
  if (!id.email) {
    const infoResp = await fetch(SIWC_USERINFO_URL, {
      headers: { authorization: `Bearer ${accessToken}`, accept: "application/json" }
    }).catch(() => undefined);
    if (infoResp?.ok) {
      const info = (await infoResp.json().catch(() => undefined)) as Record<string, unknown> | undefined;
      const infoEmail = typeof info?.email === "string" ? info.email : undefined;
      const infoSub = typeof info?.sub === "string" ? info.sub : undefined;
      id = {
        ...id,
        ...(infoEmail ? { email: infoEmail } : {}),
        ...(!id.accountId && infoSub ? { accountId: infoSub } : {})
      };
    }
  }

  const expiresIn = typeof body.expires_in === "number" ? body.expires_in * 1000 : undefined;
  const issuedClientId =
    (typeof body.client_id === "string" && body.client_id.trim()) || params.clientId;

  return {
    ok: true,
    payload: {
      accessToken,
      ...(refreshToken ? { refreshToken } : {}),
      ...(idToken ? { idToken } : {}),
      ...(id.accountId ? { accountId: id.accountId } : {}),
      ...(id.email ? { email: id.email } : {}),
      ...(id.plan ? { plan: id.plan } : {}),
      expiresAt: id.expiresAt ?? (expiresIn ? nowMs + expiresIn : nowMs + 3600_000),
      lastRefresh: nowMs,
      authMethod: "siwc",
      siwcClientId: issuedClientId,
      ...(params.hostId ? { siwcHostId: params.hostId } : {}),
      ...(grantedScopes ? { grantedScopes } : {})
    }
  };
};

/** Handle `/api/connections/chatgpt/*` and `/connections/chatgpt/siwc/callback` routes on the admin host. */
export const handleAdminChatGptApi = async (
  request: Request,
  env: Env,
  url: URL,
  nowMs = Date.now()
): Promise<Response | undefined> => {
  // 1-click official Sign in with ChatGPT web OAuth callback (when OPENAI_SIWC_CLIENT_ID is configured)
  if (url.pathname === SIWC_WEB_CALLBACK_PATH && request.method === "GET") {
    const clearStateHeader = clearCookie(siwcStateCookieName(url), url);
    const redirectWith = (params: Record<string, string>): Response => {
      const target = new URL("/settings/connections", url.origin);
      for (const [k, v] of Object.entries(params)) target.searchParams.set(k, v);
      const headers = new Headers({ location: target.toString(), "cache-control": "no-store" });
      headers.append("set-cookie", clearStateHeader);
      return new Response(null, { status: 302, headers });
    };

    const auth = await resolveAdminAuth(request, env, url, nowMs);
    if (!auth.ok) {
      return redirectWith({ chatgpt_error: "Sign in to Zeron Admin first, then retry Sign in with ChatGPT." });
    }
    const secret = signingSecret(env);
    if (!secret || !env.ERRORS_DB) {
      return redirectWith({ chatgpt_error: "Admin auth or database is not configured." });
    }

    const errParam = url.searchParams.get("error");
    if (errParam) {
      return redirectWith({
        chatgpt_error: url.searchParams.get("error_description") || errParam
      });
    }

    const cookies = parseCookies(request.headers.get("cookie"));
    const saved = await verifyCookiePayload<SiwcStatePayload>(
      secret,
      cookies[siwcStateCookieName(url)],
      "chatgpt_siwc"
    );
    const code = url.searchParams.get("code")?.trim();
    const state = url.searchParams.get("state")?.trim();
    const callbackClientId = url.searchParams.get("client_id")?.trim();
    if (
      !saved ||
      saved.typ !== "chatgpt_siwc" ||
      saved.exp <= nowMs ||
      !code ||
      !state ||
      saved.state !== state ||
      saved.ownerUserId !== auth.actor.userId
    ) {
      return redirectWith({
        chatgpt_error: "Sign in with ChatGPT session expired or mismatched. Please click Sign in with ChatGPT again."
      });
    }

    const exchanged = await exchangeSiwcAuthCode(env, {
      code,
      codeVerifier: saved.verifier,
      redirectUri: saved.redirectUri,
      clientId: callbackClientId || saved.clientId,
      hostId: saved.hostId
    });
    if (!exchanged.ok) {
      return redirectWith({ chatgpt_error: exchanged.error });
    }
    await saveChatGptPayload(env, auth.actor, exchanged.payload, "siwc", nowMs);
    return redirectWith({
      chatgpt: "connected",
      ...(exchanged.payload.email ? { chatgpt_email: exchanged.payload.email } : {})
    });
  }

  if (!url.pathname.startsWith("/api/connections/chatgpt")) return undefined;

  const auth = await resolveAdminAuth(request, env, url, nowMs);
  if (!auth.ok) return json({ error: auth.reason }, auth.status);
  if (!checkAdminCsrf(request, url, auth.actor)) return json({ error: "csrf_failed" }, 403);
  if (!env.ERRORS_DB) return json({ error: "db_not_configured" }, 503);

  const sub = url.pathname.slice("/api/connections/chatgpt".length);

  // GET /api/connections/chatgpt
  if ((sub === "" || sub === "/") && request.method === "GET") {
    return json(await getChatGptConnectionStatus(env, auth.actor.userId, url.origin, nowMs));
  }

  // POST /api/connections/chatgpt/siwc/start — Official "Sign in with ChatGPT" flow
  if (sub === "/siwc/start" && request.method === "POST") {
    const secret = signingSecret(env);
    if (!secret) return json({ error: "signing_secret_unavailable" }, 503);

    const configuredClientId = env.OPENAI_SIWC_CLIENT_ID?.trim();
    const mode: "web_redirect" | "dynamic_loopback" = configuredClientId ? "web_redirect" : "dynamic_loopback";
    const verifier = randomToken(32);
    const challenge = await sha256Base64Url(verifier);
    const state = randomToken(24);
    const nonce = randomToken(24);
    const redirectUri =
      mode === "web_redirect" ? `${url.origin}${SIWC_WEB_CALLBACK_PATH}` : SIWC_LOOPBACK_REDIRECT_URI;
    const hostId = mode === "dynamic_loopback" ? await getOrCreateSiwcHostId(env, nowMs) : undefined;
    const clientId = configuredClientId || SIWC_DYNAMIC_CLIENT_ID;
    const expiresAt = nowMs + SIWC_STATE_TTL_SECONDS * 1000;

    const statePayload: SiwcStatePayload = {
      v: 1,
      typ: "chatgpt_siwc",
      mode,
      verifier,
      state,
      nonce,
      redirectUri,
      clientId,
      ...(hostId ? { hostId } : {}),
      ownerUserId: auth.actor.userId,
      ownerEmail: auth.actor.email,
      exp: expiresAt
    };
    const stateToken = await signCookiePayload(secret, statePayload, "chatgpt_siwc");

    const authUrl = new URL(SIWC_AUTHORIZE_URL);
    authUrl.searchParams.set("response_type", "code");
    authUrl.searchParams.set("client_id", clientId);
    if (mode === "dynamic_loopback") {
      authUrl.searchParams.set("agent_name_hint", "Zeron Admin");
      if (hostId) authUrl.searchParams.set("ext_agent_host_id", hostId);
    }
    authUrl.searchParams.set("redirect_uri", redirectUri);
    authUrl.searchParams.set("scope", SIWC_SCOPES);
    authUrl.searchParams.set("resource", SIWC_RESOURCE);
    authUrl.searchParams.set("code_challenge", challenge);
    authUrl.searchParams.set("code_challenge_method", "S256");
    authUrl.searchParams.set("state", state);
    authUrl.searchParams.set("nonce", nonce);

    const extraHeaders =
      mode === "web_redirect"
        ? { "set-cookie": formatCookie(siwcStateCookieName(url), stateToken, url, SIWC_STATE_TTL_SECONDS) }
        : undefined;

    return json(
      {
        mode,
        authorizeUrl: authUrl.toString(),
        redirectUri,
        stateToken,
        expiresAt
      },
      200,
      extraHeaders
    );
  }

  // POST /api/connections/chatgpt/siwc/complete — Complete dynamic loopback SIWC registration
  if (sub === "/siwc/complete" && request.method === "POST") {
    const secret = signingSecret(env);
    if (!secret) return json({ error: "signing_secret_unavailable" }, 503);
    const body = (await request.json().catch(() => null)) as
      | {
          readonly callbackUrl?: string;
          readonly code?: string;
          readonly clientId?: string;
          readonly stateToken?: string;
        }
      | null;
    if (!body?.stateToken) return json({ error: "bad_request", message: "Missing SIWC session state." }, 400);
    const saved = await verifyCookiePayload<SiwcStatePayload>(secret, body.stateToken, "chatgpt_siwc");
    if (!saved || saved.typ !== "chatgpt_siwc" || saved.exp <= nowMs) {
      return json(
        { error: "expired", message: "Sign in with ChatGPT session expired. Start a fresh sign-in." },
        400
      );
    }
    const parsed = parseCallbackCode(body.callbackUrl ?? body.code ?? "");
    if ("error" in parsed) return json({ error: "bad_request", message: parsed.error }, 400);
    if (parsed.state && parsed.state !== saved.state) {
      return json({ error: "state_mismatch", message: "OAuth state mismatch. Start a fresh sign-in." }, 400);
    }

    const effectiveClientId = parsed.clientId || body.clientId?.trim() || saved.clientId;
    const exchanged = await exchangeSiwcAuthCode(env, {
      code: parsed.code,
      codeVerifier: saved.verifier,
      redirectUri: saved.redirectUri,
      clientId: effectiveClientId,
      hostId: saved.hostId
    });
    if (!exchanged.ok) return json({ error: "oauth_failed", message: exchanged.error }, 400);

    const addedId = await saveChatGptPayload(env, auth.actor, exchanged.payload, "siwc", nowMs);
    const connection = await getChatGptConnectionStatus(env, auth.actor.userId, url.origin, nowMs);
    return json({
      ok: true,
      addedAccountId: addedId,
      connection
    });
  }

  // POST /api/connections/chatgpt/oauth/start — Codex OAuth PKCE browser flow
  if (sub === "/oauth/start" && request.method === "POST") {
    const secret = signingSecret(env);
    if (!secret) return json({ error: "signing_secret_unavailable" }, 503);
    const verifier = randomToken(32);
    const challenge = await sha256Base64Url(verifier);
    const state = randomToken(24);
    const stateToken = await signCookiePayload(
      secret,
      {
        v: 1,
        typ: "chatgpt_pkce",
        verifier,
        state,
        exp: nowMs + 15 * 60_000
      } satisfies PkceStatePayload,
      "chatgpt_pkce"
    );

    const authUrl = new URL(`${OPENAI_ISSUER}/oauth/authorize`);
    authUrl.searchParams.set("response_type", "code");
    authUrl.searchParams.set("client_id", OPENAI_CLIENT_ID);
    authUrl.searchParams.set("redirect_uri", OPENAI_REDIRECT_URI);
    authUrl.searchParams.set("scope", "openid profile email offline_access");
    authUrl.searchParams.set("code_challenge", challenge);
    authUrl.searchParams.set("code_challenge_method", "S256");
    authUrl.searchParams.set("id_token_add_organizations", "true");
    authUrl.searchParams.set("codex_cli_simplified_flow", "true");
    authUrl.searchParams.set("originator", "zeron_admin");
    authUrl.searchParams.set("state", state);

    return json({
      authorizeUrl: authUrl.toString(),
      redirectUri: OPENAI_REDIRECT_URI,
      stateToken,
      expiresAt: nowMs + 15 * 60_000
    });
  }

  // POST /api/connections/chatgpt/oauth/complete
  if (sub === "/oauth/complete" && request.method === "POST") {
    const secret = signingSecret(env);
    if (!secret) return json({ error: "signing_secret_unavailable" }, 503);
    const body = (await request.json().catch(() => null)) as
      | { readonly callbackUrl?: string; readonly code?: string; readonly stateToken?: string }
      | null;
    if (!body?.stateToken) return json({ error: "bad_request", message: "Missing OAuth session state." }, 400);
    const saved = await verifyCookiePayload<PkceStatePayload>(secret, body.stateToken, "chatgpt_pkce");
    if (!saved || saved.typ !== "chatgpt_pkce" || saved.exp <= nowMs) {
      return json({ error: "expired", message: "ChatGPT sign-in session expired. Click Sign in with ChatGPT again." }, 400);
    }
    const parsed = parseCallbackCode(body.callbackUrl ?? body.code ?? "");
    if ("error" in parsed) return json({ error: "bad_request", message: parsed.error }, 400);
    if (parsed.state && parsed.state !== saved.state) {
      return json({ error: "state_mismatch", message: "OAuth state mismatch. Start a fresh sign-in." }, 400);
    }
    const exchanged = await exchangeOpenAiAuthCode(parsed.code, saved.verifier, "codex_oauth");
    if (!exchanged.ok) return json({ error: "oauth_failed", message: exchanged.error }, 400);
    const addedId = await saveChatGptPayload(env, auth.actor, exchanged.payload, "codex_oauth", nowMs);
    return json({
      ok: true,
      addedAccountId: addedId,
      connection: await getChatGptConnectionStatus(env, auth.actor.userId, url.origin, nowMs)
    });
  }

  // POST /api/connections/chatgpt/device/start
  if (sub === "/device/start" && request.method === "POST") {
    const resp = await fetch(OPENAI_DEVICE_USERCODE_URL, {
      method: "POST",
      headers: { "content-type": "application/json", accept: "application/json" },
      body: JSON.stringify({ client_id: OPENAI_CLIENT_ID })
    });
    const body = (await resp.json().catch(() => undefined)) as Record<string, unknown> | undefined;
    if (!resp.ok || !body || typeof body.device_auth_id !== "string" || typeof body.user_code !== "string") {
      return json(
        {
          error: "upstream",
          message:
            (typeof body?.error === "string" && body.error) ||
            `OpenAI device login unavailable (HTTP ${resp.status}). Use Sign in with ChatGPT or auth.json import.`
        },
        502
      );
    }
    const intervalSecs = Math.max(3, Number(body.interval ?? 5) || 5);
    return json({
      deviceAuthId: body.device_auth_id,
      userCode: body.user_code,
      verificationUri: OPENAI_DEVICE_VERIFY_URL,
      intervalSecs
    });
  }

  // POST /api/connections/chatgpt/device/poll
  if (sub === "/device/poll" && request.method === "POST") {
    const body = (await request.json().catch(() => null)) as
      | { readonly deviceAuthId?: string; readonly userCode?: string }
      | null;
    if (!body?.deviceAuthId || !body?.userCode) {
      return json({ error: "bad_request", message: "deviceAuthId and userCode are required." }, 400);
    }
    const resp = await fetch(OPENAI_DEVICE_TOKEN_URL, {
      method: "POST",
      headers: { "content-type": "application/json", accept: "application/json" },
      body: JSON.stringify({ device_auth_id: body.deviceAuthId, user_code: body.userCode })
    });
    if (resp.status === 403 || resp.status === 404) {
      return json({ state: "pending" });
    }
    const data = (await resp.json().catch(() => undefined)) as Record<string, unknown> | undefined;
    if (!resp.ok || !data) {
      return json({ state: "failed", error: `OpenAI device poll failed (HTTP ${resp.status})` });
    }
    const authCode = typeof data.authorization_code === "string" ? data.authorization_code : undefined;
    const codeVerifier = typeof data.code_verifier === "string" ? data.code_verifier : undefined;
    if (!authCode || !codeVerifier) {
      return json({ state: "pending" });
    }
    const exchanged = await exchangeOpenAiAuthCode(authCode, codeVerifier, "codex_device");
    if (!exchanged.ok) return json({ state: "failed", error: exchanged.error });
    const addedId = await saveChatGptPayload(env, auth.actor, exchanged.payload, "codex_device", nowMs);
    return json({
      state: "connected",
      addedAccountId: addedId,
      connection: await getChatGptConnectionStatus(env, auth.actor.userId, url.origin, nowMs)
    });
  }

  // POST /api/connections/chatgpt/upload — import ~/.codex/auth.json
  if (sub === "/upload" && request.method === "POST") {
    const body = (await request.json().catch(() => null)) as { readonly authJson?: unknown } | null;
    let doc: unknown = body?.authJson;
    if (typeof doc === "string") {
      try {
        doc = JSON.parse(doc);
      } catch {
        return json({ error: "bad_request", message: "auth.json must be valid JSON." }, 400);
      }
    }
    const obj = typeof doc === "object" && doc !== null ? (doc as Record<string, unknown>) : undefined;
    const tokens = (obj?.tokens && typeof obj.tokens === "object" ? obj.tokens : obj) as Record<string, unknown> | undefined;
    const accessToken = typeof tokens?.access_token === "string" ? tokens.access_token.trim() : "";
    const refreshToken = typeof tokens?.refresh_token === "string" ? tokens.refresh_token.trim() : undefined;
    const idToken = typeof tokens?.id_token === "string" ? tokens.id_token.trim() : undefined;
    const explicitAccountId = typeof tokens?.account_id === "string" ? tokens.account_id.trim() : undefined;

    if (!accessToken) {
      return json(
        {
          error: "bad_request",
          message: "Expected Codex auth.json with tokens.access_token (and refresh_token / id_token)."
        },
        400
      );
    }
    const id = extractChatGptIdentity(idToken, accessToken);
    const payload: ChatGptSealedPayload = {
      accessToken,
      ...(refreshToken ? { refreshToken } : {}),
      ...(idToken ? { idToken } : {}),
      accountId: explicitAccountId ?? id.accountId,
      ...(id.email ? { email: id.email } : {}),
      ...(id.plan ? { plan: id.plan } : {}),
      ...(id.expiresAt ? { expiresAt: id.expiresAt } : {}),
      lastRefresh: nowMs,
      authMethod: "auth_json"
    };
    const addedId = await saveChatGptPayload(env, auth.actor, payload, "auth_json", nowMs);
    return json({
      ok: true,
      addedAccountId: addedId,
      connection: await getChatGptConnectionStatus(env, auth.actor.userId, url.origin, nowMs)
    });
  }

  // POST /api/connections/chatgpt/api-key — optional OpenAI Platform API key
  if (sub === "/api-key" && request.method === "POST") {
    const body = (await request.json().catch(() => null)) as { readonly apiKey?: string | null } | null;
    const key = body?.apiKey?.trim() ?? "";
    if (!key) {
      await env.ERRORS_DB.prepare(`DELETE FROM admin_connections WHERE id = ?`).bind(WORKSPACE_OPENAI_KEY_ID).run();
      return json({ ok: true, connection: await getChatGptConnectionStatus(env, auth.actor.userId, url.origin, nowMs) });
    }
    if (!key.startsWith("sk-") || key.length < 20) {
      return json({ error: "bad_request", message: "Enter a valid OpenAI API key starting with sk-." }, 400);
    }
    const hint = `sk-…${key.slice(-4)}`;
    const sealed = await sealAdminSecret(env, WORKSPACE_OPENAI_KEY_AAD, {
      apiKey: key,
      keyHint: hint
    } satisfies OpenAiKeySealedPayload);
    await env.ERRORS_DB.prepare(
      `INSERT INTO admin_connections
         (id, scope, owner_user_id, provider, status, account_label, encrypted_payload, created_at, updated_at)
       VALUES (?, 'workspace', '', 'openai_api', 'connected', ?, ?, ?, ?)
       ON CONFLICT(id) DO UPDATE SET
         status = 'connected',
         account_label = excluded.account_label,
         encrypted_payload = excluded.encrypted_payload,
         last_error = NULL,
         updated_at = excluded.updated_at`
    )
      .bind(WORKSPACE_OPENAI_KEY_ID, hint, sealed, nowMs, nowMs)
      .run();
    return json({ ok: true, connection: await getChatGptConnectionStatus(env, auth.actor.userId, url.origin, nowMs) });
  }

  // POST /api/connections/chatgpt/toggle — enable or pause a pooled ChatGPT account
  if (sub === "/toggle" && request.method === "POST") {
    const body = (await request.json().catch(() => null)) as { readonly id?: string; readonly enabled?: boolean } | null;
    const id = body?.id?.trim();
    if (!id || typeof body?.enabled !== "boolean") {
      return json({ error: "bad_request", message: "id and boolean enabled are required." }, 400);
    }
    await ensurePoolStatsTable(env);
    const exists = await env.ERRORS_DB.prepare(
      `SELECT id, owner_user_id FROM admin_connections WHERE id = ? AND provider = 'chatgpt'`
    )
      .bind(id)
      .first<{ id: string; owner_user_id: string }>();
    if (!exists) return json({ error: "not_found", message: "ChatGPT account not found." }, 404);

    await env.ERRORS_DB.prepare(
      `INSERT INTO admin_chatgpt_pool_stats
         (connection_id, owner_user_id, owner_email, auth_method, enabled, last_used_at, use_count, error_count, rate_limited_until, last_status_code, updated_at)
       VALUES (?, ?, NULL, 'codex_oauth', ?, 0, 0, 0, 0, NULL, ?)
       ON CONFLICT(connection_id) DO UPDATE SET
         enabled = excluded.enabled,
         rate_limited_until = CASE WHEN excluded.enabled = 1 THEN 0 ELSE admin_chatgpt_pool_stats.rate_limited_until END,
         updated_at = excluded.updated_at`
    )
      .bind(id, exists.owner_user_id, body.enabled ? 1 : 0, nowMs)
      .run();

    return json({
      ok: true,
      connection: await getChatGptConnectionStatus(env, auth.actor.userId, url.origin, nowMs)
    });
  }

  // POST /api/connections/chatgpt/refresh — refresh one account (or primary if id omitted)
  if (sub === "/refresh" && request.method === "POST") {
    const body = (await request.json().catch(() => null)) as { readonly id?: string } | null;
    const refreshed = await refreshStoredChatGptToken(env, nowMs, body?.id);
    if (!refreshed.ok) return json({ error: "refresh_failed", message: refreshed.error }, 400);
    return json({
      ok: true,
      connectionId: refreshed.connectionId,
      connection: await getChatGptConnectionStatus(env, auth.actor.userId, url.origin, nowMs)
    });
  }

  // POST /api/connections/chatgpt/test — test one account (or primary pooled credential)
  if (sub === "/test" && request.method === "POST") {
    const body = (await request.json().catch(() => null)) as { readonly id?: string } | null;
    const requestedId = body?.id?.trim();

    let target: ResolvedLlmCredential | undefined;
    if (requestedId) {
      const poolRes = await resolveAdminLlmPool(env, nowMs);
      target = poolRes.pool.find((c) => c.kind === "chatgpt" && c.connectionId === requestedId);
      if (!target) {
        // Also allow testing paused/cooling accounts explicitly by id
        const row = await env.ERRORS_DB.prepare(
          `SELECT id, status, encrypted_payload FROM admin_connections WHERE id = ? AND provider = 'chatgpt'`
        )
          .bind(requestedId)
          .first<{ id: string; status: string; encrypted_payload: string }>();
        if (row?.encrypted_payload) {
          const opened = await openAdminSecret<ChatGptSealedPayload>(env, aadForChatGptRow(row.id), row.encrypted_payload);
          if (opened) {
            const authMethod = normalizeAuthMethod(opened.authMethod);
            target = {
              kind: "chatgpt",
              connectionId: row.id,
              authMethod,
              apiEndpoint: authMethod === "siwc" ? OPENAI_RESPONSES_URL : CHATGPT_RESPONSES_URL,
              accessToken: opened.accessToken,
              ...(opened.accountId ? { accountId: opened.accountId } : {}),
              ...(opened.email ? { email: opened.email } : {})
            };
          }
        }
      }
    } else {
      const creds = await resolveAdminLlmCredentials(env, nowMs);
      target = creds.primary;
    }

    if (!target) {
      return json({ ok: false, message: "No ChatGPT login or OpenAI API key is connected." }, 400);
    }
    if (target.kind === "chatgpt") {
      const userinfoUrl = target.authMethod === "siwc" ? SIWC_USERINFO_URL : `${OPENAI_ISSUER}/userinfo`;
      const resp = await fetch(userinfoUrl, {
        headers: { authorization: `Bearer ${target.accessToken}`, accept: "application/json" }
      }).catch(() => undefined);
      if (resp?.ok) {
        const info = (await resp.json().catch(() => ({}))) as Record<string, unknown>;
        return json({
          ok: true,
          provider: "chatgpt",
          connectionId: target.connectionId,
          authMethod: target.authMethod,
          email: typeof info.email === "string" ? info.email : target.email ?? null,
          accountId: target.accountId ?? null,
          message:
            target.authMethod === "siwc"
              ? "Official Sign in with ChatGPT token is valid and active."
              : "ChatGPT OAuth token is valid and active."
        });
      }
      return json({
        ok: true,
        provider: "chatgpt",
        connectionId: target.connectionId,
        authMethod: target.authMethod,
        email: target.email ?? null,
        accountId: target.accountId ?? null,
        message: "ChatGPT token is stored and readable (userinfo check returned HTTP " + (resp?.status ?? "network") + ")."
      });
    }
    const resp = await fetch("https://api.openai.com/v1/models", {
      headers: { authorization: `Bearer ${target.apiKey}` }
    }).catch(() => undefined);
    if (resp?.ok) {
      return json({ ok: true, provider: "openai_api", message: "OpenAI API key verified." });
    }
    return json(
      { ok: false, provider: "openai_api", message: `OpenAI API key test failed (HTTP ${resp?.status ?? "network"}).` },
      400
    );
  }

  // DELETE /api/connections/chatgpt[?id=<connectionId>|all][&target=chatgpt|openai_api|all]
  if ((sub === "" || sub === "/") && request.method === "DELETE") {
    const idParam = url.searchParams.get("id")?.trim();
    const targetParam = url.searchParams.get("target")?.trim();
    try {
      await ensureRefreshLocksTable(env);
    } catch (err) {
      return json(
        {
          error: "schema_not_ready",
          message: err instanceof AdminSchemaNotReadyError ? err.message : "Database schema is not ready."
        },
        503
      );
    }
    if (targetParam === "openai_api") {
      await env.ERRORS_DB.prepare(`DELETE FROM admin_connections WHERE id = ?`).bind(WORKSPACE_OPENAI_KEY_ID).run();
    } else if (idParam && idParam !== "all") {
      await env.ERRORS_DB.batch([
        env.ERRORS_DB.prepare(`DELETE FROM admin_connections WHERE id = ? AND provider = 'chatgpt'`).bind(idParam),
        env.ERRORS_DB.prepare(`DELETE FROM admin_chatgpt_pool_stats WHERE connection_id = ?`).bind(idParam),
        env.ERRORS_DB.prepare(`DELETE FROM admin_refresh_locks WHERE connection_id = ?`).bind(idParam)
      ]);
    } else if (targetParam === "all") {
      await env.ERRORS_DB.batch([
        env.ERRORS_DB.prepare(`DELETE FROM admin_connections WHERE provider IN ('chatgpt', 'openai_api') AND scope IN ('workspace', 'user')`),
        env.ERRORS_DB.prepare(`DELETE FROM admin_chatgpt_pool_stats`),
        env.ERRORS_DB.prepare(`DELETE FROM admin_refresh_locks`)
      ]);
    } else {
      await env.ERRORS_DB.batch([
        env.ERRORS_DB.prepare(`DELETE FROM admin_connections WHERE provider = 'chatgpt' AND scope IN ('workspace', 'user')`),
        env.ERRORS_DB.prepare(`DELETE FROM admin_chatgpt_pool_stats`),
        env.ERRORS_DB.prepare(`DELETE FROM admin_refresh_locks`)
      ]);
    }
    return json({
      ok: true,
      connection: await getChatGptConnectionStatus(env, auth.actor.userId, url.origin, nowMs)
    });
  }

  return undefined;
};
