/**
 * Admin Errors API (`/api/errors/*` on `admin.zeron.sh`):
 *   GET    /api/errors/stats
 *   GET    /api/errors/issues
 *   GET    /api/errors/issues/:id
 *   PATCH  /api/errors/issues/:id
 *   DELETE /api/errors/issues/:id
 *   GET    /api/errors/events/:id
 *
 * Every endpoint requires `resolveAdminAuth` (WorkOS session cookie with live
 * `ADMIN_ACCESS` check, or `ADMIN_TOKEN` bearer). Mutating endpoints also enforce
 * `checkAdminCsrf`.
 */
import { checkAdminCsrf, resolveAdminAuth } from "./admin-auth";
import type { Env } from "./env";
import { buildFtsQuery, ISSUE_STATUSES, type IssueStatus } from "./errors";
import { userDirectoryStub } from "./user-directory";

const json = (value: unknown, status = 200): Response =>
  new Response(JSON.stringify(value), {
    status,
    headers: { "content-type": "application/json", "cache-control": "no-store" }
  });

const RANGE_MS: Record<string, number> = {
  "1h": 60 * 60 * 1000,
  "24h": 24 * 60 * 60 * 1000,
  "7d": 7 * 24 * 60 * 60 * 1000,
  "30d": 30 * 24 * 60 * 60 * 1000,
  "90d": 90 * 24 * 60 * 60 * 1000
};

const parseSinceMs = (range: string | null, nowMs: number): number | null => {
  if (!range || range === "all") return null;
  const delta = RANGE_MS[range];
  if (delta) return nowMs - delta;
  const num = Number(range);
  return Number.isFinite(num) && num > 0 ? Math.floor(num) : null;
};

const parseJsonSafe = (raw: unknown): unknown => {
  if (typeof raw !== "string" || !raw) return null;
  try {
    return JSON.parse(raw);
  } catch {
    return null;
  }
};

const mapIssueRow = (row: Record<string, unknown>) => ({
  id: row.id as string,
  fingerprint: row.fingerprint as string,
  title: row.title as string,
  kind: row.kind as string,
  severity: row.severity as string,
  source: row.source as string,
  status: row.status as string,
  resolvedVersion: (row.resolved_version as string | null) ?? null,
  resolvedAt: (row.resolved_at as number | null) ?? null,
  resolvedBy: (row.resolved_by as string | null) ?? null,
  notes: (row.notes as string | null) ?? null,
  firstSeen: Number(row.first_seen),
  lastSeen: Number(row.last_seen),
  eventCount: Number(row.event_count),
  affectedUsers: Number(row.affected_users),
  lastVersion: (row.last_version as string | null) ?? null,
  lastPlatform: (row.last_platform as string | null) ?? null,
  sampleMessage: row.sample_message as string,
  sampleLocation: (row.sample_location as string | null) ?? null,
  sampleStack: (row.sample_stack as string | null) ?? null
});

const mapEventRow = (row: Record<string, unknown>) => ({
  id: row.id as string,
  issueId: row.issue_id as string,
  kind: row.kind as string,
  severity: row.severity as string,
  source: row.source as string,
  message: row.message as string,
  location: (row.location as string | null) ?? null,
  stack: (row.stack as string | null) ?? null,
  appVersion: (row.app_version as string | null) ?? null,
  engineVersion: (row.engine_version as string | null) ?? null,
  platform: (row.platform as string | null) ?? null,
  arch: (row.arch as string | null) ?? null,
  osVersion: (row.os_version as string | null) ?? null,
  screen: (row.screen as string | null) ?? null,
  userId: (row.user_id as string | null) ?? null,
  userEmail: (row.user_email as string | null) ?? null,
  orgId: (row.org_id as string | null) ?? null,
  deviceId: (row.device_id as string | null) ?? null,
  installId: (row.install_id as string | null) ?? null,
  breadcrumbs: parseJsonSafe(row.breadcrumbs_json),
  context: parseJsonSafe(row.context_json),
  createdAt: Number(row.created_at)
});

export interface ErrorStatsResult {
  readonly range: string;
  readonly bucketMs: number;
  readonly totalIssues: number;
  readonly openIssues: number;
  readonly fatalIssues: number;
  readonly eventsInRange: number;
  readonly affectedUsers: number;
  readonly trend: { readonly bucket: number; readonly count: number }[];
  readonly byPlatform: { readonly name: string; readonly count: number }[];
  readonly byVersion: { readonly name: string; readonly count: number }[];
  readonly byKind: { readonly name: string; readonly count: number }[];
}

