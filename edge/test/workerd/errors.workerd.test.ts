import { env, SELF } from "cloudflare:test";
import { beforeAll, beforeEach, describe, expect, it } from "vitest";
import migrationSql from "../../migrations/0001_errors.sql?raw";
import readIndexesSql from "../../migrations/0012_admin_error_reads.sql?raw";
import reclassifyMigrationSql from "../../migrations/0011_reclassify_cf_do_internal_warnings.sql?raw";
import { handleAdminDashboard } from "../../src/admin-ui";
import { lockOrgs } from "../../src/auth-routes";
import {
  captureWorkerError,
  CF_DO_BACKFILL_DRAIN_MS,
  CloudflareInternalDurableObjectError,
  purgeUserErrors,
  runErrorRetentionCron,
  TransientDurableObjectError
} from "../../src/errors";
import { signPayload } from "../../src/cloud/stripe";
import type { Env } from "../../src/env";
import { handleUserDirectoryRoute } from "../../src/user-directory";
import worker from "./fixture";

const applySqlScript = async (db: D1Database, sql: string) => {
  const statements: string[] = [];
  let buf = "";
  let inTrigger = false;
  for (const rawLine of sql.split(/\r?\n/)) {
    const line = rawLine.trim();
    if (!line || line.startsWith("--")) continue;
    buf += `${rawLine}\n`;
    if (/^CREATE\s+TRIGGER\b/i.test(line)) inTrigger = true;
    if (inTrigger) {
      if (/\bEND;\s*$/i.test(line)) {
        statements.push(buf.trim());
        buf = "";
        inTrigger = false;
      }
    } else if (line.endsWith(";")) {
      statements.push(buf.trim());
      buf = "";
    }
  }
  if (buf.trim()) statements.push(buf.trim());
  for (const stmt of statements) {
    await db.prepare(stmt).run();
  }
};

const applyMigration = (db: D1Database) => applySqlScript(db, migrationSql);

const clearTables = async (db: D1Database) => {
  await db.batch([
    db.prepare("DELETE FROM error_events"),
    db.prepare("DELETE FROM error_issue_users"),
    db.prepare("DELETE FROM error_issues")
  ]);
};

const workosControl = (path: string, body: unknown) =>
  fetch(`https://api.workos.com/${path}`, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify(body)
  });

const extractCookie = (res: Response, name: string): string | undefined => {
  const raw = res.headers.getSetCookie?.() ?? [res.headers.get("set-cookie") ?? ""];
  for (const header of raw) {
    const first = header.split(";")[0]?.trim() ?? "";
    if (first.startsWith(`${name}=`)) return first;
  }
  return undefined;
};

