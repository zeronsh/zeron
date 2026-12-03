/**
 * GitHub integration for Zeron Admin:
 * 1. Zeron Bot (`zeronsh` GitHub App via `VAULT` service binding) — syncs PRs,
 *    reads diffs/files, mints short-lived checkout tokens for Boat.dev VMs, and
 *    can optionally post bot reviews.
 * 2. Per-admin personal GitHub account (`admin_connections` scope=`user`) —
 *    connected via GitHub Device Flow (using the Zeron GitHub App client ID via
 *    VAULT) or a Personal Access Token so admins can post comments, inline diff
 *    comments, and PR reviews directly as themselves.
 */
import {
  checkAdminCsrf,
  resolveAdminAuth,
  signCookiePayload,
  signingSecret,
  verifyCookiePayload,
  type AdminActor
} from "./admin-auth";
import { openAdminSecret, sealAdminSecret } from "./admin-crypto";
import type { Env } from "./env";
import type { PrFileSummary } from "./pr-review-grade";

export const GITHUB_API = "https://api.github.com";
const USER_GH_REFRESH_SKEW_MS = 10 * 60_000;

export interface AdminGithubSealedPayload {
  readonly kind: "device_oauth" | "pat";
  readonly accessToken: string;
  readonly refreshToken?: string;
  readonly expiresAt?: number;
  readonly refreshTokenExpiresAt?: number;
  readonly login: string;
  readonly avatarUrl?: string;
  readonly updatedAt: number;
}

export interface AdminGithubConnectionStatus {
  readonly connected: boolean;
  readonly status: "connected" | "needs_reconnect" | "error" | "disconnected";
  readonly kind: "device_oauth" | "pat" | null;
  readonly login: string | null;
  readonly avatarUrl: string | null;
  readonly expiresAt: number | null;
  readonly updatedAt: number | null;
  readonly lastError: string | null;
}

export interface GitHubPrSummary {
  readonly id: number;
  readonly number: number;
  readonly title: string;
  readonly body: string;
  readonly state: "open" | "closed" | "merged";
  readonly draft: boolean;
  readonly authorLogin: string;
  readonly authorAvatar: string | null;
  readonly headRef: string;
  readonly headSha: string;
  readonly baseRef: string;
  readonly baseSha: string;
  readonly additions: number;
  readonly deletions: number;
  readonly changedFiles: number;
  readonly labels: readonly string[];
  readonly htmlUrl: string;
  readonly createdAt: number;
  readonly updatedAt: number;
}

export interface GitHubPrCommentItem {
  readonly githubCommentId: number;
  readonly kind: "issue" | "inline" | "review";
  readonly authorLogin: string;
  readonly authorAvatar: string | null;
  readonly body: string;
  readonly path: string | null;
  readonly line: number | null;
  readonly reviewState: string | null;
  readonly htmlUrl: string | null;
  readonly createdAt: number;
  readonly updatedAt: number;
}

const json = (body: unknown, status = 200): Response =>
  new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json; charset=utf-8", "cache-control": "no-store" }
  });

const userGithubRowId = (userId: string): string => `user:${userId}:github`;
const userGithubAad = (userId: string): string => `user|${userId}|github`;

const ghHeaders = (token: string, extra: Record<string, string> = {}): Record<string, string> => ({
  accept: "application/vnd.github+json",
  authorization: `Bearer ${token}`,
  "user-agent": "zeron-admin",
  "x-github-api-version": "2022-11-28",
  ...extra
});

export const isValidRepoName = (repo: string): boolean =>
  /^[A-Za-z0-9](?:[A-Za-z0-9-]{0,38})\/[A-Za-z0-9._-]{1,100}$/.test(repo);

/** Mint a 1-hour Zeron Bot installation token via VAULT (or fallback `GITHUB_BOT_TOKEN` env if present). */
export const getBotTokenForRepo = async (
  env: Env,
  options: { readonly repo?: string; readonly owner?: string; readonly permissions?: "read" | "write" }
): Promise<{ readonly ok: true; readonly token: string; readonly expiresAt: number } | { readonly ok: false; readonly error: string }> => {
  if (env.VAULT) {
    try {
      const res = await env.VAULT.adminGithubBotToken(options);
      if (res.ok) {
        return { ok: true, token: res.value.token, expiresAt: res.value.expiresAt };
      }
      return { ok: false, error: res.message };
    } catch (err) {
      return {
        ok: false,
        error: `Zeron Vault RPC error: ${err instanceof Error ? err.message : String(err)}`
      };
    }
  }
  return { ok: false, error: "VAULT service binding is unavailable for Zeron Bot tokens." };
};

export const getAdminGithubConnectionStatus = async (
  env: Env,
  userId: string
): Promise<AdminGithubConnectionStatus> => {
  if (!env.ERRORS_DB) {
    return {
      connected: false,
      status: "disconnected",
      kind: null,
      login: null,
      avatarUrl: null,
      expiresAt: null,
      updatedAt: null,
      lastError: null
    };
  }
  const row = await env.ERRORS_DB.prepare(
    `SELECT status, account_label, avatar_url, plan, expires_at, last_error, updated_at
     FROM admin_connections WHERE id = ?`
  )
    .bind(userGithubRowId(userId))
    .first<{
      status: string;
      account_label: string | null;
      avatar_url: string | null;
      plan: string | null;
      expires_at: number | null;
      last_error: string | null;
      updated_at: number;
    }>()
    .catch(() => null);

  if (!row) {
    return {
      connected: false,
      status: "disconnected",
      kind: null,
      login: null,
      avatarUrl: null,
      expiresAt: null,
      updatedAt: null,
      lastError: null
    };
  }
  return {
    connected: row.status === "connected",
    status: row.status as AdminGithubConnectionStatus["status"],
    kind: row.plan === "pat" ? "pat" : "device_oauth",
    login: row.account_label,
    avatarUrl: row.avatar_url,
    expiresAt: row.expires_at,
    updatedAt: row.updated_at,
    lastError: row.last_error
  };
};