export const getErrorStats = async (
  db: D1Database,
  opts: { readonly range?: string | null } = {},
  nowMs = Date.now()
): Promise<ErrorStatsResult> => {
  const range = opts.range?.trim() || "7d";
  const since = parseSinceMs(range, nowMs);
  const bucketMs = range === "24h" || range === "1h" ? 60 * 60 * 1000 : 24 * 60 * 60 * 1000;
  const whereEvents = since !== null ? "WHERE created_at >= ?" : "";
  const evParams = since !== null ? [since] : [];

  const [summaryIssues, summaryEvents, trendRes, byPlatform, byVersion, byKind] = await db.batch([
    db.prepare(
      `SELECT
         COUNT(*) AS total_issues,
         SUM(CASE WHEN status = 'open' THEN 1 ELSE 0 END) AS open_issues,
         SUM(CASE WHEN status = 'open' AND severity = 'fatal' THEN 1 ELSE 0 END) AS fatal_issues
       FROM error_issues`
    ),
    db
      .prepare(
        `SELECT
           COUNT(*) AS event_count,
           COUNT(DISTINCT COALESCE(user_id, install_id)) AS affected_users
         FROM error_events ${whereEvents}`
      )
      .bind(...evParams),
    db
      .prepare(
        `SELECT CAST(created_at / ? AS INTEGER) * ? AS bucket, COUNT(*) AS count
         FROM error_events ${whereEvents}
         GROUP BY bucket
         ORDER BY bucket ASC`
      )
      .bind(bucketMs, bucketMs, ...evParams),
    db
      .prepare(
        `SELECT COALESCE(platform, 'unknown') AS name, COUNT(*) AS count
         FROM error_events ${whereEvents}
         GROUP BY name ORDER BY count DESC LIMIT 8`
      )
      .bind(...evParams),
    db
      .prepare(
        `SELECT COALESCE(app_version, 'unknown') AS name, COUNT(*) AS count
         FROM error_events ${whereEvents}
         GROUP BY name ORDER BY count DESC LIMIT 8`
      )
      .bind(...evParams),
    db
      .prepare(
        `SELECT COALESCE(kind, 'unknown') AS name, COUNT(*) AS count
         FROM error_events ${whereEvents}
         GROUP BY kind ORDER BY count DESC LIMIT 8`
      )
      .bind(...evParams)
  ]);

  const issueRow = (summaryIssues?.results?.[0] ?? {}) as Record<string, unknown>;
  const eventRow = (summaryEvents?.results?.[0] ?? {}) as Record<string, unknown>;

  return {
    range,
    bucketMs,
    totalIssues: Number(issueRow.total_issues ?? 0),
    openIssues: Number(issueRow.open_issues ?? 0),
    fatalIssues: Number(issueRow.fatal_issues ?? 0),
    eventsInRange: Number(eventRow.event_count ?? 0),
    affectedUsers: Number(eventRow.affected_users ?? 0),
    trend: (trendRes?.results ?? []).map((r) => ({
      bucket: Number((r as Record<string, unknown>).bucket),
      count: Number((r as Record<string, unknown>).count)
    })),
    byPlatform: (byPlatform?.results ?? []).map((r) => ({
      name: String((r as Record<string, unknown>).name),
      count: Number((r as Record<string, unknown>).count)
    })),
    byVersion: (byVersion?.results ?? []).map((r) => ({
      name: String((r as Record<string, unknown>).name),
      count: Number((r as Record<string, unknown>).count)
    })),
    byKind: (byKind?.results ?? []).map((r) => ({
      name: String((r as Record<string, unknown>).name),
      count: Number((r as Record<string, unknown>).count)
    }))
  };
};

export interface ListErrorIssuesOptions {
  readonly q?: string | null;
  readonly status?: string | null;
  readonly kind?: string | null;
  readonly severity?: string | null;
  readonly source?: string | null;
  readonly platform?: string | null;
  readonly version?: string | null;
  readonly user?: string | null;
  readonly range?: string | null;
  readonly sort?: string | null;
  readonly limit?: number;
  readonly offset?: number;
}

