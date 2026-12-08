import type { GithubRepoView } from "../api";
import { isObject, nonEmptyString, upstream, type FetchFn } from "./types";

export interface FoundInstallation {
  readonly id: number;
  readonly target?: string;
  readonly targetType?: string;
}

export const toInstallation = (item: unknown): (FoundInstallation & { readonly suspended: boolean }) | undefined => {
  if (!isObject(item) || typeof item.id !== "number") return undefined;
  const account = isObject(item.account) ? item.account : {};
  return {
    id: item.id,
    ...(typeof account.login === "string" ? { target: account.login } : {}),
    ...(typeof account.type === "string" ? { targetType: account.type } : {}),
    suspended: !!item.suspended_at
  };
};

export const GITHUB_API = "https://api.github.com";
export const MAX_REPOS = 1000;
const MAX_REQUESTS = 30;
const PAGE = "per_page=100";

export interface ListedRepo {
  readonly repo: GithubRepoView;
  readonly installationId: number;
  readonly push: boolean;
}

export type RepoListing =
  | { readonly kind: "ok"; readonly repos: ListedRepo[]; readonly installations: FoundInstallation[] }
  | { readonly kind: "unauthorized" }
  | { readonly kind: "failed"; readonly reason: string };

const isGithubApi = (url: string): boolean => {
  try {
    const parsed = new URL(url);
    return parsed.protocol === "https:" && parsed.host === "api.github.com";
  } catch {
    return false;
  }
};

export const nextPage = (link: string | null): string | undefined => {
  if (!link) return undefined;
  for (const part of link.split(",")) {
    const match = part.match(/<([^>]*)>(.*)/);
    const rel = match?.[2]?.match(/rel="?([^";]*)"?/)?.[1];
    if (match && rel?.split(/\s+/).includes("next")) return isGithubApi(match[1]!) ? match[1] : undefined;
  }
  return undefined;
};

export const toRepoView = (value: unknown): GithubRepoView | undefined => {
  if (!isObject(value) || !nonEmptyString(value.full_name) || !nonEmptyString(value.clone_url)) return undefined;
  const pushedAt = typeof value.pushed_at === "string" ? Date.parse(value.pushed_at) : Number.NaN;
  return {
    fullName: value.full_name,
    cloneUrl: value.clone_url,
    defaultBranch: nonEmptyString(value.default_branch) ? value.default_branch : "main",
    private: value.private === true,
    ...(nonEmptyString(value.description) ? { description: value.description } : {}),
    pushedAt: Number.isFinite(pushedAt) ? pushedAt : 0
  };
};

const REPO_SEGMENT_RE = /^[A-Za-z0-9._-]+$/;

export const isExactRepoQuery = (query?: string): string | undefined => {
  const trimmed = query?.trim();
  if (!trimmed) return undefined;
  const slash = trimmed.indexOf("/");
  if (slash <= 0 || slash !== trimmed.lastIndexOf("/") || slash === trimmed.length - 1) return undefined;
  const owner = trimmed.slice(0, slash);
  const name = trimmed.slice(slash + 1);
  if (
    owner === "." ||
    owner === ".." ||
    name === "." ||
    name === ".." ||
    !REPO_SEGMENT_RE.test(owner) ||
    !REPO_SEGMENT_RE.test(name)
  ) {
    return undefined;
  }
  return trimmed;
};

export type RepoResolution =
  | { readonly kind: "ok"; readonly fullName: string }
  | { readonly kind: "unauthorized" }
  | { readonly kind: "not_found" }
  | { readonly kind: "failed"; readonly reason: string };

export const resolveGithubRepoName = async (
  accessToken: string,
  repo: string,
  fetchFn: FetchFn
): Promise<RepoResolution> => {
  const exact = isExactRepoQuery(repo);
  if (!exact) return { kind: "not_found" };
  const headers = {
    accept: "application/vnd.github+json",
    authorization: `Bearer ${accessToken}`,
    "user-agent": "zeron-vault",
    "x-github-api-version": "2022-11-28"
  };
  let url = `${GITHUB_API}/repos/${exact}`;
  for (let hop = 0; hop < 3; hop++) {
    const response = await upstream(fetchFn, url, { headers, redirect: "manual" });
    if (!response) return { kind: "failed", reason: "timeout or network error" };
    if (response.status === 401) {
      await response.body?.cancel().catch(() => undefined);
      return { kind: "unauthorized" };
    }
    if (response.status === 404 || response.status === 410) {
      await response.body?.cancel().catch(() => undefined);
      return { kind: "not_found" };
    }
    if (response.status >= 300 && response.status < 400) {
      const location = response.headers.get("location");
      await response.body?.cancel().catch(() => undefined);
      if (!location) return { kind: "failed", reason: `GitHub redirect missing Location (${response.status})` };
      let next: string;
      try {
        next = new URL(location, url).toString();
      } catch {
        return { kind: "failed", reason: "invalid GitHub redirect URL" };
      }
      if (!isGithubApi(next)) return { kind: "failed", reason: "unexpected redirect host" };
      url = next;
      continue;
    }
    if (!response.ok) {
      await response.body?.cancel().catch(() => undefined);
      return { kind: "failed", reason: `GitHub HTTP ${response.status}` };
    }
    const body: unknown = await response.json().catch(() => undefined);
    if (!isObject(body) || !nonEmptyString(body.full_name)) {
      return { kind: "failed", reason: "unexpected GitHub response" };
    }
    return { kind: "ok", fullName: body.full_name };
  }
  return { kind: "failed", reason: "too many GitHub redirects" };
};

