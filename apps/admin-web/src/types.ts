export type TimeRange = "1h" | "24h" | "7d" | "30d" | "all";
export type IssueStatusFilter = "open" | "resolved" | "ignored" | "all";
export type IssueStatus = "open" | "resolved" | "ignored";
export type IssueSort = "last_seen" | "events" | "users" | "first_seen";

export interface AdminUser {
  via: "workos" | "token";
  userId: string;
  email: string;
  name: string | null;
  /** Listed in ZERON_SUPERADMIN: may manage user accounts. */
  superadmin?: boolean;
}

export type AuthMeResponse =
  | {
      authenticated: true;
      user: AdminUser;
      dbConfigured: boolean;
    }
  | {
      authenticated: false;
      reason: "unauthenticated" | "forbidden" | "upstream_unavailable";
      email?: string;
      userId?: string;
      dbConfigured: boolean;
    };

export interface CountBucket {
  name: string;
  count: number;
}

export interface TrendPoint {
  bucket: number;
  count: number;
}

export interface StatsResponse {
  range: string;
  bucketMs: number;
  totalIssues: number;
  openIssues: number;
  fatalIssues: number;
  eventsInRange: number;
  affectedUsers: number;
  trend: TrendPoint[];
  byPlatform: CountBucket[];
  byVersion: CountBucket[];
  byKind: CountBucket[];
}

export interface ErrorIssue {
  id: string;
  fingerprint: string;
  title: string;
  kind: string;
  severity: string;
  source: string;
  status: IssueStatus;
  resolvedVersion: string | null;
  resolvedAt: number | null;
  resolvedBy: string | null;
  notes: string | null;
  firstSeen: number;
  lastSeen: number;
  eventCount: number;
  affectedUsers: number;
  lastVersion: string | null;
  lastPlatform: string | null;
  sampleMessage: string;
  sampleLocation: string | null;
  sampleStack: string | null;
}

export interface IssuesFacets {
  severities?: string[];
  kinds: string[];
  sources: string[];
  platforms: string[];
  versions: string[];
}

export interface IssuesListResponse {
  issues: ErrorIssue[];
  total: number;
  limit: number;
  offset: number;
  facets: IssuesFacets;
}

export interface BreadcrumbItem {
  ts?: number | string;
  time?: number | string;
  cat?: string;
  category?: string;
  level?: string;
  msg?: string;
  message?: string;
  data?: Record<string, unknown>;
  [key: string]: unknown;
}

export interface ErrorEvent {
  id: string;
  issueId: string;
  kind: string;
  severity: string;
  source: string;
  message: string;
  location: string | null;
  stack: string | null;
  appVersion: string | null;
  engineVersion: string | null;
  platform: string | null;
  arch: string | null;
  osVersion: string | null;
  screen: string | null;
  userId: string | null;
  userEmail: string | null;
  orgId: string | null;
  deviceId: string | null;
  installId: string | null;
  breadcrumbs: BreadcrumbItem[] | unknown;
  context: Record<string, unknown> | unknown;
  createdAt: number;
}

export interface AffectedUser {
  actorKey: string;
  userId: string | null;
  email: string | null;
  name: string | null;
  username: string | null;
  firstSeen: number;
  lastSeen: number;
  eventCount: number;
}

export interface IssueDetailResponse {
  issue: ErrorIssue;
  events: ErrorEvent[];
  breakdowns: {
    byVersion: CountBucket[];
    byPlatform: CountBucket[];
    byScreen: CountBucket[];
  };
  affectedUsers: AffectedUser[];
}

export interface IssueFilters {
  status: IssueStatusFilter;
  range: TimeRange;
  q: string;
  severity: string;
  source: string;
  kind: string;
  platform: string;
  version: string;
  user: string;
  sort: IssueSort;
  offset: number;
}

export type PageVisibility = "private" | "public";
export type PageVisibilityFilter = "all" | "private" | "public";
export type PageSort = "updated" | "created" | "title" | "versions";

export interface PageAuthorRef {
  userId: string;
  email: string;
  name: string | null;
}