const saveAdminGithubPayload = async (
  env: Env,
  userId: string,
  payload: AdminGithubSealedPayload,
  nowMs: number
): Promise<void> => {
  if (!env.ERRORS_DB) throw new Error("ERRORS_DB is not configured.");
  const sealed = await sealAdminSecret(env, userGithubAad(userId), payload);
  await env.ERRORS_DB.prepare(
    `INSERT INTO admin_connections
       (id, scope, owner_user_id, provider, status, account_label, avatar_url, plan, encrypted_payload, expires_at, last_refresh_at, last_error, created_at, updated_at)
     VALUES (?, 'user', ?, 'github', 'connected', ?, ?, ?, ?, ?, ?, NULL, ?, ?)
     ON CONFLICT(id) DO UPDATE SET
       status = 'connected',
       account_label = excluded.account_label,
       avatar_url = excluded.avatar_url,
       plan = excluded.plan,
       encrypted_payload = excluded.encrypted_payload,
       expires_at = excluded.expires_at,
       last_refresh_at = excluded.last_refresh_at,
       last_error = NULL,
       updated_at = excluded.updated_at`
  )
    .bind(
      userGithubRowId(userId),
      userId,
      payload.login,
      payload.avatarUrl ?? null,
      payload.kind,
      sealed,
      payload.expiresAt ?? null,
      nowMs,
      nowMs,
      nowMs
    )
    .run();
};

/** Resolve a valid personal GitHub access token for an admin (auto-refreshing expiring App user tokens). */
export const resolveAdminGithubToken = async (
  env: Env,
  userId: string,
  nowMs = Date.now()
): Promise<
  | { readonly ok: true; readonly token: string; readonly login: string; readonly avatarUrl?: string }
  | { readonly ok: false; readonly error: string }
> => {
  if (!env.ERRORS_DB) return { ok: false, error: "Database not configured." };
  const rowId = userGithubRowId(userId);
  const row = await env.ERRORS_DB.prepare(
    `SELECT status, encrypted_payload, updated_at FROM admin_connections WHERE id = ?`
  )
    .bind(rowId)
    .first<{ status: string; encrypted_payload: string; updated_at: number }>()
    .catch(() => null);
  if (!row || row.status !== "connected") {
    return { ok: false, error: "Connect your GitHub account in Settings to post as yourself." };
  }
  let payload = await openAdminSecret<AdminGithubSealedPayload>(env, userGithubAad(userId), row.encrypted_payload);
  if (!payload?.accessToken) {
    return { ok: false, error: "Stored GitHub credentials could not be read. Reconnect GitHub." };
  }

  if (
    payload.kind === "device_oauth" &&
    payload.expiresAt !== undefined &&
    payload.expiresAt - nowMs < USER_GH_REFRESH_SKEW_MS &&
    payload.refreshToken &&
    env.VAULT
  ) {
    const refreshed = await env.VAULT.adminGithubRefreshUserToken(payload.refreshToken);
    const nextUpdatedAt = Math.max(nowMs, row.updated_at + 1);
    if (refreshed.ok) {
      payload = {
        ...payload,
        accessToken: refreshed.value.accessToken,
        ...(refreshed.value.expiresAt !== undefined ? { expiresAt: refreshed.value.expiresAt } : {}),
        ...(refreshed.value.refreshToken ? { refreshToken: refreshed.value.refreshToken } : {}),
        ...(refreshed.value.refreshTokenExpiresAt !== undefined
          ? { refreshTokenExpiresAt: refreshed.value.refreshTokenExpiresAt }
          : {}),
        updatedAt: nextUpdatedAt
      };
      const sealed = await sealAdminSecret(env, userGithubAad(userId), payload);
      const updated = await env.ERRORS_DB.prepare(
        `UPDATE admin_connections
         SET account_label = ?1,
             avatar_url = ?2,
             plan = ?3,
             encrypted_payload = ?4,
             expires_at = ?5,
             last_refresh_at = ?6,
             last_error = NULL,
             updated_at = ?7
         WHERE id = ?8 AND status = 'connected' AND updated_at = ?9`
      )
        .bind(
          payload.login,
          payload.avatarUrl ?? null,
          payload.kind,
          sealed,
          payload.expiresAt ?? null,
          nextUpdatedAt,
          nextUpdatedAt,
          rowId,
          row.updated_at
        )
        .run();

      if ((updated.meta?.changes ?? 0) === 0) {
        // Row was either disconnected or updated concurrently while refreshing; never resurrect it.
        const latest = await env.ERRORS_DB.prepare(
          `SELECT status, encrypted_payload FROM admin_connections WHERE id = ?`
        )
          .bind(rowId)
          .first<{ status: string; encrypted_payload: string }>()
          .catch(() => null);
        if (!latest || latest.status !== "connected") {
          return { ok: false, error: "GitHub account was disconnected." };
        }
        const latestPayload = await openAdminSecret<AdminGithubSealedPayload>(
          env,
          userGithubAad(userId),
          latest.encrypted_payload
        );
        if (latestPayload?.accessToken) {
          payload = latestPayload;
        }
      }
    } else if (refreshed.error === "needs_reconnect") {
      await env.ERRORS_DB.prepare(
        `UPDATE admin_connections
         SET status = 'needs_reconnect', last_error = ?1, updated_at = ?2
         WHERE id = ?3 AND status = 'connected' AND updated_at = ?4`
      )
        .bind(refreshed.message, nextUpdatedAt, rowId, row.updated_at)
        .run();
      return { ok: false, error: "Your GitHub authorization expired. Reconnect in Settings." };
    }
  }

  return {
    ok: true,
    token: payload.accessToken,
    login: payload.login,
    ...(payload.avatarUrl ? { avatarUrl: payload.avatarUrl } : {})
  };
};