export const listErrorIssues = async (
  db: D1Database,
  opts: ListErrorIssuesOptions = {},
  nowMs = Date.now()
) => {
  const q = opts.q?.trim() ?? "";
  const status = opts.status?.trim() || "open";
  const kind = opts.kind?.trim() ?? "";
  const severity = opts.severity?.trim() ?? "";
  const source = opts.source?.trim() ?? "";
  const platform = opts.platform?.trim().toLowerCase() ?? "";
  const version = opts.version?.trim() ?? "";
  const user = opts.user?.trim() ?? "";
  const since = parseSinceMs(opts.range ?? null, nowMs);
  const sort = opts.sort?.trim() || "last_seen";
  const limit = Math.min(100, Math.max(1, Number(opts.limit ?? 50) || 50));
  const offset = Math.max(0, Number(opts.offset ?? 0) || 0);

  const clauses: string[] = [];
  const params: unknown[] = [];

  if (status && status !== "all") {
    clauses.push("i.status = ?");
    params.push(status);
  }
  if (kind) {
    clauses.push("i.kind = ?");
    params.push(kind);
  }
  if (severity) {
    clauses.push("i.severity = ?");
    params.push(severity);
  }
  if (source) {
    clauses.push("i.source = ?");
    params.push(source);
  }
  if (since !== null) {
    clauses.push("i.last_seen >= ?");
    params.push(since);
  }

  // Event-level filters (platform, version, user) match issues that have at least one
  // matching event, so searching by an older version or specific user still finds the issue.
  if (platform) {
    clauses.push("EXISTS (SELECT 1 FROM error_events e WHERE e.issue_id = i.id AND e.platform = ?)");
    params.push(platform);
  }
  if (version) {
    clauses.push("EXISTS (SELECT 1 FROM error_events e WHERE e.issue_id = i.id AND e.app_version = ?)");
    params.push(version);
  }
  if (user) {
    clauses.push(
      "EXISTS (SELECT 1 FROM error_events e WHERE e.issue_id = i.id AND (e.user_id = ? OR LOWER(COALESCE(e.user_email, '')) LIKE ?))"
    );
    params.push(user, `%${user.toLowerCase()}%`);
  }

  if (q) {
    const fts = buildFtsQuery(q);
    const tokens = q
      .toLowerCase()
      .split(/\s+/)
      .filter((t) => t.length > 0)
      .slice(0, 8);
    const titleClause =
      tokens.length > 0
        ? `(${tokens.map(() => "(LOWER(i.title) LIKE ? OR LOWER(COALESCE(i.sample_location, '')) LIKE ?)").join(" AND ")})`
        : "0";
    const titleParams = tokens.flatMap((t) => [`%${t}%`, `%${t}%`]);
    if (fts) {
      clauses.push(
        `(i.id = ?
          OR ${titleClause}
          OR i.id IN (
            SELECT DISTINCT e.issue_id
            FROM error_events_fts f
            JOIN error_events e ON e.rowid = f.rowid
            WHERE error_events_fts MATCH ?
          ))`
      );
      params.push(q, ...titleParams, fts);
    } else {
      clauses.push(`(i.id = ? OR ${titleClause})`);
      params.push(q, ...titleParams);
    }
  }

  const where = clauses.length > 0 ? `WHERE ${clauses.join(" AND ")}` : "";
  const orderBy =
    sort === "events"
      ? "i.event_count DESC, i.last_seen DESC"
      : sort === "users"
        ? "i.affected_users DESC, i.last_seen DESC"
        : sort === "first_seen"
          ? "i.first_seen DESC"
          : "i.last_seen DESC";

  const facetIssueClauses: string[] = [];
  const facetIssueParams: unknown[] = [];
  if (status && status !== "all") {
    facetIssueClauses.push("i.status = ?");
    facetIssueParams.push(status);
  }
  if (since !== null) {
    facetIssueClauses.push("i.last_seen >= ?");
    facetIssueParams.push(since);
  }
  const facetIssueWhere = facetIssueClauses.length > 0 ? `WHERE ${facetIssueClauses.join(" AND ")}` : "";
  const facetEventExtra = facetIssueClauses.length > 0 ? `AND ${facetIssueClauses.join(" AND ")}` : "";

  const [listRes, countRes, severitiesRes, kindsRes, sourcesRes, platformsRes, versionsRes] = await db.batch([
    db.prepare(`SELECT i.* FROM error_issues i ${where} ORDER BY ${orderBy} LIMIT ? OFFSET ?`).bind(...params, limit, offset),
    db.prepare(`SELECT COUNT(*) AS total FROM error_issues i ${where}`).bind(...params),
    db.prepare(`SELECT DISTINCT i.severity FROM error_issues i ${facetIssueWhere}`).bind(...facetIssueParams),
    db.prepare(`SELECT DISTINCT i.kind FROM error_issues i ${facetIssueWhere} ORDER BY i.kind ASC`).bind(...facetIssueParams),
    db.prepare(`SELECT DISTINCT i.source FROM error_issues i ${facetIssueWhere} ORDER BY i.source ASC`).bind(...facetIssueParams),
    db
      .prepare(
        `SELECT DISTINCT e.platform
         FROM error_events e
         JOIN error_issues i ON i.id = e.issue_id
         WHERE e.platform IS NOT NULL AND e.platform != '' ${facetEventExtra}
         ORDER BY e.platform ASC LIMIT 20`
      )
      .bind(...facetIssueParams),
    db
      .prepare(
        `SELECT e.app_version
         FROM error_events e
         JOIN error_issues i ON i.id = e.issue_id
         WHERE e.app_version IS NOT NULL AND e.app_version != '' ${facetEventExtra}
         GROUP BY e.app_version
         ORDER BY MAX(e.created_at) DESC LIMIT 30`
      )
      .bind(...facetIssueParams)
  ]);

  const severityOrder = ["fatal", "error", "warning"];
  const severities = (severitiesRes?.results ?? [])
    .map((r) => String((r as Record<string, unknown>).severity))
    .filter((s) => s.length > 0)
    .sort((a, b) => {
      const ia = severityOrder.indexOf(a);
      const ib = severityOrder.indexOf(b);
      if (ia !== -1 && ib !== -1) return ia - ib;
      if (ia !== -1) return -1;
      if (ib !== -1) return 1;
      return a.localeCompare(b);
    });

  return {
    issues: (listRes?.results ?? []).map((r) => mapIssueRow(r as Record<string, unknown>)),
    total: Number(((countRes?.results?.[0] ?? {}) as Record<string, unknown>).total ?? 0),
    limit,
    offset,
    facets: {
      severities,
      kinds: (kindsRes?.results ?? []).map((r) => String((r as Record<string, unknown>).kind)),
      sources: (sourcesRes?.results ?? []).map((r) => String((r as Record<string, unknown>).source)),
      platforms: (platformsRes?.results ?? []).map((r) => String((r as Record<string, unknown>).platform)),
      versions: (versionsRes?.results ?? []).map((r) => String((r as Record<string, unknown>).app_version))
    }
  };
};

