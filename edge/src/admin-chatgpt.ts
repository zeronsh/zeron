/**
 * ChatGPT / OpenAI OAuth connection management for Zeron Admin.
 *
 * Supports:
 * 1. ChatGPT OAuth PKCE browser sign-in (`auth.openai.com`, Codex public client)
 *    with callback URL/code completion (mirrors `crates/engine/src/agent_accounts/oauth.rs`).
 * 2. ChatGPT Device Code sign-in (`auth.openai.com/api/accounts/deviceauth/*`).
 * 3. Direct `~/.codex/auth.json` upload (mirrors `edge/vault/src/providers/codex.ts`).
 * 4. Optional OpenAI Platform API key fallback (`sk-...`).
 *
 * Credentials are encrypted at rest in D1 (`admin_connections`) using AES-256-GCM
 * (`admin-crypto.ts`) and tokens are auto-refreshed on demand with rotation safety.
 */
import {
  b64urlDecode,
  checkAdminCsrf,
  randomToken,
  resolveAdminAuth,
  signCookiePayload,
  signingSecret,
  verifyCookiePayload
} from "./admin-auth";
import { openAdminSecret, sealAdminSecret, sha256Base64Url } from "./admin-crypto";
import type { Env } from "./env";

export const OPENAI_ISSUER = "https://auth.openai.com";
export const OPENAI_CLIENT_ID = "app_EMoamEEZ73f0CkXaXp7hrann";
export const OPENAI_REDIRECT_URI = "http://localhost:1455/auth/callback";
export const OPENAI_TOKEN_URL = `${OPENAI_ISSUER}/oauth/token`;
export const OPENAI_DEVICE_USERCODE_URL = `${OPENAI_ISSUER}/api/accounts/deviceauth/usercode`;
export const OPENAI_DEVICE_TOKEN_URL = `${OPENAI_ISSUER}/api/accounts/deviceauth/token`;
export const OPENAI_DEVICE_VERIFY_URL = `${OPENAI_ISSUER}/codex/device`;
export const CHATGPT_RESPONSES_URL = "https://chatgpt.com/backend-api/codex/responses";
export const OPENAI_RESPONSES_URL = "https://api.openai.com/v1/responses";

const WORKSPACE_CHATGPT_ID = "workspace:chatgpt";
const WORKSPACE_CHATGPT_AAD = "workspace||chatgpt";
const WORKSPACE_OPENAI_KEY_ID = "workspace:openai_api";
const WORKSPACE_OPENAI_KEY_AAD = "workspace||openai_api";
const REFRESH_SKEW_MS = 5 * 60_000;

export interface ChatGptSealedPayload {
  readonly accessToken: string;
  readonly refreshToken?: string;
  readonly idToken?: string;
  readonly accountId?: string;
  readonly email?: string;
  readonly plan?: string;
  readonly expiresAt?: number;
  readonly lastRefresh: number;
}

export interface OpenAiKeySealedPayload {
  readonly apiKey: string;
  readonly keyHint: string;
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
  readonly openaiApiKey: {
    readonly configured: boolean;
    readonly hint: string | null;
    readonly updatedAt: number | null;
  };
}

export type ResolvedLlmCredential =
  | {
      readonly kind: "chatgpt";
      readonly accessToken: string;
      readonly accountId?: string;
      readonly email?: string;
    }
  | {
      readonly kind: "openai_api";
      readonly apiKey: string;
    };

const json = (body: unknown, status = 200): Response =>
  new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json; charset=utf-8", "cache-control": "no-store" }
  });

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

interface ConnectionRow {
  id: string;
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
}