// ── GitHub REST API wrappers ─────────────────────────────────────────────────

const parsePrObject = (raw: Record<string, unknown>): GitHubPrSummary | undefined => {
  const num = typeof raw.number === "number" ? raw.number : undefined;
  const title = typeof raw.title === "string" ? raw.title : undefined;
  const htmlUrl = typeof raw.html_url === "string" ? raw.html_url : undefined;
  if (!num || !title || !htmlUrl) return undefined;
  const user = (raw.user && typeof raw.user === "object" ? raw.user : {}) as Record<string, unknown>;
  const head = (raw.head && typeof raw.head === "object" ? raw.head : {}) as Record<string, unknown>;
  const base = (raw.base && typeof raw.base === "object" ? raw.base : {}) as Record<string, unknown>;
  const mergedAt = typeof raw.merged_at === "string" && raw.merged_at.length > 0;
  const state: "open" | "closed" | "merged" = mergedAt
    ? "merged"
    : raw.state === "closed"
      ? "closed"
      : "open";
  const labels = Array.isArray(raw.labels)
    ? raw.labels
        .map((l) => (typeof l === "object" && l !== null && typeof (l as Record<string, unknown>).name === "string" ? (l as Record<string, unknown>).name as string : ""))
        .filter(Boolean)
    : [];
  const createdMs = typeof raw.created_at === "string" ? Date.parse(raw.created_at) : Date.now();
  const updatedMs = typeof raw.updated_at === "string" ? Date.parse(raw.updated_at) : createdMs;
  return {
    id: typeof raw.id === "number" ? raw.id : num,
    number: num,
    title,
    body: typeof raw.body === "string" ? raw.body : "",
    state,
    draft: raw.draft === true,
    authorLogin: typeof user.login === "string" ? user.login : "unknown",
    authorAvatar: typeof user.avatar_url === "string" ? user.avatar_url : null,
    headRef: typeof head.ref === "string" ? head.ref : "",
    headSha: typeof head.sha === "string" ? head.sha : "",
    baseRef: typeof base.ref === "string" ? base.ref : "main",
    baseSha: typeof base.sha === "string" ? base.sha : "",
    additions: typeof raw.additions === "number" ? raw.additions : 0,
    deletions: typeof raw.deletions === "number" ? raw.deletions : 0,
    changedFiles: typeof raw.changed_files === "number" ? raw.changed_files : 0,
    labels,
    htmlUrl,
    createdAt: Number.isFinite(createdMs) ? createdMs : Date.now(),
    updatedAt: Number.isFinite(updatedMs) ? updatedMs : Date.now()
  };
};

export const listRepoPullRequests = async (
  token: string,
  repo: string,
  state: "open" | "closed" | "all" = "all",
  perPage = 30
): Promise<{ readonly ok: true; readonly prs: readonly GitHubPrSummary[] } | { readonly ok: false; readonly error: string }> => {
  const resp = await fetch(
    `${GITHUB_API}/repos/${repo}/pulls?state=${state}&sort=updated&direction=desc&per_page=${Math.min(50, Math.max(1, perPage))}`,
    { headers: ghHeaders(token) }
  );
  if (!resp.ok) {
    const text = await resp.text().catch(() => "");
    return { ok: false, error: `GitHub pulls list failed for ${repo} (HTTP ${resp.status}): ${text.slice(0, 160)}` };
  }
  const items = (await resp.json().catch(() => [])) as unknown;
  if (!Array.isArray(items)) return { ok: false, error: "Unexpected GitHub response for pulls" };
  const prs: GitHubPrSummary[] = [];
  for (const item of items) {
    if (typeof item === "object" && item !== null) {
      const parsed = parsePrObject(item as Record<string, unknown>);
      if (parsed) prs.push(parsed);
    }
  }
  return { ok: true, prs };
};

const GITHUB_READ_TIMEOUT_MS = 25_000;

export const fetchSinglePullRequest = async (
  token: string,
  repo: string,
  prNumber: number
): Promise<{ readonly ok: true; readonly pr: GitHubPrSummary } | { readonly ok: false; readonly error: string }> => {
  const resp = await fetch(`${GITHUB_API}/repos/${repo}/pulls/${prNumber}`, {
    headers: ghHeaders(token),
    signal: AbortSignal.timeout(GITHUB_READ_TIMEOUT_MS)
  });
  if (!resp.ok) {
    return { ok: false, error: `GitHub PR #${prNumber} fetch failed (HTTP ${resp.status})` };
  }
  const body = (await resp.json().catch(() => null)) as Record<string, unknown> | null;
  const parsed = body ? parsePrObject(body) : undefined;
  if (!parsed) return { ok: false, error: "Invalid GitHub PR payload" };
  return { ok: true, pr: parsed };
};