export interface AdminPageSummary {
  id: string;
  slug: string;
  title: string;
  description: string | null;
  visibility: PageVisibility;
  createdBy: PageAuthorRef;
  updatedBy: PageAuthorRef;
  currentVersion: number;
  currentHash: string;
  currentSizeBytes: number;
  createdAt: number;
  updatedAt: number;
  adminUrl: string;
  publicUrl: string | null;
}

export interface AdminPageVersion {
  pageId: string;
  version: number;
  title: string;
  description: string | null;
  note: string | null;
  contentHash: string;
  sizeBytes: number;
  createdBy: PageAuthorRef;
  createdAt: number;
  isCurrent: boolean;
}

export interface AdminPageAuditEntry {
  id: string;
  pageId: string;
  version: number | null;
  action: string;
  actor: PageAuthorRef;
  detail: Record<string, unknown> | null;
  createdAt: number;
}

export interface PagesListResponse {
  pages: AdminPageSummary[];
  total: number;
  publicCount: number;
  privateCount: number;
  totalVersions: number;
  limit: number;
  offset: number;
  authors: { email: string; name: string | null; count: number }[];
}

export interface PageDetailResponse {
  page: AdminPageSummary;
  versions: AdminPageVersion[];
  audit: AdminPageAuditEntry[];
}

export interface PageFilters {
  q: string;
  visibility: PageVisibilityFilter;
  author: string;
  sort: PageSort;
  offset: number;
}

// ── Settings & Connections ───────────────────────────────────────────────────

export type BoatMachineClass = "small" | "default" | "large";
export type ReasoningEffort = "low" | "medium" | "high" | "xhigh" | "max" | "ultra";
export type ReviewDepth = "quick" | "full" | "deep";

export interface ReviewModelOption {
  id: string;
  label: string;
  description: string;
  defaultEffort: ReasoningEffort;
  efforts: ReasoningEffort[];
  isDefault?: boolean;
}

export interface AdminSettings {
  syncedRepos: string[];
  autoSyncEnabled: boolean;
  defaultModel: string;
  defaultReasoningEffort: ReasoningEffort;
  reviewDepth: ReviewDepth;
  enableSpecialists: boolean;
  enableBoatVm: boolean;
  boatMachine: BoatMachineClass;
  autoPostReviews: boolean;
  customInstructions: string;
  updatedBy: string | null;
  updatedAt: number;
}

export type ChatGptAuthMethod = "siwc" | "codex_oauth" | "codex_device" | "auth_json";

export interface ChatGptPoolAccountItem {
  id: string;
  status: "connected" | "needs_reconnect" | "error";
  email: string | null;
  label: string;
  accountId: string | null;
  plan: string | null;
  authMethod: ChatGptAuthMethod;
  ownerUserId: string;
  ownerEmail: string | null;
  isMine: boolean;
  enabled: boolean;
  hasRefreshToken: boolean;
  useCount: number;
  errorCount: number;
  lastUsedAt: number | null;
  rateLimitedUntil: number | null;
  expiresAt: number | null;
  lastRefreshAt: number | null;
  lastError: string | null;
  updatedAt: number;
}

export interface ChatGptPoolSummary {
  totalAccounts: number;
  activeAccounts: number;
  pausedAccounts: number;
  coolingDownAccounts: number;
  totalRequests: number;
  siwcWebConfigured: boolean;
  siwcCallbackUrl: string;
}

export interface ChatGptConnectionStatus {
  connected: boolean;
  status: "connected" | "needs_reconnect" | "error" | "disconnected";
  email: string | null;
  accountId: string | null;
  plan: string | null;
  expiresAt: number | null;
  lastRefreshAt: number | null;
  lastError: string | null;
  updatedAt: number | null;
  hasRefreshToken: boolean;
  accounts?: ChatGptPoolAccountItem[];
  poolSummary?: ChatGptPoolSummary;
  openaiApiKey: {
    configured: boolean;
    hint: string | null;
    updatedAt: number | null;
  };
}

export interface AdminGithubAccountItem {
  login: string;
  avatarUrl: string | null;
  kind: "device_oauth" | "pat";
  status: "connected" | "needs_reconnect" | "error";
  isDefault: boolean;
  expiresAt: number | null;
  updatedAt: number | null;
  lastError: string | null;
}