export const getChatGptConnectionStatus = async (env: Env): Promise<ChatGptConnectionStatus> => {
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
      openaiApiKey: { configured: false, hint: null, updatedAt: null }
    };
  }
  const [chatgptRow, keyRow] = await Promise.all([
    env.ERRORS_DB.prepare(
      `SELECT id, status, account_label, account_email, account_id, plan, encrypted_payload, expires_at, last_refresh_at, last_error, updated_at
       FROM admin_connections WHERE id = ?`
    )
      .bind(WORKSPACE_CHATGPT_ID)
      .first<ConnectionRow>()
      .catch(() => null),
    env.ERRORS_DB.prepare(
      `SELECT id, status, account_label, updated_at FROM admin_connections WHERE id = ?`
    )
      .bind(WORKSPACE_OPENAI_KEY_ID)
      .first<{ id: string; status: string; account_label: string | null; updated_at: number }>()
      .catch(() => null)
  ]);

  let hasRefreshToken = false;
  if (chatgptRow?.encrypted_payload) {
    const opened = await openAdminSecret<ChatGptSealedPayload>(env, WORKSPACE_CHATGPT_AAD, chatgptRow.encrypted_payload);
    hasRefreshToken = Boolean(opened?.refreshToken);
  }

  return {
    connected: Boolean(chatgptRow && chatgptRow.status === "connected"),
    status: (chatgptRow?.status as ChatGptConnectionStatus["status"]) ?? "disconnected",
    email: chatgptRow?.account_email ?? null,
    accountId: chatgptRow?.account_id ?? null,
    plan: chatgptRow?.plan ?? null,
    expiresAt: chatgptRow?.expires_at ?? null,
    lastRefreshAt: chatgptRow?.last_refresh_at ?? null,
    lastError: chatgptRow?.last_error ?? null,
    updatedAt: chatgptRow?.updated_at ?? null,
    hasRefreshToken,
    openaiApiKey: {
      configured: Boolean(keyRow && keyRow.status === "connected"),
      hint: keyRow?.account_label ?? null,
      updatedAt: keyRow?.updated_at ?? null
    }
  };
};