export const listPullRequestFilesChecked = async (
  token: string,
  repo: string,
  prNumber: number,
  maxPages = 3
): Promise<
  | { readonly ok: true; readonly files: readonly PrFileSummary[] }
  | { readonly ok: false; readonly error: string }
> => {
  const out: PrFileSummary[] = [];
  for (let page = 1; page <= maxPages; page++) {
    const resp = await fetch(
      `${GITHUB_API}/repos/${repo}/pulls/${prNumber}/files?per_page=100&page=${page}`,
      { headers: ghHeaders(token), signal: AbortSignal.timeout(GITHUB_READ_TIMEOUT_MS) }
    );
    if (!resp.ok) {
      if (page === 1) {
        return { ok: false, error: `GitHub diff fetch failed (HTTP ${resp.status})` };
      }
      break;
    }
    const items = (await resp.json().catch(() => [])) as unknown;
    if (!Array.isArray(items) || items.length === 0) break;
    for (const raw of items) {
      if (typeof raw !== "object" || raw === null) continue;
      const f = raw as Record<string, unknown>;
      if (typeof f.filename !== "string") continue;
      out.push({
        filename: f.filename,
        status: typeof f.status === "string" ? f.status : "modified",
        additions: typeof f.additions === "number" ? f.additions : 0,
        deletions: typeof f.deletions === "number" ? f.deletions : 0,
        ...(typeof f.patch === "string" ? { patch: f.patch } : {})
      });
    }
    if (items.length < 100) break;
  }
  return { ok: true, files: out };
};

export const listPullRequestFiles = async (
  token: string,
  repo: string,
  prNumber: number,
  maxPages = 3
): Promise<readonly PrFileSummary[]> => {
  const res = await listPullRequestFilesChecked(token, repo, prNumber, maxPages);
  return res.ok ? res.files : [];
};

export const fetchRepoFileContent = async (
  token: string,
  repo: string,
  path: string,
  ref: string
): Promise<string | undefined> => {
  const cleanPath = path.replace(/^\/+/, "").split("/").map(encodeURIComponent).join("/");
  const resp = await fetch(
    `${GITHUB_API}/repos/${repo}/contents/${cleanPath}?ref=${encodeURIComponent(ref)}`,
    {
      headers: ghHeaders(token, { accept: "application/vnd.github.raw+json" }),
      signal: AbortSignal.timeout(GITHUB_READ_TIMEOUT_MS)
    }
  ).catch(() => null);
  if (!resp?.ok) return undefined;
  const text = await resp.text().catch(() => undefined);
  return text !== undefined && text.length <= 350_000 ? text : text?.slice(0, 350_000);
};

export interface RepoDirEntry {
  readonly name: string;
  readonly path: string;
  readonly type: string;
  readonly size: number;
}

export const listRepoDirectory = async (
  token: string,
  repo: string,
  path: string,
  ref: string
): Promise<readonly RepoDirEntry[] | undefined> => {
  const cleanPath = path.replace(/^\/+|\/+$/g, "");
  const suffix = cleanPath ? `/${cleanPath.split("/").map(encodeURIComponent).join("/")}` : "";
  const resp = await fetch(
    `${GITHUB_API}/repos/${repo}/contents${suffix}?ref=${encodeURIComponent(ref)}`,
    { headers: ghHeaders(token), signal: AbortSignal.timeout(GITHUB_READ_TIMEOUT_MS) }
  ).catch(() => null);
  if (!resp?.ok) return undefined;
  const body = (await resp.json().catch(() => null)) as unknown;
  if (!Array.isArray(body)) return undefined;
  return body
    .filter((item): item is Record<string, unknown> => typeof item === "object" && item !== null)
    .slice(0, 120)
    .map((item) => ({
      name: String(item.name ?? ""),
      path: String(item.path ?? ""),
      type: String(item.type ?? "file"),
      size: typeof item.size === "number" ? item.size : 0
    }));
};

export interface RepoCodeSearchMatch {
  readonly path: string;
  readonly fragments: readonly string[];
}

export const searchRepoCode = async (
  token: string,
  repo: string,
  query: string,
  limit = 15
): Promise<readonly RepoCodeSearchMatch[]> => {
  const clean = query.trim().slice(0, 160);
  if (!clean) return [];
  const q = encodeURIComponent(`${clean} repo:${repo}`);
  const resp = await fetch(
    `${GITHUB_API}/search/code?q=${q}&per_page=${Math.min(25, Math.max(1, limit))}`,
    {
      headers: ghHeaders(token, { accept: "application/vnd.github.text-match+json" }),
      signal: AbortSignal.timeout(GITHUB_READ_TIMEOUT_MS)
    }
  ).catch(() => null);
  if (!resp?.ok) return [];
  const body = (await resp.json().catch(() => null)) as { items?: unknown[] } | null;
  if (!Array.isArray(body?.items)) return [];
  return body.items
    .filter((item): item is Record<string, unknown> => typeof item === "object" && item !== null)
    .map((item) => {
      const textMatches = Array.isArray(item.text_matches) ? item.text_matches : [];
      const fragments = textMatches
        .filter((tm): tm is Record<string, unknown> => typeof tm === "object" && tm !== null)
        .map((tm) => (typeof tm.fragment === "string" ? tm.fragment.trim() : ""))
        .filter(Boolean)
        .slice(0, 3);
      return {
        path: String(item.path ?? ""),
        fragments
      };
    })
    .filter((m) => m.path.length > 0);
};

