import type {
  AccountDeletion,
  AuthMeResponse,
  DeleteUserResponse,
  UserLookupResponse,
  ErrorIssue,
  IssueDetailResponse,
  IssueFilters,
  IssueStatus,
  IssuesListResponse,
  StatsResponse,
  TimeRange,
} from "./types";

export class ApiError extends Error {
  readonly status: number;
  readonly code: string;

  constructor(status: number, code: string, message?: string) {
    super(message ?? code);
    this.status = status;
    this.code = code;
  }
}

async function requestJson<T>(
  path: string,
  init: RequestInit = {},
): Promise<{ status: number; data: T }> {
  const headers = new Headers(init.headers);
  headers.set("accept", "application/json");
  if (init.method && init.method !== "GET" && init.method !== "HEAD") {
    headers.set("x-zeron-admin", "1");
    if (init.body && !headers.has("content-type")) {
      headers.set("content-type", "application/json");
    }
  }

  const res = await fetch(path, {
    credentials: "same-origin",
    ...init,
    headers,
  });

  let data: unknown = null;
  try {
    data = await res.json();
  } catch {
    data = null;
  }

  return { status: res.status, data: data as T };
}

export async function fetchMe(): Promise<AuthMeResponse> {
  const res = await requestJson<AuthMeResponse>("/api/me");
  if (res.data && typeof res.data === "object" && "authenticated" in res.data) {
    return res.data;
  }
  return {
    authenticated: false,
    reason: res.status === 403 ? "forbidden" : "unauthenticated",
    dbConfigured: false,
  };
}

export async function fetchStats(
  range: TimeRange,
  signal?: AbortSignal,
): Promise<StatsResponse> {
  const res = await requestJson<StatsResponse | { error?: string }>(
    `/api/errors/stats?range=${encodeURIComponent(range)}`,
    { signal },
  );
  if (res.status >= 400) {
    const code = (res.data as { error?: string } | null)?.error ?? `http_${res.status}`;
    throw new ApiError(res.status, code);
  }
  return res.data as StatsResponse;
}

export async function fetchIssues(
  filters: IssueFilters,
  limit = 50,
  signal?: AbortSignal,
): Promise<IssuesListResponse> {
  const params = new URLSearchParams();
  params.set("status", filters.status);
  params.set("range", filters.range);
  params.set("sort", filters.sort);
  params.set("limit", String(limit));
  params.set("offset", String(filters.offset));
  if (filters.q.trim()) params.set("q", filters.q.trim());
  if (filters.severity) params.set("severity", filters.severity);
  if (filters.source) params.set("source", filters.source);
  if (filters.kind) params.set("kind", filters.kind);
  if (filters.platform) params.set("platform", filters.platform);
  if (filters.version) params.set("version", filters.version);
  if (filters.user) params.set("user", filters.user);

  const res = await requestJson<IssuesListResponse | { error?: string }>(
    `/api/errors/issues?${params.toString()}`,
    { signal },
  );
  if (res.status >= 400) {
    const code = (res.data as { error?: string } | null)?.error ?? `http_${res.status}`;
    throw new ApiError(res.status, code);
  }
  return res.data as IssuesListResponse;
}

export async function fetchIssueDetail(
  issueId: string,
  eventsLimit = 25,
  signal?: AbortSignal,
): Promise<IssueDetailResponse> {
  const res = await requestJson<IssueDetailResponse | { error?: string }>(
    `/api/errors/issues/${encodeURIComponent(issueId)}?events=${eventsLimit}`,
    { signal },
  );
  if (res.status >= 400) {
    const code = (res.data as { error?: string } | null)?.error ?? `http_${res.status}`;
    throw new ApiError(res.status, code);
  }
  return res.data as IssueDetailResponse;
}

export async function patchIssue(
  issueId: string,
  patch: { status?: IssueStatus; resolvedVersion?: string; notes?: string },
): Promise<ErrorIssue> {
  const res = await requestJson<{ issue?: ErrorIssue; error?: string }>(
    `/api/errors/issues/${encodeURIComponent(issueId)}`,
    {
      method: "PATCH",
      body: JSON.stringify(patch),
    },
  );
  if (res.status >= 400 || !res.data?.issue) {
    throw new ApiError(res.status, res.data?.error ?? `http_${res.status}`);
  }
  return res.data.issue;
}

export async function deleteIssue(issueId: string): Promise<void> {
  const res = await requestJson<{ ok?: boolean; error?: string }>(
    `/api/errors/issues/${encodeURIComponent(issueId)}`,
    { method: "DELETE" },
  );
  if (res.status >= 400) {
    throw new ApiError(res.status, res.data?.error ?? `http_${res.status}`);
  }
}

async function adminCall<T>(path: string, init: RequestInit = {}, signal?: AbortSignal): Promise<T> {
  const res = await requestJson<T & { error?: string; message?: string }>(path, { ...init, signal });
  if (res.status >= 400) {
    const data = res.data as { error?: string; message?: string } | null;
    throw new ApiError(res.status, data?.error ?? `http_${res.status}`, data?.message);
  }
  return res.data as T;
}

export const lookupUser = (query: string, signal?: AbortSignal): Promise<UserLookupResponse> =>
  adminCall(`/api/users/lookup?q=${encodeURIComponent(query.trim())}`, {}, signal);

export const deleteUserAccount = (userId: string, confirm: string): Promise<DeleteUserResponse> =>
  adminCall(`/api/users/${encodeURIComponent(userId)}/delete`, {
    method: "POST",
    body: JSON.stringify({ confirm }),
  });

export const fetchDeletions = (signal?: AbortSignal): Promise<{ deletions: AccountDeletion[] }> =>
  adminCall("/api/users/deletions?limit=50", {}, signal);
