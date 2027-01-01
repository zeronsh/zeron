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

  // Only replay reads. A lost response from a mutation says nothing about
  // whether the server already committed it.
  const read = (init.method ?? "GET").toUpperCase() === "GET";
  for (let attempt = 0; ; attempt++) {
    init.signal?.throwIfAborted();
    try {
      const res = await fetch(path, { credentials: "same-origin", ...init, headers });
      const data = await res.json().catch(() => null);
      init.signal?.throwIfAborted();
      const transient = [500, 502, 503, 504].includes(res.status) || (res.ok && data === null);
      if (!read || !transient || attempt >= 2) {
        if (read && res.ok && data === null) throw new ApiError(502, "invalid_response", "The server returned an incomplete response.");
        return { status: res.status, data: data as T };
      }
    } catch (err) {
      if (!read || init.signal?.aborted || attempt >= 2 || !(err instanceof TypeError)) throw err;
    }
    await new Promise(resolve => setTimeout(resolve, (attempt ? 800 : 250) + Math.random() * 150));
  }
}

export async function fetchMe(): Promise<AuthMeResponse> {
  const res = await requestJson<AuthMeResponse>("/api/me");
  if (res.data && typeof res.data === "object" && "authenticated" in res.data) {
    return res.data;
  }
  return {
    authenticated: false,
    reason: res.status === 403 ? "forbidden" : res.status === 401 ? "unauthenticated" : "upstream_unavailable",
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

export async function fetchPages(
  params: {
    q?: string;
    visibility?: "all" | "private" | "public";
    author?: string;
    sort?: "updated" | "created" | "title" | "versions";
    limit?: number;
    offset?: number;
  } = {},
  signal?: AbortSignal,
): Promise<import("./types").PagesListResponse> {
  const qs = new URLSearchParams();
  if (params.q?.trim()) qs.set("q", params.q.trim());
  if (params.visibility && params.visibility !== "all") qs.set("visibility", params.visibility);
  if (params.author) qs.set("author", params.author);
  if (params.sort) qs.set("sort", params.sort);
  if (params.limit !== undefined) qs.set("limit", String(params.limit));
  if (params.offset !== undefined && params.offset > 0) qs.set("offset", String(params.offset));
  const suffix = qs.toString() ? `?${qs.toString()}` : "";
  const res = await requestJson<import("./types").PagesListResponse | { error?: string }>(
    `/api/pages${suffix}`,
    { signal },
  );
  if (res.status >= 400) {
    const code = (res.data as { error?: string } | null)?.error ?? `http_${res.status}`;
    throw new ApiError(res.status, code);
  }
  return res.data as import("./types").PagesListResponse;
}

export async function fetchPageDetail(
  idOrSlug: string,
  signal?: AbortSignal,
): Promise<import("./types").PageDetailResponse> {
  const res = await requestJson<import("./types").PageDetailResponse | { error?: string }>(
    `/api/pages/${encodeURIComponent(idOrSlug)}`,
    { signal },
  );
  if (res.status >= 400) {
    const code = (res.data as { error?: string } | null)?.error ?? `http_${res.status}`;
    throw new ApiError(res.status, code);
  }
  return res.data as import("./types").PageDetailResponse;
}

export async function patchPage(
  idOrSlug: string,
  patch: {
    visibility?: import("./types").PageVisibility;
    title?: string;
    description?: string | null;
    slug?: string;
    expectedVersion?: number;
  },
): Promise<import("./types").AdminPageSummary> {
  const res = await requestJson<{ page?: import("./types").AdminPageSummary; error?: string; message?: string }>(
    `/api/pages/${encodeURIComponent(idOrSlug)}`,
    {
      method: "PATCH",
      body: JSON.stringify(patch),
    },
  );
  if (res.status >= 400 || !res.data?.page) {
    throw new ApiError(res.status, res.data?.error ?? `http_${res.status}`, res.data?.message);
  }
  return res.data.page;
}

export async function rollbackPageApi(
  idOrSlug: string,
  version: number,
  options?: {
    expectedVisibility?: import("./types").PageVisibility;
    expectedCurrentVersion?: number;
  },
): Promise<import("./types").AdminPageSummary> {
  const res = await requestJson<{ page?: import("./types").AdminPageSummary; error?: string; message?: string }>(
    `/api/pages/${encodeURIComponent(idOrSlug)}/rollback`,
    {
      method: "POST",
      body: JSON.stringify({
        version,
        ...(options?.expectedVisibility !== undefined
          ? { expectedVisibility: options.expectedVisibility }
          : {}),
        ...(options?.expectedCurrentVersion !== undefined
          ? { expectedCurrentVersion: options.expectedCurrentVersion }
          : {}),
      }),
    },
  );
  if (res.status >= 400 || !res.data?.page) {
    throw new ApiError(res.status, res.data?.error ?? `http_${res.status}`, res.data?.message);
  }
  return res.data.page;
}

export async function deletePageApi(idOrSlug: string): Promise<void> {
  const res = await requestJson<{ ok?: boolean; error?: string; message?: string }>(
    `/api/pages/${encodeURIComponent(idOrSlug)}`,
    { method: "DELETE" },
  );
  if (res.status >= 400) {
    throw new ApiError(res.status, res.data?.error ?? `http_${res.status}`, res.data?.message);
  }
}

// ── Admin Settings & Connections ─────────────────────────────────────────────

export async function fetchAdminSettings(
  signal?: AbortSignal,
): Promise<import("./types").AdminSettingsResponse> {
  const res = await requestJson<import("./types").AdminSettingsResponse | { error?: string; message?: string }>(
    "/api/settings",
    { signal },
  );
  if (res.status >= 400) {
    const err = res.data as { error?: string; message?: string } | null;
    throw new ApiError(res.status, err?.error ?? `http_${res.status}`, err?.message);
  }
  return res.data as import("./types").AdminSettingsResponse;
}

export async function patchAdminSettings(
  patch: Partial<import("./types").AdminSettings>,
): Promise<import("./types").AdminSettings> {
  const res = await requestJson<{ ok?: boolean; settings?: import("./types").AdminSettings; error?: string; message?: string }>(
    "/api/settings",
    { method: "PATCH", body: JSON.stringify(patch) },
  );
  if (res.status >= 400 || !res.data?.settings) {
    throw new ApiError(res.status, res.data?.error ?? `http_${res.status}`, res.data?.message);
  }
  return res.data.settings;
}

export async function fetchBotAppRepos(
  signal?: AbortSignal,
): Promise<import("./types").BotAppReposResponse> {
  const res = await requestJson<import("./types").BotAppReposResponse | { error?: string; message?: string }>(
    "/api/github/app/repos",
    { signal },
  );
  if (res.status >= 400) {
    const err = res.data as { error?: string; message?: string } | null;
    throw new ApiError(res.status, err?.error ?? `http_${res.status}`, err?.message);
  }
  return res.data as import("./types").BotAppReposResponse;
}

// ── ChatGPT Connection ───────────────────────────────────────────────────────

export async function fetchChatGptConnection(
  signal?: AbortSignal,
): Promise<import("./types").ChatGptConnectionStatus> {
  const res = await requestJson<import("./types").ChatGptConnectionStatus | { error?: string; message?: string }>(
    "/api/connections/chatgpt",
    { signal },
  );
  if (res.status >= 400) {
    const err = res.data as { error?: string; message?: string } | null;
    throw new ApiError(res.status, err?.error ?? `http_${res.status}`, err?.message);
  }
  return res.data as import("./types").ChatGptConnectionStatus;
}

export async function startChatGptOAuth(): Promise<{
  authorizeUrl: string;
  redirectUri: string;
  stateToken: string;
  expiresAt: number;
}> {
  const res = await requestJson<{
    authorizeUrl?: string;
    redirectUri?: string;
    stateToken?: string;
    expiresAt?: number;
    error?: string;
    message?: string;
  }>("/api/connections/chatgpt/oauth/start", { method: "POST" });
  if (res.status >= 400 || !res.data?.authorizeUrl || !res.data?.stateToken) {
    throw new ApiError(res.status, res.data?.error ?? `http_${res.status}`, res.data?.message);
  }
  return {
    authorizeUrl: res.data.authorizeUrl,
    redirectUri: res.data.redirectUri ?? "http://localhost:1455/auth/callback",
    stateToken: res.data.stateToken,
    expiresAt: res.data.expiresAt ?? Date.now() + 600_000,
  };
}

export async function startChatGptSiwc(): Promise<{
  mode: "web_redirect" | "dynamic_loopback";
  authorizeUrl: string;
  redirectUri: string;
  stateToken: string;
  expiresAt: number;
}> {
  const res = await requestJson<{
    mode?: "web_redirect" | "dynamic_loopback";
    authorizeUrl?: string;
    redirectUri?: string;
    stateToken?: string;
    expiresAt?: number;
    error?: string;
    message?: string;
  }>("/api/connections/chatgpt/siwc/start", { method: "POST" });
  if (res.status >= 400 || !res.data?.authorizeUrl || !res.data?.stateToken) {
    throw new ApiError(res.status, res.data?.error ?? `http_${res.status}`, res.data?.message);
  }
  return {
    mode: res.data.mode ?? "dynamic_loopback",
    authorizeUrl: res.data.authorizeUrl,
    redirectUri: res.data.redirectUri ?? "http://127.0.0.1:1455/auth/callback",
    stateToken: res.data.stateToken,
    expiresAt: res.data.expiresAt ?? Date.now() + 900_000,
  };
}

export async function completeChatGptSiwc(
  callbackUrl: string,
  stateToken: string,
): Promise<import("./types").ChatGptConnectionStatus> {
  const res = await requestJson<{
    ok?: boolean;
    connection?: import("./types").ChatGptConnectionStatus;
    error?: string;
    message?: string;
  }>("/api/connections/chatgpt/siwc/complete", {
    method: "POST",
    body: JSON.stringify({ callbackUrl, stateToken }),
  });
  if (res.status >= 400 || !res.data?.connection) {
    throw new ApiError(res.status, res.data?.error ?? `http_${res.status}`, res.data?.message);
  }
  return res.data.connection;
}

export async function toggleChatGptPoolAccount(
  id: string,
  enabled: boolean,
): Promise<import("./types").ChatGptConnectionStatus> {
  const res = await requestJson<{
    ok?: boolean;
    connection?: import("./types").ChatGptConnectionStatus;
    error?: string;
    message?: string;
  }>("/api/connections/chatgpt/toggle", {
    method: "POST",
    body: JSON.stringify({ id, enabled }),
  });
  if (res.status >= 400 || !res.data?.connection) {
    throw new ApiError(res.status, res.data?.error ?? `http_${res.status}`, res.data?.message);
  }
  return res.data.connection;
}

export async function completeChatGptOAuth(
  callbackUrl: string,
  stateToken: string,
): Promise<import("./types").ChatGptConnectionStatus> {
  const res = await requestJson<{
    ok?: boolean;
    connection?: import("./types").ChatGptConnectionStatus;
    error?: string;
    message?: string;
  }>("/api/connections/chatgpt/oauth/complete", {
    method: "POST",
    body: JSON.stringify({ callbackUrl, stateToken }),
  });
  if (res.status >= 400 || !res.data?.connection) {
    throw new ApiError(res.status, res.data?.error ?? `http_${res.status}`, res.data?.message);
  }
  return res.data.connection;
}

export async function startChatGptDevice(): Promise<{
  deviceAuthId: string;
  userCode: string;
  verificationUri: string;
  intervalSecs: number;
}> {
  const res = await requestJson<{
    deviceAuthId?: string;
    userCode?: string;
    verificationUri?: string;
    intervalSecs?: number;
    error?: string;
    message?: string;
  }>("/api/connections/chatgpt/device/start", { method: "POST" });
  if (res.status >= 400 || !res.data?.deviceAuthId || !res.data?.userCode) {
    throw new ApiError(res.status, res.data?.error ?? `http_${res.status}`, res.data?.message);
  }
  return {
    deviceAuthId: res.data.deviceAuthId,
    userCode: res.data.userCode,
    verificationUri: res.data.verificationUri ?? "https://auth.openai.com/codex/device",
    intervalSecs: res.data.intervalSecs ?? 5,
  };
}

export async function pollChatGptDevice(
  deviceAuthId: string,
  userCode: string,
): Promise<{
  state: "pending" | "connected" | "failed";
  connection?: import("./types").ChatGptConnectionStatus;
  error?: string;
}> {
  const res = await requestJson<{
    state?: "pending" | "connected" | "failed";
    connection?: import("./types").ChatGptConnectionStatus;
    error?: string;
    message?: string;
  }>("/api/connections/chatgpt/device/poll", {
    method: "POST",
    body: JSON.stringify({ deviceAuthId, userCode }),
  });
  if (res.status >= 400) {
    throw new ApiError(res.status, res.data?.error ?? `http_${res.status}`, res.data?.message);
  }
  return {
    state: res.data?.state ?? "pending",
    connection: res.data?.connection,
    error: res.data?.error,
  };
}

export async function uploadChatGptAuthJson(
  authJson: string,
): Promise<import("./types").ChatGptConnectionStatus> {
  const res = await requestJson<{
    ok?: boolean;
    connection?: import("./types").ChatGptConnectionStatus;
    error?: string;
    message?: string;
  }>("/api/connections/chatgpt/upload", {
    method: "POST",
    body: JSON.stringify({ authJson }),
  });
  if (res.status >= 400 || !res.data?.connection) {
    throw new ApiError(res.status, res.data?.error ?? `http_${res.status}`, res.data?.message);
  }
  return res.data.connection;
}

export async function saveOpenAiApiKey(
  apiKey: string,
): Promise<import("./types").ChatGptConnectionStatus> {
  const res = await requestJson<{
    ok?: boolean;
    connection?: import("./types").ChatGptConnectionStatus;
    error?: string;
    message?: string;
  }>("/api/connections/chatgpt/api-key", {
    method: "POST",
    body: JSON.stringify({ apiKey }),
  });
  if (res.status >= 400 || !res.data?.connection) {
    throw new ApiError(res.status, res.data?.error ?? `http_${res.status}`, res.data?.message);
  }
  return res.data.connection;
}

export async function refreshChatGptConnection(
  id?: string,
): Promise<import("./types").ChatGptConnectionStatus> {
  const res = await requestJson<{
    ok?: boolean;
    connection?: import("./types").ChatGptConnectionStatus;
    error?: string;
    message?: string;
  }>("/api/connections/chatgpt/refresh", {
    method: "POST",
    body: id ? JSON.stringify({ id }) : undefined,
  });
  if (res.status >= 400 || !res.data?.connection) {
    throw new ApiError(res.status, res.data?.error ?? `http_${res.status}`, res.data?.message);
  }
  return res.data.connection;
}

export async function testChatGptConnection(
  id?: string,
): Promise<{
  ok: boolean;
  provider?: string;
  connectionId?: string;
  status?: number;
  message: string;
}> {
  const res = await requestJson<{
    ok?: boolean;
    provider?: string;
    connectionId?: string;
    status?: number;
    message?: string;
    error?: string;
  }>("/api/connections/chatgpt/test", {
    method: "POST",
    body: id ? JSON.stringify({ id }) : undefined,
  });
  if (res.status >= 400 && !res.data?.message) {
    throw new ApiError(res.status, res.data?.error ?? `http_${res.status}`);
  }
  return {
    ok: Boolean(res.data?.ok),
    provider: res.data?.provider,
    connectionId: res.data?.connectionId,
    status: res.data?.status,
    message: res.data?.message ?? res.data?.error ?? "Test completed",
  };
}

export async function disconnectChatGpt(
  target: "chatgpt" | "openai_api" | "all" = "chatgpt",
  id?: string,
): Promise<import("./types").ChatGptConnectionStatus> {
  const qs = new URLSearchParams({ target });
  if (id) qs.set("id", id);
  const res = await requestJson<{
    ok?: boolean;
    connection?: import("./types").ChatGptConnectionStatus;
    error?: string;
    message?: string;
  }>(`/api/connections/chatgpt?${qs.toString()}`, { method: "DELETE" });
  if (res.status >= 400 || !res.data?.connection) {
    throw new ApiError(res.status, res.data?.error ?? `http_${res.status}`, res.data?.message);
  }
  return res.data.connection;
}

// ── Admin Personal GitHub Connection ─────────────────────────────────────────

export async function fetchAdminGithubConnection(
  signal?: AbortSignal,
): Promise<import("./types").AdminGithubConnectionStatus> {
  const res = await requestJson<import("./types").AdminGithubConnectionStatus | { error?: string; message?: string }>(
    "/api/connections/github",
    { signal },
  );
  if (res.status >= 400) {
    const err = res.data as { error?: string; message?: string } | null;
    throw new ApiError(res.status, err?.error ?? `http_${res.status}`, err?.message);
  }
  return res.data as import("./types").AdminGithubConnectionStatus;
}

export async function startAdminGithubDevice(): Promise<{
  flowToken: string;
  userCode: string;
  verificationUri: string;
  intervalSecs: number;
  expiresAt: number;
}> {
  const res = await requestJson<{
    flowToken?: string;
    userCode?: string;
    verificationUri?: string;
    intervalSecs?: number;
    expiresAt?: number;
    error?: string;
    message?: string;
  }>("/api/connections/github/device/start", { method: "POST" });
  if (res.status >= 400 || !res.data?.flowToken || !res.data?.userCode) {
    throw new ApiError(res.status, res.data?.error ?? `http_${res.status}`, res.data?.message);
  }
  return {
    flowToken: res.data.flowToken,
    userCode: res.data.userCode,
    verificationUri: res.data.verificationUri ?? "https://github.com/login/device",
    intervalSecs: res.data.intervalSecs ?? 5,
    expiresAt: res.data.expiresAt ?? Date.now() + 900_000,
  };
}

export async function pollAdminGithubDevice(flowToken: string): Promise<{
  state: "pending" | "connected" | "expired" | "denied" | "failed";
  intervalSecs?: number;
  connection?: import("./types").AdminGithubConnectionStatus;
  addedLogin?: string;
  error?: string;
}> {
  const res = await requestJson<{
    state?: "pending" | "connected" | "expired" | "denied" | "failed";
    intervalSecs?: number;
    connection?: import("./types").AdminGithubConnectionStatus;
    addedLogin?: string;
    error?: string;
    message?: string;
  }>("/api/connections/github/device/poll", {
    method: "POST",
    body: JSON.stringify({ flowToken }),
  });
  if (res.status >= 400) {
    throw new ApiError(res.status, res.data?.error ?? `http_${res.status}`, res.data?.message);
  }
  return {
    state: res.data?.state ?? "pending",
    intervalSecs: res.data?.intervalSecs,
    connection: res.data?.connection,
    addedLogin: res.data?.addedLogin,
    error: res.data?.error,
  };
}

export async function saveAdminGithubPat(
  token: string,
): Promise<{
  connection: import("./types").AdminGithubConnectionStatus;
  addedLogin?: string;
}> {
  const res = await requestJson<{
    ok?: boolean;
    connection?: import("./types").AdminGithubConnectionStatus;
    addedLogin?: string;
    error?: string;
    message?: string;
  }>("/api/connections/github/pat", {
    method: "POST",
    body: JSON.stringify({ token }),
  });
  if (res.status >= 400 || !res.data?.connection) {
    throw new ApiError(res.status, res.data?.error ?? `http_${res.status}`, res.data?.message);
  }
  return {
    connection: res.data.connection,
    addedLogin: res.data.addedLogin,
  };
}

export async function setDefaultAdminGithub(
  login: string,
): Promise<import("./types").AdminGithubConnectionStatus> {
  const res = await requestJson<{
    ok?: boolean;
    connection?: import("./types").AdminGithubConnectionStatus;
    error?: string;
    message?: string;
  }>("/api/connections/github/default", {
    method: "POST",
    body: JSON.stringify({ login }),
  });
  if (res.status >= 400 || !res.data?.connection) {
    throw new ApiError(res.status, res.data?.error ?? `http_${res.status}`, res.data?.message);
  }
  return res.data.connection;
}

export async function disconnectAdminGithub(
  login?: string,
): Promise<import("./types").AdminGithubConnectionStatus> {
  const url = login
    ? `/api/connections/github?login=${encodeURIComponent(login)}`
    : "/api/connections/github";
  const res = await requestJson<{
    ok?: boolean;
    connection?: import("./types").AdminGithubConnectionStatus;
    error?: string;
    message?: string;
  }>(url, { method: "DELETE" });
  if (res.status >= 400 || !res.data?.connection) {
    throw new ApiError(res.status, res.data?.error ?? `http_${res.status}`, res.data?.message);
  }
  return res.data.connection;
}

// ── PR Review Dashboard API ──────────────────────────────────────────────────

export async function fetchPullRequests(
  filters: Partial<import("./types").PrFilters> = {},
  limit = 50,
  signal?: AbortSignal,
): Promise<import("./types").PullRequestsListResponse> {
  const qs = new URLSearchParams();
  if (filters.repo && filters.repo !== "all") qs.set("repo", filters.repo);
  if (filters.state) qs.set("state", filters.state);
  if (filters.reviewFilter && filters.reviewFilter !== "all") {
    qs.set("reviewStatus", filters.reviewFilter);
  }
  if (filters.author?.trim()) qs.set("author", filters.author.trim());
  if (filters.q?.trim()) qs.set("q", filters.q.trim());
  if (filters.sort) qs.set("sort", filters.sort);
  qs.set("limit", String(limit));
  if (filters.offset && filters.offset > 0) qs.set("offset", String(filters.offset));

  const res = await requestJson<import("./types").PullRequestsListResponse | { error?: string; message?: string }>(
    `/api/prs?${qs.toString()}`,
    { signal },
  );
  if (res.status >= 400) {
    const err = res.data as { error?: string; message?: string } | null;
    throw new ApiError(res.status, err?.error ?? `http_${res.status}`, err?.message);
  }
  return res.data as import("./types").PullRequestsListResponse;
}

export async function syncPullRequestsApi(options: {
  repos?: string[];
  repo?: string;
  state?: "open" | "closed" | "all";
  prNumber?: number;
  limitPerRepo?: number;
} = {}): Promise<{
  ok: true;
  syncedRepos: string[];
  syncedCount: number;
  errors: { repo: string; error: string }[];
}> {
  const res = await requestJson<{
    ok?: true;
    syncedRepos?: string[];
    syncedCount?: number;
    errors?: { repo: string; error: string }[];
    error?: string;
    message?: string;
  }>("/api/prs/sync", {
    method: "POST",
    body: JSON.stringify(options),
  });
  if (res.status >= 400 || !res.data?.ok) {
    throw new ApiError(res.status, res.data?.error ?? `http_${res.status}`, res.data?.message);
  }
  return {
    ok: true,
    syncedRepos: res.data.syncedRepos ?? [],
    syncedCount: res.data.syncedCount ?? 0,
    errors: res.data.errors ?? [],
  };
}

export async function fetchPullRequestDetail(
  owner: string,
  repo: string,
  prNumber: number,
  options: { refresh?: boolean; files?: boolean } = {},
  signal?: AbortSignal,
): Promise<import("./types").PullRequestDetailResponse> {
  const qs = new URLSearchParams();
  if (options.refresh) qs.set("refresh", "1");
  if (options.files === false) qs.set("files", "0");
  const suffix = qs.toString() ? `?${qs.toString()}` : "";
  const res = await requestJson<import("./types").PullRequestDetailResponse | { error?: string; message?: string }>(
    `/api/prs/${encodeURIComponent(owner)}/${encodeURIComponent(repo)}/${prNumber}${suffix}`,
    { signal },
  );
  if (res.status >= 400) {
    const err = res.data as { error?: string; message?: string } | null;
    throw new ApiError(res.status, err?.error ?? `http_${res.status}`, err?.message);
  }
  return res.data as import("./types").PullRequestDetailResponse;
}

export async function fetchPullRequestFiles(
  owner: string,
  repo: string,
  prNumber: number,
  options?: { headSha?: string; baseSha?: string; signal?: AbortSignal },
): Promise<{ files: import("./types").PrFileSummary[]; headSha?: string; baseSha?: string }> {
  const qs = new URLSearchParams({ onlyFiles: "1" });
  if (options?.headSha) qs.set("headSha", options.headSha);
  if (options?.baseSha) qs.set("baseSha", options.baseSha);
  const res = await requestJson<
    { files?: import("./types").PrFileSummary[]; headSha?: string; baseSha?: string; error?: string; message?: string }
  >(
    `/api/prs/${encodeURIComponent(owner)}/${encodeURIComponent(repo)}/${prNumber}?${qs.toString()}`,
    { signal: options?.signal },
  );
  if (res.status >= 400) {
    throw new ApiError(res.status, res.data?.error ?? `http_${res.status}`, res.data?.message);
  }
  return {
    files: res.data?.files ?? [],
    headSha: res.data?.headSha,
    baseSha: res.data?.baseSha,
  };
}

export async function triggerPrReviewApi(
  owner: string,
  repo: string,
  prNumber: number,
  options: {
    mode?: import("./types").ReviewDepth;
    focus?: string;
    model?: string;
    reasoningEffort?: import("./types").ReasoningEffort;
    enableSpecialists?: boolean;
    useBoatVm?: boolean;
    boatMachine?: import("./types").BoatMachineClass;
    autoPostReviews?: boolean;
    force?: boolean;
  } = {},
): Promise<import("./types").PrReviewRun> {
  const res = await requestJson<{
    ok?: boolean;
    carried?: boolean;
    review?: import("./types").PrReviewRun;
    error?: string;
    message?: string;
  }>(`/api/prs/${encodeURIComponent(owner)}/${encodeURIComponent(repo)}/${prNumber}/reviews`, {
    method: "POST",
    body: JSON.stringify(options),
  });
  if (res.status >= 400 || !res.data?.review) {
    throw new ApiError(res.status, res.data?.error ?? `http_${res.status}`, res.data?.message);
  }
  return res.data.review;
}

export async function carryPrReviewRebaseApi(
  owner: string,
  repo: string,
  prNumber: number,
  options: { autoPostReviews?: boolean } = {},
): Promise<
  | { carried: true; review: import("./types").PrReviewRun }
  | { carried: false; reason: string }
> {
  const res = await requestJson<{
    ok?: boolean;
    carried?: boolean;
    review?: import("./types").PrReviewRun;
    reason?: string;
    error?: string;
    message?: string;
  }>(`/api/prs/${encodeURIComponent(owner)}/${encodeURIComponent(repo)}/${prNumber}/reviews/carry-rebase`, {
    method: "POST",
    body: JSON.stringify(options),
  });
  if (res.status >= 400 || !res.data?.ok) {
    throw new ApiError(res.status, res.data?.error ?? `http_${res.status}`, res.data?.message);
  }
  if (res.data.carried && res.data.review) {
    return { carried: true, review: res.data.review };
  }
  return { carried: false, reason: res.data.reason ?? "Rebase patches changed." };
}

export async function fetchPrReviewRun(
  owner: string,
  repo: string,
  prNumber: number,
  reviewId: string,
  signal?: AbortSignal,
): Promise<import("./types").PrReviewRun> {
  const res = await requestJson<{
    review?: import("./types").PrReviewRun;
    error?: string;
    message?: string;
  }>(
    `/api/prs/${encodeURIComponent(owner)}/${encodeURIComponent(repo)}/${prNumber}/reviews/${encodeURIComponent(reviewId)}`,
    { signal },
  );
  if (res.status >= 400 || !res.data?.review) {
    throw new ApiError(res.status, res.data?.error ?? `http_${res.status}`, res.data?.message);
  }
  return res.data.review;
}

export async function cancelPrReviewRun(
  owner: string,
  repo: string,
  prNumber: number,
  reviewId: string,
): Promise<void> {
  const res = await requestJson<{ ok?: boolean; error?: string; message?: string }>(
    `/api/prs/${encodeURIComponent(owner)}/${encodeURIComponent(repo)}/${prNumber}/reviews/${encodeURIComponent(reviewId)}/cancel`,
    { method: "POST" },
  );
  if (res.status >= 400) {
    throw new ApiError(res.status, res.data?.error ?? `http_${res.status}`, res.data?.message);
  }
}

export async function postPrCommentApi(
  owner: string,
  repo: string,
  prNumber: number,
  payload: {
    body: string;
    path?: string;
    line?: number;
    side?: "LEFT" | "RIGHT";
    headSha?: string;
    baseSha?: string;
    postAs?: "auto" | "user" | "bot";
    githubLogin?: string;
  },
): Promise<{
  ok: true;
  comment: import("./types").PrComment;
  postedAs: string;
}> {
  const res = await requestJson<{
    ok?: true;
    comment?: import("./types").PrComment;
    postedAs?: string;
    error?: string;
    message?: string;
  }>(`/api/prs/${encodeURIComponent(owner)}/${encodeURIComponent(repo)}/${prNumber}/comments`, {
    method: "POST",
    body: JSON.stringify(payload),
  });
  if (res.status >= 400 || !res.data?.comment) {
    throw new ApiError(res.status, res.data?.error ?? `http_${res.status}`, res.data?.message);
  }
  return {
    ok: true,
    comment: res.data.comment,
    postedAs: res.data.postedAs ?? "github",
  };
}

export async function submitPrGithubReviewApi(
  owner: string,
  repo: string,
  prNumber: number,
  payload: {
    event: "APPROVE" | "REQUEST_CHANGES" | "COMMENT";
    body?: string;
    reviewId?: string;
    includeFindingIds?: string[];
    postAs?: "auto" | "user" | "bot";
    githubLogin?: string;
  },
): Promise<{
  ok: true;
  githubReviewId: number;
  htmlUrl: string;
  postedAs: string;
  fallbackWithoutInline?: boolean;
}> {
  const res = await requestJson<{
    ok?: true;
    githubReviewId?: number;
    htmlUrl?: string;
    postedAs?: string;
    fallbackWithoutInline?: boolean;
    error?: string;
    message?: string;
  }>(`/api/prs/${encodeURIComponent(owner)}/${encodeURIComponent(repo)}/${prNumber}/github-review`, {
    method: "POST",
    body: JSON.stringify(payload),
  });
  if (res.status >= 400 || !res.data?.ok) {
    throw new ApiError(res.status, res.data?.error ?? `http_${res.status}`, res.data?.message);
  }
  return {
    ok: true,
    githubReviewId: res.data.githubReviewId ?? 0,
    htmlUrl: res.data.htmlUrl ?? "",
    postedAs: res.data.postedAs ?? "github",
    fallbackWithoutInline: res.data.fallbackWithoutInline,
  };
}

// ── Contributors & Review Quality Profiles API ───────────────────────────────

export async function fetchContributorsApi(
  params: {
    range?: import("./types").ContributorRange;
    repo?: string;
    q?: string;
    sort?: import("./types").ContributorSort;
    includeBots?: boolean;
  } = {},
  signal?: AbortSignal,
): Promise<import("./types").ContributorListResponse> {
  const qs = new URLSearchParams();
  if (params.range) qs.set("range", params.range);
  if (params.repo && params.repo !== "all") qs.set("repo", params.repo);
  if (params.q?.trim()) qs.set("q", params.q.trim());
  if (params.sort) qs.set("sort", params.sort);
  if (params.includeBots) qs.set("includeBots", "1");

  const suffix = qs.toString() ? `?${qs.toString()}` : "";
  const res = await requestJson<
    import("./types").ContributorListResponse | { error?: string; message?: string }
  >(`/api/contributors${suffix}`, { signal });
  if (res.status >= 400) {
    const err = res.data as { error?: string; message?: string } | null;
    throw new ApiError(res.status, err?.error ?? `http_${res.status}`, err?.message);
  }
  return res.data as import("./types").ContributorListResponse;
}

export async function fetchContributorProfileApi(
  login: string,
  params: {
    range?: import("./types").ContributorRange;
    repo?: string;
    state?: "all" | "open" | "merged" | "closed";
  } = {},
  signal?: AbortSignal,
): Promise<import("./types").ContributorProfileResponse> {
  const qs = new URLSearchParams();
  if (params.range) qs.set("range", params.range);
  if (params.repo && params.repo !== "all") qs.set("repo", params.repo);
  if (params.state && params.state !== "all") qs.set("state", params.state);

  const suffix = qs.toString() ? `?${qs.toString()}` : "";
  const res = await requestJson<
    import("./types").ContributorProfileResponse | { error?: string; message?: string }
  >(`/api/contributors/${encodeURIComponent(login)}${suffix}`, { signal });
  if (res.status >= 400) {
    const err = res.data as { error?: string; message?: string } | null;
    throw new ApiError(res.status, err?.error ?? `http_${res.status}`, err?.message);
  }
  return res.data as import("./types").ContributorProfileResponse;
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

export interface CreditRecipient {
  userId: string;
  email: string;
  orgs: { id: string; name: string }[];
}

export interface CreditGrant {
  userId: string;
  email: string;
  orgId: string;
  credits: number;
  reason: string;
  requestId: string;
}

export const lookupCloudAccount = (email: string): Promise<CreditRecipient> =>
  adminCall("/api/credits/lookup", { method: "POST", body: JSON.stringify({ email }) });

export const grantCloudCredits = (grant: CreditGrant): Promise<{ balance: number; replayed: boolean }> =>
  adminCall("/api/credits/grant", { method: "POST", body: JSON.stringify(grant) });

export interface SidebarSummary {
  issues: Pick<StatsResponse, "totalIssues" | "openIssues">;
  prs: Pick<import("./types").PullRequestsMetrics, "open" | "needsReview" | "blockingP0P1" | "reviewed">;
  pages: import("./types").AdminPageSummary[];
  total: number;
}

export const fetchSidebar = (signal: AbortSignal): Promise<SidebarSummary> =>
  adminCall("/api/sidebar", {}, signal);