export interface CommitCheckRunSummary {
  readonly name: string;
  readonly status: string;
  readonly conclusion: string | null;
  readonly summary: string | null;
}

export const listCommitChecks = async (
  token: string,
  repo: string,
  ref: string
): Promise<readonly CommitCheckRunSummary[]> => {
  const resp = await fetch(
    `${GITHUB_API}/repos/${repo}/commits/${encodeURIComponent(ref)}/check-runs?per_page=50`,
    { headers: ghHeaders(token), signal: AbortSignal.timeout(GITHUB_READ_TIMEOUT_MS) }
  ).catch(() => null);
  if (!resp?.ok) return [];
  const body = (await resp.json().catch(() => null)) as { check_runs?: unknown[] } | null;
  if (!Array.isArray(body?.check_runs)) return [];
  return body.check_runs
    .filter((r): r is Record<string, unknown> => typeof r === "object" && r !== null)
    .map((r) => {
      const output = typeof r.output === "object" && r.output !== null ? (r.output as Record<string, unknown>) : null;
      return {
        name: String(r.name ?? "check"),
        status: String(r.status ?? "unknown"),
        conclusion: typeof r.conclusion === "string" ? r.conclusion : null,
        summary: typeof output?.summary === "string" ? output.summary.slice(0, 400) : null
      };
    });
};

export const listPullRequestComments = async (
  token: string,
  repo: string,
  prNumber: number
): Promise<readonly GitHubPrCommentItem[]> => {
  const [issueRes, reviewCommentsRes, reviewsRes] = await Promise.all([
    fetch(`${GITHUB_API}/repos/${repo}/issues/${prNumber}/comments?per_page=100`, { headers: ghHeaders(token) }).catch(() => null),
    fetch(`${GITHUB_API}/repos/${repo}/pulls/${prNumber}/comments?per_page=100`, { headers: ghHeaders(token) }).catch(() => null),
    fetch(`${GITHUB_API}/repos/${repo}/pulls/${prNumber}/reviews?per_page=100`, { headers: ghHeaders(token) }).catch(() => null)
  ]);

  const out: GitHubPrCommentItem[] = [];

  if (issueRes?.ok) {
    const items = (await issueRes.json().catch(() => [])) as unknown[];
    for (const raw of Array.isArray(items) ? items : []) {
      if (typeof raw !== "object" || raw === null) continue;
      const c = raw as Record<string, unknown>;
      const user = (c.user && typeof c.user === "object" ? c.user : {}) as Record<string, unknown>;
      if (typeof c.id !== "number" || typeof c.body !== "string") continue;
      const createdAt = typeof c.created_at === "string" ? Date.parse(c.created_at) : Date.now();
      const updatedAt = typeof c.updated_at === "string" ? Date.parse(c.updated_at) : createdAt;
      out.push({
        githubCommentId: c.id,
        kind: "issue",
        authorLogin: typeof user.login === "string" ? user.login : "unknown",
        authorAvatar: typeof user.avatar_url === "string" ? user.avatar_url : null,
        body: c.body,
        path: null,
        line: null,
        reviewState: null,
        htmlUrl: typeof c.html_url === "string" ? c.html_url : null,
        createdAt: Number.isFinite(createdAt) ? createdAt : Date.now(),
        updatedAt: Number.isFinite(updatedAt) ? updatedAt : Date.now()
      });
    }
  }

  if (reviewCommentsRes?.ok) {
    const items = (await reviewCommentsRes.json().catch(() => [])) as unknown[];
    for (const raw of Array.isArray(items) ? items : []) {
      if (typeof raw !== "object" || raw === null) continue;
      const c = raw as Record<string, unknown>;
      const user = (c.user && typeof c.user === "object" ? c.user : {}) as Record<string, unknown>;
      if (typeof c.id !== "number" || typeof c.body !== "string") continue;
      const createdAt = typeof c.created_at === "string" ? Date.parse(c.created_at) : Date.now();
      const updatedAt = typeof c.updated_at === "string" ? Date.parse(c.updated_at) : createdAt;
      out.push({
        githubCommentId: c.id,
        kind: "inline",
        authorLogin: typeof user.login === "string" ? user.login : "unknown",
        authorAvatar: typeof user.avatar_url === "string" ? user.avatar_url : null,
        body: c.body,
        path: typeof c.path === "string" ? c.path : null,
        line: typeof c.line === "number" ? c.line : typeof c.original_line === "number" ? c.original_line : null,
        reviewState: null,
        htmlUrl: typeof c.html_url === "string" ? c.html_url : null,
        createdAt: Number.isFinite(createdAt) ? createdAt : Date.now(),
        updatedAt: Number.isFinite(updatedAt) ? updatedAt : Date.now()
      });
    }
  }

  if (reviewsRes?.ok) {
    const items = (await reviewsRes.json().catch(() => [])) as unknown[];
    for (const raw of Array.isArray(items) ? items : []) {
      if (typeof raw !== "object" || raw === null) continue;
      const r = raw as Record<string, unknown>;
      const user = (r.user && typeof r.user === "object" ? r.user : {}) as Record<string, unknown>;
      if (typeof r.id !== "number") continue;
      const body = typeof r.body === "string" ? r.body.trim() : "";
      const state = typeof r.state === "string" ? r.state : null;
      if (!body && state === "COMMENTED") continue;
      const submittedAt = typeof r.submitted_at === "string" ? Date.parse(r.submitted_at) : Date.now();
      out.push({
        githubCommentId: r.id,
        kind: "review",
        authorLogin: typeof user.login === "string" ? user.login : "unknown",
        authorAvatar: typeof user.avatar_url === "string" ? user.avatar_url : null,
        body: body || `Submitted review: ${state ?? "REVIEWED"}`,
        path: null,
        line: null,
        reviewState: state,
        htmlUrl: typeof r.html_url === "string" ? r.html_url : null,
        createdAt: Number.isFinite(submittedAt) ? submittedAt : Date.now(),
        updatedAt: Number.isFinite(submittedAt) ? submittedAt : Date.now()
      });
    }
  }

  out.sort((a, b) => a.createdAt - b.createdAt);
  return out;
};

