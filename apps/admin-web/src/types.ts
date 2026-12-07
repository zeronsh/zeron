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
      reason: "unauthenticated" | "forbidden";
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
