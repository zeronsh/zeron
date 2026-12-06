import { fromBase64, toBase64Url, utf8 } from "../encoding";
import { GITHUB_API, nextPage, toInstallation, type FoundInstallation } from "./github-repos";
import { isObject, nonEmptyString, upstream, type FetchFn } from "./types";

const APP_JWT_TTL_SECS = 9 * 60;
const APP_JWT_BACKDATE_SECS = 60;
const MAX_INSTALLATION_PAGES = 10;
const REPO_RE = /^[A-Za-z0-9](?:[A-Za-z0-9-]{0,38})\/[A-Za-z0-9._-]{1,100}$/;

const RSA_ALGORITHM_IDENTIFIER = [0x30, 0x0d, 0x06, 0x09, 0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x01, 0x05, 0x00];

export const isRepoFullName = (value: unknown): value is string => typeof value === "string" && REPO_RE.test(value);

export const installUrl = (slug: string, targetId?: number): string => {
  const base = `https://github.com/apps/${encodeURIComponent(slug)}/installations/new`;
  return targetId === undefined ? base : `${base}/permissions?suggested_target_id=${targetId}`;
};

export const manageInstallationUrl = (id: number, target?: string, targetType?: string): string | undefined => {
  if (targetType === "Organization" && target) {
    return `https://github.com/organizations/${encodeURIComponent(target)}/settings/installations/${id}`;
  }
  return targetType === "User" ? `https://github.com/settings/installations/${id}` : undefined;
};

const derLength = (length: number): number[] => {
  if (length < 0x80) return [length];
  const bytes: number[] = [];
  for (let rest = length; rest > 0; rest >>>= 8) bytes.unshift(rest & 0xff);
  return [0x80 | bytes.length, ...bytes];
};

const der = (tag: number, body: ArrayLike<number>): number[] => [tag, ...derLength(body.length), ...Array.from(body)];

export const pkcs8Der = (pem: string): Uint8Array<ArrayBuffer> => {
  const body = fromBase64(
    pem
      .replace(/\\n/g, "\n")
      .replace(/-----(BEGIN|END) [A-Z ]+-----/g, "")
      .replace(/\s+/g, "")
  );
  if (pem.includes("BEGIN PRIVATE KEY")) return body;
  if (!pem.includes("BEGIN RSA PRIVATE KEY")) throw new Error("GitHub App key must be a PEM RSA private key");
  const info = der(0x30, [0x02, 0x01, 0x00, ...RSA_ALGORITHM_IDENTIFIER, ...der(0x04, body)]);
  return Uint8Array.from(info);
};

const keys = new Map<string, Promise<CryptoKey>>();

const signingKey = (pem: string): Promise<CryptoKey> => {
  let key = keys.get(pem);
  if (!key) {
    key = crypto.subtle.importKey("pkcs8", pkcs8Der(pem), { name: "RSASSA-PKCS1-v1_5", hash: "SHA-256" }, false, [
      "sign"
    ]);
    key.catch(() => keys.delete(pem));
    keys.clear();
    keys.set(pem, key);
  }
  return key;
};

export const appJwt = async (clientId: string, pem: string, nowMs: number): Promise<string> => {
  const now = Math.floor(nowMs / 1000);
  const header = toBase64Url(utf8(JSON.stringify({ alg: "RS256", typ: "JWT" })));
  const claims = toBase64Url(
    utf8(JSON.stringify({ iat: now - APP_JWT_BACKDATE_SECS, exp: now + APP_JWT_TTL_SECS, iss: clientId }))
  );
  const signature = await crypto.subtle.sign("RSASSA-PKCS1-v1_5", await signingKey(pem), utf8(`${header}.${claims}`));
  return `${header}.${claims}.${toBase64Url(new Uint8Array(signature))}`;
};

const headers = (bearer: string) => ({
  accept: "application/vnd.github+json",
  authorization: `Bearer ${bearer}`,
  "user-agent": "zeron-vault",
  "x-github-api-version": "2022-11-28"
});

export type InstallationLookup =
  | ({ readonly kind: "found" } & FoundInstallation)
  | { readonly kind: "none" }
  | { readonly kind: "unauthorized" }
  | { readonly kind: "failed"; readonly reason: string };

export const findInstallation = async (
  userToken: string,
  owner: string,
  fetchFn: FetchFn
): Promise<InstallationLookup> => {
  const wanted = owner.toLowerCase();
  let url: string | undefined = `${GITHUB_API}/user/installations?per_page=100`;
  for (let page = 0; url && page < MAX_INSTALLATION_PAGES; page++) {
    const response = await upstream(fetchFn, url, { headers: headers(userToken) });
    if (!response) return { kind: "failed", reason: "timeout or network error" };
    if (response.status === 401) return { kind: "unauthorized" };
    if (!response.ok) return { kind: "failed", reason: `GitHub HTTP ${response.status}` };
    const body: unknown = await response.json().catch(() => undefined);
    if (!isObject(body) || !Array.isArray(body.installations)) {
      return { kind: "failed", reason: "unexpected GitHub response" };
    }
    for (const item of body.installations) {
      const found = toInstallation(item);
      if (found?.target?.toLowerCase() === wanted && !found.suspended) {
        return {
          kind: "found",
          id: found.id,
          target: found.target,
          ...(found.targetType ? { targetType: found.targetType } : {})
        };
      }
    }
    url = nextPage(response.headers.get("link"));
  }
  return { kind: "none" };
};