const formatGitHubApiError = (
  data: Record<string, unknown> | undefined,
  status: number,
  fallbackLabel: string
): string => {
  const base = (typeof data?.message === "string" && data.message.trim()) || `${fallbackLabel} (HTTP ${status})`;
  const errors = Array.isArray(data?.errors) ? data.errors : [];
  if (errors.length === 0) return base;
  const details = errors
    .slice(0, 3)
    .map((e) => {
      if (typeof e === "string") return e.trim();
      if (typeof e === "object" && e !== null) {
        const obj = e as Record<string, unknown>;
        if (typeof obj.message === "string" && obj.message.trim()) return obj.message.trim();
        const parts = [obj.resource, obj.field, obj.code]
          .filter((x): x is string => typeof x === "string" && Boolean(x.trim()));
        if (parts.length > 0) return parts.join(".");
      }
      return "";
    })
    .filter(Boolean);
  return details.length > 0 ? `${base}: ${details.join("; ")}` : base;
};

const GITHUB_WRITE_TIMEOUT_MS = 30_000;

export const postGitHubIssueComment = async (
  token: string,
  repo: string,
  prNumber: number,
  body: string
): Promise<
  | { readonly ok: true; readonly id: number; readonly htmlUrl: string; readonly login: string; readonly avatarUrl: string | null }
  | { readonly ok: false; readonly error: string }
> => {
  const resp = await fetch(`${GITHUB_API}/repos/${repo}/issues/${prNumber}/comments`, {
    method: "POST",
    headers: ghHeaders(token, { "content-type": "application/json" }),
    body: JSON.stringify({ body }),
    signal: AbortSignal.timeout(GITHUB_WRITE_TIMEOUT_MS)
  });
  const data = (await resp.json().catch(() => undefined)) as Record<string, unknown> | undefined;
  if (!resp.ok || !data || typeof data.id !== "number") {
    return {
      ok: false,
      error: formatGitHubApiError(data, resp.status, "GitHub comment failed")
    };
  }
  const user = (data.user && typeof data.user === "object" ? data.user : {}) as Record<string, unknown>;
  return {
    ok: true,
    id: data.id,
    htmlUrl: typeof data.html_url === "string" ? data.html_url : "",
    login: typeof user.login === "string" ? user.login : "unknown",
    avatarUrl: typeof user.avatar_url === "string" ? user.avatar_url : null
  };
};

export const postGitHubInlineComment = async (
  token: string,
  repo: string,
  prNumber: number,
  options: { readonly body: string; readonly commitId: string; readonly path: string; readonly line: number; readonly side?: "LEFT" | "RIGHT" }
): Promise<
  | { readonly ok: true; readonly id: number; readonly htmlUrl: string; readonly login: string; readonly avatarUrl: string | null }
  | { readonly ok: false; readonly error: string; readonly status: number }
> => {
  const resp = await fetch(`${GITHUB_API}/repos/${repo}/pulls/${prNumber}/comments`, {
    method: "POST",
    headers: ghHeaders(token, { "content-type": "application/json" }),
    body: JSON.stringify({
      body: options.body,
      commit_id: options.commitId,
      path: options.path,
      line: options.line,
      side: options.side ?? "RIGHT"
    }),
    signal: AbortSignal.timeout(GITHUB_WRITE_TIMEOUT_MS)
  });
  const data = (await resp.json().catch(() => undefined)) as Record<string, unknown> | undefined;
  if (!resp.ok || !data || typeof data.id !== "number") {
    return {
      ok: false,
      status: resp.status,
      error: formatGitHubApiError(data, resp.status, "GitHub inline comment failed")
    };
  }
  const user = (data.user && typeof data.user === "object" ? data.user : {}) as Record<string, unknown>;
  return {
    ok: true,
    id: data.id,
    htmlUrl: typeof data.html_url === "string" ? data.html_url : "",
    login: typeof user.login === "string" ? user.login : "unknown",
    avatarUrl: typeof user.avatar_url === "string" ? user.avatar_url : null
  };
};

