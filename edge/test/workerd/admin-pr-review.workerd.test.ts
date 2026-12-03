import { env } from "cloudflare:test";
import { beforeAll, beforeEach, describe, expect, it } from "vitest";
import errorsMigrationSql from "../../migrations/0001_errors.sql?raw";
import pagesMigrationSql from "../../migrations/0002_pages.sql?raw";
import prReviewsMigrationSql from "../../migrations/0003_pr_reviews.sql?raw";
import { handleAdminDashboard } from "../../src/admin-ui";
import type { Env } from "../../src/env";
import {
  classifyPrRisk,
  gradeFindings,
  parseIntentManifest,
  trimDiffForPrompt
} from "../../src/pr-review-grade";

const applySql = async (db: D1Database, sql: string) => {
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

const clearPrTables = async (db: D1Database) => {
  await db.batch([
    db.prepare("DELETE FROM admin_pr_comments"),
    db.prepare("DELETE FROM admin_pr_reviews"),
    db.prepare("DELETE FROM admin_pull_requests"),
    db.prepare("DELETE FROM admin_connections"),
    db.prepare("DELETE FROM admin_settings")
  ]);
};

const makeEnv = (): Env => ({
  ...(env as unknown as Env),
  ADMIN_ACCESS: "alice@zeron.sh",
  AUTH_MODE: "workos"
});

const authHeaders = (extra?: Record<string, string>): Record<string, string> => ({
  authorization: "Bearer test-admin-token",
  origin: "https://admin.zeron.sh",
  ...extra
});

const callAdmin = (url: string, init: RequestInit | undefined, customEnv: Env, nowMs?: number) =>
  handleAdminDashboard(new Request(url, init), customEnv, new URL(url), nowMs);

const mcpCall = async (
  customEnv: Env,
  name: string,
  args: Record<string, unknown> = {}
) => {
  const res = await callAdmin(
    "https://admin.zeron.sh/mcp",
    {
      method: "POST",
      headers: {
        authorization: "Bearer test-admin-token",
        "content-type": "application/json",
        accept: "application/json"
      },
      body: JSON.stringify({
        jsonrpc: "2.0",
        id: 1,
        method: "tools/call",
        params: { name, arguments: args }
      })
    },
    customEnv
  );
  expect(res.status).toBe(200);
  return (await res.json()) as {
    result?: {
      isError?: boolean;
      structuredContent?: Record<string, unknown>;
      content?: { text: string }[];
    };
    error?: { code: number; message: string };
  };
};

describe("PR Review Dashboard, Settings, ChatGPT & GitHub Connections, PrReviewer DO + Boat VM, and MCP", () => {
  beforeAll(async () => {
    await applySql(env.ERRORS_DB, errorsMigrationSql);
    await applySql(env.ERRORS_DB, pagesMigrationSql);
    await applySql(env.ERRORS_DB, prReviewsMigrationSql);
  });

  beforeEach(async () => {
    await clearPrTables(env.ERRORS_DB);
    await fetch("https://api.github.com/__reset", { method: "POST" });
  });

  it("grades findings deterministically (Anara-style caps) and classifies PR risk accurately", () => {
    const clean = gradeFindings([]);
    expect(clean.grade).toBe("A+");
    expect(clean.score).toBe(5);
    expect(clean.penalty).toBe(0);

    const styleOnly = gradeFindings([
      {
        id: "s1",
        path: "a.ts",
        line: 1,
        severity: "style",
        category: "style",
        title: "Rename var",
        impact: "Readability",
        scenario: "Reading code",
        fix: "Rename",
        evidence: "a.ts:1",
        verified: true
      }
    ]);
    expect(styleOnly.grade).toBe("A");
    expect(styleOnly.score).toBe(5);

    const verifiedP1 = gradeFindings([
      {
        id: "f1",
        path: "edge/src/auth.ts",
        line: 14,
        severity: "P1",
        category: "security",
        title: "Prefix check",
        impact: "Auth bypass",
        scenario: "Supply matching prefix",
        fix: "Constant-time compare",
        evidence: "edge/src/auth.ts:14",
        verified: true
      }
    ]);
    expect(verifiedP1.score).toBe(3);
    expect(verifiedP1.grade).toBe("C+");

    const verifiedP0 = gradeFindings([
      {
        id: "f0",
        path: "edge/src/auth.ts",
        line: 14,
        severity: "P0",
        category: "security",
        title: "Hardcoded bypass",
        impact: "Full bypass",
        scenario: "Any request",
        fix: "Remove",
        evidence: "edge/src/auth.ts:14",
        verified: true
      }
    ]);
    expect(verifiedP0.score).toBe(0);
    expect(verifiedP0.grade).toBe("F");

    const risk = classifyPrRisk(
      [
        { filename: "edge/src/auth.ts", status: "modified", additions: 30, deletions: 12, changes: 42 },
        { filename: "edge/migrations/0009_audit.sql", status: "added", additions: 18, deletions: 0, changes: 18 }
      ],
      { additions: 48, deletions: 12 }
    );
    expect(risk.tier).toBe("high");
    expect(risk.specialists).toContain("security");
    expect(risk.specialists).toContain("infra");

    const trivial = classifyPrRisk(
      [{ filename: "README.md", status: "modified", additions: 2, deletions: 1, changes: 3 }],
      { additions: 2, deletions: 1 }
    );
    expect(trivial.tier).toBe("low");

    const manifest = parseIntentManifest("<!-- zeron-intent\n- Verify tokens with constant-time compare\n-->\nDetails");
    expect(manifest?.claims).toContain("Verify tokens with constant-time compare");

    const trimmed = trimDiffForPrompt(
      [{ filename: "a.ts", status: "modified", additions: 1, deletions: 0, changes: 1, patch: "+hello" }],
      1000
    );
    expect(trimmed.text).toContain("a.ts");
    expect(trimmed.text).toContain("+hello");
    expect(trimmed.includedFiles).toEqual(["a.ts"]);
  });

  it("manages admin settings, Zeron Bot repos, encrypted ChatGPT credentials, and personal GitHub connection", async () => {
    const customEnv = makeEnv();

    // 1. Default settings + Zeron Bot repos
    const getSettings = await callAdmin(
      "https://admin.zeron.sh/api/settings",
      { headers: authHeaders() },
      customEnv
    );
    expect(getSettings.status).toBe(200);
    const initial = (await getSettings.json()) as {
      settings: { syncedRepos: string[]; defaultModel: string; defaultReasoningEffort: string; enableBoatVm: boolean };
      models: { id: string; label: string; defaultEffort: string; efforts: string[]; reasoningLevels: string[]; isDefault?: boolean }[];
      environment: { boatConfigured: boolean };
    };
    expect(initial.settings.syncedRepos).toContain("zeronsh/zeron");
    expect(initial.settings.defaultModel).toBe("gpt-6.2-sol");
    expect(initial.models[0]?.id).toBe("gpt-6.2-sol");
    expect(initial.models[0]?.isDefault).toBe(true);
    expect(initial.models[0]?.efforts).toContain("ultra");
    expect(initial.models.some((m) => m.id === "gpt-6.2-astra")).toBe(true);
    expect(initial.models.some((m) => m.id === "gpt-6.1-terra")).toBe(true);
    expect(initial.environment.boatConfigured).toBe(true);

    const patchSettings = await callAdmin(
      "https://admin.zeron.sh/api/settings",
      {
        method: "PATCH",
        headers: authHeaders({ "content-type": "application/json" }),
        body: JSON.stringify({
          syncedRepos: ["zeronsh/zeron", "zeronsh/docs", "external-customer/private-app"],
          defaultModel: "gpt-6.2-astra",
          defaultReasoningEffort: "xhigh",
          enableBoatVm: true,
          customInstructions: "Flag any non-constant-time token check."
        })
      },
      customEnv
    );
    expect(patchSettings.status).toBe(200);
    const patched = (await patchSettings.json()) as {
      settings: { syncedRepos: string[]; defaultModel: string; defaultReasoningEffort: string; customInstructions: string };
    };
    expect(patched.settings.syncedRepos).toEqual(["zeronsh/zeron", "zeronsh/docs"]);
    expect(patched.settings.defaultModel).toBe("gpt-6.2-astra");
    expect(patched.settings.defaultReasoningEffort).toBe("xhigh");
    expect(patched.settings.customInstructions).toContain("constant-time");

    const botReposRes = await callAdmin(
      "https://admin.zeron.sh/api/github/app/repos",
      { headers: authHeaders() },
      customEnv
    );
    expect(botReposRes.status).toBe(200);
    const botRepos = (await botReposRes.json()) as { configured: boolean; slug: string; repos: { fullName: string }[] };
    expect(botRepos.configured).toBe(true);
    expect(botRepos.slug).toBe("zeronsh");
    expect(botRepos.repos.some((r) => r.fullName === "zeronsh/zeron")).toBe(true);
    expect(botRepos.repos.some((r) => r.fullName.startsWith("external-customer/"))).toBe(false);

    const connRes = await callAdmin(
      "https://admin.zeron.sh/api/connections",
      { headers: authHeaders() },
      customEnv
    );
    expect(connRes.status).toBe(200);
    const connBody = (await connRes.json()) as {
      zeronBot: { installations: { target: string; repos: { fullName: string }[] }[] };
    };
    expect(connBody.zeronBot.installations.map((i) => i.target)).toEqual(["zeronsh"]);

    // 2. ChatGPT OAuth PKCE start + API key save + encryption at rest + live test ping
    const oauthStart = await callAdmin(
      "https://admin.zeron.sh/api/connections/chatgpt/oauth/start",
      { method: "POST", headers: authHeaders() },
      customEnv
    );
    expect(oauthStart.status).toBe(200);
    const oauthBody = (await oauthStart.json()) as { authorizeUrl: string; stateToken: string };
    expect(oauthBody.authorizeUrl).toContain("https://auth.openai.com/oauth/authorize");
    expect(oauthBody.authorizeUrl).toContain("code_challenge_method=S256");
    expect(oauthBody.stateToken.length).toBeGreaterThan(20);

    const rawApiKey = "sk-test-super-secret-key-9876543210";
    const saveKey = await callAdmin(
      "https://admin.zeron.sh/api/connections/chatgpt/api-key",
      {
        method: "POST",
        headers: authHeaders({ "content-type": "application/json" }),
        body: JSON.stringify({ apiKey: rawApiKey })
      },
      customEnv
    );
    expect(saveKey.status).toBe(200);

    // Verify encrypted at rest in D1 (raw secret never appears in DB!)
    const row = await env.ERRORS_DB.prepare("SELECT encrypted_payload FROM admin_connections WHERE id = ?")
      .bind("workspace:openai_api")
      .first<{ encrypted_payload: string }>();
    expect(row?.encrypted_payload).toBeTruthy();
    expect(row?.encrypted_payload).not.toContain(rawApiKey);

    const testPing = await callAdmin(
      "https://admin.zeron.sh/api/connections/chatgpt/test",
      { method: "POST", headers: authHeaders() },
      customEnv
    );
    expect(testPing.status).toBe(200);
    const pingBody = (await testPing.json()) as { ok: boolean; provider?: string; message?: string };
    expect(pingBody.ok).toBe(true);
    expect(pingBody.provider).toBe("openai_api");
    expect(pingBody.message).toContain("verified");

    // 3. Personal GitHub Device Flow start + PAT connect + disconnect
    const ghDeviceStart = await callAdmin(
      "https://admin.zeron.sh/api/connections/github/device/start",
      { method: "POST", headers: authHeaders() },
      customEnv
    );
    expect(ghDeviceStart.status).toBe(200);
    const ghDevBody = (await ghDeviceStart.json()) as { userCode: string; flowToken: string };
    expect(ghDevBody.userCode).toBe("ZRN1-2345");
    expect(ghDevBody.flowToken).toBeTruthy();

    const savePat = await callAdmin(
      "https://admin.zeron.sh/api/connections/github/pat",
      {
        method: "POST",
        headers: authHeaders({ "content-type": "application/json" }),
        body: JSON.stringify({ token: "ghp_test_admin_personal_token_12345" })
      },
      customEnv
    );
    expect(savePat.status).toBe(200);
    const patBody = (await savePat.json()) as { ok: boolean; connection: { connected: boolean; login: string } };
    expect(patBody.ok).toBe(true);
    expect(patBody.connection.connected).toBe(true);
    expect(patBody.connection.login).toBe("alice-gh");
  });

  it("syncs PRs via Zeron Bot, posts comments & reviews as the connected admin, runs PrReviewer DO with Boat.dev VM + teardown, and exposes all MCP tools", async () => {
    const customEnv = makeEnv();

    // Connect OpenAI key (for PrReviewer DO LLM calls) & personal GitHub PAT (for commenting as @alice-gh)
    await callAdmin(
      "https://admin.zeron.sh/api/connections/chatgpt/api-key",
      {
        method: "POST",
        headers: authHeaders({ "content-type": "application/json" }),
        body: JSON.stringify({ apiKey: "sk-test-review-runner-1234567890" })
      },
      customEnv
    );
    await callAdmin(
      "https://admin.zeron.sh/api/connections/github/pat",
      {
        method: "POST",
        headers: authHeaders({ "content-type": "application/json" }),
        body: JSON.stringify({ token: "ghp_test_admin_personal_token_12345" })
      },
      customEnv
    );

    // 1. Sync PRs via Zeron Bot
    const syncRes = await callAdmin(
      "https://admin.zeron.sh/api/prs/sync",
      {
        method: "POST",
        headers: authHeaders({ "content-type": "application/json" }),
        body: JSON.stringify({ repos: ["zeronsh/zeron"], state: "all" })
      },
      customEnv
    );
    expect(syncRes.status).toBe(200);
    const syncBody = (await syncRes.json()) as { syncedCount: number; syncedRepos: string[] };
    expect(syncBody.syncedCount).toBe(2);
    expect(syncBody.syncedRepos).toContain("zeronsh/zeron");

    // 2. List PRs & fetch detail
    const listRes = await callAdmin(
      "https://admin.zeron.sh/api/prs?state=open",
      { headers: authHeaders() },
      customEnv
    );
    expect(listRes.status).toBe(200);
    const listBody = (await listRes.json()) as {
      items: { repo: string; prNumber: number; title: string }[];
      metrics: { open: number; needsReview: number };
    };
    expect(listBody.items.length).toBe(1);
    expect(listBody.items[0]?.prNumber).toBe(42);
    expect(listBody.metrics.open).toBe(1);

    const detailRes = await callAdmin(
      "https://admin.zeron.sh/api/prs/zeronsh/zeron/42?files=true",
      { headers: authHeaders() },
      customEnv
    );
    expect(detailRes.status).toBe(200);
    const detailBody = (await detailRes.json()) as {
      pr: { prNumber: number; headSha: string };
      files: { filename: string; patch?: string }[];
      connections: { github: { connected: boolean; login: string | null }; boatConfigured: boolean };
    };
    expect(detailBody.files.length).toBe(2);
    expect(detailBody.connections.github.connected).toBe(true);
    expect(detailBody.connections.github.login).toBe("alice-gh");
    expect(detailBody.connections.boatConfigured).toBe(true);

    // 3. Post issue comment + inline diff comment as the connected admin GitHub user
    const commentRes = await callAdmin(
      "https://admin.zeron.sh/api/prs/zeronsh/zeron/42/comments",
      {
        method: "POST",
        headers: authHeaders({ "content-type": "application/json" }),
        body: JSON.stringify({ body: "Looks risky, running AI review.", postAs: "user" })
      },
      customEnv
    );
    expect(commentRes.status).toBe(201);
    const commentBody = (await commentRes.json()) as { postedAs: string; comment: { authorLogin: string } };
    expect(commentBody.postedAs).toBe("@alice-gh");
    expect(commentBody.comment.authorLogin).toBe("alice-gh");

    const inlineRes = await callAdmin(
      "https://admin.zeron.sh/api/prs/zeronsh/zeron/42/comments",
      {
        method: "POST",
        headers: authHeaders({ "content-type": "application/json" }),
        body: JSON.stringify({
          body: "Do not compare only the first 8 chars!",
          path: "edge/src/auth.ts",
          line: 14,
          side: "RIGHT",
          postAs: "user"
        })
      },
      customEnv
    );
    expect(inlineRes.status).toBe(201);

    // 4. Trigger PrReviewer Durable Object review with Boat.dev VM enabled
    const triggerRes = await callAdmin(
      "https://admin.zeron.sh/api/prs/zeronsh/zeron/42/reviews",
      {
        method: "POST",
        headers: authHeaders({ "content-type": "application/json" }),
        body: JSON.stringify({
          mode: "full",
          useBoatVm: true,
          boatMachine: "default",
          focus: "Check auth token verification"
        })
      },
      customEnv
    );
    expect(triggerRes.status).toBe(202);
    const triggered = (await triggerRes.json()) as { ok: boolean; review: { id: string; status: string } };
    const reviewId = triggered.review.id;
    expect(reviewId).toMatch(/^rev_/);

    // Poll until the Durable Object finishes the multi-stage pipeline (including Boat.dev VM + verifier)
    let reviewState: {
      status: string;
      grade: string | null;
      score: number | null;
      riskTier: string | null;
      findings: { severity: string; verified: boolean; path: string }[];
      droppedFindings: { disproofBasis: string }[];
      boatSandboxId: string | null;
      boatVmStatus: string;
      boatLogs: { command: string; exitCode: number | null }[];
      errorMessage: string | null;
    } | null = null;

    for (let i = 0; i < 60; i++) {
      const pollRes = await callAdmin(
        `https://admin.zeron.sh/api/prs/zeronsh/zeron/42/reviews/${reviewId}`,
        { headers: authHeaders() },
        customEnv
      );
      expect(pollRes.status).toBe(200);
      const pollBody = (await pollRes.json()) as { review: typeof reviewState };
      reviewState = pollBody.review;
      if (reviewState && ["completed", "failed", "canceled"].includes(reviewState.status)) {
        break;
      }
      await new Promise((r) => setTimeout(r, 150));
    }

    expect(reviewState?.errorMessage).toBeNull();
    expect(reviewState?.status).toBe("completed");
    expect(reviewState?.riskTier).toBe("high");
    // Verifier confirmed P1 and disproved P2 -> grade C (score 3)
    expect(reviewState?.grade).toBe("C+");
    expect(reviewState?.score).toBe(3);
    expect(reviewState?.findings.length).toBe(1);
    expect(reviewState?.findings[0]?.severity).toBe("P1");
    expect(reviewState?.findings[0]?.verified).toBe(true);
    expect(reviewState?.droppedFindings.length).toBe(1);
    // Boat.dev VM was spun up, ran checkout + npm test, and was cleanly destroyed
    expect(reviewState?.boatSandboxId).toMatch(/^bx_/);
    expect(reviewState?.boatVmStatus).toBe("cleaned");
    expect(reviewState?.boatLogs.length).toBeGreaterThanOrEqual(2);
    expect(reviewState?.boatLogs.some((l) => l.command.includes("npm test"))).toBe(true);

    // Verify with boat-fake that the VM was actually deleted (no leaked VMs!)
    const boatStateRes = await fetch("https://boat.test/__state");
    const boatState = (await boatStateRes.json()) as {
      sandboxes: { id: string; deleted: boolean }[];
    };
    const vm = boatState.sandboxes.find((s) => s.id === reviewState?.boatSandboxId);
    expect(vm).toBeTruthy();
    expect(vm?.deleted).toBe(true);

    // 5. Publish the AI review to GitHub as REQUEST_CHANGES
    const pubRes = await callAdmin(
      "https://admin.zeron.sh/api/prs/zeronsh/zeron/42/github-review",
      {
        method: "POST",
        headers: authHeaders({ "content-type": "application/json" }),
        body: JSON.stringify({
          reviewId: reviewId,
          event: "REQUEST_CHANGES",
          includeInlineFindings: true,
          postAs: "user"
        })
      },
      customEnv
    );
    expect(pubRes.status).toBe(201);
    const pubBody = (await pubRes.json()) as { postedAs: string; githubReviewId: number };
    expect(pubBody.postedAs).toBe("@alice-gh");
    expect(pubBody.githubReviewId).toBeGreaterThan(0);

    // 6. Verify Admin MCP exposes all 10 new PR/settings tools & executes them cleanly
    const listToolsRes = await callAdmin(
      "https://admin.zeron.sh/mcp",
      {
        method: "POST",
        headers: {
          authorization: "Bearer test-admin-token",
          "content-type": "application/json"
        },
        body: JSON.stringify({ jsonrpc: "2.0", id: 1, method: "tools/list", params: {} })
      },
      customEnv
    );
    const toolsBody = (await listToolsRes.json()) as { result: { tools: { name: string }[] } };
    const toolNames = toolsBody.result.tools.map((t) => t.name);
    for (const expected of [
      "list_pull_requests",
      "sync_pull_requests",
      "get_pull_request",
      "trigger_pr_review",
      "get_pr_review",
      "list_pr_reviews",
      "post_pr_comment",
      "submit_pr_review",
      "get_admin_settings",
      "update_admin_settings"
    ]) {
      expect(toolNames).toContain(expected);
    }

    const mcpSettings = await mcpCall(customEnv, "get_admin_settings");
    expect(mcpSettings.result?.isError).toBeUndefined();
    expect(mcpSettings.result?.structuredContent?.settings).toBeTruthy();

    const mcpPrList = await mcpCall(customEnv, "list_pull_requests", { state: "open" });
    expect(mcpPrList.result?.isError).toBeUndefined();
    const mcpPrItems = mcpPrList.result?.structuredContent?.items as { prNumber: number; latestGrade: string }[];
    expect(mcpPrItems[0]?.prNumber).toBe(42);
    expect(mcpPrItems[0]?.latestGrade).toBe("C+");

    const mcpReview = await mcpCall(customEnv, "get_pr_review", { reviewId });
    expect(mcpReview.result?.isError).toBeUndefined();
    const mcpReviewObj = mcpReview.result?.structuredContent?.review as { grade: string; boatVmStatus: string };
    expect(mcpReviewObj.grade).toBe("C+");
    expect(mcpReviewObj.boatVmStatus).toBe("cleaned");
  });

  it("loads cached PR detail with zero GitHub calls (?files=0), lazy-loads diff (?onlyFiles=1), and lets the DO agent skip Boat VM when static repo tools suffice", async () => {
    const customEnv = makeEnv();

    await callAdmin(
      "https://admin.zeron.sh/api/connections/chatgpt/api-key",
      {
        method: "POST",
        headers: authHeaders({ "content-type": "application/json" }),
        body: JSON.stringify({ apiKey: "sk-test-review-runner-1234567890" })
      },
      customEnv
    );

    // Seed PR #42 into D1
    const syncRes = await callAdmin(
      "https://admin.zeron.sh/api/prs/sync",
      {
        method: "POST",
        headers: authHeaders({ "content-type": "application/json" }),
        body: JSON.stringify({ repos: ["zeronsh/zeron"], state: "open" })
      },
      customEnv
    );
    expect(syncRes.status).toBe(200);

    // Reset recorded GitHub calls so we can prove ?files=0 hits D1 only
    await fetch("https://api.github.com/__reset", { method: "POST" });

    const fastDetailRes = await callAdmin(
      "https://admin.zeron.sh/api/prs/zeronsh/zeron/42?files=0",
      { headers: authHeaders() },
      customEnv
    );
    expect(fastDetailRes.status).toBe(200);
    const fastDetail = (await fastDetailRes.json()) as {
      pr: { prNumber: number; changedFiles: number };
      files: unknown[];
    };
    expect(fastDetail.pr.prNumber).toBe(42);
    expect(fastDetail.pr.changedFiles).toBe(2);
    expect(fastDetail.files).toEqual([]);

    const ghStateAfterFast = (await (await fetch("https://api.github.com/__state")).json()) as {
      calls: { host: string; path: string }[];
    };
    expect(ghStateAfterFast.calls.filter((c) => c.host === "api.github.com")).toHaveLength(0);

    // Lazy-load diff files via ?onlyFiles=1
    const lazyFilesRes = await callAdmin(
      "https://admin.zeron.sh/api/prs/zeronsh/zeron/42?onlyFiles=1",
      { headers: authHeaders() },
      customEnv
    );
    expect(lazyFilesRes.status).toBe(200);
    const lazyFiles = (await lazyFilesRes.json()) as { files: { filename: string }[] };
    expect(lazyFiles.files.length).toBe(2);

    const triggerRes = await callAdmin(
      "https://admin.zeron.sh/api/prs/zeronsh/zeron/42/reviews",
      {
        method: "POST",
        headers: authHeaders({ "content-type": "application/json" }),
        body: JSON.stringify({
          mode: "deep",
          useBoatVm: true,
          boatMachine: "default",
          focus: "static-only inspection using DO repo tools"
        })
      },
      customEnv
    );
    expect(triggerRes.status).toBe(202);
    const triggered = (await triggerRes.json()) as { review: { id: string } };
    const reviewId = triggered.review.id;

    let reviewState: {
      status: string;
      grade: string | null;
      boatSandboxId: string | null;
      boatVmStatus: string;
      boatLogs: unknown[];
      steps: { message: string }[];
      postedToGithubAt: number | null;
      postedReviewId: string | null;
      errorMessage: string | null;
    } | null = null;

    for (let i = 0; i < 60; i++) {
      const pollRes = await callAdmin(
        `https://admin.zeron.sh/api/prs/zeronsh/zeron/42/reviews/${reviewId}`,
        { headers: authHeaders() },
        customEnv
      );
      const pollBody = (await pollRes.json()) as { review: typeof reviewState };
      reviewState = pollBody.review;
      if (reviewState && ["completed", "failed", "canceled"].includes(reviewState.status)) break;
      await new Promise((r) => setTimeout(r, 120));
    }

    expect(reviewState?.errorMessage).toBeNull();
    expect(reviewState?.status).toBe("completed");
    expect(reviewState?.grade).toBe("C+");
    // Auto-posted formatted review to GitHub by default
    expect(reviewState?.postedToGithubAt).toBeTruthy();
    expect(reviewState?.postedReviewId).toBeTruthy();
    // Agent used list_directory, search_code, get_pr_checks in the DO and NEVER started a Boat VM!
    expect(reviewState?.steps.some((s) => s.message.includes("list_directory"))).toBe(true);
    expect(reviewState?.steps.some((s) => s.message.includes("search_code"))).toBe(true);
    expect(reviewState?.steps.some((s) => s.message.includes("get_pr_checks"))).toBe(true);
    expect(reviewState?.boatSandboxId).toBeNull();
    expect(reviewState?.boatVmStatus).toBe("unused");
    expect(reviewState?.boatLogs).toEqual([]);

    const boatAfter = (await (await fetch("https://boat.test/__state")).json()) as {
      sandboxes: { id: string; env?: Record<string, string> }[];
    };
    expect(boatAfter.sandboxes.filter((s) => s.env?.ZERON_REVIEW_ID === reviewId)).toHaveLength(0);
  });

  it("prevents an in-flight GitHub token refresh from resurrecting a concurrently disconnected account", async () => {
    const { sealAdminSecret } = await import("../../src/admin-crypto");
    const { resolveAdminGithubToken } = await import("../../src/admin-github");

    const baseEnv = makeEnv();
    const userId = "admin-token";
    const rowId = `user:${userId}:github`;
    const seedNow = 1_700_000_000_000;
    const sealed = await sealAdminSecret(baseEnv, `user|${userId}|github`, {
      kind: "device_oauth",
      accessToken: "ghu_old_expiring_token",
      refreshToken: "ghr_refresh_token_123",
      expiresAt: seedNow - 10_000,
      login: "alice-gh",
      updatedAt: seedNow
    });
    await env.ERRORS_DB.prepare(
      `INSERT INTO admin_connections
         (id, scope, owner_user_id, provider, status, account_label, plan, encrypted_payload, expires_at, created_at, updated_at)
       VALUES (?, 'user', ?, 'github', 'connected', 'alice-gh', 'device_oauth', ?, ?, ?, ?)`
    )
      .bind(rowId, userId, sealed, seedNow - 10_000, seedNow, seedNow)
      .run();

    // Simulate a user disconnecting GitHub WHILE Vault is refreshing the expiring token
    const racingEnv: Env = {
      ...baseEnv,
      VAULT: {
        adminGithubRefreshUserToken: async () => {
          await callAdmin(
            "https://admin.zeron.sh/api/connections/github",
            { method: "DELETE", headers: authHeaders() },
            baseEnv,
            seedNow + 50
          );
          return {
            ok: true,
            value: {
              accessToken: "ghu_refreshed_token_new",
              refreshToken: "ghr_refresh_token_new",
              expiresAt: seedNow + 3_600_000,
              login: "alice-gh"
            }
          };
        }
      } as unknown as Env["VAULT"]
    };

    const result = await resolveAdminGithubToken(racingEnv, userId, seedNow + 100);
    expect(result.ok).toBe(false);

    // Database row must remain disconnected (never resurrected by the stale refresh!)
    const row = await env.ERRORS_DB.prepare("SELECT status FROM admin_connections WHERE id = ?")
      .bind(rowId)
      .first<{ status: string }>();
    expect(row).toBeNull();
  });
});