export const getErrorIssueDetail = async (
  env: Env,
  db: D1Database,
  issueId: string,
  opts: { readonly eventsLimit?: number } = {}
) => {
  const eventLimit = Math.min(50, Math.max(1, Number(opts.eventsLimit ?? 25) || 25));

  const [issueRes, eventsRes, byVersionRes, byPlatformRes, byScreenRes, usersRes] = await db.batch([
    db.prepare("SELECT * FROM error_issues WHERE id = ?").bind(issueId),
    db.prepare("SELECT * FROM error_events WHERE issue_id = ? ORDER BY created_at DESC LIMIT ?").bind(issueId, eventLimit),
    db
      .prepare(
        `SELECT COALESCE(app_version, 'unknown') AS name, COUNT(*) AS count
         FROM error_events WHERE issue_id = ? GROUP BY name ORDER BY count DESC LIMIT 12`
      )
      .bind(issueId),
    db
      .prepare(
        `SELECT COALESCE(platform, 'unknown') AS name, COUNT(*) AS count
         FROM error_events WHERE issue_id = ? GROUP BY name ORDER BY count DESC LIMIT 12`
      )
      .bind(issueId),
    db
      .prepare(
        `SELECT COALESCE(screen, 'unknown') AS name, COUNT(*) AS count
         FROM error_events WHERE issue_id = ? GROUP BY name ORDER BY count DESC LIMIT 12`
      )
      .bind(issueId),
    db
      .prepare(
        `SELECT actor_key, user_id, user_email, first_seen, last_seen, event_count
         FROM error_issue_users WHERE issue_id = ? ORDER BY event_count DESC, last_seen DESC LIMIT 25`
      )
      .bind(issueId)
  ]);

  const issueRow = issueRes?.results?.[0] as Record<string, unknown> | undefined;
  if (!issueRow) return undefined;

  const rawUsers = (usersRes?.results ?? []) as Record<string, unknown>[];
  const userIds = rawUsers.map((u) => u.user_id).filter((id): id is string => typeof id === "string" && id.length > 0);
  let profiles: Record<string, { email: string | null; firstName: string | null; lastName: string | null; username: string | null }> = {};
  if (userIds.length > 0) {
    const directory = userDirectoryStub(env);
    if (directory) {
      try {
        profiles = await directory.profiles(userIds);
      } catch {
        // Non-fatal: still show D1 user_id / user_email.
      }
    }
  }

  const affectedUsers = rawUsers.map((u) => {
    const userId = (u.user_id as string | null) ?? null;
    const profile = userId ? profiles[userId] : undefined;
    const name = profile ? [profile.firstName, profile.lastName].filter(Boolean).join(" ").trim() || null : null;
    return {
      actorKey: u.actor_key as string,
      userId,
      email: profile?.email ?? ((u.user_email as string | null) ?? null),
      name,
      username: profile?.username ?? null,
      firstSeen: Number(u.first_seen),
      lastSeen: Number(u.last_seen),
      eventCount: Number(u.event_count)
    };
  });

  return {
    issue: mapIssueRow(issueRow),
    events: (eventsRes?.results ?? []).map((r) => mapEventRow(r as Record<string, unknown>)),
    breakdowns: {
      byVersion: (byVersionRes?.results ?? []).map((r) => ({
        name: String((r as Record<string, unknown>).name),
        count: Number((r as Record<string, unknown>).count)
      })),
      byPlatform: (byPlatformRes?.results ?? []).map((r) => ({
        name: String((r as Record<string, unknown>).name),
        count: Number((r as Record<string, unknown>).count)
      })),
      byScreen: (byScreenRes?.results ?? []).map((r) => ({
        name: String((r as Record<string, unknown>).name),
        count: Number((r as Record<string, unknown>).count)
      }))
    },
    affectedUsers
  };
};