export const submitGitHubPullReview = async (
  token: string,
  repo: string,
  prNumber: number,
  options: {
    readonly commitId?: string;
    readonly body: string;
    readonly event: "APPROVE" | "REQUEST_CHANGES" | "COMMENT";
    readonly comments?: readonly { readonly path: string; readonly line: number; readonly side?: "LEFT" | "RIGHT"; readonly body: string }[];
  }
): Promise<
  | {
      readonly ok: true;
      readonly id: number;
      readonly htmlUrl: string;
      readonly login: string;
      readonly avatarUrl: string | null;
      readonly fallbackWithoutInline?: boolean;
      readonly effectiveEvent?: "APPROVE" | "REQUEST_CHANGES" | "COMMENT";
    }
  | { readonly ok: false; readonly error: string }
> => {
  const buildPayload = (
    includeInline: boolean,
    includeCommitId: boolean,
    event: "APPROVE" | "REQUEST_CHANGES" | "COMMENT"
  ) => ({
    ...(includeCommitId && options.commitId ? { commit_id: options.commitId } : {}),
    body: options.body,
    event,
    ...(includeInline && options.comments && options.comments.length > 0
      ? {
          comments: options.comments.map((c) => ({
            path: c.path,
            line: c.line,
            side: c.side ?? "RIGHT",
            body: c.body
          }))
        }
      : {})
  });

  const postReview = async (payload: Record<string, unknown>) => {
    const resp = await fetch(`${GITHUB_API}/repos/${repo}/pulls/${prNumber}/reviews`, {
      method: "POST",
      headers: ghHeaders(token, { "content-type": "application/json" }),
      body: JSON.stringify(payload),
      signal: AbortSignal.timeout(GITHUB_WRITE_TIMEOUT_MS)
    });
    const data = (await resp.json().catch(() => undefined)) as Record<string, unknown> | undefined;
    return { resp, data };
  };

  let effectiveEvent: "APPROVE" | "REQUEST_CHANGES" | "COMMENT" = options.event;
  let fallbackWithoutInline = false;

  let { resp, data } = await postReview(buildPayload(true, true, effectiveEvent));

  // Fallback 1: if GitHub rejects an off-diff inline anchor with 422,
  // retry submitting the review body without inline comments.
  if (resp.status === 422 && options.comments && options.comments.length > 0) {
    fallbackWithoutInline = true;
    ({ resp, data } = await postReview(buildPayload(false, true, effectiveEvent)));
  }

  // Fallback 2: if GitHub still returns 422 (e.g. stale commit_id after a new push,
  // or REQUEST_CHANGES/APPROVE disallowed on a draft/own PR), retry as COMMENT
  // without commit_id so the formatted review still lands on the PR.
  if (resp.status === 422 && (Boolean(options.commitId) || effectiveEvent !== "COMMENT")) {
    if (options.comments && options.comments.length > 0) fallbackWithoutInline = true;
    effectiveEvent = "COMMENT";
    ({ resp, data } = await postReview(buildPayload(false, false, effectiveEvent)));
  }

  if (!resp.ok || !data || typeof data.id !== "number") {
    return {
      ok: false,
      error: formatGitHubApiError(data, resp.status, "GitHub review submit failed")
    };
  }
  const user = (data.user && typeof data.user === "object" ? data.user : {}) as Record<string, unknown>;
  return {
    ok: true,
    id: data.id,
    htmlUrl: typeof data.html_url === "string" ? data.html_url : "",
    login: typeof user.login === "string" ? user.login : "unknown",
    avatarUrl: typeof user.avatar_url === "string" ? user.avatar_url : null,
    ...(fallbackWithoutInline ? { fallbackWithoutInline } : {}),
    ...(effectiveEvent !== options.event ? { effectiveEvent } : {})
  };
};

// ── Per-admin GitHub Connection Routes (`/api/connections/github/*`) ─────────

interface GithubDeviceFlowCookie {
  readonly v: 1;
  readonly typ: "admin_gh_device";
  readonly userId: string;
  readonly deviceCode: string;
  readonly intervalSecs: number;
  readonly exp: number;
}

