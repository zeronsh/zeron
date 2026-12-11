import { authenticate } from "./auth";
import type { Env } from "./env";
import { readCapped } from "./read-capped";

const USER_DIRECTORY_DO_NAME = "users1";

export const ERROR_KINDS = [
  "panic",
  "native_crash",
  "luau_error",
  "zgx_issue",
  "zgx_degraded",
  "ui_error",
  "engine_panic",
  "engine_error",
  "mobile_crash",
  "worker_error",
  "other"
] as const;
export type ErrorKind = (typeof ERROR_KINDS)[number];

export const ERROR_SEVERITIES = ["fatal", "error", "warning"] as const;
export type ErrorSeverity = (typeof ERROR_SEVERITIES)[number];

export const ERROR_SOURCES = ["desktop", "engine", "ios", "android", "cloud", "edge", "cli", "other"] as const;
export type ErrorSource = (typeof ERROR_SOURCES)[number];

export const ISSUE_STATUSES = ["open", "resolved", "ignored"] as const;
export type IssueStatus = (typeof ISSUE_STATUSES)[number];

export interface Breadcrumb {
  readonly at?: number;
  readonly category: string;
  readonly message: string;
}

export interface IncomingErrorEvent {
  readonly kind?: unknown;
  readonly severity?: unknown;
  readonly source?: unknown;
  readonly message?: unknown;
  readonly location?: unknown;
  readonly stack?: unknown;
  readonly appVersion?: unknown;
  readonly app_version?: unknown;
  readonly engineVersion?: unknown;
  readonly engine_version?: unknown;
  readonly platform?: unknown;
  readonly arch?: unknown;
  readonly osVersion?: unknown;
  readonly os_version?: unknown;
  readonly screen?: unknown;
  readonly deviceId?: unknown;
  readonly device_id?: unknown;
  readonly installId?: unknown;
  readonly install_id?: unknown;
  readonly breadcrumbs?: unknown;
  readonly context?: unknown;
  readonly createdAt?: unknown;
  readonly created_at?: unknown;
  readonly fingerprint?: unknown;
}

export interface NormalizedErrorEvent {
  readonly id: string;
  readonly issueId: string;
  readonly fingerprint: string;
  readonly title: string;
  readonly kind: ErrorKind;
  readonly severity: ErrorSeverity;
  readonly source: ErrorSource;
  readonly message: string;
  readonly location: string | null;
  readonly stack: string | null;
  readonly appVersion: string | null;
  readonly engineVersion: string | null;
  readonly platform: string | null;
  readonly arch: string | null;
  readonly osVersion: string | null;
  readonly screen: string | null;
  readonly userId: string | null;
  readonly userEmail: string | null;
  readonly orgId: string | null;
  readonly deviceId: string | null;
  readonly installId: string | null;
  readonly breadcrumbsJson: string | null;
  readonly contextJson: string | null;
  readonly createdAt: number;
}

const MAX_INGEST_BODY_BYTES = 128 * 1024;
const MAX_BATCH_EVENTS = 20;
const MAX_MESSAGE_LEN = 4_000;
const MAX_STACK_LEN = 16_000;
const MAX_LOCATION_LEN = 500;
const MAX_SHORT_LEN = 128;
const MAX_CONTEXT_JSON_LEN = 4_000;
const MAX_BREADCRUMBS = 40;
const DEFAULT_RETENTION_DAYS = 90;
const MAX_CLOCK_SKEW_MS = 24 * 60 * 60 * 1000;
const MAX_AGE_BACKDATE_MS = 30 * 24 * 60 * 60 * 1000;

const KIND_SET = new Set<string>(ERROR_KINDS);
const SEVERITY_SET = new Set<string>(ERROR_SEVERITIES);
const SOURCE_SET = new Set<string>(ERROR_SOURCES);

const json = (value: unknown, status = 200, extra: Record<string, string> = {}): Response =>
  new Response(JSON.stringify(value), {
    status,
    headers: { "content-type": "application/json", "cache-control": "no-store", ...extra }
  });

const clampStr = (value: unknown, max: number): string | null => {
  if (typeof value !== "string") return null;
  const trimmed = value.trim();
  if (!trimmed) return null;
  return trimmed.length > max ? trimmed.slice(0, max) : trimmed;
};