export type RepoAccess =
  | { readonly kind: "ok"; readonly push: boolean }
  | { readonly kind: "none" }
  | { readonly kind: "unauthorized" }
  | { readonly kind: "failed"; readonly reason: string };

export const repoAccess = async (userToken: string, repo: string, fetchFn: FetchFn): Promise<RepoAccess> => {
  const response = await upstream(fetchFn, `${GITHUB_API}/repos/${repo.split("/").map(encodeURIComponent).join("/")}`, {
    headers: headers(userToken)
  });
  if (!response) return { kind: "failed", reason: "timeout or network error" };
  if (response.status === 401) return { kind: "unauthorized" };
  if (response.status === 404 || response.status === 403) return { kind: "none" };
  if (!response.ok) return { kind: "failed", reason: `GitHub HTTP ${response.status}` };
  const body: unknown = await response.json().catch(() => undefined);
  if (!isObject(body)) return { kind: "failed", reason: "unexpected GitHub response" };
  const permissions = isObject(body.permissions) ? body.permissions : {};
  return { kind: "ok", push: permissions.push === true || permissions.admin === true || permissions.maintain === true };
};

export type InstallationToken =
  | { readonly kind: "ok"; readonly token: string; readonly expiresAt: number }
  | { readonly kind: "gone" }
  | { readonly kind: "rejected"; readonly reason: string }
  | { readonly kind: "failed"; readonly reason: string };

export const mintInstallationToken = async (
  jwt: string,
  installationId: number,
  scope: { readonly repository: string; readonly readOnly: boolean },
  fetchFn: FetchFn
): Promise<InstallationToken> => {
  const response = await upstream(fetchFn, `${GITHUB_API}/app/installations/${installationId}/access_tokens`, {
    method: "POST",
    headers: { ...headers(jwt), "content-type": "application/json" },
    body: JSON.stringify({
      repositories: [scope.repository],
      ...(scope.readOnly ? { permissions: { contents: "read", metadata: "read", pull_requests: "read" } } : {})
    })
  });
  if (!response) return { kind: "failed", reason: "timeout or network error" };
  if (response.status === 404) return { kind: "gone" };
  if (response.status === 401 || response.status === 403) {
    return { kind: "rejected", reason: `GitHub HTTP ${response.status}` };
  }
  if (!response.ok) return { kind: "failed", reason: `GitHub HTTP ${response.status}` };
  const body: unknown = await response.json().catch(() => undefined);
  const expiresAt = isObject(body) && typeof body.expires_at === "string" ? Date.parse(body.expires_at) : Number.NaN;
  if (!isObject(body) || !nonEmptyString(body.token) || !Number.isFinite(expiresAt)) {
    return { kind: "failed", reason: "unexpected GitHub response" };
  }
  return { kind: "ok", token: body.token, expiresAt };
};

export const accountId = async (userToken: string, login: string, fetchFn: FetchFn): Promise<number | undefined> => {
  const response = await upstream(fetchFn, `${GITHUB_API}/users/${encodeURIComponent(login)}`, { headers: headers(userToken) });
  if (!response?.ok) return undefined;
  const body: unknown = await response.json().catch(() => undefined);
  return isObject(body) && typeof body.id === "number" ? body.id : undefined;
};

export type Revocation = "revoked" | "gone" | "retry";

export const revokeInstallationToken = async (token: string, fetchFn: FetchFn): Promise<Revocation> => {
  const response = await upstream(fetchFn, `${GITHUB_API}/installation/token`, { method: "DELETE", headers: headers(token) });
  if (!response) return "retry";
  if (response.status === 204 || response.ok) return "revoked";
  return response.status === 401 || response.status === 404 ? "gone" : "retry";
};

export const revokeUserToken = async (
  clientId: string,
  clientSecret: string,
  accessToken: string,
  fetchFn: FetchFn
): Promise<Revocation> => {
  const response = await upstream(fetchFn, `${GITHUB_API}/applications/${encodeURIComponent(clientId)}/token`, {
    method: "DELETE",
    headers: {
      accept: "application/vnd.github+json",
      authorization: `Basic ${btoa(`${clientId}:${clientSecret}`)}`,
      "content-type": "application/json",
      "user-agent": "zeron-vault",
      "x-github-api-version": "2022-11-28"
    },
    body: JSON.stringify({ access_token: accessToken })
  });
  if (!response) return "retry";
  if (response.status === 204 || response.ok) return "revoked";
  return response.status === 404 || response.status === 422 ? "gone" : "retry";
};