export const handleAdminGithubConnectionApi = async (
  request: Request,
  env: Env,
  url: URL,
  nowMs = Date.now()
): Promise<Response | undefined> => {
  if (!url.pathname.startsWith("/api/connections/github")) return undefined;

  const auth = await resolveAdminAuth(request, env, url, nowMs);
  if (!auth.ok) return json({ error: auth.reason }, auth.status);
  if (!checkAdminCsrf(request, url, auth.actor)) return json({ error: "csrf_failed" }, 403);
  if (!env.ERRORS_DB) return json({ error: "db_not_configured" }, 503);

  const sub = url.pathname.slice("/api/connections/github".length);

  // GET /api/connections/github
  if ((sub === "" || sub === "/") && request.method === "GET") {
    return json(await getAdminGithubConnectionStatus(env, auth.actor.userId));
  }

  // POST /api/connections/github/device/start
  if (sub === "/device/start" && request.method === "POST") {
    if (!env.VAULT) return json({ error: "vault_unavailable", message: "Vault service is not available." }, 503);
    const secret = signingSecret(env);
    if (!secret) return json({ error: "signing_secret_unavailable" }, 503);
    const started = await env.VAULT.adminGithubDeviceStart();
    if (!started.ok) return json({ error: started.error, message: started.message }, started.status);
    const flowToken = await signCookiePayload(
      secret,
      {
        v: 1,
        typ: "admin_gh_device",
        userId: auth.actor.userId,
        deviceCode: started.value.deviceCode,
        intervalSecs: started.value.intervalSecs,
        exp: nowMs + started.value.expiresInSecs * 1000
      } satisfies GithubDeviceFlowCookie,
      "gh_device_flow"
    );

    return json({
      flowToken,
      userCode: started.value.userCode,
      verificationUri: started.value.verificationUri,
      intervalSecs: started.value.intervalSecs,
      expiresAt: nowMs + started.value.expiresInSecs * 1000
    });
  }

  // POST /api/connections/github/device/poll
  if (sub === "/device/poll" && request.method === "POST") {
    if (!env.VAULT) return json({ error: "vault_unavailable", message: "Vault service is not available." }, 503);
    const secret = signingSecret(env);
    if (!secret) return json({ error: "signing_secret_unavailable" }, 503);
    const body = (await request.json().catch(() => null)) as { readonly flowToken?: string } | null;
    if (!body?.flowToken) return json({ error: "bad_request", message: "flowToken is required." }, 400);
    const flow = await verifyCookiePayload<GithubDeviceFlowCookie>(secret, body.flowToken, "gh_device_flow");
    if (!flow || flow.typ !== "admin_gh_device" || flow.userId !== auth.actor.userId || flow.exp <= nowMs) {
      return json({ state: "failed", error: "GitHub device code expired. Start sign-in again." });
    }
    const polled = await env.VAULT.adminGithubDevicePoll(flow.deviceCode, flow.intervalSecs);
    if (!polled.ok) return json({ state: "failed", error: polled.message });
    if (polled.value.state === "connected") {
      const t = polled.value.tokens;
      await saveAdminGithubPayload(
        env,
        auth.actor.userId,
        {
          kind: "device_oauth",
          accessToken: t.accessToken,
          ...(t.refreshToken ? { refreshToken: t.refreshToken } : {}),
          ...(t.expiresAt !== undefined ? { expiresAt: t.expiresAt } : {}),
          ...(t.refreshTokenExpiresAt !== undefined ? { refreshTokenExpiresAt: t.refreshTokenExpiresAt } : {}),
          login: t.login ?? auth.actor.email.split("@")[0] ?? "github-user",
          ...(t.avatarUrl ? { avatarUrl: t.avatarUrl } : {}),
          updatedAt: nowMs
        },
        nowMs
      );
      return json({
        state: "connected",
        connection: await getAdminGithubConnectionStatus(env, auth.actor.userId)
      });
    }
    return json(polled.value);
  }

  // POST /api/connections/github/pat — Personal Access Token option
  if (sub === "/pat" && request.method === "POST") {
    const body = (await request.json().catch(() => null)) as { readonly token?: string } | null;
    const token = body?.token?.trim() ?? "";
    if (!token || token.length < 16) {
      return json({ error: "bad_request", message: "Enter a valid GitHub Personal Access Token." }, 400);
    }
    const resp = await fetch(`${GITHUB_API}/user`, { headers: ghHeaders(token) }).catch(() => null);
    if (!resp?.ok) {
      return json({ error: "unauthorized", message: `GitHub rejected that token (HTTP ${resp?.status ?? "network"}).` }, 401);
    }
    const user = (await resp.json().catch(() => undefined)) as Record<string, unknown> | undefined;
    const login = typeof user?.login === "string" && user.login ? user.login : undefined;
    if (!login) return json({ error: "upstream", message: "Could not read GitHub profile for token." }, 502);
    await saveAdminGithubPayload(
      env,
      auth.actor.userId,
      {
        kind: "pat",
        accessToken: token,
        login,
        ...(typeof user?.avatar_url === "string" ? { avatarUrl: user.avatar_url } : {}),
        updatedAt: nowMs
      },
      nowMs
    );
    return json({ ok: true, connection: await getAdminGithubConnectionStatus(env, auth.actor.userId) });
  }

  // DELETE /api/connections/github
  if ((sub === "" || sub === "/") && request.method === "DELETE") {
    await env.ERRORS_DB.prepare(`DELETE FROM admin_connections WHERE id = ?`)
      .bind(userGithubRowId(auth.actor.userId))
      .run();
    return json({ ok: true, connection: await getAdminGithubConnectionStatus(env, auth.actor.userId) });
  }

  return undefined;
};

/** Helper to resolve either the admin's personal GitHub token or Zeron Bot token for posting. */
export const resolveCommentPostingToken = async (
  env: Env,
  actor: AdminActor,
  repo: string,
  postAs: "user" | "bot" | "auto",
  nowMs = Date.now()
): Promise<
  | { readonly ok: true; readonly token: string; readonly identity: "user" | "bot"; readonly label: string }
  | { readonly ok: false; readonly error: string }
> => {
  if (postAs === "user" || postAs === "auto") {
    const user = await resolveAdminGithubToken(env, actor.userId, nowMs);
    if (user.ok) {
      return { ok: true, token: user.token, identity: "user", label: `@${user.login}` };
    }
    if (postAs === "user") {
      return { ok: false, error: user.error };
    }
  }
  const bot = await getBotTokenForRepo(env, { repo, permissions: "write" });
  if (!bot.ok) return { ok: false, error: bot.error };
  return { ok: true, token: bot.token, identity: "bot", label: "zeronsh[bot]" };
};