const saveChatGptPayload = async (env: Env, payload: ChatGptSealedPayload, nowMs: number): Promise<void> => {
  if (!env.ERRORS_DB) throw new Error("D1 ERRORS_DB is not configured.");
  const sealed = await sealAdminSecret(env, WORKSPACE_CHATGPT_AAD, payload);
  await env.ERRORS_DB.prepare(
    `INSERT INTO admin_connections
       (id, scope, owner_user_id, provider, status, account_label, account_email, account_id, plan, encrypted_payload, expires_at, last_refresh_at, last_error, created_at, updated_at)
     VALUES (?, 'workspace', '', 'chatgpt', 'connected', ?, ?, ?, ?, ?, ?, ?, NULL, ?, ?)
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
  )
    .bind(
      WORKSPACE_CHATGPT_ID,
      payload.email ?? payload.accountId ?? "ChatGPT Account",
      payload.email ?? null,
      payload.accountId ?? null,
      payload.plan ?? null,
      sealed,
      payload.expiresAt ?? null,
      payload.lastRefresh,
      nowMs,
      nowMs
    )
    .run();
};

export const refreshStoredChatGptToken = async (
  env: Env,
  nowMs = Date.now()
): Promise<{ readonly ok: true; readonly payload: ChatGptSealedPayload } | { readonly ok: false; readonly error: string }> => {
  if (!env.ERRORS_DB) return { ok: false, error: "ERRORS_DB not configured" };
  const row = await env.ERRORS_DB.prepare(
    `SELECT status, encrypted_payload, updated_at FROM admin_connections WHERE id = ?`
  )
    .bind(WORKSPACE_CHATGPT_ID)
    .first<{ status: string; encrypted_payload: string; updated_at: number }>();
  if (!row || row.status !== "connected") return { ok: false, error: "ChatGPT is not connected" };
  const current = await openAdminSecret<ChatGptSealedPayload>(env, WORKSPACE_CHATGPT_AAD, row.encrypted_payload);
  if (!current) return { ok: false, error: "Stored ChatGPT credentials could not be decrypted" };
  if (!current.refreshToken) return { ok: false, error: "No refresh token available; sign in again" };

  const resp = await fetch(OPENAI_TOKEN_URL, {
    method: "POST",
    headers: { "content-type": "application/json", accept: "application/json" },
    body: JSON.stringify({
      client_id: OPENAI_CLIENT_ID,
      grant_type: "refresh_token",
      refresh_token: current.refreshToken,
      scope: "openid profile email"
    })
  });
  const nextUpdatedAt = Math.max(nowMs, row.updated_at + 1);
  const body = (await resp.json().catch(() => undefined)) as Record<string, unknown> | undefined;
  if (!resp.ok || !body || typeof body.access_token !== "string") {
    const errMsg =
      (typeof body?.error_description === "string" && body.error_description) ||
      (typeof body?.error === "string" && body.error) ||
      `OpenAI token refresh failed (HTTP ${resp.status})`;
    const permanent = resp.status === 400 || resp.status === 401;
    await env.ERRORS_DB.prepare(
      `UPDATE admin_connections
       SET status = ?1, last_error = ?2, updated_at = ?3
       WHERE id = ?4 AND status = 'connected' AND updated_at = ?5`
    )
      .bind(permanent ? "needs_reconnect" : "error", errMsg, nextUpdatedAt, WORKSPACE_CHATGPT_ID, row.updated_at)
      .run();
    return { ok: false, error: errMsg };
  }

  const nextIdToken = typeof body.id_token === "string" ? body.id_token : current.idToken;
  const nextAccessToken = body.access_token;
  const nextRefreshToken = typeof body.refresh_token === "string" ? body.refresh_token : current.refreshToken;
  const id = extractChatGptIdentity(nextIdToken, nextAccessToken);
  const expiresIn = typeof body.expires_in === "number" ? body.expires_in * 1000 : undefined;
  const next: ChatGptSealedPayload = {
    accessToken: nextAccessToken,
    refreshToken: nextRefreshToken,
    ...(nextIdToken ? { idToken: nextIdToken } : {}),
    accountId: id.accountId ?? current.accountId,
    email: id.email ?? current.email,
    plan: id.plan ?? current.plan,
    expiresAt: id.expiresAt ?? (expiresIn ? nowMs + expiresIn : current.expiresAt),
    lastRefresh: nextUpdatedAt
  };
  const sealed = await sealAdminSecret(env, WORKSPACE_CHATGPT_AAD, next);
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
     WHERE id = ?9 AND status = 'connected' AND updated_at = ?10`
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
      WORKSPACE_CHATGPT_ID,
      row.updated_at
    )
    .run();

  if ((updated.meta?.changes ?? 0) === 0) {
    const latest = await env.ERRORS_DB.prepare(
      `SELECT status, encrypted_payload FROM admin_connections WHERE id = ?`
    )
      .bind(WORKSPACE_CHATGPT_ID)
      .first<{ status: string; encrypted_payload: string }>()
      .catch(() => null);
    if (!latest || latest.status !== "connected") {
      return { ok: false, error: "ChatGPT was disconnected during token refresh" };
    }
    const latestPayload = await openAdminSecret<ChatGptSealedPayload>(
      env,
      WORKSPACE_CHATGPT_AAD,
      latest.encrypted_payload
    );
    if (latestPayload) {
      return { ok: true, payload: latestPayload };
    }
  }
  return { ok: true, payload: next };
};