export const filterRepos = (repos: readonly GithubRepoView[], query?: string): GithubRepoView[] => {
  const needle = query?.trim().toLowerCase() ?? "";
  return repos
    .filter((repo) => !needle || repo.fullName.toLowerCase().includes(needle))
    .sort((a, b) => b.pushedAt - a.pushedAt || a.fullName.localeCompare(b.fullName));
};

export const listGithubRepos = async (accessToken: string, fetchFn: FetchFn): Promise<RepoListing> => {
  const headers = {
    accept: "application/vnd.github+json",
    authorization: `Bearer ${accessToken}`,
    "user-agent": "zeron-vault",
    "x-github-api-version": "2022-11-28"
  };
  let requests = 0;
  const repos = new Map<string, ListedRepo>();

  const walk = async (
    first: string,
    items: (body: unknown) => unknown[] | undefined,
    take: (item: unknown) => boolean
  ): Promise<RepoListing | undefined> => {
    let url: string | undefined = first;
    while (url && requests < MAX_REQUESTS) {
      requests++;
      const response = await upstream(fetchFn, url, { headers });
      if (!response) return { kind: "failed", reason: "timeout or network error" };
      if (response.status === 401) return { kind: "unauthorized" };
      if (!response.ok) return { kind: "failed", reason: `GitHub HTTP ${response.status}` };
      const list = items(await response.json().catch(() => undefined));
      if (!list) return { kind: "failed", reason: "unexpected GitHub response" };
      for (const item of list) if (!take(item)) return undefined;
      url = nextPage(response.headers.get("link"));
    }
    return undefined;
  };
  const addRepo = (installationId: number) => (item: unknown): boolean => {
    const repo = toRepoView(item);
    if (repo && !repos.has(repo.fullName)) {
      repos.set(repo.fullName, { repo, installationId, push: canPush(item) });
    }
    return repos.size < MAX_REPOS;
  };

  const installations: FoundInstallation[] = [];
  const listed = await walk(
    `${GITHUB_API}/user/installations?${PAGE}`,
    (body) => (isObject(body) && Array.isArray(body.installations) ? body.installations : undefined),
    (item) => {
      const found = toInstallation(item);
      if (found && !found.suspended) installations.push(found);
      return true;
    }
  );
  if (listed) return listed;

  for (const { id } of installations) {
    if (repos.size >= MAX_REPOS) break;
    const failed = await walk(
      `${GITHUB_API}/user/installations/${id}/repositories?${PAGE}`,
      (body) => (isObject(body) && Array.isArray(body.repositories) ? body.repositories : undefined),
      addRepo(id)
    );
    if (failed) return failed;
  }
  return { kind: "ok", repos: [...repos.values()], installations };
};

const canPush = (item: unknown): boolean => {
  const permissions = isObject(item) && isObject(item.permissions) ? item.permissions : undefined;
  return !permissions || permissions.push === true || permissions.admin === true || permissions.maintain === true;
};

export const mergeListings = (
  listings: readonly { readonly account?: string; readonly repos: readonly ListedRepo[] }[]
): GithubRepoView[] => {
  const merged = new Map<string, { first: ListedRepo; push: string[]; read: string[] }>();
  for (const { account, repos } of listings) {
    for (const listed of repos) {
      const key = listed.repo.fullName.toLowerCase();
      const entry = merged.get(key) ?? { first: listed, push: [], read: [] };
      merged.set(key, entry);
      if (account) (listed.push ? entry.push : entry.read).push(account);
    }
  }
  return [...merged.values()].map(({ first, push, read }) => {
    const accounts = [...push, ...read];
    return {
      ...first.repo,
      installationId: first.installationId,
      ...(accounts[0] ? { account: accounts[0], accounts } : {})
    };
  });
};

export type BranchListing =
  | { readonly kind: "ok"; readonly branches: string[] }
  | { readonly kind: "unauthorized" }
  | { readonly kind: "not_found" }
  | { readonly kind: "failed"; readonly reason: string };

export const listGithubBranches = async (
  accessToken: string,
  repo: string,
  fetchFn: FetchFn
): Promise<BranchListing> => {
  const headers = {
    accept: "application/vnd.github+json",
    authorization: `Bearer ${accessToken}`,
    "user-agent": "zeron-vault",
    "x-github-api-version": "2022-11-28"
  };
  const branches: string[] = [];
  let url: string | undefined = `${GITHUB_API}/repos/${repo}/branches?${PAGE}`;
  for (let requests = 0; url && requests < MAX_REQUESTS && branches.length < MAX_REPOS; requests++) {
    const response = await upstream(fetchFn, url, { headers });
    if (!response) return { kind: "failed", reason: "timeout or network error" };
    if (response.status === 401) return { kind: "unauthorized" };
    if (response.status === 404) return { kind: "not_found" };
    if (!response.ok) return { kind: "failed", reason: `GitHub HTTP ${response.status}` };
    const body: unknown = await response.json().catch(() => undefined);
    if (!Array.isArray(body)) return { kind: "failed", reason: "unexpected GitHub response" };
    for (const item of body) if (isObject(item) && nonEmptyString(item.name)) branches.push(item.name);
    url = nextPage(response.headers.get("link"));
  }
  return { kind: "ok", branches };
};