describe("error telemetry D1 + FTS5 + admin.zeron.sh", () => {
  beforeAll(async () => {
    await applyMigration(env.ERRORS_DB);
    await applySqlScript(env.ERRORS_DB, readIndexesSql);
  });

  beforeEach(async () => {
    await clearTables(env.ERRORS_DB);
  });

  it("ingests crashes, groups by fingerprint, tracks affected users, and searches via FTS5", async () => {
    const stack = `
   0: zgx::compose::virtual_list
             at /Users/alice/.cargo/git/checkouts/zgx/e9055ac/crates/zgx/src/compose.rs:4715:29
   1: zeron_zgx::chat::render_transcript
             at apps/zgx/src/chat.rs:9338:12`;

    const r1 = await SELF.fetch("https://edge.test/telemetry/errors", {
      method: "POST",
      headers: {
        "content-type": "application/json",
        authorization: "Bearer user_alice@org_acme"
      },
      body: JSON.stringify({
        kind: "panic",
        severity: "error",
        source: "desktop",
        message: "duplicate virtual list child key for 550e8400-e29b-41d4-a716-446655440000",
        stack,
        appVersion: "0.3.16",
        engineVersion: "0.3.16",
        platform: "macos",
        arch: "aarch64",
        screen: "chat",
        breadcrumbs: [{ at: Date.now() - 500, category: "nav", message: "opened chat /Users/alice/repo" }],
        context: { thread: "main", note: "Bearer supersecrettoken123456" }
      })
    });
    expect(r1.status).toBe(202);
    const body1 = (await r1.json()) as { accepted: number; issueIds: string[] };
    expect(body1.accepted).toBe(1);

    const r2 = await SELF.fetch("https://edge.test/telemetry/errors", {
      method: "POST",
      headers: {
        "content-type": "application/json",
        authorization: "Bearer user_bob@org_acme"
      },
      body: JSON.stringify({
        kind: "panic",
        severity: "fatal",
        source: "desktop",
        message: "duplicate virtual list child key for 11111111-2222-3333-4444-555555555555",
        stack,
        appVersion: "0.3.16",
        platform: "windows",
        arch: "x86_64",
        screen: "chat"
      })
    });
    expect(r2.status).toBe(202);
    const body2 = (await r2.json()) as { accepted: number; issueIds: string[] };
    expect(body2.issueIds[0]).toBe(body1.issueIds[0]);

    const r3 = await SELF.fetch("https://edge.test/telemetry/errors", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({
        events: [
          {
            kind: "luau_error",
            source: "desktop",
            message: "attempt to index nil with 'username'",
            location: "ui/screens/onboarding/card.luau:88",
            stack: "ui/screens/onboarding/card.luau:88: in function render",
            appVersion: "0.3.15",
            platform: "linux",
            installId: "inst-anon-1",
            screen: "onboarding"
          }
        ]
      })
    });
    expect(r3.status).toBe(202);

    const adminHeaders = { authorization: `Bearer ${env.ADMIN_TOKEN}` };

    const statsRes = await SELF.fetch("https://admin.zeron.sh/api/errors/stats?range=7d", { headers: adminHeaders });
    expect(statsRes.status).toBe(200);
    const stats = (await statsRes.json()) as {
      eventsInRange: number;
      openIssues: number;
      fatalIssues: number;
      affectedUsers: number;
    };
    expect(stats.eventsInRange).toBe(3);
    expect(stats.openIssues).toBe(2);
    expect(stats.fatalIssues).toBe(1);
    expect(stats.affectedUsers).toBe(3);

    const searchRes = await SELF.fetch("https://admin.zeron.sh/api/errors/issues?q=compose.rs:4715", {
      headers: adminHeaders
    });
    expect(searchRes.status).toBe(200);
    const searchData = (await searchRes.json()) as {
      total: number;
      issues: { id: string; eventCount: number; affectedUsers: number; severity: string }[];
      facets: { severities: string[]; kinds: string[]; sources: string[]; platforms: string[]; versions: string[] };
    };
    expect(searchData.total).toBe(1);
    expect(searchData.issues[0]!.id).toBe(body1.issueIds[0]);
    expect(searchData.issues[0]!.eventCount).toBe(2);
    expect(searchData.issues[0]!.affectedUsers).toBe(2);
    expect(searchData.issues[0]!.severity).toBe("fatal");
    expect(searchData.facets.severities).toEqual(["fatal", "error"]);
    expect(searchData.facets.kinds).toEqual(["luau_error", "panic"]);
    expect(searchData.facets.sources).toEqual(["desktop"]);
    expect(searchData.facets.platforms).toEqual(["linux", "macos", "windows"]);
    expect(searchData.facets.versions).toEqual(["0.3.15", "0.3.16"]);

    const resolvedListRes = await SELF.fetch("https://admin.zeron.sh/api/errors/issues?status=resolved", {
      headers: adminHeaders
    });
    expect(resolvedListRes.status).toBe(200);
    const resolvedList = (await resolvedListRes.json()) as {
      facets: { severities: string[]; kinds: string[]; sources: string[]; platforms: string[]; versions: string[] };
    };
    expect(resolvedList.facets).toEqual({
      severities: [],
      kinds: [],
      sources: [],
      platforms: [],
      versions: []
    });

    const detailRes = await SELF.fetch(`https://admin.zeron.sh/api/errors/issues/${body1.issueIds[0]}`, {
      headers: adminHeaders
    });
    expect(detailRes.status).toBe(200);
    const detail = (await detailRes.json()) as {
      events: { stack: string; breadcrumbs: { message: string }[]; context: { note: string } }[];
      affectedUsers: { userId: string | null }[];
      breakdowns: { byPlatform: { name: string; count: number }[] };
    };
    expect(detail.events).toHaveLength(2);
    const aliceEvent = detail.events.find((e) => e.breadcrumbs?.length);
    expect(aliceEvent?.stack).not.toContain("/Users/alice");
    expect(aliceEvent?.breadcrumbs[0]!.message).toContain("/Users/<redacted>/repo");
    expect(aliceEvent?.context.note).toBe("Bearer <redacted>");
    expect(detail.affectedUsers.map((u) => u.userId).sort()).toEqual(["user_alice", "user_bob"]);
    expect(detail.breakdowns.byPlatform.map((p) => p.name).sort()).toEqual(["macos", "windows"]);

    const patchRes = await SELF.fetch(`https://admin.zeron.sh/api/errors/issues/${body1.issueIds[0]}`, {
      method: "PATCH",
      headers: { ...adminHeaders, "content-type": "application/json" },
      body: JSON.stringify({ status: "resolved", notes: "Fixed in #1600" })
    });
    expect(patchRes.status).toBe(200);
    const patched = (await patchRes.json()) as { issue: { status: string; resolvedVersion: string; notes: string } };
    expect(patched.issue.status).toBe("resolved");
    expect(patched.issue.resolvedVersion).toBe("0.3.16");
    expect(patched.issue.notes).toBe("Fixed in #1600");

    await SELF.fetch("https://edge.test/telemetry/errors", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({
        kind: "panic",
        source: "desktop",
        message: "duplicate virtual list child key for 22222222-2222-3333-4444-555555555555",
        stack,
        appVersion: "0.3.16"
      })
    });
    const stillResolved = (await (
      await SELF.fetch(`https://admin.zeron.sh/api/errors/issues/${body1.issueIds[0]}`, { headers: adminHeaders })
    ).json()) as { issue: { status: string } };
    expect(stillResolved.issue.status).toBe("resolved");

    await SELF.fetch("https://edge.test/telemetry/errors", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({
        kind: "panic",
        source: "desktop",
        message: "duplicate virtual list child key for 33333333-2222-3333-4444-555555555555",
        stack,
        appVersion: "0.3.17"
      })
    });
    const reopened = (await (
      await SELF.fetch(`https://admin.zeron.sh/api/errors/issues/${body1.issueIds[0]}`, { headers: adminHeaders })
    ).json()) as { issue: { status: string; lastVersion: string } };
    expect(reopened.issue.status).toBe("open");
    expect(reopened.issue.lastVersion).toBe("0.3.17");
  });

  it("authenticates admin.zeron.sh via WorkOS AuthKit and enforces Cloudflare-side ADMIN_ACCESS live", async () => {
    await workosControl("__users", { id: "user_admin_1", email: "founder@zeron.sh", first_name: "Ada", last_name: "Lovelace" });
    await workosControl("__users", { id: "user_outsider_1", email: "outsider@gmail.com", first_name: "Eve" });
    await workosControl("__memberships", { user_id: "user_admin_1", organization_id: "org_zeron_staff", role: "admin" });

    const prodEnv: Env = {
      ...(env as unknown as Env),
      AUTH_MODE: "workos",
      WORKOS_CLIENT_ID: "client_test",
      WORKOS_API_KEY: "sk_workos_test",
      ADMIN_SESSION_SECRET: "session-secret-test",
      ADMIN_ACCESS: "org_zeron_staff"
    };

    const rootRes = await handleAdminDashboard(new Request("https://admin.zeron.sh/"), prodEnv, new URL("https://admin.zeron.sh/"));
    expect(rootRes.status).toBe(200);
    expect(rootRes.headers.get("content-type")).toContain("text/html");
    const edgeOnAdmin = await handleAdminDashboard(
      new Request("https://admin.zeron.sh/chat2/abc/ws"),
      prodEnv,
      new URL("https://admin.zeron.sh/chat2/abc/ws")
    );
    expect(edgeOnAdmin.status).toBe(404);

    const unauth = await handleAdminDashboard(
      new Request("https://admin.zeron.sh/api/errors/issues"),
      prodEnv,
      new URL("https://admin.zeron.sh/api/errors/issues")
    );
    expect(unauth.status).toBe(401);

    const loginRes = await handleAdminDashboard(
      new Request("https://admin.zeron.sh/auth/login"),
      prodEnv,
      new URL("https://admin.zeron.sh/auth/login")
    );
    expect(loginRes.status).toBe(302);
    const authorizeUrl = new URL(loginRes.headers.get("location")!);
    expect(authorizeUrl.origin).toBe("https://api.workos.com");
    expect(authorizeUrl.searchParams.get("redirect_uri")).toBe("https://admin.zeron.sh/auth/callback");
    const state = authorizeUrl.searchParams.get("state")!;
    const stateCookie = extractCookie(loginRes, "__Host-zeron_admin_state");
    expect(stateCookie).toBeTruthy();

    const deniedCb = await handleAdminDashboard(
      new Request(`https://admin.zeron.sh/auth/callback?code=code:user_outsider_1&state=${state}`, {
        headers: { cookie: stateCookie! }
      }),
      prodEnv,
      new URL(`https://admin.zeron.sh/auth/callback?code=code:user_outsider_1&state=${state}`)
    );
    expect(deniedCb.status).toBe(403);
    expect(await deniedCb.text()).toContain("outsider@gmail.com");

    const okCb = await handleAdminDashboard(
      new Request(`https://admin.zeron.sh/auth/callback?code=code:user_admin_1&state=${state}`, {
        headers: { cookie: stateCookie! }
      }),
      prodEnv,
      new URL(`https://admin.zeron.sh/auth/callback?code=code:user_admin_1&state=${state}`)
    );
    expect(okCb.status).toBe(302);
    expect(okCb.headers.get("location")).toBe("/");
    const sessionCookie = extractCookie(okCb, "__Host-zeron_admin");
    expect(sessionCookie).toBeTruthy();

    const meRes = await handleAdminDashboard(
      new Request("https://admin.zeron.sh/api/me", { headers: { cookie: sessionCookie! } }),
      prodEnv,
      new URL("https://admin.zeron.sh/api/me")
    );
    expect(meRes.status).toBe(200);
    const me = (await meRes.json()) as { authenticated: boolean; user: { email: string; userId: string } };
    expect(me.authenticated).toBe(true);
    expect(me.user.email).toBe("founder@zeron.sh");

    const revokedEnv: Env = { ...prodEnv, ADMIN_ACCESS: "other@zeron.sh" };
    const revokedRes = await handleAdminDashboard(
      new Request("https://admin.zeron.sh/api/errors/issues", { headers: { cookie: sessionCookie! } }),
      revokedEnv,
      new URL("https://admin.zeron.sh/api/errors/issues")
    );
    expect(revokedRes.status).toBe(403);
  });

  it("prunes expired raw events, affected users, and summary issues via retention cron without breaking FTS5", async () => {
    const now = Date.now();
    await SELF.fetch("https://edge.test/telemetry/errors", {
      method: "POST",
      headers: {
        "content-type": "application/json",
        authorization: "Bearer user_expired@org_acme"
      },
      body: JSON.stringify({
        kind: "panic",
        source: "desktop",
        message: "old crash to prune",
        createdAt: now - 10 * 86_400_000
      })
    });
    await SELF.fetch("https://edge.test/telemetry/errors", {
      method: "POST",
      headers: {
        "content-type": "application/json",
        authorization: "Bearer user_old_on_active@org_acme"
      },
      body: JSON.stringify({
        kind: "panic",
        source: "desktop",
        message: "fresh crash to keep",
        createdAt: now - 10 * 86_400_000
      })
    });
    await SELF.fetch("https://edge.test/telemetry/errors", {
      method: "POST",
      headers: {
        "content-type": "application/json",
        authorization: "Bearer user_fresh@org_acme"
      },
      body: JSON.stringify({
        kind: "panic",
        source: "desktop",
        message: "fresh crash to keep",
        createdAt: now
      })
    });

    const pruned = await runErrorRetentionCron(
      { ERRORS_DB: env.ERRORS_DB, ERROR_RETENTION_DAYS: "5" },
      now,
      true
    );
    expect(pruned.deleted).toBe(2);
    expect(pruned.deletedUsers).toBe(2);
    expect(pruned.deletedIssues).toBe(1);

    const searchOld = await SELF.fetch("https://admin.zeron.sh/api/errors/issues?q=old+crash+prune", {
      headers: { authorization: `Bearer ${env.ADMIN_TOKEN}` }
    });
    const oldData = (await searchOld.json()) as { total: number; issues: { id: string }[] };
    expect(oldData.total).toBe(0);
    expect(oldData.issues).toHaveLength(0);

    const searchFresh = await SELF.fetch("https://admin.zeron.sh/api/errors/issues?q=fresh+crash+keep", {
      headers: { authorization: `Bearer ${env.ADMIN_TOKEN}` }
    });
    const freshData = (await searchFresh.json()) as {
      total: number;
      issues: { id: string; eventCount: number; affectedUsers: number }[];
    };
    expect(freshData.total).toBe(1);
    expect(freshData.issues[0]!.eventCount).toBe(1);
    expect(freshData.issues[0]!.affectedUsers).toBe(1);

    const freshDetail = (await (
      await SELF.fetch(`https://admin.zeron.sh/api/errors/issues/${freshData.issues[0]!.id}`, {
        headers: { authorization: `Bearer ${env.ADMIN_TOKEN}` }
      })
    ).json()) as { events: unknown[]; affectedUsers: { userId: string | null }[] };
    expect(freshDetail.events).toHaveLength(1);
    expect(freshDetail.affectedUsers.map((u) => u.userId)).toEqual(["user_fresh"]);

    const remainingUsers = await env.ERRORS_DB.prepare("SELECT user_id FROM error_issue_users").all<{ user_id: string }>();
    expect((remainingUsers.results ?? []).map((r) => r.user_id)).toEqual(["user_fresh"]);
    const remainingIssues = await env.ERRORS_DB.prepare("SELECT title FROM error_issues").all<{ title: string }>();
    expect((remainingIssues.results ?? []).map((r) => r.title)).toEqual(["fresh crash to keep"]);
  });

  it("purges a deleted user's error events, issue-user records, and orphaned issues", async () => {
    await SELF.fetch("https://edge.test/telemetry/errors", {
      method: "POST",
      headers: { "content-type": "application/json", authorization: "Bearer user_gone@org_acme" },
      body: JSON.stringify({ kind: "panic", source: "desktop", message: "only gone user crash" })
    });
    await SELF.fetch("https://edge.test/telemetry/errors", {
      method: "POST",
      headers: { "content-type": "application/json", authorization: "Bearer user_gone@org_acme" },
      body: JSON.stringify({ kind: "panic", source: "desktop", message: "shared crash" })
    });
    await SELF.fetch("https://edge.test/telemetry/errors", {
      method: "POST",
      headers: { "content-type": "application/json", authorization: "Bearer user_stay@org_acme" },
      body: JSON.stringify({ kind: "panic", source: "desktop", message: "shared crash" })
    });

    await purgeUserErrors({ ERRORS_DB: env.ERRORS_DB }, "user_gone");

    const issues = await env.ERRORS_DB.prepare("SELECT title, event_count, affected_users FROM error_issues").all<{
      title: string;
      event_count: number;
      affected_users: number;
    }>();
    expect(issues.results).toEqual([{ title: "shared crash", event_count: 1, affected_users: 1 }]);
    const users = await env.ERRORS_DB.prepare("SELECT user_id FROM error_issue_users").all<{ user_id: string }>();
    expect(users.results).toEqual([{ user_id: "user_stay" }]);
    const events = await env.ERRORS_DB.prepare("SELECT user_id FROM error_events").all<{ user_id: string }>();
    expect(events.results).toEqual([{ user_id: "user_stay" }]);
  });

  it("captures unhandled Worker exceptions via captureWorkerError and defaults native_crash to fatal", async () => {
    const boom = new TypeError("Cannot read properties of undefined (reading 'orgId')");
    await captureWorkerError(
      { ERRORS_DB: env.ERRORS_DB },
      boom,
      { handler: "fetch", method: "POST", path: "/cloud/org_123/wake?token=secret_abc123456789", host: "edge.zeron.sh" }
    );

    const nativeRes = await SELF.fetch("https://edge.test/telemetry/errors", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({
        kind: "native_crash",
        source: "desktop",
        message: "EXC_BAD_ACCESS (SIGSEGV) at KERN_INVALID_ADDRESS",
        platform: "macos"
      })
    });
    expect(nativeRes.status).toBe(202);

    const listRes = await SELF.fetch("https://admin.zeron.sh/api/errors/issues?status=all", {
      headers: { authorization: `Bearer ${env.ADMIN_TOKEN}` }
    });
    expect(listRes.status).toBe(200);
    const data = (await listRes.json()) as {
      issues: { kind: string; severity: string; source: string; sampleLocation: string | null; title: string }[];
    };

    const workerIssue = data.issues.find((i) => i.kind === "worker_error");
    expect(workerIssue).toBeTruthy();
    expect(workerIssue!.source).toBe("edge");
    expect(workerIssue!.severity).toBe("error");
    expect(workerIssue!.sampleLocation).toBe("POST /cloud/org_123/wake");
    expect(workerIssue!.title).toContain("TypeError");

    const nativeIssue = data.issues.find((i) => i.kind === "native_crash");
    expect(nativeIssue).toBeTruthy();
    expect(nativeIssue!.severity).toBe("fatal");
    expect(nativeIssue!.source).toBe("desktop");
  });

  it("handles DO boundaries, non-DO errors, write non-retryability, and grouped outage telemetry at Worker entry", async () => {
    const makeCtx = () => {
      const pending: Promise<unknown>[] = [];
      const ctx = {
        waitUntil: (p: Promise<unknown>) => {
          pending.push(p);
        },
        passThroughOnException: () => {}
      } as unknown as ExecutionContext;
      return { ctx, flush: () => Promise.all(pending) };
    };

    const devAuthHeader = { authorization: "Bearer user_1@org_1" };

    // 1. Non-DO R2 failure with "Network connection lost while reading R2" MUST return 500 and be captured as error.
    {
      const { ctx, flush } = makeCtx();
      const testEnv = {
        ...env,
        RELEASES: {
          get: async () => {
            throw new Error("Network connection lost while reading R2");
          }
        }
      } as unknown as Env;
      const res = await worker.fetch(new Request("https://edge.zeron.sh/releases/latest.txt"), testEnv, ctx);
      await flush();
      expect(res.status).toBe(500);
      expect(res.headers.get("retry-after")).toBeNull();
    }

    // 2. Non-DO error with `{ retryable: true }` MUST return 500 and be captured as error.
    {
      const { ctx, flush } = makeCtx();
      const testEnv = {
        ...env,
        RELEASES: {
          get: async () => {
            throw Object.assign(new Error("Upstream bucket failure"), { retryable: true });
          }
        }
      } as unknown as Env;
      const res = await worker.fetch(new Request("https://edge.zeron.sh/releases/manifest.json"), testEnv, ctx);
      await flush();
      expect(res.status).toBe(500);
    }

    // 3. Single transient GET /device/cloud-<uuid>/status blip retries once and returns 200 with zero captured issues.
    {
      const { ctx, flush } = makeCtx();
      let calls = 0;
      const testEnv = {
        ...env,
        AUTH_MODE: "dev",
        DEVICE_ROOMS: {
          idFromName: (n: string) => n,
          get: () => ({
            fetch: async () => {
              calls += 1;
              if (calls === 1) throw new Error("Network connection lost.");
              return new Response(JSON.stringify({ online: true }), { status: 200 });
            }
          })
        }
      } as unknown as Env;
      const res = await worker.fetch(
        new Request("https://edge.zeron.sh/device/cloud-550e8400-e29b-41d4-a716-446655440000/status", {
          headers: devAuthHeader
        }),
        testEnv,
        ctx
      );
      await flush();
      expect(res.status).toBe(200);
      expect(calls).toBe(2);
    }

    // 4. Prolonged GET /device/cloud-<uuid>/status outage (both attempts fail) returns 503 retryable + Retry-After
    //    AND records ONE grouped warning across distinct cloud UUIDs.
    for (const uuid of [
      "550e8400-e29b-41d4-a716-446655440000",
      "11111111-2222-3333-4444-555555555555"
    ]) {
      const { ctx, flush } = makeCtx();
      const testEnv = {
        ...env,
        AUTH_MODE: "dev",
        DEVICE_ROOMS: {
          idFromName: (n: string) => n,
          get: () => ({
            fetch: async () => {
              throw new Error("Network connection lost.");
            }
          })
        }
      } as unknown as Env;
      const res = await worker.fetch(
        new Request(`https://edge.zeron.sh/device/cloud-${uuid}/status`, { headers: devAuthHeader }),
        testEnv,
        ctx
      );
      await flush();
      expect(res.status).toBe(503);
      expect(res.headers.get("retry-after")).toBe("1");
      expect(await res.json()).toEqual({ error: "unavailable", retryable: true });
    }

    // 5. Failed POST write DO disconnect MUST NOT advertise retryable:true or Retry-After,
    //    and records a grouped warning.
    {
      const { ctx, flush } = makeCtx();
      let postCalls = 0;
      const testEnv = {
        ...env,
        AUTH_MODE: "dev",
        DEVICE_ROOMS: {
          idFromName: (n: string) => n,
          get: () => ({
            fetch: async () => {
              postCalls += 1;
              throw new Error("Network connection lost.");
            }
          })
        }
      } as unknown as Env;
      const res = await worker.fetch(
        new Request("https://edge.zeron.sh/device/cloud-550e8400-e29b-41d4-a716-446655440000/nudge", {
          method: "POST",
          headers: devAuthHeader
        }),
        testEnv,
        ctx
      );
      await flush();
      expect(postCalls).toBe(1);
      expect(res.status).toBe(503);
      expect(res.headers.get("retry-after")).toBeNull();
      expect(await res.json()).toEqual({ error: "unavailable" });
    }

    // 6. Genuine DO storage/logic error ("The Durable Object metadata was not updated") MUST return 500 + error.
    {
      const { ctx, flush } = makeCtx();
      const testEnv = {
        ...env,
        AUTH_MODE: "dev",
        DEVICE_ROOMS: {
          idFromName: (n: string) => n,
          get: () => ({
            fetch: async () => {
              throw new Error("The Durable Object metadata was not updated");
            }
          })
        }
      } as unknown as Env;
      const res = await worker.fetch(
        new Request("https://edge.zeron.sh/device/cloud-550e8400-e29b-41d4-a716-446655440000/status", {
          headers: devAuthHeader
        }),
        testEnv,
        ctx
      );
      await flush();
      expect(res.status).toBe(500);
    }

    // 7a. Direct DO RPC list read (GET /plugin-keys) retries once with a fresh stub on transient blip -> 200.
    {
      const { ctx, flush } = makeCtx();
      let stubGets = 0;
      let rpcCalls = 0;
      const testEnv = {
        ...env,
        AUTH_MODE: "dev",
        USER_DIRECTORY: {
          idFromName: (n: string) => n,
          get: () => {
            stubGets += 1;
            return {
              pluginKeys: async () => {
                rpcCalls += 1;
                if (rpcCalls === 1) throw new Error("Network connection lost.");
                return [];
              }
            };
          }
        }
      } as unknown as Env;
      const res = await worker.fetch(
        new Request("https://edge.zeron.sh/plugin-keys", { headers: devAuthHeader }),
        testEnv,
        ctx
      );
      await flush();
      expect(res.status).toBe(200);
      expect(stubGets).toBe(2);
      expect(rpcCalls).toBe(2);
    }

    // 7b. Prolonged GET /plugin-keys DO storage-reset outage across distinct Cloudflare reference ids ->
    //     503 retryable + ONE grouped warning with normalized reference token.
    for (const ref of ["vlb8kqpmf3jtli9l8bt577gc", "7qs9unvsmvrjl1pbu46uqojc"]) {
      const { ctx, flush } = makeCtx();
      let rpcCalls = 0;
      const testEnv = {
        ...env,
        AUTH_MODE: "dev",
        USER_DIRECTORY: {
          idFromName: (n: string) => n,
          get: () => ({
            pluginKeys: async () => {
              rpcCalls += 1;
              throw new Error(
                `Internal error while starting up Durable Object storage caused object to be reset; reference = ${ref}`
              );
            }
          })
        }
      } as unknown as Env;
      const res = await worker.fetch(
        new Request("https://edge.zeron.sh/plugin-keys", { headers: devAuthHeader }),
        testEnv,
        ctx
      );
      await flush();
      expect(rpcCalls).toBe(2);
      expect(res.status).toBe(503);
      expect(res.headers.get("retry-after")).toBe("1");
      expect(await res.json()).toEqual({ error: "unavailable", retryable: true });
    }

    // 7c. Direct DO RPC read (GET /plugin-keys/:key) retries once with a fresh stub on transient blip -> 200.
    const key1 = "AQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQE";
    const key2 = "AgICAgICAgICAgICAgICAgICAgICAgICAgICAgICAgI";
    {
      const { ctx, flush } = makeCtx();
      let stubGets = 0;
      let rpcCalls = 0;
      const testEnv = {
        ...env,
        AUTH_MODE: "dev",
        USER_DIRECTORY: {
          idFromName: (n: string) => n,
          get: () => {
            stubGets += 1;
            return {
              pluginKey: async () => {
                rpcCalls += 1;
                if (rpcCalls === 1) throw new Error("Network connection lost.");
                return {
                  key: key1,
                  username: "alice",
                  mine: true,
                  revoked: false,
                  verified: true,
                  fingerprint: "fp1",
                  firstSeen: 1,
                  revokedAt: null
                };
              }
            };
          }
        }
      } as unknown as Env;
      const res = await worker.fetch(
        new Request(`https://edge.zeron.sh/plugin-keys/${key1}`, { headers: devAuthHeader }),
        testEnv,
        ctx
      );
      await flush();
      expect(res.status).toBe(200);
      expect(stubGets).toBe(2);
      expect(rpcCalls).toBe(2);
    }

    // 8. Persistent direct DO RPC read disconnects across distinct keys -> 503 retryable + ONE grouped warning.
    for (const key of [key1, key2]) {
      const { ctx, flush } = makeCtx();
      let rpcCalls = 0;
      const testEnv = {
        ...env,
        AUTH_MODE: "dev",
        USER_DIRECTORY: {
          idFromName: (n: string) => n,
          get: () => ({
            pluginKey: async () => {
              rpcCalls += 1;
              throw new Error("Network connection lost.");
            }
          })
        }
      } as unknown as Env;
      const res = await worker.fetch(
        new Request(`https://edge.zeron.sh/plugin-keys/${key}`, { headers: devAuthHeader }),
        testEnv,
        ctx
      );
      await flush();
      expect(rpcCalls).toBe(2);
      expect(res.status).toBe(503);
      expect(res.headers.get("retry-after")).toBe("1");
      expect(await res.json()).toEqual({ error: "unavailable", retryable: true });
    }

    // 9. Direct DO RPC write (DELETE /plugin-keys/:key) disconnect runs once, returns 503 WITHOUT
    //    retryable:true / Retry-After, and records a grouped warning.
    {
      const { ctx, flush } = makeCtx();
      let revokeCalls = 0;
      const testEnv = {
        ...env,
        AUTH_MODE: "dev",
        USER_DIRECTORY: {
          idFromName: (n: string) => n,
          get: () => ({
            revokePluginKey: async () => {
              revokeCalls += 1;
              throw new Error("Network connection lost.");
            }
          })
        }
      } as unknown as Env;
      const res = await worker.fetch(
        new Request(`https://edge.zeron.sh/plugin-keys/${key1}`, {
          method: "DELETE",
          headers: devAuthHeader
        }),
        testEnv,
        ctx
      );
      await flush();
      expect(revokeCalls).toBe(1);
      expect(res.status).toBe(503);
      expect(res.headers.get("retry-after")).toBeNull();
      expect(await res.json()).toEqual({ error: "unavailable" });
    }

    // 10. Quota-consuming GET /username/check must NOT retry on DO disconnect (safeToRetry: false).
    {
      const { ctx, flush } = makeCtx();
      let checkCalls = 0;
      const testEnv = {
        ...env,
        AUTH_MODE: "dev",
        USER_DIRECTORY: {
          idFromName: (n: string) => n,
          get: () => ({
            checkUsername: async () => {
              checkCalls += 1;
              throw new Error("Network connection lost.");
            }
          })
        }
      } as unknown as Env;
      const res = await worker.fetch(
        new Request("https://edge.zeron.sh/username/check?username=alice", { headers: devAuthHeader }),
        testEnv,
        ctx
      );
      await flush();
      expect(checkCalls).toBe(1);
      expect(res.status).toBe(503);
      expect(res.headers.get("retry-after")).toBeNull();
      expect(await res.json()).toEqual({ error: "unavailable" });
    }

    // 11. Post-write read inside POST /admin/usernames/face retries the read internally
    //     once, and if both reads fail transiently it must NOT advertise client replay
    //     (no Retry-After / retryable: true on a POST).
    {
      const { ctx, flush } = makeCtx();
      let faceCalls = 0;
      let cardCalls = 0;
      const testEnv = {
        ...env,
        USER_DIRECTORY: {
          idFromName: (n: string) => n,
          get: () => ({
            setCardFace: async () => {
              faceCalls += 1;
              return "alice";
            },
            card: async () => {
              cardCalls += 1;
              throw new Error("Network connection lost.");
            }
          })
        }
      } as unknown as Env;
      const res = await worker.fetch(
        new Request("https://edge.zeron.sh/admin/usernames/face", {
          method: "POST",
          headers: {
            authorization: `Bearer ${env.ADMIN_TOKEN}`,
            "content-type": "application/json"
          },
          body: JSON.stringify({ userId: "user_0123456789ABCDEF", scene: 1, holo: null })
        }),
        testEnv,
        ctx
      );
      await flush();
      expect(faceCalls).toBe(1);
      expect(cardCalls).toBe(2);
      expect(res.status).toBe(503);
      expect(res.headers.get("retry-after")).toBeNull();
      expect(await res.json()).toEqual({ error: "unavailable" });

      // Even called directly without the outer HTTP method guard, the thrown
      // TransientDurableObjectError itself must mark safeToRetry: false after the write commits.
      let directErr: unknown;
      try {
        await handleUserDirectoryRoute(
          new Request("https://edge.zeron.sh/admin/usernames/face", {
            method: "POST",
            headers: {
              authorization: `Bearer ${env.ADMIN_TOKEN}`,
              "content-type": "application/json"
            },
            body: JSON.stringify({ userId: "user_0123456789ABCDEF", scene: 1, holo: null })
          }),
          testEnv,
          new URL("https://edge.zeron.sh/admin/usernames/face")
        );
      } catch (e) {
        directErr = e;
      }
      expect(directErr).toBeInstanceOf(TransientDurableObjectError);
      expect((directErr as TransientDurableObjectError).safeToRetry).toBe(false);
      expect((directErr as TransientDurableObjectError).afterRetry).toBe(true);
    }

    // 12. POST /auth/orgs existing-admin branch releases its claim outside WorkOS try/catch:
    //     a DO disconnect during release runs once and returns 503 (never retried twice or 401).
    {
      const { ctx, flush } = makeCtx();
      await workosControl("__users", { id: "user_org_existing", email: "org@zeron.sh", first_name: "Org", last_name: "Admin" });
      await workosControl("__memberships", { user_id: "user_org_existing", organization_id: "org_existing_1", role: "admin" });
      let releaseCalls = 0;
      const testEnv = {
        ...env,
        AUTH_MODE: "dev",
        WORKOS_API_KEY: "sk_workos_test",
        USER_DIRECTORY: {
          idFromName: (n: string) => n,
          get: () => ({
            claimOrgCreation: async () => ({ claimId: "claim-1" }),
            releaseOrgCreation: async () => {
              releaseCalls += 1;
              throw new Error("Network connection lost.");
            }
          })
        }
      } as unknown as Env;
      const res = await worker.fetch(
        new Request("https://edge.zeron.sh/auth/orgs", {
          method: "POST",
          headers: {
            authorization: "Bearer user_org_existing@org_existing_1",
            "content-type": "application/json"
          },
          body: JSON.stringify({ name: "My Org" })
        }),
        testEnv,
        ctx
      );
      await flush();
      expect(res.status, await res.clone().text()).toBe(503);
      expect(releaseCalls).toBe(1);
      expect(res.headers.get("retry-after")).toBeNull();
      expect(await res.json()).toEqual({ error: "unavailable" });
    }

    // 13. DO storage-reset error on GET /chat2/:id/rows must NOT retry automatically
    //     or advertise replay (because /rows runs legacy-read/wake/stale-queue mutations),
    //     while still grouping distinct chat UUIDs + Cloudflare reference ids into ONE warning.
    for (const [chatId, ref] of [
      ["4d5f03a9-e6db-411e-93d0-0e631c6f2810", "9aejfa3bhph00pk3qjlgp587"],
      ["6820c08d-6362-4f45-8c0b-cd8624801a8f", "fil2jka9dgiie71t7n45sgib"]
    ] as const) {
      const { ctx, flush } = makeCtx();
      let fetchCalls = 0;
      const testEnv = {
        ...env,
        AUTH_MODE: "dev",
        CHAT_ROOMS: {
          idFromName: (n: string) => n,
          get: () => ({
            fetch: async () => {
              fetchCalls += 1;
              throw new Error(
                `Internal error in Durable Object storage caused object to be reset; reference = ${ref}`
              );
            }
          })
        }
      } as unknown as Env;
      const res = await worker.fetch(
        new Request(`https://edge.zeron.sh/chat2/${chatId}/rows`, { headers: devAuthHeader }),
        testEnv,
        ctx
      );
      await flush();
      expect(fetchCalls).toBe(1);
      expect(res.status).toBe(503);
      expect(res.headers.get("retry-after")).toBeNull();
      expect(await res.json()).toEqual({ error: "unavailable" });
    }

    // 13b. Read-only chat endpoints (e.g. GET /chat2/:id/stats) still retry once on a
    //      transient DO disconnect and recover cleanly.
    {
      const { ctx, flush } = makeCtx();
      let fetchCalls = 0;
      const testEnv = {
        ...env,
        AUTH_MODE: "dev",
        CHAT_ROOMS: {
          idFromName: (n: string) => n,
          get: () => ({
            fetch: async () => {
              fetchCalls += 1;
              if (fetchCalls === 1) {
                throw new Error("Network connection lost.");
              }
              return new Response(JSON.stringify({ rowCount: 0 }), {
                headers: { "content-type": "application/json" }
              });
            }
          })
        }
      } as unknown as Env;
      const res = await worker.fetch(
        new Request("https://edge.zeron.sh/chat2/4d5f03a9-e6db-411e-93d0-0e631c6f2810/stats", {
          headers: devAuthHeader
        }),
        testEnv,
        ctx
      );
      await flush();
      expect(fetchCalls).toBe(2);
      expect(res.status).toBe(200);
      expect(await res.json()).toEqual({ rowCount: 0 });
    }

    // 14. Cloudflare opaque DO "internal error; reference = <id>" on GET /chat2/:id/rows
    //     is NOT retried (mutating read), returns 503 unavailable without Retry-After,
    //     and collapses across root + subagent chat IDs and base36 reference ids into ONE grouped warning.
    for (const [chatId, ref] of [
      ["4d5f03a9-e6db-411e-93d0-0e631c6f2810", "kkq31m69kpt8cqtu254t4qv7"],
      [
        "c0efd061-f914-4c73-a10d-fcdda477f1d5--sub--toolu_01WqKXj6NKLMR5twWDMqBbEH",
        "lur0uquc26t47jp96fnqec4j"
      ]
    ] as const) {
      const { ctx, flush } = makeCtx();
      let fetchCalls = 0;
      const testEnv = {
        ...env,
        AUTH_MODE: "dev",
        CHAT_ROOMS: {
          idFromName: (n: string) => n,
          get: () => ({
            fetch: async () => {
              fetchCalls += 1;
              throw new Error(`internal error; reference = ${ref}`);
            }
          })
        }
      } as unknown as Env;
      const res = await worker.fetch(
        new Request(`https://edge.zeron.sh/chat2/${chatId}/rows`, { headers: devAuthHeader }),
        testEnv,
        ctx
      );
      await flush();
      expect(fetchCalls).toBe(1);
      expect(res.status).toBe(503);
      expect(res.headers.get("retry-after")).toBeNull();
      expect(await res.json()).toEqual({ error: "unavailable" });
    }

    // 14b. Genuine Zeron application Error inside a DO (not Cloudflare's opaque reference format)
    //      is NOT retried, returns 500 internal_error, and is captured as severity=error.
    {
      const { ctx, flush } = makeCtx();
      let fetchCalls = 0;
      const testEnv = {
        ...env,
        AUTH_MODE: "dev",
        CHAT_ROOMS: {
          idFromName: (n: string) => n,
          get: () => ({
            fetch: async () => {
              fetchCalls += 1;
              throw new Error("unexpected chat room bug");
            }
          })
        }
      } as unknown as Env;
      const res = await worker.fetch(
        new Request("https://edge.zeron.sh/chat2/4d5f03a9-e6db-411e-93d0-0e631c6f2810/stats", {
          headers: devAuthHeader
        }),
        testEnv,
        ctx
      );
      await flush();
      expect(fetchCalls).toBe(1);
      expect(res.status).toBe(500);
      expect(res.headers.get("retry-after")).toBeNull();
      expect(await res.json()).toEqual({ error: "internal_error" });
    }

    // 15. PUT /auth/me/images: if R2 put fails AND the compensating dropImage rollback
    //     also hits a transient DO disconnect, the original R2 500 error is preserved as
    //     the primary error while the rollback failure is reported separately as a warning.
    {
      const { ctx, flush } = makeCtx();
      const png = Uint8Array.from(
        atob("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg=="),
        (c) => c.charCodeAt(0)
      );
      let dropCalls = 0;
      const testEnv = {
        ...env,
        AUTH_MODE: "dev",
        USER_DIRECTORY: {
          idFromName: (n: string) => n,
          get: () => ({
            reserveImage: async () => "ok",
            dropImage: async () => {
              dropCalls += 1;
              throw new Error("Network connection lost.");
            }
          })
        },
        BLOBS: {
          put: async () => {
            throw new Error("R2 image upload failed");
          }
        }
      } as unknown as Env;
      const res = await worker.fetch(
        new Request("https://edge.zeron.sh/auth/me/images", {
          method: "PUT",
          headers: {
            ...devAuthHeader,
            "content-type": "image/png"
          },
          body: png
        }),
        testEnv,
        ctx
      );
      await flush();
      expect(dropCalls).toBe(1);
      expect(res.status).toBe(500);
      expect(res.headers.get("retry-after")).toBeNull();
      expect(await res.json()).toEqual({ error: "internal_error" });
    }

    // 16. WebSocket upgrade (GET /preview/:orgId/ws) hitting a transient DO disconnect:
    //     must NOT retry automatically AND must NOT advertise retryable/Retry-After to clients
    //     because the preview room mutates device/catalog state before accepting the socket.
    {
      const { ctx, flush } = makeCtx();
      let fetchCalls = 0;
      const testEnv = {
        ...env,
        AUTH_MODE: "dev",
        PREVIEW_ROOMS: {
          idFromName: (n: string) => n,
          get: () => ({
            fetch: async () => {
              fetchCalls += 1;
              throw new Error("Network connection lost.");
            }
          })
        }
      } as unknown as Env;
      const res = await worker.fetch(
        new Request("https://edge.zeron.sh/preview/org_1/ws?device=dev-1", {
          headers: {
            ...devAuthHeader,
            upgrade: "websocket"
          }
        }),
        testEnv,
        ctx
      );
      await flush();
      expect(fetchCalls).toBe(1);
      expect(res.status).toBe(503);
      expect(res.headers.get("retry-after")).toBeNull();
      expect(await res.json()).toEqual({ error: "unavailable" });
    }

    // 17. DELETE /auth/me/images/:key across two distinct 32-hex image keys hitting a transient
    //     DO disconnect during dropImage -> single grouped warning under DELETE /auth/me/images/:key.
    for (const imgKey of ["0123456789abcdef0123456789abcdef", "fedcba9876543210fedcba9876543210"]) {
      const { ctx, flush } = makeCtx();
      let dropCalls = 0;
      const testEnv = {
        ...env,
        AUTH_MODE: "dev",
        BLOBS: {
          head: async () => ({
            customMetadata: { owner: "user_1", kind: "image" }
          }),
          delete: async () => undefined
        },
        USER_DIRECTORY: {
          idFromName: (n: string) => n,
          get: () => ({
            dropImage: async () => {
              dropCalls += 1;
              throw new Error("Network connection lost.");
            }
          })
        }
      } as unknown as Env;
      const res = await worker.fetch(
        new Request(`https://edge.zeron.sh/auth/me/images/${imgKey}`, {
          method: "DELETE",
          headers: devAuthHeader
        }),
        testEnv,
        ctx
      );
      await flush();
      expect(dropCalls).toBe(1);
      expect(res.status).toBe(503);
      expect(res.headers.get("retry-after")).toBeNull();
      expect(await res.json()).toEqual({ error: "unavailable" });
    }

    // 18a. GET /registry/:orgId/rows?device=dev-1&beat=1 mutates presence and broadcasts
    //      inside RegistryRoom, so a transient DO disconnect must NOT retry automatically
    //      and must NOT advertise retryable/Retry-After to clients.
    {
      const { ctx, flush } = makeCtx();
      let fetchCalls = 0;
      const testEnv = {
        ...env,
        AUTH_MODE: "dev",
        REGISTRY_ROOMS: {
          idFromName: (n: string) => n,
          get: () => ({
            fetch: async () => {
              fetchCalls += 1;
              throw new Error("Network connection lost.");
            }
          })
        }
      } as unknown as Env;
      const res = await worker.fetch(
        new Request("https://edge.zeron.sh/registry/org_1/rows?device=dev-1&beat=1", {
          headers: devAuthHeader
        }),
        testEnv,
        ctx
      );
      await flush();
      expect(fetchCalls).toBe(1);
      expect(res.status).toBe(503);
      expect(res.headers.get("retry-after")).toBeNull();
      expect(await res.json()).toEqual({ error: "unavailable" });
    }

    // 18b. Ordinary GET /registry/:orgId/rows (without beat=1) is read-only and still
    //      retries once on a fresh stub when a transient DO disconnect happens -> 200.
    {
      const { ctx, flush } = makeCtx();
      let fetchCalls = 0;
      const testEnv = {
        ...env,
        AUTH_MODE: "dev",
        REGISTRY_ROOMS: {
          idFromName: (n: string) => n,
          get: () => ({
            fetch: async () => {
              fetchCalls += 1;
              if (fetchCalls === 1) throw new Error("Network connection lost.");
              return new Response(JSON.stringify({ seq: 0, full: true, gcFloor: 0, rows: [], presence: {} }), {
                headers: { "content-type": "application/json" }
              });
            }
          })
        }
      } as unknown as Env;
      const res = await worker.fetch(
        new Request("https://edge.zeron.sh/registry/org_1/rows?device=dev-1", {
          headers: devAuthHeader
        }),
        testEnv,
        ctx
      );
      await flush();
      expect(fetchCalls).toBe(2);
      expect(res.status).toBe(200);
    }

    const listRes = await SELF.fetch("https://admin.zeron.sh/api/errors/issues?status=all", {
      headers: { authorization: `Bearer ${env.ADMIN_TOKEN}` }
    });
    const list = (await listRes.json()) as {
      total: number;
      issues: { eventCount: number; severity: string; fingerprint: string; sampleLocation: string | null }[];
    };
    const byFp = new Map(list.issues.map((i) => [i.fingerprint, i]));
    // Non-DO R2 and retryable:true errors were both captured as errors:
    expect(byFp.get("worker_error|edge|GET /releases/latest.txt|Error: Network connection lost while reading R2")?.severity).toBe("error");
    expect(byFp.get("worker_error|edge|GET /releases/manifest.json|Error: Upstream bucket failure")?.severity).toBe("error");
    // Genuine DO error captured as error:
    expect(byFp.get("worker_error|edge|GET /device/cloud-:id/status|Error: The Durable Object metadata was not updated")?.severity).toBe("error");
    // Prolonged GET status outage grouped across both cloud UUIDs into ONE warning issue (eventCount 2):
    const statusOutage = byFp.get("worker_error|edge|GET /device/cloud-:id/status|Error: Network connection lost.");
    expect(statusOutage?.severity).toBe("warning");
    expect(statusOutage?.eventCount).toBe(2);
    // Failed POST nudge captured as grouped warning:
    const postNudge = byFp.get("worker_error|edge|POST /device/cloud-:id/nudge|Error: Network connection lost.");
    expect(postNudge?.severity).toBe("warning");
    expect(postNudge?.eventCount).toBe(1);
    // Direct DO RPC list read (GET /plugin-keys) storage-reset grouped across reference ids into ONE warning (eventCount 2):
    const pluginKeysList = byFp.get(
      "worker_error|edge|GET /plugin-keys|Error: Internal error while starting up Durable Object storage caused object to be reset; reference = <ref>"
    );
    expect(pluginKeysList?.severity).toBe("warning");
    expect(pluginKeysList?.eventCount).toBe(2);
    // Direct DO RPC read (GET /plugin-keys/:key) grouped across distinct keys into ONE warning (eventCount 2):
    const pluginKeyRead = byFp.get("worker_error|edge|GET /plugin-keys/:key|Error: Network connection lost.");
    expect(pluginKeyRead?.severity).toBe("warning");
    expect(pluginKeyRead?.eventCount).toBe(2);
    // Direct DO RPC write (DELETE /plugin-keys/:key) captured as grouped warning (eventCount 1):
    const pluginKeyDelete = byFp.get("worker_error|edge|DELETE /plugin-keys/:key|Error: Network connection lost.");
    expect(pluginKeyDelete?.severity).toBe("warning");
    expect(pluginKeyDelete?.eventCount).toBe(1);
    // Quota-consuming GET /username/check captured as grouped warning (eventCount 1):
    const usernameCheck = byFp.get("worker_error|edge|GET /username/check|Error: Network connection lost.");
    expect(usernameCheck?.severity).toBe("warning");
    expect(usernameCheck?.eventCount).toBe(1);
    // Post-write read on POST /admin/usernames/face captured as grouped warning (eventCount 1):
    const faceWrite = byFp.get("worker_error|edge|POST /admin/usernames/face|Error: Network connection lost.");
    expect(faceWrite?.severity).toBe("warning");
    expect(faceWrite?.eventCount).toBe(1);
    // Existing-admin release on POST /auth/orgs captured as grouped warning (eventCount 1):
    const orgRelease = byFp.get("worker_error|edge|POST /auth/orgs|Error: Network connection lost.");
    expect(orgRelease?.severity).toBe("warning");
    expect(orgRelease?.eventCount).toBe(1);
    // DO storage-reset on GET /chat2/:id/rows grouped across chat UUIDs + reference ids into ONE warning (eventCount 2):
    const chatRowsReset = byFp.get(
      "worker_error|edge|GET /chat2/:id/rows|Error: Internal error in Durable Object storage caused object to be reset; reference = <ref>"
    );
    expect(chatRowsReset?.severity).toBe("warning");
    expect(chatRowsReset?.eventCount).toBe(2);
    // Cloudflare opaque DO internal error on GET /chat2/:id/rows grouped across root + subagent IDs + refs into ONE warning (eventCount 2):
    const chatRowsInternal = byFp.get(
      "worker_error|edge|GET /chat2/:id/rows|CloudflareInternalDurableObjectError: internal error; reference = <ref>"
    );
    expect(chatRowsInternal?.severity).toBe("warning");
    expect(chatRowsInternal?.eventCount).toBe(2);
    // Genuine Zeron DO application bug on GET /chat2/:id/stats stays severity=error (eventCount 1):
    const chatStatsBug = byFp.get("worker_error|edge|GET /chat2/:id/stats|Error: unexpected chat room bug");
    expect(chatStatsBug?.severity).toBe("error");
    expect(chatStatsBug?.eventCount).toBe(1);
    // PUT /auth/me/images preserves primary R2 upload failure as error and records rollback DO disconnect separately as warning:
    const imagePutErr = byFp.get("worker_error|edge|PUT /auth/me/images|Error: R2 image upload failed");
    expect(imagePutErr?.severity).toBe("error");
    expect(imagePutErr?.eventCount).toBe(1);
    const imageRollbackWarn = byFp.get("worker_error|edge|PUT /auth/me/images|Error: Network connection lost.");
    expect(imageRollbackWarn?.severity).toBe("warning");
    expect(imageRollbackWarn?.eventCount).toBe(1);
    // WebSocket upgrade on GET /preview/:orgId/ws records a grouped warning without advertising client replay:
    const previewWsWarn = byFp.get("worker_error|edge|GET /preview/:orgId/ws|Error: Network connection lost.");
    expect(previewWsWarn?.severity).toBe("warning");
    expect(previewWsWarn?.eventCount).toBe(1);
    // DELETE /auth/me/images/:key collapses distinct 32-hex image keys into ONE warning (eventCount 2):
    const imageDeleteWarn = byFp.get("worker_error|edge|DELETE /auth/me/images/:key|Error: Network connection lost.");
    expect(imageDeleteWarn?.severity).toBe("warning");
    expect(imageDeleteWarn?.eventCount).toBe(2);
    // Registry heartbeat GET /registry/:orgId/rows?beat=1 records a grouped warning without replay:
    const registryBeatWarn = byFp.get("worker_error|edge|GET /registry/:orgId/rows|Error: Network connection lost.");
    expect(registryBeatWarn?.severity).toBe("warning");
    expect(registryBeatWarn?.eventCount).toBe(1);
    expect(list.total).toBe(19);
  });

  it("reconciles stranded image quota on repeated DELETE after R2 deletion disconnects before dropImage", async () => {
    const makeCtx = () => {
      const pending: Promise<unknown>[] = [];
      const ctx = {
        waitUntil: (p: Promise<unknown>) => {
          pending.push(p);
        },
        passThroughOnException: () => {}
      } as unknown as ExecutionContext;
      return { ctx, flush: () => Promise.all(pending) };
    };
    const png = Uint8Array.from(
      atob("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg=="),
      (c) => c.charCodeAt(0)
    );
    const devEnv = { ...env, AUTH_MODE: "dev" } as unknown as Env;
    const user1Auth = { authorization: "Bearer user_1@org_1" };
    const user2Auth = { authorization: "Bearer user_2@org_1" };

    // Upload image as user_1 -> reserves quota in real UserDirectory and stores blob in R2.
    const { ctx: putCtx, flush: flushPut } = makeCtx();
    const putRes = await worker.fetch(
      new Request("https://edge.zeron.sh/auth/me/images", {
        method: "PUT",
        headers: { ...user1Auth, "content-type": "image/png" },
        body: png
      }),
      devEnv,
      putCtx
    );
    await flushPut();
    expect(putRes.status).toBe(200);
    const { key } = (await putRes.json()) as { key: string };

    // Upload a second image owned by user_2 to verify cross-user deletes stay rejected.
    const { ctx: put2Ctx, flush: flushPut2 } = makeCtx();
    const put2Res = await worker.fetch(
      new Request("https://edge.zeron.sh/auth/me/images", {
        method: "PUT",
        headers: { ...user2Auth, "content-type": "image/png" },
        body: png
      }),
      devEnv,
      put2Ctx
    );
    await flushPut2();
    expect(put2Res.status).toBe(200);
    const { key: user2Key } = (await put2Res.json()) as { key: string };

    // First DELETE by user_1 removes the R2 blob, then UserDirectory disconnects before dropImage runs.
    const { ctx: failDelCtx, flush: flushFailDel } = makeCtx();
    const disconnectedEnv = {
      ...devEnv,
      USER_DIRECTORY: {
        idFromName: (n: string) => n,
        get: () => ({
          dropImage: async () => {
            throw new Error("Network connection lost.");
          }
        })
      }
    } as unknown as Env;
    const failDelRes = await worker.fetch(
      new Request(`https://edge.zeron.sh/auth/me/images/${key}`, {
        method: "DELETE",
        headers: user1Auth
      }),
      disconnectedEnv,
      failDelCtx
    );
    await flushFailDel();
    expect(failDelRes.status).toBe(503);
    // Confirm the R2 blob is now gone while the quota reservation is still held in UserDirectory.
    expect(await env.BLOBS.head(`avatars/${key}`)).toBeNull();

    // Another user cannot reconcile user_1's stranded reservation (returns 404).
    const { ctx: otherCtx, flush: flushOther } = makeCtx();
    const otherDelRes = await worker.fetch(
      new Request(`https://edge.zeron.sh/auth/me/images/${key}`, {
        method: "DELETE",
        headers: user2Auth
      }),
      devEnv,
      otherCtx
    );
    await flushOther();
    expect(otherDelRes.status).toBe(404);

    // Repeating DELETE as the authenticated owner reconciles the stranded quota reservation -> 200.
    const { ctx: retryDelCtx, flush: flushRetryDel } = makeCtx();
    const retryDelRes = await worker.fetch(
      new Request(`https://edge.zeron.sh/auth/me/images/${key}`, {
        method: "DELETE",
        headers: user1Auth
      }),
      devEnv,
      retryDelCtx
    );
    await flushRetryDel();
    expect(retryDelRes.status).toBe(200);
    expect(await retryDelRes.json()).toEqual({ ok: true });

    // A third DELETE after quota cleanup completed returns 404.
    const { ctx: thirdDelCtx, flush: flushThirdDel } = makeCtx();
    const thirdDelRes = await worker.fetch(
      new Request(`https://edge.zeron.sh/auth/me/images/${key}`, {
        method: "DELETE",
        headers: user1Auth
      }),
      devEnv,
      thirdDelCtx
    );
    await flushThirdDel();
    expect(thirdDelRes.status).toBe(404);

    // Deleting an existing blob owned by another user still returns 404 and leaves the blob intact.
    const { ctx: foreignCtx, flush: flushForeign } = makeCtx();
    const foreignDelRes = await worker.fetch(
      new Request(`https://edge.zeron.sh/auth/me/images/${user2Key}`, {
        method: "DELETE",
        headers: user1Auth
      }),
      devEnv,
      foreignCtx
    );
    await flushForeign();
    expect(foreignDelRes.status).toBe(404);
    expect(await env.BLOBS.head(`avatars/${user2Key}`)).not.toBeNull();
  });

  it("releases image quota on lost reserveImage reply and releases org locks when acquisition throws", async () => {
    const makeCtx = () => {
      const pending: Promise<unknown>[] = [];
      const ctx = {
        waitUntil: (p: Promise<unknown>) => {
          pending.push(p);
        },
        passThroughOnException: () => {}
      } as unknown as ExecutionContext;
      return { ctx, flush: () => Promise.all(pending) };
    };
    const png = Uint8Array.from(
      atob("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg=="),
      (c) => c.charCodeAt(0)
    );
    const devEnv = { ...env, AUTH_MODE: "dev" } as unknown as Env;
    const realStub = () => env.USER_DIRECTORY.get(env.USER_DIRECTORY.idFromName("global"));

    // 1. reserveImage commits in the real UserDirectory DO, then loses its reply:
    //    putImage must call dropImage for that exact key before returning 503.
    let leakedKey: string | undefined;
    let dropCalledForKey = false;
    const reserveLostEnv = {
      ...devEnv,
      USER_DIRECTORY: {
        idFromName: (n: string) => env.USER_DIRECTORY.idFromName(n),
        get: () => ({
          reserveImage: async (uid: string, key: string, bytes: number) => {
            leakedKey = key;
            const res = await realStub().reserveImage(uid, key, bytes);
            expect(res).toBe("ok");
            throw new Error("Network connection lost.");
          },
          dropImage: async (uid: string, key: string) => {
            if (key === leakedKey) dropCalledForKey = true;
            return realStub().dropImage(uid, key);
          }
        })
      }
    } as unknown as Env;
    const { ctx: putCtx, flush: flushPut } = makeCtx();
    const putRes = await worker.fetch(
      new Request("https://edge.zeron.sh/auth/me/images", {
        method: "PUT",
        headers: {
          authorization: "Bearer dev-token",
          "x-dev-user-id": "user_reserve_lost",
          "content-type": "image/png"
        },
        body: png
      }),
      reserveLostEnv,
      putCtx
    );
    await flushPut();
    expect(putRes.status).toBe(503);
    expect(leakedKey).toBeTruthy();
    expect(dropCalledForKey).toBe(true);
    // Confirm the reservation is already dropped in the real DO (second dropImage returns false).
    expect(await realStub().dropImage("user_reserve_lost", leakedKey!)).toBe(false);

    // 2. lockOrgs acquires org_a, then org_b commits in the real UserDirectory DO and loses its reply:
    //    lockOrgs must unlock BOTH org_a and org_b before rethrowing TransientDurableObjectError.
    const lockLostEnv = {
      ...devEnv,
      USER_DIRECTORY: {
        idFromName: (n: string) => env.USER_DIRECTORY.idFromName(n),
        get: () => ({
          lockOrg: async (orgId: string, holder: string) => {
            const ok = await realStub().lockOrg(orgId, holder);
            expect(ok).toBe(true);
            if (orgId === "org_b") {
              throw new Error("Network connection lost.");
            }
            return ok;
          },
          unlockOrg: async (orgId: string, holder: string) => realStub().unlockOrg(orgId, holder)
        })
      }
    } as unknown as Env;
    await expect(lockOrgs(lockLostEnv, ["org_b", "org_a"])).rejects.toBeInstanceOf(TransientDurableObjectError);
    // Both org_a and org_b must be immediately acquirable by another holder.
    const nextHolder = await lockOrgs(devEnv, ["org_a", "org_b"]);
    expect(nextHolder).toBeDefined();
    await nextHolder!.release();
  });

  it("does not replay runner registry row polls while still retrying ordinary user reads", async () => {
    const makeCtx = () => {
      const pending: Promise<unknown>[] = [];
      const ctx = {
        waitUntil: (p: Promise<unknown>) => {
          pending.push(p);
        },
        passThroughOnException: () => {}
      } as unknown as ExecutionContext;
      return { ctx, flush: () => Promise.all(pending) };
    };

    {
      const { ctx, flush } = makeCtx();
      let runnerCalls = 0;
      const testEnv = {
        ...env,
        AUTH_MODE: "dev",
        REGISTRY_ROOMS: {
          idFromName: (n: string) => n,
          get: () => ({
            fetch: async () => {
              runnerCalls += 1;
              if (runnerCalls === 1) throw new Error("Network connection lost.");
              return new Response(JSON.stringify({ rows: [] }), { status: 200 });
            }
          })
        }
      } as unknown as Env;
      const res = await worker.fetch(
        new Request("https://edge.zeron.sh/registry/org_1/rows?after=0", {
          headers: { authorization: "Bearer runner:user_1@org_1:dev_1" }
        }),
        testEnv,
        ctx
      );
      await flush();
      expect(runnerCalls).toBe(1);
      expect(res.status).toBe(503);
      expect(res.headers.get("retry-after")).toBeNull();
      expect(await res.json()).toEqual({ error: "unavailable" });
    }

    {
      const { ctx, flush } = makeCtx();
      let userCalls = 0;
      const testEnv = {
        ...env,
        AUTH_MODE: "dev",
        REGISTRY_ROOMS: {
          idFromName: (n: string) => n,
          get: () => ({
            fetch: async () => {
              userCalls += 1;
              if (userCalls === 1) throw new Error("Network connection lost.");
              return new Response(JSON.stringify({ rows: [] }), { status: 200 });
            }
          })
        }
      } as unknown as Env;
      const res = await worker.fetch(
        new Request("https://edge.zeron.sh/registry/org_1/rows?after=0", {
          headers: { authorization: "Bearer user_1@org_1" }
        }),
        testEnv,
        ctx
      );
      await flush();
      expect(userCalls).toBe(2);
      expect(res.status).toBe(200);
      expect(await res.json()).toEqual({ rows: [] });
    }
  });

  it("returns 503 with Retry-After and grouped warning without retrying when a Durable Object is overloaded", async () => {
    const makeCtx = () => {
      const pending: Promise<unknown>[] = [];
      const ctx = {
        waitUntil: (p: Promise<unknown>) => {
          pending.push(p);
        },
        passThroughOnException: () => {}
      } as unknown as ExecutionContext;
      return { ctx, flush: () => Promise.all(pending) };
    };
    const devAuthHeader = { authorization: "Bearer user_1@org_1" };

    for (const chatId of [
      "4d5f03a9-e6db-411e-93d0-0e631c6f2810",
      "6820c08d-6362-4f45-8c0b-cd8624801a8f"
    ]) {
      const { ctx, flush } = makeCtx();
      let fetchCalls = 0;
      const testEnv = {
        ...env,
        AUTH_MODE: "dev",
        CHAT_ROOMS: {
          idFromName: (n: string) => n,
          get: () => ({
            fetch: async () => {
              fetchCalls += 1;
              throw Object.assign(new Error("Durable Object is overloaded. Requests queued for too long."), {
                retryable: true,
                overloaded: true
              });
            }
          })
        }
      } as unknown as Env;
      const res = await worker.fetch(
        new Request(`https://edge.zeron.sh/chat2/${chatId}/rows?device=phone&batchId=b1`, {
          method: "POST",
          headers: devAuthHeader,
          body: new Uint8Array([1, 2, 3])
        }),
        testEnv,
        ctx
      );
      await flush();
      expect(fetchCalls).toBe(1);
      expect(res.status).toBe(503);
      expect(res.headers.get("retry-after")).toBe("5");
      expect(await res.json()).toEqual({ error: "overloaded" });
    }

    {
      const { ctx, flush } = makeCtx();
      let statusCalls = 0;
      const testEnv = {
        ...env,
        AUTH_MODE: "dev",
        DEVICE_ROOMS: {
          idFromName: (n: string) => n,
          get: () => ({
            fetch: async () => {
              statusCalls += 1;
              throw new Error("Durable Object is overloaded. Requests queued for too long.");
            }
          })
        }
      } as unknown as Env;
      const res = await worker.fetch(
        new Request("https://edge.zeron.sh/device/cloud-550e8400-e29b-41d4-a716-446655440000/status", {
          headers: devAuthHeader
        }),
        testEnv,
        ctx
      );
      await flush();
      expect(statusCalls).toBe(1);
      expect(res.status).toBe(503);
      expect(res.headers.get("retry-after")).toBe("5");
      expect(await res.json()).toEqual({ error: "overloaded" });
    }

    const listRes = await SELF.fetch("https://admin.zeron.sh/api/errors/issues?status=all", {
      headers: { authorization: `Bearer ${env.ADMIN_TOKEN}` }
    });
    const list = (await listRes.json()) as {
      total: number;
      issues: { eventCount: number; severity: string; fingerprint: string }[];
    };
    const byFp = new Map(list.issues.map((i) => [i.fingerprint, i]));
    const chatOverload = byFp.get(
      "worker_error|edge|POST /chat2/:id/rows|Error: Durable Object is overloaded. Requests queued for too long."
    );
    expect(chatOverload?.severity).toBe("warning");
    expect(chatOverload?.eventCount).toBe(2);
    const statusOverload = byFp.get(
      "worker_error|edge|GET /device/cloud-:id/status|Error: Durable Object is overloaded. Requests queued for too long."
    );
    expect(statusOverload?.severity).toBe("warning");
    expect(statusOverload?.eventCount).toBe(1);
    expect(list.total).toBe(2);
  });

  it("handles account-level DO overload and Cloudflare internal DO errors across device WS, safe reads, cloud, vault, and runner gate", async () => {
    const makeCtx = () => {
      const pending: Promise<unknown>[] = [];
      const ctx = {
        waitUntil: (p: Promise<unknown>) => {
          pending.push(p);
        },
        passThroughOnException: () => {}
      } as unknown as ExecutionContext;
      return { ctx, flush: () => Promise.all(pending) };
    };
    const devAuthHeader = { authorization: "Bearer user_1@org_1" };

    // 1. Account-level DO overload on GET /device/:id/ws (even without `.overloaded = true`):
    //    NOT retried, returns 503 with Retry-After: 5, grouped as warning.
    {
      const { ctx, flush } = makeCtx();
      let wsCalls = 0;
      const testEnv = {
        ...env,
        AUTH_MODE: "dev",
        DEVICE_ROOMS: {
          idFromName: (n: string) => n,
          get: () => ({
            fetch: async () => {
              wsCalls += 1;
              throw new Error(
                "Your account is generating too much load on Durable Objects. Please back off and try again later."
              );
            }
          })
        }
      } as unknown as Env;
      const res = await worker.fetch(
        new Request("https://edge.zeron.sh/device/f5526b98-97a7-48d0-9324-d85df66aa381/ws?role=host", {
          headers: { ...devAuthHeader, upgrade: "websocket" }
        }),
        testEnv,
        ctx
      );
      await flush();
      expect(wsCalls).toBe(1);
      expect(res.status).toBe(503);
      expect(res.headers.get("retry-after")).toBe("5");
      expect(await res.json()).toEqual({ error: "overloaded" });
    }

    // 2. Cloudflare internal error on GET /device/:id/ws:
    //    NOT retried (WebSocket upgrade), returns 503 without Retry-After, grouped as warning.
    for (const [deviceId, ref] of [
      ["c1bbb02f-3730-4c4a-86c6-76a6d82b46c1", "fsm4902qo7ine53f5pq3kg4t"],
      ["1b86b9aa-e6ae-492b-b0b1-ecad7360e6fe", "9lj9ub26pnc0viqh7a8vda8c"]
    ] as const) {
      const { ctx, flush } = makeCtx();
      let wsCalls = 0;
      const testEnv = {
        ...env,
        AUTH_MODE: "dev",
        DEVICE_ROOMS: {
          idFromName: (n: string) => n,
          get: () => ({
            fetch: async () => {
              wsCalls += 1;
              throw new Error(`internal error; reference = ${ref}`);
            }
          })
        }
      } as unknown as Env;
      const res = await worker.fetch(
        new Request(`https://edge.zeron.sh/device/${deviceId}/ws?role=host`, {
          headers: { ...devAuthHeader, upgrade: "websocket" }
        }),
        testEnv,
        ctx
      );
      await flush();
      expect(wsCalls).toBe(1);
      expect(res.status).toBe(503);
      expect(res.headers.get("retry-after")).toBeNull();
      expect(await res.json()).toEqual({ error: "unavailable" });
    }

    // 3. Safe idempotent GET /device/:id/status recovers on fresh-stub retry after CF internal error (no issue recorded).
    {
      const { ctx, flush } = makeCtx();
      let statusCalls = 0;
      let statusStubs = 0;
      const testEnv = {
        ...env,
        AUTH_MODE: "dev",
        DEVICE_ROOMS: {
          idFromName: (n: string) => n,
          get: () => {
            statusStubs += 1;
            return {
              fetch: async () => {
                statusCalls += 1;
                if (statusCalls === 1) throw new Error("internal error; reference = jr68rgm1l138qfu7mj0m745q");
                return new Response(JSON.stringify({ hostConnected: true, hostSockets: 1 }), {
                  headers: { "content-type": "application/json" }
                });
              }
            };
          }
        }
      } as unknown as Env;
      const res = await worker.fetch(
        new Request("https://edge.zeron.sh/device/534b3804-6ba1-4696-8421-5259f6b8b215/status", {
          headers: devAuthHeader
        }),
        testEnv,
        ctx
      );
      await flush();
      expect(statusCalls).toBe(2);
      expect(statusStubs).toBe(2);
      expect(res.status).toBe(200);
      expect(await res.json()).toEqual({ hostConnected: true, hostSockets: 1 });
    }

    // 4. Exhausted safe-read CF internal error on GET /chat2/:id/stats returns 503 retryable + Retry-After: 1 + warning.
    {
      const { ctx, flush } = makeCtx();
      let statsCalls = 0;
      const testEnv = {
        ...env,
        AUTH_MODE: "dev",
        CHAT_ROOMS: {
          idFromName: (n: string) => n,
          get: () => ({
            fetch: async () => {
              statsCalls += 1;
              throw new Error("internal error; reference = lur0uquc26t47jp96fnqec4j");
            }
          })
        }
      } as unknown as Env;
      const res = await worker.fetch(
        new Request("https://edge.zeron.sh/chat2/4d5f03a9-e6db-411e-93d0-0e631c6f2810/stats", {
          headers: devAuthHeader
        }),
        testEnv,
        ctx
      );
      await flush();
      expect(statsCalls).toBe(2);
      expect(res.status).toBe(503);
      expect(res.headers.get("retry-after")).toBe("1");
      expect(await res.json()).toEqual({ error: "unavailable", retryable: true });
    }

    // 5. GET /cloud/:orgId/plan-usage overload returns 503 with Retry-After: 5 and grouped warning (not 500).
    {
      const { ctx, flush } = makeCtx();
      let usageCalls = 0;
      const testEnv = {
        ...env,
        AUTH_MODE: "dev",
        CLOUD_ACCOUNTS: {
          idFromName: (n: string) => n,
          get: () => ({
            reportedUsage: async () => {
              usageCalls += 1;
              throw new Error(
                "Your account is generating too much load on Durable Objects. Please back off and try again later."
              );
            }
          })
        }
      } as unknown as Env;
      const res = await worker.fetch(
        new Request("https://edge.zeron.sh/cloud/org_1/plan-usage", { headers: devAuthHeader }),
        testEnv,
        ctx
      );
      await flush();
      expect(usageCalls).toBe(1);
      expect(res.status).toBe(503);
      expect(res.headers.get("retry-after")).toBe("5");
      expect(await res.json()).toEqual({ error: "overloaded" });
    }

    // 6. Runner admission gate hitting RegistryRoom overload returns 503 with Retry-After: 5 AND records grouped warning.
    {
      const { ctx, flush } = makeCtx();
      const testEnv = {
        ...env,
        AUTH_MODE: "dev",
        REGISTRY_ROOMS: {
          idFromName: (n: string) => n,
          get: () => ({
            fetch: async () => {
              throw new Error("Durable Object is overloaded. Requests queued for too long.");
            }
          })
        }
      } as unknown as Env;
      const res = await worker.fetch(
        new Request("https://edge.zeron.sh/device/other-device/ws?role=client", {
          headers: { authorization: "Bearer runner:user_1@org_1:cloud-1", upgrade: "websocket" }
        }),
        testEnv,
        ctx
      );
      await flush();
      expect(res.status).toBe(503);
      expect(res.headers.get("retry-after")).toBe("5");
      expect(await res.json()).toEqual({ error: "overloaded" });
    }

    // 7. Cloud status RPC and Vault status RPC hitting DO overload return 503 + Retry-After: 5 AND record grouped warnings.
    {
      const { ctx, flush } = makeCtx();
      const testEnv = {
        ...env,
        AUTH_MODE: "dev",
        CLOUD_ACCOUNTS: {
          idFromName: (n: string) => n,
          get: () => ({
            status: async () => {
              throw new Error(
                "Your account is generating too much load on Durable Objects. Please back off and try again later."
              );
            }
          })
        }
      } as unknown as Env;
      const res = await worker.fetch(
        new Request("https://edge.zeron.sh/cloud/org_1", { headers: devAuthHeader }),
        testEnv,
        ctx
      );
      await flush();
      expect(res.status).toBe(503);
      expect(res.headers.get("retry-after")).toBe("5");
      expect(await res.json()).toEqual({ error: "overloaded" });
    }

    // Vault service-binding failures keep the generic Vault 503 response without misattributing
    // untyped service-binding RPC errors as Durable Object warnings.
    {
      const { ctx, flush } = makeCtx();
      const testEnv = {
        ...env,
        AUTH_MODE: "dev",
        VAULT: {
          status: async () => {
            throw new Error("Durable Object is overloaded. Requests queued for too long.");
          }
        }
      } as unknown as Env;
      const res = await worker.fetch(
        new Request("https://edge.zeron.sh/vault/org_1", { headers: devAuthHeader }),
        testEnv,
        ctx
      );
      await flush();
      expect(res.status).toBe(503);
      expect(res.headers.get("retry-after")).toBeNull();
      expect(await res.json()).toEqual({ error: "unavailable", message: "The credential vault is unavailable." });
    }

    // 8. Known transient DO disconnect with explicit retryable: false is NOT retried and omits Retry-After.
    {
      const { ctx, flush } = makeCtx();
      let statusCalls = 0;
      const testEnv = {
        ...env,
        AUTH_MODE: "dev",
        DEVICE_ROOMS: {
          idFromName: (n: string) => n,
          get: () => ({
            fetch: async () => {
              statusCalls += 1;
              throw Object.assign(new Error("Network connection lost."), { retryable: false });
            }
          })
        }
      } as unknown as Env;
      const res = await worker.fetch(
        new Request("https://edge.zeron.sh/device/534b3804-6ba1-4696-8421-5259f6b8b215/status", {
          headers: devAuthHeader
        }),
        testEnv,
        ctx
      );
      await flush();
      expect(statusCalls).toBe(1);
      expect(res.status).toBe(503);
      expect(res.headers.get("retry-after")).toBeNull();
      expect(await res.json()).toEqual({ error: "unavailable" });
    }

    // 9. Opaque Cloudflare DO internal errors on CloudAccount status, Stripe webhook applyBillingEvent,
    //    Vault status, and runner admission gate return 503 unavailable without retrying AND record grouped warnings.
    {
      const { ctx, flush } = makeCtx();
      let cloudStatusCalls = 0;
      const testEnv = {
        ...env,
        AUTH_MODE: "dev",
        CLOUD_ACCOUNTS: {
          idFromName: (n: string) => n,
          get: () => ({
            status: async () => {
              cloudStatusCalls += 1;
              throw new Error("internal error; reference = cld0stat1234567890abcdef");
            }
          })
        }
      } as unknown as Env;
      const res = await worker.fetch(
        new Request("https://edge.zeron.sh/cloud/org_1", { headers: devAuthHeader }),
        testEnv,
        ctx
      );
      await flush();
      expect(cloudStatusCalls).toBe(1);
      expect(res.status).toBe(503);
      expect(res.headers.get("retry-after")).toBeNull();
      expect(await res.json()).toEqual({ error: "unavailable" });
    }

    {
      const { ctx, flush } = makeCtx();
      let webhookCalls = 0;
      const secret = "whsec_test_opaque_do";
      const ts = Math.floor(Date.now() / 1000);
      const payload = JSON.stringify({
        id: "evt_opaque_1",
        type: "checkout.session.completed",
        data: {
          object: {
            id: "cs_test_1",
            mode: "subscription",
            customer: "cus_123",
            metadata: { orgId: "org_1", userId: "user_1" }
          }
        }
      });
      const sig = await signPayload(secret, ts, payload);
      const testEnv = {
        ...env,
        STRIPE_WEBHOOK_SECRET: secret,
        CLOUD_ACCOUNTS: {
          idFromName: (n: string) => n,
          get: () => ({
            applyBillingEvent: async () => {
              webhookCalls += 1;
              throw new Error("internal error; reference = str0hook1234567890abcdef");
            }
          })
        }
      } as unknown as Env;
      const res = await worker.fetch(
        new Request("https://edge.zeron.sh/stripe/webhook", {
          method: "POST",
          headers: { "content-type": "application/json", "stripe-signature": `t=${ts},v1=${sig}` },
          body: payload
        }),
        testEnv,
        ctx
      );
      await flush();
      expect(webhookCalls).toBe(1);
      expect(res.status).toBe(503);
      expect(res.headers.get("retry-after")).toBeNull();
      expect(await res.json()).toEqual({ error: "unavailable" });
    }

    {
      const { ctx, flush } = makeCtx();
      let vaultCalls = 0;
      const testEnv = {
        ...env,
        AUTH_MODE: "dev",
        VAULT: {
          status: async () => {
            vaultCalls += 1;
            throw new Error("internal error; reference = vlt0stat1234567890abcdef");
          }
        }
      } as unknown as Env;
      const res = await worker.fetch(
        new Request("https://edge.zeron.sh/vault/org_1", { headers: devAuthHeader }),
        testEnv,
        ctx
      );
      await flush();
      expect(vaultCalls).toBe(1);
      expect(res.status).toBe(503);
      expect(res.headers.get("retry-after")).toBeNull();
      expect(await res.json()).toEqual({ error: "unavailable", message: "The credential vault is unavailable." });
    }

    {
      const { ctx, flush } = makeCtx();
      let admitCalls = 0;
      const testEnv = {
        ...env,
        AUTH_MODE: "dev",
        REGISTRY_ROOMS: {
          idFromName: (n: string) => n,
          get: () => ({
            fetch: async () => {
              admitCalls += 1;
              throw new Error("internal error; reference = reg0gate1234567890abcdef");
            }
          })
        }
      } as unknown as Env;
      const res = await worker.fetch(
        new Request("https://edge.zeron.sh/device/other-device/ws?role=client", {
          headers: { authorization: "Bearer runner:user_1@org_1:cloud-1", upgrade: "websocket" }
        }),
        testEnv,
        ctx
      );
      await flush();
      expect(admitCalls).toBe(1);
      expect(res.status).toBe(503);
      expect(res.headers.get("retry-after")).toBeNull();
      expect(await res.json()).toEqual({ error: "unavailable" });
    }

    const listRes = await SELF.fetch("https://admin.zeron.sh/api/errors/issues?status=all", {
      headers: { authorization: `Bearer ${env.ADMIN_TOKEN}` }
    });
    const list = (await listRes.json()) as {
      total: number;
      issues: { eventCount: number; severity: string; fingerprint: string }[];
    };
    const byFp = new Map(list.issues.map((i) => [i.fingerprint, i]));
    expect(
      byFp.get(
        "worker_error|edge|GET /device/:id/ws|Error: Your account is generating too much load on Durable Objects. Please back off and try again later."
      )
    ).toMatchObject({ severity: "warning", eventCount: 1 });
    expect(
      byFp.get("worker_error|edge|GET /device/:id/ws|Error: Durable Object is overloaded. Requests queued for too long.")
    ).toMatchObject({ severity: "warning", eventCount: 1 });
    expect(
      byFp.get("worker_error|edge|GET /device/:id/ws|CloudflareInternalDurableObjectError: internal error; reference = <ref>")
    ).toMatchObject({
      severity: "warning",
      eventCount: 3
    });
    expect(
      byFp.get("worker_error|edge|GET /chat2/:id/stats|CloudflareInternalDurableObjectError: internal error; reference = <ref>")
    ).toMatchObject({
      severity: "warning",
      eventCount: 1
    });
    expect(
      byFp.get(
        "worker_error|edge|GET /cloud/:orgId/plan-usage|Error: Your account is generating too much load on Durable Objects. Please back off and try again later."
      )
    ).toMatchObject({ severity: "warning", eventCount: 1 });
    expect(
      byFp.get(
        "worker_error|edge|GET /cloud/:orgId|Error: Your account is generating too much load on Durable Objects. Please back off and try again later."
      )
    ).toMatchObject({ severity: "warning", eventCount: 1 });
    expect(
      byFp.get("worker_error|edge|GET /cloud/:orgId|CloudflareInternalDurableObjectError: internal error; reference = <ref>")
    ).toMatchObject({
      severity: "warning",
      eventCount: 1
    });
    expect(
      byFp.get("worker_error|edge|POST /stripe/webhook|CloudflareInternalDurableObjectError: internal error; reference = <ref>")
    ).toMatchObject({
      severity: "warning",
      eventCount: 1
    });
    // Vault service-binding failures were NOT misattributed as DO warnings:
    expect(
      byFp.has("worker_error|edge|GET /vault/:orgId|Error: Durable Object is overloaded. Requests queued for too long.")
    ).toBe(false);
    expect(
      byFp.has("worker_error|edge|GET /vault/:orgId|CloudflareInternalDurableObjectError: internal error; reference = <ref>")
    ).toBe(false);
    expect(byFp.get("worker_error|edge|GET /device/:id/status|Error: Network connection lost.")).toMatchObject({
      severity: "warning",
      eventCount: 1
    });
    // Recovered GET /device/:id/status recorded zero issues:
    expect(
      byFp.has("worker_error|edge|GET /device/:id/status|CloudflareInternalDurableObjectError: internal error; reference = <ref>")
    ).toBe(false);
    expect(list.total).toBe(9);

    // Verify stored warning event context records effective overload & replay eligibility even for plain message-only errors:
    const ctxRows = await env.ERRORS_DB.prepare(
      `SELECT i.fingerprint, e.message, e.context_json
       FROM error_events e
       JOIN error_issues i ON i.id = e.issue_id`
    ).all<{ fingerprint: string; message: string; context_json: string | null }>();
    const ctxByMsg = new Map(
      (ctxRows.results ?? []).map((r) => [
        `${r.fingerprint}::${r.message}`,
        r.context_json ? (JSON.parse(r.context_json) as Record<string, unknown>) : null
      ])
    );
    // Message-only account-level DO overload (no raw `.overloaded` property)
    expect(
      ctxByMsg.get(
        "worker_error|edge|GET /device/:id/ws|Error: Your account is generating too much load on Durable Objects. Please back off and try again later.::Error: Your account is generating too much load on Durable Objects. Please back off and try again later."
      )
    ).toMatchObject({ overloaded: true, retryable: false });
    expect(
      ctxByMsg.get(
        "worker_error|edge|GET /device/:id/ws|Error: Your account is generating too much load on Durable Objects. Please back off and try again later.::Error: Your account is generating too much load on Durable Objects. Please back off and try again later."
      )?.rawOverloaded
    ).toBeUndefined();
    // Plain opaque error exhausting safe-read retries (GET /chat2/:id/stats)
    expect(
      ctxByMsg.get(
        "worker_error|edge|GET /chat2/:id/stats|CloudflareInternalDurableObjectError: internal error; reference = <ref>::CloudflareInternalDurableObjectError: internal error; reference = lur0uquc26t47jp96fnqec4j"
      )
    ).toMatchObject({ overloaded: false, retryable: true });
    // Plain opaque error on non-retryable WebSocket upgrade (GET /device/:id/ws)
    expect(
      ctxByMsg.get(
        "worker_error|edge|GET /device/:id/ws|CloudflareInternalDurableObjectError: internal error; reference = <ref>::CloudflareInternalDurableObjectError: internal error; reference = fsm4902qo7ine53f5pq3kg4t"
      )
    ).toMatchObject({ overloaded: false, retryable: false });
    // Plain opaque error on CloudAccount status and Stripe webhook
    expect(
      ctxByMsg.get(
        "worker_error|edge|GET /cloud/:orgId|CloudflareInternalDurableObjectError: internal error; reference = <ref>::CloudflareInternalDurableObjectError: internal error; reference = cld0stat1234567890abcdef"
      )
    ).toMatchObject({ overloaded: false, retryable: false });
    expect(
      ctxByMsg.get(
        "worker_error|edge|POST /stripe/webhook|CloudflareInternalDurableObjectError: internal error; reference = <ref>::CloudflareInternalDurableObjectError: internal error; reference = str0hook1234567890abcdef"
      )
    ).toMatchObject({ overloaded: false, retryable: false });
    // Known transient DO disconnect with explicit raw `retryable: false`
    expect(
      ctxByMsg.get(
        "worker_error|edge|GET /device/:id/status|Error: Network connection lost.::Error: Network connection lost."
      )
    ).toMatchObject({ overloaded: false, retryable: false, rawRetryable: false });
  });

  it("reclassifies pre-deploy pure-DO opaque error issues via migration 0011 and retention cron while preserving mixed-binding R2/non-DO issues and keeping retention independent", async () => {
    const devAuthHeader = { authorization: "Bearer user_1@org_1" };
    // Seed pre-deploy error issues for pure DO routes (including UserDirectory /admin/badges),
    // mixed-binding routes (PUT /auth/me/photo touching R2 + UserDirectory), and non-DO routes:
    await captureWorkerError(env, new Error("internal error; reference = 5gv4ugs0g21fothdr04lt3ll"), {
      handler: "fetch",
      method: "GET",
      path: "/chat2/4d5f03a9-e6db-411e-93d0-0e631c6f2810/rows",
      host: "edge.zeron.sh",
      severity: "error"
    });
    await captureWorkerError(env, new Error("internal error; reference = fsm4902qo7ine53f5pq3kg4t"), {
      handler: "fetch",
      method: "GET",
      path: "/device/c1bbb02f-3730-4c4a-86c6-76a6d82b46c1/ws",
      host: "edge.zeron.sh",
      severity: "error"
    });
    await captureWorkerError(env, new Error("internal error; reference = bdg1234567890abcdef12345"), {
      handler: "fetch",
      method: "GET",
      path: "/admin/badges",
      host: "edge.zeron.sh",
      severity: "error"
    });
    await captureWorkerError(env, new Error("internal error; reference = r2p1234567890abcdef12345"), {
      handler: "fetch",
      method: "PUT",
      path: "/auth/me/photo",
      host: "edge.zeron.sh",
      severity: "error"
    });
    await captureWorkerError(env, new Error("internal error; reference = vlt1234567890abcdef12345"), {
      handler: "fetch",
      method: "GET",
      path: "/vault/org_1",
      host: "edge.zeron.sh",
      severity: "error"
    });
    await captureWorkerError(env, new Error("internal error; reference = non1234567890abcdef12345"), {
      handler: "fetch",
      method: "GET",
      path: "/releases/manifest.json",
      host: "edge.zeron.sh",
      severity: "error"
    });
    await captureWorkerError(env, new Error("internal error; reference = adm1234567890abcdef12345"), {
      handler: "fetch",
      method: "GET",
      path: "/admin/errors/issues",
      host: "admin.zeron.sh",
      severity: "error"
    });

    await applySqlScript(env.ERRORS_DB, reclassifyMigrationSql);

    // Simulate a rolling-deploy race: an old Worker instance records an `error` event AFTER migration 0011 ran
    // and BEFORE Worker cutover finishes on a pure DO route (GET /device/:id/ws).
    await captureWorkerError(env, new Error("internal error; reference = race5678901234abcdef5678"), {
      handler: "fetch",
      method: "GET",
      path: "/device/c1bbb02f-3730-4c4a-86c6-76a6d82b46c1/ws",
      host: "edge.zeron.sh",
      severity: "error"
    });
    const midDevice = await env.ERRORS_DB.prepare("SELECT severity FROM error_issues WHERE fingerprint = ?")
      .bind("worker_error|edge|GET /device/:id/ws|Error: internal error; reference = <ref>")
      .first<{ severity: string }>();
    expect(midDevice?.severity).toBe("error");

    // 1. Post-cutover classified DO failure on a mixed-binding route (PUT /auth/me/photo) uses distinct
    //    `CloudflareInternalDurableObjectError` provenance so it NEVER downgrades the R2 `Error` issue on that route:
    await captureWorkerError(
      env,
      new CloudflareInternalDurableObjectError(new Error("internal error; reference = dop1234567890abcdef12345"), {
        safeToRetry: false,
        afterRetry: false
      }),
      {
        handler: "fetch",
        method: "PUT",
        path: "/auth/me/photo",
        host: "edge.zeron.sh",
        severity: "warning",
        overloaded: false,
        retryable: false
      }
    );

    // 2. Post-cutover classified DO error on GET /chat2/:id/rows records its own grouped warning issue:
    const pending: Promise<unknown>[] = [];
    const ctx = {
      waitUntil: (p: Promise<unknown>) => {
        pending.push(p);
      },
      passThroughOnException: () => {}
    } as unknown as ExecutionContext;
    const testEnv = {
      ...env,
      AUTH_MODE: "dev",
      CHAT_ROOMS: {
        idFromName: (n: string) => n,
        get: () => ({
          fetch: async () => {
            throw new Error("internal error; reference = lur0uquc26t47jp96fnqec4j");
          }
        })
      }
    } as unknown as Env;
    const res = await worker.fetch(
      new Request("https://edge.zeron.sh/chat2/c0efd061-f914-4c73-a10d-fcdda477f1d5--sub--toolu_01Wq/rows", {
        headers: devAuthHeader
      }),
      testEnv,
      ctx
    );
    await Promise.all(pending);
    expect(res.status).toBe(503);

    // 3. Migration 0011 leaves ready_after = NULL so a failed or delayed deploy never consumes
    //    the grace window before cutover. Even if deploy is delayed by 12 hours, the FIRST
    //    retention cron on the newly deployed Worker only arms ready_after = cutoverNow + 1 hour
    //    and does NOT scan or mark done_at while in-flight old-Worker requests could still drain.
    const initialState = await env.ERRORS_DB.prepare(
      "SELECT ready_after, done_at FROM error_backfills WHERE name = 'cf_do_internal_warnings_v1'"
    ).first<{ ready_after: number | null; done_at: number | null }>();
    expect(initialState).toEqual({ ready_after: null, done_at: null });

    const delayedCutoverNow = Date.now() + 12 * 3_600_000;
    await runErrorRetentionCron(env, delayedCutoverNow, true);
    const armedState = await env.ERRORS_DB.prepare(
      "SELECT ready_after, done_at FROM error_backfills WHERE name = 'cf_do_internal_warnings_v1'"
    ).first<{ ready_after: number | null; done_at: number | null }>();
    expect(armedState).toEqual({
      ready_after: delayedCutoverNow + CF_DO_BACKFILL_DRAIN_MS,
      done_at: null
    });

    // Simulate a late in-flight old-Worker telemetry write arriving shortly after cutover,
    // plus another retention tick still inside the post-cutover drain window:
    await captureWorkerError(env, new Error("internal error; reference = late5678901234abcdef5678"), {
      handler: "fetch",
      method: "GET",
      path: "/device/99999999-8888-4777-8666-555555555555/ws"
    });
    await runErrorRetentionCron(env, delayedCutoverNow + CF_DO_BACKFILL_DRAIN_MS / 2, true);
    const midWindowState = await env.ERRORS_DB.prepare(
      "SELECT done_at FROM error_backfills WHERE name = 'cf_do_internal_warnings_v1'"
    ).first<{ done_at: number | null }>();
    expect(midWindowState?.done_at).toBeNull();

    // Once past ready_after (old Workers drained after actual cutover), the bounded PK-cursored
    // pass repairs the rollout-race and late-drain pure-DO issues (GET /device/:id/ws) and leaves
    // mixed-binding, Vault, and non-DO issues untouched:
    const postDrainNow = delayedCutoverNow + CF_DO_BACKFILL_DRAIN_MS + 1000;
    await runErrorRetentionCron(env, postDrainNow, true);

    const issuesRes = await env.ERRORS_DB.prepare(
      "SELECT fingerprint, severity, event_count FROM error_issues"
    ).all<{ fingerprint: string; severity: string; event_count: number }>();
    const byFp = new Map((issuesRes.results ?? []).map((r) => [r.fingerprint, r]));
    expect(byFp.get("worker_error|edge|GET /chat2/:id/rows|Error: internal error; reference = <ref>")).toEqual({
      fingerprint: "worker_error|edge|GET /chat2/:id/rows|Error: internal error; reference = <ref>",
      severity: "warning",
      event_count: 1
    });
    expect(
      byFp.get("worker_error|edge|GET /chat2/:id/rows|CloudflareInternalDurableObjectError: internal error; reference = <ref>")
    ).toEqual({
      fingerprint:
        "worker_error|edge|GET /chat2/:id/rows|CloudflareInternalDurableObjectError: internal error; reference = <ref>",
      severity: "warning",
      event_count: 1
    });
    expect(byFp.get("worker_error|edge|GET /device/:id/ws|Error: internal error; reference = <ref>")).toEqual({
      fingerprint: "worker_error|edge|GET /device/:id/ws|Error: internal error; reference = <ref>",
      severity: "warning",
      event_count: 3
    });
    expect(byFp.get("worker_error|edge|GET /admin/badges|Error: internal error; reference = <ref>")).toEqual({
      fingerprint: "worker_error|edge|GET /admin/badges|Error: internal error; reference = <ref>",
      severity: "warning",
      event_count: 1
    });
    // Mixed-binding PUT /auth/me/photo and Vault service-binding GET /vault/:orgId stay at severity=error:
    expect(byFp.get("worker_error|edge|PUT /auth/me/photo|Error: internal error; reference = <ref>")).toEqual({
      fingerprint: "worker_error|edge|PUT /auth/me/photo|Error: internal error; reference = <ref>",
      severity: "error",
      event_count: 1
    });
    expect(byFp.get("worker_error|edge|GET /vault/:orgId|Error: internal error; reference = <ref>")).toEqual({
      fingerprint: "worker_error|edge|GET /vault/:orgId|Error: internal error; reference = <ref>",
      severity: "error",
      event_count: 1
    });
    expect(
      byFp.get("worker_error|edge|PUT /auth/me/photo|CloudflareInternalDurableObjectError: internal error; reference = <ref>")
    ).toEqual({
      fingerprint:
        "worker_error|edge|PUT /auth/me/photo|CloudflareInternalDurableObjectError: internal error; reference = <ref>",
      severity: "warning",
      event_count: 1
    });
    expect(byFp.get("worker_error|edge|GET /releases/manifest.json|Error: internal error; reference = <ref>")).toEqual({
      fingerprint: "worker_error|edge|GET /releases/manifest.json|Error: internal error; reference = <ref>",
      severity: "error",
      event_count: 1
    });
    expect(byFp.get("worker_error|edge|GET /admin/errors/issues|Error: internal error; reference = <ref>")).toEqual({
      fingerprint: "worker_error|edge|GET /admin/errors/issues|Error: internal error; reference = <ref>",
      severity: "error",
      event_count: 1
    });

    // Historical event rows keep their original severities while new post-deploy events store warning:
    const eventsRes = await env.ERRORS_DB.prepare(
      "SELECT message, severity FROM error_events ORDER BY created_at ASC"
    ).all<{ message: string; severity: string }>();
    const byMsg = new Map((eventsRes.results ?? []).map((r) => [r.message, r.severity]));
    expect(byMsg.get("Error: internal error; reference = 5gv4ugs0g21fothdr04lt3ll")).toBe("error");
    expect(byMsg.get("Error: internal error; reference = fsm4902qo7ine53f5pq3kg4t")).toBe("error");
    expect(byMsg.get("Error: internal error; reference = race5678901234abcdef5678")).toBe("error");
    expect(byMsg.get("Error: internal error; reference = bdg1234567890abcdef12345")).toBe("error");
    expect(byMsg.get("Error: internal error; reference = r2p1234567890abcdef12345")).toBe("error");
    expect(byMsg.get("CloudflareInternalDurableObjectError: internal error; reference = lur0uquc26t47jp96fnqec4j")).toBe(
      "warning"
    );

    // 4. Verify backfill stops scanning error_issues permanently once done_at is set:
    const bfState = await env.ERRORS_DB.prepare(
      "SELECT cursor_id, done_at FROM error_backfills WHERE name = 'cf_do_internal_warnings_v1'"
    ).first<{ cursor_id: string; done_at: number | null }>();
    expect(bfState?.done_at).not.toBeNull();
    let backfillIssueScans = 0;
    const countingDb = new Proxy(env.ERRORS_DB, {
      get(target, prop, receiver) {
        if (prop === "prepare") {
          return (query: string) => {
            if (query.includes("FROM error_issues") && query.includes("WHERE id > ?")) {
              backfillIssueScans += 1;
            }
            return target.prepare(query);
          };
        }
        const value = Reflect.get(target, prop, receiver);
        return typeof value === "function" ? value.bind(target) : value;
      }
    });
    await runErrorRetentionCron({ ERRORS_DB: countingDb, ERROR_RETENTION_DAYS: "90" }, postDrainNow + 86_400_000, true);
    expect(backfillIssueScans).toBe(0);

    // 5. Verify retention pruning succeeds even if the post-retention backfill fails:
    const oldMs = Date.now() - 10 * 86_400_000;
    await env.ERRORS_DB.prepare("UPDATE error_events SET created_at = ? WHERE message = ?")
      .bind(oldMs, "Error: internal error; reference = non1234567890abcdef12345")
      .run();
    await env.ERRORS_DB.prepare("UPDATE error_issues SET last_seen = ? WHERE fingerprint = ?")
      .bind(oldMs, "worker_error|edge|GET /releases/manifest.json|Error: internal error; reference = <ref>")
      .run();
    const flakyDb = new Proxy(env.ERRORS_DB, {
      get(target, prop, receiver) {
        if (prop === "prepare") {
          return (query: string) => {
            if (query.includes("error_backfills")) {
              return {
                bind: () => ({
                  first: async () => {
                    throw new Error("simulated D1 backfill limit exceeded");
                  }
                })
              };
            }
            return target.prepare(query);
          };
        }
        const value = Reflect.get(target, prop, receiver);
        return typeof value === "function" ? value.bind(target) : value;
      }
    });
    const pruned = await runErrorRetentionCron({ ERRORS_DB: flakyDb, ERROR_RETENTION_DAYS: "7" }, Date.now(), true);
    expect(pruned.deleted).toBe(1);
    expect(pruned.deletedIssues).toBe(1);
  });

  it("runs the post-cutover DO backfill on non-midnight hourly cron ticks independently of daily retention", async () => {
    await captureWorkerError(env, new Error("internal error; reference = hourly1234567890abcdef12"), {
      handler: "fetch",
      method: "GET",
      path: "/device/aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee/ws"
    });
    // Seed old event that would be pruned at UTC hour 0, to confirm non-midnight ticks skip daily retention.
    const hour14 = Date.UTC(2026, 11, 10, 14, 17, 0);
    await env.ERRORS_DB.prepare("UPDATE error_events SET created_at = ?").bind(hour14 - 40 * 86_400_000).run();
    await env.ERRORS_DB.prepare("DROP TABLE IF EXISTS error_backfills").run();
    await applySqlScript(env.ERRORS_DB, reclassifyMigrationSql);
    // Simulate an issue recorded after migration 0011 by an old Worker still draining during deploy:
    await captureWorkerError(env, new Error("internal error; reference = race9999999999abcdef9999"), {
      handler: "fetch",
      method: "GET",
      path: "/device/bbbbbbbb-cccc-4ddd-8eee-ffffffffffff/ws"
    });

    // Hour 14:17 UTC (force = false): skips midnight retention AND arms ready_after = 15:17 UTC.
    const r1 = await runErrorRetentionCron({ ERRORS_DB: env.ERRORS_DB, ERROR_RETENTION_DAYS: "30" }, hour14, false);
    expect(r1).toEqual({ deleted: 0, deletedUsers: 0, deletedIssues: 0 });
    const armed = await env.ERRORS_DB.prepare(
      "SELECT ready_after, done_at FROM error_backfills WHERE name = 'cf_do_internal_warnings_v1'"
    ).first<{ ready_after: number | null; done_at: number | null }>();
    expect(armed).toEqual({ ready_after: hour14 + CF_DO_BACKFILL_DRAIN_MS, done_at: null });

    // Hour 15:17 UTC (force = false): still skips midnight retention, executes backfill, and marks done_at.
    const hour15 = hour14 + CF_DO_BACKFILL_DRAIN_MS;
    const r2 = await runErrorRetentionCron({ ERRORS_DB: env.ERRORS_DB, ERROR_RETENTION_DAYS: "30" }, hour15, false);
    expect(r2).toEqual({ deleted: 0, deletedUsers: 0, deletedIssues: 0 });
    const done = await env.ERRORS_DB.prepare(
      "SELECT done_at FROM error_backfills WHERE name = 'cf_do_internal_warnings_v1'"
    ).first<{ done_at: number | null }>();
    expect(done?.done_at).toBe(hour15);
    const issue = await env.ERRORS_DB.prepare(
      "SELECT severity FROM error_issues WHERE fingerprint = 'worker_error|edge|GET /device/:id/ws|Error: internal error; reference = <ref>'"
    ).first<{ severity: string }>();
    expect(issue?.severity).toBe("warning");
  });

  it("surfaces DO overload on GET /cloud/:orgId/models as 503 Retry-After + grouped warning while preserving non-DO fallback", async () => {
    const devAuthHeader = { authorization: "Bearer user_models@org_models_1" };
    // 1. Overloaded CloudAccount RPC must NOT be swallowed into HTTP 200 empty catalogs:
    {
      const pending: Promise<unknown>[] = [];
      const ctx = {
        waitUntil: (p: Promise<unknown>) => pending.push(p),
        passThroughOnException: () => {}
      } as unknown as ExecutionContext;
      const testEnv = {
        ...env,
        AUTH_MODE: "dev",
        CLOUD_ACCOUNTS: {
          idFromName: (n: string) => n,
          get: () => ({
            publishedModels: async () => {
              throw new Error(
                "Your account is generating too much load on Durable Objects. Please back off and try again later."
              );
            }
          })
        }
      } as unknown as Env;
      const res = await worker.fetch(
        new Request("https://edge.zeron.sh/cloud/org_models_1/models", { headers: devAuthHeader }),
        testEnv,
        ctx
      );
      await Promise.all(pending);
      expect(res.status).toBe(503);
      expect(res.headers.get("retry-after")).toBe("5");
      const issue = await env.ERRORS_DB.prepare(
        "SELECT severity, fingerprint FROM error_issues WHERE fingerprint LIKE '%GET /cloud/:orgId/models%'"
      ).first<{ severity: string; fingerprint: string }>();
      expect(issue?.severity).toBe("warning");
    }

    // 2. Non-DO application error still falls back to built-in catalog with HTTP 200:
    {
      const pending: Promise<unknown>[] = [];
      const ctx = {
        waitUntil: (p: Promise<unknown>) => pending.push(p),
        passThroughOnException: () => {}
      } as unknown as ExecutionContext;
      const testEnv = {
        ...env,
        AUTH_MODE: "dev",
        CLOUD_ACCOUNTS: {
          idFromName: (n: string) => n,
          get: () => ({
            publishedModels: async () => {
              throw new Error("corrupted catalog blob");
            }
          })
        }
      } as unknown as Env;
      const res = await worker.fetch(
        new Request("https://edge.zeron.sh/cloud/org_models_1/models", { headers: devAuthHeader }),
        testEnv,
        ctx
      );
      await Promise.all(pending);
      expect(res.status).toBe(200);
      const body = (await res.json()) as { models: Record<string, unknown>; catalogs: Record<string, unknown> };
      expect(body.models).toBeTypeOf("object");
      expect(Object.keys(body.models).length).toBeGreaterThan(0);
      expect(body.catalogs).toEqual({});
    }
  });
});