export interface AdminGithubConnectionStatus {
  connected: boolean;
  status: "connected" | "needs_reconnect" | "error" | "disconnected";
  kind: "device_oauth" | "pat" | null;
  login: string | null;
  avatarUrl: string | null;
  expiresAt: number | null;
  updatedAt: number | null;
  lastError: string | null;
  accounts?: AdminGithubAccountItem[];
}

export interface AdminEnvironmentInfo {
  origin: string;
  mcpUrl: string;
  webhookUrl: string;
  boatConfigured: boolean;
  boatApiBase: string;
  vaultConfigured: boolean;
  prReviewerConfigured: boolean;
  dbConfigured: boolean;
  authMode: string;
  adminAccessCount: number;
  webhookSecretConfigured: boolean;
}

export interface AdminSettingsResponse {
  settings: AdminSettings;
  models?: ReviewModelOption[];
  environment: AdminEnvironmentInfo;
  connections: {
    chatgpt: ChatGptConnectionStatus;
    github: AdminGithubConnectionStatus;
  };
}

export interface BotAppRepo {
  fullName: string;
  private: boolean;
  defaultBranch?: string;
  installationId: number;
  owner: string;
}

export interface PersonalGithubRepo {
  fullName: string;
  private: boolean;
  defaultBranch?: string;
  owner: string;
  accountLogin?: string;
  pushedAt?: number;
}

export interface BotAppReposResponse {
  configured: boolean;
  slug: string | null;
  installUrl: string | null;
  installations: {
    id: number;
    target: string;
    targetType: string;
    repositorySelection: string;
    repos: { fullName: string; private: boolean; defaultBranch?: string }[];
  }[];
  repos: BotAppRepo[];
  personalRepos?: PersonalGithubRepo[];
  githubLogin?: string | null;
  githubLogins?: string[];
}

// ── PR Review Dashboard & Harness ────────────────────────────────────────────

export type PrStateFilter = "open" | "merged" | "closed" | "all";
export type PrReviewFilter = "all" | "needs_review" | "reviewed" | "blocking";
export type PrSort = "updated" | "created" | "score_asc";

export interface PrFilters {
  repo: string;
  state: PrStateFilter;
  reviewFilter: PrReviewFilter;
  author: string;
  q: string;
  sort: PrSort;
  offset: number;
}

export interface SyncedPullRequest {
  repo: string;
  prNumber: number;
  githubId: number | null;
  title: string;
  body: string;
  state: "open" | "closed" | "merged";
  draft: boolean;
  authorLogin: string;
  authorAvatar: string | null;
  headRef: string;
  headSha: string;
  baseRef: string;
  baseSha: string;
  additions: number;
  deletions: number;
  changedFiles: number;
  labels: string[];
  reviewDecision: string | null;
  htmlUrl: string;
  latestReviewId: string | null;
  latestScore: number | null;
  latestGrade: string | null;
  openP0Count: number;
  openP1Count: number;
  openP2Count: number;
  totalReviewTokens: number;
  totalReviewCostUsd: number;
  reviewCount: number;
  createdAt: number;
  updatedAt: number;
  syncedAt: number;
}

export interface PullRequestsMetrics {
  open: number;
  needsReview: number;
  reviewed: number;
  blockingP0P1: number;
  activeRuns: number;
  avgScore: number | null;
  totalTokens: number;
  totalCostUsd: number;
  totalReviews: number;
}

export interface ReviewUsageSummary {
  inputTokens: number;
  cachedInputTokens: number;
  outputTokens: number;
  reasoningTokens: number;
  totalTokens: number;
  llmCalls: number;
  estimatedCostUsd: number;
}

export interface PullRequestsListResponse {
  items: SyncedPullRequest[];
  total: number;
  repos: string[];
  metrics: PullRequestsMetrics;
}

export interface PrFileSummary {
  filename: string;
  status: string;
  additions: number;
  deletions: number;
  patch?: string;
}

export type FindingSeverity = "P0" | "P1" | "P2" | "style";

