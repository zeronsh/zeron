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

export interface AdminGithubAccountItem {
  readonly id: string;
  readonly login: string;
  readonly avatarUrl: string | null;
  readonly kind: "device_oauth" | "pat";
  readonly status: "connected" | "needs_reconnect" | "error";
  readonly isDefault: boolean;
  readonly expiresAt: number | null;
  readonly updatedAt: number;
  readonly lastError: string | null;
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
  readonly accounts: readonly AdminGithubAccountItem[];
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
const userGithubAccountRowId = (userId: string, login: string): string =>
  `user:${userId}:github:${login.trim().toLowerCase()}`;
const userGithubAccountAad = (userId: string, login: string): string =>
  `user|${userId}|github|${login.trim().toLowerCase()}`;

const aadForGithubRow = (userId: string, rowId: string, accountLabel: string | null): string => {
  const legacyId = userGithubRowId(userId);
  if (rowId === legacyId) return userGithubAad(userId);
  const prefix = `${legacyId}:`;
  if (rowId.startsWith(prefix)) {
    return `user|${userId}|github|${rowId.slice(prefix.length)}`;
  }
  return accountLabel ? userGithubAccountAad(userId, accountLabel) : userGithubAad(userId);
};

const ghHeaders = (token: string, extra: Record<string, string> = {}): Record<string, string> => ({
  accept: "application/vnd.github+json",
  authorization: `Bearer ${token}`,
  "user-agent": "zeron-admin",
  "x-github-api-version": "2022-11-28",
  ...extra
});

export const isValidRepoName = (repo: string): boolean =>
  /^[A-Za-z0-9](?:[A-Za-z0-9-]{0,38})\/[A-Za-z0-9._-]{1,100}$/.test(repo);

export const FIRST_PARTY_GITHUB_OWNERS = new Set(["zeronsh"]);

export const isFirstPartyOwner = (owner: string): boolean =>
  FIRST_PARTY_GITHUB_OWNERS.has(owner.trim().toLowerCase());

export const isFirstPartyRepo = (repo: string): boolean => {
  const trimmed = repo.trim();
  if (!isValidRepoName(trimmed)) return false;
  return isFirstPartyOwner(trimmed.split("/")[0] ?? "");
};

export interface VerifiedExternalRepo {
  readonly repo: string;
  readonly fullName: string;
  readonly ownerUserId: string;
  readonly ownerGithubLogin: string;
  readonly githubRepoId: number | null;
  readonly verifiedAt: number;
}

const parsePositiveRepoId = (value: unknown): number | null =>
  typeof value === "number" && Number.isSafeInteger(value) && value > 0 ? value : null;

export const lookupVerifiedExternalRepo = async (
  env: Env,
  repo: string
): Promise<VerifiedExternalRepo | null> => {
  if (!env.ERRORS_DB) return null;
  const key = repo.trim().toLowerCase();
  if (!key) return null;
  const row = await env.ERRORS_DB.prepare(
    `SELECT repo, full_name, owner_user_id, owner_github_login, github_repo_id, verified_at
     FROM admin_verified_repos WHERE repo = ?`
  )
    .bind(key)
    .first<{
      repo: string;
      full_name: string;
      owner_user_id: string;
      owner_github_login: string;
      github_repo_id: number | null;
      verified_at: number;
    }>()
    .catch(() => null);
  if (!row) return null;
  return {
    repo: row.repo,
    fullName: row.full_name,
    ownerUserId: row.owner_user_id,
    ownerGithubLogin: row.owner_github_login,
    githubRepoId: parsePositiveRepoId(row.github_repo_id),
    verifiedAt: row.verified_at
  };
};

export const listVerifiedExternalReposStrict = async (
  env: Env
): Promise<Map<string, VerifiedExternalRepo>> => {
  if (!env.ERRORS_DB) {
    throw new Error("ERRORS_DB binding is unavailable.");
  }
  const map = new Map<string, VerifiedExternalRepo>();
  const rows = await env.ERRORS_DB.prepare(
    `SELECT repo, full_name, owner_user_id, owner_github_login, github_repo_id, verified_at FROM admin_verified_repos`
  ).all<{
    repo: string;
    full_name: string;
    owner_user_id: string;
    owner_github_login: string;
    github_repo_id: number | null;
    verified_at: number;
  }>();
  for (const row of rows.results ?? []) {
    map.set(row.repo.toLowerCase(), {
      repo: row.repo.toLowerCase(),
      fullName: row.full_name,
      ownerUserId: row.owner_user_id,
      ownerGithubLogin: row.owner_github_login,
      githubRepoId: parsePositiveRepoId(row.github_repo_id),
      verifiedAt: row.verified_at
    });
  }
  return map;
};

export const listVerifiedExternalRepos = async (env: Env): Promise<Map<string, VerifiedExternalRepo>> => {
  if (!env.ERRORS_DB) return new Map();
  return listVerifiedExternalReposStrict(env).catch(() => new Map());
};

export const buildRecordVerifiedExternalRepoStmt = (
  db: D1Database,
  entry: VerifiedExternalRepo
): D1PreparedStatement =>
  db
    .prepare(
      `INSERT INTO admin_verified_repos (repo, full_name, owner_user_id, owner_github_login, github_repo_id, verified_at)
       VALUES (?, ?, ?, ?, ?, ?)
       ON CONFLICT(repo) DO UPDATE SET
         full_name = excluded.full_name,
         owner_user_id = excluded.owner_user_id,
         owner_github_login = excluded.owner_github_login,
         github_repo_id = excluded.github_repo_id,
         verified_at = excluded.verified_at`
    )
    .bind(
      entry.repo.toLowerCase(),
      entry.fullName,
      entry.ownerUserId,
      entry.ownerGithubLogin,
      entry.githubRepoId,
      entry.verifiedAt
    );

export const recordVerifiedExternalRepo = async (
  env: Env,
  entry: VerifiedExternalRepo
): Promise<void> => {
  if (!env.ERRORS_DB) return;
  await buildRecordVerifiedExternalRepoStmt(env.ERRORS_DB, entry).run();
};

/**
 * Verify that the GitHub user token owns or has write/maintain/admin permissions
 * on `repo` (`owner/name`), optionally asserting immutable GitHub repository ID
 * identity. Prevents admins from adding arbitrary third-party customer
 * repositories or silently inheriting approval across replaced repositories.
 */
export const verifyAdminOwnsGithubRepo = async (
  token: string,
  expectedLogin: string,
  repo: string,
  expectedRepoId?: number
): Promise<
  | { readonly ok: true; readonly fullName: string; readonly ownerLogin: string; readonly repoId: number; readonly private: boolean }
  | { readonly ok: false; readonly error: string; readonly status: number }
> => {
  const trimmed = repo.trim();
  if (!isValidRepoName(trimmed)) {
    return { ok: false, error: `Invalid repository name "${trimmed}". Use owner/repo format.`, status: 400 };
  }
  const resp = await fetch(`${GITHUB_API}/repos/${trimmed}`, {
    headers: ghHeaders(token),
    signal: AbortSignal.timeout(25_000)
  }).catch(() => null);
  if (!resp) {
    return { ok: false, error: `Could not reach GitHub to verify access to ${trimmed}.`, status: 502 };
  }
  if (resp.status === 404 || resp.status === 403) {
    return {
      ok: false,
      error: `Your connected GitHub account (@${expectedLogin}) does not have access to ${trimmed}. Only repos you own or have write access to can be added outside zeronsh.`,
      status: 403
    };
  }
  if (!resp.ok) {
    return { ok: false, error: `GitHub repo verification failed for ${trimmed} (HTTP ${resp.status}).`, status: 502 };
  }
  const body = (await resp.json().catch(() => null)) as {
    id?: unknown;
    full_name?: unknown;
    private?: unknown;
    owner?: { login?: unknown };
    permissions?: { admin?: unknown; maintain?: unknown; push?: unknown };
  } | null;
  const repoId = parsePositiveRepoId(body?.id);
  if (!body || typeof body.full_name !== "string" || repoId === null) {
    return { ok: false, error: `Unexpected GitHub response while verifying ${trimmed}.`, status: 502 };
  }
  if (typeof expectedRepoId === "number" && repoId !== expectedRepoId) {
    return {
      ok: false,
      error: `GitHub repository "${body.full_name}" (id ${repoId}) no longer matches the originally approved repository (id ${expectedRepoId}). Re-verify it in Admin Settings before syncing.`,
      status: 403
    };
  }
  const ownerLogin = typeof body.owner?.login === "string" ? body.owner.login : trimmed.split("/")[0] ?? "";
  const isOwner = ownerLogin.toLowerCase() === expectedLogin.trim().toLowerCase();
  const hasWrite =
    body.permissions?.admin === true ||
    body.permissions?.maintain === true ||
    body.permissions?.push === true;
  if (!isOwner && !hasWrite) {
    return {
      ok: false,
      error: `Your connected GitHub account (@${expectedLogin}) does not own or have write access to ${body.full_name}.`,
      status: 403
    };
  }
  return {
    ok: true,
    fullName: body.full_name,
    ownerLogin,
    repoId,
    private: body.private === true
  };
};

export interface AdminPersonalGithubRepo {
  readonly fullName: string;
  readonly defaultBranch: string;
  readonly private: boolean;
  readonly owner: string;
  readonly pushedAt: number;
  readonly accountLogin: string;
}

/**
 * List repositories owned or writable by the calling admin's personal GitHub
 * connection (excluding first-party `zeronsh/*`, which are shown separately).
 */
export const listAdminOwnedGithubRepos = async (
  token: string,
  login: string
): Promise<readonly AdminPersonalGithubRepo[]> => {
  const resp = await fetch(
    `${GITHUB_API}/user/repos?affiliation=owner,organization_member&sort=pushed&direction=desc&per_page=60`,
    {
      headers: ghHeaders(token),
      signal: AbortSignal.timeout(25_000)
    }
  ).catch(() => null);
  if (!resp || !resp.ok) return [];
  const items = (await resp.json().catch(() => [])) as unknown;
  if (!Array.isArray(items)) return [];
  const loginLower = login.trim().toLowerCase();
  const out: AdminPersonalGithubRepo[] = [];
  for (const item of items) {
    if (typeof item !== "object" || item === null) continue;
    const r = item as {
      full_name?: unknown;
      default_branch?: unknown;
      private?: unknown;
      pushed_at?: unknown;
      owner?: { login?: unknown };
      permissions?: { admin?: unknown; maintain?: unknown; push?: unknown };
    };
    if (typeof r.full_name !== "string" || !isValidRepoName(r.full_name)) continue;
    const owner = typeof r.owner?.login === "string" ? r.owner.login : r.full_name.split("/")[0] ?? "";
    if (isFirstPartyOwner(owner)) continue;
    const ownedOrWritable =
      owner.toLowerCase() === loginLower ||
      r.permissions?.admin === true ||
      r.permissions?.maintain === true ||
      r.permissions?.push === true;
    if (!ownedOrWritable) continue;
    const pushedMs = typeof r.pushed_at === "string" ? Date.parse(r.pushed_at) : 0;
    out.push({
      fullName: r.full_name,
      defaultBranch: typeof r.default_branch === "string" && r.default_branch ? r.default_branch : "main",
      private: r.private === true,
      owner,
      pushedAt: Number.isFinite(pushedMs) ? pushedMs : 0,
      accountLogin: login
    });
  }
  return out;
};

/**
 * Mint a 1-hour Zeron Bot installation token via VAULT for first-party `zeronsh/*`
 * repos, or for ownership-verified external repos (proving ownership to Vault via
 * the verifying admin's GitHub token, and falling back cleanly to that admin's
 * personal token if Zeron Bot is not installed on the external repo).
 */
export const getBotTokenForRepo = async (
  env: Env,
  options: { readonly repo?: string; readonly owner?: string; readonly permissions?: "read" | "write" }
): Promise<
  | { readonly ok: true; readonly token: string; readonly expiresAt: number; readonly identityLabel?: string }
  | { readonly ok: false; readonly error: string }
> => {
  const repo = options.repo?.trim();
  const owner = (repo ? repo.split("/")[0] : options.owner?.trim() || "zeronsh") ?? "zeronsh";

  if (isFirstPartyOwner(owner)) {
    if (env.VAULT) {
      try {
        const res = await env.VAULT.adminGithubBotToken(options);
        if (res.ok) {
          return { ok: true, token: res.value.token, expiresAt: res.value.expiresAt, identityLabel: "zeronsh[bot]" };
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
  }

  // External repo outside zeronsh: MUST be ownership-verified in admin_verified_repos
  if (!repo || !isValidRepoName(repo)) {
    return {
      ok: false,
      error: `External owner "${owner}" requires a verified owner/repo entry in Admin Settings.`
    };
  }
  const verified = await lookupVerifiedExternalRepo(env, repo);
  if (!verified) {
    return {
      ok: false,
      error: `Repository "${repo}" is outside zeronsh and has not been ownership-verified in Admin Settings.`
    };
  }
  if (verified.githubRepoId === null) {
    return {
      ok: false,
      error: `External repository "${verified.fullName}" must be re-verified in Admin Settings to bind its immutable GitHub repository ID.`
    };
  }
  const expectedRepoId = verified.githubRepoId;

  const ownerProof = await resolveAdminGithubToken(env, verified.ownerUserId, Date.now(), verified.ownerGithubLogin);
  if (!ownerProof.ok) {
    return {
      ok: false,
      error: `GitHub connection for @${verified.ownerGithubLogin} (owner of ${verified.fullName}) is unavailable: ${ownerProof.error}`
    };
  }

  const isWrite = options.permissions === "write";
  const writeUnavailableError = `Auto-posting requires the Zeron Bot GitHub App to be installed on "${verified.fullName}" (personal GitHub tokens are not used for automated writes).`;

  const tryVerifiedReadFallback = async (): Promise<
    | { readonly ok: true; readonly token: string; readonly expiresAt: number; readonly identityLabel?: string }
    | { readonly ok: false; readonly error: string }
  > => {
    // Before ever returning the personal token for an external repo read fallback, perform a live
    // GitHub ownership/write-access + immutable repo ID verification so a former owner downgraded
    // to read-only OR a replacement repository under the same name cannot inherit prior approval.
    const liveOwnership = await verifyAdminOwnsGithubRepo(
      ownerProof.token,
      ownerProof.login,
      verified.fullName,
      expectedRepoId
    );
    if (!liveOwnership.ok) {
      return { ok: false, error: liveOwnership.error };
    }
    return {
      ok: true,
      token: ownerProof.token,
      expiresAt: Date.now() + 30 * 60_000,
      identityLabel: `@${ownerProof.login}`
    };
  };

  if (env.VAULT) {
    try {
      const res = await env.VAULT.adminGithubBotToken({
        repo: verified.fullName,
        permissions: options.permissions,
        ownerProofToken: ownerProof.token,
        expectedRepoId
      });
      if (res.ok) {
        return { ok: true, token: res.value.token, expiresAt: res.value.expiresAt, identityLabel: "zeronsh[bot]" };
      }
      // Fail closed if Vault rejected ownership proof!
      if (res.status === 403 || res.error === "forbidden") {
        return { ok: false, error: res.message };
      }
      // Never use another admin's personal GitHub token for automated writes (review posts).
      if (isWrite) {
        return {
          ok: false,
          error:
            res.status === 404 || res.error === "not_found" || res.error === "unavailable" || res.error === "disabled"
              ? writeUnavailableError
              : res.message
        };
      }
      // For read-only sync/inspection on verified external repos without Zeron Bot installed,
      // re-verify current GitHub ownership/write access before falling back to the owner's token.
      if (res.status === 404 || res.error === "not_found" || res.error === "unavailable" || res.error === "disabled") {
        return tryVerifiedReadFallback();
      }
      return { ok: false, error: res.message };
    } catch {
      // Fail closed on Vault RPC failures — never bypass ownership verification during a Vault outage.
      return {
        ok: false,
        error: isWrite
          ? writeUnavailableError
          : `Vault service is unavailable to verify external repository "${verified.fullName}".`
      };
    }
  }

  if (isWrite) {
    return { ok: false, error: writeUnavailableError };
  }

  return tryVerifiedReadFallback();
};

interface GithubConnectionDbRow {
  id: string;
  status: string;
  account_label: string | null;
  account_id: string | null;
  avatar_url: string | null;
  plan: string | null;
  encrypted_payload: string;
  expires_at: number | null;
  last_error: string | null;
  updated_at: number;
}

const listUserGithubConnectionRows = async (env: Env, userId: string): Promise<GithubConnectionDbRow[]> => {
  if (!env.ERRORS_DB) return [];
  const res = await env.ERRORS_DB.prepare(
    `SELECT id, status, account_label, account_id, avatar_url, plan, encrypted_payload, expires_at, last_error, updated_at
     FROM admin_connections
     WHERE scope = 'user' AND provider = 'github' AND owner_user_id = ?
     ORDER BY CASE WHEN account_id = 'default' THEN 0 ELSE 1 END ASC,
              CASE WHEN status = 'connected' THEN 0 ELSE 1 END ASC,
              updated_at DESC`
  )
    .bind(userId)
    .all<GithubConnectionDbRow>()
    .catch(() => ({ results: [] as GithubConnectionDbRow[] }));

  const legacyId = userGithubRowId(userId);
  const byLogin = new Map<string, GithubConnectionDbRow>();
  const ordered: GithubConnectionDbRow[] = [];

  for (const row of res.results ?? []) {
    const loginKey = (row.account_label ?? "").trim().toLowerCase();
    if (!loginKey) {
      ordered.push(row);
      continue;
    }
    const existing = byLogin.get(loginKey);
    if (!existing) {
      byLogin.set(loginKey, row);
      ordered.push(row);
    } else if (existing.id === legacyId && row.id !== legacyId) {
      // Prefer per-login row over legacy single-account row if both somehow exist
      const idx = ordered.indexOf(existing);
      if (idx >= 0) ordered[idx] = row;
      byLogin.set(loginKey, row);
    }
  }
  return ordered;
};

export const getAdminGithubConnectionStatus = async (
  env: Env,
  userId: string
): Promise<AdminGithubConnectionStatus> => {
  const empty: AdminGithubConnectionStatus = {
    connected: false,
    status: "disconnected",
    kind: null,
    login: null,
    avatarUrl: null,
    expiresAt: null,
    updatedAt: null,
    lastError: null,
    accounts: []
  };
  if (!env.ERRORS_DB) return empty;

  const rows = await listUserGithubConnectionRows(env, userId);
  if (rows.length === 0) return empty;

  const explicitDefaultIdx = rows.findIndex((r) => r.account_id === "default" && r.status === "connected");
  const fallbackDefaultIdx =
    explicitDefaultIdx >= 0
      ? explicitDefaultIdx
      : rows.findIndex((r) => r.status === "connected") >= 0
        ? rows.findIndex((r) => r.status === "connected")
        : 0;

  const accounts: AdminGithubAccountItem[] = rows.map((row, idx) => ({
    id: row.id,
    login: row.account_label ?? "github-user",
    avatarUrl: row.avatar_url,
    kind: row.plan === "pat" ? "pat" : "device_oauth",
    status: (row.status === "needs_reconnect" || row.status === "error" ? row.status : "connected") as AdminGithubAccountItem["status"],
    isDefault: idx === fallbackDefaultIdx,
    expiresAt: row.expires_at,
    updatedAt: row.updated_at,
    lastError: row.last_error
  }));

  const primary = accounts[fallbackDefaultIdx] ?? accounts[0]!;
  const anyConnected = accounts.some((a) => a.status === "connected");

  return {
    connected: anyConnected,
    status: primary.status,
    kind: primary.kind,
    login: primary.login,
    avatarUrl: primary.avatarUrl,
    expiresAt: primary.expiresAt,
    updatedAt: primary.updatedAt,
    lastError: primary.lastError,
    accounts
  };
};

const saveAdminGithubPayload = async (
  env: Env,
  userId: string,
  payload: AdminGithubSealedPayload,
  nowMs: number
): Promise<void> => {
  if (!env.ERRORS_DB) throw new Error("ERRORS_DB is not configured.");
  const login = payload.login.trim();
  const loginLower = login.toLowerCase();
  const rowId = userGithubAccountRowId(userId, loginLower);
  const aad = userGithubAccountAad(userId, loginLower);
  const sealed = await sealAdminSecret(env, aad, payload);

  const existingRows = await listUserGithubConnectionRows(env, userId);
  const legacyId = userGithubRowId(userId);
  const otherDefaultExists = existingRows.some(
    (r) =>
      r.id !== rowId &&
      !(r.id === legacyId && (r.account_label ?? "").trim().toLowerCase() === loginLower) &&
      r.status === "connected" &&
      r.account_id === "default"
  );
  const makeDefault = !otherDefaultExists;

  await env.ERRORS_DB.prepare(
    `INSERT INTO admin_connections
       (id, scope, owner_user_id, provider, status, account_label, account_id, avatar_url, plan, encrypted_payload, expires_at, last_refresh_at, last_error, created_at, updated_at)
     VALUES (?, 'user', ?, 'github', 'connected', ?, ?, ?, ?, ?, ?, ?, NULL, ?, ?)
     ON CONFLICT(id) DO UPDATE SET
       status = 'connected',
       account_label = excluded.account_label,
       account_id = CASE WHEN admin_connections.account_id = 'default' THEN 'default' ELSE excluded.account_id END,
       avatar_url = excluded.avatar_url,
       plan = excluded.plan,
       encrypted_payload = excluded.encrypted_payload,
       expires_at = excluded.expires_at,
       last_refresh_at = excluded.last_refresh_at,
       last_error = NULL,
       updated_at = excluded.updated_at`
  )
    .bind(
      rowId,
      userId,
      login,
      makeDefault ? "default" : null,
      payload.avatarUrl ?? null,
      payload.kind,
      sealed,
      payload.expiresAt ?? null,
      nowMs,
      nowMs,
      nowMs
    )
    .run();

  // Migrate away any legacy single-account row with the same login so we never show duplicates
  const legacySameLogin = existingRows.find(
    (r) => r.id === legacyId && (r.account_label ?? "").trim().toLowerCase() === loginLower
  );
  if (legacySameLogin) {
    await env.ERRORS_DB.prepare(`DELETE FROM admin_connections WHERE id = ?`).bind(legacyId).run().catch(() => undefined);
  }
};

export const setDefaultAdminGithubAccount = async (
  env: Env,
  userId: string,
  login: string,
  nowMs = Date.now()
): Promise<
  | { readonly ok: true; readonly connection: AdminGithubConnectionStatus }
  | { readonly ok: false; readonly error: string; readonly status: number }
> => {
  if (!env.ERRORS_DB) return { ok: false, error: "Database not configured.", status: 503 };
  const target = login.trim().toLowerCase();
  if (!target) return { ok: false, error: "GitHub login is required.", status: 400 };
  const rows = await listUserGithubConnectionRows(env, userId);
  const match = rows.find(
    (r) => (r.account_label ?? "").trim().toLowerCase() === target || r.id === userGithubAccountRowId(userId, target)
  );
  if (!match) {
    return { ok: false, error: `GitHub account @${login} is not connected.`, status: 404 };
  }
  await env.ERRORS_DB.batch([
    env.ERRORS_DB.prepare(
      `UPDATE admin_connections
       SET account_id = NULL
       WHERE scope = 'user' AND provider = 'github' AND owner_user_id = ?`
    ).bind(userId),
    env.ERRORS_DB.prepare(
      `UPDATE admin_connections
       SET account_id = 'default', updated_at = ?
       WHERE id = ? AND owner_user_id = ?`
    ).bind(nowMs, match.id, userId)
  ]);
  return { ok: true, connection: await getAdminGithubConnectionStatus(env, userId) };
};

export const disconnectAdminGithubAccount = async (
  env: Env,
  userId: string,
  login?: string,
  nowMs = Date.now()
): Promise<AdminGithubConnectionStatus> => {
  if (!env.ERRORS_DB) return getAdminGithubConnectionStatus(env, userId);
  const target = login?.trim().toLowerCase();
  if (target) {
    const accountRowId = userGithubAccountRowId(userId, target);
    await env.ERRORS_DB.prepare(
      `DELETE FROM admin_connections
       WHERE scope = 'user' AND provider = 'github' AND owner_user_id = ?
         AND (id = ? OR LOWER(COALESCE(account_label, '')) = ?)`
    )
      .bind(userId, accountRowId, target)
      .run();

    // Ensure one remaining connected account is promoted to default
    const remaining = await listUserGithubConnectionRows(env, userId);
    if (remaining.length > 0 && !remaining.some((r) => r.account_id === "default" && r.status === "connected")) {
      const promote = remaining.find((r) => r.status === "connected") ?? remaining[0]!;
      await env.ERRORS_DB.prepare(`UPDATE admin_connections SET account_id = 'default', updated_at = ? WHERE id = ?`)
        .bind(nowMs, promote.id)
        .run()
        .catch(() => undefined);
    }
  } else {
    // Disconnect all GitHub accounts for this admin (preserves backward compatibility with legacy DELETE)
    await env.ERRORS_DB.prepare(
      `DELETE FROM admin_connections
       WHERE scope = 'user' AND provider = 'github' AND owner_user_id = ?`
    )
      .bind(userId)
      .run();
  }
  return getAdminGithubConnectionStatus(env, userId);
};

const resolveGithubRowToken = async (
  env: Env,
  userId: string,
  row: GithubConnectionDbRow,
  nowMs: number
): Promise<
  | { readonly ok: true; readonly token: string; readonly login: string; readonly avatarUrl?: string; readonly isDefault: boolean }
  | { readonly ok: false; readonly error: string }
> => {
  if (!env.ERRORS_DB) return { ok: false, error: "Database not configured." };
  if (row.status !== "connected") {
    return { ok: false, error: `GitHub account @${row.account_label ?? "unknown"} needs reconnection in Settings.` };
  }
  const aad = aadForGithubRow(userId, row.id, row.account_label);
  let payload = await openAdminSecret<AdminGithubSealedPayload>(env, aad, row.encrypted_payload);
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
      const sealed = await sealAdminSecret(env, aad, payload);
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
          row.id,
          row.updated_at
        )
        .run();

      if ((updated.meta?.changes ?? 0) === 0) {
        // Row was either disconnected or updated concurrently while refreshing; never resurrect it.
        const latest = await env.ERRORS_DB.prepare(
          `SELECT status, encrypted_payload FROM admin_connections WHERE id = ?`
        )
          .bind(row.id)
          .first<{ status: string; encrypted_payload: string }>()
          .catch(() => null);
        if (!latest || latest.status !== "connected") {
          return { ok: false, error: "GitHub account was disconnected." };
        }
        const latestPayload = await openAdminSecret<AdminGithubSealedPayload>(env, aad, latest.encrypted_payload);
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
        .bind(refreshed.message, nextUpdatedAt, row.id, row.updated_at)
        .run();
      return { ok: false, error: "Your GitHub authorization expired. Reconnect in Settings." };
    }
  }

  return {
    ok: true,
    token: payload.accessToken,
    login: payload.login,
    ...(payload.avatarUrl ? { avatarUrl: payload.avatarUrl } : {}),
    isDefault: row.account_id === "default"
  };
};

/** Resolve a valid personal GitHub access token for an admin (auto-refreshing expiring App user tokens). */
export const resolveAdminGithubToken = async (
  env: Env,
  userId: string,
  nowMs = Date.now(),
  preferredLogin?: string
): Promise<
  | { readonly ok: true; readonly token: string; readonly login: string; readonly avatarUrl?: string }
  | { readonly ok: false; readonly error: string }
> => {
  if (!env.ERRORS_DB) return { ok: false, error: "Database not configured." };
  const rows = await listUserGithubConnectionRows(env, userId);
  if (rows.length === 0) {
    return { ok: false, error: "Connect your GitHub account in Settings to post as yourself." };
  }

  let selected: GithubConnectionDbRow | undefined;
  const preferred = preferredLogin?.trim().toLowerCase();
  if (preferred) {
    selected = rows.find(
      (r) =>
        (r.account_label ?? "").trim().toLowerCase() === preferred ||
        r.id === userGithubAccountRowId(userId, preferred)
    );
    if (!selected) {
      return { ok: false, error: `GitHub account @${preferredLogin} is not connected in Settings.` };
    }
  } else {
    selected = rows.find((r) => r.status === "connected") ?? rows[0];
  }

  if (!selected || selected.status !== "connected") {
    return { ok: false, error: "Connect your GitHub account in Settings to post as yourself." };
  }
  const resolved = await resolveGithubRowToken(env, userId, selected, nowMs);
  if (!resolved.ok) return resolved;
  return {
    ok: true,
    token: resolved.token,
    login: resolved.login,
    ...(resolved.avatarUrl ? { avatarUrl: resolved.avatarUrl } : {})
  };
};

export interface ResolvedAdminGithubToken {
  readonly token: string;
  readonly login: string;
  readonly avatarUrl?: string;
  readonly isDefault: boolean;
}

/** Resolve all connected GitHub tokens for an admin (default account first). */
export const resolveAllAdminGithubTokens = async (
  env: Env,
  userId: string,
  nowMs = Date.now()
): Promise<readonly ResolvedAdminGithubToken[]> => {
  if (!env.ERRORS_DB) return [];
  const rows = await listUserGithubConnectionRows(env, userId);
  const connectedRows = rows.filter((r) => r.status === "connected");
  if (connectedRows.length === 0) return [];
  const results = await Promise.all(connectedRows.map((row) => resolveGithubRowToken(env, userId, row, nowMs)));
  const out: ResolvedAdminGithubToken[] = [];
  for (const r of results) {
    if (r.ok) {
      out.push({
        token: r.token,
        login: r.login,
        ...(r.avatarUrl ? { avatarUrl: r.avatarUrl } : {}),
        isDefault: r.isDefault
      });
    }
  }
  return out;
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
  maxPages = 10,
  expectedCount?: number
): Promise<
  | { readonly ok: true; readonly files: readonly PrFileSummary[] }
  | { readonly ok: false; readonly error: string }
> => {
  const out: PrFileSummary[] = [];
  for (let page = 1; page <= maxPages; page++) {
    let resp: Response;
    try {
      resp = await fetch(
        `${GITHUB_API}/repos/${repo}/pulls/${prNumber}/files?per_page=100&page=${page}`,
        { headers: ghHeaders(token), signal: AbortSignal.timeout(GITHUB_READ_TIMEOUT_MS) }
      );
    } catch (err) {
      return {
        ok: false,
        error: `GitHub diff fetch failed on page ${page}: ${err instanceof Error ? err.message : String(err)}`
      };
    }
    if (!resp.ok) {
      return { ok: false, error: `GitHub diff fetch failed on page ${page} (HTTP ${resp.status})` };
    }
    let items: unknown;
    try {
      items = await resp.json();
    } catch {
      return { ok: false, error: `GitHub diff returned invalid JSON on page ${page}` };
    }
    if (!Array.isArray(items)) {
      return { ok: false, error: `GitHub diff returned non-array payload on page ${page}` };
    }
    if (items.length === 0) break;
    for (const raw of items) {
      if (typeof raw !== "object" || raw === null) {
        return { ok: false, error: `GitHub diff returned malformed file entry on page ${page}` };
      }
      const f = raw as Record<string, unknown>;
      if (typeof f.filename !== "string" || !f.filename) {
        return { ok: false, error: `GitHub diff returned file entry without filename on page ${page}` };
      }
      out.push({
        filename: f.filename,
        ...(typeof f.previous_filename === "string" ? { previousFilename: f.previous_filename } : {}),
        status: typeof f.status === "string" ? f.status : "modified",
        additions: typeof f.additions === "number" ? f.additions : 0,
        deletions: typeof f.deletions === "number" ? f.deletions : 0,
        ...(typeof f.patch === "string" ? { patch: f.patch } : {})
      });
    }
    const linkHeader = resp.headers.get("link") ?? "";
    const hasNextLink = /rel="next"/i.test(linkHeader);
    if (items.length < 100 && !hasNextLink) break;
    if (page === maxPages) {
      if (hasNextLink || typeof expectedCount !== "number" || out.length < expectedCount) {
        return {
          ok: false,
          error: `GitHub diff exceeded ${maxPages * 100}-file pagination budget (loaded ${out.length}${typeof expectedCount === "number" ? ` of ${expectedCount}` : ""})`
        };
      }
    }
  }
  if (typeof expectedCount === "number" && expectedCount >= 0 && out.length !== expectedCount) {
    return {
      ok: false,
      error: `Incomplete GitHub diff: expected ${expectedCount} changed file(s), received ${out.length}`
    };
  }
  return { ok: true, files: out };
};

export const listPullRequestFiles = async (
  token: string,
  repo: string,
  prNumber: number,
  maxPages = 10
): Promise<readonly PrFileSummary[]> => {
  const res = await listPullRequestFilesChecked(token, repo, prNumber, maxPages);
  return res.ok ? res.files : [];
};

export interface GitHubPrCommitRef {
  readonly sha: string;
  readonly subject: string;
}

const parseRawCommitFiles = (rawFiles: unknown): PrFileSummary[] => {
  if (!Array.isArray(rawFiles)) return [];
  const out: PrFileSummary[] = [];
  for (const raw of rawFiles) {
    if (typeof raw !== "object" || raw === null) continue;
    const f = raw as Record<string, unknown>;
    if (typeof f.filename !== "string") continue;
    out.push({
      filename: f.filename,
      ...(typeof f.previous_filename === "string" ? { previousFilename: f.previous_filename } : {}),
      status: typeof f.status === "string" ? f.status : "modified",
      additions: typeof f.additions === "number" ? f.additions : 0,
      deletions: typeof f.deletions === "number" ? f.deletions : 0,
      ...(typeof f.patch === "string" ? { patch: f.patch } : {})
    });
  }
  return out;
};

const parseRawCommitRefs = (rawCommits: unknown): GitHubPrCommitRef[] => {
  if (!Array.isArray(rawCommits)) return [];
  const out: GitHubPrCommitRef[] = [];
  for (const raw of rawCommits) {
    if (typeof raw !== "object" || raw === null) continue;
    const c = raw as Record<string, unknown>;
    const sha = typeof c.sha === "string" ? c.sha.trim() : "";
    if (!sha) continue;
    const commitObj =
      typeof c.commit === "object" && c.commit !== null ? (c.commit as Record<string, unknown>) : undefined;
    const msg = typeof commitObj?.message === "string" ? commitObj.message : "";
    const subject = msg.split(/\r?\n/)[0]?.trim().slice(0, 140) ?? "";
    out.push({ sha, subject });
  }
  return out;
};

export const listPullRequestCommits = async (
  token: string,
  repo: string,
  prNumber: number,
  maxCommits = 30
): Promise<
  | { readonly ok: true; readonly commits: readonly GitHubPrCommitRef[] }
  | { readonly ok: false; readonly error: string }
> => {
  const perPage = Math.min(100, Math.max(1, maxCommits + 1));
  const resp = await fetch(
    `${GITHUB_API}/repos/${repo}/pulls/${prNumber}/commits?per_page=${perPage}`,
    { headers: ghHeaders(token), signal: AbortSignal.timeout(GITHUB_READ_TIMEOUT_MS) }
  ).catch(() => null);
  if (!resp?.ok) {
    return { ok: false, error: `GitHub PR commits fetch failed (HTTP ${resp?.status ?? "network"})` };
  }
  const items = (await resp.json().catch(() => null)) as unknown;
  if (!Array.isArray(items)) return { ok: false, error: "Unexpected GitHub commits payload" };
  if (items.length > maxCommits) {
    return { ok: false, error: `PR has more than ${maxCommits} commits` };
  }
  return { ok: true, commits: parseRawCommitRefs(items) };
};

export const fetchCommitFiles = async (
  token: string,
  repo: string,
  sha: string
): Promise<
  | {
      readonly ok: true;
      readonly files: readonly PrFileSummary[];
      readonly subject: string;
      readonly parentShas: readonly string[];
    }
  | { readonly ok: false; readonly error: string }
> => {
  const resp = await fetch(
    `${GITHUB_API}/repos/${repo}/commits/${encodeURIComponent(sha)}`,
    { headers: ghHeaders(token), signal: AbortSignal.timeout(GITHUB_READ_TIMEOUT_MS) }
  ).catch(() => null);
  if (!resp?.ok) {
    return { ok: false, error: `GitHub commit ${sha.slice(0, 8)} fetch failed (HTTP ${resp?.status ?? "network"})` };
  }
  const body = (await resp.json().catch(() => null)) as Record<string, unknown> | null;
  if (!body || !Array.isArray(body.files)) {
    return { ok: false, error: `Commit ${sha.slice(0, 8)} returned no files list` };
  }
  // GitHub caps commit files at 300 per single-commit response; fail closed if hit.
  if (body.files.length >= 300) {
    return { ok: false, error: `Commit ${sha.slice(0, 8)} exceeded 300-file truncation limit` };
  }
  const commitObj =
    typeof body.commit === "object" && body.commit !== null ? (body.commit as Record<string, unknown>) : undefined;
  const msg = typeof commitObj?.message === "string" ? commitObj.message : "";
  const subject = msg.split(/\r?\n/)[0]?.trim().slice(0, 140) ?? "";
  const parentShas = Array.isArray(body.parents)
    ? body.parents
        .map((p) => (typeof p === "object" && p !== null && typeof (p as Record<string, unknown>).sha === "string" ? (p as Record<string, unknown>).sha as string : ""))
        .filter(Boolean)
    : [];
  return { ok: true, files: parseRawCommitFiles(body.files), subject, parentShas };
};

interface GitTreeEntry {
  readonly path: string;
  readonly mode: string;
  readonly type: string;
  readonly sha: string;
}

const fetchGitTreeEntries = async (
  token: string,
  repo: string,
  treeOrCommitRef: string,
  recursive: boolean
): Promise<
  | { readonly ok: true; readonly entries: readonly GitTreeEntry[]; readonly truncated: boolean }
  | { readonly ok: false; readonly error: string }
> => {
  const resp = await fetch(
    `${GITHUB_API}/repos/${repo}/git/trees/${encodeURIComponent(treeOrCommitRef)}${recursive ? "?recursive=1" : ""}`,
    { headers: ghHeaders(token), signal: AbortSignal.timeout(GITHUB_READ_TIMEOUT_MS) }
  ).catch(() => null);
  if (!resp?.ok) {
    return {
      ok: false,
      error: `GitHub git tree ${treeOrCommitRef.slice(0, 8)} fetch failed (HTTP ${resp?.status ?? "network"})`
    };
  }
  const body = (await resp.json().catch(() => null)) as Record<string, unknown> | null;
  if (!body || !Array.isArray(body.tree)) {
    return { ok: false, error: `GitHub git tree ${treeOrCommitRef.slice(0, 8)} returned invalid payload` };
  }
  const entries: GitTreeEntry[] = [];
  for (const raw of body.tree) {
    if (typeof raw !== "object" || raw === null) continue;
    const e = raw as Record<string, unknown>;
    if (typeof e.path === "string" && typeof e.mode === "string") {
      entries.push({
        path: e.path,
        mode: e.mode,
        type: typeof e.type === "string" ? e.type : "blob",
        sha: typeof e.sha === "string" ? e.sha : ""
      });
    }
  }
  return { ok: true, entries, truncated: body.truncated === true };
};

/**
 * Resolve exact Git tree file modes (e.g. `100644`, `100755`, `120000`) for a set
 * of paths at a specific commit/tree SHA. Uses recursive tree fetch first, falling back
 * to non-recursive directory tree traversal when a huge repo marks `truncated: true`.
 * Fails closed (`ok: false`) if tree metadata cannot be verified.
 */
export const resolveGitTreeFileModes = async (
  token: string,
  repo: string,
  refSha: string,
  paths: readonly string[]
): Promise<
  | { readonly ok: true; readonly modes: ReadonlyMap<string, string | null> }
  | { readonly ok: false; readonly error: string }
> => {
  const uniquePaths = Array.from(new Set(paths.map((p) => p.replace(/^\/+/, "")).filter(Boolean)));
  if (uniquePaths.length === 0) return { ok: true, modes: new Map() };
  if (!refSha) return { ok: false, error: "Missing ref SHA for git tree mode resolution" };

  const recursiveRes = await fetchGitTreeEntries(token, repo, refSha, true);
  if (!recursiveRes.ok) return recursiveRes;

  const modes = new Map<string, string | null>();
  if (!recursiveRes.truncated) {
    const byPath = new Map<string, string>();
    for (const e of recursiveRes.entries) {
      byPath.set(e.path, e.mode);
    }
    for (const p of uniquePaths) {
      modes.set(p, byPath.get(p) ?? null);
    }
    return { ok: true, modes };
  }

  // Fallback for truncated huge-repo trees: walk only the directories along each requested path.
  const dirCache = new Map<string, readonly GitTreeEntry[]>();
  const loadDir = async (treeSha: string): Promise<readonly GitTreeEntry[] | null> => {
    const cached = dirCache.get(treeSha);
    if (cached) return cached;
    const res = await fetchGitTreeEntries(token, repo, treeSha, false);
    if (!res.ok) return null;
    dirCache.set(treeSha, res.entries);
    return res.entries;
  };

  const rootRes = await fetchGitTreeEntries(token, repo, refSha, false);
  if (!rootRes.ok) return rootRes;
  dirCache.set(refSha, rootRes.entries);

  for (const fullPath of uniquePaths) {
    const segments = fullPath.split("/").filter(Boolean);
    let currentEntries: readonly GitTreeEntry[] | null = rootRes.entries;
    let resolvedMode: string | null = null;
    for (let i = 0; i < segments.length; i++) {
      if (!currentEntries) {
        return { ok: false, error: `Failed to traverse git tree at ${refSha.slice(0, 8)} for ${fullPath}` };
      }
      const seg = segments[i]!;
      const hit = currentEntries.find((e) => e.path === seg);
      if (!hit) {
        resolvedMode = null;
        break;
      }
      if (i === segments.length - 1) {
        resolvedMode = hit.mode;
        break;
      }
      if (hit.type !== "tree" || !hit.sha) {
        resolvedMode = null;
        break;
      }
      currentEntries = await loadDir(hit.sha);
    }
    modes.set(fullPath, resolvedMode);
  }

  return { ok: true, modes };
};

export const compareRepoCommits = async (
  token: string,
  repo: string,
  baseSha: string,
  headSha: string,
  maxCommits = 30
): Promise<
  | { readonly ok: true; readonly commits: readonly GitHubPrCommitRef[]; readonly files: readonly PrFileSummary[] }
  | { readonly ok: false; readonly error: string }
> => {
  const resp = await fetch(
    `${GITHUB_API}/repos/${repo}/compare/${encodeURIComponent(baseSha)}...${encodeURIComponent(headSha)}`,
    { headers: ghHeaders(token), signal: AbortSignal.timeout(GITHUB_READ_TIMEOUT_MS) }
  ).catch(() => null);
  if (!resp?.ok) {
    return { ok: false, error: `GitHub compare failed (HTTP ${resp?.status ?? "network"})` };
  }
  const body = (await resp.json().catch(() => null)) as Record<string, unknown> | null;
  if (!body) return { ok: false, error: "Invalid GitHub compare response" };
  const totalCommits = typeof body.total_commits === "number" ? body.total_commits : 0;
  if (totalCommits <= 0 || totalCommits > maxCommits) {
    return { ok: false, error: `Compare commit count (${totalCommits}) outside supported range (1..${maxCommits})` };
  }
  const files = parseRawCommitFiles(body.files);
  if (files.length >= 300) {
    return { ok: false, error: "Compare file list exceeded 300-file truncation limit" };
  }
  return { ok: true, commits: parseRawCommitRefs(body.commits), files };
};

/**
 * Fetch the immutable PR merge-base diff files directly for `(baseSha, headSha)` via
 * GitHub's 3-dot compare endpoint so changed files & patches are cryptographically bound
 * to the exact commit SHA pair rather than the mutable PR-number files endpoint.
 */
export const comparePullRequestFilesChecked = async (
  token: string,
  repo: string,
  baseSha: string,
  headSha: string,
  expectedCount?: number
): Promise<
  | { readonly ok: true; readonly files: readonly PrFileSummary[] }
  | { readonly ok: false; readonly truncated: boolean; readonly error: string }
> => {
  if (!baseSha || !headSha) {
    return { ok: false, truncated: false, error: "Missing base or head SHA for commit-pinned diff lookup." };
  }
  const resp = await fetch(
    `${GITHUB_API}/repos/${repo}/compare/${encodeURIComponent(baseSha)}...${encodeURIComponent(headSha)}`,
    { headers: ghHeaders(token), signal: AbortSignal.timeout(GITHUB_READ_TIMEOUT_MS) }
  ).catch(() => null);
  if (!resp?.ok) {
    return {
      ok: false,
      truncated: false,
      error: `GitHub commit-pinned diff fetch failed (HTTP ${resp?.status ?? "network"})`
    };
  }
  const body = (await resp.json().catch(() => null)) as Record<string, unknown> | null;
  if (!body || !Array.isArray(body.files)) {
    return { ok: false, truncated: false, error: "GitHub compare response did not include a files array." };
  }
  const files = parseRawCommitFiles(body.files);
  if (files.length >= 300 || (typeof expectedCount === "number" && expectedCount >= 300)) {
    return {
      ok: false,
      truncated: true,
      error: "GitHub compare file list hit the 300-file truncation cap."
    };
  }
  if (typeof expectedCount === "number" && expectedCount >= 0 && files.length !== expectedCount) {
    return {
      ok: false,
      truncated: false,
      error: `Incomplete commit-pinned diff: expected ${expectedCount} changed file(s), received ${files.length}`
    };
  }
  return { ok: true, files };
};

const GITHUB_API_ORIGIN = new URL(GITHUB_API).origin;
const PINNED_REF_RE = /^[A-Za-z0-9._-]{4,128}$/;

/**
 * Validate a repo-relative path for GitHub Contents API lookups.
 * Rejects dot segments (`.` / `..`), empty interior segments, backslashes, query/fragment
 * delimiters, null bytes, and percent-encoded traversal sequences so URL normalization can
 * never escape `/repos/{owner}/{repo}/contents`.
 */
export const sanitizeRepoRelativePath = (
  rawPath: string,
  options?: { readonly allowEmpty?: boolean }
): string | null => {
  const allowEmpty = options?.allowEmpty ?? false;
  if (typeof rawPath !== "string") return null;
  if (/[\0\\?#\r\n]/.test(rawPath)) return null;
  const trimmed = rawPath.trim().replace(/^\/+|\/+$/g, "");
  if (!trimmed) {
    return allowEmpty ? "" : null;
  }
  const segments = trimmed.split("/");
  const cleanSegments: string[] = [];
  for (const seg of segments) {
    if (!seg || seg === "." || seg === "..") return null;
    if (/%2e|%2f|%5c|%00/i.test(seg)) return null;
    try {
      const decoded = decodeURIComponent(seg);
      if (decoded === "." || decoded === ".." || /[/\\\0]/.test(decoded)) {
        return null;
      }
    } catch {
      // Non-UTF8 / literal percent sign without encoded dot/slash; encodeURIComponent will safely escape `%`.
    }
    cleanSegments.push(seg);
  }
  return cleanSegments.join("/");
};

const buildGitHubContentsUrl = (
  repo: string,
  rawPath: string,
  ref: string,
  allowEmpty: boolean
): URL | null => {
  if (!isValidRepoName(repo)) return null;
  const cleanRef = typeof ref === "string" ? ref.trim() : "";
  if (!cleanRef || !PINNED_REF_RE.test(cleanRef) || cleanRef.includes("..")) return null;
  const cleanPath = sanitizeRepoRelativePath(rawPath, { allowEmpty });
  if (cleanPath === null) return null;

  const expectedPrefix = `/repos/${repo}/contents`;
  const encodedSuffix = cleanPath ? `/${cleanPath.split("/").map(encodeURIComponent).join("/")}` : "";
  let url: URL;
  try {
    url = new URL(`${GITHUB_API}${expectedPrefix}${encodedSuffix}`);
    url.searchParams.set("ref", cleanRef);
  } catch {
    return null;
  }
  if (url.origin !== GITHUB_API_ORIGIN) return null;
  if (allowEmpty && cleanPath === "") {
    if (url.pathname !== expectedPrefix) return null;
  } else if (!url.pathname.startsWith(`${expectedPrefix}/`) || url.pathname === `${expectedPrefix}/`) {
    return null;
  }
  return url;
};

export const fetchRepoFileContent = async (
  token: string,
  repo: string,
  path: string,
  ref: string
): Promise<string | undefined> => {
  const targetUrl = buildGitHubContentsUrl(repo, path, ref, false);
  if (!targetUrl) return undefined;
  const resp = await fetch(targetUrl.toString(), {
    headers: ghHeaders(token, { accept: "application/vnd.github.raw+json" }),
    signal: AbortSignal.timeout(GITHUB_READ_TIMEOUT_MS)
  }).catch(() => null);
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
  const targetUrl = buildGitHubContentsUrl(repo, path, ref, true);
  if (!targetUrl) return undefined;
  const resp = await fetch(targetUrl.toString(), {
    headers: ghHeaders(token),
    signal: AbortSignal.timeout(GITHUB_READ_TIMEOUT_MS)
  }).catch(() => null);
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

export interface GitHubPrCommentsSnapshot {
  readonly comments: readonly GitHubPrCommentItem[];
  readonly completeKinds: {
    readonly issue: boolean;
    readonly inline: boolean;
    readonly review: boolean;
  };
}

const fetchPaginatedGitHubArray = async (
  token: string,
  baseUrl: string,
  maxPages = 5
): Promise<{ readonly items: readonly Record<string, unknown>[]; readonly complete: boolean }> => {
  const collected: Record<string, unknown>[] = [];
  for (let page = 1; page <= maxPages; page++) {
    const sep = baseUrl.includes("?") ? "&" : "?";
    const resp = await fetch(`${baseUrl}${sep}per_page=100&page=${page}`, {
      headers: ghHeaders(token),
      signal: AbortSignal.timeout(GITHUB_READ_TIMEOUT_MS)
    }).catch(() => null);
    if (!resp?.ok) {
      return { items: collected, complete: false };
    }
    const raw = (await resp.json().catch(() => null)) as unknown;
    if (!Array.isArray(raw)) {
      return { items: collected, complete: false };
    }
    for (const entry of raw) {
      if (typeof entry === "object" && entry !== null) {
        collected.push(entry as Record<string, unknown>);
      }
    }
    const linkHeader = resp.headers.get("link") ?? "";
    const hasNext = /<[^>]+>\s*;\s*rel="next"/i.test(linkHeader);
    if (!hasNext && raw.length < 100) {
      return { items: collected, complete: true };
    }
  }
  return { items: collected, complete: false };
};

export const listPullRequestCommentsChecked = async (
  token: string,
  repo: string,
  prNumber: number
): Promise<GitHubPrCommentsSnapshot> => {
  const [issueSnap, inlineSnap, reviewSnap] = await Promise.all([
    fetchPaginatedGitHubArray(token, `${GITHUB_API}/repos/${repo}/issues/${prNumber}/comments`),
    fetchPaginatedGitHubArray(token, `${GITHUB_API}/repos/${repo}/pulls/${prNumber}/comments`),
    fetchPaginatedGitHubArray(token, `${GITHUB_API}/repos/${repo}/pulls/${prNumber}/reviews`)
  ]);

  const out: GitHubPrCommentItem[] = [];

  for (const c of issueSnap.items) {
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

  for (const c of inlineSnap.items) {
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

  for (const r of reviewSnap.items) {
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

  out.sort((a, b) => a.createdAt - b.createdAt);
  return {
    comments: out,
    completeKinds: {
      issue: issueSnap.complete,
      inline: inlineSnap.complete,
      review: reviewSnap.complete
    }
  };
};

export const listPullRequestComments = async (
  token: string,
  repo: string,
  prNumber: number
): Promise<readonly GitHubPrCommentItem[]> => {
  const snap = await listPullRequestCommentsChecked(token, repo, prNumber);
  return snap.comments;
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

export const resolveGitHubBotIdentity = async (
  token: string,
  botLogin = "zeronsh[bot]"
): Promise<
  | { readonly ok: true; readonly id: number; readonly login: string }
  | { readonly ok: false; readonly error: string }
> => {
  const login = botLogin.trim();
  if (!login) return { ok: false, error: "Bot login is required." };
  let resp: Response;
  try {
    resp = await fetch(`${GITHUB_API}/users/${encodeURIComponent(login)}`, {
      headers: ghHeaders(token),
      signal: AbortSignal.timeout(GITHUB_READ_TIMEOUT_MS)
    });
  } catch (err) {
    return {
      ok: false,
      error: `GitHub bot identity lookup failed: ${err instanceof Error ? err.message : String(err)}`
    };
  }
  if (!resp.ok) {
    return { ok: false, error: `GitHub bot identity lookup failed (HTTP ${resp.status})` };
  }
  const body = (await resp.json().catch(() => null)) as Record<string, unknown> | null;
  if (
    !body ||
    typeof body.id !== "number" ||
    !Number.isInteger(body.id) ||
    body.id <= 0 ||
    typeof body.login !== "string" ||
    body.login.toLowerCase() !== login.toLowerCase() ||
    String(body.type ?? "") !== "Bot"
  ) {
    return { ok: false, error: `GitHub bot identity '${login}' could not be verified.` };
  }
  return { ok: true, id: body.id, login: body.login };
};

export interface FindGitHubPullReviewOptions {
  readonly maxPages?: number;
  readonly expectedCommitId?: string;
  readonly expectedAuthorId?: number;
  readonly expectedAuthorLogin?: string;
  readonly requireBotAuthor?: boolean;
}

export const findGitHubPullReviewByMarker = async (
  token: string,
  repo: string,
  prNumber: number,
  marker: string,
  maxPagesOrOptions: number | FindGitHubPullReviewOptions = 10
): Promise<
  | {
      readonly ok: true;
      readonly found:
        | {
            readonly id: number;
            readonly htmlUrl: string | null;
            readonly login: string;
            readonly authorId: number;
            readonly avatarUrl: string | null;
            readonly state: string;
            readonly commitId: string | null;
            readonly submittedAt: number;
          }
        | null;
      /**
       * True when our local page scan cap was hit before exhausting GitHub's review history
       * (either `rel="next"` was still present or the final scanned page returned a full 100 items),
       * so absence of the marker is NOT proven.
       */
      readonly incomplete: boolean;
    }
  | { readonly ok: false; readonly error: string }
> => {
  const opts: FindGitHubPullReviewOptions =
    typeof maxPagesOrOptions === "number" ? { maxPages: maxPagesOrOptions } : maxPagesOrOptions;
  const pageCap = Math.max(1, opts.maxPages ?? 10);
  for (let page = 1; page <= pageCap; page++) {
    let resp: Response;
    try {
      resp = await fetch(
        `${GITHUB_API}/repos/${repo}/pulls/${prNumber}/reviews?per_page=100&page=${page}`,
        { headers: ghHeaders(token), signal: AbortSignal.timeout(GITHUB_READ_TIMEOUT_MS) }
      );
    } catch (err) {
      return {
        ok: false,
        error: `GitHub reviews lookup failed: ${err instanceof Error ? err.message : String(err)}`
      };
    }
    if (!resp.ok) {
      return { ok: false, error: `GitHub reviews lookup failed (HTTP ${resp.status})` };
    }
    const items = (await resp.json().catch(() => null)) as unknown;
    if (!Array.isArray(items)) {
      return { ok: false, error: "GitHub reviews lookup returned invalid payload" };
    }
    for (const raw of items) {
      if (typeof raw !== "object" || raw === null) continue;
      const r = raw as Record<string, unknown>;
      const body = typeof r.body === "string" ? r.body : "";
      if (!body.includes(marker) || typeof r.id !== "number") continue;

      const state = typeof r.state === "string" ? r.state.toUpperCase() : "";
      // Never treat an unsubmitted PENDING draft review as a posted review.
      if (!state || state === "PENDING") continue;

      const user = typeof r.user === "object" && r.user !== null ? (r.user as Record<string, unknown>) : null;
      const authorLogin = typeof user?.login === "string" ? user.login.trim() : "";
      const authorId = typeof user?.id === "number" && Number.isInteger(user.id) && user.id > 0 ? user.id : null;
      const authorType = typeof user?.type === "string" ? user.type : "";
      // Never infer bot identity when GitHub omits the review author.
      if (!authorLogin || authorId === null) continue;

      if (opts.requireBotAuthor && authorType !== "Bot") continue;
      if (typeof opts.expectedAuthorId === "number" && authorId !== opts.expectedAuthorId) continue;
      if (opts.expectedAuthorLogin && authorLogin.toLowerCase() !== opts.expectedAuthorLogin.toLowerCase()) continue;

      const commitId = typeof r.commit_id === "string" && r.commit_id.trim() ? r.commit_id.trim() : null;
      if (opts.expectedCommitId && commitId !== opts.expectedCommitId) continue;

      const submittedMs =
        typeof r.submitted_at === "string" && Number.isFinite(Date.parse(r.submitted_at))
          ? Date.parse(r.submitted_at)
          : Date.now();
      return {
        ok: true,
        found: {
          id: r.id,
          htmlUrl: typeof r.html_url === "string" ? r.html_url : null,
          login: authorLogin,
          authorId,
          avatarUrl: typeof user?.avatar_url === "string" ? user.avatar_url : null,
          state,
          commitId,
          submittedAt: submittedMs
        },
        incomplete: false
      };
    }
    const linkHeader = resp.headers.get("link") ?? "";
    const hasNextPage = /<[^>]+>\s*;\s*rel="next"/i.test(linkHeader);
    if (!hasNextPage && items.length < 100) {
      return { ok: true, found: null, incomplete: false };
    }
    if (page === pageCap) {
      return { ok: true, found: null, incomplete: true };
    }
  }
  return { ok: true, found: null, incomplete: true };
};

export type GitHubReviewDispatchAttempt = "initial" | "fallback_without_inline" | "fallback_comment";

export const submitGitHubPullReview = async (
  token: string,
  repo: string,
  prNumber: number,
  options: {
    readonly commitId?: string;
    readonly body: string;
    readonly event: "APPROVE" | "REQUEST_CHANGES" | "COMMENT";
    readonly comments?: readonly { readonly path: string; readonly line: number; readonly side?: "LEFT" | "RIGHT"; readonly body: string }[];
    /** Invoked immediately before every POST attempt (initial and 422 fallbacks); throwing aborts dispatch. */
    readonly beforeDispatch?: (attempt: GitHubReviewDispatchAttempt) => void | Promise<void>;
    /** When true, 422 fallbacks keep `commit_id` pinned and never submit an unpinned review body. */
    readonly requireCommitPin?: boolean;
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

  const postReview = async (payload: Record<string, unknown>, attempt: GitHubReviewDispatchAttempt) => {
    await options.beforeDispatch?.(attempt);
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

  let { resp, data } = await postReview(buildPayload(true, true, effectiveEvent), "initial");

  // Fallback 1: if GitHub rejects an off-diff inline anchor with 422,
  // retry submitting the review body without inline comments.
  if (resp.status === 422 && options.comments && options.comments.length > 0) {
    fallbackWithoutInline = true;
    ({ resp, data } = await postReview(buildPayload(false, true, effectiveEvent), "fallback_without_inline"));
  }

  // Fallback 2: if GitHub still returns 422:
  // - When `requireCommitPin` is set (automated reviews), only downgrade REQUEST_CHANGES/APPROVE
  //   to COMMENT while KEEPING `commit_id` pinned (so a stale commit never posts an unpinned review).
  // - Otherwise, retry as COMMENT without commit_id so manual reviews still land.
  if (options.requireCommitPin) {
    if (resp.status === 422 && effectiveEvent !== "COMMENT") {
      if (options.comments && options.comments.length > 0) fallbackWithoutInline = true;
      effectiveEvent = "COMMENT";
      ({ resp, data } = await postReview(buildPayload(false, true, effectiveEvent), "fallback_comment"));
    }
  } else if (resp.status === 422 && (Boolean(options.commitId) || effectiveEvent !== "COMMENT")) {
    if (options.comments && options.comments.length > 0) fallbackWithoutInline = true;
    effectiveEvent = "COMMENT";
    ({ resp, data } = await postReview(buildPayload(false, false, effectiveEvent), "fallback_comment"));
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
      const login = t.login ?? auth.actor.email.split("@")[0] ?? "github-user";
      await saveAdminGithubPayload(
        env,
        auth.actor.userId,
        {
          kind: "device_oauth",
          accessToken: t.accessToken,
          ...(t.refreshToken ? { refreshToken: t.refreshToken } : {}),
          ...(t.expiresAt !== undefined ? { expiresAt: t.expiresAt } : {}),
          ...(t.refreshTokenExpiresAt !== undefined ? { refreshTokenExpiresAt: t.refreshTokenExpiresAt } : {}),
          login,
          ...(t.avatarUrl ? { avatarUrl: t.avatarUrl } : {}),
          updatedAt: nowMs
        },
        nowMs
      );
      return json({
        state: "connected",
        addedLogin: login,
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
    return json({ ok: true, addedLogin: login, connection: await getAdminGithubConnectionStatus(env, auth.actor.userId) });
  }

  // POST /api/connections/github/default — Set default connected GitHub account
  if (sub === "/default" && request.method === "POST") {
    const body = (await request.json().catch(() => null)) as { readonly login?: string } | null;
    const login = body?.login?.trim() ?? "";
    if (!login) {
      return json({ error: "bad_request", message: "login is required." }, 400);
    }
    const res = await setDefaultAdminGithubAccount(env, auth.actor.userId, login, nowMs);
    if (!res.ok) return json({ error: "not_found", message: res.error }, res.status);
    return json({ ok: true, connection: res.connection });
  }

  // DELETE /api/connections/github[/:login] (or ?login=...)
  if (request.method === "DELETE") {
    let loginParam: string | undefined;
    if (sub === "" || sub === "/") {
      loginParam = url.searchParams.get("login")?.trim() || undefined;
    } else if (sub.startsWith("/") && !sub.slice(1).includes("/")) {
      loginParam = decodeURIComponent(sub.slice(1)).trim() || undefined;
    } else {
      return undefined;
    }
    const connection = await disconnectAdminGithubAccount(env, auth.actor.userId, loginParam, nowMs);
    return json({ ok: true, connection });
  }

  return undefined;
};

/** Helper to resolve either a specific/default admin personal GitHub token or Zeron Bot token for posting. */
export const resolveCommentPostingToken = async (
  env: Env,
  actor: AdminActor,
  repo: string,
  postAs: "user" | "bot" | "auto",
  nowMs = Date.now(),
  githubLogin?: string
): Promise<
  | { readonly ok: true; readonly token: string; readonly identity: "user" | "bot"; readonly label: string }
  | { readonly ok: false; readonly error: string }
> => {
  const preferredLogin = githubLogin?.trim() || undefined;
  if (postAs === "user" || postAs === "auto" || preferredLogin) {
    const user = await resolveAdminGithubToken(env, actor.userId, nowMs, preferredLogin);
    if (user.ok) {
      return { ok: true, token: user.token, identity: "user", label: `@${user.login}` };
    }
    if (postAs === "user" || preferredLogin) {
      return { ok: false, error: user.error };
    }
  }
  const bot = await getBotTokenForRepo(env, { repo, permissions: "write" });
  if (!bot.ok) return { ok: false, error: bot.error };
  return { ok: true, token: bot.token, identity: "bot", label: bot.identityLabel ?? "zeronsh[bot]" };
};