/** Resolve active LLM credentials for the PR reviewer (ChatGPT OAuth preferred, OpenAI API key fallback). */
export const resolveAdminLlmCredentials = async (
  env: Env,
  nowMs = Date.now(),
  preferred?: "chatgpt" | "openai_api"
): Promise<{ readonly primary?: ResolvedLlmCredential; readonly fallback?: ResolvedLlmCredential }> => {
  if (!env.ERRORS_DB) return {};

  let chatgpt: ResolvedLlmCredential | undefined;
  const chatgptRow = await env.ERRORS_DB.prepare(
    `SELECT status, encrypted_payload FROM admin_connections WHERE id = ?`
  )
    .bind(WORKSPACE_CHATGPT_ID)
    .first<{ status: string; encrypted_payload: string }>()
    .catch(() => null);

  if (chatgptRow && chatgptRow.status === "connected") {
    let payload = await openAdminSecret<ChatGptSealedPayload>(env, WORKSPACE_CHATGPT_AAD, chatgptRow.encrypted_payload);
    if (payload) {
      const expiringSoon = payload.expiresAt !== undefined && payload.expiresAt - nowMs < REFRESH_SKEW_MS;
      if (expiringSoon && payload.refreshToken) {
        const refreshed = await refreshStoredChatGptToken(env, nowMs);
        if (refreshed.ok) payload = refreshed.payload;
      }
      chatgpt = {
        kind: "chatgpt",
        accessToken: payload.accessToken,
        ...(payload.accountId ? { accountId: payload.accountId } : {}),
        ...(payload.email ? { email: payload.email } : {})
      };
    }
  }

  let openaiApi: ResolvedLlmCredential | undefined;
  const keyRow = await env.ERRORS_DB.prepare(
    `SELECT status, encrypted_payload FROM admin_connections WHERE id = ?`
  )
    .bind(WORKSPACE_OPENAI_KEY_ID)
    .first<{ status: string; encrypted_payload: string }>()
    .catch(() => null);
  if (keyRow && keyRow.status === "connected") {
    const opened = await openAdminSecret<OpenAiKeySealedPayload>(env, WORKSPACE_OPENAI_KEY_AAD, keyRow.encrypted_payload);
    if (opened?.apiKey) {
      openaiApi = { kind: "openai_api", apiKey: opened.apiKey };
    }
  }

  if (preferred === "openai_api") {
    return { primary: openaiApi ?? chatgpt, fallback: openaiApi ? chatgpt : undefined };
  }
  return { primary: chatgpt ?? openaiApi, fallback: chatgpt ? openaiApi : undefined };
};

interface PkceStatePayload {
  readonly v: 1;
  readonly typ: "chatgpt_pkce";
  readonly verifier: string;
  readonly state: string;
  readonly exp: number;
}

const parseCallbackCode = (
  rawInput: string
): { readonly code: string; readonly state?: string } | { readonly error: string } => {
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
      if (!code) return { error: "Callback URL does not contain a `code` query parameter." };
      return { code, ...(state ? { state } : {}) };
    } catch {
      return { error: "Invalid callback URL." };
    }
  }
  return { code: trimmed };
};

const exchangeOpenAiAuthCode = async (code: string, codeVerifier: string): Promise<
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
      lastRefresh: nowMs
    }
  };
};