export interface ReviewFinding {
  id: string;
  path: string;
  line: number;
  severity: FindingSeverity;
  category: string;
  title: string;
  impact: string;
  scenario: string;
  fix: string;
  suggestion?: string;
  evidence: string;
  verified: boolean;
  specialist?: string;
  reproStatus?: "reproduced" | "passed" | "errored";
  reproOutput?: string;
  alsoAt?: { path: string; line: number }[];
}

export interface DroppedFinding {
  id: string;
  path: string;
  line: number;
  severity: FindingSeverity;
  category: string;
  title: string;
  disproofBasis: string;
  reason: string;
}

export interface ResolvedFinding {
  priorId: string;
  title: string;
  status: "fixed" | "still_open" | "withdrawn";
  note: string;
}

export interface ReviewStepEntry {
  ts: number;
  stage: string;
  message: string;
  detail?: string;
}

export interface BoatVmLogEntry {
  ts: number;
  command: string;
  reason: string;
  exitCode: number | null;
  durationMs: number;
  timedOut: boolean;
  stdout: string;
  stderr: string;
}

export type SpecialistKind = "concurrency" | "security" | "performance" | "infra" | "cross-app";

export interface BenchmarkVerificationSummary {
  status: "verified" | "discrepancy" | "unverified" | "not_applicable";
  claims: string[];
  command?: string;
  summary: string;
}

export interface RebaseCarryInfo {
  fromReviewId: string;
  fromHeadSha: string;
  toHeadSha: string;
  matchedCommits: number;
  diffPatchId: string;
  verifiedAt: number;
}

export interface ReviewCoverage {
  requestedMode: ReviewDepth;
  effectiveMode: ReviewDepth;
  autoEscalated: boolean;
  escalationReasons: string[];
  triggeredSpecialists: SpecialistKind[];
  specialistsRun: SpecialistKind[];
  skippedSpecialists: SpecialistKind[];
  verifierRan: boolean;
  gradeCappedFrom?: string;
  gradeCapReason?: string;
  benchmarkVerification?: BenchmarkVerificationSummary;
  rebaseCarry?: RebaseCarryInfo;
}

export interface CommitPatchFingerprint {
  sha: string;
  patchId: string;
  subject: string;
  fileCount: number;
}

export interface PrReviewRun {
  id: string;
  repo: string;
  prNumber: number;
  headSha: string;
  baseSha: string;
  status: "queued" | "running" | "completed" | "failed" | "canceled";
  stage: string;
  mode: ReviewDepth;
  focus: string | null;
  model: string;
  provider: string;
  riskTier: string | null;
  specialists: string[];
  coverage?: ReviewCoverage | null;
  diffPatchId?: string | null;
  commitPatchIds?: CommitPatchFingerprint[];
  carriedFromReviewId?: string | null;
  carriedFromHeadSha?: string | null;
  useBoatVm: boolean;
  boatSandboxId: string | null;
  boatVmStatus: string | null;
  boatLogs: BoatVmLogEntry[];
  summary: string | null;
  prImpact: string | null;
  score: number | null;
  grade: string | null;
  penalty: number | null;
  findings: ReviewFinding[];
  droppedFindings: DroppedFinding[];
  resolved: ResolvedFinding[];
  steps: ReviewStepEntry[];
  usage?: ReviewUsageSummary;
  errorMessage: string | null;
  triggeredByUserId: string;
  triggeredByEmail: string;
  postedToGithubAt: number | null;
  postedReviewId: string | null;
  postedBy: string | null;
  createdAt: number;
  startedAt: number | null;
  completedAt: number | null;
}

export interface PrComment {
  id: string;
  repo: string;
  prNumber: number;
  githubCommentId: number | null;
  kind: "issue" | "inline" | "review";
  authorLogin: string;
  authorAvatar: string | null;
  body: string;
  path: string | null;
  line: number | null;
  reviewState: string | null;
  htmlUrl: string | null;
  postedViaAdmin: boolean;
  createdAt: number;
  updatedAt: number;
}

export interface PullRequestDetailResponse {
  pr: SyncedPullRequest;
  files: PrFileSummary[];
  reviews: PrReviewRun[];
  comments: PrComment[];
  connections?: {
    chatgpt: ChatGptConnectionStatus;
    github: AdminGithubConnectionStatus;
    boatConfigured: boolean;
  };
}