export const scrubText = (input: string): string =>
  input
    .replace(/\/Users\/[^/\s"'`<>]+/g, "/Users/<redacted>")
    .replace(/\/home\/[^/\s"'`<>]+/g, "/home/<redacted>")
    .replace(/([A-Za-z]:\\Users\\)[^\\\s"'`<>]+/g, "$1<redacted>")
    .replace(/\b(Bearer\s+)[A-Za-z0-9._~+/=-]{12,}/gi, "$1<redacted>")
    .replace(/\b(sk_(?:live|test)_[A-Za-z0-9]{12,}|gh[pousr]_[A-Za-z0-9]{12,}|eyJ[A-Za-z0-9_-]{16,}\.[A-Za-z0-9_-]{16,}\.[A-Za-z0-9_-]{10,})\b/g, "<redacted>");

const UUID_RE = /[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}/gi;
const SUBAGENT_UUID_RE =
  /[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}(?:--sub--[A-Za-z0-9_-]+)+/gi;
const STILL_MOVING_NODES_RE = /\(still moving:[ \t]*@\d+(?:[ \t]+@\d+)*[ \t]*\)/gi;
const LOADED_PLUGIN_HASH_RE =
  /((?:^|[/\\])\.loaded[/\\][^/\\\s:"'`<>]+[/\\])[0-9a-f]{8,64}(?=[/\\:\s"'`<>)]|$)/gi;

/** Normalize volatile tokens (UUIDs, subagent chat IDs, hex pointers,
 * timestamps, Cloudflare reference ids, plugin snapshot hashes, layout node
 * lists, large ints, temp paths) so recurring instances of the same crash
 * group into one issue. */
export const normalizeMessageForFingerprint = (message: string): string => {
  const firstLine = message.split(/\r?\n/, 1)[0] ?? "";
  return firstLine
    .replace(/;\s*reference\s*=\s*[A-Za-z0-9_-]+(?:\.[A-Za-z0-9_-]+)*/gi, "; reference = <ref>")
    .replace(STILL_MOVING_NODES_RE, "(still moving: <nodes>)")
    .replace(LOADED_PLUGIN_HASH_RE, "$1<hash>")
    .replace(SUBAGENT_UUID_RE, "<uuid>")
    .replace(UUID_RE, "<uuid>")
    .replace(/\b0x[0-9a-f]+\b/gi, "<hex>")
    .replace(/\b\d{4}-\d{2}-\d{2}[T ]\d{2}:\d{2}:\d{2}(?:\.\d+)?Z?\b/g, "<ts>")
    .replace(/\/(?:tmp|var\/folders)\/[^\s:,)"']+/g, "<tmp>")
    .replace(/\b\d{5,}\b/g, "<n>")
    .replace(/\s+/g, " ")
    .trim()
    .slice(0, 240);
};

/** Ordered single-match route templates so dynamic path parameters normalize
 * cleanly without a later generic pattern clobbering literal segments (e.g.
 * `/blob/:id/attachments/:uploadId`). */
const ROUTE_PATTERNS: ReadonlyArray<readonly [RegExp, string]> = [
  [/^\/org\/[^/]+\/device\/cloud-[^/]+(\/.*)?$/, "/org/:orgId/device/cloud-:id$1"],
  [/^\/org\/[^/]+\/device\/[^/]+(\/.*)?$/, "/org/:orgId/device/:id$1"],
  [/^\/org\/[^/]+(\/.*)?$/, "/org/:orgId$1"],
  [/^\/device\/cloud-[^/]+(\/.*)?$/, "/device/cloud-:id$1"],
  [/^\/device\/[^/]+(\/.*)?$/, "/device/:id$1"],
  [/^\/preview\/[^/]+\/ws$/, "/preview/:orgId/ws"],
  [/^\/preview\/[^/]+(\/.*)?$/, "/preview/:orgId$1"],
  [/^\/plugin-keys\/[^/]+$/, "/plugin-keys/:key"],
  [/^\/plugin-keys$/, "/plugin-keys"],
  [/^\/(chat2|session)\/[^/]+(\/.*)?$/, "/$1/:id$2"],
  [/^\/(tail|stats|diff|snapshot|append)\/[^/]+(\/.*)?$/, "/$1/:id$2"],
  [/^\/(workspace|registry)\/[^/]+(\/.*)?$/, "/$1/:orgId$2"],
  [/^\/cloud\/[^/]+\/sessions\/[^/]+(\/.*)?$/, "/cloud/:orgId/sessions/:id$1"],
  [/^\/cloud\/[^/]+(\/.*)?$/, "/cloud/:orgId$1"],
  [/^\/vault\/[^/]+\/devices\/[^/]+(\/.*)?$/, "/vault/:orgId/devices/:id$1"],
  [/^\/vault\/[^/]+(\/.*)?$/, "/vault/:orgId$1"],
  [/^\/blob\/[^/]+\/attachments\/[^/]+$/, "/blob/:id/attachments/:uploadId"],
  [/^\/blob\/[^/]+\/[^/]+$/, "/blob/:id/:partId"],
  [/^\/attachments\/[^/]+$/, "/attachments/:id"],
  [/^\/auth\/me\/images\/[^/]+$/, "/auth/me/images/:key"],
  [/^\/auth\/avatars\/[^/]+$/, "/auth/avatars/:key"],
  [/^\/auth\/invitations\/[^/]+(\/.*)?$/, "/auth/invitations/:id$1"],
  [/^\/auth\/orgs\/[^/]+\/(members|invitations)\/[^/]+(\/.*)?$/, "/auth/orgs/:orgId/$1/:id$2"],
  [/^\/auth\/orgs\/[^/]+(\/.*)?$/, "/auth/orgs/:orgId$1"],
  [/^\/(cards|c)\/[^/]+(\/.*)?$/, "/$1/:username$2"],
  [/^\/(?:@|%40)[^/]+(\/.*)?$/i, "/@:username$1"]
];

/** Normalize dynamic route parameters and UUIDs in an HTTP request path so
 * errors on `/device/cloud-<uuid>/status`, `/preview/<orgId>/ws`, etc. group
 * into a single issue per route template. */
export const normalizeRoutePathForFingerprint = (path: string): string => {
  const clean = path.split(/[?#]/, 1)[0] ?? "";
  const segments = clean.split("/").filter(Boolean);
  const canonical = segments.length === 0 ? "/" : `/${segments.join("/")}`;
  for (const [pattern, replacement] of ROUTE_PATTERNS) {
    if (pattern.test(canonical)) {
      return canonical.replace(pattern, replacement).replace(SUBAGENT_UUID_RE, "<uuid>").replace(UUID_RE, "<uuid>");
    }
  }
  return canonical.replace(SUBAGENT_UUID_RE, "<uuid>").replace(UUID_RE, "<uuid>");
};

/** Normalize a source frame or HTTP route location for issue fingerprinting. */
export const normalizeLocationForFingerprint = (location: string): string => {
  const trimmed = location.trim();
  if (!trimmed) return "";
  const methodPath = trimmed.match(/^(GET|POST|PUT|PATCH|DELETE|HEAD|OPTIONS)\s+(\/\S*)$/i);
  if (methodPath) {
    return `${methodPath[1]!.toUpperCase()} ${normalizeRoutePathForFingerprint(methodPath[2]!)}`;
  }
  const loadedIdx = trimmed.search(/(?:^|[/\\])\.loaded[/\\]/i);
  if (loadedIdx !== -1) {
    const fromLoaded = trimmed.slice(loadedIdx).replace(/^[/\\]+/, "").replace(/\\/g, "/");
    return fromLoaded
      .replace(LOADED_PLUGIN_HASH_RE, "$1<hash>")
      .replace(/:\d+:\d+$/, (m) => m.replace(/:\d+$/, ""))
      .replace(SUBAGENT_UUID_RE, "<uuid>")
      .replace(UUID_RE, "<uuid>")
      .trim();
  }
  const looksLikeSourceFrame =
    /^.*\/(apps|crates|ui|edge)\//.test(trimmed) ||
    /\.(?:rs|luau|[cm]?[jt]sx?)(?::\d+(?::\d+)?)?$/.test(trimmed);
  if (!looksLikeSourceFrame && /^\/\S*$/.test(trimmed)) {
    return normalizeRoutePathForFingerprint(trimmed);
  }
  return trimmed
    .replace(/^.*\/(apps|crates|ui|edge)\//, "$1/")
    .replace(/:\d+:\d+$/, (m) => m.replace(/:\d+$/, ""))
    .replace(SUBAGENT_UUID_RE, "<uuid>")
    .replace(UUID_RE, "<uuid>")
    .trim();
};

/** True ONLY for known Cloudflare Durable Object runtime disconnect,
 * storage-reset, and deploy-time code-update reset errors. Explicitly excludes
 * `overloaded` errors (which Cloudflare documents must NOT be retried). Must
 * only be consulted at a Durable Object call boundary (never as a blanket
 * top-level router catch). */
export const isTransientDurableObjectError = (err: unknown): boolean => {
  if (isOverloadedDurableObjectError(err)) {
    return false;
  }
  const raw = err instanceof Error ? err.message : typeof err === "string" ? err : "";
  const msg = raw.trim();
  if (!msg) return false;
  return (
    /^Network connection lost\.?$/i.test(msg) ||
    /^Durable Object reset because its code was updated\.?$/i.test(msg) ||
    /^The Durable Object's code has been updated\b/i.test(msg) ||
    /^Cannot resolve Durable Object due to transient issue\.?$/i.test(msg) ||
    /^Internal error (?:in|while starting up) Durable Object storage caused object to be reset\b/i.test(msg) ||
    /^Connection closed: this Durable Object instance is no longer active\b/i.test(msg)
  );
};

/** Tagged error thrown strictly at a Durable Object call boundary when a
 * Cloudflare DO overload error occurs (either per-DO or account-level DO load
 * shedding). Never retried; always returns 503 with `Retry-After`. */
export const isOverloadedDurableObjectError = (err: unknown): boolean => {
  if (err && typeof err === "object" && (err as { overloaded?: unknown }).overloaded === true) {
    return true;
  }
  const raw = err instanceof Error ? err.message : typeof err === "string" ? err : "";
  return /Durable Object is overloaded/i.test(raw) || /too much load on Durable Objects/i.test(raw);
};

const CLOUDFLARE_INTERNAL_DO_ERROR_RE = /^internal error;\s*reference\s*=\s*[a-z0-9]{12,64}$/i;

/** True ONLY for Cloudflare's opaque platform internal error
 * (`internal error; reference = <alnum>`) observed at a Durable Object call
 * boundary when NOT flagged as overloaded. Never matches generic JS `Error`s. */
export const isCloudflareInternalDurableObjectError = (err: unknown): boolean => {
  if (isOverloadedDurableObjectError(err)) {
    return false;
  }
  const raw = err instanceof Error ? err.message : typeof err === "string" ? err : "";
  return CLOUDFLARE_INTERNAL_DO_ERROR_RE.test(raw.trim());
};

export const isExplicitlyNonRetryableDurableObjectError = (err: unknown): boolean =>
  Boolean(err && typeof err === "object" && (err as { retryable?: unknown }).retryable === false);

export class OverloadedDurableObjectError extends Error {
  override readonly cause: unknown;

  constructor(cause: unknown) {
    const msg = cause instanceof Error ? cause.message : String(cause);
    super(msg);
    this.name = "OverloadedDurableObjectError";
    this.cause = cause;
    if (cause instanceof Error && cause.stack) {
      this.stack = cause.stack;
    }
  }
}

export class CloudflareInternalDurableObjectError extends Error {
  readonly safeToRetry: boolean;
  readonly afterRetry: boolean;
  override readonly cause: unknown;

  constructor(cause: unknown, opts: { safeToRetry: boolean; afterRetry: boolean }) {
    const msg = cause instanceof Error ? cause.message : String(cause);
    super(msg);
    this.name = "CloudflareInternalDurableObjectError";
    this.safeToRetry = opts.safeToRetry;
    this.afterRetry = opts.afterRetry;
    this.cause = cause;
    if (cause instanceof Error && cause.stack) {
      this.stack = cause.stack;
    }
  }
}

export class TransientDurableObjectError extends Error {
  readonly safeToRetry: boolean;
  readonly afterRetry: boolean;
  override readonly cause: unknown;

  constructor(cause: unknown, opts: { safeToRetry: boolean; afterRetry: boolean }) {
    const msg = cause instanceof Error ? cause.message : String(cause);
    super(msg);
    this.name = "TransientDurableObjectError";
    this.safeToRetry = opts.safeToRetry;
    this.afterRetry = opts.afterRetry;
    this.cause = cause;
    if (cause instanceof Error && cause.stack) {
      this.stack = cause.stack;
    }
  }
}

const LOADED_FRAME_EXT_RE = /\.(?:luau|[cm]?[jt]sx?):\d+/gi;
const LUAU_FRAME_EXT_RE = /\.luau:\d+/g;
const LOADED_TOKEN_STOP = new Set([" ", "\t", "\"", "'", "`", "<", ">", ":"]);
const LUAU_PATH_CHAR_RE = /^[A-Za-z0-9_./\\-]$/;

/** Linear-time extractor for `.loaded/<plugin>/<hash>/...:<line>` frames:
 * locates each source extension + line suffix first, then scans backward once
 * (stopping at delimiters including `:`) so malformed lines with repeated
 * `.loaded` markers never backtrack super-linearly. */
const extractLoadedFrame = (line: string): string | null => {
  LOADED_FRAME_EXT_RE.lastIndex = 0;
  for (let match = LOADED_FRAME_EXT_RE.exec(line); match; match = LOADED_FRAME_EXT_RE.exec(line)) {
    const extStart = match.index;
    const end = extStart + match[0].length;
    let start = extStart;
    while (start > 0 && !LOADED_TOKEN_STOP.has(line[start - 1]!)) {
      start--;
    }
    const prefixLower = line.slice(start, extStart).toLowerCase();
    const slashIdx = prefixLower.lastIndexOf(".loaded/");
    const backslashIdx = prefixLower.lastIndexOf(".loaded\\");
    const markerIdx = Math.max(slashIdx, backslashIdx);
    if (markerIdx !== -1 && markerIdx + 8 < extStart - start) {
      return line.slice(start + markerIdx, end);
    }
  }
  return null;
};

/** Linear-time extractor for `<path>.luau:<line>` frames. */
const extractLuauFrame = (line: string): string | null => {
  LUAU_FRAME_EXT_RE.lastIndex = 0;
  for (let match = LUAU_FRAME_EXT_RE.exec(line); match; match = LUAU_FRAME_EXT_RE.exec(line)) {
    const extStart = match.index;
    const end = extStart + match[0].length;
    let start = extStart;
    while (start > 0 && LUAU_PATH_CHAR_RE.test(line[start - 1]!)) {
      start--;
    }
    if (start < extStart) {
      return line.slice(start, end);
    }
  }
  return null;
};

/** Extract the first meaningful application frame from a Rust or Luau stack trace
 * when no explicit `location` was supplied. */
export const primaryLocationFromStack = (stack: string | null): string | null => {
  if (!stack) return null;
  for (const rawLine of stack.split(/\r?\n/)) {
    const line = rawLine.trim();
    if (!line) continue;
    const rustAt = line.match(/\bat\s+((?:apps|crates|src)\/[^\s:]+\.rs:\d+)/);
    if (rustAt) return rustAt[1]!;
    const zgxAt = line.match(/(crates\/zgx[^/\s]*\/src\/[^\s:]+\.rs:\d+)/);
    if (zgxAt) return zgxAt[1]!;
    const loadedAt = extractLoadedFrame(line);
    if (loadedAt) return loadedAt;
    const luauAt = extractLuauFrame(line);
    if (luauAt) return luauAt;
    const jsAt = line.match(/\bat\s+(?:[^(]+\()?(?:file:\/\/\/[^\s)]*\/)?([A-Za-z0-9_./-]+\.(?:[cm]?[jt]sx?):\d+)/);
    if (jsAt) return jsAt[1]!;
  }
  return null;
};

const sha256Hex = async (text: string): Promise<string> => {
  const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(text));
  return [...new Uint8Array(digest)].map((b) => b.toString(16).padStart(2, "0")).join("");
};

export const computeFingerprint = (kind: ErrorKind, source: ErrorSource, message: string, location: string | null): string => {
  const normMsg = normalizeMessageForFingerprint(message);
  const normLoc = location ? normalizeLocationForFingerprint(location) : "";
  return `${kind}|${source}|${normLoc}|${normMsg}`;
};

export const issueIdFromFingerprint = async (fingerprint: string): Promise<string> =>
  `err_${(await sha256Hex(fingerprint)).slice(0, 16)}`;

export const buildFtsQuery = (raw: string): string | null => {
  const tokens = raw
    .trim()
    .split(/\s+/)
    .map((token) => token.replace(/["*]/g, "").trim())
    .filter((token) => token.length > 0)
    .slice(0, 12);
  if (tokens.length === 0) return null;
  return tokens.map((token) => `"${token}"*`).join(" AND ");
};

const normalizeBreadcrumbs = (raw: unknown): string | null => {
  if (!Array.isArray(raw)) return null;
  const out: Breadcrumb[] = [];
  for (const item of raw.slice(-MAX_BREADCRUMBS)) {
    if (!item || typeof item !== "object") continue;
    const obj = item as Record<string, unknown>;
    const category = clampStr(obj.category, 64) ?? "app";
    const message = clampStr(obj.message, 400);
    if (!message) continue;
    const at = typeof obj.at === "number" && Number.isFinite(obj.at) ? Math.floor(obj.at) : undefined;
    out.push({ ...(at !== undefined ? { at } : {}), category, message: scrubText(message) });
  }
  return out.length > 0 ? JSON.stringify(out) : null;
};

const normalizeContext = (raw: unknown): string | null => {
  if (raw === undefined || raw === null) return null;
  if (typeof raw !== "object" || Array.isArray(raw)) return null;
  let serialized: string;
  try {
    serialized = JSON.stringify(raw);
  } catch {
    return null;
  }
  if (!serialized || serialized === "{}") return null;
  const scrubbed = scrubText(serialized);
  if (scrubbed.length <= MAX_CONTEXT_JSON_LEN) return scrubbed;
  return JSON.stringify({ _truncated: true, preview: scrubbed.slice(0, MAX_CONTEXT_JSON_LEN - 64) });
};

const resolveTimestamp = (raw: unknown, nowMs: number): number => {
  let ts = nowMs;
  if (typeof raw === "number" && Number.isFinite(raw)) {
    ts = raw < 10_000_000_000 ? Math.floor(raw * 1000) : Math.floor(raw);
  } else if (typeof raw === "string") {
    const parsed = Date.parse(raw);
    if (Number.isFinite(parsed)) ts = parsed;
  }
  if (ts > nowMs + MAX_CLOCK_SKEW_MS) return nowMs;
  if (ts < nowMs - MAX_AGE_BACKDATE_MS) return nowMs;
  return ts;
};

export const normalizeEvent = async (
  raw: IncomingErrorEvent,
  identity: { userId: string | null; userEmail: string | null; orgId: string | null; runnerDeviceId: string | null },
  nowMs: number
): Promise<NormalizedErrorEvent | undefined> => {
  const rawMessage = clampStr(raw.message, MAX_MESSAGE_LEN);
  if (!rawMessage) return undefined;
  const message = scrubText(rawMessage);
  const rawKind = typeof raw.kind === "string" ? raw.kind.trim().toLowerCase() : "other";
  const kind: ErrorKind = KIND_SET.has(rawKind) ? (rawKind as ErrorKind) : "other";
  const rawSeverity = typeof raw.severity === "string" ? raw.severity.trim().toLowerCase() : "";
  const severity: ErrorSeverity = SEVERITY_SET.has(rawSeverity)
    ? (rawSeverity as ErrorSeverity)
    : kind === "zgx_degraded"
      ? "warning"
      : kind === "engine_panic" || kind === "mobile_crash" || kind === "native_crash"
        ? "fatal"
        : "error";
  const rawSource = typeof raw.source === "string" ? raw.source.trim().toLowerCase() : "desktop";
  const source: ErrorSource = SOURCE_SET.has(rawSource) ? (rawSource as ErrorSource) : "other";

  const rawStack = clampStr(raw.stack, MAX_STACK_LEN);
  const stack = rawStack ? scrubText(rawStack) : null;
  const rawLocation = clampStr(raw.location, MAX_LOCATION_LEN);
  const location = rawLocation ? scrubText(rawLocation) : primaryLocationFromStack(stack);

  const customFp = clampStr(raw.fingerprint, 256);
  const fingerprint = customFp ? `${kind}|${source}|${customFp}` : computeFingerprint(kind, source, message, location);
  const issueId = await issueIdFromFingerprint(fingerprint);
  const title = (message.split(/\r?\n/, 1)[0] ?? message).trim().slice(0, 240) || kind;

  const appVersion = clampStr(raw.appVersion ?? raw.app_version, MAX_SHORT_LEN);
  const engineVersion = clampStr(raw.engineVersion ?? raw.engine_version, MAX_SHORT_LEN);
  const platform = clampStr(raw.platform, 64)?.toLowerCase() ?? null;
  const arch = clampStr(raw.arch, 64)?.toLowerCase() ?? null;
  const osVersion = clampStr(raw.osVersion ?? raw.os_version, MAX_SHORT_LEN);
  const screen = clampStr(raw.screen, MAX_SHORT_LEN);
  const deviceId = identity.runnerDeviceId ?? clampStr(raw.deviceId ?? raw.device_id, MAX_SHORT_LEN);
  const installId = clampStr(raw.installId ?? raw.install_id, MAX_SHORT_LEN);

  return {
    id: `ev_${crypto.randomUUID().replace(/-/g, "")}`,
    issueId,
    fingerprint,
    title,
    kind,
    severity,
    source,
    message,
    location,
    stack,
    appVersion,
    engineVersion,
    platform,
    arch,
    osVersion,
    screen,
    userId: identity.userId,
    userEmail: identity.userEmail,
    orgId: identity.orgId,
    deviceId,
    installId,
    breadcrumbsJson: normalizeBreadcrumbs(raw.breadcrumbs),
    contextJson: normalizeContext(raw.context),
    createdAt: resolveTimestamp(raw.createdAt ?? raw.created_at, nowMs)
  };
};

export const recordErrorEvents = async (db: D1Database, events: readonly NormalizedErrorEvent[]): Promise<void> => {
  if (events.length === 0) return;
  const statements: D1PreparedStatement[] = [];
  for (const ev of events) {
    statements.push(
      db
        .prepare(
          `INSERT INTO error_issues (
             id, fingerprint, title, kind, severity, source, status,
             first_seen, last_seen, event_count, affected_users,
             last_version, last_platform, sample_message, sample_location, sample_stack
           ) VALUES (?, ?, ?, ?, ?, ?, 'open', ?, ?, 1, 0, ?, ?, ?, ?, ?)
           ON CONFLICT(fingerprint) DO UPDATE SET
             last_seen = MAX(error_issues.last_seen, excluded.last_seen),
             first_seen = MIN(error_issues.first_seen, excluded.first_seen),
             event_count = error_issues.event_count + 1,
             severity = CASE
               WHEN excluded.severity = 'fatal' OR error_issues.severity = 'fatal' THEN 'fatal'
               WHEN excluded.severity = 'error' OR error_issues.severity = 'error' THEN 'error'
               ELSE 'warning'
             END,
             last_version = COALESCE(excluded.last_version, error_issues.last_version),
             last_platform = COALESCE(excluded.last_platform, error_issues.last_platform),
             sample_message = excluded.sample_message,
             sample_location = COALESCE(excluded.sample_location, error_issues.sample_location),
             sample_stack = COALESCE(excluded.sample_stack, error_issues.sample_stack),
             status = CASE
               WHEN error_issues.status = 'resolved'
                 AND excluded.app_version_check IS NOT NULL
                 AND (error_issues.resolved_version IS NULL OR error_issues.resolved_version != excluded.app_version_check)
               THEN 'open'
               ELSE error_issues.status
             END`
            .replace(/excluded\.app_version_check/g, "excluded.last_version")
        )
        .bind(
          ev.issueId,
          ev.fingerprint,
          ev.title,
          ev.kind,
          ev.severity,
          ev.source,
          ev.createdAt,
          ev.createdAt,
          ev.appVersion,
          ev.platform,
          ev.message,
          ev.location,
          ev.stack
        )
    );

    const actorKey = ev.userId ? `user:${ev.userId}` : ev.installId ? `anon:${ev.installId}` : null;
    if (actorKey) {
      statements.push(
        db
          .prepare(
            `INSERT INTO error_issue_users (issue_id, actor_key, user_id, user_email, first_seen, last_seen, event_count)
             VALUES (?, ?, ?, ?, ?, ?, 1)
             ON CONFLICT(issue_id, actor_key) DO UPDATE SET
               user_id = COALESCE(excluded.user_id, error_issue_users.user_id),
               user_email = COALESCE(excluded.user_email, error_issue_users.user_email),
               last_seen = MAX(error_issue_users.last_seen, excluded.last_seen),
               event_count = error_issue_users.event_count + 1`
          )
          .bind(ev.issueId, actorKey, ev.userId, ev.userEmail, ev.createdAt, ev.createdAt)
      );
      statements.push(
        db
          .prepare(
            `UPDATE error_issues
             SET affected_users = (SELECT COUNT(*) FROM error_issue_users WHERE issue_id = ?)
             WHERE id = ?`
          )
          .bind(ev.issueId, ev.issueId)
      );
    }

    statements.push(
      db
        .prepare(
          `INSERT INTO error_events (
             id, issue_id, kind, severity, source, message, location, stack,
             app_version, engine_version, platform, arch, os_version, screen,
             user_id, user_email, org_id, device_id, install_id,
             breadcrumbs_json, context_json, created_at
           ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)`
        )
        .bind(
          ev.id,
          ev.issueId,
          ev.kind,
          ev.severity,
          ev.source,
          ev.message,
          ev.location,
          ev.stack,
          ev.appVersion,
          ev.engineVersion,
          ev.platform,
          ev.arch,
          ev.osVersion,
          ev.screen,
          ev.userId,
          ev.userEmail,
          ev.orgId,
          ev.deviceId,
          ev.installId,
          ev.breadcrumbsJson,
          ev.contextJson,
          ev.createdAt
        )
    );
  }
  await db.batch(statements);
};

export const handleErrorIngest = async (
  request: Request,
  env: Env,
  url: URL
): Promise<Response | undefined> => {
  if (url.pathname !== "/telemetry/errors") return undefined;
  if (request.method !== "POST") return json({ error: "method_not_allowed" }, 405);
  if (!env.ERRORS_DB) return json({ error: "errors_db_not_configured" }, 503);

  const ip = request.headers.get("cf-connecting-ip");
  if (ip && env.ERROR_INGEST && !(await env.ERROR_INGEST.limit({ key: ip })).success) {
    return json({ error: "rate_limited" }, 429, { "retry-after": "60" });
  }

  const rawBytes = await readCapped(request, MAX_INGEST_BODY_BYTES);
  if (!rawBytes) return json({ error: "payload_too_large" }, 413);

  let parsed: unknown;
  try {
    parsed = JSON.parse(new TextDecoder().decode(rawBytes));
  } catch {
    return json({ error: "invalid_json" }, 400);
  }
  if (!parsed || typeof parsed !== "object") return json({ error: "invalid_payload" }, 400);

  const rawItems: IncomingErrorEvent[] = Array.isArray((parsed as { events?: unknown }).events)
    ? ((parsed as { events: unknown[] }).events.filter((e): e is IncomingErrorEvent => Boolean(e && typeof e === "object")))
    : [parsed as IncomingErrorEvent];

  if (rawItems.length === 0) return json({ error: "no_events" }, 400);
  if (rawItems.length > MAX_BATCH_EVENTS) {
    return json({ error: "too_many_events", max: MAX_BATCH_EVENTS }, 400);
  }

  const verified = await authenticate(env, request).catch(() => undefined);
  let userEmail: string | null = null;
  if (verified?.userId) {
    const directory = env.USER_DIRECTORY
      ? env.USER_DIRECTORY.get(env.USER_DIRECTORY.idFromName(USER_DIRECTORY_DO_NAME))
      : undefined;
    if (directory) {
      try {
        const profiles = await directory.profiles([verified.userId]);
        userEmail = profiles[verified.userId]?.email ?? null;
      } catch {
      }
    }
  }

  const nowMs = Date.now();
  const identity = {
    userId: verified?.userId ?? null,
    userEmail,
    orgId: verified?.orgId ?? null,
    runnerDeviceId: verified?.kind === "runner" ? (verified.deviceId ?? null) : null
  };

  const normalized: NormalizedErrorEvent[] = [];
  for (const item of rawItems) {
    const ev = await normalizeEvent(item, identity, nowMs);
    if (ev) normalized.push(ev);
  }
  if (normalized.length === 0) return json({ error: "no_valid_events" }, 400);

  try {
    await recordErrorEvents(env.ERRORS_DB, normalized);
  } catch (e) {
    console.error("telemetry/errors: D1 write failed", String(e));
    return json({ error: "storage_unavailable" }, 503);
  }

  return json(
    {
      ok: true,
      accepted: normalized.length,
      ids: normalized.map((e) => e.id),
      issueIds: [...new Set(normalized.map((e) => e.issueId))]
    },
    202
  );
};

const CF_DO_BACKFILL_NAME = "cf_do_internal_warnings_v1";
const CF_DO_BACKFILL_SCAN_LIMIT = 500;
export const CF_DO_BACKFILL_DRAIN_MS = 3_600_000;
const CF_DO_FP_PREFIX = "worker_error|edge|";
const CF_DO_FP_SUFFIX = "|Error: internal error; reference = <ref>";

const PURE_DO_EXACT_LOCATIONS = new Set<string>([
  "GET /admin/users",
  "GET /admin/organizations",
  "GET /admin/badges",
  "POST /admin/badges",
  "POST /admin/badges/grant",
  "POST /admin/badges/revoke",
  "GET /username",
  "GET /username/check",
  "POST /stripe/webhook"
]);

const PURE_DO_EXACT_PATHS = new Set<string>([
  "/plugin-keys",
  "/plugin-keys/:key",
  "/onboarding",
  "/tail/:id",
  "/stats/:id",
  "/diff/:id",
  "/snapshot/:id",
  "/append/:id",
  "/cloud/:orgId"
]);

const PURE_DO_PATH_PREFIXES: readonly string[] = [
  "/chat2/:id/",
  "/device/:id/",
  "/device/cloud-:id/",
  "/registry/:orgId/",
  "/session/:id/",
  "/workspace/:orgId/",
  "/preview/:orgId/",
  "/cloud/:orgId/",
  "/runner/"
];

/** True iff an `error_issues` row is an elevated pre-deploy opaque Cloudflare
 * internal error on a strictly DO-only Edge route (excluding Vault service
 * bindings and mixed-binding routes). */
export const isPureDurableObjectOpaqueIssue = (row: {
  readonly kind: string;
  readonly source: string;
  readonly severity: string;
  readonly fingerprint: string;
}): boolean => {
  if (row.kind !== "worker_error" || row.source !== "edge" || row.severity !== "error") return false;
  const fp = row.fingerprint;
  if (fp.length <= CF_DO_FP_PREFIX.length + CF_DO_FP_SUFFIX.length) return false;
  if (!fp.startsWith(CF_DO_FP_PREFIX) || !fp.endsWith(CF_DO_FP_SUFFIX)) return false;
  const loc = fp.slice(CF_DO_FP_PREFIX.length, fp.length - CF_DO_FP_SUFFIX.length);
  const sp = loc.indexOf(" ");
  if (sp <= 0) return false;
  if (PURE_DO_EXACT_LOCATIONS.has(loc)) return true;
  const path = loc.slice(sp + 1);
  if (PURE_DO_EXACT_PATHS.has(path)) return true;
  return PURE_DO_PATH_PREFIXES.some((prefix) => path.startsWith(prefix));
};

/** Idempotent D1 backfill shared with `0011_reclassify_cf_do_internal_warnings.sql`.
 * Strictly scoped to pure Durable Object routes (excluding Vault service
 * bindings and mixed-binding routes that also call R2, Cache API, WorkOS,
 * Browser Rendering, or D1). */
export const RECLASSIFY_CF_DO_INTERNAL_SQL = `CREATE TABLE IF NOT EXISTS error_backfills (
  name TEXT PRIMARY KEY,
  cursor_id TEXT NOT NULL DEFAULT '',
  ready_after INTEGER,
  done_at INTEGER
);

INSERT INTO error_backfills (name, cursor_id, ready_after, done_at)
VALUES ('cf_do_internal_warnings_v1', '', NULL, NULL)
ON CONFLICT(name) DO NOTHING;

UPDATE error_issues
SET severity = 'warning'
WHERE id IN (
  SELECT id FROM (
    SELECT
      id,
      substr(fingerprint, 19, length(fingerprint) - 59) AS loc
    FROM error_issues
    WHERE kind = 'worker_error'
      AND source = 'edge'
      AND severity = 'error'
      AND length(fingerprint) > 59
      AND substr(fingerprint, 1, 18) = 'worker_error|edge|'
      AND substr(fingerprint, -41) = '|Error: internal error; reference = <ref>'
  )
  WHERE instr(loc, ' ') > 0
    AND (
      loc IN (
        'GET /admin/users',
        'GET /admin/organizations',
        'GET /admin/badges',
        'POST /admin/badges',
        'POST /admin/badges/grant',
        'POST /admin/badges/revoke',
        'GET /username',
        'GET /username/check',
        'POST /stripe/webhook'
      )
      OR substr(loc, instr(loc, ' ') + 1) IN (
        '/plugin-keys',
        '/plugin-keys/:key',
        '/onboarding',
        '/tail/:id',
        '/stats/:id',
        '/diff/:id',
        '/snapshot/:id',
        '/append/:id',
        '/cloud/:orgId'
      )
      OR substr(loc, instr(loc, ' ') + 1) GLOB '/chat2/:id/*'
      OR substr(loc, instr(loc, ' ') + 1) GLOB '/device/:id/*'
      OR substr(loc, instr(loc, ' ') + 1) GLOB '/device/cloud-:id/*'
      OR substr(loc, instr(loc, ' ') + 1) GLOB '/registry/:orgId/*'
      OR substr(loc, instr(loc, ' ') + 1) GLOB '/session/:id/*'
      OR substr(loc, instr(loc, ' ') + 1) GLOB '/workspace/:orgId/*'
      OR substr(loc, instr(loc, ' ') + 1) GLOB '/preview/:orgId/*'
      OR substr(loc, instr(loc, ' ') + 1) GLOB '/cloud/:orgId/*'
      OR substr(loc, instr(loc, ' ') + 1) GLOB '/runner/*'
    )
);`;

/** Bounded, cursored post-cutover backfill pass: examines at most
 * `CF_DO_BACKFILL_SCAN_LIMIT` primary-key-ordered `error_issues` rows per run
 * and stops permanently once `done_at` is recorded, so steady-state daily
 * retention incurs zero scans on `error_issues`. */
const runPostCutoverDoBackfill = async (db: D1Database, nowMs: number): Promise<void> => {
  const state = await db
    .prepare("SELECT cursor_id, ready_after, done_at FROM error_backfills WHERE name = ?")
    .bind(CF_DO_BACKFILL_NAME)
    .first<{ cursor_id: string; ready_after: number | null; done_at: number | null }>();
  if (!state || state.done_at !== null) return;
  if (state.ready_after === null) {
    // Migration 0011 seeds `ready_after = NULL` before `wrangler deploy`. Start
    // the drain grace period only once the new Worker has actually cut over and
    // is running scheduled triggers, so a failed or delayed deploy never
    // consumes the grace window or lets the scan finish before old Workers drain.
    await db
      .prepare("UPDATE error_backfills SET ready_after = ? WHERE name = ? AND ready_after IS NULL")
      .bind(nowMs + CF_DO_BACKFILL_DRAIN_MS, CF_DO_BACKFILL_NAME)
      .run();
    return;
  }
  if (nowMs < state.ready_after) return;

  const pageRes = await db
    .prepare(
      `SELECT id, fingerprint, kind, source, severity
       FROM error_issues
       WHERE id > ?
       ORDER BY id ASC
       LIMIT ?`
    )
    .bind(state.cursor_id, CF_DO_BACKFILL_SCAN_LIMIT)
    .all<{ id: string; fingerprint: string; kind: string; source: string; severity: string }>();
  const rows = pageRes.results ?? [];
  const matchingIds = rows.filter(isPureDurableObjectOpaqueIssue).map((r) => r.id);
  const nextCursor = rows.length > 0 ? rows[rows.length - 1]!.id : state.cursor_id;
  const doneAt = rows.length < CF_DO_BACKFILL_SCAN_LIMIT ? nowMs : null;

  for (let i = 0; i < matchingIds.length; i += 100) {
    const chunk = matchingIds.slice(i, i + 100);
    await db.batch(
      chunk.map((id) =>
        db.prepare("UPDATE error_issues SET severity = 'warning' WHERE id = ? AND severity = 'error'").bind(id)
      )
    );
  }
  await db
    .prepare("UPDATE error_backfills SET cursor_id = ?, done_at = ? WHERE name = ?")
    .bind(nextCursor, doneAt, CF_DO_BACKFILL_NAME)
    .run();
};

export const runErrorRetentionCron = async (
  env: Pick<Env, "ERRORS_DB" | "ERROR_RETENTION_DAYS">,
  nowMs: number,
  force = false
): Promise<{ deleted: number; deletedUsers: number; deletedIssues: number }> => {
  if (!env.ERRORS_DB) return { deleted: 0, deletedUsers: 0, deletedIssues: 0 };
  let result = { deleted: 0, deletedUsers: 0, deletedIssues: 0 };
  if (force || new Date(nowMs).getUTCHours() === 0) {
    const days = Math.max(1, Number(env.ERROR_RETENTION_DAYS ?? DEFAULT_RETENTION_DAYS) || DEFAULT_RETENTION_DAYS);
    const cutoff = nowMs - days * 86_400_000;
    try {
      const eventsRes = await env.ERRORS_DB.prepare(
        `DELETE FROM error_events WHERE id IN (
           SELECT id FROM error_events WHERE created_at < ? ORDER BY created_at ASC LIMIT 5000
         ) RETURNING id, issue_id`
      )
        .bind(cutoff)
        .all<{ id: string; issue_id: string }>();
      const deletedEvents = eventsRes.results ?? [];

      const usersRes = await env.ERRORS_DB.prepare(
        `DELETE FROM error_issue_users WHERE rowid IN (
           SELECT rowid FROM error_issue_users WHERE last_seen < ? ORDER BY last_seen ASC LIMIT 5000
         ) RETURNING issue_id`
      )
        .bind(cutoff)
        .all<{ issue_id: string }>();
      const deletedUsers = usersRes.results ?? [];

      const issuesRes = await env.ERRORS_DB.prepare(
        `DELETE FROM error_issues WHERE id IN (
           SELECT i.id FROM error_issues i
           WHERE i.last_seen < ?
             AND NOT EXISTS (SELECT 1 FROM error_events e WHERE e.issue_id = i.id)
             AND NOT EXISTS (SELECT 1 FROM error_issue_users u WHERE u.issue_id = i.id)
           ORDER BY i.last_seen ASC
           LIMIT 5000
         ) RETURNING id`
      )
        .bind(cutoff)
        .all<{ id: string }>();
      const deletedIssues = issuesRes.results ?? [];
      const deletedIssueSet = new Set(deletedIssues.map((r) => r.id));

      const survivingIssueIds = [
        ...new Set([...deletedEvents.map((r) => r.issue_id), ...deletedUsers.map((r) => r.issue_id)])
      ].filter((id) => !deletedIssueSet.has(id));

      for (let i = 0; i < survivingIssueIds.length; i += 100) {
        const chunk = survivingIssueIds.slice(i, i + 100);
        await env.ERRORS_DB.batch(
          chunk.map((issueId) =>
            env.ERRORS_DB!
              .prepare(
                `UPDATE error_issues
                 SET affected_users = (SELECT COUNT(*) FROM error_issue_users WHERE issue_id = ?),
                     event_count = (SELECT COUNT(*) FROM error_events WHERE issue_id = ?)
                 WHERE id = ?`
              )
              .bind(issueId, issueId, issueId)
          )
        );
      }

      result = {
        deleted: deletedEvents.length,
        deletedUsers: deletedUsers.length,
        deletedIssues: deletedIssues.length
      };
    } catch (e) {
      console.error("telemetry/errors: retention prune failed", String(e));
    }
  }
  try {
    await runPostCutoverDoBackfill(env.ERRORS_DB, nowMs);
  } catch (e) {
    if (!String(e).includes("no such table: error_backfills")) {
      console.error("telemetry/errors: DO warning reclassification failed", String(e));
    }
  }
  return result;
};

export const purgeUserErrors = async (
  env: Pick<Env, "ERRORS_DB">,
  userId: string
): Promise<void> => {
  if (!env.ERRORS_DB || !userId) return;
  try {
    const eventsRes = await env.ERRORS_DB.prepare(
      "DELETE FROM error_events WHERE user_id = ? RETURNING issue_id"
    )
      .bind(userId)
      .all<{ issue_id: string }>();
    const usersRes = await env.ERRORS_DB.prepare(
      "DELETE FROM error_issue_users WHERE user_id = ? RETURNING issue_id"
    )
      .bind(userId)
      .all<{ issue_id: string }>();
    const touched = [
      ...new Set([
        ...(eventsRes.results ?? []).map((r) => r.issue_id),
        ...(usersRes.results ?? []).map((r) => r.issue_id)
      ])
    ];
    for (let i = 0; i < touched.length; i += 100) {
      const chunk = touched.slice(i, i + 100);
      await env.ERRORS_DB.batch(
        chunk.flatMap((issueId) => [
          env.ERRORS_DB!
            .prepare(
              `DELETE FROM error_issues
               WHERE id = ?
                 AND NOT EXISTS (SELECT 1 FROM error_events e WHERE e.issue_id = ?)
                 AND NOT EXISTS (SELECT 1 FROM error_issue_users u WHERE u.issue_id = ?)`
            )
            .bind(issueId, issueId, issueId),
          env.ERRORS_DB!
            .prepare(
              `UPDATE error_issues
               SET affected_users = (SELECT COUNT(*) FROM error_issue_users WHERE issue_id = ?),
                   event_count = (SELECT COUNT(*) FROM error_events WHERE issue_id = ?)
               WHERE id = ?`
            )
            .bind(issueId, issueId, issueId)
        ])
      );
    }
  } catch {
  }
};

export interface WorkerErrorContext {
  readonly handler: "fetch" | "scheduled";
  readonly method?: string;
  readonly path?: string;
  readonly host?: string;
  readonly severity?: ErrorSeverity;
  readonly retryable?: boolean;
  readonly overloaded?: boolean;
}

/** Production fetch error boundary shared by `index.ts` and the workerd
 * routing fixture:
 * - `OverloadedDurableObjectError` (thrown strictly at a DO call boundary)
 *   gets `503 overloaded` with `Retry-After: 5` and a grouped `warning`.
 * - `TransientDurableObjectError` and `CloudflareInternalDurableObjectError`
 *   (thrown strictly at a DO call boundary) get `503 unavailable`. Retry
 *   advice (`retryable: true`, `Retry-After: 1`) is emitted ONLY when
 *   `err.safeToRetry` is true on a non-WebSocket `GET`/`HEAD` request (never
 *   for unknown-outcome writes, WebSocket upgrades, or `retryable: false`).
 *   Exhausted safe-read retries, opaque Cloudflare DO internal errors, and
 *   failed writes still record a grouped `warning` so prolonged outages remain
 *   visible.
 * - All other errors (R2, auth, billing, admin, D1, genuine DO logic errors,
 *   generic `{ retryable: true }` throws) return `500 internal_error` and are
 *   captured as `severity: "error"`. */
export const withEdgeFetchErrorHandling = async (
  request: Request,
  env: Pick<Env, "ERRORS_DB">,
  ctx: ExecutionContext,
  url: URL,
  run: () => Promise<Response>
): Promise<Response> => {
  try {
    return await run();
  } catch (err) {
    if (err instanceof OverloadedDurableObjectError) {
      console.warn("edge: Durable Object overloaded", request.method, url.pathname, String(err));
      ctx.waitUntil(
        captureWorkerError(env, err, {
          handler: "fetch",
          method: request.method,
          path: url.pathname,
          host: url.hostname,
          severity: "warning",
          overloaded: true,
          retryable: false
        })
      );
      return new Response(JSON.stringify({ error: "overloaded" }), {
        status: 503,
        headers: { "content-type": "application/json", "retry-after": "5" }
      });
    }
    if (err instanceof CloudflareInternalDurableObjectError) {
      console.warn("edge: Cloudflare internal Durable Object error", request.method, url.pathname, String(err));
      const isWebSocketUpgrade = request.headers.get("upgrade")?.toLowerCase() === "websocket";
      const clientSafeToRetry =
        err.safeToRetry && (request.method === "GET" || request.method === "HEAD") && !isWebSocketUpgrade;
      ctx.waitUntil(
        captureWorkerError(env, err, {
          handler: "fetch",
          method: request.method,
          path: url.pathname,
          host: url.hostname,
          severity: "warning",
          overloaded: false,
          retryable: clientSafeToRetry
        })
      );
      if (clientSafeToRetry) {
        return new Response(JSON.stringify({ error: "unavailable", retryable: true }), {
          status: 503,
          headers: { "content-type": "application/json", "retry-after": "1" }
        });
      }
      return new Response(JSON.stringify({ error: "unavailable" }), {
        status: 503,
        headers: { "content-type": "application/json" }
      });
    }
    if (err instanceof TransientDurableObjectError) {
      console.warn("edge: transient Durable Object disconnect", request.method, url.pathname, String(err));
      // Only advertise client-side HTTP replay for safe idempotent non-WebSocket
      // HTTP reads (GET/HEAD) where the failing DO operation itself was safe to
      // retry. A post-write read or WebSocket upgrade must NEVER tell the client
      // to replay a potentially state-changing request or handshake.
      const isWebSocketUpgrade = request.headers.get("upgrade")?.toLowerCase() === "websocket";
      const clientSafeToRetry =
        err.safeToRetry && (request.method === "GET" || request.method === "HEAD") && !isWebSocketUpgrade;
      if (err.afterRetry || !clientSafeToRetry) {
        ctx.waitUntil(
          captureWorkerError(env, err, {
            handler: "fetch",
            method: request.method,
            path: url.pathname,
            host: url.hostname,
            severity: "warning",
            overloaded: false,
            retryable: clientSafeToRetry
          })
        );
      }
      if (clientSafeToRetry) {
        return new Response(JSON.stringify({ error: "unavailable", retryable: true }), {
          status: 503,
          headers: { "content-type": "application/json", "retry-after": "1" }
        });
      }
      return new Response(JSON.stringify({ error: "unavailable" }), {
        status: 503,
        headers: { "content-type": "application/json" }
      });
    }
    console.error("edge: unhandled fetch exception", request.method, url.pathname, String(err));
    ctx.waitUntil(
      captureWorkerError(env, err, {
        handler: "fetch",
        method: request.method,
        path: url.pathname,
        host: url.hostname
      })
    );
    return new Response(JSON.stringify({ error: "internal_error" }), {
      status: 500,
      headers: { "content-type": "application/json" }
    });
  }
};

/** Capture an unhandled Worker or Cron exception directly into `ERRORS_DB`.
 * Never throws; intended for `ctx.waitUntil(...)` inside top-level `catch`
 * blocks so normal requests pay zero overhead. */
export const captureWorkerError = async (
  env: Pick<Env, "ERRORS_DB">,
  err: unknown,
  context: WorkerErrorContext
): Promise<void> => {
  if (!env.ERRORS_DB) return;
  try {
    const root =
      err instanceof TransientDurableObjectError ||
      err instanceof OverloadedDurableObjectError ||
      err instanceof CloudflareInternalDurableObjectError
        ? err.cause
        : err;
    // Preserve DO provenance in the recorded message/fingerprint for classified
    // opaque Cloudflare DO errors so mixed-binding routes (e.g. R2 + DO) keep
    // separate issues for DO warnings vs unclassified non-DO errors.
    const name =
      err instanceof CloudflareInternalDurableObjectError
        ? err.name
        : root instanceof Error && root.name
          ? root.name
          : "Error";
    const rawMsg = root instanceof Error ? root.message : String(root);
    const message = rawMsg ? `${name}: ${rawMsg}` : name;
    const stack = root instanceof Error ? (root.stack ?? null) : null;
    const rawRetryable =
      root && typeof root === "object" && typeof (root as { retryable?: unknown }).retryable === "boolean"
        ? (root as { retryable: boolean }).retryable
        : undefined;
    const rawOverloaded =
      root && typeof root === "object" && typeof (root as { overloaded?: unknown }).overloaded === "boolean"
        ? (root as { overloaded: boolean }).overloaded
        : undefined;
    const effectiveOverloaded =
      context.overloaded !== undefined
        ? context.overloaded
        : err instanceof OverloadedDurableObjectError
          ? true
          : err instanceof CloudflareInternalDurableObjectError || err instanceof TransientDurableObjectError
            ? false
            : undefined;
    const effectiveRetryable =
      context.retryable !== undefined
        ? context.retryable
        : err instanceof OverloadedDurableObjectError
          ? false
          : err instanceof CloudflareInternalDurableObjectError || err instanceof TransientDurableObjectError
            ? err.safeToRetry
            : undefined;
    const cleanPath = context.path ? context.path.split("?", 1)[0] : undefined;
    const location = cleanPath
      ? `${context.method ? `${context.method.toUpperCase()} ` : ""}${cleanPath}`
      : `worker:${context.handler}`;
    const ev = await normalizeEvent(
      {
        kind: "worker_error",
        severity: context.severity ?? "error",
        source: "edge",
        message,
        location,
        stack,
        platform: "cloudflare-workers",
        context: {
          handler: context.handler,
          ...(context.method ? { method: context.method } : {}),
          ...(cleanPath ? { path: cleanPath } : {}),
          ...(context.host ? { host: context.host } : {}),
          ...(effectiveRetryable !== undefined ? { retryable: effectiveRetryable } : {}),
          ...(effectiveOverloaded !== undefined ? { overloaded: effectiveOverloaded } : {}),
          ...(rawRetryable !== undefined ? { rawRetryable } : {}),
          ...(rawOverloaded !== undefined ? { rawOverloaded } : {})
        }
      },
      { userId: null, userEmail: null, orgId: null, runnerDeviceId: null },
      Date.now()
    );
    if (ev) {
      await recordErrorEvents(env.ERRORS_DB, [ev]);
    }
  } catch (captureErr) {
    console.error("telemetry/errors: worker self-capture failed", String(captureErr));
  }
};