/** Handle `/api/connections/chatgpt/*` routes on the admin host. */
export const handleAdminChatGptApi = async (
  request: Request,
  env: Env,
  url: URL,
  nowMs = Date.now()
): Promise<Response | undefined> => {
  if (!url.pathname.startsWith("/api/connections/chatgpt")) return undefined;

  const auth = await resolveAdminAuth(request, env, url, nowMs);
  if (!auth.ok) return json({ error: auth.reason }, auth.status);
  if (!checkAdminCsrf(request, url, auth.actor)) return json({ error: "csrf_failed" }, 403);
  if (!env.ERRORS_DB) return json({ error: "db_not_configured" }, 503);

  const sub = url.pathname.slice("/api/connections/chatgpt".length);

  // GET /api/connections/chatgpt
  if ((sub === "" || sub === "/") && request.method === "GET") {
    return json(await getChatGptConnectionStatus(env));
  }

  // POST /api/connections/chatgpt/oauth/start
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
    const exchanged = await exchangeOpenAiAuthCode(parsed.code, saved.verifier);
    if (!exchanged.ok) return json({ error: "oauth_failed", message: exchanged.error }, 400);
    await saveChatGptPayload(env, exchanged.payload, nowMs);
    return json({ ok: true, connection: await getChatGptConnectionStatus(env) });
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
            `OpenAI device login unavailable (HTTP ${resp.status}). Use Browser Sign-in or auth.json import.`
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
    const exchanged = await exchangeOpenAiAuthCode(authCode, codeVerifier);
    if (!exchanged.ok) return json({ state: "failed", error: exchanged.error });
    await saveChatGptPayload(env, exchanged.payload, nowMs);
    return json({ state: "connected", connection: await getChatGptConnectionStatus(env) });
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
      lastRefresh: nowMs
    };
    await saveChatGptPayload(env, payload, nowMs);
    return json({ ok: true, connection: await getChatGptConnectionStatus(env) });
  }

  // POST /api/connections/chatgpt/api-key — optional OpenAI Platform API key
  if (sub === "/api-key" && request.method === "POST") {
    const body = (await request.json().catch(() => null)) as { readonly apiKey?: string | null } | null;
    const key = body?.apiKey?.trim() ?? "";
    if (!key) {
      await env.ERRORS_DB.prepare(`DELETE FROM admin_connections WHERE id = ?`).bind(WORKSPACE_OPENAI_KEY_ID).run();
      return json({ ok: true, connection: await getChatGptConnectionStatus(env) });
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
    return json({ ok: true, connection: await getChatGptConnectionStatus(env) });
  }

  // POST /api/connections/chatgpt/refresh
  if (sub === "/refresh" && request.method === "POST") {
    const refreshed = await refreshStoredChatGptToken(env, nowMs);
    if (!refreshed.ok) return json({ error: "refresh_failed", message: refreshed.error }, 400);
    return json({ ok: true, connection: await getChatGptConnectionStatus(env) });
  }

  // POST /api/connections/chatgpt/test
  if (sub === "/test" && request.method === "POST") {
    const creds = await resolveAdminLlmCredentials(env, nowMs);
    if (!creds.primary) {
      return json({ ok: false, message: "No ChatGPT login or OpenAI API key is connected." }, 400);
    }
    if (creds.primary.kind === "chatgpt") {
      // Check OpenAI userinfo or ChatGPT backend reachability
      const resp = await fetch(`${OPENAI_ISSUER}/userinfo`, {
        headers: { authorization: `Bearer ${creds.primary.accessToken}`, accept: "application/json" }
      }).catch(() => undefined);
      if (resp?.ok) {
        const info = (await resp.json().catch(() => ({}))) as Record<string, unknown>;
        return json({
          ok: true,
          provider: "chatgpt",
          email: typeof info.email === "string" ? info.email : creds.primary.email ?? null,
          accountId: creds.primary.accountId ?? null,
          message: "ChatGPT OAuth token is valid and active."
        });
      }
      return json({
        ok: true,
        provider: "chatgpt",
        email: creds.primary.email ?? null,
        accountId: creds.primary.accountId ?? null,
        message: "ChatGPT token is stored and readable (userinfo check returned HTTP " + (resp?.status ?? "network") + ")."
      });
    }
    const resp = await fetch("https://api.openai.com/v1/models", {
      headers: { authorization: `Bearer ${creds.primary.apiKey}` }
    }).catch(() => undefined);
    if (resp?.ok) {
      return json({ ok: true, provider: "openai_api", message: "OpenAI API key verified." });
    }
    return json(
      { ok: false, provider: "openai_api", message: `OpenAI API key test failed (HTTP ${resp?.status ?? "network"}).` },
      400
    );
  }

  // DELETE /api/connections/chatgpt
  if ((sub === "" || sub === "/") && request.method === "DELETE") {
    await env.ERRORS_DB.prepare(`DELETE FROM admin_connections WHERE id = ?`).bind(WORKSPACE_CHATGPT_ID).run();
    return json({ ok: true, connection: await getChatGptConnectionStatus(env) });
  }

  return undefined;
};