export interface UpdateErrorIssuePatch {
  readonly status?: unknown;
  readonly resolvedVersion?: unknown;
  readonly notes?: unknown;
}

export type UpdateErrorIssueResult =
  | { readonly ok: true; readonly issue: ReturnType<typeof mapIssueRow> | null }
  | { readonly ok: false; readonly status: 400 | 404; readonly error: "not_found" | "invalid_status" };

export const updateErrorIssue = async (
  db: D1Database,
  issueId: string,
  body: UpdateErrorIssuePatch,
  actorEmail: string,
  nowMs = Date.now()
): Promise<UpdateErrorIssueResult> => {
  const existing = await db.prepare("SELECT * FROM error_issues WHERE id = ?").bind(issueId).first<Record<string, unknown>>();
  if (!existing) return { ok: false, status: 404, error: "not_found" };

  let nextStatus = existing.status as IssueStatus;
  if (body.status !== undefined) {
    if (typeof body.status !== "string" || !(ISSUE_STATUSES as readonly string[]).includes(body.status)) {
      return { ok: false, status: 400, error: "invalid_status" };
    }
    nextStatus = body.status as IssueStatus;
  }

  let resolvedVersion = (existing.resolved_version as string | null) ?? null;
  let resolvedAt = (existing.resolved_at as number | null) ?? null;
  let resolvedBy = (existing.resolved_by as string | null) ?? null;

  if (nextStatus === "resolved") {
    resolvedVersion =
      typeof body.resolvedVersion === "string" && body.resolvedVersion.trim()
        ? body.resolvedVersion.trim().slice(0, 128)
        : ((existing.last_version as string | null) ?? resolvedVersion);
    resolvedAt = nowMs;
    resolvedBy = actorEmail;
  } else if (body.status !== undefined) {
    resolvedVersion = null;
    resolvedAt = null;
    resolvedBy = null;
  }

  const notes =
    body.notes !== undefined
      ? typeof body.notes === "string" && body.notes.trim()
        ? body.notes.trim().slice(0, 4000)
        : null
      : ((existing.notes as string | null) ?? null);

  await db
    .prepare(
      `UPDATE error_issues
       SET status = ?, resolved_version = ?, resolved_at = ?, resolved_by = ?, notes = ?
       WHERE id = ?`
    )
    .bind(nextStatus, resolvedVersion, resolvedAt, resolvedBy, notes, issueId)
    .run();

  const updated = await db.prepare("SELECT * FROM error_issues WHERE id = ?").bind(issueId).first<Record<string, unknown>>();
  return { ok: true, issue: updated ? mapIssueRow(updated) : null };
};