export const checkApp = async (clientId: string, pem: string, fetchFn: FetchFn): Promise<boolean> => {
  let jwt: string;
  try {
    jwt = await appJwt(clientId, pem, Date.now());
  } catch {
    return false;
  }
  const response = await upstream(fetchFn, `${GITHUB_API}/app`, { headers: headers(jwt) });
  return response?.ok === true;
};

export interface AppInstallationSummary {
  readonly id: number;
  readonly target: string;
  readonly targetType: string;
}

/** List every non-suspended installation of the GitHub App (`GET /app/installations`). */
export const listAppInstallations = async (
  jwt: string,
  fetchFn: FetchFn
): Promise<{ readonly ok: true; readonly installations: readonly AppInstallationSummary[] } | { readonly ok: false; readonly reason: string }> => {
  const out: AppInstallationSummary[] = [];
  let url: string | undefined = `${GITHUB_API}/app/installations?per_page=100`;
  for (let page = 0; url && page < MAX_INSTALLATION_PAGES; page++) {
    const response = await upstream(fetchFn, url, { headers: headers(jwt) });
    if (!response) return { ok: false, reason: "timeout or network error" };
    if (!response.ok) return { ok: false, reason: `GitHub HTTP ${response.status}` };
    const body: unknown = await response.json().catch(() => undefined);
    if (!Array.isArray(body)) return { ok: false, reason: "unexpected GitHub response" };
    for (const item of body) {
      const found = toInstallation(item);
      if (found && !found.suspended && found.target) {
        out.push({ id: found.id, target: found.target, targetType: found.targetType ?? "Organization" });
      }
    }
    url = nextPage(response.headers.get("link"));
  }
  return { ok: true, installations: out };
};

export interface InstallationRepoSummary {
  readonly fullName: string;
  readonly defaultBranch: string;
  readonly private: boolean;
  readonly description?: string;
  readonly pushedAt: number;
}

/** List repositories reachable by an installation access token (`GET /installation/repositories`). */
export const listInstallationRepos = async (
  installationToken: string,
  fetchFn: FetchFn
): Promise<readonly InstallationRepoSummary[]> => {
  const out: InstallationRepoSummary[] = [];
  let url: string | undefined = `${GITHUB_API}/installation/repositories?per_page=100`;
  for (let page = 0; url && page < 5; page++) {
    const response = await upstream(fetchFn, url, { headers: headers(installationToken) });
    if (!response?.ok) break;
    const body: unknown = await response.json().catch(() => undefined);
    if (!isObject(body) || !Array.isArray(body.repositories)) break;
    for (const item of body.repositories) {
      if (!isObject(item) || !nonEmptyString(item.full_name)) continue;
      const pushed = typeof item.pushed_at === "string" ? Date.parse(item.pushed_at) : 0;
      out.push({
        fullName: item.full_name,
        defaultBranch: nonEmptyString(item.default_branch) ? item.default_branch : "main",
        private: item.private === true,
        ...(nonEmptyString(item.description) ? { description: item.description } : {}),
        pushedAt: Number.isFinite(pushed) ? pushed : 0
      });
    }
    url = nextPage(response.headers.get("link"));
  }
  out.sort((a, b) => b.pushedAt - a.pushedAt);
  return out;
};

/** Mint an installation access token for either a single repo (by immutable ID or name) or the whole installation. */
export const mintBotInstallationToken = async (
  jwt: string,
  installationId: number,
  options: { readonly repositoryId?: number; readonly repository?: string; readonly readOnly: boolean },
  fetchFn: FetchFn
): Promise<InstallationToken> => {
  const payload: Record<string, unknown> = {};
  if (typeof options.repositoryId === "number" && Number.isSafeInteger(options.repositoryId) && options.repositoryId > 0) {
    payload.repository_ids = [options.repositoryId];
  } else if (options.repository) {
    payload.repositories = [options.repository];
  }
  if (options.readOnly) {
    payload.permissions = { contents: "read", metadata: "read", pull_requests: "read" };
  }
  const response = await upstream(fetchFn, `${GITHUB_API}/app/installations/${installationId}/access_tokens`, {
    method: "POST",
    headers: { ...headers(jwt), "content-type": "application/json" },
    body: JSON.stringify(payload)
  });
  if (!response) return { kind: "failed", reason: "timeout or network error" };
  if (response.status === 404) return { kind: "gone" };
  if (response.status === 401 || response.status === 403) {
    return { kind: "rejected", reason: `GitHub HTTP ${response.status}` };
  }
  if (!response.ok) return { kind: "failed", reason: `GitHub HTTP ${response.status}` };
  const body: unknown = await response.json().catch(() => undefined);
  const expiresAt = isObject(body) && typeof body.expires_at === "string" ? Date.parse(body.expires_at) : Number.NaN;
  if (!isObject(body) || !nonEmptyString(body.token) || !Number.isFinite(expiresAt)) {
    return { kind: "failed", reason: "unexpected GitHub response" };
  }
  return { kind: "ok", token: body.token, expiresAt };
};