// ── Contributor Profiles & Review Quality Leaderboard ────────────────────────

export type ContributorRange = "7d" | "30d" | "90d" | "all";
export type ContributorSort = "merged" | "total" | "score" | "reviewed" | "cost" | "recent";

export interface ContributorGradeCounts {
  aPlus: number;
  a: number;
  b: number;
  c: number;
  d: number;
  f: number;
}

export interface ContributorRepoBreakdown {
  repo: string;
  totalPrs: number;
  mergedPrs: number;
  openPrs: number;
  reviewedPrs: number;
  avgScore: number | null;
  avgGrade: string | null;
}

export interface ContributorWeeklyBucket {
  weekStart: number;
  merged: number;
  total: number;
}

export interface ContributorSummary {
  login: string;
  avatarUrl: string | null;
  isBot: boolean;
  totalPrs: number;
  mergedPrs: number;
  openPrs: number;
  closedUnmergedPrs: number;
  draftPrs: number;
  mergeRate: number | null;
  closedMergeRate: number | null;
  reviewedPrs: number;
  totalReviews: number;
  avgScore: number | null;
  avgGrade: string | null;
  cleanPrs: number;
  cleanRate: number | null;
  gradeCounts: ContributorGradeCounts;
  findings: {
    p0: number;
    p1: number;
    p2: number;
    total: number;
  };
  totalAdditions: number;
  totalDeletions: number;
  avgPrSize: number;
  totalTokens: number;
  totalCostUsd: number;
  costPerPr: number | null;
  repos: ContributorRepoBreakdown[];
  weeklyTrend: ContributorWeeklyBucket[];
  activeDays: number;
  streakDays: number;
  bestStreakDays: number;
  lastActiveAt: number;
}

export interface ContributorListResponse {
  items: ContributorSummary[];
  summary: {
    totalContributors: number;
    totalPrs: number;
    mergedPrs: number;
    openPrs: number;
    closedUnmergedPrs: number;
    reviewedPrs: number;
    mergeRate: number | null;
    avgScore: number | null;
    avgGrade: string | null;
    cleanRate: number | null;
    gradeCounts: ContributorGradeCounts;
    findings: {
      p0: number;
      p1: number;
      p2: number;
      total: number;
    };
    totalTokens: number;
    totalCostUsd: number;
    costPerPr: number | null;
  };
  repos: string[];
  range: ContributorRange;
  includeBots: boolean;
}

export interface ContributorScorePoint {
  repo: string;
  prNumber: number;
  title: string;
  score: number;
  grade: string;
  state: "open" | "closed" | "merged";
  p0: number;
  p1: number;
  p2: number;
  costUsd: number;
  createdAt: number;
  updatedAt: number;
}

export interface ContributorRecentFinding {
  repo: string;
  prNumber: number;
  prTitle: string;
  severity: string;
  category: string;
  title: string;
  path: string;
  line: number;
  createdAt: number;
}

export interface ContributorProfileResponse {
  profile: ContributorSummary;
  prs: SyncedPullRequest[];
  scoreHistory: ContributorScorePoint[];
  recentFindings: ContributorRecentFinding[];
  repos: string[];
  range: ContributorRange;
}

export interface AccountDeletion {
  id: string;
  userId: string;
  source: "self" | "admin" | "workos";
  requestedBy: string;
  requestedAt: number;
  status: "running" | "done" | "failed";
  finishedAt: number | null;
  report: Record<string, number> | null;
  error: string | null;
  workflow: string | null;
}

export interface UserLookupOrg {
  id: string;
  name: string;
  role: string | null;
  soleMember: boolean;
  lastAdmin: boolean;
}

export interface UserLookupResponse {
  user: { id: string; email: string | null; name: string | null; createdAt: string | null };
  inWorkOs: boolean;
  orgs: UserLookupOrg[];
  usernames: string[];
  inventory: { orgs: number; chats: number; devices: number };
  deletions: AccountDeletion[];
}

export interface DeleteUserResponse {
  ok: true;
  deletionId: string | null;
  alreadyRunning: boolean;
  deletedOrgs: string[];
}