export const deleteErrorIssue = async (
  db: D1Database,
  issueId: string
): Promise<{ readonly ok: true; readonly deleted: string } | { readonly ok: false; readonly error: "not_found" }> => {
  const existing = await db.prepare("SELECT id FROM error_issues WHERE id = ?").bind(issueId).first();
  if (!existing) return { ok: false, error: "not_found" };
  // Delete events explicitly first so FTS5 AFTER DELETE triggers fire regardless of foreign_keys pragma.
  await db.batch([
    db.prepare("DELETE FROM error_events WHERE issue_id = ?").bind(issueId),
    db.prepare("DELETE FROM error_issue_users WHERE issue_id = ?").bind(issueId),
    db.prepare("DELETE FROM error_issues WHERE id = ?").bind(issueId)
  ]);
  return { ok: true, deleted: issueId };
};

export const getErrorEvent = async (db: D1Database, eventId: string) => {
  const row = await db.prepare("SELECT * FROM error_events WHERE id = ?").bind(eventId).first<Record<string, unknown>>();
  if (!row) return undefined;
  return { event: mapEventRow(row) };
};

/** Handle `/api/errors/*`. Returns `undefined` for non-matching paths. */
export const handleAdminErrorsApi = async (
  request: Request,
  env: Env,
  url: URL,
  nowMs = Date.now()
): Promise<Response | undefined> => {
  if (!url.pathname.startsWith("/api/errors")) return undefined;

  const auth = await resolveAdminAuth(request, env, url, nowMs);
  if (!auth.ok) return json({ error: auth.reason }, auth.status);
  if (!checkAdminCsrf(request, url, auth.actor)) {
    return json({ error: "csrf_rejected" }, 403);
  }
  if (!env.ERRORS_DB) {
    return json({ error: "errors_db_not_configured" }, 503);
  }

  const parts = url.pathname.split("/").filter(Boolean);
  // parts[0] === "api", parts[1] === "errors"
  if (parts.length === 3 && parts[2] === "stats" && request.method === "GET") {
    return json(await getErrorStats(env.ERRORS_DB, { range: url.searchParams.get("range") }, nowMs));
  }
  if (parts.length === 3 && parts[2] === "issues" && request.method === "GET") {
    return json(
      await listErrorIssues(
        env.ERRORS_DB,
        {
          q: url.searchParams.get("q"),
          status: url.searchParams.get("status"),
          kind: url.searchParams.get("kind"),
          severity: url.searchParams.get("severity"),
          source: url.searchParams.get("source"),
          platform: url.searchParams.get("platform"),
          version: url.searchParams.get("version"),
          user: url.searchParams.get("user"),
          range: url.searchParams.get("range") ?? url.searchParams.get("since"),
          sort: url.searchParams.get("sort"),
          limit: Number(url.searchParams.get("limit") ?? "50") || 50,
          offset: Number(url.searchParams.get("offset") ?? "0") || 0
        },
        nowMs
      )
    );
  }
  if (parts.length === 4 && parts[2] === "issues" && parts[3]) {
    const issueId = decodeURIComponent(parts[3]);
    if (request.method === "GET") {
      const detail = await getErrorIssueDetail(env, env.ERRORS_DB, issueId, {
        eventsLimit: Number(url.searchParams.get("events") ?? "25") || 25
      });
      return detail ? json(detail) : json({ error: "not_found" }, 404);
    }
    if (request.method === "PATCH") {
      let body: UpdateErrorIssuePatch;
      try {
        body = (await request.json()) as UpdateErrorIssuePatch;
      } catch {
        return json({ error: "invalid_json" }, 400);
      }
      const res = await updateErrorIssue(env.ERRORS_DB, issueId, body, auth.actor.email, nowMs);
      return res.ok ? json({ issue: res.issue }) : json({ error: res.error }, res.status);
    }
    if (request.method === "DELETE") {
      const res = await deleteErrorIssue(env.ERRORS_DB, issueId);
      return res.ok ? json(res) : json({ error: res.error }, 404);
    }
    return json({ error: "method_not_allowed" }, 405);
  }
  if (parts.length === 4 && parts[2] === "events" && parts[3] && request.method === "GET") {
    const eventId = decodeURIComponent(parts[3]);
    const res = await getErrorEvent(env.ERRORS_DB, eventId);
    return res ? json(res) : json({ error: "not_found" }, 404);
  }
  return json({ error: "not_found" }, 404);
};
