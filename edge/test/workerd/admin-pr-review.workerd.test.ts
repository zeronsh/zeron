import { env, runDurableObjectAlarm, runInDurableObject } from "cloudflare:test";
import { beforeAll, beforeEach, describe, expect, it } from "vitest";
import errorsMigrationSql from "../../migrations/0001_errors.sql?raw";
import pagesMigrationSql from "../../migrations/0002_pages.sql?raw";
import prReviewsMigrationSql from "../../migrations/0003_pr_reviews.sql?raw";
import oauthAssetsMigrationSql from "../../migrations/0004_admin_oauth_and_assets.sql?raw";
import prReviewUsageMigrationSql from "../../migrations/0005_pr_review_usage.sql?raw";
import verifiedReposMigrationSql from "../../migrations/0006_verified_repos.sql?raw";
import chatgptPoolMigrationSql from "../../migrations/0007_chatgpt_pool.sql?raw";
import reviewCoverageRebaseMigrationSql from "../../migrations/0008_pr_review_coverage_and_rebase.sql?raw";
import hardeningMigrationSql from "../../migrations/0009_admin_hardening.sql?raw";
import verifiedRepoIdMigrationSql from "../../migrations/0010_verified_repo_id.sql?raw";
import {
  recordChatGptAccountUsage,
  refreshStoredChatGptToken,
  resolveAdminLlmPool
} from "../../src/admin-chatgpt";
import { sealAdminSecret } from "../../src/admin-crypto";
import { handleAdminDashboard } from "../../src/admin-ui";
import type { Env } from "../../src/env";
import { extractJsonObject } from "../../src/pr-reviewer-do";
import {
  estimateLlmCostUsd,
  extractResponseUsage
} from "../../src/pr-review-cost";
import {
  capP2Findings,
  classifyPrRisk,
  extractPerformanceClaims,
  foldOffDiffP2,
  formatGitHubReviewMarkdown,
  gradeFindings,
  parseCommentableLines,
  parseIntentManifest,
  settleFinding,
  trimDiffForPrompt,
  type ReviewCoverage,
  type ReviewFinding
} from "../../src/pr-review-grade";
import { listPullRequestFilesChecked } from "../../src/admin-github";
import { computeFilesPatchId, computePrRebaseSignature, normalizeUnifiedPatch, verifyPatchIdenticalRebase } from "../../src/pr-review-rebase";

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
    db.prepare("DELETE FROM admin_chatgpt_pool_stats"),
    db.prepare("DELETE FROM admin_refresh_locks"),
    db.prepare("DELETE FROM admin_settings"),
    db.prepare("DELETE FROM admin_verified_repos")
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
    await applySql(env.ERRORS_DB, oauthAssetsMigrationSql);
    await applySql(env.ERRORS_DB, prReviewUsageMigrationSql);
    await applySql(env.ERRORS_DB, verifiedReposMigrationSql);
    await applySql(env.ERRORS_DB, chatgptPoolMigrationSql);
    await applySql(env.ERRORS_DB, reviewCoverageRebaseMigrationSql);
    await applySql(env.ERRORS_DB, hardeningMigrationSql);
    await applySql(env.ERRORS_DB, verifiedRepoIdMigrationSql);
  });

  beforeEach(async () => {
    await clearPrTables(env.ERRORS_DB);
    await fetch("https://api.github.com/__reset", { method: "POST" });
  });

  it("serves the signed-in sidebar without loading full lists", async () => {
    const url = "https://admin.zeron.sh/api/sidebar";
    expect((await callAdmin(url, {}, makeEnv())).status).toBe(401);
    const response = await callAdmin(url, { headers: authHeaders() }, makeEnv());
    expect(response.status).toBe(200);
    expect(await response.json()).toMatchObject({
      issues: { openIssues: 0, totalIssues: 0 },
      prs: { open: 0, needsReview: 0, reviewed: 0, blockingP0P1: 0 },
      total: 0, pages: []
    });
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

  it("calibrates minor issue weights and enforces Anara settle/off-diff/P2-cap precision rules", () => {
    const mk = (over: Partial<ReviewFinding> = {}): ReviewFinding => ({
      id: "f_1",
      path: "edge/src/app.ts",
      line: 12,
      severity: "P2",
      category: "correctness",
      title: "Minor issue",
      impact: "Small impact.",
      scenario: "Edge case.",
      fix: "Tighten check.",
      evidence: "edge/src/app.ts:12",
      verified: true,
      ...over
    });

    // Five verified P2s with zero P0/P1 stay at B (4/5), never dropping to D/F
    const fiveP2s = gradeFindings(Array.from({ length: 5 }, (_, i) => mk({ id: `p2_${i}` })));
    expect(fiveP2s.score).toBe(4);
    expect(fiveP2s.grade).toBe("B");

    // 2 P1s (cross-package/concurrency) + 2 P2s score D+ (2/5), not F (1/5)
    const twoP1TwoP2 = gradeFindings([
      mk({ id: "a", severity: "P1", category: "cross-package" }),
      mk({ id: "b", severity: "P1", category: "concurrency" }),
      mk({ id: "c", severity: "P2", category: "correctness" }),
      mk({ id: "d", severity: "P2", category: "concurrency" })
    ]);
    expect(twoP1TwoP2.score).toBe(2);
    expect(twoP1TwoP2.grade).toBe("D+");

    // settleFinding: low-value-nit folds non-high-stakes P2 to style (0 penalty), protects P1/security
    const nitFolded = settleFinding(mk({ severity: "P2", category: "repo-rule" }), {
      verdict: "disproved",
      disproofBasis: "low-value-nit",
      evidence: "Optional cleanup refactor; no behavioral bug in edge/src/app.ts:12."
    });
    expect(nitFolded.kind).toBe("style");
    if (nitFolded.kind === "style") expect(nitFolded.finding.severity).toBe("style");

    const protectedSec = settleFinding(mk({ severity: "P2", category: "security" }), {
      verdict: "disproved",
      disproofBasis: "low-value-nit",
      evidence: "Optional cleanup refactor; no behavioral bug in edge/src/app.ts:12."
    });
    expect(protectedSec.kind).toBe("post");
    if (protectedSec.kind === "post") expect(protectedSec.verdict).toBe("unsure");

    // settleFinding: intentional-design drops documented trade-off, never drops P0 or AGENTS.md
    const droppedDesign = settleFinding(mk({ severity: "P1" }), {
      verdict: "disproved",
      disproofBasis: "intentional-design",
      evidence: 'PR description states: "Intentional fail-closed trade-off for v1."'
    });
    expect(droppedDesign.kind).toBe("drop");

    const protectedP0 = settleFinding(mk({ severity: "P0", category: "security" }), {
      verdict: "disproved",
      disproofBasis: "intentional-design",
      evidence: 'PR description states: "Intentional fail-closed trade-off for v1."'
    });
    expect(protectedP0.kind).toBe("post");
    if (protectedP0.kind === "post") expect(protectedP0.verdict).toBe("unsure");

    // settleFinding: omitted verdict never silently confirms (defaults to unsure, capped at P2, unverified)
    const missingVerdict = settleFinding(mk({ severity: "P1" }), undefined);
    expect(missingVerdict.kind).toBe("post");
    if (missingVerdict.kind === "post") {
      expect(missingVerdict.verdict).toBe("unsure");
      expect(missingVerdict.finding.verified).toBe(false);
      expect(missingVerdict.finding.severity).toBe("P2");
    }

    // settleFinding: tests category is capped at P2 even if confirmed as P1; guard limit lowers P1 -> P2
    const testCap = settleFinding(mk({ severity: "P1", category: "tests" }), {
      verdict: "confirmed",
      adjustedSeverity: "P1",
      evidence: "edge/src/app.ts:12"
    });
    expect(testCap.kind).toBe("post");
    if (testCap.kind === "post") expect(testCap.finding.severity).toBe("P2");

    const limitedP1 = settleFinding(mk({ severity: "P1", category: "correctness" }), {
      verdict: "confirmed",
      adjustedSeverity: "P1",
      evidence: "edge/src/app.ts:12",
      limit: "edge/src/guard.ts:40",
      limitPreventsImpact: true
    });
    expect(limitedP1.kind).toBe("post");
    if (limitedP1.kind === "post") expect(limitedP1.finding.severity).toBe("P2");

    // parseCommentableLines + foldOffDiffP2 + capP2Findings
    const commentable = parseCommentableLines([
      {
        filename: "edge/src/app.ts",
        status: "modified",
        additions: 3,
        deletions: 0,
        patch: "@@ -10,2 +10,5 @@\n const a = 1;\n+const b = 2;\n+const c = 3;\n+const d = 4;\n const e = 5;"
      }
    ]);
    expect(foldOffDiffP2(mk({ line: 12 }), commentable)).toBe(false);
    expect(foldOffDiffP2(mk({ line: 99 }), commentable)).toBe(true);
    expect(foldOffDiffP2(mk({ line: 99, category: "security" }), commentable)).toBe(false);

    const capped = capP2Findings(
      [
        mk({ id: "p1", severity: "P1", line: 12 }),
        ...Array.from({ length: 7 }, (_, i) => mk({ id: `p2_${i}`, severity: "P2", line: 12 }))
      ],
      commentable,
      5
    );
    expect(capped.kept.filter((f) => f.severity === "P1")).toHaveLength(1);
    expect(capped.kept.filter((f) => f.severity === "P2")).toHaveLength(5);
    expect(capped.overflow).toHaveLength(2);
    expect(capped.overflow.every((f) => f.severity === "style")).toBe(true);

    // formatGitHubReviewMarkdown collapses style notes into a details disclosure
    const md = formatGitHubReviewMarkdown({
      grade: "A",
      score: 5,
      penalty: 0,
      summary: "Looks good overall.",
      findings: [mk({ severity: "style", category: "style", title: "Small naming nit" })],
      droppedCount: 1,
      boatVmUsed: false
    });
    expect(md).toContain("No blocking or moderate issues found.");
    expect(md).toContain("<details><summary>Style &amp; minor notes (1)</summary>");
    expect(md).toContain("Small naming nit");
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
    expect(initial.models[0]?.id).toBe("gpt-6.3-astra");
    expect(initial.models.find((m) => m.id === "gpt-6.2-sol")?.isDefault).toBe(true);
    expect(initial.models[0]?.efforts).toContain("ultra");
    expect(initial.models.some((m) => m.id === "gpt-6.2-astra")).toBe(true);
    expect(initial.models.some((m) => m.id === "gpt-6.1-terra")).toBe(true);
    expect(initial.environment.boatConfigured).toBe(true);

    // Attempting to add an unowned external repo without GitHub connected returns 403
    const rejectExternal = await callAdmin(
      "https://admin.zeron.sh/api/settings",
      {
        method: "PATCH",
        headers: authHeaders({ "content-type": "application/json" }),
        body: JSON.stringify({
          syncedRepos: ["zeronsh/zeron", "external-customer/private-app"]
        })
      },
      customEnv
    );
    expect(rejectExternal.status).toBe(403);
    const rejectBody = (await rejectExternal.json()) as { error: string; message?: string };
    expect(rejectBody.error).toBe("github_not_connected");
    expect(rejectBody.message).toContain("external-customer/private-app");

    const patchSettings = await callAdmin(
      "https://admin.zeron.sh/api/settings",
      {
        method: "PATCH",
        headers: authHeaders({ "content-type": "application/json" }),
        body: JSON.stringify({
          syncedRepos: ["zeronsh/zeron", "zeronsh/docs"],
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
          headSha: detailBody.pr.headSha,
          baseSha: detailBody.pr.baseSha,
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
      usage: {
        inputTokens: number;
        cachedInputTokens: number;
        outputTokens: number;
        reasoningTokens: number;
        totalTokens: number;
        llmCalls: number;
        estimatedCostUsd: number;
      };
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
    // Token usage & cost were captured across primary + tool turns + specialists + verifier
    expect(reviewState?.usage.llmCalls).toBeGreaterThanOrEqual(3);
    expect(reviewState?.usage.inputTokens).toBeGreaterThanOrEqual(24_000);
    expect(reviewState?.usage.cachedInputTokens).toBeGreaterThanOrEqual(11_500);
    expect(reviewState?.usage.outputTokens).toBeGreaterThanOrEqual(2_500);
    expect(reviewState?.usage.reasoningTokens).toBeGreaterThanOrEqual(1_250);
    expect(reviewState?.usage.totalTokens).toBe(
      (reviewState?.usage.inputTokens ?? 0) + (reviewState?.usage.outputTokens ?? 0)
    );
    expect(reviewState?.usage.estimatedCostUsd).toBeGreaterThan(0);

    // Per-PR rollup & workspace metrics expose cumulative tokens and USD cost
    const listAfterRes = await callAdmin(
      "https://admin.zeron.sh/api/prs?state=all",
      { headers: authHeaders() },
      customEnv
    );
    expect(listAfterRes.status).toBe(200);
    const listAfter = (await listAfterRes.json()) as {
      items: { prNumber: number; totalReviewTokens: number; totalReviewCostUsd: number; reviewCount: number }[];
      metrics: { totalTokens: number; totalCostUsd: number; totalReviews: number };
    };
    const pr42Row = listAfter.items.find((p) => p.prNumber === 42);
    expect(pr42Row?.reviewCount).toBe(1);
    expect(pr42Row?.totalReviewTokens).toBe(reviewState?.usage.totalTokens);
    expect(pr42Row?.totalReviewCostUsd).toBeCloseTo(reviewState?.usage.estimatedCostUsd ?? 0, 5);
    expect(listAfter.metrics.totalTokens).toBe(reviewState?.usage.totalTokens);
    expect(listAfter.metrics.totalCostUsd).toBeCloseTo(reviewState?.usage.estimatedCostUsd ?? 0, 5);
    expect(listAfter.metrics.totalReviews).toBe(1);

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

  it("extracts Responses API usage and calculates Codex model costs accurately", () => {
    const parsed = extractResponseUsage({
      usage: {
        input_tokens: 100_000,
        input_tokens_details: { cached_tokens: 60_000 },
        output_tokens: 10_000,
        output_tokens_details: { reasoning_tokens: 4_000 },
        total_tokens: 110_000
      }
    });
    expect(parsed).toEqual({
      inputTokens: 100_000,
      cachedInputTokens: 60_000,
      outputTokens: 10_000,
      reasoningTokens: 4_000,
      totalTokens: 110_000
    });

    // gpt-6.2-sol: $1.75/1M uncached input, $0.175/1M cached input, $14.00/1M output
    // 40k * 1.75 + 60k * 0.175 + 10k * 14 = 0.07 + 0.0105 + 0.14 = $0.2205
    expect(estimateLlmCostUsd("gpt-6.2-sol", parsed!)).toBeCloseTo(0.2205, 6);

    // gpt-6.2-astra: $2.50/1M uncached input, $0.25/1M cached input, $20.00/1M output
    // 40k * 2.50 + 60k * 0.25 + 10k * 20 = 0.10 + 0.015 + 0.20 = $0.315
    expect(estimateLlmCostUsd("gpt-6.2-astra", parsed!)).toBeCloseTo(0.315, 6);

    // gpt-6-luna: $0.40/1M uncached input, $0.04/1M cached input, $2.00/1M output
    // 40k * 0.40 + 60k * 0.04 + 10k * 2.0 = 0.016 + 0.0024 + 0.02 = $0.0384
    expect(estimateLlmCostUsd("gpt-6-luna", parsed!)).toBeCloseTo(0.0384, 6);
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

  it("self-heals interrupted reviews via DO watchdog alarm, PR list/detail reads, and missing-DO reconciliation", async () => {
    const customEnv = makeEnv();
    const now = Date.now();

    // Seed PR #42 into D1
    await callAdmin(
      "https://admin.zeron.sh/api/prs/sync",
      {
        method: "POST",
        headers: authHeaders({ "content-type": "application/json" }),
        body: JSON.stringify({ repos: ["zeronsh/zeron"], state: "open" })
      },
      customEnv
    );

    const seedStuckReviewInD1 = async (reviewId: string, status: "running" | "queued", createdAt: number) => {
      await env.ERRORS_DB.prepare(
        `INSERT INTO admin_pr_reviews
           (id, repo, pr_number, head_sha, base_sha, status, stage, mode, model, provider,
            use_boat_vm, boat_vm_status, steps_json, triggered_by_user_id, triggered_by_email, created_at, started_at)
         VALUES (?, 'zeronsh/zeron', 42, 'head2222', 'base1111', ?, 'specialists', 'full', 'gpt-6.2-sol', 'chatgpt',
                 0, 'unused', ?, 'u1', 'alice@zeron.sh', ?, ?)`
      )
        .bind(
          reviewId,
          status,
          JSON.stringify([{ ts: createdAt, stage: "specialists", message: "Tool · get_file_patch(a.ts)" }]),
          createdAt,
          createdAt
        )
        .run();
    };

    const seedOrphanedDoState = async (reviewId: string, startedAt: number) => {
      const stub = customEnv.PR_REVIEWERS!.get(customEnv.PR_REVIEWERS!.idFromName(`rev/${reviewId}`));
      await runInDurableObject(stub, async (_instance, state) => {
        const persisted = {
          reviewId,
          repo: "zeronsh/zeron",
          prNumber: 42,
          headSha: "head2222",
          baseSha: "base1111",
          status: "running",
          stage: "specialists",
          mode: "full",
          focus: null,
          model: "gpt-6.2-sol",
          provider: "chatgpt",
          riskTier: "high",
          specialists: ["security"],
          useBoatVm: false,
          boatSandboxId: null,
          boatVmStatus: "unused",
          boatLogs: [],
          summary: null,
          prImpact: null,
          score: null,
          grade: null,
          penalty: null,
          findings: [],
          droppedFindings: [],
          resolved: [],
          steps: [{ ts: startedAt, stage: "specialists", message: "Tool · get_file_patch(a.ts)" }],
          usage: {
            inputTokens: 0,
            cachedInputTokens: 0,
            outputTokens: 0,
            reasoningTokens: 0,
            totalTokens: 0,
            llmCalls: 0,
            estimatedCostUsd: 0
          },
          errorMessage: null,
          postedToGithubAt: null,
          postedReviewId: null,
          postedBy: null,
          startedAt,
          completedAt: null,
          lastHeartbeatAt: startedAt,
          canceled: false
        };
        state.storage.sql.exec(
          `INSERT INTO review_state (id, state_json, updated_at) VALUES ('current', ?, ?)
           ON CONFLICT(id) DO UPDATE SET state_json = excluded.state_json, updated_at = excluded.updated_at`,
          JSON.stringify(persisted),
          startedAt
        );
        await state.storage.setAlarm(Date.now() + 60_000);
      });
      return stub;
    };

    // 1. Orphaned DO healed automatically by watchdog alarm()
    await seedStuckReviewInD1("rev_orphaned_alarm", "running", now - 90_000);
    const alarmStub = await seedOrphanedDoState("rev_orphaned_alarm", now - 90_000);
    const alarmRan = await runDurableObjectAlarm(alarmStub);
    expect(alarmRan).toBe(true);

    const alarmRow = await env.ERRORS_DB.prepare(
      `SELECT status, stage, error_message, completed_at FROM admin_pr_reviews WHERE id = ?`
    )
      .bind("rev_orphaned_alarm")
      .first<{ status: string; stage: string; error_message: string | null; completed_at: number | null }>();
    expect(alarmRow?.status).toBe("failed");
    expect(alarmRow?.stage).toBe("failed");
    expect(alarmRow?.error_message).toContain("worker restarted or evicted");
    expect(alarmRow?.completed_at).toBeTruthy();

    // 2. Orphaned DO healed immediately on GET /api/prs list (activeRuns drops to 0)
    await seedStuckReviewInD1("rev_orphaned_list", "running", now - 120_000);
    await seedOrphanedDoState("rev_orphaned_list", now - 120_000);

    const listRes = await callAdmin("https://admin.zeron.sh/api/prs?state=all", { headers: authHeaders() }, customEnv);
    expect(listRes.status).toBe(200);
    const listBody = (await listRes.json()) as { metrics: { activeRuns: number } };
    expect(listBody.metrics.activeRuns).toBe(0);

    const listRow = await env.ERRORS_DB.prepare(`SELECT status FROM admin_pr_reviews WHERE id = ?`)
      .bind("rev_orphaned_list")
      .first<{ status: string }>();
    expect(listRow?.status).toBe("failed");

    // 3. Stale queued review with NO Durable Object state healed on poll
    await seedStuckReviewInD1("rev_missing_do", "queued", now - 60_000);
    const pollMissingRes = await callAdmin(
      "https://admin.zeron.sh/api/prs/zeronsh/zeron/42/reviews/rev_missing_do",
      { headers: authHeaders() },
      customEnv,
      now
    );
    expect(pollMissingRes.status).toBe(200);
    const pollMissingBody = (await pollMissingRes.json()) as {
      review: { status: string; errorMessage: string | null };
    };
    expect(pollMissingBody.review.status).toBe("failed");
    expect(pollMissingBody.review.errorMessage).toContain("worker state was lost");
  });

  it("falls back from REQUEST_CHANGES + inline comments + stale commit_id to COMMENT on GitHub HTTP 422", async () => {
    const { submitGitHubPullReview } = await import("../../src/admin-github");

    const res = await submitGitHubPullReview("ghs_bot_write_token", "zeronsh/zeron", 42, {
      commitId: "stale_sha_1234",
      body: "force-422-fallback formatted review summary",
      event: "REQUEST_CHANGES",
      comments: [{ path: "edge/src/auth.ts", line: 999, body: "Off-diff anchor" }]
    });

    expect(res.ok).toBe(true);
    if (res.ok) {
      expect(res.id).toBeGreaterThan(0);
      expect(res.fallbackWithoutInline).toBe(true);
      expect(res.effectiveEvent).toBe("COMMENT");
    }

    const ghState = (await (await fetch("https://api.github.com/__state")).json()) as {
      calls: { method: string; path: string; body?: { event?: string; commit_id?: string; comments?: unknown[] } }[];
    };
    const reviewPosts = ghState.calls.filter(
      (c) => c.method === "POST" && c.path === "/repos/zeronsh/zeron/pulls/42/reviews"
    );
    expect(reviewPosts).toHaveLength(3);
    expect(reviewPosts[0]?.body?.comments?.length).toBe(1);
    expect(reviewPosts[1]?.body?.comments).toBeUndefined();
    expect(reviewPosts[1]?.body?.event).toBe("REQUEST_CHANGES");
    expect(reviewPosts[2]?.body?.event).toBe("COMMENT");
    expect(reviewPosts[2]?.body?.commit_id).toBeUndefined();
  });

  it("resumes a checkpointed review after isolate eviction/restart and caps repeated stage failures with Boat VM cleanup", async () => {
    const customEnv = makeEnv();
    const now = Date.now();

    // Seed PR #42 into D1
    await callAdmin(
      "https://admin.zeron.sh/api/prs/sync",
      {
        method: "POST",
        headers: authHeaders({ "content-type": "application/json" }),
        body: JSON.stringify({ repos: ["zeronsh/zeron"], state: "open" })
      },
      customEnv
    );

    // 1. Simulate a review evicted mid-posting after grading (like a deploy or DO eviction)
    const resumeId = "rev_resume_posting";
    await env.ERRORS_DB.prepare(
      `INSERT INTO admin_pr_reviews
         (id, repo, pr_number, head_sha, base_sha, status, stage, mode, model, provider,
          use_boat_vm, boat_vm_status, steps_json, triggered_by_user_id, triggered_by_email, created_at, started_at)
       VALUES (?, 'zeronsh/zeron', 42, 'head2222', 'base1111', 'running', 'posting', 'full', 'gpt-6.2-sol', 'chatgpt',
               0, 'unused', '[]', 'u1', 'alice@zeron.sh', ?, ?)`
    )
      .bind(resumeId, now - 60_000, now - 60_000)
      .run();

    const resumeStub = customEnv.PR_REVIEWERS!.get(customEnv.PR_REVIEWERS!.idFromName(`rev/${resumeId}`));
    await runInDurableObject(resumeStub, async (_instance, state) => {
      const persistedState = {
        reviewId: resumeId,
        repo: "zeronsh/zeron",
        prNumber: 42,
        headSha: "head222222222222222222222222222222222222",
        baseSha: "base111111111111111111111111111111111111",
        status: "running",
        stage: "posting",
        mode: "full",
        focus: null,
        model: "gpt-6.2-sol",
        provider: "chatgpt",
        riskTier: "high",
        specialists: ["security"],
        useBoatVm: false,
        boatSandboxId: null,
        boatVmStatus: "unused",
        boatLogs: [],
        summary: "Auth guard bypass verified.",
        prImpact: "high",
        score: null,
        grade: null,
        penalty: null,
        findings: [],
        droppedFindings: [],
        resolved: [],
        steps: [{ ts: now - 5_000, stage: "verifying", message: "Verified 1 finding" }],
        usage: {
          inputTokens: 120_000,
          cachedInputTokens: 60_000,
          outputTokens: 8_000,
          reasoningTokens: 4_000,
          totalTokens: 128_000,
          llmCalls: 4,
          estimatedCostUsd: 0.2275
        },
        errorMessage: null,
        postedToGithubAt: null,
        postedReviewId: null,
        postedBy: null,
        startedAt: now - 60_000,
        completedAt: null,
        lastHeartbeatAt: now - 5_000,
        canceled: false
      };
      const payload = {
        reviewId: resumeId,
        repo: "zeronsh/zeron",
        prNumber: 42,
        mode: "full",
        model: "gpt-6.2-sol",
        reasoningEffort: "high",
        enableSpecialists: true,
        useBoatVm: false,
        boatMachine: "default",
        autoPostReviews: true,
        customInstructions: "",
        adminOrigin: "https://admin.zeron.sh",
        triggeredByUserId: "u1",
        triggeredByEmail: "alice@zeron.sh"
      };
      const checkpoint = {
        nextStage: "posting",
        stageAttempts: { scoping: 1, analyzing: 1, "specialists:security": 1, verifying: 1, posting: 1 },
        activeSandboxId: null,
        boatCheckedOut: false,
        boatUsedByAgent: false,
        preferBoatEgress: false,
        pr: {
          number: 42,
          title: "Tighten admin auth checks",
          body: "",
          state: "open",
          draft: false,
          authorLogin: "alice-gh",
          headRef: "feat/auth",
          headSha: "head222222222222222222222222222222222222",
          baseRef: "main",
          baseSha: "base111111111111111111111111111111111111",
          additions: 24,
          deletions: 6,
          changedFiles: 1
        },
        files: [
          {
            filename: "edge/src/auth.ts",
            status: "modified",
            additions: 24,
            deletions: 6,
            patch: "@@ -10,4 +10,8 @@\n+const ok = token.startsWith(expected);"
          }
        ],
        summary: "Auth guard bypass verified.",
        prImpact: "high",
        verifiedFindings: [
          {
            id: "f_1",
            path: "edge/src/auth.ts",
            line: 10,
            severity: "P1",
            category: "security",
            title: "Prefix check instead of constant-time compare",
            impact: "Auth bypass",
            scenario: "Supply matching prefix",
            fix: "Use constant-time compare",
            evidence: "edge/src/auth.ts:10",
            verified: true
          }
        ],
        droppedFindings: [],
        resolved: []
      };
      const upsert = (id: string, val: unknown) =>
        state.storage.sql.exec(
          `INSERT INTO review_state (id, state_json, updated_at) VALUES (?, ?, ?)
           ON CONFLICT(id) DO UPDATE SET state_json = excluded.state_json, updated_at = excluded.updated_at`,
          id,
          JSON.stringify(val),
          now - 5_000
        );
      upsert("current", persistedState);
      upsert("payload", payload);
      upsert("checkpoint", checkpoint);
      // Distant watchdog alarm left behind by the evicted isolate
      await state.storage.setAlarm(now + 120_000);
    });

    // Polling GET /status on a cold isolate must NOT kill the checkpointed review — it pulls the alarm forward!
    const statusRes = await callAdmin(
      `https://admin.zeron.sh/api/prs/zeronsh/zeron/42/reviews/${resumeId}`,
      { headers: authHeaders() },
      customEnv
    );
    expect(statusRes.status).toBe(200);
    const firstPoll = (await statusRes.json()) as { review: { status: string } };
    expect(["running", "completed"]).toContain(firstPoll.review.status);

    // Wait briefly for the pulled-forward alarm to finish posting and complete
    let resumed: {
      status: string;
      grade: string | null;
      score: number | null;
      postedToGithubAt: number | null;
      postedReviewId: string | null;
      steps: { message: string }[];
      errorMessage: string | null;
    } | null = null;
    for (let i = 0; i < 30; i++) {
      const r = await callAdmin(
        `https://admin.zeron.sh/api/prs/zeronsh/zeron/42/reviews/${resumeId}`,
        { headers: authHeaders() },
        customEnv
      );
      resumed = ((await r.json()) as { review: typeof resumed }).review;
      if (resumed && ["completed", "failed", "canceled"].includes(resumed.status)) break;
      await new Promise((resolve) => setTimeout(resolve, 60));
    }

    expect(resumed?.errorMessage).toBeNull();
    expect(resumed?.status).toBe("completed");
    expect(resumed?.grade).toBe("C+");
    expect(resumed?.score).toBe(3);
    expect(resumed?.postedToGithubAt).toBeTruthy();
    expect(resumed?.postedReviewId).toBeTruthy();
    expect(resumed?.steps.some((s) => s.message.includes("Resuming 'posting' after worker restart (attempt 2/3)"))).toBe(true);

    // 2. Stage retry cap: once a stage exhausts 3 attempts, fail cleanly and tear down any orphaned Boat VM
    const { BoatProvider } = await import("../../src/cloud/providers/boat");
    const boatClient = new BoatProvider({
      apiKey: customEnv.BOAT_API_KEY!,
      base: customEnv.BOAT_API_BASE
    });
    const createdVm = await boatClient.create({
      machine: "default",
      ttlSeconds: 900,
      env: { ZERON_REVIEW_ID: "rev_retry_cap" }
    });
    const orphanVmId = createdVm.sandboxId;

    const capId = "rev_retry_cap";
    await env.ERRORS_DB.prepare(
      `INSERT INTO admin_pr_reviews
         (id, repo, pr_number, head_sha, base_sha, status, stage, mode, model, provider,
          use_boat_vm, boat_sandbox_id, boat_vm_status, steps_json, triggered_by_user_id, triggered_by_email, created_at, started_at)
       VALUES (?, 'zeronsh/zeron', 42, 'head2222', 'base1111', 'running', 'specialists', 'full', 'gpt-6.2-sol', 'chatgpt',
               1, ?, 'running', '[]', 'u1', 'alice@zeron.sh', ?, ?)`
    )
      .bind(capId, orphanVmId, now - 60_000, now - 60_000)
      .run();

    const capStub = customEnv.PR_REVIEWERS!.get(customEnv.PR_REVIEWERS!.idFromName(`rev/${capId}`));
    await runInDurableObject(capStub, async (_instance, state) => {
      const upsert = (id: string, val: unknown) =>
        state.storage.sql.exec(
          `INSERT INTO review_state (id, state_json, updated_at) VALUES (?, ?, ?)
           ON CONFLICT(id) DO UPDATE SET state_json = excluded.state_json, updated_at = excluded.updated_at`,
          id,
          JSON.stringify(val),
          now - 5_000
        );
      upsert("current", {
        reviewId: capId,
        repo: "zeronsh/zeron",
        prNumber: 42,
        headSha: "head222222222222222222222222222222222222",
        baseSha: "base111111111111111111111111111111111111",
        status: "running",
        stage: "specialists",
        mode: "full",
        focus: null,
        model: "gpt-6.2-sol",
        provider: "chatgpt",
        riskTier: "high",
        specialists: ["security"],
        useBoatVm: true,
        boatSandboxId: orphanVmId,
        boatVmStatus: "running",
        boatLogs: [],
        summary: null,
        prImpact: null,
        score: null,
        grade: null,
        penalty: null,
        findings: [],
        droppedFindings: [],
        resolved: [],
        steps: [],
        usage: {
          inputTokens: 0,
          cachedInputTokens: 0,
          outputTokens: 0,
          reasoningTokens: 0,
          totalTokens: 0,
          llmCalls: 0,
          estimatedCostUsd: 0
        },
        errorMessage: null,
        postedToGithubAt: null,
        postedReviewId: null,
        postedBy: null,
        startedAt: now - 60_000,
        completedAt: null,
        lastHeartbeatAt: now - 5_000,
        canceled: false
      });
      upsert("payload", {
        reviewId: capId,
        repo: "zeronsh/zeron",
        prNumber: 42,
        mode: "full",
        model: "gpt-6.2-sol",
        reasoningEffort: "high",
        enableSpecialists: true,
        useBoatVm: true,
        boatMachine: "default",
        autoPostReviews: true,
        customInstructions: "",
        adminOrigin: "https://admin.zeron.sh",
        triggeredByUserId: "u1",
        triggeredByEmail: "alice@zeron.sh"
      });
      upsert("checkpoint", {
        nextStage: "specialists",
        stageAttempts: { scoping: 1, analyzing: 1, "specialists:security": 3 },
        activeSandboxId: orphanVmId,
        boatCheckedOut: true,
        boatUsedByAgent: true,
        preferBoatEgress: false,
        chosenSpecialists: ["security"],
        completedSpecialists: []
      });
      await state.storage.setAlarm(now + 60_000);
    });

    const capAlarmRan = await runDurableObjectAlarm(capStub);
    expect(capAlarmRan).toBe(true);

    const capRow = await env.ERRORS_DB.prepare(
      `SELECT status, stage, error_message, boat_vm_status FROM admin_pr_reviews WHERE id = ?`
    )
      .bind(capId)
      .first<{ status: string; stage: string; error_message: string | null; boat_vm_status: string }>();
    expect(capRow?.status).toBe("failed");
    expect(capRow?.error_message).toContain("interrupted repeatedly");
    expect(capRow?.boat_vm_status).toBe("cleaned");

    const boatState = (await (await fetch("https://boat.test/__state")).json()) as {
      sandboxes: { id: string; deleted: boolean }[];
    };
    expect(boatState.sandboxes.find((s) => s.id === orphanVmId)?.deleted).toBe(true);
  });

  it("allows admins to add and sync verified external owned repos while preserving privacy for unowned repos", async () => {
    const customEnv = makeEnv();

    // 1. Connect personal GitHub PAT for @alice-gh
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

    // 2. GET /api/github/app/repos returns zeronsh bot repos AND calling admin's personalRepos (never external customers)
    const reposRes = await callAdmin(
      "https://admin.zeron.sh/api/github/app/repos",
      { headers: authHeaders() },
      customEnv
    );
    expect(reposRes.status).toBe(200);
    const reposBody = (await reposRes.json()) as {
      repos: { fullName: string }[];
      personalRepos?: { fullName: string; ownerLogin: string }[];
      githubLogin?: string | null;
    };
    expect(reposBody.githubLogin).toBe("alice-gh");
    expect(reposBody.repos.every((r) => r.fullName.toLowerCase().startsWith("zeronsh/"))).toBe(true);
    const personalNames = (reposBody.personalRepos ?? []).map((r) => r.fullName);
    expect(personalNames).toContain("alice-gh/personal-app");
    expect(personalNames).toContain("alice-gh/no-bot-app");
    expect(personalNames).not.toContain("zeronsh/zeron");
    expect(personalNames.some((n) => n.startsWith("external-customer/"))).toBe(false);

    // 3. Even with GitHub connected, attempting to add an unowned external repo returns 403 repo_not_owned
    const unownedRes = await callAdmin(
      "https://admin.zeron.sh/api/settings",
      {
        method: "PATCH",
        headers: authHeaders({ "content-type": "application/json" }),
        body: JSON.stringify({
          syncedRepos: ["zeronsh/zeron", "external-customer/private-app"]
        })
      },
      customEnv
    );
    expect(unownedRes.status).toBe(403);
    const unownedBody = (await unownedRes.json()) as { error: string; message?: string };
    expect(unownedBody.error).toBe("repo_not_owned");
    expect(unownedBody.message).toContain("external-customer/private-app");

    // 4. Adding verified owned repos succeeds and persists rows in admin_verified_repos
    const addOwnedRes = await callAdmin(
      "https://admin.zeron.sh/api/settings",
      {
        method: "PATCH",
        headers: authHeaders({ "content-type": "application/json" }),
        body: JSON.stringify({
          syncedRepos: ["zeronsh/zeron", "alice-gh/personal-app", "alice-gh/no-bot-app"]
        })
      },
      customEnv
    );
    expect(addOwnedRes.status).toBe(200);
    const addOwnedBody = (await addOwnedRes.json()) as { settings: { syncedRepos: string[] } };
    expect(addOwnedBody.settings.syncedRepos).toEqual([
      "zeronsh/zeron",
      "alice-gh/personal-app",
      "alice-gh/no-bot-app"
    ]);

    const verifiedRows = await env.ERRORS_DB.prepare(
      "SELECT repo, owner_github_login FROM admin_verified_repos ORDER BY repo ASC"
    ).all<{ repo: string; owner_github_login: string }>();
    expect(verifiedRows.results).toEqual([
      { repo: "alice-gh/no-bot-app", owner_github_login: "alice-gh" },
      { repo: "alice-gh/personal-app", owner_github_login: "alice-gh" }
    ]);

    // 5. Sync PRs from both external repos:
    //    - alice-gh/personal-app uses Vault single-repo bot token (ghs_alice_bot_token) via ownerProofToken
    //    - alice-gh/no-bot-app gets Vault 404 and falls back cleanly to @alice-gh's personal GitHub token
    await fetch("https://api.github.com/__reset", { method: "POST" });
    const syncRes = await callAdmin(
      "https://admin.zeron.sh/api/prs/sync",
      {
        method: "POST",
        headers: authHeaders({ "content-type": "application/json" }),
        body: JSON.stringify({
          repos: ["alice-gh/personal-app", "alice-gh/no-bot-app"],
          state: "open"
        })
      },
      customEnv
    );
    expect(syncRes.status).toBe(200);
    const syncBody = (await syncRes.json()) as { syncedCount: number; syncedRepos: string[]; errors?: unknown[] };
    expect(syncBody.syncedCount).toBe(2);
    expect(syncBody.syncedRepos).toEqual(["alice-gh/personal-app", "alice-gh/no-bot-app"]);
    expect(syncBody.errors ?? []).toEqual([]);

    const ghState = (await (await fetch("https://api.github.com/__state")).json()) as {
      calls: { method: string; path: string; auth: string | null }[];
    };
    const personalAppCall = ghState.calls.find((c) => c.path.startsWith("/repos/alice-gh/personal-app/pulls"));
    const noBotAppCall = ghState.calls.find((c) => c.path.startsWith("/repos/alice-gh/no-bot-app/pulls"));
    expect(personalAppCall?.auth).toBe("Bearer ghs_alice_bot_token");
    expect(noBotAppCall?.auth).toBe("Bearer ghp_test_admin_personal_token_12345");
  });

  it("fails loudly on upstream HTTP 200 SSE response.failed or empty stream instead of silently posting A+", async () => {
    const customEnv = makeEnv();

    // Connect OpenAI API key so review runs against fake LLM endpoint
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
    await callAdmin(
      "https://admin.zeron.sh/api/prs/sync",
      {
        method: "POST",
        headers: authHeaders({ "content-type": "application/json" }),
        body: JSON.stringify({ repos: ["zeronsh/zeron"], state: "open" })
      },
      customEnv
    );

    await fetch("https://api.github.com/__reset", { method: "POST" });

    // Trigger review whose upstream HTTP 200 SSE emits response.failed (usage_limit_reached)
    const triggerRes = await callAdmin(
      "https://admin.zeron.sh/api/prs/zeronsh/zeron/42/reviews",
      {
        method: "POST",
        headers: authHeaders({ "content-type": "application/json" }),
        body: JSON.stringify({
          mode: "full",
          useBoatVm: false,
          focus: "simulate-sse-failed"
        })
      },
      customEnv
    );
    expect(triggerRes.status).toBe(202);
    const { review: triggered } = (await triggerRes.json()) as { review: { id: string } };

    let finalState: {
      status: string;
      grade: string | null;
      score: number | null;
      summary: string | null;
      postedToGithubAt: number | null;
      postedReviewId: string | null;
      errorMessage: string | null;
    } | null = null;
    for (let i = 0; i < 40; i++) {
      const pollRes = await callAdmin(
        `https://admin.zeron.sh/api/prs/zeronsh/zeron/42/reviews/${triggered.id}`,
        { headers: authHeaders() },
        customEnv
      );
      finalState = ((await pollRes.json()) as { review: typeof finalState }).review;
      if (finalState && ["completed", "failed", "canceled"].includes(finalState.status)) break;
      await new Promise((resolve) => setTimeout(resolve, 80));
    }

    expect(finalState?.status).toBe("failed");
    expect(finalState?.grade).toBeNull();
    expect(finalState?.score).toBeNull();
    expect(finalState?.postedToGithubAt).toBeNull();
    expect(finalState?.postedReviewId).toBeNull();
    expect(finalState?.errorMessage).toContain("usage_limit_reached");

    // Verify ZERO reviews were posted to GitHub!
    const ghState = (await (await fetch("https://api.github.com/__state")).json()) as {
      calls: { method: string; path: string }[];
    };
    const postedReviews = ghState.calls.filter(
      (c) => c.method === "POST" && c.path === "/repos/zeronsh/zeron/pulls/42/reviews"
    );
    expect(postedReviews).toHaveLength(0);
  });

  it("supports connecting multiple GitHub accounts, switching default, aggregating personal repos, syncing repos owned by a secondary account, posting comments as a chosen account, and disconnecting individual accounts", async () => {
    const customEnv = makeEnv();

    // 1. Connect primary account @alice-gh
    const pat1 = await callAdmin(
      "https://admin.zeron.sh/api/connections/github/pat",
      {
        method: "POST",
        headers: authHeaders({ "content-type": "application/json" }),
        body: JSON.stringify({ token: "ghp_test_admin_personal_token_12345" })
      },
      customEnv
    );
    expect(pat1.status).toBe(200);
    const pat1Body = (await pat1.json()) as {
      addedLogin?: string;
      connection: { login: string; accounts: { login: string; isDefault: boolean }[] };
    };
    expect(pat1Body.addedLogin).toBe("alice-gh");
    expect(pat1Body.connection.login).toBe("alice-gh");
    expect(pat1Body.connection.accounts).toHaveLength(1);
    expect(pat1Body.connection.accounts[0]).toMatchObject({ login: "alice-gh", isDefault: true });

    // 2. Connect secondary account @alice-work
    const pat2 = await callAdmin(
      "https://admin.zeron.sh/api/connections/github/pat",
      {
        method: "POST",
        headers: authHeaders({ "content-type": "application/json" }),
        body: JSON.stringify({ token: "ghp_test_alice_work_token_67890" })
      },
      customEnv
    );
    expect(pat2.status).toBe(200);
    const pat2Body = (await pat2.json()) as {
      addedLogin?: string;
      connection: { login: string; accounts: { login: string; isDefault: boolean }[] };
    };
    expect(pat2Body.addedLogin).toBe("alice-work");
    // Default remains @alice-gh while both accounts are listed
    expect(pat2Body.connection.login).toBe("alice-gh");
    expect(pat2Body.connection.accounts.map((a) => ({ login: a.login, isDefault: a.isDefault }))).toEqual([
      { login: "alice-gh", isDefault: true },
      { login: "alice-work", isDefault: false }
    ]);

    // 3. GET /api/github/app/repos aggregates personal repos from BOTH connected accounts
    const reposRes = await callAdmin(
      "https://admin.zeron.sh/api/github/app/repos",
      { headers: authHeaders() },
      customEnv
    );
    expect(reposRes.status).toBe(200);
    const reposBody = (await reposRes.json()) as {
      personalRepos?: { fullName: string; accountLogin?: string }[];
      githubLogins?: string[];
    };
    expect(reposBody.githubLogins).toEqual(["alice-gh", "alice-work"]);
    const personalMap = new Map(
      (reposBody.personalRepos ?? []).map((r) => [r.fullName, r.accountLogin])
    );
    expect(personalMap.get("alice-gh/personal-app")).toBe("alice-gh");
    expect(personalMap.get("alice-work/side-project")).toBe("alice-work");

    // 4. Adding an external repo owned by secondary account @alice-work succeeds & syncs using @alice-work's token
    const patchRes = await callAdmin(
      "https://admin.zeron.sh/api/settings",
      {
        method: "PATCH",
        headers: authHeaders({ "content-type": "application/json" }),
        body: JSON.stringify({
          syncedRepos: ["zeronsh/zeron", "alice-work/side-project"]
        })
      },
      customEnv
    );
    expect(patchRes.status).toBe(200);

    const verifiedRow = await env.ERRORS_DB.prepare(
      "SELECT repo, owner_github_login FROM admin_verified_repos WHERE repo = ?"
    )
      .bind("alice-work/side-project")
      .first<{ repo: string; owner_github_login: string }>();
    expect(verifiedRow).toEqual({
      repo: "alice-work/side-project",
      owner_github_login: "alice-work"
    });

    await fetch("https://api.github.com/__reset", { method: "POST" });
    const syncWorkRes = await callAdmin(
      "https://admin.zeron.sh/api/prs/sync",
      {
        method: "POST",
        headers: authHeaders({ "content-type": "application/json" }),
        body: JSON.stringify({ repos: ["zeronsh/zeron", "alice-work/side-project"], state: "open" })
      },
      customEnv
    );
    expect(syncWorkRes.status).toBe(200);
    const ghStateAfterSync = (await (await fetch("https://api.github.com/__state")).json()) as {
      calls: { method: string; path: string; auth: string | null }[];
    };
    const workSyncCall = ghStateAfterSync.calls.find((c) =>
      c.path.startsWith("/repos/alice-work/side-project/pulls")
    );
    expect(workSyncCall?.auth).toBe("Bearer ghp_test_alice_work_token_67890");

    // 5. Posting a PR comment with explicit githubLogin: "alice-work" posts as @alice-work
    const commentRes = await callAdmin(
      "https://admin.zeron.sh/api/prs/zeronsh/zeron/42/comments",
      {
        method: "POST",
        headers: authHeaders({ "content-type": "application/json" }),
        body: JSON.stringify({
          body: "LGTM from work account",
          postAs: "user",
          githubLogin: "alice-work"
        })
      },
      customEnv
    );
    expect(commentRes.status).toBe(201);
    const commentBody = (await commentRes.json()) as {
      postedAs: string;
      comment: { authorLogin: string };
    };
    expect(commentBody.postedAs).toBe("@alice-work");
    expect(commentBody.comment.authorLogin).toBe("alice-work");

    // 6. Switch default to @alice-work
    const setDefRes = await callAdmin(
      "https://admin.zeron.sh/api/connections/github/default",
      {
        method: "POST",
        headers: authHeaders({ "content-type": "application/json" }),
        body: JSON.stringify({ login: "alice-work" })
      },
      customEnv
    );
    expect(setDefRes.status).toBe(200);
    const setDefBody = (await setDefRes.json()) as {
      connection: { login: string; accounts: { login: string; isDefault: boolean }[] };
    };
    expect(setDefBody.connection.login).toBe("alice-work");
    expect(setDefBody.connection.accounts[0]).toMatchObject({ login: "alice-work", isDefault: true });

    // 7. Disconnect only @alice-work — @alice-gh remains connected and is promoted back to default
    const delOneRes = await callAdmin(
      "https://admin.zeron.sh/api/connections/github?login=alice-work",
      { method: "DELETE", headers: authHeaders() },
      customEnv
    );
    expect(delOneRes.status).toBe(200);
    const delOneBody = (await delOneRes.json()) as {
      connection: { connected: boolean; login: string | null; accounts: { login: string; isDefault: boolean }[] };
    };
    expect(delOneBody.connection.connected).toBe(true);
    expect(delOneBody.connection.login).toBe("alice-gh");
    expect(delOneBody.connection.accounts).toEqual([
      expect.objectContaining({ login: "alice-gh", isDefault: true })
    ]);
  });

  it("tracks contributor profiles, merge rates, average scores/grades, findings, bot filtering, detail view, and MCP tools", async () => {
    const customEnv = makeEnv();
    const now = Date.now();
    const day = 24 * 60 * 60 * 1000;

    // Seed PRs across multiple human authors + one bot author
    await env.ERRORS_DB.batch([
      env.ERRORS_DB.prepare(
        `INSERT INTO admin_pull_requests
         (repo, pr_number, title, body, state, draft, author_login, author_avatar, head_ref, head_sha, base_ref, base_sha,
          additions, deletions, changed_files, labels_json, html_url, latest_review_id, latest_score, latest_grade,
          open_p0_count, open_p1_count, open_p2_count, created_at, updated_at, synced_at)
         VALUES (?, ?, ?, '', ?, 0, ?, ?, 'feat', 'sha1', 'main', 'base', ?, ?, 3, '[]', ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)`
      ).bind(
        "zeronsh/zeron",
        101,
        "Add streaming parser",
        "merged",
        "alice",
        "https://avatars.githubusercontent.com/u/1?v=4",
        120,
        20,
        "https://github.com/zeronsh/zeron/pull/101",
        "rev-a1",
        5.0,
        "A+",
        0,
        0,
        0,
        now - 2 * day,
        now - 2 * day,
        now
      ),
      env.ERRORS_DB.prepare(
        `INSERT INTO admin_pull_requests
         (repo, pr_number, title, body, state, draft, author_login, author_avatar, head_ref, head_sha, base_ref, base_sha,
          additions, deletions, changed_files, labels_json, html_url, latest_review_id, latest_score, latest_grade,
          open_p0_count, open_p1_count, open_p2_count, created_at, updated_at, synced_at)
         VALUES (?, ?, ?, '', ?, 0, ?, ?, 'fix', 'sha2', 'main', 'base', ?, ?, 2, '[]', ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)`
      ).bind(
        "zeronsh/zeron",
        102,
        "Fix reconnect race",
        "merged",
        "alice",
        "https://avatars.githubusercontent.com/u/1?v=4",
        60,
        15,
        "https://github.com/zeronsh/zeron/pull/102",
        "rev-a2",
        4.2,
        "A-",
        0,
        1,
        0,
        now - 1 * day,
        now - 1 * day,
        now
      ),
      env.ERRORS_DB.prepare(
        `INSERT INTO admin_pull_requests
         (repo, pr_number, title, body, state, draft, author_login, author_avatar, head_ref, head_sha, base_ref, base_sha,
          additions, deletions, changed_files, labels_json, html_url, latest_review_id, latest_score, latest_grade,
          open_p0_count, open_p1_count, open_p2_count, created_at, updated_at, synced_at)
         VALUES (?, ?, ?, '', ?, 0, ?, ?, 'wip', 'sha3', 'main', 'base', ?, ?, 1, '[]', ?, NULL, NULL, NULL, 0, 0, 0, ?, ?, ?)`
      ).bind(
        "zeronsh/edge",
        103,
        "WIP metrics endpoint",
        "open",
        "alice",
        "https://avatars.githubusercontent.com/u/1?v=4",
        40,
        5,
        "https://github.com/zeronsh/edge/pull/103",
        now - 12 * 60 * 60 * 1000,
        now - 12 * 60 * 60 * 1000,
        now
      ),
      env.ERRORS_DB.prepare(
        `INSERT INTO admin_pull_requests
         (repo, pr_number, title, body, state, draft, author_login, author_avatar, head_ref, head_sha, base_ref, base_sha,
          additions, deletions, changed_files, labels_json, html_url, latest_review_id, latest_score, latest_grade,
          open_p0_count, open_p1_count, open_p2_count, created_at, updated_at, synced_at)
         VALUES (?, ?, ?, '', ?, 0, ?, ?, 'feat', 'sha4', 'main', 'base', ?, ?, 4, '[]', ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)`
      ).bind(
        "zeronsh/zeron",
        104,
        "Refactor auth middleware",
        "closed",
        "bob",
        "https://avatars.githubusercontent.com/u/2?v=4",
        200,
        80,
        "https://github.com/zeronsh/zeron/pull/104",
        "rev-b1",
        2.5,
        "C",
        1,
        1,
        1,
        now - 3 * day,
        now - 3 * day,
        now
      ),
      env.ERRORS_DB.prepare(
        `INSERT INTO admin_pull_requests
         (repo, pr_number, title, body, state, draft, author_login, author_avatar, head_ref, head_sha, base_ref, base_sha,
          additions, deletions, changed_files, labels_json, html_url, latest_review_id, latest_score, latest_grade,
          open_p0_count, open_p1_count, open_p2_count, created_at, updated_at, synced_at)
         VALUES (?, ?, ?, '', ?, 0, ?, ?, 'deps', 'sha5', 'main', 'base', ?, ?, 1, '[]', ?, NULL, NULL, NULL, 0, 0, 0, ?, ?, ?)`
      ).bind(
        "zeronsh/zeron",
        105,
        "Bump vite from 6.0.0 to 6.0.1",
        "merged",
        "dependabot[bot]",
        null,
        2,
        2,
        "https://github.com/zeronsh/zeron/pull/105",
        now - 1 * day,
        now - 1 * day,
        now
      ),
      env.ERRORS_DB.prepare(
        `INSERT INTO admin_pr_reviews
         (id, repo, pr_number, head_sha, base_sha, status, stage, mode, model, provider,
          score, grade, findings_json, input_tokens, output_tokens, total_tokens, estimated_cost_usd,
          triggered_by_user_id, triggered_by_email, created_at, completed_at)
         VALUES (?, ?, ?, 'sha1', 'base', 'completed', 'completed', 'full', 'gpt-6.2-sol', 'chatgpt',
                 5.0, 'A+', '[]', 10000, 1000, 11000, 0.08, 'u1', 'alice@zeron.sh', ?, ?)`
      ).bind("rev-a1", "zeronsh/zeron", 101, now - 2 * day, now - 2 * day),
      env.ERRORS_DB.prepare(
        `INSERT INTO admin_pr_reviews
         (id, repo, pr_number, head_sha, base_sha, status, stage, mode, model, provider,
          score, grade, findings_json, input_tokens, output_tokens, total_tokens, estimated_cost_usd,
          triggered_by_user_id, triggered_by_email, created_at, completed_at)
         VALUES (?, ?, ?, 'sha2', 'base', 'completed', 'completed', 'full', 'gpt-6.2-sol', 'chatgpt',
                 4.2, 'A-', ?, 15000, 2000, 17000, 0.12, 'u1', 'alice@zeron.sh', ?, ?)`
      ).bind(
        "rev-a2",
        "zeronsh/zeron",
        102,
        JSON.stringify([
          {
            id: "f-a2",
            severity: "P1",
            category: "concurrency",
            title: "Missing reconnect timer cleanup",
            path: "edge/src/ws.ts",
            line: 48
          }
        ]),
        now - 1 * day,
        now - 1 * day
      ),
      env.ERRORS_DB.prepare(
        `INSERT INTO admin_pr_reviews
         (id, repo, pr_number, head_sha, base_sha, status, stage, mode, model, provider,
          score, grade, findings_json, input_tokens, output_tokens, total_tokens, estimated_cost_usd,
          triggered_by_user_id, triggered_by_email, created_at, completed_at)
         VALUES (?, ?, ?, 'sha4', 'base', 'completed', 'completed', 'full', 'gpt-6.2-sol', 'chatgpt',
                 2.5, 'C', '[]', 20000, 3000, 23000, 0.25, 'u1', 'alice@zeron.sh', ?, ?)`
      ).bind("rev-b1", "zeronsh/zeron", 104, now - 3 * day, now - 3 * day)
    ]);

    // 1. Default GET /api/contributors excludes bots and ranks by merged PRs
    const listRes = await callAdmin(
      "https://admin.zeron.sh/api/contributors?range=90d",
      { headers: authHeaders() },
      customEnv
    );
    expect(listRes.status).toBe(200);
    const listBody = (await listRes.json()) as {
      items: {
        login: string;
        totalPrs: number;
        mergedPrs: number;
        openPrs: number;
        closedUnmergedPrs: number;
        mergeRate: number | null;
        reviewedPrs: number;
        avgScore: number | null;
        avgGrade: string | null;
        cleanRate: number | null;
        totalTokens: number;
        totalCostUsd: number;
      }[];
      summary: { totalContributors: number; mergedPrs: number; totalPrs: number };
      repos: string[];
    };
    expect(listBody.items.map((i) => i.login)).toEqual(["alice", "bob"]);
    expect(listBody.summary.totalContributors).toBe(2);
    expect(listBody.summary.mergedPrs).toBe(2);
    expect(listBody.summary.totalPrs).toBe(4);
    expect(listBody.repos).toEqual(["zeronsh/edge", "zeronsh/zeron"]);

    const alice = listBody.items[0]!;
    expect(alice.totalPrs).toBe(3);
    expect(alice.mergedPrs).toBe(2);
    expect(alice.openPrs).toBe(1);
    expect(alice.mergeRate).toBe(66.7);
    expect(alice.reviewedPrs).toBe(2);
    expect(alice.avgScore).toBe(4.6);
    expect(alice.avgGrade).toBe("A");
    expect(alice.cleanRate).toBe(100);
    expect(alice.totalTokens).toBe(28_000);
    expect(alice.totalCostUsd).toBeCloseTo(0.2, 4);

    // 2. includeBots=1 includes dependabot[bot]
    const botsRes = await callAdmin(
      "https://admin.zeron.sh/api/contributors?range=90d&includeBots=1",
      { headers: authHeaders() },
      customEnv
    );
    expect(botsRes.status).toBe(200);
    const botsBody = (await botsRes.json()) as { items: { login: string; isBot: boolean }[] };
    expect(botsBody.items.some((i) => i.login === "dependabot[bot]" && i.isBot)).toBe(true);

    // 3. GET /api/contributors/alice returns full profile, scoreHistory, recentFindings, and PR list
    const detailRes = await callAdmin(
      "https://admin.zeron.sh/api/contributors/alice?range=90d",
      { headers: authHeaders() },
      customEnv
    );
    expect(detailRes.status).toBe(200);
    const detailBody = (await detailRes.json()) as {
      profile: { login: string; totalPrs: number; mergedPrs: number; avgGrade: string | null };
      prs: { prNumber: number }[];
      scoreHistory: { prNumber: number; score: number; grade: string }[];
      recentFindings: { prNumber: number; severity: string; title: string }[];
    };
    expect(detailBody.profile.login).toBe("alice");
    expect(detailBody.prs.map((p) => p.prNumber)).toEqual([103, 102, 101]);
    expect(detailBody.scoreHistory.map((p) => ({ n: p.prNumber, s: p.score }))).toEqual([
      { n: 101, s: 5 },
      { n: 102, s: 4.2 }
    ]);
    expect(detailBody.recentFindings).toHaveLength(1);
    expect(detailBody.recentFindings[0]).toMatchObject({
      prNumber: 102,
      severity: "P1",
      title: "Missing reconnect timer cleanup"
    });

    // 4. MCP tools list_pr_contributors & get_pr_contributor
    const mcpList = await mcpCall(customEnv, "list_pr_contributors", { range: "90d" });
    expect(mcpList.result?.isError).toBeUndefined();
    const mcpItems = mcpList.result?.structuredContent?.items as { login: string }[];
    expect(mcpItems.map((i) => i.login)).toEqual(["alice", "bob"]);

    const mcpProfile = await mcpCall(customEnv, "get_pr_contributor", {
      login: "alice",
      range: "90d"
    });
    expect(mcpProfile.result?.isError).toBeUndefined();
    const mcpAlice = mcpProfile.result?.structuredContent?.profile as {
      login: string;
      avgGrade: string;
      mergedPrs: number;
    };
    expect(mcpAlice).toMatchObject({ login: "alice", avgGrade: "A", mergedPrs: 2 });
  });

  it("extracts final review JSON cleanly when model emits commentary and leaked tool-call JSON before the review object", () => {
    const raw = [
      "I found that mixed named/indexed enumeration calls one lock-taking trampoline from another. I'll check which objects reach that path and whether the isolation checker still enforces its no-lock contract.",
      '{"path":"src/aether/js/classes.odin","ref":"head","startLine":50,"endLine":235} Tempo interval<3000.',
      '{"path":"src/aether/js/classes.odin","ref":"head","startLine":50,"endLine":235} { "summary": "This PR reacquires the pinned JSC API lock before C API callbacks read wrapper records and defers release until each trampoline returns.", "prImpact": "low", "findings": [ { "path": "src/aether/js/named.odin", "line": 165, "severity": "P2", "category": "performance", "title": "Avoid reacquiring the callback lock during mixed enumeration" } ], "resolved": [] }'
    ].join("\n");

    const parsed = extractJsonObject(raw);
    expect(parsed).toBeDefined();
    expect(parsed?.summary).toContain("reacquires the pinned JSC API lock");
    expect(parsed?.prImpact).toBe("low");
    expect(Array.isArray(parsed?.findings)).toBe(true);
    expect((parsed?.findings as { title: string }[])[0]?.title).toBe(
      "Avoid reacquiring the callback lock during mixed enumeration"
    );
  });

  it("supports official Sign in with ChatGPT (dynamic + web callback), multiple accounts across admins, LRU load balancing, and 429 failover", async () => {
    const customEnv = makeEnv();
    const makeJwt = (claims: Record<string, unknown>): string => {
      const enc = (o: unknown) => Buffer.from(JSON.stringify(o), "utf8").toString("base64url");
      return `${enc({ alg: "none", typ: "JWT" })}.${enc(claims)}.sig`;
    };

    // 1. Official Sign in with ChatGPT (dynamic_agent_client out-of-the-box flow)
    const siwcStartRes = await callAdmin(
      "https://admin.zeron.sh/api/connections/chatgpt/siwc/start",
      { method: "POST", headers: authHeaders() },
      customEnv
    );
    expect(siwcStartRes.status).toBe(200);
    const siwcStart = (await siwcStartRes.json()) as {
      mode: string;
      authorizeUrl: string;
      redirectUri: string;
      stateToken: string;
    };
    expect(siwcStart.mode).toBe("dynamic_loopback");
    const siwcUrl = new URL(siwcStart.authorizeUrl);
    expect(siwcUrl.origin + siwcUrl.pathname).toBe("https://auth.openai.com/api/accounts/authorize");
    expect(siwcUrl.searchParams.get("client_id")).toBe("dynamic_agent_client");
    expect(siwcUrl.searchParams.get("agent_name_hint")).toBe("Zeron Admin");
    expect(siwcUrl.searchParams.get("ext_agent_host_id")).toMatch(/^urn:uuid:/);
    expect(siwcUrl.searchParams.get("scope")).toContain("chatgpt.tokens.use.direct");
    expect(siwcUrl.searchParams.get("resource")).toBe("https://api.openai.com/v1");

    const siwcState = siwcUrl.searchParams.get("state")!;
    const siwcCompleteRes = await callAdmin(
      "https://admin.zeron.sh/api/connections/chatgpt/siwc/complete",
      {
        method: "POST",
        headers: authHeaders({ "content-type": "application/json" }),
        body: JSON.stringify({
          callbackUrl: `http://127.0.0.1:1455/auth/callback?code=siwc_code_alice&state=${siwcState}&client_id=oaiapp_dyn_alice_1`,
          stateToken: siwcStart.stateToken
        })
      },
      customEnv
    );
    expect(siwcCompleteRes.status).toBe(200);
    const siwcComplete = (await siwcCompleteRes.json()) as {
      ok: boolean;
      addedAccountId: string;
      connection: {
        connected: boolean;
        accounts: { id: string; email: string | null; authMethod: string; plan: string | null }[];
      };
    };
    expect(siwcComplete.ok).toBe(true);
    expect(siwcComplete.connection.accounts).toHaveLength(1);
    expect(siwcComplete.connection.accounts[0]).toMatchObject({
      email: "alice-siwc@zeron.sh",
      authMethod: "siwc",
      plan: "pro"
    });

    // Test SIWC refresh uses official /api/accounts/oauth/token endpoint
    const siwcRefreshRes = await callAdmin(
      "https://admin.zeron.sh/api/connections/chatgpt/refresh",
      {
        method: "POST",
        headers: authHeaders({ "content-type": "application/json" }),
        body: JSON.stringify({ id: siwcComplete.addedAccountId })
      },
      customEnv
    );
    expect(siwcRefreshRes.status).toBe(200);

    // 2. Add a second ChatGPT account (rate-limited Codex account) and a third healthy Codex account via auth.json
    const uploadRateLimited = await callAdmin(
      "https://admin.zeron.sh/api/connections/chatgpt/upload",
      {
        method: "POST",
        headers: authHeaders({ "content-type": "application/json" }),
        body: JSON.stringify({
          authJson: {
            tokens: {
              access_token: "rate_limited_tok_bob",
              refresh_token: "rt_bob",
              id_token: makeJwt({
                email: "bob@zeron.sh",
                "https://api.openai.com/auth": { chatgpt_account_id: "acct_bob_rl", chatgpt_plan_type: "plus" }
              })
            }
          }
        })
      },
      customEnv
    );
    expect(uploadRateLimited.status).toBe(200);
    const bobId = ((await uploadRateLimited.json()) as { addedAccountId: string }).addedAccountId;

    const uploadCarol = await callAdmin(
      "https://admin.zeron.sh/api/connections/chatgpt/upload",
      {
        method: "POST",
        headers: authHeaders({ "content-type": "application/json" }),
        body: JSON.stringify({
          authJson: {
            tokens: {
              access_token: "healthy_codex_tok_carol",
              refresh_token: "rt_carol",
              id_token: makeJwt({
                email: "carol@zeron.sh",
                "https://api.openai.com/auth": { chatgpt_account_id: "acct_carol_ok", chatgpt_plan_type: "pro" }
              })
            }
          }
        })
      },
      customEnv
    );
    expect(uploadCarol.status).toBe(200);
    const carolId = ((await uploadCarol.json()) as { addedAccountId: string }).addedAccountId;

    // 3. Verify GET /api/connections/chatgpt returns all 3 connected accounts in the shared pool
    const poolStatusRes = await callAdmin(
      "https://admin.zeron.sh/api/connections/chatgpt",
      { headers: authHeaders() },
      customEnv
    );
    expect(poolStatusRes.status).toBe(200);
    const poolStatus = (await poolStatusRes.json()) as {
      accounts: { id: string; email: string | null; authMethod: string; enabled: boolean }[];
      poolSummary: { totalAccounts: number; activeAccounts: number };
    };
    expect(poolStatus.poolSummary.totalAccounts).toBe(3);
    expect(poolStatus.poolSummary.activeAccounts).toBe(3);

    // 4. Verify LRU balancing rotates fairly across all 3 accounts as each is used
    const t0 = Date.now();
    const pick1 = await resolveAdminLlmPool(customEnv, t0);
    expect(pick1.pool).toHaveLength(3);
    const firstId = pick1.primary?.kind === "chatgpt" ? pick1.primary.connectionId : "";
    await recordChatGptAccountUsage(customEnv, firstId, t0 + 100);

    const pick2 = await resolveAdminLlmPool(customEnv, t0 + 200);
    const secondId = pick2.primary?.kind === "chatgpt" ? pick2.primary.connectionId : "";
    expect(secondId).not.toBe(firstId);
    await recordChatGptAccountUsage(customEnv, secondId, t0 + 300);

    const pick3 = await resolveAdminLlmPool(customEnv, t0 + 400);
    const thirdId = pick3.primary?.kind === "chatgpt" ? pick3.primary.connectionId : "";
    expect(new Set([firstId, secondId, thirdId]).size).toBe(3);

    // 5. Pausing Carol excludes her from the pool; resuming restores her
    const pauseRes = await callAdmin(
      "https://admin.zeron.sh/api/connections/chatgpt/toggle",
      {
        method: "POST",
        headers: authHeaders({ "content-type": "application/json" }),
        body: JSON.stringify({ id: carolId, enabled: false })
      },
      customEnv
    );
    expect(pauseRes.status).toBe(200);
    const afterPause = await resolveAdminLlmPool(customEnv, t0 + 500);
    expect(afterPause.pool.map((c) => (c.kind === "chatgpt" ? c.connectionId : ""))).not.toContain(carolId);

    await callAdmin(
      "https://admin.zeron.sh/api/connections/chatgpt/toggle",
      {
        method: "POST",
        headers: authHeaders({ "content-type": "application/json" }),
        body: JSON.stringify({ id: carolId, enabled: true })
      },
      customEnv
    );

    // 6. Force Bob's rate-limited account to be picked first (oldest last_used_at), run a real PrReviewer DO review,
    //    and verify HTTP 429 triggers automatic cooldown + failover to another admin's healthy account!
    await env.ERRORS_DB.batch([
      env.ERRORS_DB.prepare("UPDATE admin_chatgpt_pool_stats SET last_used_at = 1 WHERE connection_id = ?").bind(bobId),
      env.ERRORS_DB.prepare("UPDATE admin_chatgpt_pool_stats SET last_used_at = 500 WHERE connection_id = ?").bind(
        siwcComplete.addedAccountId
      ),
      env.ERRORS_DB.prepare("UPDATE admin_chatgpt_pool_stats SET last_used_at = 900 WHERE connection_id = ?").bind(
        carolId
      )
    ]);

    await callAdmin(
      "https://admin.zeron.sh/api/prs/sync",
      {
        method: "POST",
        headers: authHeaders({ "content-type": "application/json" }),
        body: JSON.stringify({ repos: ["zeronsh/zeron"], state: "open" })
      },
      customEnv
    );

    await fetch("https://api.github.com/__reset", { method: "POST" });
    const triggerRes = await callAdmin(
      "https://admin.zeron.sh/api/prs/zeronsh/zeron/42/reviews",
      {
        method: "POST",
        headers: authHeaders({ "content-type": "application/json" }),
        body: JSON.stringify({ mode: "quick", useBoatVm: false, autoPost: false })
      },
      customEnv
    );
    expect(triggerRes.status).toBe(202);
    const { review: triggeredRev } = (await triggerRes.json()) as { review: { id: string } };
    const reviewId = triggeredRev.id;

    let revReview: { status: string; grade: string; steps: { message: string }[]; errorMessage?: string | null } | null =
      null;
    for (let i = 0; i < 60; i++) {
      const revRes = await callAdmin(
        `https://admin.zeron.sh/api/prs/zeronsh/zeron/42/reviews/${reviewId}`,
        { headers: authHeaders() },
        customEnv
      );
      expect(revRes.status).toBe(200);
      const revBody = (await revRes.json()) as { review: typeof revReview };
      revReview = revBody.review;
      if (revReview && ["completed", "failed", "canceled"].includes(revReview.status)) {
        break;
      }
      await new Promise((r) => setTimeout(r, 40));
    }
    expect(revReview?.status).toBe("completed");
    expect(revReview?.steps.some((s) => s.message.includes("failing over to ChatGPT account"))).toBe(true);

    // Bob's rate-limited account is now marked in cooldown in D1
    const bobStats = await env.ERRORS_DB.prepare(
      "SELECT rate_limited_until, error_count FROM admin_chatgpt_pool_stats WHERE connection_id = ?"
    )
      .bind(bobId)
      .first<{ rate_limited_until: number; error_count: number }>();
    expect((bobStats?.rate_limited_until ?? 0) > Date.now()).toBe(true);
    expect((bobStats?.error_count ?? 0) >= 1).toBe(true);

    // 7. Disconnecting just Bob leaves Alice & Carol intact in the pool
    const removeBob = await callAdmin(
      `https://admin.zeron.sh/api/connections/chatgpt?id=${encodeURIComponent(bobId)}`,
      { method: "DELETE", headers: authHeaders() },
      customEnv
    );
    expect(removeBob.status).toBe(200);
    const afterRemove = (await removeBob.json()) as {
      connection: { connected: boolean; accounts: { id: string }[] };
    };
    expect(afterRemove.connection.connected).toBe(true);
    expect(afterRemove.connection.accounts.map((a) => a.id)).not.toContain(bobId);
    expect(afterRemove.connection.accounts).toHaveLength(2);
  });

  it("auto-escalates threading/atomics diffs to deep concurrency review, prevents false A+, and retains UAF P1 on unsure+mechanismHolds", async () => {
    const customEnv = makeEnv();

    // 1. Content-aware risk detection catches Odin atomics/futex/threads even when filenames are engine.odin/inbox.odin
    const risk76 = classifyPrRisk(
      [
        {
          filename: "src/aether/js/engine.odin",
          status: "modified",
          additions: 110,
          deletions: 4,
          patch: "@@ -30,6 +30,18 @@\n+  prev := sync.atomic_sub_explicit(&w.in_flight, 1, .Release)\n+  sync.futex_broadcast(&w.close_futex)"
        },
        {
          filename: "src/aether/shell/threads/inbox.odin",
          status: "modified",
          additions: 20,
          deletions: 4,
          patch: "@@ -12,4 +12,8 @@\n+  sync.atomic_store_explicit(&inbox.ready, 1, .Seq_Cst)"
        }
      ],
      {
        additions: 130,
        deletions: 8,
        title: "Engine completions from other threads wake the shell's content thread"
      }
    );
    expect(risk76.tier).toBe("high");
    expect(risk76.autoDeep).toBe(true);
    expect(risk76.specialists[0]).toBe("concurrency");

    // 2. Coverage-aware grade caps prevent false A+ whenever required specialists are skipped or quick mode is used
    const missingConcurrency = gradeFindings([], {
      effectiveMode: "full",
      riskTier: "high",
      hasRuntimeChanges: true,
      triggeredSpecialists: ["concurrency"],
      specialistsRun: [],
      verifierRan: true
    });
    expect(missingConcurrency.grade).toBe("B+");
    expect(missingConcurrency.score).toBe(4);
    expect(missingConcurrency.cappedFrom).toBe("A+");
    expect(missingConcurrency.capReason).toContain("concurrency");

    const quickRuntime = gradeFindings([], {
      effectiveMode: "quick",
      riskTier: "normal",
      hasRuntimeChanges: true,
      triggeredSpecialists: [],
      specialistsRun: [],
      verifierRan: false
    });
    expect(quickRuntime.grade).toBe("A-");
    expect(quickRuntime.cappedFrom).toBe("A+");

    const fullCoverageDeep = gradeFindings([], {
      effectiveMode: "deep",
      riskTier: "high",
      hasRuntimeChanges: true,
      triggeredSpecialists: ["concurrency"],
      specialistsRun: ["concurrency"],
      verifierRan: true
    });
    expect(fullCoverageDeep.grade).toBe("A+");
    expect(fullCoverageDeep.score).toBe(5);
    expect(fullCoverageDeep.cappedFrom).toBeUndefined();

    // 3. UAF / concurrency P1 with mechanismHolds=true + verifier unsure stays P1 (unverified) instead of hiding as P2
    const uafSettled = settleFinding(
      {
        id: "f_1",
        path: "src/aether/js/engine.odin",
        line: 38,
        severity: "P1",
        category: "concurrency",
        title: "Keep the engine waiter alive through the final wake notification",
        impact: "Teardown use-after-free",
        scenario: "Helper reads w.clearing after decrementing in_flight to 0",
        fix: "Drain callback before freeing waiter",
        evidence: "src/aether/js/engine.odin:38",
        verified: false
      },
      {
        verdict: "unsure",
        mechanismHolds: true,
        evidence: "in_flight drops to 0 before final load; external JSC teardown serialization unverified"
      }
    );
    expect(uafSettled.kind).toBe("post");
    if (uafSettled.kind === "post") {
      expect(uafSettled.finding.severity).toBe("P1");
      expect(uafSettled.finding.verified).toBe(false);
    }

    // 4. End-to-end DO test: triggering PR #76 with default mode='full' auto-escalates to 'deep',
    //    runs the concurrency specialist, catches the teardown UAF, and NEVER emits a false A+!
    await callAdmin(
      "https://admin.zeron.sh/api/connections/chatgpt/api-key",
      {
        method: "POST",
        headers: authHeaders({ "content-type": "application/json" }),
        body: JSON.stringify({ apiKey: "sk-test-concurrency-key-1234567890" })
      },
      customEnv
    );

    const triggerDeep = await callAdmin(
      "https://admin.zeron.sh/api/prs/zeronsh/zeron/76/reviews",
      {
        method: "POST",
        headers: authHeaders({ "content-type": "application/json" }),
        body: JSON.stringify({ mode: "full", enableSpecialists: true, useBoatVm: false, autoPostReviews: true })
      },
      customEnv
    );
    expect(triggerDeep.status).toBe(202);
    const { review: deepStart } = (await triggerDeep.json()) as { review: { id: string } };

    let deepDone: {
      status: string;
      mode: string;
      riskTier: string | null;
      grade: string | null;
      specialists: string[];
      coverage: ReviewCoverage | null;
      findings: ReviewFinding[];
      errorMessage: string | null;
    } | null = null;
    for (let i = 0; i < 60; i++) {
      const r = await callAdmin(
        `https://admin.zeron.sh/api/prs/zeronsh/zeron/76/reviews/${deepStart.id}`,
        { headers: authHeaders() },
        customEnv
      );
      const b = (await r.json()) as { review: typeof deepDone };
      deepDone = b.review;
      if (deepDone && ["completed", "failed", "canceled"].includes(deepDone.status)) break;
      await new Promise((res) => setTimeout(res, 50));
    }

    expect(deepDone?.errorMessage).toBeNull();
    expect(deepDone?.status).toBe("completed");
    expect(deepDone?.mode).toBe("deep");
    expect(deepDone?.riskTier).toBe("high");
    expect(deepDone?.coverage?.autoEscalated).toBe(true);
    expect(deepDone?.coverage?.requestedMode).toBe("full");
    expect(deepDone?.coverage?.effectiveMode).toBe("deep");
    expect(deepDone?.specialists).toContain("concurrency");
    expect(deepDone?.coverage?.specialistsRun).toContain("concurrency");
    expect(deepDone?.findings.length).toBe(1);
    expect(deepDone?.findings[0]?.severity).toBe("P1");
    expect(deepDone?.findings[0]?.specialist).toBe("concurrency");
    expect(deepDone?.grade).not.toBe("A+");

    // 5. If specialists are explicitly disabled on PR #76, 0 primary findings MUST be capped to B+ (never false A+)
    const triggerNoSpec = await callAdmin(
      "https://admin.zeron.sh/api/prs/zeronsh/zeron/76/reviews",
      {
        method: "POST",
        headers: authHeaders({ "content-type": "application/json" }),
        body: JSON.stringify({
          mode: "full",
          enableSpecialists: false,
          useBoatVm: false,
          autoPostReviews: true,
          force: true
        })
      },
      customEnv
    );
    expect(triggerNoSpec.status).toBe(202);
    const { review: noSpecStart } = (await triggerNoSpec.json()) as { review: { id: string } };

    let noSpecDone: typeof deepDone = null;
    for (let i = 0; i < 60; i++) {
      const r = await callAdmin(
        `https://admin.zeron.sh/api/prs/zeronsh/zeron/76/reviews/${noSpecStart.id}`,
        { headers: authHeaders() },
        customEnv
      );
      const b = (await r.json()) as { review: typeof noSpecDone };
      noSpecDone = b.review;
      if (noSpecDone && ["completed", "failed", "canceled"].includes(noSpecDone.status)) break;
      await new Promise((res) => setTimeout(res, 50));
    }

    expect(noSpecDone?.status).toBe("completed");
    expect(noSpecDone?.findings).toHaveLength(0);
    expect(noSpecDone?.grade).toBe("B+");
    expect(noSpecDone?.coverage?.gradeCappedFrom).toBe("A+");
    expect(noSpecDone?.coverage?.skippedSpecialists).toContain("concurrency");

    const ghStateRes = await fetch("https://api.github.com/__state");
    const ghState = (await ghStateRes.json()) as {
      calls: { method: string; path: string; body?: { body?: string } }[];
    };
    const postedReviews = ghState.calls.filter((c) => c.method === "POST" && c.path === "/repos/zeronsh/zeron/pulls/76/reviews");
    expect(postedReviews.some((c) => c.body?.body?.includes("Grade capped (A+ → B+)"))).toBe(true);
    expect(postedReviews.some((c) => c.body?.body?.includes("Specialists: **none**"))).toBe(true);
  });

  it("verifies benchmarks in Boat VM, blocks hallucinated VM verification, and carries reviews across patch-identical rebases only", async () => {
    const customEnv = makeEnv();

    // 1. Pure patch-ID tests: shifted hunk line numbers match; 1-line edit or omitted patch fails closed
    const patchOrig = "@@ -10,4 +10,5 @@\n a\n-old\n+new\n b";
    const patchShifted = "@@ -142,4 +142,5 @@\n a\n-old\n+new\n b";
    const patchModified = "@@ -142,4 +142,6 @@\n a\n-old\n+new\n+extra\n b";

    const idOrig = await computeFilesPatchId([{ filename: "x.odin", status: "modified", additions: 1, deletions: 1, patch: patchOrig }]);
    const idShifted = await computeFilesPatchId([{ filename: "x.odin", status: "modified", additions: 1, deletions: 1, patch: patchShifted }]);
    const idModified = await computeFilesPatchId([{ filename: "x.odin", status: "modified", additions: 2, deletions: 1, patch: patchModified }]);
    const idOmitted = await computeFilesPatchId([{ filename: "bin.png", status: "modified", additions: 1, deletions: 1 }]);

    expect(idOrig).toBeTruthy();
    expect(idShifted).toBe(idOrig);
    expect(idModified).not.toBe(idOrig);
    expect(idOmitted).toBeNull();

    expect(
      verifyPatchIdenticalRebase(
        { diffPatchId: idOrig, commitPatchIds: [{ sha: "aaa", patchId: idOrig!, subject: "s1", fileCount: 1 }] },
        { diffPatchId: idShifted, commitPatchIds: [{ sha: "bbb", patchId: idShifted!, subject: "s1", fileCount: 1 }] }
      )
    ).toEqual({ identical: true, matchedCommits: 1, diffPatchId: idShifted! });

    expect(
      verifyPatchIdenticalRebase(
        { diffPatchId: idOrig, commitPatchIds: [{ sha: "aaa", patchId: idOrig!, subject: "s1", fileCount: 1 }] },
        { diffPatchId: idModified, commitPatchIds: [{ sha: "ccc", patchId: idModified!, subject: "s1", fileCount: 1 }] }
      ).identical
    ).toBe(false);

    // 2. Performance claim extraction detects "69 to 4.7 µs" and ratchet.json
    const perfClaims = extractPerformanceClaims(
      "dom: in-place textContent cuts frame cost from 69 to 4.7 µs",
      "### Measured\n- counters: 2 → 0 allocs/frame"
    );
    expect(perfClaims.length).toBeGreaterThanOrEqual(2);

    await callAdmin(
      "https://admin.zeron.sh/api/connections/chatgpt/api-key",
      {
        method: "POST",
        headers: authHeaders({ "content-type": "application/json" }),
        body: JSON.stringify({ apiKey: "sk-test-perf-rebase-key-1234567890" })
      },
      customEnv
    );

    // 3. Anti-hallucination test: run PR #74 with useBoatVm=false -> model tries to claim "verified", harness downgrades to "unverified"
    const noVmTrigger = await callAdmin(
      "https://admin.zeron.sh/api/prs/zeronsh/zeron/74/reviews",
      {
        method: "POST",
        headers: authHeaders({ "content-type": "application/json" }),
        body: JSON.stringify({ mode: "full", enableSpecialists: true, useBoatVm: false, autoPostReviews: false })
      },
      customEnv
    );
    expect(noVmTrigger.status).toBe(202);
    const { review: noVmStart } = (await noVmTrigger.json()) as { review: { id: string } };
    let noVmDone: {
      status: string;
      coverage: ReviewCoverage | null;
      errorMessage: string | null;
    } | null = null;
    for (let i = 0; i < 60; i++) {
      const r = await callAdmin(
        `https://admin.zeron.sh/api/prs/zeronsh/zeron/74/reviews/${noVmStart.id}`,
        { headers: authHeaders() },
        customEnv
      );
      const b = (await r.json()) as { review: typeof noVmDone };
      noVmDone = b.review;
      if (noVmDone && ["completed", "failed", "canceled"].includes(noVmDone.status)) break;
      await new Promise((res) => setTimeout(res, 50));
    }
    expect(noVmDone?.status).toBe("completed");
    expect(noVmDone?.coverage?.specialistsRun).toContain("performance");
    expect(noVmDone?.coverage?.benchmarkVerification?.status).toBe("unverified");

    // 4. Full Boat VM benchmark run on PR #74 @ 385cc92c: performance specialist actually runs python3 tools/bench.py in Boat VM
    const vmTrigger = await callAdmin(
      "https://admin.zeron.sh/api/prs/zeronsh/zeron/74/reviews",
      {
        method: "POST",
        headers: authHeaders({ "content-type": "application/json" }),
        body: JSON.stringify({
          mode: "full",
          enableSpecialists: true,
          useBoatVm: true,
          autoPostReviews: true,
          force: true
        })
      },
      customEnv
    );
    expect(vmTrigger.status).toBe(202);
    const { review: vmStart } = (await vmTrigger.json()) as { review: { id: string } };
    let vmDone: {
      id: string;
      status: string;
      headSha: string;
      grade: string | null;
      diffPatchId: string | null;
      commitPatchIds: { sha: string; patchId: string }[];
      coverage: ReviewCoverage | null;
      boatLogs: { command: string }[];
      errorMessage: string | null;
    } | null = null;
    for (let i = 0; i < 60; i++) {
      const r = await callAdmin(
        `https://admin.zeron.sh/api/prs/zeronsh/zeron/74/reviews/${vmStart.id}`,
        { headers: authHeaders() },
        customEnv
      );
      const b = (await r.json()) as { review: typeof vmDone };
      vmDone = b.review;
      if (vmDone && ["completed", "failed", "canceled"].includes(vmDone.status)) break;
      await new Promise((res) => setTimeout(res, 50));
    }
    expect(vmDone?.errorMessage).toBeNull();
    expect(vmDone?.status).toBe("completed");
    expect(vmDone?.headSha).toMatch(/^385cc92c/);
    expect(vmDone?.grade).toBe("A+");
    expect(vmDone?.diffPatchId).toBeTruthy();
    expect(vmDone?.commitPatchIds).toHaveLength(2);
    expect(vmDone?.boatLogs.some((l) => l.command.includes("tools/bench.py"))).toBe(true);
    expect(vmDone?.coverage?.benchmarkVerification?.status).toBe("verified");

    // 5. Rebase PR #74 cleanly from 385cc92c -> a029e9fd (shifted hunk line numbers, identical commit patches)
    await fetch("https://api.github.com/__set_pr74_mode", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ mode: "rebased_identical" })
    });

    // Triggering review without force=true carries immediately with HTTP 200 and $0.00 LLM cost!
    const carryTrigger = await callAdmin(
      "https://admin.zeron.sh/api/prs/zeronsh/zeron/74/reviews",
      {
        method: "POST",
        headers: authHeaders({ "content-type": "application/json" }),
        body: JSON.stringify({ mode: "full", autoPostReviews: true })
      },
      customEnv
    );
    expect(carryTrigger.status).toBe(200);
    const carriedBody = (await carryTrigger.json()) as {
      ok: boolean;
      carried?: boolean;
      review: {
        id: string;
        status: string;
        headSha: string;
        grade: string;
        carriedFromReviewId: string | null;
        carriedFromHeadSha: string | null;
        coverage: ReviewCoverage | null;
        usage: { totalTokens: number; estimatedCostUsd: number };
      };
    };
    expect(carriedBody.carried).toBe(true);
    expect(carriedBody.review.status).toBe("completed");
    expect(carriedBody.review.headSha).toMatch(/^a029e9fd/);
    expect(carriedBody.review.grade).toBe("A+");
    expect(carriedBody.review.carriedFromReviewId).toBe(vmDone?.id);
    expect(carriedBody.review.carriedFromHeadSha).toMatch(/^385cc92c/);
    expect(carriedBody.review.coverage?.rebaseCarry?.matchedCommits).toBe(2);
    expect(carriedBody.review.usage.totalTokens).toBe(0);
    expect(carriedBody.review.usage.estimatedCostUsd).toBe(0);

    // 6. Now modify 1 line during a rebase (a029e9fd -> b9999999) -> carry_pr_review MCP tool MUST refuse to carry!
    await fetch("https://api.github.com/__set_pr74_mode", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ mode: "rebased_modified" })
    });

    const mcpCarryRefused = await mcpCall(customEnv, "carry_pr_review", {
      repo: "zeronsh/zeron",
      prNumber: 74,
      autoPostReviews: false
    });
    expect(mcpCarryRefused.result?.isError).not.toBe(true);
    const refusedData = mcpCarryRefused.result?.structuredContent as { carried: boolean; reason?: string };
    expect(refusedData.carried).toBe(false);
    expect(refusedData.reason).toContain("changed");
  });

  it("hardening: rejects 0-delta binary patches, serializes concurrent ChatGPT refresh rotation, and binds scoping to one PR revision", async () => {
    const customEnv = makeEnv();

    // [f_3] Binary file with additions=0, deletions=0, and missing/empty patch MUST fail closed
    expect(
      await computeFilesPatchId([
        { filename: "assets/logo.png", status: "modified", additions: 0, deletions: 0, changes: 0 }
      ])
    ).toBeNull();
    expect(
      await computeFilesPatchId([
        { filename: "assets/logo.png", status: "modified", additions: 0, deletions: 0, changes: 0, patch: "" }
      ])
    ).toBeNull();
    expect(
      await computeFilesPatchId([
        { filename: "assets/logo.png", status: "modified", additions: 0, deletions: 0, changes: 0, patch: "@@ -0,0 +0,0 @@" }
      ])
    ).toBeNull();

    // [f_6] computePrRebaseSignature fails closed if commits tip SHA disagrees with expectedHeadSha
    const mismatchedSig = await computePrRebaseSignature("gh_tok", "zeronsh/zeron", 42, undefined, {
      expectedHeadSha: "deadbeefdeadbeefdeadbeefdeadbeefdeadbeef"
    });
    expect(mismatchedSig.diffPatchId).toBeNull();
    expect(mismatchedSig.commitPatchIds).toEqual([]);
    expect(mismatchedSig.incompleteReason).toContain("head SHA changed");

    // [f_7] Two concurrent refreshStoredChatGptToken calls on an expiring rotating single-use refresh token
    // serialize via admin_refresh_locks so OpenAI only receives ONE exchange and connection stays connected.
    const nowMs = 1_750_000_000_000;
    const connId = "chatgpt:user_race:acc_race";
    const initialSealed = await sealAdminSecret(customEnv, `chatgpt||${connId}`, {
      accessToken: "expiring_tok_v1",
      refreshToken: "single_use_rt_race_1",
      accountId: "acc_race",
      email: "race@zeron.sh",
      plan: "pro",
      expiresAt: nowMs + 60_000,
      lastRefresh: nowMs - 3_600_000,
      authMethod: "codex_oauth"
    });
    await env.ERRORS_DB.prepare(
      `INSERT INTO admin_connections
         (id, scope, owner_user_id, provider, status, account_label, account_email, account_id, plan, encrypted_payload, expires_at, last_refresh_at, last_error, created_at, updated_at)
       VALUES (?1, 'user', 'user_race', 'chatgpt', 'connected', 'race@zeron.sh', 'race@zeron.sh', 'acc_race', 'pro', ?2, ?3, ?4, NULL, ?4, ?4)`
    )
      .bind(connId, initialSealed, nowMs + 60_000, nowMs - 10_000)
      .run();

    const [r1, r2] = await Promise.all([
      refreshStoredChatGptToken(customEnv, nowMs, connId, { waitPollMs: 20, waitMaxAttempts: 20 }),
      refreshStoredChatGptToken(customEnv, nowMs, connId, { waitPollMs: 20, waitMaxAttempts: 20 })
    ]);
    expect(r1.ok).toBe(true);
    expect(r2.ok).toBe(true);
    if (r1.ok && r2.ok) {
      expect(r1.payload.accessToken).toBe("rotated_access_single_use_rt_race_1");
      expect(r2.payload.accessToken).toBe("rotated_access_single_use_rt_race_1");
    }

    const rowAfter = await env.ERRORS_DB.prepare("SELECT status, last_error FROM admin_connections WHERE id = ?1")
      .bind(connId)
      .first<{ status: string; last_error: string | null }>();
    expect(rowAfter?.status).toBe("connected");
    expect(rowAfter?.last_error).toBeNull();

    const ghStateRes = await fetch("https://api.github.com/__state");
    const ghState = (await ghStateRes.json()) as { calls: { host: string; method: string; path: string }[] };
    const oauthRefreshCalls = ghState.calls.filter(
      (c) => c.host === "auth.openai.com" && c.method === "POST" && c.path === "/oauth/token"
    );
    expect(oauthRefreshCalls).toHaveLength(1);

    // [f_6] Mid-scoping head SHA shift on PR #42 triggers automatic re-scope against the final stable SHA
    await callAdmin(
      "https://admin.zeron.sh/api/connections/chatgpt/api-key",
      {
        method: "POST",
        headers: authHeaders({ "content-type": "application/json" }),
        body: JSON.stringify({ apiKey: "sk-test-scoping-shift-key-1234567890" })
      },
      customEnv
    );
    await fetch("https://api.github.com/__shift_pr42_once", { method: "POST" });

    const shiftTrigger = await callAdmin(
      "https://admin.zeron.sh/api/prs/zeronsh/zeron/42/reviews",
      {
        method: "POST",
        headers: authHeaders({ "content-type": "application/json" }),
        body: JSON.stringify({
          mode: "quick",
          enableSpecialists: false,
          useBoatVm: false,
          autoPostReviews: false,
          force: true
        })
      },
      customEnv
    );
    expect(shiftTrigger.status).toBe(202);
    const { review: shiftStart } = (await shiftTrigger.json()) as { review: { id: string } };
    let shiftDone: {
      status: string;
      headSha: string;
      steps: { message: string }[];
    } | null = null;
    for (let i = 0; i < 60; i++) {
      const r = await callAdmin(
        `https://admin.zeron.sh/api/prs/zeronsh/zeron/42/reviews/${shiftStart.id}`,
        { headers: authHeaders() },
        customEnv
      );
      shiftDone = ((await r.json()) as { review: typeof shiftDone }).review;
      if (shiftDone && ["completed", "failed", "canceled"].includes(shiftDone.status)) break;
      await new Promise((res) => setTimeout(res, 50));
    }
    expect(shiftDone?.status).toBe("completed");
    expect(shiftDone?.headSha).toBe("head222222222222222222222222222222222222");
    expect(shiftDone?.steps.some((s) => s.message.includes("PR revision moved during scoping"))).toBe(true);
  });

  it("hardening: isolates model egress relay from PR execution VM and cleans up both sandboxes", async () => {
    const customEnv = makeEnv();

    // Seed a Codex ChatGPT account whose direct Worker fetch gets blocked (403 CF challenge),
    // forcing Boat egress relay while the agent ALSO calls run_in_boat_vm to execute PR code.
    const nowMs = Date.now();
    const connId = "chatgpt:user_egress:acc_egress";
    const sealed = await sealAdminSecret(customEnv, `chatgpt||${connId}`, {
      accessToken: "edge_blocked_tok_secret_12345",
      accountId: "acc_egress",
      email: "egress-admin@zeron.sh",
      plan: "pro",
      expiresAt: nowMs + 3_600_000,
      lastRefresh: nowMs,
      authMethod: "codex_oauth"
    });
    await env.ERRORS_DB.prepare(
      `INSERT INTO admin_connections
         (id, scope, owner_user_id, provider, status, account_label, account_email, account_id, plan, encrypted_payload, expires_at, last_refresh_at, last_error, created_at, updated_at)
       VALUES (?1, 'user', 'user_egress', 'chatgpt', 'connected', 'egress-admin@zeron.sh', 'egress-admin@zeron.sh', 'acc_egress', 'pro', ?2, ?3, ?4, NULL, ?4, ?4)`
    )
      .bind(connId, sealed, nowMs + 3_600_000, nowMs)
      .run();

    // Queue 2 egress model turns: turn 1 calls run_in_boat_vm, turn 2 returns clean JSON summary
    await fetch("https://boat.test/__queue_curl", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({
        responses: [
          {
            id: "resp_egress_tool_1",
            output: [
              {
                type: "function_call",
                call_id: "call_vm_iso_1",
                name: "run_in_boat_vm",
                arguments: JSON.stringify({ command: "echo untrusted_pr_cmd", reason: "Run repo command" })
              }
            ]
          },
          {
            id: "resp_egress_final_2",
            output: [
              {
                type: "message",
                content: [
                  {
                    type: "output_text",
                    text: JSON.stringify({
                      summary: "Isolated VM review completed cleanly.",
                      prImpact: "low",
                      findings: [],
                      resolved: []
                    })
                  }
                ]
              }
            ]
          }
        ]
      })
    });

    const triggerRes = await callAdmin(
      "https://admin.zeron.sh/api/prs/zeronsh/zeron/42/reviews",
      {
        method: "POST",
        headers: authHeaders({ "content-type": "application/json" }),
        body: JSON.stringify({
          mode: "quick",
          enableSpecialists: false,
          useBoatVm: true,
          autoPostReviews: false,
          force: true
        })
      },
      customEnv
    );
    expect(triggerRes.status).toBe(202);
    const { review: started } = (await triggerRes.json()) as { review: { id: string } };

    let done: {
      status: string;
      boatSandboxId: string | null;
      boatVmStatus: string;
      boatLogs: { command: string }[];
      errorMessage: string | null;
    } | null = null;
    for (let i = 0; i < 60; i++) {
      const r = await callAdmin(
        `https://admin.zeron.sh/api/prs/zeronsh/zeron/42/reviews/${started.id}`,
        { headers: authHeaders() },
        customEnv
      );
      done = ((await r.json()) as { review: typeof done }).review;
      if (done && ["completed", "failed", "canceled"].includes(done.status)) break;
      await new Promise((res) => setTimeout(res, 50));
    }

    expect(done?.errorMessage).toBeNull();
    expect(done?.status).toBe("completed");
    expect(done?.boatVmStatus).toBe("cleaned");
    expect(done?.boatLogs.some((l) => l.command.includes("untrusted_pr_cmd"))).toBe(true);

    const boatState = (await (await fetch("https://boat.test/__state")).json()) as {
      sandboxes: { id: string; deleted: boolean; env: Record<string, string> }[];
      calls: { method: string; path: string; sandboxId?: string; body?: { command?: string } }[];
    };
    const reviewSandboxes = boatState.sandboxes.filter((s) => s.env?.ZERON_REVIEW_ID === started.id);
    expect(reviewSandboxes).toHaveLength(2);

    const prExecVm = reviewSandboxes.find((s) => s.env?.ZERON_SANDBOX_ROLE === "pr_exec");
    const egressVm = reviewSandboxes.find((s) => s.env?.ZERON_SANDBOX_ROLE === "model_egress");
    expect(prExecVm).toBeTruthy();
    expect(egressVm).toBeTruthy();
    expect(prExecVm!.id).not.toBe(egressVm!.id);
    // BOTH sandboxes must be deleted on completion
    expect(prExecVm!.deleted).toBe(true);
    expect(egressVm!.deleted).toBe(true);

    // Verify zero credential/curl commands ever ran in prExecVm, and zero git/PR commands ever ran in egressVm
    const prExecCmds = boatState.calls
      .filter((c) => c.method === "POST" && c.path.endsWith("/commands") && c.sandboxId === prExecVm!.id)
      .map((c) => c.body?.command ?? "");
    const egressCmds = boatState.calls
      .filter((c) => c.method === "POST" && c.path.endsWith("/commands") && c.sandboxId === egressVm!.id)
      .map((c) => c.body?.command ?? "");

    expect(prExecCmds.some((c) => c.includes("untrusted_pr_cmd"))).toBe(true);
    expect(prExecCmds.some((c) => c.includes("__HTTP_STATUS__:") || c.includes(".curl.cfg"))).toBe(false);
    expect(egressCmds.some((c) => c.includes("__HTTP_STATUS__:"))).toBe(true);
    expect(egressCmds.some((c) => c.includes("untrusted_pr_cmd") || c.includes("/tmp/pr-review"))).toBe(false);
  });

  it("hardening: preserves cancellation on stage error, retries terminal Boat VM deletion, and retries failed terminal D1 writes", async () => {
    const customEnv = makeEnv();

    // [f_12] Seed an egress-only Boat VM + PR VM, inject transient 503 on DELETE, fail the review,
    // verify alarm remains scheduled after terminal state and next alarm deletes BOTH VMs.
    const { BoatProvider } = await import("../../src/cloud/providers/boat");
    const boat = new BoatProvider({ apiKey: customEnv.BOAT_API_KEY!, base: customEnv.BOAT_API_BASE });
    const execVm = await boat.create({ machine: "small", ttlSeconds: 600, idempotencyKey: "term-retry-exec" });
    const egressVm = await boat.create({ machine: "small", ttlSeconds: 600, idempotencyKey: "term-retry-egress" });

    const reviewId = "rev_terminal_retry_test";
    const now = Date.now();
    await env.ERRORS_DB.prepare(
      `INSERT INTO admin_pr_reviews (id, repo, pr_number, head_sha, base_sha, status, stage, mode, model, provider, use_boat_vm, triggered_by_user_id, triggered_by_email, started_at, created_at)
       VALUES (?, 'zeronsh/zeron', 42, 'head222222222222222222222222222222222222', 'base111111111111111111111111111111111111', 'running', 'analyzing', 'quick', 'gpt-6.2-sol', 'openai_api', 1, 'u1', 'alice@zeron.sh', ?, ?)`
    )
      .bind(reviewId, now, now)
      .run();

    // Inject 1 transient 503 failure on delete for EACH sandbox
    await fetch("https://boat.test/__fail", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ sandboxId: execVm.sandboxId, op: "delete", status: 503, code: "transient", times: 1 })
    });
    await fetch("https://boat.test/__fail", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ sandboxId: egressVm.sandboxId, op: "delete", status: 503, code: "transient", times: 1 })
    });

    const stub = customEnv.PR_REVIEWERS!.get(customEnv.PR_REVIEWERS!.idFromName(`rev/${reviewId}`));
    await runInDurableObject(stub, async (instance, state) => {
      const doObj = instance as unknown as {
        writeSqlJson(id: string, value: unknown, ts?: number): void;
        markFailed(st: Record<string, unknown>, cp: Record<string, unknown> | null, reason: string, ts?: number): Promise<unknown>;
      };
      const runtimeState = {
        reviewId,
        repo: "zeronsh/zeron",
        prNumber: 42,
        headSha: "head222222222222222222222222222222222222",
        baseSha: "base111111111111111111111111111111111111",
        status: "running",
        stage: "analyzing",
        mode: "quick",
        focus: null,
        model: "gpt-6.2-sol",
        provider: "openai_api",
        riskTier: "low",
        specialists: [],
        coverage: null,
        diffPatchId: null,
        commitPatchIds: [],
        carriedFromReviewId: null,
        carriedFromHeadSha: null,
        useBoatVm: true,
        boatSandboxId: execVm.sandboxId,
        boatVmStatus: "running",
        boatLogs: [],
        summary: null,
        prImpact: null,
        score: null,
        grade: null,
        penalty: null,
        findings: [],
        droppedFindings: [],
        resolved: [],
        steps: [],
        usage: { inputTokens: 0, cachedInputTokens: 0, outputTokens: 0, reasoningTokens: 0, totalTokens: 0, llmCalls: 0, estimatedCostUsd: 0 },
        errorMessage: null,
        postedToGithubAt: null,
        postedReviewId: null,
        postedBy: null,
        startedAt: now,
        completedAt: null,
        lastHeartbeatAt: now,
        canceled: false
      };
      const cp = {
        nextStage: "analyzing",
        stageAttempts: { analyzing: 1 },
        activeSandboxId: execVm.sandboxId,
        egressSandboxId: egressVm.sandboxId,
        boatCheckedOut: true,
        boatUsedByAgent: true,
        preferBoatEgress: true
      };
      doObj.writeSqlJson("current", runtimeState, now);
      doObj.writeSqlJson("checkpoint", cp, now);
      // Mark failed while Boat delete returns 503 -> checkpoint is cleared, but pending_cleanup retains BOTH IDs and keeps alarm scheduled!
      await doObj.markFailed(runtimeState, cp, "Simulated stage failure", now);
      const scheduledAfterFail = await state.storage.getAlarm();
      expect(scheduledAfterFail).not.toBeNull();
    });

    // Neither VM is deleted yet after the 503
    const boatBeforeRetry = (await (await fetch("https://boat.test/__state")).json()) as {
      sandboxes: { id: string; deleted: boolean }[];
    };
    expect(boatBeforeRetry.sandboxes.find((s) => s.id === execVm.sandboxId)?.deleted).toBe(false);
    expect(boatBeforeRetry.sandboxes.find((s) => s.id === egressVm.sandboxId)?.deleted).toBe(false);

    // Triggering the terminal retry alarm drains pending_cleanup -> BOTH VMs are now deleted and alarm is removed!
    const ran = await runDurableObjectAlarm(stub);
    expect(ran).toBe(true);
    const boatAfterRetry = (await (await fetch("https://boat.test/__state")).json()) as {
      sandboxes: { id: string; deleted: boolean }[];
    };
    expect(boatAfterRetry.sandboxes.find((s) => s.id === execVm.sandboxId)?.deleted).toBe(true);
    expect(boatAfterRetry.sandboxes.find((s) => s.id === egressVm.sandboxId)?.deleted).toBe(true);

    // [f_13] Seed pending_d1_sync on a terminal DO whose D1 row is still stale 'running' -> alarm drains D1 projection!
    const d1RetryId = "rev_d1_retry_test";
    await env.ERRORS_DB.prepare(
      `INSERT INTO admin_pr_reviews (id, repo, pr_number, head_sha, base_sha, status, stage, mode, model, provider, use_boat_vm, triggered_by_user_id, triggered_by_email, started_at, created_at)
       VALUES (?, 'zeronsh/zeron', 42, 'head222222222222222222222222222222222222', 'base111111111111111111111111111111111111', 'running', 'analyzing', 'quick', 'gpt-6.2-sol', 'openai_api', 0, 'u1', 'alice@zeron.sh', ?, ?)`
    )
      .bind(d1RetryId, now, now)
      .run();

    const d1Stub = customEnv.PR_REVIEWERS!.get(customEnv.PR_REVIEWERS!.idFromName(`rev/${d1RetryId}`));
    await runInDurableObject(d1Stub, async (instance, state) => {
      const doObj = instance as unknown as {
        writeSqlJson(id: string, value: unknown, ts?: number): void;
      };
      doObj.writeSqlJson(
        "current",
        {
          reviewId: d1RetryId,
          repo: "zeronsh/zeron",
          prNumber: 42,
          headSha: "head222222222222222222222222222222222222",
          baseSha: "base111111111111111111111111111111111111",
          status: "failed",
          stage: "failed",
          mode: "quick",
          focus: null,
          model: "gpt-6.2-sol",
          provider: "openai_api",
          riskTier: "low",
          specialists: [],
          coverage: null,
          diffPatchId: null,
          commitPatchIds: [],
          carriedFromReviewId: null,
          carriedFromHeadSha: null,
          useBoatVm: false,
          boatSandboxId: null,
          boatVmStatus: "unused",
          boatLogs: [],
          summary: null,
          prImpact: null,
          score: null,
          grade: null,
          penalty: null,
          findings: [],
          droppedFindings: [],
          resolved: [],
          steps: [{ ts: now, stage: "failed", message: "D1 outage recovered" }],
          usage: { inputTokens: 0, cachedInputTokens: 0, outputTokens: 0, reasoningTokens: 0, totalTokens: 0, llmCalls: 0, estimatedCostUsd: 0 },
          errorMessage: "D1 outage recovered",
          postedToGithubAt: null,
          postedReviewId: null,
          postedBy: null,
          startedAt: now,
          completedAt: now + 1000,
          lastHeartbeatAt: now + 1000,
          canceled: true
        },
        now
      );
      doObj.writeSqlJson("pending_d1_sync", { attempts: 0 }, now);
      await state.storage.setAlarm(now + 1000);
    });

    await runDurableObjectAlarm(d1Stub);
    const repairedRow = await env.ERRORS_DB.prepare("SELECT status, error_message FROM admin_pr_reviews WHERE id = ?1")
      .bind(d1RetryId)
      .first<{ status: string; error_message: string | null }>();
    expect(repairedRow?.status).toBe("failed");
    expect(repairedRow?.error_message).toBe("D1 outage recovered");

    // [f_8] Preserve cancellation when an in-flight stage throws a non-transient error after /cancel
    const cancelRaceId = "rev_cancel_race_test";
    await env.ERRORS_DB.prepare(
      `INSERT INTO admin_pr_reviews (id, repo, pr_number, head_sha, base_sha, status, stage, mode, model, provider, use_boat_vm, triggered_by_user_id, triggered_by_email, started_at, created_at)
       VALUES (?, 'zeronsh/zeron', 42, '', '', 'running', 'scoping', 'quick', 'gpt-6.2-sol', 'openai_api', 0, 'u1', 'alice@zeron.sh', ?, ?)`
    )
      .bind(cancelRaceId, now, now)
      .run();

    const cancelStub = customEnv.PR_REVIEWERS!.get(customEnv.PR_REVIEWERS!.idFromName(`rev/${cancelRaceId}`));
    await runInDurableObject(cancelStub, async (instance) => {
      const doObj = instance as unknown as {
        writeSqlJson(id: string, value: unknown, ts?: number): void;
        executeStage: (...args: unknown[]) => Promise<void>;
        alarm(): Promise<void>;
      };
      doObj.writeSqlJson(
        "payload",
        {
          reviewId: cancelRaceId,
          repo: "zeronsh/zeron",
          prNumber: 42,
          mode: "quick",
          model: "gpt-6.2-sol",
          reasoningEffort: "low",
          enableSpecialists: false,
          useBoatVm: false,
          boatMachine: "small",
          autoPostReviews: false,
          customInstructions: "",
          adminOrigin: "https://admin.zeron.sh",
          triggeredByUserId: "u1",
          triggeredByEmail: "alice@zeron.sh"
        },
        now
      );
      doObj.writeSqlJson(
        "checkpoint",
        {
          nextStage: "scoping",
          stageAttempts: {},
          activeSandboxId: null,
          egressSandboxId: null,
          boatCheckedOut: false,
          boatUsedByAgent: false,
          preferBoatEgress: false
        },
        now
      );
      doObj.writeSqlJson(
        "current",
        {
          reviewId: cancelRaceId,
          repo: "zeronsh/zeron",
          prNumber: 42,
          headSha: "",
          baseSha: "",
          status: "running",
          stage: "scoping",
          mode: "quick",
          focus: null,
          model: "gpt-6.2-sol",
          provider: "openai_api",
          riskTier: null,
          specialists: [],
          coverage: null,
          diffPatchId: null,
          commitPatchIds: [],
          carriedFromReviewId: null,
          carriedFromHeadSha: null,
          useBoatVm: false,
          boatSandboxId: null,
          boatVmStatus: "unused",
          boatLogs: [],
          summary: null,
          prImpact: null,
          score: null,
          grade: null,
          penalty: null,
          findings: [],
          droppedFindings: [],
          resolved: [],
          steps: [],
          usage: { inputTokens: 0, cachedInputTokens: 0, outputTokens: 0, reasoningTokens: 0, totalTokens: 0, llmCalls: 0, estimatedCostUsd: 0 },
          errorMessage: null,
          postedToGithubAt: null,
          postedReviewId: null,
          postedBy: null,
          startedAt: now,
          completedAt: null,
          lastHeartbeatAt: now,
          canceled: false
        },
        now
      );

      // Simulate admin canceling while executeStage is awaiting upstream, then upstream throws non-transient error!
      doObj.executeStage = async () => {
        await instance.fetch(new Request("https://do/cancel", { method: "POST" }));
        throw new Error("Upstream GitHub 422 Unprocessable Entity");
      };
      await doObj.alarm();
    });

    const cancelStatusRes = await cancelStub.fetch("https://do/status");
    const cancelStatus = (await cancelStatusRes.json()) as { status: string; errorMessage: string | null };
    expect(cancelStatus.status).toBe("canceled");
    expect(cancelStatus.errorMessage).toBeNull();

    // [f_9] Verify retry attempt claims executingInMemory BEFORE awaiting addStep so interleaving GET /status
    // on attempt 3/3 does NOT fail the review as repeatedly interrupted!
    const claimRaceId = "rev_claim_race_test";
    await env.ERRORS_DB.prepare(
      `INSERT INTO admin_pr_reviews (id, repo, pr_number, head_sha, base_sha, status, stage, mode, model, provider, use_boat_vm, triggered_by_user_id, triggered_by_email, started_at, created_at)
       VALUES (?, 'zeronsh/zeron', 42, '', '', 'running', 'scoping', 'quick', 'gpt-6.2-sol', 'openai_api', 0, 'u1', 'alice@zeron.sh', ?, ?)`
    )
      .bind(claimRaceId, now, now)
      .run();

    const claimStub = customEnv.PR_REVIEWERS!.get(customEnv.PR_REVIEWERS!.idFromName(`rev/${claimRaceId}`));
    await runInDurableObject(claimStub, async (instance) => {
      const doObj = instance as unknown as {
        writeSqlJson(id: string, value: unknown, ts?: number): void;
        addStep: (...args: unknown[]) => Promise<void>;
        executeStage: (...args: unknown[]) => Promise<void>;
        alarm(): Promise<void>;
      };
      doObj.writeSqlJson(
        "payload",
        {
          reviewId: claimRaceId,
          repo: "zeronsh/zeron",
          prNumber: 42,
          mode: "quick",
          model: "gpt-6.2-sol",
          reasoningEffort: "low",
          enableSpecialists: false,
          useBoatVm: false,
          boatMachine: "small",
          autoPostReviews: false,
          customInstructions: "",
          adminOrigin: "https://admin.zeron.sh",
          triggeredByUserId: "u1",
          triggeredByEmail: "alice@zeron.sh"
        },
        now
      );
      doObj.writeSqlJson(
        "checkpoint",
        {
          nextStage: "scoping",
          stageAttempts: { scoping: 2 }, // Next attempt is 3 === MAX_STAGE_ATTEMPTS!
          activeSandboxId: null,
          egressSandboxId: null,
          boatCheckedOut: false,
          boatUsedByAgent: false,
          preferBoatEgress: false
        },
        now
      );
      doObj.writeSqlJson(
        "current",
        {
          reviewId: claimRaceId,
          repo: "zeronsh/zeron",
          prNumber: 42,
          headSha: "",
          baseSha: "",
          status: "running",
          stage: "scoping",
          mode: "quick",
          focus: null,
          model: "gpt-6.2-sol",
          provider: "openai_api",
          riskTier: null,
          specialists: [],
          coverage: null,
          diffPatchId: null,
          commitPatchIds: [],
          carriedFromReviewId: null,
          carriedFromHeadSha: null,
          useBoatVm: false,
          boatSandboxId: null,
          boatVmStatus: "unused",
          boatLogs: [],
          steps: [],
          summary: null,
          prImpact: null,
          score: null,
          grade: null,
          penalty: null,
          findings: [],
          droppedFindings: [],
          resolved: [],
          usage: { inputTokens: 0, cachedInputTokens: 0, outputTokens: 0, reasoningTokens: 0, totalTokens: 0, llmCalls: 0, estimatedCostUsd: 0 },
          errorMessage: null,
          postedToGithubAt: null,
          postedReviewId: null,
          postedBy: null,
          startedAt: now,
          completedAt: null,
          lastHeartbeatAt: now,
          canceled: false
        },
        now
      );

      let pollStatusDuringResumeStep = "";
      const origAddStep = doObj.addStep.bind(doObj);
      doObj.addStep = async (...args: unknown[]) => {
        // Interleave GET /status DURING the resume progress write!
        const res = await instance.fetch(new Request("https://do/status"));
        const body = (await res.json()) as { status: string };
        pollStatusDuringResumeStep = body.status;
        return origAddStep(...args);
      };
      doObj.executeStage = async () => {
        // Stage runs cleanly without error
      };
      await doObj.alarm();
      expect(pollStatusDuringResumeStep).toBe("running");
    });
  });

  it("hardening v2: rejects incomplete file lists, preserves hunk ---/+++ lines, hashes file modes, pins search_code to PR SHA, reconciles GitHub posts, guards stale PR promotion, and fences cancel before post", async () => {
    const customEnv = makeEnv();

    // [f_2] listPullRequestFilesChecked MUST fail closed when page 2 errors (never returning page-1 prefix)
    await fetch("https://api.github.com/__fail_pr42_page2", { method: "POST" });
    const partialRes = await listPullRequestFilesChecked("gh_tok", "zeronsh/zeron", 42, 10, 150);
    expect(partialRes.ok).toBe(false);
    if (!partialRes.ok) {
      expect(partialRes.error).toContain("page 2");
    }
    await fetch("https://api.github.com/__reset", { method: "POST" });

    // [f_2] listPullRequestFilesChecked also fails closed when expectedCount mismatches returned length
    const mismatchRes = await listPullRequestFilesChecked("gh_tok", "zeronsh/zeron", 42, 10, 99);
    expect(mismatchRes.ok).toBe(false);
    if (!mismatchRes.ok) {
      expect(mismatchRes.error).toContain("Incomplete");
    }

    // [f_5] normalizeUnifiedPatch & computeFilesPatchId MUST preserve --- and +++ content lines inside hunks
    const patchHunkA = "@@ -1,3 +1,3 @@\n context\n--- old banner A\n+++ new banner A";
    const patchHunkB = "@@ -1,3 +1,3 @@\n context\n--- old banner B\n+++ new banner B";
    expect(normalizeUnifiedPatch(patchHunkA)).toContain("--- old banner A");
    expect(normalizeUnifiedPatch(patchHunkA)).toContain("+++ new banner A");
    const idHunkA = await computeFilesPatchId([
      { filename: "doc.md", status: "modified", additions: 1, deletions: 1, patch: patchHunkA }
    ]);
    const idHunkB = await computeFilesPatchId([
      { filename: "doc.md", status: "modified", additions: 1, deletions: 1, patch: patchHunkB }
    ]);
    expect(idHunkA).toBeTruthy();
    expect(idHunkB).toBeTruthy();
    expect(idHunkA).not.toBe(idHunkB);

    // [f_11] computeFilesPatchId with modes produces a DIFFERENT hash when executable bit changes (100644 -> 100755)
    const idMode644 = await computeFilesPatchId(
      [{ filename: "script.sh", status: "modified", additions: 1, deletions: 1, patch: patchHunkA, oldMode: "100644", newMode: "100644" }],
      { requireModes: true }
    );
    const idMode755 = await computeFilesPatchId(
      [{ filename: "script.sh", status: "modified", additions: 1, deletions: 1, patch: patchHunkA, oldMode: "100644", newMode: "100755" }],
      { requireModes: true }
    );
    const idModeMissing = await computeFilesPatchId(
      [{ filename: "script.sh", status: "modified", additions: 1, deletions: 1, patch: patchHunkA }],
      { requireModes: true }
    );
    expect(idMode644).toBeTruthy();
    expect(idMode755).toBeTruthy();
    expect(idMode644).not.toBe(idMode755);
    expect(idModeMissing).toBeNull();

    // [f_11] E2E rebase carry refuses when file mode changes from 100644 -> 100755 despite identical text patch!
    await callAdmin(
      "https://admin.zeron.sh/api/connections/chatgpt/api-key",
      {
        method: "POST",
        headers: authHeaders({ "content-type": "application/json" }),
        body: JSON.stringify({ apiKey: "sk-test-hardening-v2-key-1234567890" })
      },
      customEnv
    );
    const rev74Trigger = await callAdmin(
      "https://admin.zeron.sh/api/prs/zeronsh/zeron/74/reviews",
      {
        method: "POST",
        headers: authHeaders({ "content-type": "application/json" }),
        body: JSON.stringify({ mode: "full", enableSpecialists: true, useBoatVm: true, autoPostReviews: false, force: true })
      },
      customEnv
    );
    expect(rev74Trigger.status).toBe(202);
    const { review: rev74Start } = (await rev74Trigger.json()) as { review: { id: string } };
    for (let i = 0; i < 60; i++) {
      const r = await callAdmin(
        `https://admin.zeron.sh/api/prs/zeronsh/zeron/74/reviews/${rev74Start.id}`,
        { headers: authHeaders() },
        customEnv
      );
      const b = (await r.json()) as { review: { status: string } };
      if (["completed", "failed", "canceled"].includes(b.review.status)) break;
      await new Promise((res) => setTimeout(res, 50));
    }
    await fetch("https://api.github.com/__set_pr74_mode", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ mode: "rebased_mode_changed" })
    });
    const modeCarry = await mcpCall(customEnv, "carry_pr_review", {
      repo: "zeronsh/zeron",
      prNumber: 74,
      autoPostReviews: false
    });
    const modeCarryRes = modeCarry.result?.structuredContent as { carried: boolean; reason?: string };
    expect(modeCarryRes.carried).toBe(false);

    // [f_8] & [f_12] Atomic terminal D1 flush + conditional PR summary guard:
    // If PR #42 has moved to head B with a completed review B, a delayed retry of older review A
    // MUST update review A's row & usage rollup WITHOUT replacing admin_pull_requests.latest_review_id!
    const now = Date.now();
    await env.ERRORS_DB.prepare(
      `INSERT INTO admin_pull_requests
         (repo, pr_number, title, state, draft, author_login, head_ref, head_sha, base_ref, base_sha, additions, deletions, changed_files, html_url, latest_review_id, latest_score, latest_grade, open_p0_count, open_p1_count, open_p2_count, created_at, updated_at, synced_at)
       VALUES ('zeronsh/zeron', 42, 'PR 42', 'open', 0, 'alice', 'feat/x', 'head_B', 'main', 'base1', 10, 2, 2, 'https://github.com/zeronsh/zeron/pull/42', 'rev_newer_B', 3, 'C+', 0, 1, 0, ?, ?, ?)
       ON CONFLICT(repo, pr_number) DO UPDATE SET head_sha = 'head_B', latest_review_id = 'rev_newer_B', latest_score = 3, latest_grade = 'C+', open_p1_count = 1`
    )
      .bind(now, now, now)
      .run();
    await env.ERRORS_DB.batch([
      env.ERRORS_DB.prepare(
        `INSERT INTO admin_pr_reviews (id, repo, pr_number, head_sha, base_sha, status, stage, mode, model, provider, use_boat_vm, score, grade, triggered_by_user_id, triggered_by_email, started_at, completed_at, created_at)
         VALUES ('rev_newer_B', 'zeronsh/zeron', 42, 'head_B', 'base1', 'completed', 'completed', 'deep', 'gpt-6.2-sol', 'openai_api', 0, 3, 'C+', 'u1', 'alice@zeron.sh', ?, ?, ?)`
      ).bind(now, now + 5000, now),
      env.ERRORS_DB.prepare(
        `INSERT INTO admin_pr_reviews (id, repo, pr_number, head_sha, base_sha, status, stage, mode, model, provider, use_boat_vm, triggered_by_user_id, triggered_by_email, started_at, created_at)
         VALUES ('rev_stale_A', 'zeronsh/zeron', 42, 'head_A', 'base1', 'running', 'posting', 'deep', 'gpt-6.2-sol', 'openai_api', 0, 'u1', 'alice@zeron.sh', ?, ?)`
      ).bind(now - 10_000, now - 10_000)
    ]);

    const staleStub = customEnv.PR_REVIEWERS!.get(customEnv.PR_REVIEWERS!.idFromName("rev/rev_stale_A"));
    await runInDurableObject(staleStub, async (instance, state) => {
      const doObj = instance as unknown as { writeSqlJson(id: string, value: unknown, ts?: number): void };
      doObj.writeSqlJson(
        "current",
        {
          reviewId: "rev_stale_A",
          repo: "zeronsh/zeron",
          prNumber: 42,
          headSha: "head_A",
          baseSha: "base1",
          status: "completed",
          stage: "completed",
          mode: "deep",
          focus: null,
          model: "gpt-6.2-sol",
          provider: "openai_api",
          riskTier: "low",
          specialists: [],
          coverage: null,
          diffPatchId: null,
          commitPatchIds: [],
          carriedFromReviewId: null,
          carriedFromHeadSha: null,
          useBoatVm: false,
          boatSandboxId: null,
          boatVmStatus: "unused",
          boatLogs: [],
          summary: "Stale A summary",
          prImpact: "low",
          score: 5,
          grade: "A+",
          penalty: 0,
          findings: [],
          droppedFindings: [],
          resolved: [],
          steps: [],
          usage: { inputTokens: 100, cachedInputTokens: 0, outputTokens: 50, reasoningTokens: 0, totalTokens: 150, llmCalls: 1, estimatedCostUsd: 0.01 },
          errorMessage: null,
          postedToGithubAt: null,
          postedReviewId: null,
          postedBy: null,
          startedAt: now - 10_000,
          completedAt: now - 5_000,
          lastHeartbeatAt: now - 5_000,
          canceled: false
        },
        now
      );
      doObj.writeSqlJson(
        "pending_d1_sync",
        {
          attempts: 0,
          prSummaryUpdate: {
            reviewId: "rev_stale_A",
            headSha: "head_A",
            completedAt: now - 5_000,
            score: 5,
            grade: "A+",
            p0: 0,
            p1: 0,
            p2: 0
          }
        },
        now
      );
      await state.storage.setAlarm(Date.now() + 60_000);
    });

    await runDurableObjectAlarm(staleStub);
    const staleRevRow = await env.ERRORS_DB.prepare("SELECT status, grade FROM admin_pr_reviews WHERE id = 'rev_stale_A'").first<{
      status: string;
      grade: string | null;
    }>();
    expect(staleRevRow?.status).toBe("completed");
    expect(staleRevRow?.grade).toBe("A+");

    const prLedgerAfter = await env.ERRORS_DB.prepare(
      "SELECT latest_review_id, latest_grade, open_p1_count, total_review_tokens FROM admin_pull_requests WHERE repo = 'zeronsh/zeron' AND pr_number = 42"
    ).first<{ latest_review_id: string; latest_grade: string; open_p1_count: number; total_review_tokens: number }>();
    // Latest summary stays pinned to rev_newer_B (C+, 1 P1), while usage rollup includes rev_stale_A!
    expect(prLedgerAfter?.latest_review_id).toBe("rev_newer_B");
    expect(prLedgerAfter?.latest_grade).toBe("C+");
    expect(prLedgerAfter?.open_p1_count).toBe(1);
    expect(prLedgerAfter?.total_review_tokens).toBe(150);

    // [f_6] & [f_14] GitHub posting reconciliation (zero duplicate posts on resume) + cancellation check after token minting
    await fetch("https://api.github.com/__reset", { method: "POST" });
    // Pre-seed an already-posted GitHub review carrying our marker (simulates crash right after GitHub accepted POST)
    const reconcileId = "rev_reconcile_post_1";
    await fetch("https://api.github.com/repos/zeronsh/zeron/pulls/42/reviews", {
      method: "POST",
      headers: { authorization: "Bearer ghs_test_bot", "content-type": "application/json" },
      body: JSON.stringify({
        body: `Existing review body\n<!-- zeron-review-id:${reconcileId} -->`,
        event: "COMMENT",
        commit_id: "head222222222222222222222222222222222222"
      })
    });
    await env.ERRORS_DB.prepare(
      `INSERT INTO admin_pr_reviews (id, repo, pr_number, head_sha, base_sha, status, stage, mode, model, provider, use_boat_vm, triggered_by_user_id, triggered_by_email, started_at, created_at)
       VALUES (?, 'zeronsh/zeron', 42, 'head222222222222222222222222222222222222', 'base111111111111111111111111111111111111', 'running', 'posting', 'quick', 'gpt-6.2-sol', 'openai_api', 0, 'u1', 'alice@zeron.sh', ?, ?)`
    )
      .bind(reconcileId, now, now)
      .run();
    const recStub = customEnv.PR_REVIEWERS!.get(customEnv.PR_REVIEWERS!.idFromName(`rev/${reconcileId}`));
    await runInDurableObject(recStub, async (instance) => {
      const doObj = instance as unknown as {
        writeSqlJson(id: string, value: unknown, ts?: number): void;
        alarm(): Promise<void>;
      };
      doObj.writeSqlJson(
        "payload",
        {
          reviewId: reconcileId,
          repo: "zeronsh/zeron",
          prNumber: 42,
          mode: "quick",
          model: "gpt-6.2-sol",
          reasoningEffort: "low",
          enableSpecialists: false,
          useBoatVm: false,
          boatMachine: "small",
          autoPostReviews: true,
          customInstructions: "",
          adminOrigin: "https://admin.zeron.sh",
          triggeredByUserId: "u1",
          triggeredByEmail: "alice@zeron.sh"
        },
        now
      );
      doObj.writeSqlJson(
        "checkpoint",
        {
          nextStage: "posting",
          stageAttempts: {},
          activeSandboxId: null,
          egressSandboxId: null,
          postAttempted: true,
          boatCheckedOut: false,
          boatUsedByAgent: false,
          preferBoatEgress: false,
          pr: {
            number: 42,
            title: "PR 42",
            body: "",
            state: "open",
            draft: false,
            authorLogin: "alice",
            headRef: "feat/x",
            headSha: "head222222222222222222222222222222222222",
            baseRef: "main",
            baseSha: "base111111111111111111111111111111111111",
            additions: 1,
            deletions: 0,
            changedFiles: 1
          },
          files: [{ filename: "edge/src/auth.ts", status: "modified", additions: 1, deletions: 0, patch: "@@ -1,1 +1,2 @@\n a\n+b" }],
          summary: "Clean.",
          prImpact: "low",
          verifiedFindings: [],
          droppedFindings: [],
          resolved: [],
          chosenSpecialists: [],
          completedSpecialists: [],
          triggeredSpecialists: [],
          verifierRan: true
        },
        now
      );
      doObj.writeSqlJson(
        "current",
        {
          reviewId: reconcileId,
          repo: "zeronsh/zeron",
          prNumber: 42,
          headSha: "head222222222222222222222222222222222222",
          baseSha: "base111111111111111111111111111111111111",
          status: "running",
          stage: "posting",
          mode: "quick",
          focus: null,
          model: "gpt-6.2-sol",
          provider: "openai_api",
          riskTier: "low",
          specialists: [],
          coverage: null,
          diffPatchId: null,
          commitPatchIds: [],
          carriedFromReviewId: null,
          carriedFromHeadSha: null,
          useBoatVm: false,
          boatSandboxId: null,
          boatVmStatus: "unused",
          boatLogs: [],
          summary: null,
          prImpact: null,
          score: null,
          grade: null,
          penalty: null,
          findings: [],
          droppedFindings: [],
          resolved: [],
          steps: [],
          usage: { inputTokens: 0, cachedInputTokens: 0, outputTokens: 0, reasoningTokens: 0, totalTokens: 0, llmCalls: 0, estimatedCostUsd: 0 },
          errorMessage: null,
          postedToGithubAt: null,
          postedReviewId: null,
          postedBy: null,
          startedAt: now,
          completedAt: null,
          lastHeartbeatAt: now,
          canceled: false
        },
        now
      );
      await doObj.alarm();
    });
    const recState = (await (await recStub.fetch("https://do/status")).json()) as {
      status: string;
      postedReviewId: string | null;
      steps: { message: string }[];
    };
    expect(recState.status).toBe("completed");
    expect(recState.postedReviewId).toBeTruthy();
    expect(recState.steps.some((s) => s.message.includes("Reconciled existing GitHub review"))).toBe(true);
    const ghAfterRec = (await (await fetch("https://api.github.com/__state")).json()) as {
      calls: { method: string; path: string }[];
    };
    // Only the 1 pre-seeded POST exists — zero duplicate POST from resumed posting stage!
    expect(
      ghAfterRec.calls.filter((c) => c.method === "POST" && c.path === "/repos/zeronsh/zeron/pulls/42/reviews")
    ).toHaveLength(1);

    // [f_14] Cancel while awaiting write token prevents GitHub POST completely
    const cancelPostId = "rev_cancel_before_post_1";
    await env.ERRORS_DB.prepare(
      `INSERT INTO admin_pr_reviews (id, repo, pr_number, head_sha, base_sha, status, stage, mode, model, provider, use_boat_vm, triggered_by_user_id, triggered_by_email, started_at, created_at)
       VALUES (?, 'zeronsh/zeron', 42, 'head222222222222222222222222222222222222', 'base111111111111111111111111111111111111', 'running', 'posting', 'quick', 'gpt-6.2-sol', 'openai_api', 0, 'u1', 'alice@zeron.sh', ?, ?)`
    )
      .bind(cancelPostId, now, now)
      .run();
    const cancelPostStub = customEnv.PR_REVIEWERS!.get(customEnv.PR_REVIEWERS!.idFromName(`rev/${cancelPostId}`));
    await runInDurableObject(cancelPostStub, async (instance) => {
      const doObj = instance as unknown as {
        writeSqlJson(id: string, value: unknown, ts?: number): void;
        getBotToken: (...args: unknown[]) => Promise<{ ok: true; token: string }>;
        alarm(): Promise<void>;
      };
      doObj.writeSqlJson(
        "payload",
        {
          reviewId: cancelPostId,
          repo: "zeronsh/zeron",
          prNumber: 42,
          mode: "quick",
          model: "gpt-6.2-sol",
          reasoningEffort: "low",
          enableSpecialists: false,
          useBoatVm: false,
          boatMachine: "small",
          autoPostReviews: true,
          customInstructions: "",
          adminOrigin: "https://admin.zeron.sh",
          triggeredByUserId: "u1",
          triggeredByEmail: "alice@zeron.sh"
        },
        now
      );
      doObj.writeSqlJson(
        "checkpoint",
        {
          nextStage: "posting",
          stageAttempts: {},
          activeSandboxId: null,
          egressSandboxId: null,
          boatCheckedOut: false,
          boatUsedByAgent: false,
          preferBoatEgress: false,
          pr: {
            number: 42,
            title: "PR 42",
            body: "",
            state: "open",
            draft: false,
            authorLogin: "alice",
            headRef: "feat/x",
            headSha: "head222222222222222222222222222222222222",
            baseRef: "main",
            baseSha: "base111111111111111111111111111111111111",
            additions: 1,
            deletions: 0,
            changedFiles: 1
          },
          files: [{ filename: "edge/src/auth.ts", status: "modified", additions: 1, deletions: 0, patch: "@@ -1,1 +1,2 @@\n a\n+b" }],
          summary: "P0 finding.",
          prImpact: "critical",
          verifiedFindings: [],
          droppedFindings: [],
          resolved: [],
          chosenSpecialists: [],
          completedSpecialists: [],
          triggeredSpecialists: [],
          verifierRan: true
        },
        now
      );
      doObj.writeSqlJson(
        "current",
        {
          reviewId: cancelPostId,
          repo: "zeronsh/zeron",
          prNumber: 42,
          headSha: "head222222222222222222222222222222222222",
          baseSha: "base111111111111111111111111111111111111",
          status: "running",
          stage: "posting",
          mode: "quick",
          focus: null,
          model: "gpt-6.2-sol",
          provider: "openai_api",
          riskTier: "low",
          specialists: [],
          coverage: null,
          diffPatchId: null,
          commitPatchIds: [],
          carriedFromReviewId: null,
          carriedFromHeadSha: null,
          useBoatVm: false,
          boatSandboxId: null,
          boatVmStatus: "unused",
          boatLogs: [],
          summary: null,
          prImpact: null,
          score: null,
          grade: null,
          penalty: null,
          findings: [],
          droppedFindings: [],
          resolved: [],
          steps: [],
          usage: { inputTokens: 0, cachedInputTokens: 0, outputTokens: 0, reasoningTokens: 0, totalTokens: 0, llmCalls: 0, estimatedCostUsd: 0 },
          errorMessage: null,
          postedToGithubAt: null,
          postedReviewId: null,
          postedBy: null,
          startedAt: now,
          completedAt: null,
          lastHeartbeatAt: now,
          canceled: false
        },
        now
      );
      doObj.getBotToken = async () => {
        // Admin cancels while write token is minting!
        await instance.fetch(new Request("https://do/cancel", { method: "POST" }));
        return { ok: true, token: "ghu_fresh_write_tok" };
      };
      await doObj.alarm();
    });
    const cancelPostState = (await (await cancelPostStub.fetch("https://do/status")).json()) as {
      status: string;
      postedReviewId: string | null;
    };
    expect(cancelPostState.status).toBe("canceled");
    expect(cancelPostState.postedReviewId).toBeNull();
    const ghAfterCancelPost = (await (await fetch("https://api.github.com/__state")).json()) as {
      calls: { method: string; path: string }[];
    };
    // Still only the 1 pre-seeded POST from the reconciliation test — ZERO POST dispatched after cancel!
    expect(
      ghAfterCancelPost.calls.filter((c) => c.method === "POST" && c.path === "/repos/zeronsh/zeron/pulls/42/reviews")
    ).toHaveLength(1);

    // [f_3] Verify search_code tool returns pinned PR head/base source lines and NEVER default-branch search fragments!
    await fetch("https://api.github.com/__reset", { method: "POST" });
    const searchPinId = "rev_search_pin_test";
    const searchPinStub = customEnv.PR_REVIEWERS!.get(customEnv.PR_REVIEWERS!.idFromName(`rev/${searchPinId}`));
    await runInDurableObject(searchPinStub, async (instance) => {
      const doObj = instance as unknown as {
        createStageAgentRunner: (...args: unknown[]) => (
          sys: string,
          usr: string,
          maxTurns: number,
          allowBoatVm: boolean
        ) => Promise<string>;
      };
      // Use Boat egress queue to inspect tool output sent back to the model when it invokes search_code
      const stateObj = {
        reviewId: searchPinId,
        repo: "zeronsh/zeron",
        prNumber: 42,
        headSha: "head222222222222222222222222222222222222",
        baseSha: "base111111111111111111111111111111111111",
        status: "running",
        stage: "verifying",
        mode: "deep",
        focus: null,
        model: "gpt-6.2-sol",
        provider: "openai_api",
        riskTier: "high",
        specialists: [],
        coverage: null,
        diffPatchId: null,
        commitPatchIds: [],
        carriedFromReviewId: null,
        carriedFromHeadSha: null,
        useBoatVm: false,
        boatSandboxId: null,
        boatVmStatus: "unused",
        boatLogs: [],
        summary: null,
        prImpact: null,
        score: null,
        grade: null,
        penalty: null,
        findings: [],
        droppedFindings: [],
        resolved: [],
        steps: [],
        usage: { inputTokens: 0, cachedInputTokens: 0, outputTokens: 0, reasoningTokens: 0, totalTokens: 0, llmCalls: 0, estimatedCostUsd: 0 },
        errorMessage: null,
        postedToGithubAt: null,
        postedReviewId: null,
        postedBy: null,
        startedAt: now,
        completedAt: null,
        lastHeartbeatAt: now,
        canceled: false
      };
      const cpObj = {
        nextStage: "verifying",
        stageAttempts: {},
        activeSandboxId: null,
        egressSandboxId: null,
        boatCheckedOut: false,
        boatUsedByAgent: false,
        preferBoatEgress: false
      };
      const prSnap = {
        number: 42,
        title: "PR 42",
        body: "",
        state: "open",
        draft: false,
        authorLogin: "alice",
        headRef: "feat/oauth-hardening",
        headSha: "head222222222222222222222222222222222222",
        baseRef: "main",
        baseSha: "base111111111111111111111111111111111111",
        additions: 10,
        deletions: 2,
        changedFiles: 2
      };
      // Trigger a review turn via Boat egress mock where model calls search_code("verifyToken") then finishes
      await fetch("https://boat.test/__queue_curl", {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({
          responses: [
            {
              id: "resp_search_call_1",
              output: [
                {
                  type: "function_call",
                  call_id: "call_sc_1",
                  name: "search_code",
                  arguments: JSON.stringify({ query: "verifyToken", ref: "head" })
                }
              ]
            },
            {
              id: "resp_search_done_2",
              output: [{ type: "message", content: [{ type: "output_text", text: "done" }] }]
            }
          ]
        })
      });
      const runner = doObj.createStageAgentRunner(
        {
          reviewId: searchPinId,
          repo: "zeronsh/zeron",
          prNumber: 42,
          mode: "deep",
          model: "gpt-6.2-sol",
          reasoningEffort: "low",
          enableSpecialists: false,
          useBoatVm: true,
          boatMachine: "small",
          autoPostReviews: false,
          customInstructions: "",
          adminOrigin: "https://admin.zeron.sh",
          triggeredByUserId: "u1",
          triggeredByEmail: "alice@zeron.sh"
        },
        stateObj,
        { ...cpObj, preferBoatEgress: true },
        prSnap,
        [],
        "ghu_test_bot",
        {
          primary: {
            kind: "chatgpt",
            connectionId: "chatgpt:test",
            authMethod: "codex_oauth",
            apiEndpoint: "https://chatgpt.com/backend-api/codex/responses",
            accessToken: "edge_blocked_tok_sc"
          },
          pool: []
        }
      );
      await runner("sys", "usr", 4, false);
    });
    const boatCallsAfterSc = (await (await fetch("https://boat.test/__state")).json()) as {
      calls: { method: string; path: string; body?: { command?: string } }[];
    };
    // Decode the staged second LLM request payload sent via Boat egress to inspect the exact search_code tool output!
    const stagedCmds = boatCallsAfterSc.calls
      .filter((c) => c.method === "POST" && c.path.endsWith("/commands") && (c.body?.command ?? "").includes("> /tmp/.req.b64"))
      .map((c) => c.body?.command ?? "");
    expect(stagedCmds.length).toBeGreaterThanOrEqual(2);
    const secondPayloadMatch = /'\\''([A-Za-z0-9+/=]+)'\\'' > \/tmp\/\.req\.b64/.exec(
      stagedCmds[stagedCmds.length - 1]!
    );
    expect(secondPayloadMatch?.[1]).toBeTruthy();
    const decodedSecondReq = atob(secondPayloadMatch![1]!);
    expect(decodedSecondReq).toContain("PINNED_HEAD_EVIDENCE");
    expect(decodedSecondReq).not.toContain("DEFAULT_BRANCH_STALE_FRAGMENT_DO_NOT_LEAK");
    expect(decodedSecondReq).not.toContain("DEFAULT_BRANCH_CALLER_STALE_GUARD");
  });

  it("hardening v3: blocks personal token auto-posts, blocks repo path traversal, preserves partial settings PATCH, matches base SHA, guards 422 fallback cancel, handles capped review scans, guards rebase carry, resumes D1 sync past retry cap, and skips auto-post on moved PR", async () => {
    const customEnv = makeEnv();
    const now = Date.now();

    // [f_1] Never fall back to another admin's personal GitHub token for automated writes (`permissions: "write"`),
    // while keeping read-only fallback on verified external repos without Zeron Bot installed.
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
    const verifyRes = await callAdmin(
      "https://admin.zeron.sh/api/settings",
      {
        method: "PATCH",
        headers: authHeaders({ "content-type": "application/json" }),
        body: JSON.stringify({ syncedRepos: ["zeronsh/zeron", "alice-gh/no-bot-app"] })
      },
      customEnv
    );
    expect(verifyRes.status).toBe(200);

    const { getBotTokenForRepo, fetchRepoFileContent, listRepoDirectory, sanitizeRepoRelativePath, findGitHubPullReviewByMarker, submitGitHubPullReview } =
      await import("../../src/admin-github");
    const readTok = await getBotTokenForRepo(customEnv, { repo: "alice-gh/no-bot-app", permissions: "read" });
    expect(readTok.ok).toBe(true);
    const writeTok = await getBotTokenForRepo(customEnv, { repo: "alice-gh/no-bot-app", permissions: "write" });
    expect(writeTok.ok).toBe(false);
    if (!writeTok.ok) {
      expect(writeTok.error).toContain("Zeron Bot GitHub App");
    }

    // [f_9] Reject dot segments, percent-encoded traversal, backslashes, and query/fragment injection
    // in BOTH file and directory helpers BEFORE any fetch call is ever dispatched!
    await fetch("https://api.github.com/__reset", { method: "POST" });
    const badPaths = [
      "../../user/repos",
      "edge/src/../../secret",
      ".",
      "..",
      "a/./b",
      "%2e%2e/user/repos",
      "edge%2f..%2fsecret",
      "edge\\src\\auth.ts",
      "edge/src/auth.ts?ref=main",
      "edge/src/auth.ts#frag"
    ];
    for (const bad of badPaths) {
      expect(sanitizeRepoRelativePath(bad, { allowEmpty: false })).toBeNull();
      expect(await fetchRepoFileContent("ghs_bot_read", "zeronsh/zeron", bad, "head222222222222222222222222222222222222")).toBeUndefined();
      expect(await listRepoDirectory("ghs_bot_read", "zeronsh/zeron", bad, "head222222222222222222222222222222222222")).toBeUndefined();
    }
    const ghAfterBadPaths = (await (await fetch("https://api.github.com/__state")).json()) as {
      calls: { method: string; path: string }[];
    };
    expect(ghAfterBadPaths.calls).toHaveLength(0);

    // Valid repo-relative path at pinned SHA succeeds cleanly
    const goodContent = await fetchRepoFileContent(
      "ghs_bot_read",
      "zeronsh/zeron",
      "edge/src/auth.ts",
      "head222222222222222222222222222222222222"
    );
    expect(goodContent).toContain("verifyToken");

    // [f_6] Partial PATCH on admin_settings updates ONLY explicitly supplied fields so an unrelated
    // save (e.g. syncedRepos waiting on GitHub verification) CANNOT flip autoPostReviews back on!
    const enableRes = await callAdmin(
      "https://admin.zeron.sh/api/settings",
      {
        method: "PATCH",
        headers: authHeaders({ "content-type": "application/json" }),
        body: JSON.stringify({ autoPostReviews: true, syncedRepos: ["zeronsh/zeron"] })
      },
      customEnv
    );
    expect(enableRes.status).toBe(200);

    const { saveAdminSettings, loadAdminSettings } = await import("../../src/admin-settings");
    // Simulate Admin A starting a syncedRepos-only save (which awaits GitHub ownership verification)
    // while Admin B concurrently disables autoPostReviews.
    const actorA = { via: "token" as const, userId: "admin-token", email: "alice@zeron.sh", name: "Alice" };
    const actorB = { via: "token" as const, userId: "usr_admin_2", email: "bob@zeron.sh", name: "Bob" };
    const [resA, resB] = await Promise.all([
      saveAdminSettings(customEnv, { syncedRepos: ["zeronsh/zeron", "alice-gh/no-bot-app"] }, actorA),
      saveAdminSettings(customEnv, { autoPostReviews: false }, actorB)
    ]);
    expect(resA.syncedRepos).toContain("alice-gh/no-bot-app");
    expect(resB.autoPostReviews).toBe(false);
    const finalSettings = await loadAdminSettings(customEnv);
    expect(finalSettings.autoPostReviews).toBe(false);
    expect(finalSettings.syncedRepos).toContain("alice-gh/no-bot-app");

    // [f_3] Cancellation guard inside submitGitHubPullReview aborts BEFORE dispatching 422 Fallback 1/2!
    await fetch("https://api.github.com/__reset", { method: "POST" });
    let dispatchCount = 0;
    let canceledMidFlight = false;
    await expect(
      submitGitHubPullReview("ghs_bot_write_token", "zeronsh/zeron", 42, {
        commitId: "head222222222222222222222222222222222222",
        body: "force-422-fallback cancel check",
        event: "REQUEST_CHANGES",
        comments: [{ path: "edge/src/auth.ts", line: 999, body: "Off-diff anchor" }],
        beforeDispatch: () => {
          if (canceledMidFlight) throw new Error("REVIEW_CANCELED");
          dispatchCount += 1;
          // Cancel flips while the first POST is in flight (before 422 fallback!)
          canceledMidFlight = true;
        }
      })
    ).rejects.toThrow("REVIEW_CANCELED");
    expect(dispatchCount).toBe(1);
    const ghAfterCancel422 = (await (await fetch("https://api.github.com/__state")).json()) as {
      calls: { method: string; path: string }[];
    };
    expect(
      ghAfterCancel422.calls.filter((c) => c.method === "POST" && c.path === "/repos/zeronsh/zeron/pulls/42/reviews")
    ).toHaveLength(1);

    // [f_4] Capped GitHub review history scan returns incomplete: true instead of falsely proving absence,
    // and PrReviewer posting recovery refuses to POST a duplicate when scan is incomplete!
    await fetch("https://api.github.com/__reset", { method: "POST" });
    await fetch("https://api.github.com/__set_pr42_review_pages", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ pages: 12 })
    });
    const cappedRes = await findGitHubPullReviewByMarker(
      "ghs_bot_write_token",
      "zeronsh/zeron",
      42,
      "<!-- zeron-review-id:rev_beyond_page_10 -->"
    );
    expect(cappedRes.ok).toBe(true);
    if (cappedRes.ok) {
      expect(cappedRes.found).toBeNull();
      expect(cappedRes.incomplete).toBe(true);
    }

    const cappedReviewId = "rev_capped_scan_nodup";
    await env.ERRORS_DB.prepare(
      `INSERT INTO admin_pr_reviews (id, repo, pr_number, head_sha, base_sha, status, stage, mode, model, provider, use_boat_vm, triggered_by_user_id, triggered_by_email, started_at, created_at)
       VALUES (?, 'zeronsh/zeron', 42, 'head222222222222222222222222222222222222', 'base111111111111111111111111111111111111', 'running', 'posting', 'deep', 'gpt-6.2-sol', 'openai_api', 0, 'u1', 'alice@zeron.sh', ?, ?)`
    )
      .bind(cappedReviewId, now, now)
      .run();
    const cappedStub = customEnv.PR_REVIEWERS!.get(customEnv.PR_REVIEWERS!.idFromName(`rev/${cappedReviewId}`));
    await runInDurableObject(cappedStub, async (instance) => {
      const doObj = instance as unknown as {
        writeSqlJson(id: string, value: unknown, ts?: number): void;
        alarm(): Promise<void>;
      };
      doObj.writeSqlJson(
        "payload",
        {
          reviewId: cappedReviewId,
          repo: "zeronsh/zeron",
          prNumber: 42,
          mode: "deep",
          model: "gpt-6.2-sol",
          reasoningEffort: "low",
          enableSpecialists: false,
          useBoatVm: false,
          boatMachine: "small",
          autoPostReviews: true,
          customInstructions: "",
          adminOrigin: "https://admin.zeron.sh",
          triggeredByUserId: "u1",
          triggeredByEmail: "alice@zeron.sh"
        },
        now
      );
      doObj.writeSqlJson(
        "checkpoint",
        {
          nextStage: "posting",
          stageAttempts: { posting: 1 },
          activeSandboxId: null,
          postAttempted: true,
          boatCheckedOut: false,
          boatUsedByAgent: false,
          preferBoatEgress: false,
          pr: {
            number: 42,
            title: "PR 42",
            body: "",
            state: "open",
            draft: false,
            authorLogin: "alice",
            headRef: "feat/oauth-hardening",
            headSha: "head222222222222222222222222222222222222",
            baseRef: "main",
            baseSha: "base111111111111111111111111111111111111",
            additions: 10,
            deletions: 2,
            changedFiles: 2
          },
          files: [],
          summary: "Clean review",
          prImpact: "low",
          verifiedFindings: [],
          droppedFindings: [],
          resolved: []
        },
        now
      );
      doObj.writeSqlJson(
        "current",
        {
          reviewId: cappedReviewId,
          repo: "zeronsh/zeron",
          prNumber: 42,
          headSha: "head222222222222222222222222222222222222",
          baseSha: "base111111111111111111111111111111111111",
          status: "running",
          stage: "posting",
          mode: "deep",
          focus: null,
          model: "gpt-6.2-sol",
          provider: "openai_api",
          riskTier: "low",
          specialists: [],
          coverage: null,
          diffPatchId: null,
          commitPatchIds: [],
          carriedFromReviewId: null,
          carriedFromHeadSha: null,
          useBoatVm: false,
          boatSandboxId: null,
          boatVmStatus: "unused",
          boatLogs: [],
          summary: null,
          prImpact: null,
          score: null,
          grade: null,
          penalty: null,
          findings: [],
          droppedFindings: [],
          resolved: [],
          steps: [],
          usage: { inputTokens: 0, cachedInputTokens: 0, outputTokens: 0, reasoningTokens: 0, totalTokens: 0, llmCalls: 0, estimatedCostUsd: 0 },
          errorMessage: null,
          postedToGithubAt: null,
          postedReviewId: null,
          postedBy: null,
          startedAt: now,
          completedAt: null,
          lastHeartbeatAt: now,
          canceled: false
        },
        now
      );
      await doObj.alarm();
    });
    const cappedState = (await (await cappedStub.fetch("https://do/status")).json()) as {
      status: string;
      postedReviewId: string | null;
      steps: { message: string }[];
    };
    expect(cappedState.status).toBe("completed");
    expect(cappedState.postedReviewId).toBeNull();
    expect(cappedState.steps.some((s) => s.message.includes("Skipped GitHub auto-post retry"))).toBe(true);
    const ghAfterCapped = (await (await fetch("https://api.github.com/__state")).json()) as {
      calls: { method: string; path: string }[];
    };
    expect(
      ghAfterCapped.calls.filter((c) => c.method === "POST" && c.path === "/repos/zeronsh/zeron/pulls/42/reviews")
    ).toHaveLength(0);

    // [f_12] Skip GitHub auto-post when PR revision moved between scoping and posting (while still
    // persisting the completed review for the reviewed revision in the dashboard!).
    await fetch("https://api.github.com/__reset", { method: "POST" });
    const movedReviewId = "rev_moved_skip_post";
    await env.ERRORS_DB.prepare(
      `INSERT INTO admin_pr_reviews (id, repo, pr_number, head_sha, base_sha, status, stage, mode, model, provider, use_boat_vm, triggered_by_user_id, triggered_by_email, started_at, created_at)
       VALUES (?, 'zeronsh/zeron', 42, 'stale_head_before_fix_000000000000000000', 'base111111111111111111111111111111111111', 'running', 'posting', 'deep', 'gpt-6.2-sol', 'openai_api', 0, 'u1', 'alice@zeron.sh', ?, ?)`
    )
      .bind(movedReviewId, now, now)
      .run();
    const movedStub = customEnv.PR_REVIEWERS!.get(customEnv.PR_REVIEWERS!.idFromName(`rev/${movedReviewId}`));
    await runInDurableObject(movedStub, async (instance) => {
      const doObj = instance as unknown as {
        writeSqlJson(id: string, value: unknown, ts?: number): void;
        alarm(): Promise<void>;
      };
      doObj.writeSqlJson(
        "payload",
        {
          reviewId: movedReviewId,
          repo: "zeronsh/zeron",
          prNumber: 42,
          mode: "deep",
          model: "gpt-6.2-sol",
          reasoningEffort: "low",
          enableSpecialists: false,
          useBoatVm: false,
          boatMachine: "small",
          autoPostReviews: true,
          customInstructions: "",
          adminOrigin: "https://admin.zeron.sh",
          triggeredByUserId: "u1",
          triggeredByEmail: "alice@zeron.sh"
        },
        now
      );
      doObj.writeSqlJson(
        "checkpoint",
        {
          nextStage: "posting",
          stageAttempts: { posting: 0 },
          activeSandboxId: null,
          boatCheckedOut: false,
          boatUsedByAgent: false,
          preferBoatEgress: false,
          pr: {
            number: 42,
            title: "PR 42",
            body: "",
            state: "open",
            draft: false,
            authorLogin: "alice",
            headRef: "feat/oauth-hardening",
            headSha: "stale_head_before_fix_000000000000000000",
            baseRef: "main",
            baseSha: "base111111111111111111111111111111111111",
            additions: 10,
            deletions: 2,
            changedFiles: 2
          },
          files: [],
          summary: "Old P0 already fixed",
          prImpact: "high",
          verifiedFindings: [
            {
              id: "f_1",
              path: "edge/src/auth.ts",
              line: 10,
              severity: "P0",
              category: "security",
              title: "Stale P0",
              impact: "Old bug",
              scenario: "Old scenario",
              fix: "Already fixed",
              evidence: "old",
              verified: true
            }
          ],
          droppedFindings: [],
          resolved: []
        },
        now
      );
      doObj.writeSqlJson(
        "current",
        {
          reviewId: movedReviewId,
          repo: "zeronsh/zeron",
          prNumber: 42,
          headSha: "stale_head_before_fix_000000000000000000",
          baseSha: "base111111111111111111111111111111111111",
          status: "running",
          stage: "posting",
          mode: "deep",
          focus: null,
          model: "gpt-6.2-sol",
          provider: "openai_api",
          riskTier: "high",
          specialists: [],
          coverage: null,
          diffPatchId: null,
          commitPatchIds: [],
          carriedFromReviewId: null,
          carriedFromHeadSha: null,
          useBoatVm: false,
          boatSandboxId: null,
          boatVmStatus: "unused",
          boatLogs: [],
          summary: null,
          prImpact: null,
          score: null,
          grade: null,
          penalty: null,
          findings: [],
          droppedFindings: [],
          resolved: [],
          steps: [],
          usage: { inputTokens: 0, cachedInputTokens: 0, outputTokens: 0, reasoningTokens: 0, totalTokens: 0, llmCalls: 0, estimatedCostUsd: 0 },
          errorMessage: null,
          postedToGithubAt: null,
          postedReviewId: null,
          postedBy: null,
          startedAt: now,
          completedAt: null,
          lastHeartbeatAt: now,
          canceled: false
        },
        now
      );
      await doObj.alarm();
    });
    const movedState = (await (await movedStub.fetch("https://do/status")).json()) as {
      status: string;
      postedReviewId: string | null;
      steps: { message: string }[];
    };
    expect(movedState.status).toBe("completed");
    expect(movedState.postedReviewId).toBeNull();
    expect(movedState.steps.some((s) => s.message.includes("PR revision moved while reviewing"))).toBe(true);
    const ghAfterMoved = (await (await fetch("https://api.github.com/__state")).json()) as {
      calls: { method: string; path: string }[];
    };
    expect(
      ghAfterMoved.calls.filter((c) => c.method === "POST" && c.path === "/repos/zeronsh/zeron/pulls/42/reviews")
    ).toHaveLength(0);

    // [f_2] Terminal D1 promotion MUST match BOTH head_sha AND base_sha:
    // PR #42 has head_H / base_Y with completed review B; later-finishing review A of head_H / base_X
    // MUST NOT overwrite admin_pull_requests.latest_review_id even with a later completedAt!
    await env.ERRORS_DB.prepare(
      `INSERT INTO admin_pull_requests
         (repo, pr_number, title, state, draft, author_login, head_ref, head_sha, base_ref, base_sha, additions, deletions, changed_files, html_url, latest_review_id, latest_score, latest_grade, open_p0_count, open_p1_count, open_p2_count, created_at, updated_at, synced_at)
       VALUES ('zeronsh/zeron', 42, 'PR 42', 'open', 0, 'alice', 'feat/x', 'head_same_H', 'main', 'base_new_Y', 10, 2, 2, 'https://github.com/zeronsh/zeron/pull/42', 'rev_base_Y', 3, 'C+', 0, 1, 0, ?, ?, ?)
       ON CONFLICT(repo, pr_number) DO UPDATE SET head_sha = 'head_same_H', base_sha = 'base_new_Y', latest_review_id = 'rev_base_Y', latest_score = 3, latest_grade = 'C+', open_p1_count = 1`
    )
      .bind(now, now, now)
      .run();
    await env.ERRORS_DB.batch([
      env.ERRORS_DB.prepare(
        `INSERT INTO admin_pr_reviews (id, repo, pr_number, head_sha, base_sha, status, stage, mode, model, provider, use_boat_vm, score, grade, triggered_by_user_id, triggered_by_email, started_at, completed_at, created_at)
         VALUES ('rev_base_Y', 'zeronsh/zeron', 42, 'head_same_H', 'base_new_Y', 'completed', 'completed', 'deep', 'gpt-6.2-sol', 'openai_api', 0, 3, 'C+', 'u1', 'alice@zeron.sh', ?, ?, ?)`
      ).bind(now, now + 1000, now),
      env.ERRORS_DB.prepare(
        `INSERT INTO admin_pr_reviews (id, repo, pr_number, head_sha, base_sha, status, stage, mode, model, provider, use_boat_vm, triggered_by_user_id, triggered_by_email, started_at, created_at)
         VALUES ('rev_base_X_late', 'zeronsh/zeron', 42, 'head_same_H', 'base_old_X', 'running', 'posting', 'deep', 'gpt-6.2-sol', 'openai_api', 0, 'u1', 'alice@zeron.sh', ?, ?)`
      ).bind(now - 5000, now - 5000)
    ]);
    const baseStub = customEnv.PR_REVIEWERS!.get(customEnv.PR_REVIEWERS!.idFromName("rev/rev_base_X_late"));
    await runInDurableObject(baseStub, async (instance, state) => {
      const doObj = instance as unknown as { writeSqlJson(id: string, value: unknown, ts?: number): void };
      doObj.writeSqlJson(
        "current",
        {
          reviewId: "rev_base_X_late",
          repo: "zeronsh/zeron",
          prNumber: 42,
          headSha: "head_same_H",
          baseSha: "base_old_X",
          status: "completed",
          stage: "completed",
          mode: "deep",
          focus: null,
          model: "gpt-6.2-sol",
          provider: "openai_api",
          riskTier: "low",
          specialists: [],
          coverage: null,
          diffPatchId: null,
          commitPatchIds: [],
          carriedFromReviewId: null,
          carriedFromHeadSha: null,
          useBoatVm: false,
          boatSandboxId: null,
          boatVmStatus: "unused",
          boatLogs: [],
          summary: "Old base A+",
          prImpact: "low",
          score: 5,
          grade: "A+",
          penalty: 0,
          findings: [],
          droppedFindings: [],
          resolved: [],
          steps: [],
          usage: { inputTokens: 80, cachedInputTokens: 0, outputTokens: 20, reasoningTokens: 0, totalTokens: 100, llmCalls: 1, estimatedCostUsd: 0.01 },
          errorMessage: null,
          postedToGithubAt: null,
          postedReviewId: null,
          postedBy: null,
          startedAt: now - 5000,
          completedAt: now + 9000,
          lastHeartbeatAt: now + 9000,
          canceled: false
        },
        now
      );
      doObj.writeSqlJson(
        "pending_d1_sync",
        {
          attempts: 0,
          prSummaryUpdate: {
            reviewId: "rev_base_X_late",
            headSha: "head_same_H",
            baseSha: "base_old_X",
            completedAt: now + 9000,
            score: 5,
            grade: "A+",
            p0: 0,
            p1: 0,
            p2: 0
          }
        },
        now
      );
      await state.storage.setAlarm(Date.now() + 60_000);
    });
    const alarmRan = await runDurableObjectAlarm(baseStub);
    expect(alarmRan).toBe(true);
    const prAfterOldBase = await env.ERRORS_DB.prepare(
      "SELECT latest_review_id, latest_grade, open_p1_count FROM admin_pull_requests WHERE repo = 'zeronsh/zeron' AND pr_number = 42"
    ).first<{ latest_review_id: string; latest_grade: string; open_p1_count: number }>();
    expect(prAfterOldBase?.latest_review_id).toBe("rev_base_Y");
    expect(prAfterOldBase?.latest_grade).toBe("C+");
    expect(prAfterOldBase?.open_p1_count).toBe(1);
    const oldBaseRevRow = await env.ERRORS_DB.prepare("SELECT status, grade FROM admin_pr_reviews WHERE id = 'rev_base_X_late'").first<{
      status: string;
      grade: string | null;
    }>();
    expect(oldBaseRevRow?.status).toBe("completed");
    expect(oldBaseRevRow?.grade).toBe("A+");

    // [f_11] Pending terminal D1 sync MUST keep retrying past the fast attempt cap (attempts >= 5),
    // stay armed with a slow capped-backoff alarm, AND self-heal when D1 recovers (both on alarm & GET /status)!
    const retryCapId = "rev_d1_past_cap_recovery";
    await env.ERRORS_DB.prepare(
      `INSERT INTO admin_pr_reviews (id, repo, pr_number, head_sha, base_sha, status, stage, mode, model, provider, use_boat_vm, triggered_by_user_id, triggered_by_email, started_at, created_at)
       VALUES (?, 'zeronsh/zeron', 42, 'head_same_H', 'base_new_Y', 'running', 'posting', 'deep', 'gpt-6.2-sol', 'openai_api', 0, 'u1', 'alice@zeron.sh', ?, ?)`
    )
      .bind(retryCapId, now, now)
      .run();
    const retryCapStub = customEnv.PR_REVIEWERS!.get(customEnv.PR_REVIEWERS!.idFromName(`rev/${retryCapId}`));
    await runInDurableObject(retryCapStub, async (instance, state) => {
      const doObj = instance as unknown as {
        writeSqlJson(id: string, value: unknown, ts?: number): void;
        env: { ERRORS_DB?: D1Database };
      };
      doObj.writeSqlJson(
        "current",
        {
          reviewId: retryCapId,
          repo: "zeronsh/zeron",
          prNumber: 42,
          headSha: "head_same_H",
          baseSha: "base_new_Y",
          status: "completed",
          stage: "completed",
          mode: "deep",
          focus: null,
          model: "gpt-6.2-sol",
          provider: "openai_api",
          riskTier: "low",
          specialists: [],
          coverage: null,
          diffPatchId: null,
          commitPatchIds: [],
          carriedFromReviewId: null,
          carriedFromHeadSha: null,
          useBoatVm: false,
          boatSandboxId: null,
          boatVmStatus: "unused",
          boatLogs: [],
          summary: "Recovered after D1 outage",
          prImpact: "low",
          score: 5,
          grade: "A+",
          penalty: 0,
          findings: [],
          droppedFindings: [],
          resolved: [],
          steps: [],
          usage: { inputTokens: 10, cachedInputTokens: 0, outputTokens: 10, reasoningTokens: 0, totalTokens: 20, llmCalls: 1, estimatedCostUsd: 0.001 },
          errorMessage: null,
          postedToGithubAt: null,
          postedReviewId: null,
          postedBy: null,
          startedAt: now,
          completedAt: now + 20_000,
          lastHeartbeatAt: now + 20_000,
          canceled: false
        },
        now
      );
      // Seed pending_d1_sync ALREADY past the fast retry cap (attempts = 6 >= 5)!
      doObj.writeSqlJson(
        "pending_d1_sync",
        {
          attempts: 6,
          prSummaryUpdate: {
            reviewId: retryCapId,
            headSha: "head_same_H",
            baseSha: "base_new_Y",
            completedAt: now + 20_000,
            score: 5,
            grade: "A+",
            p0: 0,
            p1: 0,
            p2: 0
          }
        },
        now
      );
      // Simulate D1 STILL failing on attempt 7: alarm MUST remain scheduled on slow capped backoff!
      const origDb = doObj.env.ERRORS_DB;
      doObj.env.ERRORS_DB = {
        prepare: () => ({ bind: () => ({}) }),
        batch: async () => {
          throw new Error("D1_STILL_OUTAGE");
        }
      } as unknown as D1Database;
      await (instance as unknown as { alarm(): Promise<void> }).alarm();
      const alarmWhileDown = await state.storage.getAlarm();
      expect(alarmWhileDown).not.toBeNull();
      expect(alarmWhileDown! - Date.now()).toBeGreaterThan(60_000);
      // Restore D1 — GET /status during active backoff respects nextAttemptAt (no premature write),
      // and running the scheduled slow-backoff alarm repairs D1 and clears the pending alarm!
      doObj.env.ERRORS_DB = origDb;
    });
    const statusDuringBackoff = await retryCapStub.fetch("https://do/status");
    expect(statusDuringBackoff.status).toBe(200);
    const rowDuringBackoff = await env.ERRORS_DB.prepare("SELECT status FROM admin_pr_reviews WHERE id = ?")
      .bind(retryCapId)
      .first<{ status: string }>();
    expect(rowDuringBackoff?.status).toBe("running");
    await runDurableObjectAlarm(retryCapStub);
    const repairedRow = await env.ERRORS_DB.prepare("SELECT status, grade FROM admin_pr_reviews WHERE id = ?")
      .bind(retryCapId)
      .first<{ status: string; grade: string | null }>();
    expect(repairedRow?.status).toBe("completed");
    expect(repairedRow?.grade).toBe("A+");
    await runInDurableObject(retryCapStub, async (_instance, state) => {
      expect(await state.storage.getAlarm()).toBeNull();
    });

    // [f_8] Rebase carry finalization MUST NOT overwrite a newer PR revision / newer completed review in D1
    // when a concurrent sync/review advances admin_pull_requests while the carry is awaiting GitHub auto-post!
    await fetch("https://api.github.com/__reset", { method: "POST" });
    await fetch("https://api.github.com/__set_pr74_mode", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ mode: "rebased_identical" })
    });
    // Seed prior completed v2 review for PR #74 at original head 385cc92c...
    const { computeCompareRebaseSignature } = await import("../../src/pr-review-rebase");
    const origSig = await computeCompareRebaseSignature(
      "ghs_bot_read",
      "zeronsh/zeron",
      "base740000000000000000000000000000000000",
      "385cc92c11111111111111111111111111111111"
    );
    await env.ERRORS_DB.batch([
      env.ERRORS_DB.prepare(
        `INSERT INTO admin_pull_requests
           (repo, pr_number, title, state, draft, author_login, head_ref, head_sha, base_ref, base_sha, additions, deletions, changed_files, html_url, created_at, updated_at, synced_at)
         VALUES ('zeronsh/zeron', 74, 'PR 74', 'open', 0, 'alice', 'wip/s1a', 'a029e9fd22222222222222222222222222222222', 'main', 'base74rebased000000000000000000000000000', 6, 2, 2, 'https://github.com/zeronsh/zeron/pull/74', ?, ?, ?)
         ON CONFLICT(repo, pr_number) DO UPDATE SET head_sha = 'a029e9fd22222222222222222222222222222222', base_sha = 'base74rebased000000000000000000000000000'`
      ).bind(now, now, now),
      env.ERRORS_DB.prepare(
        `INSERT INTO admin_pr_reviews
           (id, repo, pr_number, head_sha, base_sha, status, stage, mode, model, provider,
            risk_tier, specialists_json, coverage_json, diff_patch_id, commit_patch_ids_json,
            use_boat_vm, boat_vm_status, boat_logs_json, summary, pr_impact, score, grade, penalty,
            findings_json, dropped_findings_json, resolved_json, steps_json,
            triggered_by_user_id, triggered_by_email, created_at, started_at, completed_at)
         VALUES ('rev_pr74_orig', 'zeronsh/zeron', 74, '385cc92c11111111111111111111111111111111', 'base740000000000000000000000000000000000',
                 'completed', 'completed', 'deep', 'gpt-6.2-sol', 'openai_api',
                 'low', '[]', '{"requestedMode":"deep","effectiveMode":"deep","autoEscalated":false,"escalationReasons":[],"triggeredSpecialists":[],"specialistsRun":[],"skippedSpecialists":[],"verifierRan":true}',
                 ?, ?, 0, 'unused', '[]', 'Orig summary', 'low', 5, 'A+', 0,
                 '[]', '[]', '[]', '[]', 'u1', 'alice@zeron.sh', ?, ?, ?)`
      ).bind(origSig.diffPatchId, JSON.stringify(origSig.commitPatchIds), now - 5000, now - 5000, now - 4000)
    ]);

    // Wrap ERRORS_DB.batch to simulate a concurrent push + sync + newer completed review arriving on PR #74
    // right before the carry finalization batch commits!
    const { tryCarryReviewAcrossRebaseService } = await import("../../src/admin-prs");
    let carryRaceInjected = false;
    const racingCarryEnv = {
      ...customEnv,
      ERRORS_DB: {
        prepare: customEnv.ERRORS_DB!.prepare.bind(customEnv.ERRORS_DB!),
        batch: async (stmts: D1PreparedStatement[]) => {
          if (!carryRaceInjected) {
            carryRaceInjected = true;
            await customEnv.ERRORS_DB!.batch([
              customEnv.ERRORS_DB!.prepare(
                `INSERT INTO admin_pr_reviews
                   (id, repo, pr_number, head_sha, base_sha, status, stage, mode, model, provider, use_boat_vm, score, grade, triggered_by_user_id, triggered_by_email, started_at, completed_at, created_at)
                 VALUES ('rev_pr74_newer_C', 'zeronsh/zeron', 74, 'head_newer_C_999999999999999999999999999', 'base74rebased000000000000000000000000000', 'completed', 'completed', 'deep', 'gpt-6.2-sol', 'openai_api', 0, 2, 'D', 'u1', 'alice@zeron.sh', ?, ?, ?)`
              ).bind(now + 1000, now + 2000, now + 1000),
              customEnv.ERRORS_DB!.prepare(
                `UPDATE admin_pull_requests
                 SET head_sha = 'head_newer_C_999999999999999999999999999',
                     latest_review_id = 'rev_pr74_newer_C',
                     latest_score = 2,
                     latest_grade = 'D',
                     open_p1_count = 2
                 WHERE repo = 'zeronsh/zeron' AND pr_number = 74`
              )
            ]);
          }
          return customEnv.ERRORS_DB!.batch(stmts);
        }
      } as unknown as D1Database
    };

    const carryRes = await tryCarryReviewAcrossRebaseService(
      racingCarryEnv,
      actorA,
      "https://admin.zeron.sh",
      { repo: "zeronsh/zeron", prNumber: 74, autoPostReviews: false },
      now
    );
    expect(carryRes.carried).toBe(true);
    expect(carryRaceInjected).toBe(true);
    // PR #74 MUST retain head_newer_C and rev_pr74_newer_C (D), NOT be regressed to a029e9fd / A+!
    const pr74After = await env.ERRORS_DB.prepare(
      "SELECT head_sha, latest_review_id, latest_grade, open_p1_count FROM admin_pull_requests WHERE repo = 'zeronsh/zeron' AND pr_number = 74"
    ).first<{ head_sha: string; latest_review_id: string; latest_grade: string; open_p1_count: number }>();
    expect(pr74After?.head_sha).toBe("head_newer_C_999999999999999999999999999");
    expect(pr74After?.latest_review_id).toBe("rev_pr74_newer_C");
    expect(pr74After?.latest_grade).toBe("D");
    expect(pr74After?.open_p1_count).toBe(2);
  });

  it("hardening v4: clears stale summary on sync revision change, prevents carry snapshot regression & duplicate carries, binds saved review submissions to repo/PR, fails closed on Vault outage/lost ownership, rechecks revision before 422 fallback, and resumes Boat cleanup past retry cap", async () => {
    const customEnv = makeEnv();
    const now = Date.now();
    const actor = { via: "token" as const, userId: "usr_admin_1", email: "alice@zeron.sh", name: "Alice" };

    // [f_4] Syncing a PR whose head_sha or base_sha changes MUST atomically clear latest_review_id,
    // latest_score, latest_grade, and open_p*_count while preserving historical reviews & lifetime totals!
    await env.ERRORS_DB.prepare(
      `INSERT INTO admin_pull_requests
         (repo, pr_number, title, state, draft, author_login, head_ref, head_sha, base_ref, base_sha, additions, deletions, changed_files, html_url, latest_review_id, latest_score, latest_grade, open_p0_count, open_p1_count, open_p2_count, total_review_tokens, total_review_cost_usd, review_count, created_at, updated_at, synced_at)
       VALUES ('zeronsh/zeron', 42, 'PR 42', 'open', 0, 'alice', 'feat/x', 'old_reviewed_head_0000000000000000000000', 'main', 'base111111111111111111111111111111111111', 10, 2, 2, 'https://github.com/zeronsh/zeron/pull/42', 'rev_old_A', 5, 'A+', 0, 1, 2, 12345, 0.42, 3, ?, ?, ?)
       ON CONFLICT(repo, pr_number) DO UPDATE SET
         head_sha = 'old_reviewed_head_0000000000000000000000',
         base_sha = 'base111111111111111111111111111111111111',
         latest_review_id = 'rev_old_A',
         latest_score = 5,
         latest_grade = 'A+',
         open_p0_count = 0,
         open_p1_count = 1,
         open_p2_count = 2,
         total_review_tokens = 12345,
         total_review_cost_usd = 0.42,
         review_count = 3`
    )
      .bind(now, now, now)
      .run();

    await fetch("https://api.github.com/__reset", { method: "POST" });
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
    const pr42AfterSync = await env.ERRORS_DB.prepare(
      `SELECT head_sha, latest_review_id, latest_score, latest_grade, open_p0_count, open_p1_count, open_p2_count, total_review_tokens, review_count
       FROM admin_pull_requests WHERE repo = 'zeronsh/zeron' AND pr_number = 42`
    ).first<{
      head_sha: string;
      latest_review_id: string | null;
      latest_score: number | null;
      latest_grade: string | null;
      open_p0_count: number;
      open_p1_count: number;
      open_p2_count: number;
      total_review_tokens: number;
      review_count: number;
    }>();
    expect(pr42AfterSync?.head_sha).toBe("head222222222222222222222222222222222222");
    expect(pr42AfterSync?.latest_review_id).toBeNull();
    expect(pr42AfterSync?.latest_score).toBeNull();
    expect(pr42AfterSync?.latest_grade).toBeNull();
    expect(pr42AfterSync?.open_p0_count).toBe(0);
    expect(pr42AfterSync?.open_p1_count).toBe(0);
    expect(pr42AfterSync?.open_p2_count).toBe(0);
    expect(pr42AfterSync?.total_review_tokens).toBe(12345);
    expect(pr42AfterSync?.review_count).toBe(3);

    // [f_9] Manual submitPrReviewService MUST reject a saved reviewId that belongs to a different repo or PR
    // BEFORE sending any GitHub POST and WITHOUT mutating the source review's posted_review_id!
    await fetch("https://api.github.com/__reset", { method: "POST" });
    await env.ERRORS_DB.prepare(
      `INSERT OR REPLACE INTO admin_pr_reviews
         (id, repo, pr_number, head_sha, base_sha, status, stage, mode, model, provider, use_boat_vm,
          summary, score, grade, findings_json, dropped_findings_json, resolved_json, steps_json,
          triggered_by_user_id, triggered_by_email, created_at, started_at, completed_at)
       VALUES ('rev_belongs_to_42', 'zeronsh/zeron', 42, 'head222222222222222222222222222222222222', 'base111111111111111111111111111111111111',
               'completed', 'completed', 'deep', 'gpt-6.2-sol', 'openai_api', 0,
               'Confidential PR 42 findings', 3, 'C+', '[]', '[]', '[]', '[]', 'u1', 'alice@zeron.sh', ?, ?, ?)`
    )
      .bind(now, now, now)
      .run();

    const { submitPrReviewService, tryCarryReviewAcrossRebaseService } = await import("../../src/admin-prs");
    const wrongPrRes = await submitPrReviewService(
      customEnv,
      actor,
      "https://admin.zeron.sh",
      {
        repo: "zeronsh/zeron",
        prNumber: 76,
        event: "COMMENT",
        reviewId: "rev_belongs_to_42",
        postAs: "bot"
      },
      now
    );
    expect(wrongPrRes.ok).toBe(false);
    if (!wrongPrRes.ok) {
      expect(wrongPrRes.status).toBe(404);
    }
    const ghAfterCrossPr = (await (await fetch("https://api.github.com/__state")).json()) as {
      calls: { method: string; path: string }[];
    };
    expect(ghAfterCrossPr.calls.filter((c) => c.method === "POST")).toHaveLength(0);
    const sourceRevAfter = await env.ERRORS_DB.prepare(
      "SELECT posted_review_id FROM admin_pr_reviews WHERE id = 'rev_belongs_to_42'"
    ).first<{ posted_review_id: string | null }>();
    expect(sourceRevAfter?.posted_review_id).toBeNull();

    // [f_10] External repo token lookup MUST fail closed when Vault RPC throws (outage) AND
    // when the verifying admin lost ownership/write access (downgraded to read-only collaborator)!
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
    await callAdmin(
      "https://admin.zeron.sh/api/settings",
      {
        method: "PATCH",
        headers: authHeaders({ "content-type": "application/json" }),
        body: JSON.stringify({ syncedRepos: ["zeronsh/zeron", "alice-gh/no-bot-app"] })
      },
      customEnv
    );

    const { getBotTokenForRepo } = await import("../../src/admin-github");
    const throwingVaultEnv = {
      ...customEnv,
      VAULT: {
        ...customEnv.VAULT!,
        adminGithubBotToken: async () => {
          throw new Error("VAULT_RPC_DOWN");
        }
      } as unknown as Env["VAULT"]
    };
    const vaultDownRead = await getBotTokenForRepo(throwingVaultEnv, {
      repo: "alice-gh/no-bot-app",
      permissions: "read"
    });
    expect(vaultDownRead.ok).toBe(false);

    // Even when Vault returns 404 (bot not installed), downgraded read-only collaborator MUST fail closed!
    await fetch("https://api.github.com/__set_no_bot_readonly", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ readOnly: true })
    });
    const downgradedRead = await getBotTokenForRepo(customEnv, {
      repo: "alice-gh/no-bot-app",
      permissions: "read"
    });
    expect(downgradedRead.ok).toBe(false);
    await fetch("https://api.github.com/__set_no_bot_readonly", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ readOnly: false })
    });

    // [f_3] & [f_8] Carry verification MUST NOT regress a newer PR snapshot in admin_pull_requests,
    // and overlapping carry calls for the same revision MUST claim the deterministic key so ONLY ONE
    // GitHub review is posted and ONLY ONE carried review row is created!
    await fetch("https://api.github.com/__reset", { method: "POST" });
    await fetch("https://api.github.com/__set_pr74_mode", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ mode: "rebased_identical" })
    });
    const { computeCompareRebaseSignature } = await import("../../src/pr-review-rebase");
    const origSig74 = await computeCompareRebaseSignature(
      "ghs_bot_read",
      "zeronsh/zeron",
      "base740000000000000000000000000000000000",
      "385cc92c11111111111111111111111111111111"
    );
    await env.ERRORS_DB.batch([
      env.ERRORS_DB.prepare("DELETE FROM admin_pr_reviews WHERE repo = 'zeronsh/zeron' AND pr_number = 74"),
      env.ERRORS_DB.prepare(
        `INSERT INTO admin_pull_requests
           (repo, pr_number, title, state, draft, author_login, head_ref, head_sha, base_ref, base_sha, additions, deletions, changed_files, html_url, latest_review_id, latest_score, latest_grade, created_at, updated_at, synced_at)
         VALUES ('zeronsh/zeron', 74, 'PR 74', 'open', 0, 'alice', 'wip/s1a', 'newer_synced_head_CCCCCCCCCCCCCCCCCCCCCC', 'main', 'base74rebased000000000000000000000000000', 6, 2, 2, 'https://github.com/zeronsh/zeron/pull/74', 'rev_newer_C_snap', 2, 'D', ?, ?, ?)
         ON CONFLICT(repo, pr_number) DO UPDATE SET
           head_sha = 'newer_synced_head_CCCCCCCCCCCCCCCCCCCCCC',
           base_sha = 'base74rebased000000000000000000000000000',
           latest_review_id = 'rev_newer_C_snap',
           latest_score = 2,
           latest_grade = 'D'`
      ).bind(now, now, now),
      env.ERRORS_DB.prepare(
        `INSERT INTO admin_pr_reviews
           (id, repo, pr_number, head_sha, base_sha, status, stage, mode, model, provider,
            risk_tier, specialists_json, coverage_json, diff_patch_id, commit_patch_ids_json,
            use_boat_vm, boat_vm_status, boat_logs_json, summary, pr_impact, score, grade, penalty,
            findings_json, dropped_findings_json, resolved_json, steps_json,
            triggered_by_user_id, triggered_by_email, created_at, started_at, completed_at)
         VALUES ('rev_pr74_src_v4', 'zeronsh/zeron', 74, '385cc92c11111111111111111111111111111111', 'base740000000000000000000000000000000000',
                 'completed', 'completed', 'deep', 'gpt-6.2-sol', 'openai_api',
                 'low', '[]', '{"requestedMode":"deep","effectiveMode":"deep","autoEscalated":false,"escalationReasons":[],"triggeredSpecialists":[],"specialistsRun":[],"skippedSpecialists":[],"verifierRan":true}',
                 ?, ?, 0, 'unused', '[]', 'Clean v4 carry source', 'low', 5, 'A+', 0,
                 '[]', '[]', '[]', '[]', 'u1', 'alice@zeron.sh', ?, ?, ?)`
      ).bind(origSig74.diffPatchId, JSON.stringify(origSig74.commitPatchIds), now - 5000, now - 5000, now - 4000)
    ]);

    // [f_3] A carry called with a mismatched expected headSha rejects AND leaves the newer D1 snapshot intact!
    const rejectedCarry = await tryCarryReviewAcrossRebaseService(
      customEnv,
      actor,
      "https://admin.zeron.sh",
      { repo: "zeronsh/zeron", prNumber: 74, headSha: "expected_different_head_0000000000000000", autoPostReviews: false },
      now
    );
    expect(rejectedCarry.carried).toBe(false);
    const pr74AfterReject = await env.ERRORS_DB.prepare(
      "SELECT head_sha, latest_review_id FROM admin_pull_requests WHERE repo = 'zeronsh/zeron' AND pr_number = 74"
    ).first<{ head_sha: string; latest_review_id: string | null }>();
    expect(pr74AfterReject?.head_sha).toBe("newer_synced_head_CCCCCCCCCCCCCCCCCCCCCC");
    expect(pr74AfterReject?.latest_review_id).toBe("rev_newer_C_snap");

    // [f_8] Fire two overlapping carries with autoPostReviews: true -> ONLY ONE GitHub review posted & ONE carried row!
    await env.ERRORS_DB.prepare(
      `UPDATE admin_pull_requests
       SET head_sha = 'a029e9fd22222222222222222222222222222222',
           base_sha = 'base74rebased000000000000000000000000000',
           latest_review_id = NULL, latest_score = NULL, latest_grade = NULL
       WHERE repo = 'zeronsh/zeron' AND pr_number = 74`
    ).run();
    const [carry1, carry2] = await Promise.all([
      tryCarryReviewAcrossRebaseService(
        customEnv,
        actor,
        "https://admin.zeron.sh",
        { repo: "zeronsh/zeron", prNumber: 74, autoPostReviews: true },
        now
      ),
      tryCarryReviewAcrossRebaseService(
        customEnv,
        actor,
        "https://admin.zeron.sh",
        { repo: "zeronsh/zeron", prNumber: 74, autoPostReviews: true },
        now
      )
    ]);
    expect(carry1.carried || carry2.carried).toBe(true);
    const carriedRows = await env.ERRORS_DB.prepare(
      "SELECT id, status, posted_review_id FROM admin_pr_reviews WHERE repo = 'zeronsh/zeron' AND pr_number = 74 AND carried_from_review_id = 'rev_pr74_src_v4'"
    ).all<{ id: string; status: string; posted_review_id: string | null }>();
    expect(carriedRows.results).toHaveLength(1);
    expect(carriedRows.results[0]?.status).toBe("completed");
    expect(carriedRows.results[0]?.posted_review_id).toBeTruthy();
    const ghAfterOverlapCarry = (await (await fetch("https://api.github.com/__state")).json()) as {
      calls: { method: string; path: string }[];
    };
    expect(
      ghAfterOverlapCarry.calls.filter((c) => c.method === "POST" && c.path === "/repos/zeronsh/zeron/pulls/74/reviews")
    ).toHaveLength(1);

    // [f_5] Recheck PR revision (head AND base) BEFORE dispatching a 422 fallback review POST!
    await fetch("https://api.github.com/__reset", { method: "POST" });
    await fetch("https://api.github.com/__shift_pr42_base_on_422", { method: "POST" });
    const fbRevId = "rev_fallback_base_shift";
    await env.ERRORS_DB.prepare(
      `INSERT INTO admin_pr_reviews (id, repo, pr_number, head_sha, base_sha, status, stage, mode, model, provider, use_boat_vm, triggered_by_user_id, triggered_by_email, started_at, created_at)
       VALUES (?, 'zeronsh/zeron', 42, 'head222222222222222222222222222222222222', 'base111111111111111111111111111111111111', 'running', 'posting', 'deep', 'gpt-6.2-sol', 'openai_api', 0, 'u1', 'alice@zeron.sh', ?, ?)`
    )
      .bind(fbRevId, now, now)
      .run();
    const fbStub = customEnv.PR_REVIEWERS!.get(customEnv.PR_REVIEWERS!.idFromName(`rev/${fbRevId}`));
    await runInDurableObject(fbStub, async (instance) => {
      const doObj = instance as unknown as {
        writeSqlJson(id: string, value: unknown, ts?: number): void;
        alarm(): Promise<void>;
      };
      doObj.writeSqlJson(
        "payload",
        {
          reviewId: fbRevId,
          repo: "zeronsh/zeron",
          prNumber: 42,
          mode: "deep",
          model: "gpt-6.2-sol",
          reasoningEffort: "low",
          enableSpecialists: false,
          useBoatVm: false,
          boatMachine: "small",
          autoPostReviews: true,
          customInstructions: "",
          adminOrigin: "https://admin.zeron.sh",
          triggeredByUserId: "u1",
          triggeredByEmail: "alice@zeron.sh"
        },
        now
      );
      doObj.writeSqlJson(
        "checkpoint",
        {
          nextStage: "posting",
          stageAttempts: { posting: 0 },
          activeSandboxId: null,
          boatCheckedOut: false,
          boatUsedByAgent: false,
          preferBoatEgress: false,
          pr: {
            number: 42,
            title: "PR 42",
            body: "",
            state: "open",
            draft: false,
            authorLogin: "alice",
            headRef: "feat/oauth-hardening",
            headSha: "head222222222222222222222222222222222222",
            baseRef: "main",
            baseSha: "base111111111111111111111111111111111111",
            additions: 10,
            deletions: 2,
            changedFiles: 2
          },
          files: [],
          summary: "force-422-fallback base shift check",
          prImpact: "high",
          verifiedFindings: [
            {
              id: "f_1",
              path: "edge/src/auth.ts",
              line: 999,
              severity: "P1",
              category: "security",
              title: "Off-diff finding triggering 422",
              impact: "Impact",
              scenario: "Scenario",
              fix: "Fix",
              evidence: "evidence",
              verified: true
            }
          ],
          droppedFindings: [],
          resolved: []
        },
        now
      );
      doObj.writeSqlJson(
        "current",
        {
          reviewId: fbRevId,
          repo: "zeronsh/zeron",
          prNumber: 42,
          headSha: "head222222222222222222222222222222222222",
          baseSha: "base111111111111111111111111111111111111",
          status: "running",
          stage: "posting",
          mode: "deep",
          focus: null,
          model: "gpt-6.2-sol",
          provider: "openai_api",
          riskTier: "high",
          specialists: [],
          coverage: null,
          diffPatchId: null,
          commitPatchIds: [],
          carriedFromReviewId: null,
          carriedFromHeadSha: null,
          useBoatVm: false,
          boatSandboxId: null,
          boatVmStatus: "unused",
          boatLogs: [],
          summary: null,
          prImpact: null,
          score: null,
          grade: null,
          penalty: null,
          findings: [],
          droppedFindings: [],
          resolved: [],
          steps: [],
          usage: { inputTokens: 0, cachedInputTokens: 0, outputTokens: 0, reasoningTokens: 0, totalTokens: 0, llmCalls: 0, estimatedCostUsd: 0 },
          errorMessage: null,
          postedToGithubAt: null,
          postedReviewId: null,
          postedBy: null,
          startedAt: now,
          completedAt: null,
          lastHeartbeatAt: now,
          canceled: false
        },
        now
      );
      await doObj.alarm();
    });
    const fbState = (await (await fbStub.fetch("https://do/status")).json()) as {
      status: string;
      postedReviewId: string | null;
      steps: { message: string }[];
    };
    expect(fbState.status).toBe("completed");
    expect(fbState.postedReviewId).toBeNull();
    expect(fbState.steps.some((s) => s.message.includes("PR revision moved while reviewing"))).toBe(true);
    const ghAfterFbShift = (await (await fetch("https://api.github.com/__state")).json()) as {
      calls: { method: string; path: string }[];
    };
    // Only the initial POST (which got 422) ran; Fallback 1 was ABORTED after base SHA moved!
    expect(
      ghAfterFbShift.calls.filter((c) => c.method === "POST" && c.path === "/repos/zeronsh/zeron/pulls/42/reviews")
    ).toHaveLength(1);

    // [f_11] Boat sandbox cleanup MUST remain eligible on slow capped-backoff alarm past fast retry cap
    // (attempts >= 5) and complete deletion once Boat recovers (both via alarm and via GET /status)!
    const { BoatProvider } = await import("../../src/cloud/providers/boat");
    const boat = new BoatProvider({ apiKey: customEnv.BOAT_API_KEY!, base: customEnv.BOAT_API_BASE });
    const createdVm = await boat.create({
      machine: "small",
      ttlSeconds: 900,
      idempotencyKey: "boat-cleanup-past-cap-v4"
    });
    const cleanupCapId = "rev_boat_cleanup_past_cap";
    await env.ERRORS_DB.prepare(
      `INSERT INTO admin_pr_reviews (id, repo, pr_number, head_sha, base_sha, status, stage, mode, model, provider, use_boat_vm, boat_sandbox_id, boat_vm_status, triggered_by_user_id, triggered_by_email, started_at, completed_at, created_at)
       VALUES (?, 'zeronsh/zeron', 42, 'head222222222222222222222222222222222222', 'base111111111111111111111111111111111111', 'completed', 'completed', 'deep', 'gpt-6.2-sol', 'openai_api', 1, ?, 'running', 'u1', 'alice@zeron.sh', ?, ?, ?)`
    )
      .bind(cleanupCapId, createdVm.sandboxId, now, now, now)
      .run();
    const cleanupCapStub = customEnv.PR_REVIEWERS!.get(customEnv.PR_REVIEWERS!.idFromName(`rev/${cleanupCapId}`));
    // Inject a Boat delete failure so attempt 7 fails while already past MAX_TERMINAL_RETRY_ATTEMPTS = 5
    await fetch("https://boat.test/__fail", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ sandboxId: createdVm.sandboxId, op: "delete", status: 503, code: "transient", times: 1 })
    });
    await runInDurableObject(cleanupCapStub, async (instance, state) => {
      const doObj = instance as unknown as {
        writeSqlJson(id: string, value: unknown, ts?: number): void;
        alarm(): Promise<void>;
      };
      doObj.writeSqlJson(
        "current",
        {
          reviewId: cleanupCapId,
          repo: "zeronsh/zeron",
          prNumber: 42,
          headSha: "head222222222222222222222222222222222222",
          baseSha: "base111111111111111111111111111111111111",
          status: "completed",
          stage: "completed",
          mode: "deep",
          focus: null,
          model: "gpt-6.2-sol",
          provider: "openai_api",
          riskTier: "low",
          specialists: [],
          coverage: null,
          diffPatchId: null,
          commitPatchIds: [],
          carriedFromReviewId: null,
          carriedFromHeadSha: null,
          useBoatVm: true,
          boatSandboxId: createdVm.sandboxId,
          boatVmStatus: "running",
          boatLogs: [],
          summary: "Done",
          prImpact: "low",
          score: 5,
          grade: "A+",
          penalty: 0,
          findings: [],
          droppedFindings: [],
          resolved: [],
          steps: [],
          usage: { inputTokens: 0, cachedInputTokens: 0, outputTokens: 0, reasoningTokens: 0, totalTokens: 0, llmCalls: 0, estimatedCostUsd: 0 },
          errorMessage: null,
          postedToGithubAt: null,
          postedReviewId: null,
          postedBy: null,
          startedAt: now,
          completedAt: now,
          lastHeartbeatAt: now,
          canceled: false
        },
        now
      );
      doObj.writeSqlJson(
        "pending_cleanup",
        {
          entries: [{ sandboxId: createdVm.sandboxId, role: "pr_exec", createdAt: now }],
          attempts: 6
        },
        now
      );
      await doObj.alarm();
      // Even after attempt 7 failed past fast retry cap, alarm MUST remain scheduled on slow backoff!
      const slowAlarm = await state.storage.getAlarm();
      expect(slowAlarm).not.toBeNull();
      expect(slowAlarm! - Date.now()).toBeGreaterThan(60_000);
    });
    // Boat has now recovered — polling GET /status during the active backoff MUST respect the backoff
    // (no premature Boat DELETE), and running the scheduled slow-backoff alarm completes deletion & clears alarm!
    const statusDuringBackoff = (await (await cleanupCapStub.fetch("https://do/status")).json()) as {
      boatVmStatus: string;
    };
    expect(statusDuringBackoff.boatVmStatus).toBe("cleanup_pending");
    await runDurableObjectAlarm(cleanupCapStub);
    const statusAfterBoatRecovery = (await (await cleanupCapStub.fetch("https://do/status")).json()) as {
      boatVmStatus: string;
    };
    expect(statusAfterBoatRecovery.boatVmStatus).toBe("cleaned");
    await runInDurableObject(cleanupCapStub, async (_instance, state) => {
      expect(await state.storage.getAlarm()).toBeNull();
    });
    const boatAfterCleanup = (await (await fetch("https://boat.test/__state")).json()) as {
      calls: { method: string; path: string }[];
    };
    expect(
      boatAfterCleanup.calls.filter((c) => c.method === "DELETE" && c.path.includes(createdVm.sandboxId)).length
    ).toBeGreaterThanOrEqual(2);
  });

  it("hardening v5: fences stale PR snapshot upserts, enforces carry owner tokens, honors configured review depth on carry, versions terminal D1 flushes, binds detail files to revision, rejects stale base approvals, retains cleanup without Boat key, and prunes deleted GitHub comments", async () => {
    const customEnv = makeEnv();
    const now = Date.now();
    const actor = { via: "token" as const, userId: "usr_admin_1", email: "alice@zeron.sh", name: "Alice" };
    const {
      upsertSyncedPr,
      getPullRequestDetailService,
      triggerPrReviewService,
      tryCarryReviewAcrossRebaseService,
      submitPrReviewService
    } = await import("../../src/admin-prs");
    const { sha256Base64Url } = await import("../../src/admin-crypto");

    // [f_2] Stale upsertSyncedPr with an older expectedSyncedAt MUST be rejected by monotonic synced_at CAS
    // and MUST NOT regress head_sha or clear a newer completed review summary!
    await env.ERRORS_DB.prepare(
      `INSERT INTO admin_pull_requests
         (repo, pr_number, title, state, draft, author_login, head_ref, head_sha, base_ref, base_sha, additions, deletions, changed_files, html_url, latest_review_id, latest_score, latest_grade, created_at, updated_at, synced_at)
       VALUES ('zeronsh/zeron', 42, 'PR 42 New', 'open', 0, 'alice', 'feat/x', 'head_newer_B_222222222222222222222222222', 'main', 'base111111111111111111111111111111111111', 10, 2, 2, 'https://github.com/zeronsh/zeron/pull/42', 'rev_newer_B_keep', 5, 'A+', ?, ?, 2000)
       ON CONFLICT(repo, pr_number) DO UPDATE SET
         head_sha = 'head_newer_B_222222222222222222222222222',
         base_sha = 'base111111111111111111111111111111111111',
         latest_review_id = 'rev_newer_B_keep',
         latest_score = 5,
         latest_grade = 'A+',
         synced_at = 2000`
    )
      .bind(now, now)
      .run();

    const staleWrite = await upsertSyncedPr(
      env.ERRORS_DB,
      "zeronsh/zeron",
      {
        id: 42,
        number: 42,
        title: "PR 42 Stale",
        body: "",
        state: "open",
        draft: false,
        authorLogin: "alice",
        authorAvatar: null,
        headRef: "feat/x",
        headSha: "head_older_A_111111111111111111111111111",
        baseRef: "main",
        baseSha: "base111111111111111111111111111111111111",
        additions: 10,
        deletions: 2,
        changedFiles: 2,
        labels: [],
        htmlUrl: "https://github.com/zeronsh/zeron/pull/42",
        createdAt: now,
        updatedAt: now
      },
      now,
      { expectedSyncedAt: 1000 }
    );
    expect(staleWrite.applied).toBe(false);
    const pr42AfterStale = await env.ERRORS_DB.prepare(
      "SELECT head_sha, latest_review_id, latest_grade, synced_at FROM admin_pull_requests WHERE repo = 'zeronsh/zeron' AND pr_number = 42"
    ).first<{ head_sha: string; latest_review_id: string | null; latest_grade: string | null; synced_at: number }>();
    expect(pr42AfterStale?.head_sha).toBe("head_newer_B_222222222222222222222222222");
    expect(pr42AfterStale?.latest_review_id).toBe("rev_newer_B_keep");
    expect(pr42AfterStale?.latest_grade).toBe("A+");

    // [f_8] Saved-review APPROVE submission MUST reject with HTTP 409 when live baseSha changed (even if headSha matches)!
    await fetch("https://api.github.com/__reset", { method: "POST" });
    await env.ERRORS_DB.prepare(
      `INSERT OR REPLACE INTO admin_pr_reviews
         (id, repo, pr_number, head_sha, base_sha, status, stage, mode, model, provider, use_boat_vm,
          summary, score, grade, findings_json, dropped_findings_json, resolved_json, steps_json,
          triggered_by_user_id, triggered_by_email, created_at, started_at, completed_at)
       VALUES ('rev_stale_base_approval', 'zeronsh/zeron', 42,
               'head222222222222222222222222222222222222', 'base_old_different_000000000000000000000',
               'completed', 'completed', 'deep', 'gpt-6.2-sol', 'openai_api', 0,
               'Approved on old base', 5, 'A+', '[]', '[]', '[]', '[]', 'u1', 'alice@zeron.sh', ?, ?, ?)`
    )
      .bind(now, now, now)
      .run();
    const staleBaseApprove = await submitPrReviewService(
      customEnv,
      actor,
      "https://admin.zeron.sh",
      {
        repo: "zeronsh/zeron",
        prNumber: 42,
        event: "APPROVE",
        reviewId: "rev_stale_base_approval",
        postAs: "bot"
      },
      now
    );
    expect(staleBaseApprove.ok).toBe(false);
    if (!staleBaseApprove.ok) {
      expect(staleBaseApprove.status).toBe(409);
    }
    const ghAfterStaleApprove = (await (await fetch("https://api.github.com/__state")).json()) as {
      calls: { method: string; path: string }[];
    };
    expect(ghAfterStaleApprove.calls.filter((c) => c.method === "POST")).toHaveLength(0);

    // [f_6] getPullRequestDetailService with includeFiles: true MUST NOT pair mismatched PR metadata and diff files!
    await fetch("https://api.github.com/__reset", { method: "POST" });
    await fetch("https://api.github.com/__shift_pr42_once", { method: "POST" });
    const shiftedDetail = await getPullRequestDetailService(
      customEnv,
      "zeronsh/zeron",
      42,
      { refreshFromGitHub: true, includeFiles: true },
      now
    );
    expect(shiftedDetail).not.toBeNull();
    // On attempt 1 head shifted during files fetch; attempt 2 cleanly verified consistent head2222... + matching files!
    expect(shiftedDetail!.pr.headSha).toBe("head222222222222222222222222222222222222");
    expect(shiftedDetail!.files.length).toBe(2);

    // [f_11] Explicit PR detail refresh MUST prune comments deleted on GitHub from admin_pr_comments!
    await fetch("https://api.github.com/__reset", { method: "POST" });
    await env.ERRORS_DB.prepare(
      `INSERT OR REPLACE INTO admin_pr_comments
         (id, repo, pr_number, github_comment_id, kind, author_login, author_avatar, body, path, line, review_state, html_url, posted_via_admin, created_at, updated_at)
       VALUES ('gh_issue_99999', 'zeronsh/zeron', 42, 99999, 'issue', 'alice', NULL, 'Deleted sensitive comment', NULL, NULL, NULL, 'https://github.com/zeronsh/zeron/pull/42#issuecomment-99999', 0, ?, ?)`
    )
      .bind(now, now)
      .run();
    const afterCommentRefresh = await getPullRequestDetailService(
      customEnv,
      "zeronsh/zeron",
      42,
      { refreshFromGitHub: true, includeFiles: false },
      now + 100
    );
    expect(afterCommentRefresh?.comments.some((c) => c.id === "gh_issue_99999")).toBe(false);
    const cachedDeletedRow = await env.ERRORS_DB.prepare(
      "SELECT id FROM admin_pr_comments WHERE id = 'gh_issue_99999'"
    ).first<{ id: string }>();
    expect(cachedDeletedRow).toBeNull();

    // [f_4] Settings-derived depth upgrade (`reviewDepth: "deep"`) MUST reject carrying a shallower `"full"` review
    // when triggerPrReviewService is called with omitted `mode`!
    await fetch("https://api.github.com/__reset", { method: "POST" });
    await fetch("https://api.github.com/__set_pr74_mode", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ mode: "rebased_identical" })
    });
    const { computeCompareRebaseSignature } = await import("../../src/pr-review-rebase");
    const sig74 = await computeCompareRebaseSignature(
      "ghs_bot_read",
      "zeronsh/zeron",
      "base740000000000000000000000000000000000",
      "385cc92c11111111111111111111111111111111"
    );
    const { saveAdminSettings } = await import("../../src/admin-settings");
    await saveAdminSettings(customEnv, { reviewDepth: "deep" }, actor, now);
    await env.ERRORS_DB.batch([
      env.ERRORS_DB.prepare("DELETE FROM admin_pr_reviews WHERE repo = 'zeronsh/zeron' AND pr_number = 74"),
      env.ERRORS_DB.prepare(
        `INSERT INTO admin_pr_reviews
           (id, repo, pr_number, head_sha, base_sha, status, stage, mode, model, provider,
            risk_tier, specialists_json, coverage_json, diff_patch_id, commit_patch_ids_json,
            use_boat_vm, boat_vm_status, boat_logs_json, summary, pr_impact, score, grade, penalty,
            findings_json, dropped_findings_json, resolved_json, steps_json,
            triggered_by_user_id, triggered_by_email, created_at, started_at, completed_at)
         VALUES ('rev_pr74_full_v5', 'zeronsh/zeron', 74, '385cc92c11111111111111111111111111111111', 'base740000000000000000000000000000000000',
                 'completed', 'completed', 'full', 'gpt-6.2-sol', 'openai_api',
                 'low', '[]', '{"requestedMode":"full","effectiveMode":"full","autoEscalated":false,"escalationReasons":[],"triggeredSpecialists":[],"specialistsRun":[],"skippedSpecialists":[],"verifierRan":true}',
                 ?, ?, 0, 'unused', '[]', 'Full-mode review', 'low', 5, 'A+', 0,
                 '[]', '[]', '[]', '[]', 'u1', 'alice@zeron.sh', ?, ?, ?)`
      ).bind(sig74.diffPatchId, JSON.stringify(sig74.commitPatchIds), now - 5000, now - 5000, now - 4000)
    ]);
    // Trigger WITHOUT explicit mode -> resolves to settings.reviewDepth = 'deep' -> MUST NOT carry 'full'!
    const triggerRes = await triggerPrReviewService(
      customEnv,
      actor,
      "https://admin.zeron.sh",
      { repo: "zeronsh/zeron", prNumber: 74, autoPostReviews: false },
      now
    );
    expect(triggerRes.ok).toBe(true);
    if (triggerRes.ok) {
      expect(triggerRes.carried).toBeFalsy();
      expect(triggerRes.review.mode).toBe("deep");
      expect(triggerRes.review.carriedFromReviewId).toBeNull();
    }

    // [f_3] Reclaiming a stale carry claim that had ALREADY entered `carry_posting:*` enters reconcile-only mode
    // and NEVER dispatches a concurrent duplicate GitHub review POST!
    await fetch("https://api.github.com/__reset", { method: "POST" });
    await fetch("https://api.github.com/__set_pr74_mode", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ mode: "rebased_identical" })
    });
    await env.ERRORS_DB.prepare("DELETE FROM admin_pr_reviews WHERE repo = 'zeronsh/zeron' AND pr_number = 74 AND id != 'rev_pr74_full_v5'").run();
    const carryKeyHash = await sha256Base64Url(
      `carry:v2:zeronsh/zeron:74:a029e9fd22222222222222222222222222222222:base749999999999999999999999999999999999`
    );
    const detCarryId = `rev_carry_${carryKeyHash.replace(/[^A-Za-z0-9]/g, "").slice(0, 20)}`;
    await env.ERRORS_DB.prepare(
      `INSERT INTO admin_pr_reviews
         (id, repo, pr_number, head_sha, base_sha, status, stage, mode, model, provider,
          carried_from_review_id, carried_from_head_sha, use_boat_vm, triggered_by_user_id, triggered_by_email,
          created_at, started_at)
       VALUES (?, 'zeronsh/zeron', 74, 'a029e9fd22222222222222222222222222222222', 'base749999999999999999999999999999999999',
               'running', 'carry_posting:staleOwner123', 'full', 'gpt-6.2-sol', 'openai_api',
               'rev_pr74_full_v5', '385cc92c11111111111111111111111111111111', 0, 'u1', 'alice@zeron.sh', ?, ?)`
    )
      .bind(detCarryId, now - 120_000, now - 120_000)
      .run();
    const recoveredCarry = await tryCarryReviewAcrossRebaseService(
      customEnv,
      actor,
      "https://admin.zeron.sh",
      { repo: "zeronsh/zeron", prNumber: 74, requestedMode: "full", autoPostReviews: true },
      now
    );
    expect(recoveredCarry.carried).toBe(true);
    if (recoveredCarry.carried) {
      expect(recoveredCarry.review.id).toBe(detCarryId);
      expect(recoveredCarry.review.status).toBe("completed");
      expect(recoveredCarry.review.stage).toBe("completed");
    }
    const ghAfterReconcileCarry = (await (await fetch("https://api.github.com/__state")).json()) as {
      calls: { method: string; path: string }[];
    };
    expect(
      ghAfterReconcileCarry.calls.filter((c) => c.method === "POST" && c.path === "/repos/zeronsh/zeron/pulls/74/reviews")
    ).toHaveLength(0);

    // [f_5] Single-flight generation-checked terminal D1 flush: an older in-flight D1 batch MUST NOT clear
    // `pending_d1_sync` when a newer terminal snapshot (post-cleanup `boatVmStatus = "cleaned"`) is persisted!
    const genFlushId = "rev_d1_gen_singleflight";
    await env.ERRORS_DB.prepare(
      `INSERT INTO admin_pr_reviews (id, repo, pr_number, head_sha, base_sha, status, stage, mode, model, provider, use_boat_vm, boat_vm_status, triggered_by_user_id, triggered_by_email, started_at, created_at)
       VALUES (?, 'zeronsh/zeron', 42, 'head222222222222222222222222222222222222', 'base111111111111111111111111111111111111', 'running', 'posting', 'deep', 'gpt-6.2-sol', 'openai_api', 1, 'running', 'u1', 'alice@zeron.sh', ?, ?)`
    )
      .bind(genFlushId, now, now)
      .run();
    const genStub = customEnv.PR_REVIEWERS!.get(customEnv.PR_REVIEWERS!.idFromName(`rev/${genFlushId}`));
    await runInDurableObject(genStub, async (instance) => {
      const doObj = instance as unknown as {
        writeSqlJson(id: string, value: unknown, ts?: number): void;
        readSqlJson<T>(id: string): T | null;
        persistTerminalState(st: Record<string, unknown>): Promise<void>;
        markTerminalD1Dirty(): number;
        env: { ERRORS_DB?: D1Database };
      };
      const st = {
        reviewId: genFlushId,
        repo: "zeronsh/zeron",
        prNumber: 42,
        headSha: "head222222222222222222222222222222222222",
        baseSha: "base111111111111111111111111111111111111",
        status: "completed",
        stage: "completed",
        mode: "deep",
        focus: null,
        model: "gpt-6.2-sol",
        provider: "openai_api",
        riskTier: "low",
        specialists: [],
        coverage: null,
        diffPatchId: null,
        commitPatchIds: [],
        carriedFromReviewId: null,
        carriedFromHeadSha: null,
        useBoatVm: true,
        boatSandboxId: "sbx_gen_test",
        boatVmStatus: "running",
        boatLogs: [],
        summary: "Gen flush test",
        prImpact: "low",
        score: 5,
        grade: "A+",
        penalty: 0,
        findings: [],
        droppedFindings: [],
        resolved: [],
        steps: [],
        usage: { inputTokens: 0, cachedInputTokens: 0, outputTokens: 0, reasoningTokens: 0, totalTokens: 0, llmCalls: 0, estimatedCostUsd: 0 },
        errorMessage: null,
        postedToGithubAt: null,
        postedReviewId: null,
        postedBy: null,
        startedAt: now,
        completedAt: now,
        lastHeartbeatAt: now,
        canceled: false
      };
      const origDb = doObj.env.ERRORS_DB!;
      let batchCalls = 0;
      doObj.env.ERRORS_DB = {
        prepare: origDb.prepare.bind(origDb),
        batch: async (stmts: D1PreparedStatement[]) => {
          batchCalls += 1;
          if (batchCalls === 1) {
            // While gen 1 (boatVmStatus = "running") is committing to D1, cleanup completes and writes gen 2 ("cleaned")!
            st.boatVmStatus = "cleaned";
            doObj.writeSqlJson("current", st, now + 10);
            doObj.markTerminalD1Dirty();
          }
          return origDb.batch(stmts);
        }
      } as unknown as D1Database;
      await doObj.persistTerminalState(st);
      doObj.env.ERRORS_DB = origDb;
      expect(batchCalls).toBe(2);
      expect(doObj.readSqlJson("pending_d1_sync")).toBeNull();
    });
    const genDbRow = await env.ERRORS_DB.prepare(
      "SELECT boat_vm_status FROM admin_pr_reviews WHERE id = ?"
    )
      .bind(genFlushId)
      .first<{ boat_vm_status: string }>();
    expect(genDbRow?.boat_vm_status).toBe("cleaned");

    // [f_10] cleanupBoatSandbox MUST retain pending_cleanup entries when BOAT_API_KEY is temporarily unset!
    const noKeyId = "rev_boat_nokey_retain";
    const noKeyStub = customEnv.PR_REVIEWERS!.get(customEnv.PR_REVIEWERS!.idFromName(`rev/${noKeyId}`));
    await runInDurableObject(noKeyStub, async (instance) => {
      const doObj = instance as unknown as {
        writeSqlJson(id: string, value: unknown, ts?: number): void;
        readSqlJson<T>(id: string): T | null;
        cleanupBoatSandbox(st: Record<string, unknown>, cp: null, label: string): Promise<void>;
        env: { BOAT_API_KEY?: string };
      };
      const origKey = doObj.env.BOAT_API_KEY;
      doObj.env.BOAT_API_KEY = undefined;
      doObj.writeSqlJson(
        "pending_cleanup",
        { entries: [{ sandboxId: "sbx_egress_keep_me", role: "egress", createdAt: now }], attempts: 1 },
        now
      );
      await doObj.cleanupBoatSandbox(
        {
          reviewId: noKeyId,
          boatSandboxId: null,
          boatVmStatus: "unused",
          steps: []
        },
        null,
        "orphaned"
      );
      const retained = doObj.readSqlJson<{ entries: { sandboxId: string }[] }>("pending_cleanup");
      expect(retained?.entries.map((e) => e.sandboxId)).toContain("sbx_egress_keep_me");
      doObj.env.BOAT_API_KEY = origKey;
    });
  });

  it("hardening v6: advances synced_at on carry, preserves canceled carry fence, honors depth on sync carry, fences comment snapshots, pins inline comments, authorizes files-only reads, verifies bot author on reconciliation, persists cancel before Boat I/O, fences D1 progress writes, and merges concurrent cleanup entries", async () => {
    const customEnv = makeEnv();
    const actor = { via: "token" as const, userId: "u1", email: "alice@zeron.sh", name: "Alice" };
    const now = Date.now();
    const {
      syncPullRequestsService,
      tryCarryReviewAcrossRebaseService,
      postPrCommentService,
      getPullRequestFilesService,
      upsertSyncedPr
    } = await import("../../src/admin-prs");
    const { saveAdminSettings } = await import("../../src/admin-settings");
    const { sha256Base64Url } = await import("../../src/admin-crypto");
    const { findGitHubPullReviewByMarker, resolveGitHubBotIdentity } = await import("../../src/admin-github");

    // Seed PR #74 on original revision
    await fetch("https://api.github.com/__reset", { method: "POST" });
    await fetch("https://api.github.com/__set_pr74_mode", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ mode: "original" })
    });
    await saveAdminSettings(customEnv, { syncedRepos: ["zeronsh/zeron"], reviewDepth: "full", autoPostReviews: false }, actor, now);
    await syncPullRequestsService(customEnv, { repos: ["zeronsh/zeron"], prNumber: 74 }, now);
    const pr74BeforeCarry = await env.ERRORS_DB.prepare(
      "SELECT head_sha, base_sha, synced_at FROM admin_pull_requests WHERE repo = 'zeronsh/zeron' AND pr_number = 74"
    ).first<{ head_sha: string; base_sha: string; synced_at: number }>();
    const preCarrySyncedAt = pr74BeforeCarry!.synced_at;

    // Seed completed full review on original PR #74
    await env.ERRORS_DB.prepare(
      `INSERT INTO admin_pr_reviews
         (id, repo, pr_number, head_sha, base_sha, status, stage, mode, model, provider,
          score, grade, penalty, summary, findings_json, dropped_findings_json, resolved_json, steps_json,
          coverage_json, use_boat_vm, triggered_by_user_id, triggered_by_email, created_at, started_at, completed_at)
       VALUES ('rev_pr74_v6_full', 'zeronsh/zeron', 74, '385cc92c11111111111111111111111111111111', 'base740000000000000000000000000000000000',
               'completed', 'completed', 'full', 'gpt-6.2-sol', 'openai_api',
               5, 'A+', 0, 'Clean v6 review.', '[]', '[]', '[]', '[]',
               '{"requestedMode":"full","effectiveMode":"full","autoEscalated":false,"escalationReasons":[],"triggeredSpecialists":[],"specialistsRun":[],"skippedSpecialists":[],"verifierRan":true}',
               0, 'u1', 'alice@zeron.sh', ?, ?, ?)`
    )
      .bind(now - 5000, now - 5000, now - 4000)
      .run();

    // [f_4] Automatic rebase carry during single-PR sync MUST honor configured reviewDepth ("deep" > "full")!
    await fetch("https://api.github.com/__set_pr74_mode", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ mode: "rebased_identical" })
    });
    await saveAdminSettings(customEnv, { syncedRepos: ["zeronsh/zeron"], reviewDepth: "deep", autoPostReviews: false }, actor, now + 1);
    const deepSyncRes = await syncPullRequestsService(customEnv, { repos: ["zeronsh/zeron"], prNumber: 74 }, now + 10);
    expect(deepSyncRes.carriedReviewIds ?? []).toHaveLength(0);

    // [f_2] Re-seed PR #74 at original revision & carry with depth='full': carry MUST advance synced_at so an
    // older in-flight sync holding preCarrySyncedAt CANNOT restore revision A or wipe the carried summary!
    await saveAdminSettings(customEnv, { syncedRepos: ["zeronsh/zeron"], reviewDepth: "full", autoPostReviews: false }, actor, now + 20);
    await env.ERRORS_DB.prepare(
      "UPDATE admin_pull_requests SET head_sha = '385cc92c11111111111111111111111111111111', base_sha = 'base740000000000000000000000000000000000', synced_at = ? WHERE repo = 'zeronsh/zeron' AND pr_number = 74"
    )
      .bind(preCarrySyncedAt)
      .run();
    const carryAdvanceRes = await tryCarryReviewAcrossRebaseService(
      customEnv,
      actor,
      "https://admin.zeron.sh",
      { repo: "zeronsh/zeron", prNumber: 74, autoPostReviews: false },
      now + 30
    );
    expect(carryAdvanceRes.carried).toBe(true);
    const staleSyncAfterCarry = await upsertSyncedPr(
      env.ERRORS_DB,
      "zeronsh/zeron",
      {
        id: 74,
        number: 74,
        title: "Stale revision A",
        body: "",
        state: "open",
        draft: false,
        authorLogin: "alice",
        authorAvatar: null,
        headRef: "wip/s1a-text-content",
        headSha: "385cc92c11111111111111111111111111111111",
        baseRef: "main",
        baseSha: "base740000000000000000000000000000000000",
        additions: 6,
        deletions: 2,
        changedFiles: 2,
        labels: [],
        htmlUrl: "https://github.com/zeronsh/zeron/pull/74",
        createdAt: now - 10_000,
        updatedAt: now - 10_000
      },
      now + 40,
      { expectedSyncedAt: preCarrySyncedAt }
    );
    expect(staleSyncAfterCarry.applied).toBe(false);
    const pr74PostCarry = await env.ERRORS_DB.prepare(
      "SELECT head_sha, latest_grade, synced_at FROM admin_pull_requests WHERE repo = 'zeronsh/zeron' AND pr_number = 74"
    ).first<{ head_sha: string; latest_grade: string | null; synced_at: number }>();
    expect(pr74PostCarry?.head_sha).toBe("a029e9fd22222222222222222222222222222222");
    expect(pr74PostCarry?.latest_grade).toBe("A+");
    expect((pr74PostCarry?.synced_at ?? 0) > preCarrySyncedAt).toBe(true);

    // [f_3] Canceling a carry that ALREADY entered carry_posting:* via the HTTP D1 cancel fallback MUST preserve
    // the posting dispatch fence (`carry_posting_canceled`) so a retry reconciles and NEVER posts twice!
    await fetch("https://api.github.com/__reset", { method: "POST" });
    await fetch("https://api.github.com/__set_pr74_mode", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ mode: "rebased_identical" })
    });
    const carryKeyHashV6 = await sha256Base64Url(
      `carry:v2:zeronsh/zeron:74:a029e9fd22222222222222222222222222222222:base749999999999999999999999999999999999`
    );
    const detCarryV6Id = `rev_carry_${carryKeyHashV6.replace(/[^A-Za-z0-9]/g, "").slice(0, 20)}`;
    await env.ERRORS_DB.prepare("DELETE FROM admin_pr_reviews WHERE id = ?").bind(detCarryV6Id).run();
    await env.ERRORS_DB.prepare(
      `INSERT INTO admin_pr_reviews
         (id, repo, pr_number, head_sha, base_sha, status, stage, mode, model, provider,
          carried_from_review_id, carried_from_head_sha, use_boat_vm, triggered_by_user_id, triggered_by_email,
          created_at, started_at)
       VALUES (?, 'zeronsh/zeron', 74, 'a029e9fd22222222222222222222222222222222', 'base749999999999999999999999999999999999',
               'running', 'carry_posting:ownerTokenXYZ', 'full', 'gpt-6.2-sol', 'openai_api',
               'rev_pr74_v6_full', '385cc92c11111111111111111111111111111111', 0, 'u1', 'alice@zeron.sh', ?, ?)`
    )
      .bind(detCarryV6Id, now, now)
      .run();
    const cancelCarryRes = await callAdmin(
      `https://admin.zeron.sh/api/prs/zeronsh/zeron/74/reviews/${detCarryV6Id}/cancel`,
      { method: "POST", headers: authHeaders() },
      customEnv
    );
    expect(cancelCarryRes.status).toBe(200);
    const canceledRow = await env.ERRORS_DB.prepare("SELECT status, stage FROM admin_pr_reviews WHERE id = ?")
      .bind(detCarryV6Id)
      .first<{ status: string; stage: string }>();
    expect(canceledRow?.status).toBe("canceled");
    expect(canceledRow?.stage).toBe("carry_posting_canceled");

    const retryCanceledCarry = await tryCarryReviewAcrossRebaseService(
      customEnv,
      actor,
      "https://admin.zeron.sh",
      { repo: "zeronsh/zeron", prNumber: 74, autoPostReviews: true },
      now + 100
    );
    expect(retryCanceledCarry.carried).toBe(true);
    const ghAfterCanceledCarryRetry = (await (await fetch("https://api.github.com/__state")).json()) as {
      calls: { method: string; path: string }[];
    };
    expect(
      ghAfterCanceledCarryRetry.calls.filter((c) => c.method === "POST" && c.path === "/repos/zeronsh/zeron/pulls/74/reviews")
    ).toHaveLength(0);

    // [f_12] findGitHubPullReviewByMarker MUST reject contributor-authored reviews and PENDING reviews even
    // when they contain our marker, and only accept verified bot-authored submitted reviews on the exact commit!
    await fetch("https://api.github.com/__reset", { method: "POST" });
    const spoofMarker = "<!-- zeron-review-id:rev_spoof_check -->";
    // 1. Contributor @alice posts a review embedding our marker on the right commit
    await fetch("https://api.github.com/repos/zeronsh/zeron/pulls/42/reviews", {
      method: "POST",
      headers: { authorization: "Bearer ghu_alice_pat", "content-type": "application/json" },
      body: JSON.stringify({
        body: `Spoofed review\n${spoofMarker}`,
        event: "COMMENT",
        commit_id: "head222222222222222222222222222222222222"
      })
    });
    // 2. Bot posts a PENDING (unsubmitted) review embedding our marker
    await fetch("https://api.github.com/repos/zeronsh/zeron/pulls/42/reviews", {
      method: "POST",
      headers: { authorization: "Bearer ghs_test_bot", "content-type": "application/json" },
      body: JSON.stringify({
        body: `Pending draft\n${spoofMarker}`,
        event: "PENDING",
        commit_id: "head222222222222222222222222222222222222"
      })
    });
    const botIdRes = await resolveGitHubBotIdentity("ghs_test_bot", "zeronsh[bot]");
    expect(botIdRes.ok).toBe(true);
    const rejectedMarker = await findGitHubPullReviewByMarker("ghs_test_bot", "zeronsh/zeron", 42, spoofMarker, {
      expectedCommitId: "head222222222222222222222222222222222222",
      expectedAuthorId: botIdRes.ok ? botIdRes.id : -1,
      expectedAuthorLogin: "zeronsh[bot]",
      requireBotAuthor: true
    });
    expect(rejectedMarker.ok).toBe(true);
    if (rejectedMarker.ok) {
      expect(rejectedMarker.found).toBeNull();
    }

    // [f_9] Inline diff comments MUST require headSha and reject with 409 (no fallback!) when PR moved!
    const missingShaInline = await postPrCommentService(
      customEnv,
      actor,
      {
        repo: "zeronsh/zeron",
        prNumber: 42,
        body: "Missing pin",
        path: "edge/src/auth.ts",
        line: 14,
        side: "RIGHT",
        postAs: "bot"
      },
      now
    );
    expect(missingShaInline.ok).toBe(false);
    if (!missingShaInline.ok) expect(missingShaInline.status).toBe(400);

    const staleShaInline = await postPrCommentService(
      customEnv,
      actor,
      {
        repo: "zeronsh/zeron",
        prNumber: 42,
        body: "Stale diff comment",
        path: "edge/src/auth.ts",
        line: 14,
        side: "RIGHT",
        headSha: "stale00000000000000000000000000000000000",
        baseSha: "base111111111111111111111111111111111111",
        postAs: "bot"
      },
      now
    );
    expect(staleShaInline.ok).toBe(false);
    if (!staleShaInline.ok) expect(staleShaInline.status).toBe(409);

    // [f_5] Older in-flight comment snapshot MUST NOT overwrite/prune newer synced comments when
    // another sync advances the PR's monotonic `synced_at` before the older sync writes!
    await fetch("https://api.github.com/__reset", { method: "POST" });
    await syncPullRequestsService(customEnv, { repos: ["zeronsh/zeron"], prNumber: 42 }, now + 200);
    await env.ERRORS_DB.prepare(
      `INSERT OR REPLACE INTO admin_pr_comments
         (id, repo, pr_number, github_comment_id, kind, author_login, author_avatar, body, html_url, posted_via_admin, created_at, updated_at)
       VALUES ('gh_issue_999001', 'zeronsh/zeron', 42, 999001, 'issue', 'alice', NULL, 'Newer synced comment', 'https://github.com/zeronsh/zeron/pull/42#issuecomment-999001', 0, ?, ?)`
    )
      .bind(now + 201, now + 201)
      .run();
    let injectedNewerCommentSync = false;
    const origCommentsFetch = globalThis.fetch;
    globalThis.fetch = (async (input: RequestInfo | URL, init?: RequestInit) => {
      const u = typeof input === "string" ? input : input instanceof URL ? input.toString() : input.url;
      if (u.includes("/repos/zeronsh/zeron/issues/42/comments")) {
        injectedNewerCommentSync = true;
        // Simulate a newer comment-aware sync advancing PR #42's dedicated comment generation while this older sync is fetching!
        await env.ERRORS_DB.prepare(
          `INSERT INTO admin_refresh_locks (connection_id, owner_id, expires_at)
           VALUES ('pr_comment_gen:zeronsh/zeron:42', 'newer_sync', ?)
           ON CONFLICT(connection_id) DO UPDATE SET
             owner_id = excluded.owner_id,
             expires_at = MAX(admin_refresh_locks.expires_at + 100, excluded.expires_at)`
        )
          .bind(now + 10_000)
          .run();
      }
      return origCommentsFetch(input, init);
    }) as typeof fetch;
    try {
      await syncPullRequestsService(customEnv, { repos: ["zeronsh/zeron"], prNumber: 42 }, now + 205);
    } finally {
      globalThis.fetch = origCommentsFetch;
    }
    expect(injectedNewerCommentSync).toBe(true);
    const newerCommentSurvives = await env.ERRORS_DB.prepare(
      "SELECT id FROM admin_pr_comments WHERE id = 'gh_issue_999001'"
    ).first<{ id: string }>();
    expect(newerCommentSurvives?.id).toBe("gh_issue_999001");

    // [f_11] getPullRequestFilesService MUST enforce the fail-closed external-repo policy (never bypassing
    // via unverified personal tokens when Vault/external authorization rejects)!
    const unverifiedExternalFiles = await getPullRequestFilesService(
      customEnv,
      "other-org/private-secret",
      1,
      "u1",
      now
    );
    expect(unverifiedExternalFiles.ok).toBe(false);
    if (!unverifiedExternalFiles.ok) {
      expect(unverifiedExternalFiles.status).toBe(403);
    }

    // [f_7], [f_8], [f_16] PrReviewer DO:
    //  - POST /cancel persists canceled status + clears checkpoint BEFORE awaiting Boat deletion
    //  - Non-terminal progress D1 writes cannot overwrite an already-terminal D1 row
    //  - cleanupBoatSandbox reloads pending_cleanup after Boat delete and preserves newly registered sandboxes!
    const v6DoId = "rev_do_hardening_v6";
    await env.ERRORS_DB.prepare(
      `INSERT INTO admin_pr_reviews (id, repo, pr_number, head_sha, base_sha, status, stage, mode, model, provider, use_boat_vm, triggered_by_user_id, triggered_by_email, started_at, created_at)
       VALUES (?, 'zeronsh/zeron', 42, 'head222222222222222222222222222222222222', 'base111111111111111111111111111111111111', 'canceled', 'canceled', 'deep', 'gpt-6.2-sol', 'openai_api', 1, 'u1', 'alice@zeron.sh', ?, ?)`
    )
      .bind(v6DoId, now, now)
      .run();
    const v6Stub = customEnv.PR_REVIEWERS!.get(customEnv.PR_REVIEWERS!.idFromName(`rev/${v6DoId}`));
    await runInDurableObject(v6Stub, async (instance) => {
      const doObj = instance as unknown as {
        writeSqlJson(id: string, value: unknown, ts?: number): void;
        readSqlJson<T>(id: string): T | null;
        writeStateRowToD1(st: Record<string, unknown>): Promise<boolean>;
        cleanupBoatSandbox(st: Record<string, unknown>, cp: null, label: string): Promise<void>;
        fetch(req: Request): Promise<Response>;
      };

      // [f_8] A delayed progress write (status: 'running') MUST NOT overwrite the terminal 'canceled' row in D1!
      await doObj.writeStateRowToD1({
        reviewId: v6DoId,
        repo: "zeronsh/zeron",
        prNumber: 42,
        headSha: "head222222222222222222222222222222222222",
        baseSha: "base111111111111111111111111111111111111",
        status: "running",
        stage: "analyzing",
        mode: "deep",
        model: "gpt-6.2-sol",
        provider: "openai_api",
        riskTier: "low",
        specialists: [],
        coverage: null,
        diffPatchId: null,
        commitPatchIds: [],
        useBoatVm: true,
        boatSandboxId: null,
        boatVmStatus: "running",
        boatLogs: [],
        summary: null,
        prImpact: null,
        score: null,
        grade: null,
        penalty: null,
        findings: [],
        droppedFindings: [],
        resolved: [],
        steps: [],
        usage: { inputTokens: 0, cachedInputTokens: 0, outputTokens: 0, reasoningTokens: 0, totalTokens: 0, llmCalls: 0, estimatedCostUsd: 0 },
        errorMessage: null,
        postedToGithubAt: null,
        postedReviewId: null,
        postedBy: null,
        startedAt: now,
        completedAt: null
      });
      const rowAfterProgress = await env.ERRORS_DB.prepare("SELECT status, stage FROM admin_pr_reviews WHERE id = ?")
        .bind(v6DoId)
        .first<{ status: string; stage: string }>();
      expect(rowAfterProgress?.status).toBe("canceled");
      expect(rowAfterProgress?.stage).toBe("canceled");

      // [f_7] & [f_16] Seed running review with checkpoint + sandbox; intercept Boat DELETE to assert that:
      //  (a) DO SQLite `current` is ALREADY 'canceled' and `checkpoint` is ALREADY null when Boat DELETE runs!
      //  (b) A second sandbox added to `pending_cleanup` DURING the Boat DELETE await is PRESERVED afterward!
      const runningState = {
        reviewId: v6DoId,
        repo: "zeronsh/zeron",
        prNumber: 42,
        headSha: "head222222222222222222222222222222222222",
        baseSha: "base111111111111111111111111111111111111",
        status: "running",
        stage: "analyzing",
        mode: "deep",
        model: "gpt-6.2-sol",
        provider: "openai_api",
        riskTier: "low",
        specialists: [],
        coverage: null,
        diffPatchId: null,
        commitPatchIds: [],
        useBoatVm: true,
        boatSandboxId: "sbx_cancel_first",
        boatVmStatus: "running",
        boatLogs: [],
        summary: null,
        prImpact: null,
        score: null,
        grade: null,
        penalty: null,
        findings: [],
        droppedFindings: [],
        resolved: [],
        steps: [],
        usage: { inputTokens: 0, cachedInputTokens: 0, outputTokens: 0, reasoningTokens: 0, totalTokens: 0, llmCalls: 0, estimatedCostUsd: 0 },
        errorMessage: null,
        postedToGithubAt: null,
        postedReviewId: null,
        postedBy: null,
        startedAt: now,
        completedAt: null,
        lastHeartbeatAt: now,
        canceled: false
      };
      doObj.writeSqlJson("current", runningState, now);
      doObj.writeSqlJson("checkpoint", { stage: "analyzing", activeSandboxId: "sbx_cancel_first" }, now);
      doObj.writeSqlJson("pending_cleanup", { entries: [{ sandboxId: "sbx_cancel_first", role: "pr_exec", createdAt: now }], attempts: 0 }, now);

      const origFetch = globalThis.fetch;
      let sawDurableCancelBeforeBoat = false;
      let sawClearedCheckpointBeforeBoat = false;
      globalThis.fetch = (async (input: RequestInfo | URL, init?: RequestInit) => {
        const u = typeof input === "string" ? input : input instanceof URL ? input.toString() : input.url;
        if (u.includes("/sandboxes/sbx_cancel_first") && (init?.method ?? "GET") === "DELETE") {
          const curInSql = doObj.readSqlJson<{ status: string }>("current");
          const cpInSql = doObj.readSqlJson<unknown>("checkpoint");
          sawDurableCancelBeforeBoat = curInSql?.status === "canceled";
          sawClearedCheckpointBeforeBoat = cpInSql === null;
          // Concurrently register a NEW sandbox while this deletion is awaiting Boat I/O!
          const existingQ = doObj.readSqlJson<{ entries: unknown[]; attempts: number }>("pending_cleanup") ?? { entries: [], attempts: 0 };
          doObj.writeSqlJson(
            "pending_cleanup",
            {
              entries: [...existingQ.entries, { sandboxId: "sbx_added_during_await", role: "egress", createdAt: now + 5 }],
              attempts: existingQ.attempts
            },
            now + 5
          );
          return new Response(null, { status: 204 });
        }
        return origFetch(input, init);
      }) as typeof fetch;

      try {
        const cancelResp = await doObj.fetch(new Request("https://pr-reviewer.internal/cancel", { method: "POST" }));
        expect(cancelResp.status).toBe(200);
      } finally {
        globalThis.fetch = origFetch;
      }

      expect(sawDurableCancelBeforeBoat).toBe(true);
      expect(sawClearedCheckpointBeforeBoat).toBe(true);
      const remainingQueue = doObj.readSqlJson<{ entries: { sandboxId: string }[] }>("pending_cleanup");
      expect(remainingQueue?.entries.map((e) => e.sandboxId)).toEqual(["sbx_added_during_await"]);
    });
  });

  it("hardening v7: rechecks carry cancel before every GitHub dispatch, fences carry against newer sync returning to source SHA, advances synced_at on review cache, fetches commit-pinned compare diffs, and keeps cleanup_pending terminal reviews DO-polled", async () => {
    const customEnv = makeEnv();
    const actor = { via: "token" as const, userId: "u1", email: "alice@zeron.sh", name: "Alice" };
    const now = Date.now();
    const {
      syncPullRequestsService,
      tryCarryReviewAcrossRebaseService,
      submitPrReviewService,
      getPullRequestFilesService,
      getPrReviewService
    } = await import("../../src/admin-prs");
    const { saveAdminSettings } = await import("../../src/admin-settings");

    // [f_6] getPullRequestFilesService MUST fetch immutable /compare/{base}...{head} instead of mutable /pulls/:n/files!
    await fetch("https://api.github.com/__reset", { method: "POST" });
    const pinnedFilesRes = await getPullRequestFilesService(customEnv, "zeronsh/zeron", 42, "u1", now);
    expect(pinnedFilesRes.ok).toBe(true);
    const ghAfterCompare = (await (await fetch("https://api.github.com/__state")).json()) as {
      calls: { method: string; path: string }[];
    };
    expect(
      ghAfterCompare.calls.some(
        (c) =>
          c.method === "GET" &&
          c.path.startsWith("/repos/zeronsh/zeron/compare/base111111111111111111111111111111111111...head222222222222222222222222222222222222")
      )
    ).toBe(true);
    expect(
      ghAfterCompare.calls.some((c) => c.method === "GET" && c.path === "/repos/zeronsh/zeron/pulls/42/files")
    ).toBe(false);

    // [f_4] submitPrReviewService MUST advance admin_pull_requests.synced_at in the same batch as admin_pr_comments!
    await saveAdminSettings(customEnv, { syncedRepos: ["zeronsh/zeron"], reviewDepth: "full", autoPostReviews: false }, actor, now);
    await syncPullRequestsService(customEnv, { repos: ["zeronsh/zeron"], prNumber: 42 }, now);
    const syncedBeforeReviewPost = (
      await env.ERRORS_DB.prepare("SELECT synced_at FROM admin_pull_requests WHERE repo = 'zeronsh/zeron' AND pr_number = 42").first<{
        synced_at: number;
      }>()
    )!.synced_at;
    const submitRes = await submitPrReviewService(
      customEnv,
      actor,
      "https://admin.zeron.sh",
      { repo: "zeronsh/zeron", prNumber: 42, event: "COMMENT", body: "Looks good", postAs: "bot" },
      now + 1
    );
    expect(submitRes.ok).toBe(true);
    const syncedAfterReviewPost = (
      await env.ERRORS_DB.prepare("SELECT synced_at FROM admin_pull_requests WHERE repo = 'zeronsh/zeron' AND pr_number = 42").first<{
        synced_at: number;
      }>()
    )!.synced_at;
    expect(syncedAfterReviewPost > syncedBeforeReviewPost).toBe(true);

    // [f_1] & [f_3] Carry canceled right after entering postingStage MUST abort inside beforeDispatch (0 POSTs!),
    // AND a newer sync recording revision A after carry verification MUST block carry from reverting A -> B!
    await fetch("https://api.github.com/__reset", { method: "POST" });
    await fetch("https://api.github.com/__set_pr74_mode", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ mode: "original" })
    });
    await syncPullRequestsService(customEnv, { repos: ["zeronsh/zeron"], prNumber: 74 }, now + 10);
    await env.ERRORS_DB.prepare("DELETE FROM admin_pr_reviews WHERE repo = 'zeronsh/zeron' AND pr_number = 74").run();
    await env.ERRORS_DB.prepare(
      `INSERT INTO admin_pr_reviews
         (id, repo, pr_number, head_sha, base_sha, status, stage, mode, model, provider,
          score, grade, penalty, summary, findings_json, dropped_findings_json, resolved_json, steps_json,
          coverage_json, use_boat_vm, triggered_by_user_id, triggered_by_email, created_at, started_at, completed_at)
       VALUES ('rev_pr74_v7_src', 'zeronsh/zeron', 74, '385cc92c11111111111111111111111111111111', 'base740000000000000000000000000000000000',
               'completed', 'completed', 'full', 'gpt-6.2-sol', 'openai_api',
               5, 'A+', 0, 'Clean v7 review.', '[]', '[]', '[]', '[]',
               '{"requestedMode":"full","effectiveMode":"full","autoEscalated":false,"escalationReasons":[],"triggeredSpecialists":[],"specialistsRun":[],"skippedSpecialists":[],"verifierRan":true}',
               0, 'u1', 'alice@zeron.sh', ?, ?, ?)`
    )
      .bind(now - 5000, now - 5000, now - 4000)
      .run();
    await fetch("https://api.github.com/__set_pr74_mode", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ mode: "rebased_identical" })
    });

    // Inject cancellation immediately after enterPostRes transitions stage -> carry_posting:*
    const origDb = customEnv.ERRORS_DB!;
    let injectedCancelAfterPostingLease = false;
    const cancelRaceDb = new Proxy(origDb, {
      get(target, prop, receiver) {
        if (prop === "prepare") {
          return (sql: string) => {
            const stmt = target.prepare(sql);
            if (sql.includes("SET stage = ?, started_at = ?") && sql.includes("WHERE id = ? AND status = 'running' AND stage = ?")) {
              return new Proxy(stmt, {
                get(sTarget, sProp, sReceiver) {
                  if (sProp === "bind") {
                    return (...args: unknown[]) => {
                      const bound = sTarget.bind(...args);
                      return new Proxy(bound, {
                        get(bTarget, bProp, bReceiver) {
                          if (bProp === "run") {
                            return async () => {
                              const res = await bTarget.run();
                              if (!injectedCancelAfterPostingLease) {
                                injectedCancelAfterPostingLease = true;
                                await origDb
                                  .prepare(
                                    "UPDATE admin_pr_reviews SET status = 'canceled', stage = 'carry_posting_canceled' WHERE id = ?"
                                  )
                                  .bind(args[2])
                                  .run();
                              }
                              return res;
                            };
                          }
                          return Reflect.get(bTarget, bProp, bReceiver);
                        }
                      });
                    };
                  }
                  return Reflect.get(sTarget, sProp, sReceiver);
                }
              });
            }
            return stmt;
          };
        }
        return Reflect.get(target, prop, receiver);
      }
    });
    const canceledBeforePostRes = await tryCarryReviewAcrossRebaseService(
      { ...customEnv, ERRORS_DB: cancelRaceDb },
      actor,
      "https://admin.zeron.sh",
      { repo: "zeronsh/zeron", prNumber: 74, autoPostReviews: true },
      now + 20
    );
    expect(injectedCancelAfterPostingLease).toBe(true);
    expect(canceledBeforePostRes.carried).toBe(false);
    const ghAfterCancelBeforePost = (await (await fetch("https://api.github.com/__state")).json()) as {
      calls: { method: string; path: string }[];
    };
    expect(
      ghAfterCancelBeforePost.calls.filter((c) => c.method === "POST" && c.path === "/repos/zeronsh/zeron/pulls/74/reviews")
    ).toHaveLength(0);

    // [f_3] Now test newer sync bumping synced_at on source revision A after carry read preVerifyPrRow:
    // carry MUST NOT overwrite revision A with B!
    await origDb.prepare("DELETE FROM admin_pr_reviews WHERE repo = 'zeronsh/zeron' AND pr_number = 74 AND id != 'rev_pr74_v7_src'").run();
    let injectedNewerSourceSync = false;
    const syncBumpDb = new Proxy(origDb, {
      get(target, prop, receiver) {
        if (prop === "batch") {
          return async (stmts: D1PreparedStatement[]) => {
            if (!injectedNewerSourceSync) {
              injectedNewerSourceSync = true;
              // Simulate a newer sync re-recording source revision A right before carry's final batch!
              await origDb
                .prepare("UPDATE admin_pull_requests SET synced_at = synced_at + 50 WHERE repo = 'zeronsh/zeron' AND pr_number = 74")
                .run();
            }
            return target.batch(stmts);
          };
        }
        return Reflect.get(target, prop, receiver);
      }
    });
    await tryCarryReviewAcrossRebaseService(
      { ...customEnv, ERRORS_DB: syncBumpDb },
      actor,
      "https://admin.zeron.sh",
      { repo: "zeronsh/zeron", prNumber: 74, autoPostReviews: false },
      now + 30
    );
    expect(injectedNewerSourceSync).toBe(true);
    const pr74AfterBlockedCarry = await origDb
      .prepare("SELECT head_sha, latest_review_id FROM admin_pull_requests WHERE repo = 'zeronsh/zeron' AND pr_number = 74")
      .first<{ head_sha: string; latest_review_id: string | null }>();
    // Must stay on source revision A because a newer sync recorded A after carry's pre-verification read!
    expect(pr74AfterBlockedCarry?.head_sha).toBe("385cc92c11111111111111111111111111111111");

    // [f_11] Terminal review with boat_vm_status = 'cleanup_pending' MUST still consult DO /status
    // on getPrReviewService so pending Boat sandbox cleanup retries and clears to 'cleaned'!
    const termCleanupId = "rev_terminal_cleanup_poll";
    await origDb.prepare(
      `INSERT INTO admin_pr_reviews (id, repo, pr_number, head_sha, base_sha, status, stage, mode, model, provider, use_boat_vm, boat_sandbox_id, boat_vm_status, triggered_by_user_id, triggered_by_email, started_at, completed_at, created_at)
       VALUES (?, 'zeronsh/zeron', 42, 'head222222222222222222222222222222222222', 'base111111111111111111111111111111111111', 'completed', 'completed', 'deep', 'gpt-6.2-sol', 'openai_api', 1, 'sbx_term_retry', 'cleanup_pending', 'u1', 'alice@zeron.sh', ?, ?, ?)`
    )
      .bind(termCleanupId, now, now, now)
      .run();
    const termStub = customEnv.PR_REVIEWERS!.get(customEnv.PR_REVIEWERS!.idFromName(`rev/${termCleanupId}`));
    await runInDurableObject(termStub, async (instance) => {
      const doObj = instance as unknown as {
        writeSqlJson(id: string, value: unknown, ts?: number): void;
      };
      doObj.writeSqlJson(
        "current",
        {
          reviewId: termCleanupId,
          repo: "zeronsh/zeron",
          prNumber: 42,
          headSha: "head222222222222222222222222222222222222",
          baseSha: "base111111111111111111111111111111111111",
          status: "completed",
          stage: "completed",
          mode: "deep",
          focus: null,
          model: "gpt-6.2-sol",
          provider: "openai_api",
          riskTier: "low",
          specialists: [],
          coverage: null,
          diffPatchId: null,
          commitPatchIds: [],
          useBoatVm: true,
          boatSandboxId: "sbx_term_retry",
          boatVmStatus: "cleanup_pending",
          boatLogs: [],
          summary: "Done.",
          prImpact: "low",
          score: 5,
          grade: "A+",
          penalty: 0,
          findings: [],
          droppedFindings: [],
          resolved: [],
          steps: [],
          usage: { inputTokens: 0, cachedInputTokens: 0, outputTokens: 0, reasoningTokens: 0, totalTokens: 0, llmCalls: 0, estimatedCostUsd: 0 },
          errorMessage: null,
          postedToGithubAt: null,
          postedReviewId: null,
          postedBy: null,
          startedAt: now,
          completedAt: now,
          lastHeartbeatAt: now,
          canceled: false
        },
        now
      );
      doObj.writeSqlJson(
        "pending_cleanup",
        { entries: [{ sandboxId: "sbx_term_retry", role: "pr_exec", createdAt: now }], attempts: 1 },
        now
      );
    });
    const polledTerminal = await getPrReviewService(customEnv, termCleanupId, now + 50);
    expect(polledTerminal?.boatVmStatus).toBe("cleaned");
    const dbTerminalAfter = await origDb
      .prepare("SELECT boat_vm_status FROM admin_pr_reviews WHERE id = ?")
      .bind(termCleanupId)
      .first<{ boat_vm_status: string }>();
    expect(dbTerminalAfter?.boat_vm_status).toBe("cleaned");
  });

  it("hardening v8: remaps carried finding line numbers across shifted hunks, declines unmappable shifted findings, fences orphan carry cleanup to observed claim, preserves newer GitHub review edits on POST cache conflict, and persists confirmed carry post metadata even after ownership takeover", async () => {
    const customEnv = makeEnv();
    const actor = { via: "token" as const, userId: "u1", email: "alice@zeron.sh", name: "Alice" };
    const now = Date.now();
    const {
      syncPullRequestsService,
      tryCarryReviewAcrossRebaseService,
      submitPrReviewService,
      getPrReviewService
    } = await import("../../src/admin-prs");
    const { saveAdminSettings } = await import("../../src/admin-settings");
    const { sha256Base64Url } = await import("../../src/admin-crypto");

    await saveAdminSettings(customEnv, { syncedRepos: ["zeronsh/zeron"], reviewDepth: "full", autoPostReviews: false }, actor, now);

    // [f_1] Rebase carry MUST remap finding line coordinates across shifted hunks (PR #74 shifts hunk from line 10 -> 142,
    // so a finding at line 13 on original MUST become line 145 on rebased_identical!).
    await fetch("https://api.github.com/__reset", { method: "POST" });
    await fetch("https://api.github.com/__set_pr74_mode", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ mode: "original" })
    });
    await syncPullRequestsService(customEnv, { repos: ["zeronsh/zeron"], prNumber: 74 }, now);
    await env.ERRORS_DB.prepare("DELETE FROM admin_pr_reviews WHERE repo = 'zeronsh/zeron' AND pr_number = 74").run();
    const shiftedFinding = {
      id: "f_shift_1",
      path: "src/dom/text_content.odin",
      line: 13,
      severity: "P2",
      category: "correctness",
      title: "Check text node rewrite boundary",
      impact: "Edge case",
      scenario: "Empty node",
      fix: "Guard empty string",
      evidence: "src/dom/text_content.odin:13",
      verified: true
    };
    await env.ERRORS_DB.prepare(
      `INSERT INTO admin_pr_reviews
         (id, repo, pr_number, head_sha, base_sha, status, stage, mode, model, provider,
          score, grade, penalty, summary, findings_json, dropped_findings_json, resolved_json, steps_json,
          coverage_json, use_boat_vm, triggered_by_user_id, triggered_by_email, created_at, started_at, completed_at)
       VALUES ('rev_pr74_v8_shift', 'zeronsh/zeron', 74, '385cc92c11111111111111111111111111111111', 'base740000000000000000000000000000000000',
               'completed', 'completed', 'full', 'gpt-6.2-sol', 'openai_api',
               4, 'A-', 0.4, 'Minor issue.', ?, '[]', '[]', '[]',
               '{"requestedMode":"full","effectiveMode":"full","autoEscalated":false,"escalationReasons":[],"triggeredSpecialists":[],"specialistsRun":[],"skippedSpecialists":[],"verifierRan":true}',
               0, 'u1', 'alice@zeron.sh', ?, ?, ?)`
    )
      .bind(JSON.stringify([shiftedFinding]), now - 5000, now - 5000, now - 4000)
      .run();

    await fetch("https://api.github.com/__set_pr74_mode", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ mode: "rebased_identical" })
    });
    const remappedCarry = await tryCarryReviewAcrossRebaseService(
      customEnv,
      actor,
      "https://admin.zeron.sh",
      { repo: "zeronsh/zeron", prNumber: 74, autoPostReviews: false },
      now + 10
    );
    expect(remappedCarry.carried).toBe(true);
    if (remappedCarry.carried) {
      expect(remappedCarry.review.findings).toHaveLength(1);
      expect(remappedCarry.review.findings[0]!.line).toBe(145);
    }

    // [f_1b] An off-diff finding (line 500 outside shifted hunks) MUST decline carry rather than carry stale line 500!
    await env.ERRORS_DB.prepare("DELETE FROM admin_pr_reviews WHERE repo = 'zeronsh/zeron' AND pr_number = 74").run();
    await env.ERRORS_DB.prepare(
      `INSERT INTO admin_pr_reviews
         (id, repo, pr_number, head_sha, base_sha, status, stage, mode, model, provider,
          score, grade, penalty, summary, findings_json, dropped_findings_json, resolved_json, steps_json,
          coverage_json, use_boat_vm, triggered_by_user_id, triggered_by_email, created_at, started_at, completed_at)
       VALUES ('rev_pr74_v8_unmappable', 'zeronsh/zeron', 74, '385cc92c11111111111111111111111111111111', 'base740000000000000000000000000000000000',
               'completed', 'completed', 'full', 'gpt-6.2-sol', 'openai_api',
               4, 'A-', 0.4, 'Off-diff issue.', ?, '[]', '[]', '[]',
               '{"requestedMode":"full","effectiveMode":"full","autoEscalated":false,"escalationReasons":[],"triggeredSpecialists":[],"specialistsRun":[],"skippedSpecialists":[],"verifierRan":true}',
               0, 'u1', 'alice@zeron.sh', ?, ?, ?)`
    )
      .bind(JSON.stringify([{ ...shiftedFinding, line: 500 }]), now - 5000, now - 5000, now - 4000)
      .run();
    const declinedCarry = await tryCarryReviewAcrossRebaseService(
      customEnv,
      actor,
      "https://admin.zeron.sh",
      { repo: "zeronsh/zeron", prNumber: 74, autoPostReviews: false },
      now + 20
    );
    expect(declinedCarry.carried).toBe(false);

    // [f_2] Delayed orphan cleanup on an expired carry claim MUST compare-and-swap on observed stage & started_at
    // so it NEVER fails a freshly reclaimed running carry with a new owner token!
    const origDb = customEnv.ERRORS_DB!;
    const orphanCarryId = "rev_carry_orphan_cas_v8";
    await origDb
      .prepare(
        `INSERT INTO admin_pr_reviews
           (id, repo, pr_number, head_sha, base_sha, status, stage, mode, model, provider,
            use_boat_vm, triggered_by_user_id, triggered_by_email, created_at, started_at)
         VALUES (?, 'zeronsh/zeron', 74, 'a029e9fd22222222222222222222222222222222', 'base749999999999999999999999999999999999',
                 'running', 'carry_claim:oldExpiredOwner', 'full', 'gpt-6.2-sol', 'openai_api',
                 0, 'u1', 'alice@zeron.sh', ?, ?)`
      )
      .bind(orphanCarryId, now - 120_000, now - 120_000)
      .run();
    let injectedFreshTakeover = false;
    const orphanRaceDb = new Proxy(origDb, {
      get(target, prop, receiver) {
        if (prop === "prepare") {
          return (sql: string) => {
            const stmt = target.prepare(sql);
            if (sql.includes("UPDATE admin_pr_reviews") && sql.includes("COALESCE(started_at, created_at) = ?")) {
              return new Proxy(stmt, {
                get(sTarget, sProp, sReceiver) {
                  if (sProp === "bind") {
                    return (...args: unknown[]) => {
                      const bound = sTarget.bind(...args);
                      return new Proxy(bound, {
                        get(bTarget, bProp, bReceiver) {
                          if (bProp === "run") {
                            return async () => {
                              if (!injectedFreshTakeover) {
                                injectedFreshTakeover = true;
                                // Fresh retry reclaims the deterministic ID right before the stale orphan UPDATE runs!
                                await origDb
                                  .prepare(
                                    "UPDATE admin_pr_reviews SET stage = 'carry_claim:freshNewOwner', started_at = ? WHERE id = ?"
                                  )
                                  .bind(now, orphanCarryId)
                                  .run();
                              }
                              return bTarget.run();
                            };
                          }
                          return Reflect.get(bTarget, bProp, bReceiver);
                        }
                      });
                    };
                  }
                  return Reflect.get(sTarget, sProp, sReceiver);
                }
              });
            }
            return stmt;
          };
        }
        return Reflect.get(target, prop, receiver);
      }
    });
    const statusAfterRace = await getPrReviewService({ ...customEnv, ERRORS_DB: orphanRaceDb }, orphanCarryId, now);
    expect(injectedFreshTakeover).toBe(true);
    expect(statusAfterRace?.status).toBe("running");
    const orphanDbRow = await origDb
      .prepare("SELECT status, stage FROM admin_pr_reviews WHERE id = ?")
      .bind(orphanCarryId)
      .first<{ status: string; stage: string }>();
    expect(orphanDbRow?.status).toBe("running");
    expect(orphanDbRow?.stage).toBe("carry_claim:freshNewOwner");

    // [f_4] submitPrReviewService caching a POST response MUST preserve newer GitHub-synced edits on ON CONFLICT(id)!
    await fetch("https://api.github.com/__reset", { method: "POST" });
    await syncPullRequestsService(customEnv, { repos: ["zeronsh/zeron"], prNumber: 42 }, now + 30);
    // Simulate a concurrent GitHub sync caching a newer edit for the exact review ID right before
    // submitPrReviewService writes its POST cache row.
    let capturedCommentId = "";
    let injectedSyncConflict = false;
    const conflictCacheDb = new Proxy(origDb, {
      get(target, prop, receiver) {
        if (prop === "prepare") {
          return (sql: string) => {
            const stmt = target.prepare(sql);
            if (sql.includes("INSERT INTO admin_pr_comments")) {
              return new Proxy(stmt, {
                get(sTarget, sProp, sReceiver) {
                  if (sProp === "bind") {
                    return (...args: unknown[]) => {
                      if (typeof args[0] === "string") capturedCommentId = args[0];
                      return sTarget.bind(...args);
                    };
                  }
                  return Reflect.get(sTarget, sProp, sReceiver);
                }
              });
            }
            return stmt;
          };
        }
        if (prop === "batch") {
          return async (stmts: D1PreparedStatement[]) => {
            if (!injectedSyncConflict && capturedCommentId.startsWith("gh_review_")) {
              injectedSyncConflict = true;
              const ghNumId = Number(capturedCommentId.slice("gh_review_".length));
              await origDb
                .prepare(
                  `INSERT OR REPLACE INTO admin_pr_comments
                     (id, repo, pr_number, github_comment_id, kind, author_login, author_avatar, body, review_state, html_url, posted_via_admin, created_at, updated_at)
                   VALUES (?, 'zeronsh/zeron', 42, ?, 'review', 'zeronsh[bot]', NULL, 'Edited on GitHub after POST', 'COMMENTED', ?, 0, ?, ?)`
                )
                .bind(
                  capturedCommentId,
                  ghNumId,
                  `https://github.com/zeronsh/zeron/pull/42#pullrequestreview-${ghNumId}`,
                  now + 35,
                  now + 39
                )
                .run();
            }
            return target.batch(stmts);
          };
        }
        return Reflect.get(target, prop, receiver);
      }
    });
    const conflictReviewPost = await submitPrReviewService(
      { ...customEnv, ERRORS_DB: conflictCacheDb },
      actor,
      "https://admin.zeron.sh",
      { repo: "zeronsh/zeron", prNumber: 42, event: "COMMENT", body: "Original pre-edit body", postAs: "bot" },
      now + 31
    );
    expect(conflictReviewPost.ok).toBe(true);
    expect(injectedSyncConflict).toBe(true);
    if (conflictReviewPost.ok) {
      const cachedReviewRow = await origDb
        .prepare("SELECT body, updated_at, posted_via_admin FROM admin_pr_comments WHERE id = ?")
        .bind(`gh_review_${conflictReviewPost.githubReviewId}`)
        .first<{ body: string; updated_at: number; posted_via_admin: number }>();
      expect(cachedReviewRow?.body).toBe("Edited on GitHub after POST");
      expect(cachedReviewRow?.updated_at).toBe(now + 39);
      expect(cachedReviewRow?.posted_via_admin).toBe(1);
    }

    // [f_5] If recovery completes a carry row WITHOUT posting metadata while the original owner's GitHub POST
    // is still in flight, the original owner MUST still record its confirmed GitHub review ID when the POST succeeds!
    await fetch("https://api.github.com/__reset", { method: "POST" });
    await fetch("https://api.github.com/__set_pr74_mode", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ mode: "rebased_identical" })
    });
    await origDb.prepare("DELETE FROM admin_pr_reviews WHERE repo = 'zeronsh/zeron' AND pr_number = 74").run();
    await origDb
      .prepare(
        `INSERT INTO admin_pr_reviews
           (id, repo, pr_number, head_sha, base_sha, status, stage, mode, model, provider,
            score, grade, penalty, summary, findings_json, dropped_findings_json, resolved_json, steps_json,
            coverage_json, use_boat_vm, triggered_by_user_id, triggered_by_email, created_at, started_at, completed_at)
         VALUES ('rev_pr74_v8_receipt', 'zeronsh/zeron', 74, '385cc92c11111111111111111111111111111111', 'base740000000000000000000000000000000000',
                 'completed', 'completed', 'full', 'gpt-6.2-sol', 'openai_api',
                 5, 'A+', 0, 'Clean.', '[]', '[]', '[]', '[]',
                 '{"requestedMode":"full","effectiveMode":"full","autoEscalated":false,"escalationReasons":[],"triggeredSpecialists":[],"specialistsRun":[],"skippedSpecialists":[],"verifierRan":true}',
                 0, 'u1', 'alice@zeron.sh', ?, ?, ?)`
      )
      .bind(now - 5000, now - 5000, now - 4000)
      .run();
    const receiptCarryHash = await sha256Base64Url(
      `carry:v2:zeronsh/zeron:74:a029e9fd22222222222222222222222222222222:base749999999999999999999999999999999999`
    );
    const receiptCarryId = `rev_carry_${receiptCarryHash.replace(/[^A-Za-z0-9]/g, "").slice(0, 20)}`;

    let simulatedRecoveryCompletion = false;
    const origReceiptFetch = globalThis.fetch;
    globalThis.fetch = (async (input: RequestInfo | URL, init?: RequestInit) => {
      const u = typeof input === "string" ? input : input instanceof URL ? input.toString() : input.url;
      const resp = await origReceiptFetch(input, init);
      if (
        !simulatedRecoveryCompletion &&
        (init?.method ?? "GET") === "POST" &&
        u.includes("/repos/zeronsh/zeron/pulls/74/reviews")
      ) {
        simulatedRecoveryCompletion = true;
        // Simulate recovery taking over and completing the carry row with NULL posting metadata while POST was in flight!
        await origDb
          .prepare(
            "UPDATE admin_pr_reviews SET status = 'completed', stage = 'completed', posted_review_id = NULL, posted_to_github_at = NULL, posted_by = NULL WHERE id = ?"
          )
          .bind(receiptCarryId)
          .run();
      }
      return resp;
    }) as typeof fetch;
    try {
      await tryCarryReviewAcrossRebaseService(
        customEnv,
        actor,
        "https://admin.zeron.sh",
        { repo: "zeronsh/zeron", prNumber: 74, autoPostReviews: true },
        now + 40
      );
    } finally {
      globalThis.fetch = origReceiptFetch;
    }
    expect(simulatedRecoveryCompletion).toBe(true);
    const receiptRow = await origDb
      .prepare("SELECT status, posted_review_id, posted_by FROM admin_pr_reviews WHERE id = ?")
      .bind(receiptCarryId)
      .first<{ status: string; posted_review_id: string | null; posted_by: string | null }>();
    expect(receiptRow?.status).toBe("completed");
    expect(receiptRow?.posted_review_id).toBeTruthy();
    expect(receiptRow?.posted_by).toBe("zeronsh[bot]");
  });

  it("hardening v9: rejects unverified off-diff rebase findings, retries pre-dispatch carry timeouts, binds cancel to PR, deduplicates carry by target revision, syncs ChatGPT pool authMethod, and bounds webhook reads", async () => {
    const now = Date.now();
    const customEnv: Env = {
      ...(env as unknown as Env),
      AUTH_MODE: "dev",
      ADMIN_TOKEN: "test-admin-token",
      ADMIN_SESSION_SECRET: "test-admin-session-secret",
      GITHUB_WEBHOOK_SECRET: "whsec_test_v9_secret",
      GITHUB_BOT_TOKEN: "ghs_bot_write_token",
      BOAT_API_KEY: "boat_key_test"
    };
    const origDb = env.ERRORS_DB;
    const actor = { userId: "u1", email: "alice@zeron.sh", name: "Alice", via: "token" as const };

    // [f_1] Off-hunk findings (primary OR alsoAt) MUST fail closed even when ZERO hunk coordinates shifted!
    const { remapCarriedFindingsForRebase } = await import("../../src/pr-review-rebase");
    const { sha256Base64Url, sealAdminSecret } = await import("../../src/admin-crypto");
    const { getPrReviewService, tryCarryReviewAcrossRebaseService } = await import("../../src/admin-prs");
    const identicalPatchFiles = [
      {
        filename: "src/dom/text_content.odin",
        status: "modified",
        additions: 2,
        deletions: 1,
        changes: 3,
        patch: ["@@ -10,3 +10,4 @@", "   line10", "-  old11", "+  new11", "+  new12", "   line13"].join("\n")
      }
    ];
    const offDiffPrimary = remapCarriedFindingsForRebase(
      [
        {
          id: "f_off_primary",
          path: "src/dom/text_content.odin",
          line: 80,
          severity: "P2",
          category: "correctness",
          title: "Off-hunk primary finding",
          impact: "Might shift on rebase",
          scenario: "Base branch inserts lines between hunk and line 80",
          fix: "Check line 80",
          evidence: "src/dom/text_content.odin:80",
          verified: true
        }
      ],
      identicalPatchFiles,
      identicalPatchFiles
    );
    expect(offDiffPrimary.ok).toBe(false);

    const offDiffAlsoAt = remapCarriedFindingsForRebase(
      [
        {
          id: "f_off_also",
          path: "src/dom/text_content.odin",
          line: 11,
          severity: "P2",
          category: "correctness",
          title: "In-hunk primary with off-hunk alsoAt",
          impact: "Secondary location might shift on rebase",
          scenario: "Secondary location lies below last hunk",
          fix: "Check both locations",
          evidence: "src/dom/text_content.odin:11",
          verified: true,
          alsoAt: [{ path: "src/dom/text_content.odin", line: 80 }]
        }
      ],
      identicalPatchFiles,
      identicalPatchFiles
    );
    expect(offDiffAlsoAt.ok).toBe(false);

    // [f_2] A pre-dispatch carry_claim timeout marked failed via getPrReviewService MUST preserve
    // `carry_claim_failed` and STILL dispatch the GitHub auto-post on retry!
    await fetch("https://api.github.com/__reset", { method: "POST" });
    await fetch("https://api.github.com/__set_pr74_mode", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ mode: "rebased_identical" })
    });
    const carryRevHash = await sha256Base64Url(
      `carry:v2:zeronsh/zeron:74:a029e9fd22222222222222222222222222222222:base749999999999999999999999999999999999`
    );
    const detRevCarryId = `rev_carry_${carryRevHash.replace(/[^A-Za-z0-9]/g, "").slice(0, 20)}`;
    await origDb.batch([
      origDb.prepare("DELETE FROM admin_pr_reviews WHERE repo = 'zeronsh/zeron' AND pr_number = 74"),
      origDb
        .prepare(
          `INSERT INTO admin_pr_reviews
             (id, repo, pr_number, head_sha, base_sha, status, stage, mode, model, provider,
              score, grade, penalty, summary, findings_json, dropped_findings_json, resolved_json, steps_json,
              coverage_json, use_boat_vm, triggered_by_user_id, triggered_by_email, created_at, started_at, completed_at)
           VALUES ('rev_pr74_v9_src', 'zeronsh/zeron', 74, '385cc92c11111111111111111111111111111111', 'base740000000000000000000000000000000000',
                   'completed', 'completed', 'full', 'gpt-6.2-sol', 'openai_api',
                   5, 'A+', 0, 'Clean.', '[]', '[]', '[]', '[]',
                   '{"requestedMode":"full","effectiveMode":"full","autoEscalated":false,"escalationReasons":[],"triggeredSpecialists":[],"specialistsRun":[],"skippedSpecialists":[],"verifierRan":true}',
                   0, 'u1', 'alice@zeron.sh', ?, ?, ?)`
        )
        .bind(now - 200_000, now - 200_000, now - 190_000),
      origDb
        .prepare(
          `INSERT INTO admin_pr_reviews
             (id, repo, pr_number, head_sha, base_sha, status, stage, mode, model, provider,
              carried_from_review_id, carried_from_head_sha, use_boat_vm, triggered_by_user_id, triggered_by_email,
              created_at, started_at)
           VALUES (?, 'zeronsh/zeron', 74, 'a029e9fd22222222222222222222222222222222', 'base749999999999999999999999999999999999',
                   'running', 'carry_claim:stalledPrePost', 'full', 'gpt-6.2-sol', 'openai_api',
                   'rev_pr74_v9_src', '385cc92c11111111111111111111111111111111', 0, 'u1', 'alice@zeron.sh', ?, ?)`
        )
        .bind(detRevCarryId, now - 120_000, now - 120_000)
    ]);
    const timedOutPrePost = await getPrReviewService(customEnv, detRevCarryId, now);
    expect(timedOutPrePost?.status).toBe("failed");
    expect(timedOutPrePost?.stage).toBe("carry_claim_failed");
    const retriedPrePost = await tryCarryReviewAcrossRebaseService(
      customEnv,
      actor,
      "https://admin.zeron.sh",
      { repo: "zeronsh/zeron", prNumber: 74, autoPostReviews: true },
      now + 50
    );
    expect(retriedPrePost.carried).toBe(true);
    if (retriedPrePost.carried) {
      expect(retriedPrePost.review.postedReviewId).toBeTruthy();
    }
    const ghAfterPrePostRetry = (await (await fetch("https://api.github.com/__state")).json()) as {
      calls: { method: string; path: string }[];
    };
    expect(
      ghAfterPrePostRetry.calls.filter((c) => c.method === "POST" && c.path === "/repos/zeronsh/zeron/pulls/74/reviews")
    ).toHaveLength(1);

    // [f_4] Two overlapping carry requests selecting DIFFERENT completed prior reviews on the old head
    // MUST share one target-revision claim ID and post AT MOST ONE GitHub review!
    await fetch("https://api.github.com/__reset", { method: "POST" });
    await fetch("https://api.github.com/__set_pr74_mode", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ mode: "rebased_identical" })
    });
    await origDb.batch([
      origDb.prepare("DELETE FROM admin_pr_reviews WHERE repo = 'zeronsh/zeron' AND pr_number = 74"),
      origDb
        .prepare(
          `INSERT INTO admin_pr_reviews
             (id, repo, pr_number, head_sha, base_sha, status, stage, mode, model, provider,
              score, grade, penalty, summary, findings_json, dropped_findings_json, resolved_json, steps_json,
              coverage_json, use_boat_vm, triggered_by_user_id, triggered_by_email, created_at, started_at, completed_at)
           VALUES ('rev_pr74_v9_src_X', 'zeronsh/zeron', 74, '385cc92c11111111111111111111111111111111', 'base740000000000000000000000000000000000',
                   'completed', 'completed', 'full', 'gpt-6.2-sol', 'openai_api',
                   5, 'A+', 0, 'Source X.', '[]', '[]', '[]', '[]',
                   '{"requestedMode":"full","effectiveMode":"full","autoEscalated":false,"escalationReasons":[],"triggeredSpecialists":[],"specialistsRun":[],"skippedSpecialists":[],"verifierRan":true}',
                   0, 'u1', 'alice@zeron.sh', ?, ?, ?)`
        )
        .bind(now - 10_000, now - 10_000, now - 9_000)
    ]);
    let injectedSecondSource = false;
    let carryBObservedPromise: Promise<Awaited<ReturnType<typeof tryCarryReviewAcrossRebaseService>>> | null = null;
    const origOverlapFetch = globalThis.fetch;
    globalThis.fetch = (async (input: RequestInfo | URL, init?: RequestInit) => {
      const u = typeof input === "string" ? input : input instanceof URL ? input.toString() : input.url;
      if (!injectedSecondSource && (init?.method ?? "GET") === "GET" && u.endsWith("/repos/zeronsh/zeron/pulls/74")) {
        injectedSecondSource = true;
        // Insert a newer completed review Y for the old head while carry A has already selected X,
        // and immediately start carry B which selects Y!
        await origDb
          .prepare(
            `INSERT INTO admin_pr_reviews
               (id, repo, pr_number, head_sha, base_sha, status, stage, mode, model, provider,
                score, grade, penalty, summary, findings_json, dropped_findings_json, resolved_json, steps_json,
                coverage_json, use_boat_vm, triggered_by_user_id, triggered_by_email, created_at, started_at, completed_at)
             VALUES ('rev_pr74_v9_src_Y', 'zeronsh/zeron', 74, '385cc92c11111111111111111111111111111111', 'base740000000000000000000000000000000000',
                     'completed', 'completed', 'full', 'gpt-6.2-sol', 'openai_api',
                     5, 'A+', 0, 'Source Y.', '[]', '[]', '[]', '[]',
                     '{"requestedMode":"full","effectiveMode":"full","autoEscalated":false,"escalationReasons":[],"triggeredSpecialists":[],"specialistsRun":[],"skippedSpecialists":[],"verifierRan":true}',
                     0, 'u1', 'alice@zeron.sh', ?, ?, ?)`
          )
          .bind(now - 5_000, now - 5_000, now - 4_000)
          .run();
        carryBObservedPromise = tryCarryReviewAcrossRebaseService(
          customEnv,
          actor,
          "https://admin.zeron.sh",
          { repo: "zeronsh/zeron", prNumber: 74, autoPostReviews: true },
          now + 100
        );
      }
      return origOverlapFetch(input, init);
    }) as typeof fetch;
    let carryARes: Awaited<ReturnType<typeof tryCarryReviewAcrossRebaseService>>;
    try {
      carryARes = await tryCarryReviewAcrossRebaseService(
        customEnv,
        actor,
        "https://admin.zeron.sh",
        { repo: "zeronsh/zeron", prNumber: 74, autoPostReviews: true },
        now + 95
      );
    } finally {
      globalThis.fetch = origOverlapFetch;
    }
    const carryBRes = carryBObservedPromise ? await carryBObservedPromise : null;
    expect(injectedSecondSource).toBe(true);
    expect(carryARes.carried || carryBRes?.carried).toBe(true);
    const carriedRowsV9 = await origDb
      .prepare("SELECT id FROM admin_pr_reviews WHERE repo = 'zeronsh/zeron' AND pr_number = 74 AND id LIKE 'rev_carry_%'")
      .all<{ id: string }>();
    expect(carriedRowsV9.results).toHaveLength(1);
    const ghAfterOverlapSources = (await (await fetch("https://api.github.com/__state")).json()) as {
      calls: { method: string; path: string }[];
    };
    expect(
      ghAfterOverlapSources.calls.filter((c) => c.method === "POST" && c.path === "/repos/zeronsh/zeron/pulls/74/reviews")
    ).toHaveLength(1);

    // [f_3] POST /api/prs/:owner/:repo/:number/reviews/:reviewId/cancel MUST verify review belongs to (repo, prNumber)
    // BEFORE calling the reviewer Durable Object!
    const crossPrRevId = "rev_pr42_bound_cancel_v9";
    await origDb
      .prepare(
        `INSERT INTO admin_pr_reviews
           (id, repo, pr_number, head_sha, base_sha, status, stage, mode, model, provider,
            use_boat_vm, triggered_by_user_id, triggered_by_email, created_at, started_at)
         VALUES (?, 'zeronsh/zeron', 42, 'head222222222222222222222222222222222222', 'base111111111111111111111111111111111111',
                 'running', 'analyzing', 'full', 'gpt-6.2-sol', 'openai_api', 0, 'u1', 'alice@zeron.sh', ?, ?)`
      )
      .bind(crossPrRevId, now, now)
      .run();
    let doCancelCalled = false;
    const spyReviewersEnv: Env = {
      ...customEnv,
      PR_REVIEWERS: {
        idFromName: customEnv.PR_REVIEWERS!.idFromName.bind(customEnv.PR_REVIEWERS!),
        get: (id: DurableObjectId) => {
          const stub = customEnv.PR_REVIEWERS!.get(id);
          return new Proxy(stub, {
            get(target, prop, receiver) {
              if (prop === "fetch") {
                return (...args: Parameters<DurableObjectStub["fetch"]>) => {
                  doCancelCalled = true;
                  return target.fetch(...args);
                };
              }
              return Reflect.get(target, prop, receiver);
            }
          });
        }
      } as unknown as DurableObjectNamespace
    };
    const wrongPrCancelRes = await callAdmin(
      `https://admin.zeron.sh/api/prs/zeronsh/zeron/999/reviews/${crossPrRevId}/cancel`,
      { method: "POST", headers: authHeaders() },
      spyReviewersEnv
    );
    expect(wrongPrCancelRes.status).toBe(404);
    expect(doCancelCalled).toBe(false);
    const stillRunningRow = await origDb
      .prepare("SELECT status FROM admin_pr_reviews WHERE id = ?")
      .bind(crossPrRevId)
      .first<{ status: string }>();
    expect(stillRunningRow?.status).toBe("running");

    // [f_5] Pooled ChatGPT endpoint selection MUST trust decrypted payload.authMethod over mismatched pool stats!
    const syncConnId = "chatgpt_user_u1_siwc_sync_v9";
    const sealedSiwc = await sealAdminSecret(customEnv, `chatgpt||${syncConnId}`, {
      accessToken: "sk_siwc_token_v9",
      refreshToken: "rt_siwc_v9",
      email: "siwc-v9@zeron.sh",
      accountId: "acc_siwc_v9",
      expiresAt: now + 3_600_000,
      lastRefresh: now,
      authMethod: "siwc"
    });
    await origDb.batch([
      origDb.prepare("DELETE FROM admin_connections WHERE provider = 'chatgpt'"),
      origDb.prepare("DELETE FROM admin_chatgpt_pool_stats"),
      origDb
        .prepare(
          `INSERT INTO admin_connections
             (id, scope, owner_user_id, provider, status, account_label, account_email, account_id, plan, encrypted_payload, expires_at, last_refresh_at, created_at, updated_at)
           VALUES (?, 'user', 'u1', 'chatgpt', 'connected', 'siwc-v9@zeron.sh', 'siwc-v9@zeron.sh', 'acc_siwc_v9', 'pro', ?, ?, ?, ?, ?)`
        )
        .bind(syncConnId, sealedSiwc, now + 3_600_000, now, now, now),
      // Intentionally write stale/disagreeing `codex_oauth` in pool stats to simulate legacy drift
      origDb
        .prepare(
          `INSERT INTO admin_chatgpt_pool_stats
             (connection_id, owner_user_id, owner_email, auth_method, enabled, last_used_at, use_count, error_count, rate_limited_until, updated_at)
           VALUES (?, 'u1', 'alice@zeron.sh', 'codex_oauth', 1, 0, 0, 0, 0, ?)`
        )
        .bind(syncConnId, now)
    ]);
    const poolRes = await resolveAdminLlmPool(customEnv, now);
    expect(poolRes.pool).toHaveLength(1);
    const siwcCred = poolRes.pool[0];
    expect(siwcCred?.kind).toBe("chatgpt");
    if (siwcCred?.kind === "chatgpt") {
      expect(siwcCred.authMethod).toBe("siwc");
      expect(siwcCred.apiEndpoint).toBe("https://api.openai.com/v1/responses");
    }

    // [f_6] GitHub webhook MUST reject missing secret / missing signature BEFORE reading body,
    // and enforce a 1 MiB byte cap via bounded streaming!
    let unauthBodyRead = false;
    const unauthStream = new ReadableStream<Uint8Array>(
      {
        pull(controller) {
          unauthBodyRead = true;
          controller.enqueue(new TextEncoder().encode('{"action":"opened"}'));
          controller.close();
        }
      },
      { highWaterMark: 0 }
    );
    const noSigRes = await callAdmin(
      "https://admin.zeron.sh/webhooks/github",
      { method: "POST", headers: { "content-type": "application/json" }, body: unauthStream },
      customEnv
    );
    expect(noSigRes.status).toBe(401);
    expect(unauthBodyRead).toBe(false);

    let noSecretBodyRead = false;
    const noSecretStream = new ReadableStream<Uint8Array>(
      {
        pull(controller) {
          noSecretBodyRead = true;
          controller.enqueue(new TextEncoder().encode('{"action":"opened"}'));
          controller.close();
        }
      },
      { highWaterMark: 0 }
    );
    const noSecretRes = await callAdmin(
      "https://admin.zeron.sh/webhooks/github",
      {
        method: "POST",
        headers: { "content-type": "application/json", "x-hub-signature-256": `sha256=${"a".repeat(64)}` },
        body: noSecretStream
      },
      { ...customEnv, GITHUB_WEBHOOK_SECRET: undefined }
    );
    expect(noSecretRes.status).toBe(503);
    expect(noSecretBodyRead).toBe(false);

    // Oversized streamed webhook (> 1 MiB) with well-formed signature header MUST return 413!
    let chunkIndex = 0;
    const chunkBytes = new Uint8Array(300 * 1024);
    const oversizedWebhookStream = new ReadableStream<Uint8Array>({
      pull(controller) {
        if (chunkIndex < 5) {
          chunkIndex++;
          controller.enqueue(chunkBytes);
        } else {
          controller.close();
        }
      }
    });
    const oversizedWebhookRes = await callAdmin(
      "https://admin.zeron.sh/webhooks/github",
      {
        method: "POST",
        headers: {
          "content-type": "application/json",
          "x-hub-signature-256": `sha256=${"b".repeat(64)}`
        },
        body: oversizedWebhookStream
      },
      customEnv
    );
    expect(oversizedWebhookRes.status).toBe(413);
  });

  it("hardening v10: retries single-PR sync CAS misses, keeps 503/429 ChatGPT refreshable, retries pre-dispatch carry aborts, fails loudly on carry cancel DB error, fences pre-start DO cancel, single-flights Boat cleanup, preserves confirmed review on cache failure, and deduplicates/fails webhooks", async () => {
    const now = Date.now();
    const customEnv: Env = {
      ...(env as unknown as Env),
      AUTH_MODE: "dev",
      ADMIN_TOKEN: "test-admin-token",
      ADMIN_SESSION_SECRET: "test-admin-session-secret",
      GITHUB_WEBHOOK_SECRET: "whsec_test_v10_secret",
      GITHUB_BOT_TOKEN: "ghs_bot_write_token",
      BOAT_API_KEY: "boat_key_test"
    };
    const origDb = env.ERRORS_DB;
    const actor = { userId: "u1", email: "alice@zeron.sh", name: "Alice", via: "token" as const };
    const {
      syncPullRequestsService,
      tryCarryReviewAcrossRebaseService,
      submitPrReviewService
    } = await import("../../src/admin-prs");
    const { sha256Base64Url } = await import("../../src/admin-crypto");

    // [f_1] Single-PR sync MUST retry on CAS miss (and save newer revision) rather than dropping it!
    await fetch("https://api.github.com/__reset", { method: "POST" });
    await origDb.batch([
      origDb.prepare("DELETE FROM admin_pull_requests WHERE repo = 'zeronsh/zeron' AND pr_number = 42"),
      origDb
        .prepare(
          `INSERT INTO admin_pull_requests
             (repo, pr_number, title, state, draft, author_login, head_ref, head_sha, base_ref, base_sha, additions, deletions, changed_files, html_url, created_at, updated_at, synced_at)
           VALUES ('zeronsh/zeron', 42, 'Old title', 'open', 0, 'alice', 'feat/old', 'old0000000000000000000000000000000000000', 'main', 'base111111111111111111111111111111111111', 1, 0, 1, 'https://github.com/zeronsh/zeron/pull/42', ?, ?, ?)`
        )
        .bind(now - 5000, now - 5000, now - 1000)
    ]);
    let injectedCasBump = false;
    const origCasFetch = globalThis.fetch;
    globalThis.fetch = (async (input: RequestInfo | URL, init?: RequestInit) => {
      const u = typeof input === "string" ? input : input instanceof URL ? input.toString() : input.url;
      if (!injectedCasBump && (init?.method ?? "GET") === "GET" && u.endsWith("/repos/zeronsh/zeron/pulls/42")) {
        injectedCasBump = true;
        // Concurrent sync bumps synced_at with stale rev A right before our first CAS commit!
        await origDb
          .prepare(
            "UPDATE admin_pull_requests SET head_sha = 'staleA0000000000000000000000000000000000', synced_at = ? WHERE repo = 'zeronsh/zeron' AND pr_number = 42"
          )
          .bind(now - 500)
          .run();
      }
      return origCasFetch(input, init);
    }) as typeof fetch;
    let casRetrySyncRes: Awaited<ReturnType<typeof syncPullRequestsService>>;
    try {
      casRetrySyncRes = await syncPullRequestsService(
        customEnv,
        { repos: ["zeronsh/zeron"], prNumber: 42 },
        now
      );
    } finally {
      globalThis.fetch = origCasFetch;
    }
    expect(injectedCasBump).toBe(true);
    expect(casRetrySyncRes.errors).toHaveLength(0);
    expect(casRetrySyncRes.syncedCount).toBe(1);
    const pr42AfterCasRetry = await origDb
      .prepare("SELECT head_sha FROM admin_pull_requests WHERE repo = 'zeronsh/zeron' AND pr_number = 42")
      .first<{ head_sha: string }>();
    expect(pr42AfterCasRetry?.head_sha).toBe("head222222222222222222222222222222222222");

    // [f_2] Temporary HTTP 503 on refreshStoredChatGptToken MUST keep status='connected' + apply cooldown
    // so a subsequent refresh after provider recovery succeeds automatically!
    const tempErrConnId = "chatgpt_user_u1_temp503_v10";
    const sealedTemp = await sealAdminSecret(customEnv, `chatgpt||${tempErrConnId}`, {
      accessToken: "expired_tok_v10",
      refreshToken: "rt_temp_v10",
      email: "temp503@zeron.sh",
      accountId: "acc_temp503",
      expiresAt: now - 10_000,
      lastRefresh: now - 3_600_000,
      authMethod: "codex_oauth"
    });
    await origDb.batch([
      origDb.prepare("DELETE FROM admin_connections WHERE id = ?").bind(tempErrConnId),
      origDb.prepare("DELETE FROM admin_chatgpt_pool_stats WHERE connection_id = ?").bind(tempErrConnId),
      origDb.prepare("DELETE FROM admin_refresh_locks WHERE connection_id = ?").bind(tempErrConnId),
      origDb
        .prepare(
          `INSERT INTO admin_connections
             (id, scope, owner_user_id, provider, status, account_label, account_email, account_id, plan, encrypted_payload, expires_at, last_refresh_at, created_at, updated_at)
           VALUES (?, 'user', 'u1', 'chatgpt', 'connected', 'temp503@zeron.sh', 'temp503@zeron.sh', 'acc_temp503', 'pro', ?, ?, ?, ?, ?)`
        )
        .bind(tempErrConnId, sealedTemp, now - 10_000, now - 3_600_000, now - 3_600_000, now - 10_000)
    ]);
    let refreshAttempt = 0;
    const origRefreshFetch = globalThis.fetch;
    globalThis.fetch = (async (input: RequestInfo | URL, init?: RequestInit) => {
      const u = typeof input === "string" ? input : input instanceof URL ? input.toString() : input.url;
      if (u.includes("auth.openai.com/oauth/token")) {
        refreshAttempt++;
        if (refreshAttempt === 1) {
          return new Response(JSON.stringify({ error: "temporarily_unavailable", error_description: "Upstream 503" }), {
            status: 503,
            headers: { "content-type": "application/json", "retry-after": "30" }
          });
        }
        return new Response(
          JSON.stringify({
            access_token: "fresh_recovered_tok_v10",
            refresh_token: "rt_recovered_v10",
            expires_in: 3600
          }),
          { status: 200, headers: { "content-type": "application/json" } }
        );
      }
      return origRefreshFetch(input, init);
    }) as typeof fetch;
    try {
      const firstRef = await refreshStoredChatGptToken(customEnv, now, tempErrConnId);
      expect(firstRef.ok).toBe(false);
      const after503 = await origDb
        .prepare("SELECT status, last_error FROM admin_connections WHERE id = ?")
        .bind(tempErrConnId)
        .first<{ status: string; last_error: string | null }>();
      expect(after503?.status).toBe("connected");
      expect(after503?.last_error).toContain("Upstream 503");
      const statsAfter503 = await origDb
        .prepare("SELECT rate_limited_until, last_status_code FROM admin_chatgpt_pool_stats WHERE connection_id = ?")
        .bind(tempErrConnId)
        .first<{ rate_limited_until: number; last_status_code: number | null }>();
      expect(statsAfter503?.last_status_code).toBe(503);
      expect((statsAfter503?.rate_limited_until ?? 0) > now).toBe(true);

      // Provider recovers -> next refresh succeeds automatically!
      const secondRef = await refreshStoredChatGptToken(customEnv, now + 40_000, tempErrConnId);
      expect(secondRef.ok).toBe(true);
      if (secondRef.ok) {
        expect(secondRef.payload.accessToken).toBe("fresh_recovered_tok_v10");
      }
    } finally {
      globalThis.fetch = origRefreshFetch;
    }

    // [f_3] Transient GitHub read failure inside initial beforeDispatch gate MUST leave carry in retryable
    // `carry_claim_failed` (NOT completed without posting), so retrying dispatches the GitHub review!
    await fetch("https://api.github.com/__reset", { method: "POST" });
    await fetch("https://api.github.com/__set_pr74_mode", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ mode: "rebased_identical" })
    });
    const v10CarryHash = await sha256Base64Url(
      `carry:v2:zeronsh/zeron:74:a029e9fd22222222222222222222222222222222:base749999999999999999999999999999999999`
    );
    const v10CarryId = `rev_carry_${v10CarryHash.replace(/[^A-Za-z0-9]/g, "").slice(0, 20)}`;
    await origDb.batch([
      origDb.prepare("DELETE FROM admin_pr_reviews WHERE repo = 'zeronsh/zeron' AND pr_number = 74"),
      origDb
        .prepare(
          `INSERT INTO admin_pr_reviews
             (id, repo, pr_number, head_sha, base_sha, status, stage, mode, model, provider,
              score, grade, penalty, summary, findings_json, dropped_findings_json, resolved_json, steps_json,
              coverage_json, use_boat_vm, triggered_by_user_id, triggered_by_email, created_at, started_at, completed_at)
           VALUES ('rev_pr74_v10_src', 'zeronsh/zeron', 74, '385cc92c11111111111111111111111111111111', 'base740000000000000000000000000000000000',
                   'completed', 'completed', 'full', 'gpt-6.2-sol', 'openai_api',
                   5, 'A+', 0, 'Clean v10.', '[]', '[]', '[]', '[]',
                   '{"requestedMode":"full","effectiveMode":"full","autoEscalated":false,"escalationReasons":[],"triggeredSpecialists":[],"specialistsRun":[],"skippedSpecialists":[],"verifierRan":true}',
                   0, 'u1', 'alice@zeron.sh', ?, ?, ?)`
        )
        .bind(now - 20_000, now - 20_000, now - 15_000)
    ]);
    let pr74GetCount = 0;
    const origGateFetch = globalThis.fetch;
    globalThis.fetch = (async (input: RequestInfo | URL, init?: RequestInit) => {
      const u = typeof input === "string" ? input : input instanceof URL ? input.toString() : input.url;
      if ((init?.method ?? "GET") === "GET" && u.endsWith("/repos/zeronsh/zeron/pulls/74")) {
        pr74GetCount++;
        // Call 1: initial live PR fetch; Call 2: post-sig verifyPr; Call 3: first verifyCarryRevision (pre-posting);
        // Call 4: verifyCarryDispatchAuthorized (inside initial beforeDispatch!) -> inject transient 502!
        if (pr74GetCount === 4) {
          return new Response(JSON.stringify({ message: "Bad Gateway" }), { status: 502 });
        }
      }
      return origGateFetch(input, init);
    }) as typeof fetch;
    let abortedCarryRes: Awaited<ReturnType<typeof tryCarryReviewAcrossRebaseService>>;
    try {
      abortedCarryRes = await tryCarryReviewAcrossRebaseService(
        customEnv,
        actor,
        "https://admin.zeron.sh",
        { repo: "zeronsh/zeron", prNumber: 74, autoPostReviews: true },
        now + 10
      );
    } finally {
      globalThis.fetch = origGateFetch;
    }
    expect(pr74GetCount).toBeGreaterThanOrEqual(4);
    expect(abortedCarryRes.carried).toBe(false);
    const abortedRow = await origDb
      .prepare("SELECT status, stage FROM admin_pr_reviews WHERE id = ?")
      .bind(v10CarryId)
      .first<{ status: string; stage: string }>();
    expect(abortedRow?.status).toBe("failed");
    expect(abortedRow?.stage).toBe("carry_claim_failed");
    // Now retry -> succeeds AND posts to GitHub!
    const retriedAfterGate = await tryCarryReviewAcrossRebaseService(
      customEnv,
      actor,
      "https://admin.zeron.sh",
      { repo: "zeronsh/zeron", prNumber: 74, autoPostReviews: true },
      now + 20
    );
    expect(retriedAfterGate.carried).toBe(true);
    if (retriedAfterGate.carried) {
      expect(retriedAfterGate.review.postedReviewId).toBeTruthy();
    }

    // [f_4] Carry cancellation MUST return HTTP 503 if D1 update fails instead of returning { ok: true }!
    const failCancelCarryId = "rev_carry_cancel_db_fail_v10";
    await origDb
      .prepare(
        `INSERT INTO admin_pr_reviews
           (id, repo, pr_number, head_sha, base_sha, status, stage, mode, model, provider,
            use_boat_vm, triggered_by_user_id, triggered_by_email, created_at, started_at)
         VALUES (?, 'zeronsh/zeron', 74, 'a029e9fd22222222222222222222222222222222', 'base749999999999999999999999999999999999',
                 'running', 'carry_claim:activeOwner', 'full', 'gpt-6.2-sol', 'openai_api', 0, 'u1', 'alice@zeron.sh', ?, ?)`
      )
      .bind(failCancelCarryId, now, now)
      .run();
    const failCancelDb = new Proxy(origDb, {
      get(target, prop, receiver) {
        if (prop === "prepare") {
          return (sql: string) => {
            const stmt = target.prepare(sql);
            if (sql.includes("SET status = 'canceled'")) {
              return new Proxy(stmt, {
                get(sTarget, sProp, sReceiver) {
                  if (sProp === "bind") {
                    return (...args: unknown[]) => {
                      const bound = sTarget.bind(...args);
                      return new Proxy(bound, {
                        get(bTarget, bProp, bReceiver) {
                          if (bProp === "run") {
                            return async () => {
                              throw new Error("D1_CANCEL_OUTAGE");
                            };
                          }
                          return Reflect.get(bTarget, bProp, bReceiver);
                        }
                      });
                    };
                  }
                  return Reflect.get(sTarget, sProp, sReceiver);
                }
              });
            }
            return stmt;
          };
        }
        return Reflect.get(target, prop, receiver);
      }
    });
    const failedCancelRes = await callAdmin(
      `https://admin.zeron.sh/api/prs/zeronsh/zeron/74/reviews/${failCancelCarryId}/cancel`,
      { method: "POST", headers: authHeaders() },
      { ...customEnv, ERRORS_DB: failCancelDb }
    );
    expect(failedCancelRes.status).toBe(503);

    // [f_5] Canceling a queued review BEFORE DO /start initializes MUST persist a pre-start tombstone
    // so the subsequent /start immediately returns canceled and NEVER schedules an alarm!
    const preStartRevId = "rev_pre_start_cancel_v10";
    await origDb
      .prepare(
        `INSERT INTO admin_pr_reviews
           (id, repo, pr_number, head_sha, base_sha, status, stage, mode, model, provider,
            use_boat_vm, triggered_by_user_id, triggered_by_email, created_at)
         VALUES (?, 'zeronsh/zeron', 42, '', '', 'queued', 'queued', 'full', 'gpt-6.2-sol', 'openai_api', 0, 'u1', 'alice@zeron.sh', ?)`
      )
      .bind(preStartRevId, now)
      .run();
    const preCancelHttp = await callAdmin(
      `https://admin.zeron.sh/api/prs/zeronsh/zeron/42/reviews/${preStartRevId}/cancel`,
      { method: "POST", headers: authHeaders() },
      customEnv
    );
    expect(preCancelHttp.status).toBe(200);
    const preStartStub = customEnv.PR_REVIEWERS!.get(customEnv.PR_REVIEWERS!.idFromName(`rev/${preStartRevId}`));
    const lateStartRes = await preStartStub.fetch("https://pr-reviewer.internal/start", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({
        reviewId: preStartRevId,
        repo: "zeronsh/zeron",
        prNumber: 42,
        mode: "full",
        model: "gpt-6.2-sol",
        reasoningEffort: "medium",
        enableSpecialists: false,
        useBoatVm: false,
        boatMachine: "default",
        autoPostReviews: false,
        triggeredByUserId: "u1",
        triggeredByEmail: "alice@zeron.sh",
        adminOrigin: "https://admin.zeron.sh"
      })
    });
    expect(lateStartRes.status).toBe(200);
    const lateStartJson = (await lateStartRes.json()) as { state: { status: string; canceled: boolean } };
    expect(lateStartJson.state.status).toBe("canceled");
    expect(lateStartJson.state.canceled).toBe(true);
    await runInDurableObject(preStartStub, async (_instance, state) => {
      expect(await state.storage.getAlarm()).toBeNull();
    });

    // [f_10] submitPrReviewService MUST still return { ok: true, githubReviewId } when local D1 cache batch throws!
    await fetch("https://api.github.com/__reset", { method: "POST" });
    const failReviewCacheDb = new Proxy(origDb, {
      get(target, prop, receiver) {
        if (prop === "batch") {
          return async () => {
            throw new Error("D1_CACHE_OUTAGE");
          };
        }
        return Reflect.get(target, prop, receiver);
      }
    });
    const reviewWithCacheFail = await submitPrReviewService(
      { ...customEnv, ERRORS_DB: failReviewCacheDb },
      actor,
      "https://admin.zeron.sh",
      { repo: "zeronsh/zeron", prNumber: 42, event: "COMMENT", body: "Published despite cache outage", postAs: "bot" },
      now + 30
    );
    expect(reviewWithCacheFail.ok).toBe(true);
    if (reviewWithCacheFail.ok) {
      expect(reviewWithCacheFail.githubReviewId).toBeGreaterThan(0);
      expect(reviewWithCacheFail.cacheWarning).toBeTruthy();
    }

    // [f_9 & f_11] GitHub webhook MUST deduplicate repeated signed deliveries by body digest, rate-limit per PR,
    // AND return 502 (not 200) when sync fails while releasing locks so legitimate redelivery succeeds!
    const { saveAdminSettings } = await import("../../src/admin-settings");
    await origDb.prepare("DELETE FROM admin_refresh_locks WHERE connection_id LIKE 'gh_wh_%'").run();
    await saveAdminSettings(customEnv, { syncedRepos: ["zeronsh/zeron"] }, actor);
    const signWebhook = async (payloadStr: string): Promise<string> => {
      const k = await crypto.subtle.importKey(
        "raw",
        new TextEncoder().encode("whsec_test_v10_secret"),
        { name: "HMAC", hash: "SHA-256" },
        false,
        ["sign"]
      );
      const sig = await crypto.subtle.sign("HMAC", k, new TextEncoder().encode(payloadStr));
      return (
        "sha256=" +
        Array.from(new Uint8Array(sig), (b) => b.toString(16).padStart(2, "0")).join("")
      );
    };
    const whBody1 = JSON.stringify({
      action: "synchronize",
      repository: { full_name: "zeronsh/zeron" },
      pull_request: { number: 42 }
    });
    const whSig1 = await signWebhook(whBody1);

    // 1. Failed sync returns 502 and does NOT record the digest or cooldown so redelivery succeeds!
    await fetch("https://api.github.com/__reset", { method: "POST" });
    await fetch("https://api.github.com/__fail_next_pr42", { method: "POST" });
    const failedWhRes = await callAdmin(
      "https://admin.zeron.sh/webhooks/github",
      {
        method: "POST",
        headers: {
          "content-type": "application/json",
          "x-github-event": "pull_request",
          "x-hub-signature-256": whSig1
        },
        body: whBody1
      },
      customEnv,
      now + 50
    );
    expect(failedWhRes.status).toBe(502);

    // 2. Redelivery with working bot token succeeds with 200 and hits GitHub once
    await fetch("https://api.github.com/__reset", { method: "POST" });
    const okWhRes = await callAdmin(
      "https://admin.zeron.sh/webhooks/github",
      {
        method: "POST",
        headers: {
          "content-type": "application/json",
          "x-github-event": "pull_request",
          "x-hub-signature-256": whSig1
        },
        body: whBody1
      },
      customEnv,
      now + 60
    );
    expect(okWhRes.status).toBe(200);
    const ghCallsAfterWh1 = ((await (await fetch("https://api.github.com/__state")).json()) as { calls: unknown[] }).calls.length;
    expect(ghCallsAfterWh1).toBeGreaterThan(0);

    // 3. Replaying the exact same signed delivery is atomically deduplicated with ZERO extra GitHub calls!
    const replayWhRes = await callAdmin(
      "https://admin.zeron.sh/webhooks/github",
      {
        method: "POST",
        headers: {
          "content-type": "application/json",
          "x-github-event": "pull_request",
          "x-hub-signature-256": whSig1
        },
        body: whBody1
      },
      customEnv,
      now + 65
    );
    expect(replayWhRes.status).toBe(200);
    expect(((await replayWhRes.json()) as { deduplicated?: boolean }).deduplicated).toBe(true);
    const ghCallsAfterReplay = ((await (await fetch("https://api.github.com/__state")).json()) as { calls: unknown[] }).calls.length;
    expect(ghCallsAfterReplay).toBe(ghCallsAfterWh1);

    // 4. A different signed delivery for the same PR within the 10s per-PR cooldown returns 202 (coalesced)
    //    and durably schedules a trailing sync alarm instead of dropping the update!
    const whBody2 = JSON.stringify({
      action: "edited",
      repository: { full_name: "zeronsh/zeron" },
      pull_request: { number: 42 }
    });
    const whSig2 = await signWebhook(whBody2);
    const coalescedWhRes = await callAdmin(
      "https://admin.zeron.sh/webhooks/github",
      {
        method: "POST",
        headers: {
          "content-type": "application/json",
          "x-github-event": "pull_request",
          "x-hub-signature-256": whSig2
        },
        body: whBody2
      },
      customEnv,
      now + 70
    );
    expect(coalescedWhRes.status).toBe(202);
    const coalescedJson = (await coalescedWhRes.json()) as { ok: boolean; coalesced?: boolean; scheduledAt?: number };
    expect(coalescedJson.ok).toBe(true);
    expect(coalescedJson.coalesced).toBe(true);
    expect(coalescedJson.scheduledAt).toBeGreaterThan(0);

    // Firing the trailing webhook DO alarm executes the coalesced sync cleanly!
    const whStub = customEnv.PR_REVIEWERS!.get(customEnv.PR_REVIEWERS!.idFromName("wh-sync/zeronsh/zeron/42"));
    await runDurableObjectAlarm(whStub);
    const ghCallsAfterTrailing = ((await (await fetch("https://api.github.com/__state")).json()) as { calls: unknown[] }).calls.length;
    expect(ghCallsAfterTrailing).toBeGreaterThan(ghCallsAfterReplay);
  });

  it("hardening v11: preserves canonical repo keys, protects comment refresh from metadata-only syncs, honors ChatGPT cooldown & error-only waiters, checks base SHA on REQUEST_CHANGES, preserves newer posting tuples on DO replay, reconciles ambiguous DO /start, arms pre-start cancel alarm, and chunks >2MB SQLite checkpoints", async () => {
    const now = Date.now();
    const customEnv: Env = {
      ...(env as unknown as Env),
      AUTH_MODE: "dev",
      ADMIN_TOKEN: "test-admin-token",
      ADMIN_SESSION_SECRET: "test-admin-session-secret",
      GITHUB_WEBHOOK_SECRET: "whsec_test_v11_secret",
      GITHUB_BOT_TOKEN: "ghs_bot_write_token",
      BOAT_API_KEY: "boat_key_test"
    };
    const origDb = env.ERRORS_DB;
    const actor = { userId: "u1", email: "alice@zeron.sh", name: "Alice", via: "token" as const };
    const {
      syncPullRequestsService,
      triggerPrReviewService,
      submitPrReviewService
    } = await import("../../src/admin-prs");

    // [f_10] Canonical repository key: syncing mixed-case "ZeronSH/Zeron" MUST write to canonical "zeronsh/zeron"
    // rather than splitting one GitHub PR into two D1 rows!
    await fetch("https://api.github.com/__reset", { method: "POST" });
    await origDb.prepare("DELETE FROM admin_pull_requests WHERE LOWER(repo) = 'zeronsh/zeron' AND pr_number = 42").run();
    const mixedCaseSync = await syncPullRequestsService(
      customEnv,
      { repos: ["ZeronSH/Zeron"], prNumber: 42 },
      now
    );
    expect(mixedCaseSync.errors).toHaveLength(0);
    expect(mixedCaseSync.syncedRepos).toEqual(["zeronsh/zeron"]);
    const rowsByPr42 = await origDb
      .prepare("SELECT repo FROM admin_pull_requests WHERE LOWER(repo) = 'zeronsh/zeron' AND pr_number = 42")
      .all<{ repo: string }>();
    expect(rowsByPr42.results).toHaveLength(1);
    expect(rowsByPr42.results[0]?.repo).toBe("zeronsh/zeron");

    // [f_5] Metadata-only repo sync advancing admin_pull_requests.synced_at MUST NOT discard an in-flight
    // single-PR comment refresh!
    await origDb.prepare("DELETE FROM admin_pr_comments WHERE repo = 'zeronsh/zeron' AND pr_number = 42").run();
    await origDb
      .prepare(
        `INSERT INTO admin_pr_comments
           (id, repo, pr_number, github_comment_id, kind, author_login, author_avatar, body, html_url, posted_via_admin, created_at, updated_at)
         VALUES ('gh_issue_deleted_stale', 'zeronsh/zeron', 42, 888001, 'issue', 'alice', NULL, 'Deleted upstream', 'https://github.com/zeronsh/zeron/pull/42#issuecomment-888001', 0, ?, ?)`
      )
      .bind(now - 5000, now - 5000)
      .run();
    let injectedMetaOnlyBump = false;
    const origMetaFetch = globalThis.fetch;
    globalThis.fetch = (async (input: RequestInfo | URL, init?: RequestInit) => {
      const u = typeof input === "string" ? input : input instanceof URL ? input.toString() : input.url;
      if (!injectedMetaOnlyBump && u.includes("/repos/zeronsh/zeron/issues/42/comments")) {
        injectedMetaOnlyBump = true;
        // Metadata-only repo sync bumps admin_pull_requests.synced_at ONLY (NOT pr_comment_gen)
        await origDb
          .prepare("UPDATE admin_pull_requests SET synced_at = synced_at + 500 WHERE repo = 'zeronsh/zeron' AND pr_number = 42")
          .run();
      }
      return origMetaFetch(input, init);
    }) as typeof fetch;
    try {
      const res = await syncPullRequestsService(customEnv, { repos: ["zeronsh/zeron"], prNumber: 42 }, now + 10);
      expect(res.errors).toHaveLength(0);
    } finally {
      globalThis.fetch = origMetaFetch;
    }
    expect(injectedMetaOnlyBump).toBe(true);
    const prunedAfterMetaBump = await origDb
      .prepare("SELECT id FROM admin_pr_comments WHERE id = 'gh_issue_deleted_stale'")
      .first<{ id: string }>();
    expect(prunedAfterMetaBump).toBeNull();

    // [f_3 & f_4] Pool resolver MUST honor cooldown before refreshing expiring accounts, AND a waiting
    // refreshStoredChatGptToken caller MUST NOT treat an error-only updated_at bump as a successful refresh!
    const coolConnId = "chatgpt_user_u1_cool_v11";
    const sealedExpiredCool = await sealAdminSecret(customEnv, `chatgpt||${coolConnId}`, {
      accessToken: "expired_cool_tok",
      refreshToken: "rt_cool_v11",
      email: "cool-v11@zeron.sh",
      accountId: "acc_cool_v11",
      expiresAt: now - 5_000,
      lastRefresh: now - 3_600_000,
      authMethod: "codex_oauth"
    });
    await origDb.batch([
      origDb.prepare("DELETE FROM admin_connections WHERE provider = 'chatgpt'"),
      origDb.prepare("DELETE FROM admin_chatgpt_pool_stats"),
      origDb.prepare("DELETE FROM admin_refresh_locks WHERE connection_id = ?").bind(coolConnId),
      origDb
        .prepare(
          `INSERT INTO admin_connections
             (id, scope, owner_user_id, provider, status, account_label, account_email, account_id, plan, encrypted_payload, expires_at, last_refresh_at, created_at, updated_at)
           VALUES (?, 'user', 'u1', 'chatgpt', 'connected', 'cool-v11@zeron.sh', 'cool-v11@zeron.sh', 'acc_cool_v11', 'pro', ?, ?, ?, ?, ?)`
        )
        .bind(coolConnId, sealedExpiredCool, now - 5_000, now - 3_600_000, now - 3_600_000, now - 5_000),
      origDb
        .prepare(
          `INSERT INTO admin_chatgpt_pool_stats
             (connection_id, owner_user_id, owner_email, auth_method, enabled, last_used_at, use_count, error_count, rate_limited_until, last_status_code, updated_at)
           VALUES (?, 'u1', 'alice@zeron.sh', 'codex_oauth', 1, ?, 0, 1, ?, 429, ?)`
        )
        .bind(coolConnId, now, now + 60_000, now)
    ]);
    let refreshTokenCallsDuringCooldown = 0;
    const origCoolFetch = globalThis.fetch;
    globalThis.fetch = (async (input: RequestInfo | URL, init?: RequestInit) => {
      const u = typeof input === "string" ? input : input instanceof URL ? input.toString() : input.url;
      if (u.includes("auth.openai.com/oauth/token")) {
        refreshTokenCallsDuringCooldown++;
        return new Response(JSON.stringify({ error: "temporarily_unavailable", error_description: "503 transient" }), {
          status: 503,
          headers: { "content-type": "application/json" }
        });
      }
      return origCoolFetch(input, init);
    }) as typeof fetch;
    try {
      const poolDuringCooldown = await resolveAdminLlmPool(customEnv, now);
      expect(refreshTokenCallsDuringCooldown).toBe(0);
      expect(poolDuringCooldown.pool).toHaveLength(0);

      // [f_4] Two concurrent refreshes hitting 503: waiter MUST receive ok:false (NOT ok:true with expired token)!
      const [refA, refB] = await Promise.all([
        refreshStoredChatGptToken(customEnv, now + 70_000, coolConnId, { waitPollMs: 15, waitMaxAttempts: 20 }),
        refreshStoredChatGptToken(customEnv, now + 70_000, coolConnId, { waitPollMs: 15, waitMaxAttempts: 20 })
      ]);
      expect(refA.ok).toBe(false);
      expect(refB.ok).toBe(false);
    } finally {
      globalThis.fetch = origCoolFetch;
    }

    // [f_7] Saved REQUEST_CHANGES review MUST verify BOTH head AND base SHA (rejecting base-only retarget with 409)!
    await fetch("https://api.github.com/__reset", { method: "POST" });
    const reqChangesRevId = "rev_pr42_base_retarget_v11";
    await origDb
      .prepare(
        `INSERT INTO admin_pr_reviews
           (id, repo, pr_number, head_sha, base_sha, status, stage, mode, model, provider,
            score, grade, penalty, summary, findings_json, dropped_findings_json, resolved_json, steps_json,
            coverage_json, use_boat_vm, triggered_by_user_id, triggered_by_email, created_at, started_at, completed_at)
         VALUES (?, 'zeronsh/zeron', 42, 'head222222222222222222222222222222222222', 'old_base_different_00000000000000000000',
                 'completed', 'completed', 'full', 'gpt-6.2-sol', 'openai_api',
                 2, 'D', 3.0, 'Found P0.', '[]', '[]', '[]', '[]',
                 '{"requestedMode":"full","effectiveMode":"full","autoEscalated":false,"escalationReasons":[],"triggeredSpecialists":[],"specialistsRun":[],"skippedSpecialists":[],"verifierRan":true}',
                 0, 'u1', 'alice@zeron.sh', ?, ?, ?)`
      )
      .bind(reqChangesRevId, now - 5000, now - 5000, now - 4000)
      .run();
    const staleBaseReqChanges = await submitPrReviewService(
      customEnv,
      actor,
      "https://admin.zeron.sh",
      { repo: "zeronsh/zeron", prNumber: 42, event: "REQUEST_CHANGES", reviewId: reqChangesRevId, body: "Blocking changes", postAs: "bot" },
      now
    );
    expect(staleBaseReqChanges.ok).toBe(false);
    if (!staleBaseReqChanges.ok) {
      expect(staleBaseReqChanges.status).toBe(409);
    }

    // [f_6] Cleanup-driven DO terminal D1 replay MUST NOT overwrite a newer manual posting tuple in D1!
    const tupleRevId = "rev_posting_tuple_v11";
    await origDb
      .prepare(
        `INSERT INTO admin_pr_reviews
           (id, repo, pr_number, head_sha, base_sha, status, stage, mode, model, provider,
            use_boat_vm, boat_vm_status, posted_to_github_at, posted_review_id, posted_by,
            triggered_by_user_id, triggered_by_email, created_at, started_at, completed_at)
         VALUES (?, 'zeronsh/zeron', 42, 'head222222222222222222222222222222222222', 'base111111111111111111111111111111111111',
                 'completed', 'completed', 'full', 'gpt-6.2-sol', 'openai_api',
                 1, 'cleanup_pending', ?, '999002', '@alice',
                 'u1', 'alice@zeron.sh', ?, ?, ?)`
      )
      .bind(tupleRevId, now + 500, now - 10_000, now - 10_000, now - 1000)
      .run();
    const tupleStub = customEnv.PR_REVIEWERS!.get(customEnv.PR_REVIEWERS!.idFromName(`rev/${tupleRevId}`));
    await runInDurableObject(tupleStub, async (instance) => {
      const doObj = instance as unknown as {
        writeSqlJson(id: string, value: unknown, ts?: number): void;
        flushPendingTerminalD1(): Promise<boolean>;
      };
      doObj.writeSqlJson(
        "current",
        {
          reviewId: tupleRevId,
          repo: "zeronsh/zeron",
          prNumber: 42,
          headSha: "head222222222222222222222222222222222222",
          baseSha: "base111111111111111111111111111111111111",
          status: "completed",
          stage: "completed",
          mode: "full",
          focus: null,
          model: "gpt-6.2-sol",
          provider: "openai_api",
          riskTier: "low",
          specialists: [],
          coverage: null,
          diffPatchId: null,
          commitPatchIds: [],
          carriedFromReviewId: null,
          carriedFromHeadSha: null,
          useBoatVm: true,
          boatSandboxId: null,
          boatVmStatus: "cleaned",
          boatLogs: [],
          summary: "Cleaned.",
          prImpact: "low",
          score: 5,
          grade: "A+",
          penalty: 0,
          findings: [],
          droppedFindings: [],
          resolved: [],
          steps: [],
          usage: { inputTokens: 10, cachedInputTokens: 0, outputTokens: 10, reasoningTokens: 0, totalTokens: 20, llmCalls: 1, estimatedCostUsd: 0 },
          errorMessage: null,
          postedToGithubAt: now - 1000, // OLDER auto-post tuple!
          postedReviewId: "777001",
          postedBy: "zeronsh[bot]",
          startedAt: now - 10_000,
          completedAt: now - 1000,
          lastHeartbeatAt: now,
          canceled: false
        },
        now
      );
      doObj.writeSqlJson("pending_d1_sync", { attempts: 0, generation: 1 }, now);
      await doObj.flushPendingTerminalD1();
    });
    const tupleAfterReplay = await origDb
      .prepare("SELECT boat_vm_status, posted_review_id, posted_by, posted_to_github_at FROM admin_pr_reviews WHERE id = ?")
      .bind(tupleRevId)
      .first<{ boat_vm_status: string; posted_review_id: string | null; posted_by: string | null; posted_to_github_at: number | null }>();
    expect(tupleAfterReplay?.boat_vm_status).toBe("cleaned");
    expect(tupleAfterReplay?.posted_review_id).toBe("999002");
    expect(tupleAfterReplay?.posted_by).toBe("@alice");
    expect(tupleAfterReplay?.posted_to_github_at).toBe(now + 500);

    // [f_9] Ambiguous /start transport failure AFTER DO accepted /start MUST reconcile against the same DO
    // and return { ok: true, review } instead of marking failed and launching a duplicate review!
    const ambigKey = "idem-ambig-start-v11";
    let droppedFirstStartResp = false;
    const ambigEnv: Env = {
      ...customEnv,
      PR_REVIEWERS: {
        idFromName: customEnv.PR_REVIEWERS!.idFromName.bind(customEnv.PR_REVIEWERS!),
        get: (id: DurableObjectId) => {
          const realStub = customEnv.PR_REVIEWERS!.get(id);
          return new Proxy(realStub, {
            get(target, prop, receiver) {
              if (prop === "fetch") {
                return async (input: RequestInfo | URL, init?: RequestInit) => {
                  const u = typeof input === "string" ? input : input instanceof URL ? input.toString() : input.url;
                  const resp = await target.fetch(input, init);
                  if (!droppedFirstStartResp && u.endsWith("/start")) {
                    droppedFirstStartResp = true;
                    throw new Error("SIMULATED_DROPPED_START_RESPONSE");
                  }
                  return resp;
                };
              }
              return Reflect.get(target, prop, receiver);
            }
          });
        }
      } as unknown as DurableObjectNamespace
    };
    const ambigTriggerRes = await triggerPrReviewService(
      ambigEnv,
      actor,
      "https://admin.zeron.sh",
      { repo: "zeronsh/zeron", prNumber: 42, force: true, idempotencyKey: ambigKey, useBoatVm: false, autoPostReviews: false },
      now + 100
    );
    expect(droppedFirstStartResp).toBe(true);
    expect(ambigTriggerRes.ok).toBe(true);
    if (ambigTriggerRes.ok) {
      expect(ambigTriggerRes.review.status).not.toBe("failed");
      // Cancel cleanly so no lingering alarm interferes
      await customEnv.PR_REVIEWERS!.get(customEnv.PR_REVIEWERS!.idFromName(`rev/${ambigTriggerRes.review.id}`)).fetch(
        "https://pr-reviewer.internal/cancel",
        { method: "POST" }
      );
    }

    // [f_2] Pre-start canceled review /start MUST arm the terminal retry alarm when D1 flush fails!
    const preCancelAlarmId = "rev_pre_cancel_alarm_v11";
    const preCancelAlarmStub = customEnv.PR_REVIEWERS!.get(
      customEnv.PR_REVIEWERS!.idFromName(`rev/${preCancelAlarmId}`)
    );
    await preCancelAlarmStub.fetch("https://pr-reviewer.internal/cancel", { method: "POST" });
    await runInDurableObject(preCancelAlarmStub, async (instance, state) => {
      const doObj = instance as unknown as { env: Env };
      const origDoDb = doObj.env.ERRORS_DB;
      doObj.env.ERRORS_DB = {
        prepare: () => ({ bind: () => ({ run: async () => { throw new Error("D1_OUTAGE"); } }) }),
        batch: async () => {
          throw new Error("D1_OUTAGE");
        }
      } as unknown as D1Database;
      try {
        const res = await instance.fetch(
          new Request("https://pr-reviewer.internal/start", {
            method: "POST",
            headers: { "content-type": "application/json" },
            body: JSON.stringify({
              reviewId: preCancelAlarmId,
              repo: "zeronsh/zeron",
              prNumber: 42,
              mode: "full",
              model: "gpt-6.2-sol",
              reasoningEffort: "medium",
              enableSpecialists: false,
              useBoatVm: false,
              boatMachine: "default",
              autoPostReviews: false,
              triggeredByUserId: "u1",
              triggeredByEmail: "alice@zeron.sh",
              adminOrigin: "https://admin.zeron.sh"
            })
          })
        );
        expect(res.status).toBe(200);
        const alarm = await state.storage.getAlarm();
        expect(alarm).not.toBeNull();
      } finally {
        doObj.env.ERRORS_DB = origDoDb;
        await state.storage.deleteAlarm();
      }
    });

    // [f_8] Large ReviewCheckpoint (> 2.5 MB of aggregate patch text) MUST save & reload cleanly across
    // bounded SQLite chunk rows without hitting workerd's ~2 MB single-row limit!
    const bigCpStub = customEnv.PR_REVIEWERS!.get(customEnv.PR_REVIEWERS!.idFromName("rev/rev_big_checkpoint_v11"));
    await runInDurableObject(bigCpStub, async (instance) => {
      const doObj = instance as unknown as {
        saveCheckpoint(cp: Record<string, unknown>): void;
        loadCheckpoint(): { files?: { filename: string; patch: string }[] } | null;
        clearCheckpoint(): void;
      };
      const hugeFiles = Array.from({ length: 30 }, (_, i) => ({
        filename: `src/large_module_${i}.ts`,
        status: "modified",
        additions: 2000,
        deletions: 0,
        changes: 2000,
        patch: `@@ -1,1 +1,2000 @@\n+${"x".repeat(90_000)}_${i}`
      }));
      const totalChars = JSON.stringify(hugeFiles).length;
      expect(totalChars).toBeGreaterThan(2_500_000);
      doObj.saveCheckpoint({
        nextStage: "analyzing",
        stageAttempts: {},
        activeSandboxId: null,
        egressSandboxId: null,
        boatCheckedOut: false,
        boatUsedByAgent: false,
        preferBoatEgress: false,
        files: hugeFiles
      });
      const reloaded = doObj.loadCheckpoint();
      expect(reloaded?.files).toHaveLength(30);
      expect(reloaded?.files?.[29]?.filename).toBe("src/large_module_29.ts");
      expect(reloaded?.files?.[29]?.patch.endsWith("_29")).toBe(true);
      doObj.clearCheckpoint();
      expect(doObj.loadCheckpoint()).toBeNull();
    });
  });

  it("hardening v12: matches both SHAs on active reuse, preserves Unicode across chunk boundaries, uses DO pending generation for webhook alarms, claims non-forced starts atomically, keeps initialized review IDs immutable, repairs deduplicated alarms, reconciles retried start drops, keeps webhook work pending through outages, and honors cleanup backoff on status reads", async () => {
    const now = Date.now();
    const customEnv: Env = {
      ...(env as unknown as Env),
      AUTH_MODE: "dev",
      ADMIN_TOKEN: "test-admin-token",
      ADMIN_SESSION_SECRET: "test-admin-session-secret",
      GITHUB_WEBHOOK_SECRET: "whsec_test_v12_secret",
      GITHUB_BOT_TOKEN: "ghs_bot_write_token",
      BOAT_API_KEY: "boat_key_test"
    };
    const origDb = env.ERRORS_DB;
    const actor = { userId: "u1", email: "alice@zeron.sh", name: "Alice", via: "token" as const };
    const { triggerPrReviewService } = await import("../../src/admin-prs");
    const { saveAdminSettings } = await import("../../src/admin-settings");

    // [f_4] Supplementary Unicode character (🚀 = U+1F680) straddling the exact 512 KiB SQLite chunk boundary
    // MUST round-trip identically without becoming U+FFFD replacement characters!
    const uniStub = customEnv.PR_REVIEWERS!.get(customEnv.PR_REVIEWERS!.idFromName("rev/rev_unicode_chunk_v12"));
    await runInDurableObject(uniStub, async (instance) => {
      const doObj = instance as unknown as {
        saveCheckpoint(cp: Record<string, unknown>): void;
        loadCheckpoint(): { files?: { filename: string; patch: string }[] } | null;
        clearCheckpoint(): void;
      };
      const baseCp = {
        nextStage: "analyzing",
        stageAttempts: {},
        activeSandboxId: null,
        egressSandboxId: null,
        boatCheckedOut: false,
        boatUsedByAgent: false,
        preferBoatEgress: false,
        files: [{ filename: "src/unicode.ts", status: "modified", additions: 1, deletions: 0, changes: 1, patch: "" }]
      };
      const prefixLen = JSON.stringify(baseCp).indexOf('"patch":""') + '"patch":"'.length;
      const boundary = 512 * 1024;
      const padLen = boundary - prefixLen - 1; // Places high surrogate of 🚀 at boundary - 1, low surrogate at boundary!
      const rocketPatch = `${"a".repeat(padLen)}🚀${"b".repeat(1000)}`;
      baseCp.files[0]!.patch = rocketPatch;
      const serialized = JSON.stringify(baseCp);
      expect(serialized.charCodeAt(boundary - 1)).toBe(0xd83d);
      expect(serialized.charCodeAt(boundary)).toBe(0xde80);

      doObj.saveCheckpoint(baseCp);
      const loaded = doObj.loadCheckpoint();
      expect(loaded?.files?.[0]?.patch).toBe(rocketPatch);
      expect(loaded?.files?.[0]?.patch.includes("\uFFFD")).toBe(false);
      doObj.clearCheckpoint();
    });

    // [f_1] Active-run reuse MUST check BOTH headSha AND baseSha (a base-only retarget MUST launch a new review)!
    await fetch("https://api.github.com/__reset", { method: "POST" });
    await origDb.batch([
      origDb.prepare("DELETE FROM admin_pr_reviews WHERE repo = 'zeronsh/zeron' AND pr_number = 42"),
      origDb.prepare("DELETE FROM admin_refresh_locks WHERE connection_id LIKE 'review_start:%'"),
      origDb
        .prepare(
          `INSERT INTO admin_pull_requests
             (repo, pr_number, title, state, draft, author_login, head_ref, head_sha, base_ref, base_sha, additions, deletions, changed_files, html_url, created_at, updated_at, synced_at)
           VALUES ('zeronsh/zeron', 42, 'PR 42', 'open', 0, 'alice', 'feat/auth', 'head222222222222222222222222222222222222', 'main', 'base_new_B2_0000000000000000000000000000', 10, 2, 2, 'https://github.com/zeronsh/zeron/pull/42', ?, ?, ?)
           ON CONFLICT(repo, pr_number) DO UPDATE SET head_sha = excluded.head_sha, base_sha = excluded.base_sha`
        )
        .bind(now, now, now),
      origDb
        .prepare(
          `INSERT INTO admin_pr_reviews
             (id, repo, pr_number, head_sha, base_sha, status, stage, mode, model, provider,
              use_boat_vm, triggered_by_user_id, triggered_by_email, created_at, started_at)
           VALUES ('rev_active_old_base_B1', 'zeronsh/zeron', 42, 'head222222222222222222222222222222222222', 'base_old_B1_0000000000000000000000000000',
                   'running', 'analyzing', 'full', 'gpt-6.2-sol', 'openai_api', 0, 'u1', 'alice@zeron.sh', ?, ?)`
        )
        .bind(now - 2000, now - 2000)
    ]);
    const newBaseTrigger = await triggerPrReviewService(
      customEnv,
      actor,
      "https://admin.zeron.sh",
      { repo: "zeronsh/zeron", prNumber: 42, useBoatVm: false, autoPostReviews: false },
      now + 10
    );
    expect(newBaseTrigger.ok).toBe(true);
    if (newBaseTrigger.ok) {
      expect(newBaseTrigger.review.id).not.toBe("rev_active_old_base_B1");
      await customEnv.PR_REVIEWERS!.get(customEnv.PR_REVIEWERS!.idFromName(`rev/${newBaseTrigger.review.id}`)).fetch(
        "https://pr-reviewer.internal/cancel",
        { method: "POST" }
      );
    }

    // [f_6] Two concurrent non-forced triggers without idempotencyKey on the SAME (head, base) MUST atomically
    // claim ONE active review and return the exact same review ID!
    await origDb.batch([
      origDb.prepare("DELETE FROM admin_pr_reviews WHERE repo = 'zeronsh/zeron' AND pr_number = 42"),
      origDb.prepare("DELETE FROM admin_refresh_locks WHERE connection_id LIKE 'review_start:%'")
    ]);
    const [raceRevA, raceRevB] = await Promise.all([
      triggerPrReviewService(
        customEnv,
        actor,
        "https://admin.zeron.sh",
        { repo: "zeronsh/zeron", prNumber: 42, useBoatVm: false, autoPostReviews: false },
        now + 20
      ),
      triggerPrReviewService(
        customEnv,
        actor,
        "https://admin.zeron.sh",
        { repo: "zeronsh/zeron", prNumber: 42, useBoatVm: false, autoPostReviews: false },
        now + 20
      )
    ]);
    expect(raceRevA.ok).toBe(true);
    expect(raceRevB.ok).toBe(true);
    if (raceRevA.ok && raceRevB.ok) {
      expect(raceRevA.review.id).toBe(raceRevB.review.id);
      await customEnv.PR_REVIEWERS!.get(customEnv.PR_REVIEWERS!.idFromName(`rev/${raceRevA.review.id}`)).fetch(
        "https://pr-reviewer.internal/cancel",
        { method: "POST" }
      );
    }
    const createdRaceRows = await origDb
      .prepare("SELECT id FROM admin_pr_reviews WHERE repo = 'zeronsh/zeron' AND pr_number = 42")
      .all<{ id: string }>();
    expect(createdRaceRows.results).toHaveLength(1);

    // [f_7] Reusing a review ID after failure MUST return the existing failed state and NEVER clear pending_cleanup!
    const immutId = "rev_immutable_failed_v12";
    const immutStub = customEnv.PR_REVIEWERS!.get(customEnv.PR_REVIEWERS!.idFromName(`rev/${immutId}`));
    await runInDurableObject(immutStub, async (instance) => {
      const doObj = instance as unknown as {
        writeSqlJson(id: string, value: unknown, ts?: number): void;
      };
      doObj.writeSqlJson(
        "current",
        {
          reviewId: immutId,
          repo: "zeronsh/zeron",
          prNumber: 42,
          headSha: "head222222222222222222222222222222222222",
          baseSha: "base111111111111111111111111111111111111",
          status: "failed",
          stage: "failed",
          mode: "full",
          focus: null,
          model: "gpt-6.2-sol",
          provider: "openai_api",
          riskTier: "low",
          specialists: [],
          coverage: null,
          diffPatchId: null,
          commitPatchIds: [],
          carriedFromReviewId: null,
          carriedFromHeadSha: null,
          useBoatVm: true,
          boatSandboxId: "sbx_keep_pending_v12",
          boatVmStatus: "cleanup_pending",
          boatLogs: [],
          summary: null,
          prImpact: null,
          score: null,
          grade: null,
          penalty: null,
          findings: [],
          droppedFindings: [],
          resolved: [],
          steps: [],
          usage: { inputTokens: 0, cachedInputTokens: 0, outputTokens: 0, reasoningTokens: 0, totalTokens: 0, llmCalls: 0, estimatedCostUsd: 0 },
          errorMessage: "failed earlier",
          postedToGithubAt: null,
          postedReviewId: null,
          postedBy: null,
          startedAt: now - 5000,
          completedAt: now - 1000,
          lastHeartbeatAt: now - 1000,
          canceled: true
        },
        now
      );
      doObj.writeSqlJson(
        "pending_cleanup",
        { entries: [{ sandboxId: "sbx_keep_pending_v12", role: "pr_exec", createdAt: now }], attempts: 1 },
        now
      );
    });
    const retryFailedStart = await immutStub.fetch("https://pr-reviewer.internal/start", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({
        reviewId: immutId,
        repo: "zeronsh/zeron",
        prNumber: 42,
        mode: "full",
        model: "gpt-6.2-sol",
        reasoningEffort: "medium",
        enableSpecialists: false,
        useBoatVm: true,
        boatMachine: "default",
        autoPostReviews: false,
        triggeredByUserId: "u1",
        triggeredByEmail: "alice@zeron.sh",
        adminOrigin: "https://admin.zeron.sh"
      })
    });
    expect(retryFailedStart.status).toBe(200);
    const retryFailedJson = (await retryFailedStart.json()) as { state: { status: string } };
    expect(retryFailedJson.state.status).toBe("failed");
    await runInDurableObject(immutStub, async (instance) => {
      const doObj = instance as unknown as {
        readSqlJson<T>(id: string): T | null;
      };
      const pending = doObj.readSqlJson<{ entries: { sandboxId: string }[] }>("pending_cleanup");
      expect(pending?.entries).toHaveLength(1);
      expect(pending?.entries[0]?.sandboxId).toBe("sbx_keep_pending_v12");
    });

    // [f_5, f_2, f_9] Webhook coordinator MUST:
    //  - preserve replacement pending work with an older edge timestamp via strictly increasing DO generation,
    //  - repair a missing alarm on deduplicated replay,
    //  - keep pending work scheduled past 6 failed retries instead of dropping it!
    await saveAdminSettings(customEnv, { syncedRepos: ["zeronsh/zeron"] }, actor);
    const whGenStub = customEnv.PR_REVIEWERS!.get(customEnv.PR_REVIEWERS!.idFromName("wh-sync/zeronsh/zeron/42"));
    await runInDurableObject(whGenStub, async (instance, state) => {
      const doObj = instance as unknown as {
        writeSqlJson(id: string, value: unknown, ts?: number): void;
        readSqlJson<T>(id: string): T | null;
      };
      // Seed pending work with digest_A already recorded, alarm MISSING (simulating prior setAlarm 503)
      doObj.writeSqlJson(
        "webhook_sync",
        {
          repo: "zeronsh/zeron",
          prNumber: 42,
          adminOrigin: "https://admin.zeron.sh",
          lastSyncedAt: now,
          nextPendingGen: 5,
          pending: { adminOrigin: "https://admin.zeron.sh", requestedAt: now, gen: 5, attempts: 6 },
          recentDigests: { digest_repaired_v12: now + 60_000 }
        },
        now
      );
      await state.storage.deleteAlarm();
      // [f_2] Replaying digest_repaired_v12 MUST repair the missing alarm before returning 200!
      const dedupRes = await instance.fetch(
        new Request("https://pr-reviewer.internal/webhook-sync", {
          method: "POST",
          headers: { "content-type": "application/json" },
          body: JSON.stringify({
            repo: "zeronsh/zeron",
            prNumber: 42,
            adminOrigin: "https://admin.zeron.sh",
            bodyDigest: "digest_repaired_v12",
            event: "pull_request",
            nowMs: now + 500
          })
        })
      );
      expect(dedupRes.status).toBe(200);
      expect(await state.storage.getAlarm()).not.toBeNull();

      // [f_9] Failing attempt 7 (past 6 retries!) MUST keep pending alive & armed on slow backoff!
      await fetch("https://api.github.com/__fail_next_pr42", { method: "POST" });
      await instance.alarm();
      const afterRetry7 = doObj.readSqlJson<{ pending: { attempts: number; gen: number } | null }>("webhook_sync");
      expect(afterRetry7?.pending).not.toBeNull();
      expect(afterRetry7?.pending?.attempts).toBe(7);
      expect(await state.storage.getAlarm()).not.toBeNull();

      // [f_5] Accepting a new delivery with an OLDER edge timestamp increments DO generation to 6!
      const olderTsRes = await instance.fetch(
        new Request("https://pr-reviewer.internal/webhook-sync", {
          method: "POST",
          headers: { "content-type": "application/json" },
          body: JSON.stringify({
            repo: "zeronsh/zeron",
            prNumber: 42,
            adminOrigin: "https://admin.zeron.sh",
            bodyDigest: "digest_older_edge_ts_v12",
            event: "pull_request",
            nowMs: now - 5000 // Older edge timestamp than lastSyncedAt, still gets gen 6!
          })
        })
      );
      expect(olderTsRes.status).toBe(202);
      const afterOlderTs = doObj.readSqlJson<{ pending: { gen: number } | null }>("webhook_sync");
      expect(afterOlderTs?.pending?.gen).toBe(6);
      await state.storage.deleteAlarm();
    });

    // [f_3] When first /start throws -> /status returns 404 -> retry /start ALSO throws -> second /status throws:
    // MUST preserve the queued row (NOT mark failed) and return 503 with reviewId!
    let startCallNum = 0;
    let statusCallNum = 0;
    const retryDropEnv: Env = {
      ...customEnv,
      PR_REVIEWERS: {
        idFromName: customEnv.PR_REVIEWERS!.idFromName.bind(customEnv.PR_REVIEWERS!),
        get: (id: DurableObjectId) => {
          const realStub = customEnv.PR_REVIEWERS!.get(id);
          return new Proxy(realStub, {
            get(target, prop, receiver) {
              if (prop === "fetch") {
                return async (input: RequestInfo | URL, init?: RequestInit) => {
                  const u = typeof input === "string" ? input : input instanceof URL ? input.toString() : input.url;
                  if (u.endsWith("/start")) {
                    startCallNum++;
                    if (startCallNum === 1) throw new Error("DROP_BEFORE_INIT");
                    // Second /start actually initializes the DO, then drops the response!
                    await target.fetch(input, init);
                    throw new Error("DROP_AFTER_RETRY_INIT");
                  }
                  if (u.endsWith("/status")) {
                    statusCallNum++;
                    if (statusCallNum === 1) return new Response(JSON.stringify({ error: "not_found" }), { status: 404 });
                    // Second probe returns the real live running status!
                    return target.fetch(input, init);
                  }
                  return target.fetch(input, init);
                };
              }
              return Reflect.get(target, prop, receiver);
            }
          });
        }
      } as unknown as DurableObjectNamespace
    };
    const reconciledRetryRes = await triggerPrReviewService(
      retryDropEnv,
      actor,
      "https://admin.zeron.sh",
      { repo: "zeronsh/zeron", prNumber: 42, force: true, useBoatVm: false, autoPostReviews: false },
      now + 30
    );
    expect(startCallNum).toBe(2);
    expect(statusCallNum).toBe(2);
    expect(reconciledRetryRes.ok).toBe(true);
    if (reconciledRetryRes.ok) {
      expect(reconciledRetryRes.review.status).not.toBe("failed");
      await customEnv.PR_REVIEWERS!.get(
        customEnv.PR_REVIEWERS!.idFromName(`rev/${reconciledRetryRes.review.id}`)
      ).fetch("https://pr-reviewer.internal/cancel", { method: "POST" });
    }
  });

  it("hardening v13: keeps external webhook work on settings D1 outage, reloads webhook state after settings read, claims all non-forced starts atomically, binds claimed revision in scoping, honors Boat backoff on D1 alarm wake, reports bulk sync conflicts, and rejects unscheduled starts", async () => {
    const now = Date.now();
    const customEnv: Env = {
      ...(env as unknown as Env),
      AUTH_MODE: "dev",
      ADMIN_TOKEN: "test-admin-token",
      ADMIN_SESSION_SECRET: "test-admin-session-secret",
      GITHUB_WEBHOOK_SECRET: "whsec_test_v13_secret",
      GITHUB_BOT_TOKEN: "ghs_bot_write_token",
      BOAT_API_KEY: "boat_key_test"
    };
    const origDb = env.ERRORS_DB;
    const actor = { userId: "u1", email: "alice@zeron.sh", name: "Alice", via: "token" as const };
    const { syncPullRequestsService, triggerPrReviewService } = await import("../../src/admin-prs");
    const { saveAdminSettings } = await import("../../src/admin-settings");

    await fetch("https://api.github.com/__reset", { method: "POST" });
    await fetch("https://boat.test/__reset", { method: "POST" });

    // [f_1] External repo pending webhook MUST NOT be dropped when D1 fails reading admin_settings or admin_verified_repos!
    const extWhStub = customEnv.PR_REVIEWERS!.get(customEnv.PR_REVIEWERS!.idFromName("wh-sync/extorg/extrepo/7"));
    await runInDurableObject(extWhStub, async (instance, state) => {
      const doObj = instance as unknown as {
        writeSqlJson(id: string, value: unknown, ts?: number): void;
        readSqlJson<T>(id: string): T | null;
        env: { ERRORS_DB?: D1Database };
      };
      const origDoDb = doObj.env.ERRORS_DB!;
      doObj.writeSqlJson(
        "webhook_sync",
        {
          repo: "extorg/extrepo",
          prNumber: 7,
          adminOrigin: "https://admin.zeron.sh",
          lastSyncedAt: now - 20_000,
          recentDigests: { d_ext_1: now + 60_000 },
          nextPendingGen: 2,
          pending: { adminOrigin: "https://admin.zeron.sh", requestedAt: now - 5_000, attempts: 1, gen: 1 }
        },
        now
      );
      // Fail admin_settings reads inside the DO to simulate D1 outage during the failure check
      doObj.env.ERRORS_DB = new Proxy(origDoDb, {
        get(target, prop, receiver) {
          if (prop === "prepare") {
            return (query: string) => {
              if (query.includes("FROM admin_settings") || query.includes("FROM admin_verified_repos")) {
                return {
                  bind: () => ({
                    first: () => Promise.reject(new Error("D1_SETTINGS_OUTAGE")),
                    all: () => Promise.reject(new Error("D1_VERIFIED_OUTAGE"))
                  }),
                  first: () => Promise.reject(new Error("D1_SETTINGS_OUTAGE")),
                  all: () => Promise.reject(new Error("D1_VERIFIED_OUTAGE"))
                };
              }
              return target.prepare(query);
            };
          }
          return Reflect.get(target, prop, receiver);
        }
      });
      try {
        await instance.alarm();
      } finally {
        doObj.env.ERRORS_DB = origDoDb;
      }
      const afterOutage = doObj.readSqlJson<{ pending: { attempts: number; gen: number } | null }>("webhook_sync");
      expect(afterOutage?.pending).not.toBeNull();
      expect(afterOutage?.pending?.attempts).toBe(2);
      expect(await state.storage.getAlarm()).not.toBeNull();
      await state.storage.deleteAlarm();
    });

    // [f_5] Reload webhook_sync AFTER loadAdminSettingsStrict so a newer delivery accepted during the
    // settings read keeps its digest, newer generation, and alarm intact!
    await saveAdminSettings(customEnv, { syncedRepos: ["zeronsh/zeron"] }, actor, now);
    const raceWhStub = customEnv.PR_REVIEWERS!.get(customEnv.PR_REVIEWERS!.idFromName("wh-sync/zeronsh/zeron/42"));
    await runInDurableObject(raceWhStub, async (instance, state) => {
      const doObj = instance as unknown as {
        writeSqlJson(id: string, value: unknown, ts?: number): void;
        readSqlJson<T>(id: string): T | null;
        env: { ERRORS_DB?: D1Database };
      };
      const origDoDb = doObj.env.ERRORS_DB!;
      doObj.writeSqlJson(
        "webhook_sync",
        {
          repo: "zeronsh/zeron",
          prNumber: 42,
          adminOrigin: "https://admin.zeron.sh",
          lastSyncedAt: now, // inside cooldown so concurrent delivery coalesces to gen 2
          recentDigests: { d_old_v13: now + 60_000 },
          nextPendingGen: 2,
          pending: { adminOrigin: "https://admin.zeron.sh", requestedAt: now - 1_000, attempts: 4, gen: 1 }
        },
        now
      );
      await fetch("https://api.github.com/__fail_next_pr42", { method: "POST" });
      let injectedNewDelivery = false;
      doObj.env.ERRORS_DB = new Proxy(origDoDb, {
        get(target, prop, receiver) {
          if (prop === "prepare") {
            return (query: string) => {
              const stmt = target.prepare(query);
              if (query.includes("FROM admin_settings") && !injectedNewDelivery) {
                return new Proxy(stmt, {
                  get(sTarget, sProp, sReceiver) {
                    if (sProp === "first") {
                      return async () => {
                        injectedNewDelivery = true;
                        // Simulate a newer webhook delivery arriving while loadAdminSettingsStrict is in flight!
                        const r = await instance.fetch(
                          new Request("https://pr-reviewer.internal/webhook-sync", {
                            method: "POST",
                            headers: { "content-type": "application/json" },
                            body: JSON.stringify({
                              repo: "zeronsh/zeron",
                              prNumber: 42,
                              adminOrigin: "https://admin.zeron.sh",
                              bodyDigest: "d_newer_during_settings_v13",
                              event: "pull_request",
                              nowMs: now + 500
                            })
                          })
                        );
                        expect(r.status).toBe(202);
                        return sTarget.first();
                      };
                    }
                    return Reflect.get(sTarget, sProp, sReceiver);
                  }
                });
              }
              return stmt;
            };
          }
          return Reflect.get(target, prop, receiver);
        }
      });
      try {
        await instance.alarm();
      } finally {
        doObj.env.ERRORS_DB = origDoDb;
      }
      expect(injectedNewDelivery).toBe(true);
      const afterRace = doObj.readSqlJson<{
        recentDigests: Record<string, number>;
        pending: { attempts: number; gen: number } | null;
      }>("webhook_sync");
      expect(afterRace?.recentDigests["d_newer_during_settings_v13"]).toBeDefined();
      expect(afterRace?.pending?.gen).toBe(3);
      expect(afterRace?.pending?.attempts).toBe(0);
      await state.storage.deleteAlarm();
    });

    // [f_2] 1) Non-forced trigger on unsynced PR when GitHub metadata fails MUST return 503 (never unclaimed start)!
    await origDb.batch([
      origDb.prepare("DELETE FROM admin_pull_requests WHERE repo = 'zeronsh/zeron' AND pr_number = 99999"),
      origDb.prepare("DELETE FROM admin_pr_reviews WHERE repo = 'zeronsh/zeron' AND pr_number = 99999")
    ]);
    const unresolvedRev = await triggerPrReviewService(
      customEnv,
      actor,
      "https://admin.zeron.sh",
      { repo: "zeronsh/zeron", prNumber: 99999, useBoatVm: false, autoPostReviews: false },
      now + 10
    );
    expect(unresolvedRev.ok).toBe(false);
    if (!unresolvedRev.ok) {
      expect(unresolvedRev.status).toBe(503);
    }

    // [f_2] 2) Two concurrent non-forced triggers with DIFFERENT explicit idempotencyKeys MUST serialize
    // through ONE atomic revision claim and return the exact same winning review ID!
    await origDb.batch([
      origDb.prepare("DELETE FROM admin_pr_reviews WHERE repo = 'zeronsh/zeron' AND pr_number = 42"),
      origDb.prepare("DELETE FROM admin_refresh_locks WHERE connection_id LIKE 'review_start:%'")
    ]);
    await syncPullRequestsService(customEnv, { repos: ["zeronsh/zeron"], prNumber: 42 }, now + 20);
    const [idemA, idemB] = await Promise.all([
      triggerPrReviewService(
        customEnv,
        actor,
        "https://admin.zeron.sh",
        { repo: "zeronsh/zeron", prNumber: 42, idempotencyKey: "key_alpha_v13", useBoatVm: false, autoPostReviews: false },
        now + 30
      ),
      triggerPrReviewService(
        customEnv,
        actor,
        "https://admin.zeron.sh",
        { repo: "zeronsh/zeron", prNumber: 42, idempotencyKey: "key_beta_v13", useBoatVm: false, autoPostReviews: false },
        now + 30
      )
    ]);
    expect(idemA.ok).toBe(true);
    expect(idemB.ok).toBe(true);
    if (idemA.ok && idemB.ok) {
      expect(idemA.review.id).toBe(idemB.review.id);
      await customEnv.PR_REVIEWERS!.get(customEnv.PR_REVIEWERS!.idFromName(`rev/${idemA.review.id}`)).fetch(
        "https://pr-reviewer.internal/cancel",
        { method: "POST" }
      );
    }

    // [f_7] A non-forced claimed review pinned to (claimedHeadSha, claimedBaseSha) MUST cancel cleanly as
    // stale during scoping if live GitHub moved to a different revision (never analyzing the newer revision)!
    await callAdmin(
      "https://admin.zeron.sh/api/connections/chatgpt/api-key",
      {
        method: "POST",
        headers: authHeaders({ "content-type": "application/json" }),
        body: JSON.stringify({ apiKey: "sk-proj-v13-stale-claim-test", label: "v13-test" })
      },
      makeEnv()
    );
    const staleClaimId = "rev_stale_claim_v13";
    await origDb
      .prepare(
        `INSERT INTO admin_pr_reviews (id, repo, pr_number, head_sha, base_sha, status, stage, mode, model, provider, use_boat_vm, boat_vm_status, steps_json, triggered_by_user_id, triggered_by_email, created_at)
         VALUES (?, 'zeronsh/zeron', 42, 'old_claimed_head_111111111111111111111111', 'old_claimed_base_111111111111111111111111', 'queued', 'queued', 'quick', 'gpt-6.2-sol', 'openai_api', 0, 'unused', '[]', 'u1', 'alice@zeron.sh', ?)`
      )
      .bind(staleClaimId, now + 40)
      .run();
    const staleClaimStub = customEnv.PR_REVIEWERS!.get(customEnv.PR_REVIEWERS!.idFromName(`rev/${staleClaimId}`));
    const staleStart = await staleClaimStub.fetch("https://pr-reviewer.internal/start", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({
        reviewId: staleClaimId,
        repo: "zeronsh/zeron",
        prNumber: 42,
        claimedHeadSha: "old_claimed_head_111111111111111111111111",
        claimedBaseSha: "old_claimed_base_111111111111111111111111",
        mode: "quick",
        model: "gpt-6.2-sol",
        reasoningEffort: "high",
        enableSpecialists: false,
        useBoatVm: false,
        boatMachine: "default",
        autoPostReviews: false,
        customInstructions: "",
        adminOrigin: "https://admin.zeron.sh",
        triggeredByUserId: "u1",
        triggeredByEmail: "alice@zeron.sh"
      })
    });
    expect(staleStart.status).toBe(202);
    let staleAfterScope: {
      status: string;
      headSha: string;
      steps: { message: string }[];
    } | null = null;
    for (let i = 0; i < 40; i++) {
      await runDurableObjectAlarm(staleClaimStub);
      staleAfterScope = (await (await staleClaimStub.fetch("https://pr-reviewer.internal/status")).json()) as {
        status: string;
        headSha: string;
        steps: { message: string }[];
      };
      if (["completed", "failed", "canceled"].includes(staleAfterScope.status)) break;
      await new Promise((r) => setTimeout(r, 25));
    }
    expect(staleAfterScope?.status).toBe("canceled");
    expect(staleAfterScope?.headSha).toBe("old_claimed_head_111111111111111111111111");
    expect(staleAfterScope?.steps.some((s) => s.message.includes("canceled stale claimed run"))).toBe(true);

    // [f_3] When Boat cleanup is backed off (nextAttemptAt far in future) and D1 sync wakes the shared alarm
    // sooner, alarm() MUST flush D1 WITHOUT sending a premature Boat DELETE!
    const { BoatProvider } = await import("../../src/cloud/providers/boat");
    const boatEnv = makeEnv();
    const boat = new BoatProvider({ apiKey: boatEnv.BOAT_API_KEY!, base: boatEnv.BOAT_API_BASE });
    const backoffVm = await boat.create({ machine: "small", ttlSeconds: 900, idempotencyKey: "boat-backoff-d1-v13" });
    const d1WakeId = "rev_d1_wake_boat_backoff_v13";
    await origDb
      .prepare(
        `INSERT INTO admin_pr_reviews (id, repo, pr_number, head_sha, base_sha, status, stage, mode, model, provider, use_boat_vm, boat_sandbox_id, boat_vm_status, triggered_by_user_id, triggered_by_email, started_at, completed_at, created_at)
         VALUES (?, 'zeronsh/zeron', 42, 'head222222222222222222222222222222222222', 'base111111111111111111111111111111111111', 'completed', 'completed', 'quick', 'gpt-6.2-sol', 'openai_api', 1, ?, 'cleanup_pending', 'u1', 'alice@zeron.sh', ?, ?, ?)`
      )
      .bind(d1WakeId, backoffVm.sandboxId, now, now, now)
      .run();
    const d1WakeStub = customEnv.PR_REVIEWERS!.get(customEnv.PR_REVIEWERS!.idFromName(`rev/${d1WakeId}`));
    await runInDurableObject(d1WakeStub, async (instance, state) => {
      const doObj = instance as unknown as {
        writeSqlJson(id: string, value: unknown, ts?: number): void;
        readSqlJson<T>(id: string): T | null;
      };
      doObj.writeSqlJson(
        "current",
        {
          reviewId: d1WakeId,
          repo: "zeronsh/zeron",
          prNumber: 42,
          headSha: "head222222222222222222222222222222222222",
          baseSha: "base111111111111111111111111111111111111",
          status: "completed",
          stage: "completed",
          mode: "quick",
          focus: null,
          model: "gpt-6.2-sol",
          provider: "openai_api",
          riskTier: "low",
          specialists: [],
          coverage: null,
          diffPatchId: null,
          commitPatchIds: [],
          carriedFromReviewId: null,
          carriedFromHeadSha: null,
          useBoatVm: true,
          boatSandboxId: backoffVm.sandboxId,
          boatVmStatus: "cleanup_pending",
          boatLogs: [],
          summary: "Done",
          prImpact: "low",
          score: 5,
          grade: "A+",
          penalty: 0,
          findings: [],
          droppedFindings: [],
          resolved: [],
          steps: [],
          usage: { inputTokens: 0, cachedInputTokens: 0, outputTokens: 0, reasoningTokens: 0, totalTokens: 0, llmCalls: 0, estimatedCostUsd: 0 },
          errorMessage: null,
          postedToGithubAt: null,
          postedReviewId: null,
          postedBy: null,
          startedAt: now,
          completedAt: now,
          lastHeartbeatAt: now,
          canceled: false
        },
        now
      );
      doObj.writeSqlJson(
        "pending_cleanup",
        {
          entries: [{ sandboxId: backoffVm.sandboxId, role: "pr_exec", createdAt: now }],
          attempts: 6,
          nextAttemptAt: Date.now() + 240_000
        },
        now
      );
      doObj.writeSqlJson("pending_d1_sync", { attempts: 1, generation: 1, nextAttemptAt: Date.now() - 1_000 }, now);
      await instance.alarm();
      // D1 synced and cleared, while Boat cleanup stays pending with an alarm still scheduled!
      expect(doObj.readSqlJson("pending_d1_sync")).toBeNull();
      const stillPending = doObj.readSqlJson<{ entries: { sandboxId: string }[] }>("pending_cleanup");
      expect(stillPending?.entries).toHaveLength(1);
      expect(await state.storage.getAlarm()).not.toBeNull();
      await state.storage.deleteAlarm();
    });
    const boatCallsAfterD1Wake = (await (await fetch("https://boat.test/__state")).json()) as {
      calls: { method: string; path: string }[];
    };
    expect(
      boatCallsAfterD1Wake.calls.filter((c) => c.method === "DELETE" && c.path.includes(backoffVm.sandboxId))
    ).toHaveLength(0);

    // [f_6] Bulk syncPullRequestsService MUST detect fenced-out PR snapshots, retry them, and report
    // persistent conflicts in errors instead of inflating syncedCount!
    let bulkConflictInjected = false;
    const bulkConflictDb = new Proxy(origDb, {
      get(target, prop, receiver) {
        if (prop === "batch") {
          return async (stmts: D1PreparedStatement[]) => {
            if (!bulkConflictInjected) {
              bulkConflictInjected = true;
              // Advance PR #42's synced_at right before the bulk batch executes so PR #42's fenced upsert is a no-op!
              await origDb
                .prepare("UPDATE admin_pull_requests SET synced_at = synced_at + 10000 WHERE repo = 'zeronsh/zeron' AND pr_number = 42")
                .run();
            }
            return target.batch(stmts);
          };
        }
        return Reflect.get(target, prop, receiver);
      }
    });
    const bulkSyncRetryRes = await syncPullRequestsService(
      { ...customEnv, ERRORS_DB: bulkConflictDb },
      { repos: ["zeronsh/zeron"] },
      now + 50
    );
    expect(bulkConflictInjected).toBe(true);
    expect(bulkSyncRetryRes.errors).toHaveLength(0);
    expect(bulkSyncRetryRes.syncedCount).toBeGreaterThanOrEqual(1);

    // [f_8] POST /start MUST NOT acknowledge 202 if initial setAlarm fails (returns 503 and rolls back DO state)!
    const failAlarmId = "rev_fail_initial_alarm_v13";
    const failAlarmStub = customEnv.PR_REVIEWERS!.get(customEnv.PR_REVIEWERS!.idFromName(`rev/${failAlarmId}`));
    await runInDurableObject(failAlarmStub, async (instance, state) => {
      const origSetAlarm = state.storage.setAlarm.bind(state.storage);
      state.storage.setAlarm = async () => {
        throw new Error("ALARM_WRITE_FAILED");
      };
      try {
        const res = await instance.fetch(
          new Request("https://pr-reviewer.internal/start", {
            method: "POST",
            headers: { "content-type": "application/json" },
            body: JSON.stringify({
              reviewId: failAlarmId,
              repo: "zeronsh/zeron",
              prNumber: 42,
              mode: "quick",
              model: "gpt-6.2-sol",
              reasoningEffort: "high",
              enableSpecialists: false,
              useBoatVm: false,
              boatMachine: "default",
              autoPostReviews: false,
              customInstructions: "",
              adminOrigin: "https://admin.zeron.sh",
              triggeredByUserId: "u1",
              triggeredByEmail: "alice@zeron.sh"
            })
          })
        );
        expect(res.status).toBe(503);
        // Unscheduled DO state was cleanly rolled back so /status returns 404!
        const stRes = await instance.fetch(new Request("https://pr-reviewer.internal/status"));
        expect(stRes.status).toBe(404);
      } finally {
        state.storage.setAlarm = origSetAlarm;
      }
    });
  });

  it("hardening v14: shares failed D1 retries across concurrent status polls, fences refresh cooldown writes to credential revision, and prevents existing review IDs from claiming a new revision", async () => {
    const now = Date.now();
    const customEnv = makeEnv();
    const origDb = env.ERRORS_DB;
    const actor = { userId: "u1", email: "alice@zeron.sh", name: "Alice", via: "token" as const };
    const { triggerPrReviewService } = await import("../../src/admin-prs");
    const { refreshStoredChatGptToken } = await import("../../src/admin-chatgpt");
    const { sealAdminSecret } = await import("../../src/admin-crypto");

    // [f_3] Overlapping GET /status polls on a terminal review during a D1 outage MUST share ONE failing
    // flush and honor nextAttemptAt backoff instead of serializing repeated failing D1 batches!
    const d1OutageId = "rev_d1_status_backoff_v14";
    const d1OutageStub = customEnv.PR_REVIEWERS!.get(customEnv.PR_REVIEWERS!.idFromName(`rev/${d1OutageId}`));
    await runInDurableObject(d1OutageStub, async (instance, state) => {
      const doObj = instance as unknown as {
        writeSqlJson(id: string, value: unknown, ts?: number): void;
        readSqlJson<T>(id: string): T | null;
        env: { ERRORS_DB?: D1Database };
      };
      const origDoDb = doObj.env.ERRORS_DB!;
      doObj.writeSqlJson(
        "current",
        {
          reviewId: d1OutageId,
          repo: "zeronsh/zeron",
          prNumber: 42,
          headSha: "head222222222222222222222222222222222222",
          baseSha: "base111111111111111111111111111111111111",
          status: "completed",
          stage: "completed",
          mode: "quick",
          focus: null,
          model: "gpt-6.2-sol",
          provider: "openai_api",
          riskTier: "low",
          specialists: [],
          coverage: null,
          diffPatchId: null,
          commitPatchIds: [],
          carriedFromReviewId: null,
          carriedFromHeadSha: null,
          useBoatVm: false,
          boatSandboxId: null,
          boatVmStatus: "unused",
          boatLogs: [],
          summary: "Done",
          prImpact: "low",
          score: 5,
          grade: "A+",
          penalty: 0,
          findings: [],
          droppedFindings: [],
          resolved: [],
          steps: [],
          usage: { inputTokens: 0, cachedInputTokens: 0, outputTokens: 0, reasoningTokens: 0, totalTokens: 0, llmCalls: 0, estimatedCostUsd: 0 },
          errorMessage: null,
          postedToGithubAt: null,
          postedReviewId: null,
          postedBy: null,
          startedAt: now,
          completedAt: now,
          lastHeartbeatAt: now,
          canceled: false
        },
        now
      );
      doObj.writeSqlJson("pending_d1_sync", { attempts: 1, generation: 1 }, now);
      let d1BatchAttempts = 0;
      doObj.env.ERRORS_DB = new Proxy(origDoDb, {
        get(target, prop, receiver) {
          if (prop === "batch") {
            return async () => {
              d1BatchAttempts += 1;
              await new Promise((r) => setTimeout(r, 30));
              throw new Error("D1_OUTAGE_V14");
            };
          }
          return Reflect.get(target, prop, receiver);
        }
      });
      try {
        // Fire 4 concurrent GET /status polls during D1 outage -> MUST attempt ONLY 1 D1 batch!
        const [r1, r2, r3, r4] = await Promise.all([
          instance.fetch(new Request("https://pr-reviewer.internal/status")),
          instance.fetch(new Request("https://pr-reviewer.internal/status")),
          instance.fetch(new Request("https://pr-reviewer.internal/status")),
          instance.fetch(new Request("https://pr-reviewer.internal/status"))
        ]);
        expect(r1.status).toBe(200);
        expect(r2.status).toBe(200);
        expect(r3.status).toBe(200);
        expect(r4.status).toBe(200);
        expect(d1BatchAttempts).toBe(1);
        // Immediate subsequent poll during active backoff MUST also skip D1 (still 1 attempt)!
        const r5 = await instance.fetch(new Request("https://pr-reviewer.internal/status"));
        expect(r5.status).toBe(200);
        expect(d1BatchAttempts).toBe(1);
        const pendingAfter = doObj.readSqlJson<{ nextAttemptAt?: number }>("pending_d1_sync");
        expect(typeof pendingAfter?.nextAttemptAt).toBe("number");
        expect((pendingAfter?.nextAttemptAt ?? 0) > Date.now()).toBe(true);
        expect(await state.storage.getAlarm()).not.toBeNull();
        await state.storage.deleteAlarm();
      } finally {
        doObj.env.ERRORS_DB = origDoDb;
      }
    });

    // [f_4] Superseded ChatGPT refresh returning 429 MUST NOT write cooldown/error stats to
    // admin_chatgpt_pool_stats after a reconnect bumps admin_connections.updated_at!
    const connId = "chatgpt:u1:acct_v14";
    const sealedV14 = await sealAdminSecret(customEnv, `chatgpt||${connId}`, {
      accessToken: "old_access_tok_v14",
      refreshToken: "old_refresh_tok_v14",
      expiresAt: now - 10_000,
      lastRefresh: now - 3_600_000,
      authMethod: "codex_oauth",
      accountId: "acct_v14",
      email: "alice@zeron.sh"
    });
    await origDb.batch([
      origDb
        .prepare(
          `INSERT INTO admin_connections
             (id, scope, owner_user_id, provider, status, account_label, account_email, account_id, plan, encrypted_payload, expires_at, last_refresh_at, last_error, created_at, updated_at)
           VALUES (?1, 'user', 'u1', 'chatgpt', 'connected', 'alice@zeron.sh', 'alice@zeron.sh', 'acct_v14', 'pro', ?2, ?3, ?4, NULL, ?4, ?4)`
        )
        .bind(connId, sealedV14, now - 10_000, now - 5_000),
      origDb.prepare("DELETE FROM admin_chatgpt_pool_stats WHERE connection_id = ?").bind(connId)
    ]);
    const origFetch = globalThis.fetch;
    globalThis.fetch = (async (input: RequestInfo | URL, init?: RequestInit) => {
      const u = typeof input === "string" ? input : input instanceof URL ? input.toString() : input.url;
      if (u.includes("auth.openai.com/oauth/token")) {
        // Simulate a concurrent reconnect bumping admin_connections.updated_at while old refresh is in flight!
        await origDb
          .prepare("UPDATE admin_connections SET updated_at = updated_at + 5000 WHERE id = ?")
          .bind(connId)
          .run();
        return new Response(JSON.stringify({ error: "rate_limited" }), {
          status: 429,
          headers: { "content-type": "application/json", "retry-after": "60" }
        });
      }
      return origFetch(input, init);
    }) as typeof fetch;
    try {
      const refRes = await refreshStoredChatGptToken(customEnv, now + 100, connId);
      expect(refRes.ok).toBe(false);
    } finally {
      globalThis.fetch = origFetch;
    }
    const poolAfterSuperseded429 = await origDb
      .prepare("SELECT error_count, rate_limited_until FROM admin_chatgpt_pool_stats WHERE connection_id = ?")
      .bind(connId)
      .first<{ error_count: number; rate_limited_until: number }>();
    expect(poolAfterSuperseded429).toBeNull();

    // [f_6] An existing review ID (from revision A) MUST NOT claim revision B's admin_refresh_locks slot,
    // and an independent trigger for revision B MUST start a fresh review for B instead of returning A!
    await origDb.batch([
      origDb.prepare("DELETE FROM admin_pr_reviews WHERE repo = 'zeronsh/zeron' AND pr_number = 42"),
      origDb.prepare("DELETE FROM admin_refresh_locks WHERE connection_id LIKE 'review_start:%'")
    ]);
    await origDb
      .prepare(
        `INSERT INTO admin_pull_requests
           (repo, pr_number, title, state, draft, author_login, head_ref, head_sha, base_ref, base_sha, additions, deletions, changed_files, html_url, created_at, updated_at, synced_at)
         VALUES ('zeronsh/zeron', 42, 'PR 42 Rev A', 'open', 0, 'alice', 'feat/auth', 'head_rev_A_111111111111111111111111111111', 'main', 'base_rev_A_111111111111111111111111111111', 5, 1, 1, 'https://github.com/zeronsh/zeron/pull/42', ?, ?, ?)
         ON CONFLICT(repo, pr_number) DO UPDATE SET head_sha = excluded.head_sha, base_sha = excluded.base_sha`
      )
      .bind(now, now, now)
      .run();
    const firstIdemA = await triggerPrReviewService(
      customEnv,
      actor,
      "https://admin.zeron.sh",
      { repo: "zeronsh/zeron", prNumber: 42, idempotencyKey: "shared_idem_v14", useBoatVm: false, autoPostReviews: false },
      now + 10
    );
    expect(firstIdemA.ok).toBe(true);
    const revAId = firstIdemA.ok ? firstIdemA.review.id : "";

    // Advance PR #42 to revision B and simulate a racing duplicate with the SAME idempotencyKey
    // whose pre-check missed revAId (by hiding the first SELECT on revAId)!
    await origDb
      .prepare(
        `UPDATE admin_pull_requests
         SET head_sha = 'head_rev_B_222222222222222222222222222222', base_sha = 'base_rev_B_222222222222222222222222222222'
         WHERE repo = 'zeronsh/zeron' AND pr_number = 42`
      )
      .run();
    let hidPrecheckOnce = false;
    const stalePrecheckDb = new Proxy(origDb, {
      get(target, prop, receiver) {
        if (prop === "prepare") {
          return (query: string) => {
            const stmt = target.prepare(query);
            if (query === "SELECT * FROM admin_pr_reviews WHERE id = ?" && !hidPrecheckOnce) {
              return new Proxy(stmt, {
                get(sTarget, sProp, sReceiver) {
                  if (sProp === "bind") {
                    return (...args: unknown[]) => {
                      const bound = sTarget.bind(...args);
                      if (args[0] === revAId && !hidPrecheckOnce) {
                        hidPrecheckOnce = true;
                        return { ...bound, first: async () => null };
                      }
                      return bound;
                    };
                  }
                  return Reflect.get(sTarget, sProp, sReceiver);
                }
              });
            }
            return stmt;
          };
        }
        return Reflect.get(target, prop, receiver);
      }
    });
    const racingDupB = await triggerPrReviewService(
      { ...customEnv, ERRORS_DB: stalePrecheckDb },
      actor,
      "https://admin.zeron.sh",
      { repo: "zeronsh/zeron", prNumber: 42, idempotencyKey: "shared_idem_v14", useBoatVm: false, autoPostReviews: false },
      now + 20
    );
    expect(hidPrecheckOnce).toBe(true);
    expect(racingDupB.ok).toBe(true);
    if (racingDupB.ok) {
      // Idempotent caller still gets its existing review A
      expect(racingDupB.review.id).toBe(revAId);
    }
    // Revision B's claim lock MUST NOT be owned by revAId!
    const lockB = await origDb
      .prepare("SELECT owner_id FROM admin_refresh_locks WHERE connection_id = ?")
      .bind("review_start:zeronsh/zeron:42:head_rev_B_222222222222222222222222222222:base_rev_B_222222222222222222222222222222")
      .first<{ owner_id: string }>();
    expect(lockB).toBeNull();
    // An independent trigger for revision B MUST start a brand-new review for B (NOT return revAId)!
    const independentB = await triggerPrReviewService(
      customEnv,
      actor,
      "https://admin.zeron.sh",
      { repo: "zeronsh/zeron", prNumber: 42, useBoatVm: false, autoPostReviews: false },
      now + 30
    );
    expect(independentB.ok).toBe(true);
    if (independentB.ok) {
      expect(independentB.review.id).not.toBe(revAId);
      await customEnv.PR_REVIEWERS!.get(customEnv.PR_REVIEWERS!.idFromName(`rev/${independentB.review.id}`)).fetch(
        "https://pr-reviewer.internal/cancel",
        { method: "POST" }
      );
    }
    if (revAId) {
      await customEnv.PR_REVIEWERS!.get(customEnv.PR_REVIEWERS!.idFromName(`rev/${revAId}`)).fetch(
        "https://pr-reviewer.internal/cancel",
        { method: "POST" }
      );
    }

    // [f_6] Overlapping cleanupBoatSandbox callers where the in-flight pass fails with 503 MUST honor
    // the recorded per-entry backoff (zero immediate retry of the failed sandbox), while still
    // immediately cleaning any newly registered untried sandbox ID!
    const { BoatProvider } = await import("../../src/cloud/providers/boat");
    await fetch("https://boat.test/__reset", { method: "POST" });
    const boat = new BoatProvider({ apiKey: customEnv.BOAT_API_KEY!, base: customEnv.BOAT_API_BASE });
    const failedVm = await boat.create({ machine: "small", ttlSeconds: 900, idempotencyKey: "boat-waiter-fail-v15" });
    const freshVm = await boat.create({ machine: "small", ttlSeconds: 900, idempotencyKey: "boat-waiter-fresh-v15" });
    await fetch("https://boat.test/__fail", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ sandboxId: failedVm.sandboxId, op: "delete", status: 503, code: "transient", times: 5 })
    });
    const waiterStub = customEnv.PR_REVIEWERS!.get(customEnv.PR_REVIEWERS!.idFromName("rev/rev_cleanup_waiter_v15"));
    await runInDurableObject(waiterStub, async (instance) => {
      const doObj = instance as unknown as {
        writeSqlJson(id: string, value: unknown, ts?: number): void;
        readSqlJson<T>(id: string): T | null;
        cleanupBoatSandbox(st: Record<string, unknown>, cp: Record<string, unknown> | null, label: string): Promise<void>;
      };
      const st = {
        reviewId: "rev_cleanup_waiter_v15",
        repo: "zeronsh/zeron",
        prNumber: 42,
        status: "completed",
        boatSandboxId: failedVm.sandboxId,
        boatVmStatus: "running",
        steps: [] as unknown[]
      };
      doObj.writeSqlJson(
        "pending_cleanup",
        { entries: [{ sandboxId: failedVm.sandboxId, role: "pr_exec", createdAt: now }], attempts: 0 },
        now
      );
      // Launch 1st cleanup on failedVm, and overlap 2nd cleanup that also introduces freshVm!
      const p1 = doObj.cleanupBoatSandbox(st, null, "orphaned");
      const p2 = doObj.cleanupBoatSandbox(st, { egressSandboxId: freshVm.sandboxId }, "orphaned");
      await Promise.all([p1, p2]);
      const queueAfter = doObj.readSqlJson<{
        entries: { sandboxId: string; nextAttemptAt?: number }[];
        attempts: number;
      }>("pending_cleanup");
      // failedVm remains backed off (attempts incremented ONCE, NOT twice!), while freshVm was deleted!
      expect(queueAfter?.entries.map((e) => e.sandboxId)).toEqual([failedVm.sandboxId]);
      expect(queueAfter?.attempts).toBe(1);
      expect((queueAfter?.entries[0]?.nextAttemptAt ?? 0) > Date.now()).toBe(true);
    });
    const boatCallsV15 = (await (await fetch("https://boat.test/__state")).json()) as {
      calls: { method: string; path: string }[];
    };
    expect(
      boatCallsV15.calls.filter((c) => c.method === "DELETE" && c.path.includes(failedVm.sandboxId))
    ).toHaveLength(1);
    expect(
      boatCallsV15.calls.filter((c) => c.method === "DELETE" && c.path.includes(freshVm.sandboxId))
    ).toHaveLength(1);

    // [f_4] Overlapping alarm() waiting on an in-flight terminal D1 flush MUST recheck the backoff
    // recorded by the failing flush instead of immediately issuing a second failing D1 batch!
    const d1WaiterStub = customEnv.PR_REVIEWERS!.get(customEnv.PR_REVIEWERS!.idFromName("rev/rev_d1_alarm_waiter_v16"));
    await runInDurableObject(d1WaiterStub, async (instance, state) => {
      const doObj = instance as unknown as {
        writeSqlJson(id: string, value: unknown, ts?: number): void;
        readSqlJson<T>(id: string): T | null;
        flushPendingTerminalD1(opts?: { incrementAttempts?: boolean }): Promise<boolean>;
        env: { ERRORS_DB?: D1Database };
      };
      const origDoDb = doObj.env.ERRORS_DB!;
      doObj.writeSqlJson(
        "current",
        {
          reviewId: "rev_d1_alarm_waiter_v16",
          repo: "zeronsh/zeron",
          prNumber: 42,
          headSha: "head222222222222222222222222222222222222",
          baseSha: "base111111111111111111111111111111111111",
          status: "completed",
          stage: "completed",
          mode: "quick",
          focus: null,
          model: "gpt-6.2-sol",
          provider: "openai_api",
          riskTier: "low",
          specialists: [],
          coverage: null,
          diffPatchId: null,
          commitPatchIds: [],
          carriedFromReviewId: null,
          carriedFromHeadSha: null,
          useBoatVm: false,
          boatSandboxId: null,
          boatVmStatus: "unused",
          boatLogs: [],
          summary: "Done",
          prImpact: "low",
          score: 5,
          grade: "A+",
          penalty: 0,
          findings: [],
          droppedFindings: [],
          resolved: [],
          steps: [],
          usage: { inputTokens: 0, cachedInputTokens: 0, outputTokens: 0, reasoningTokens: 0, totalTokens: 0, llmCalls: 0, estimatedCostUsd: 0 },
          errorMessage: null,
          postedToGithubAt: null,
          postedReviewId: null,
          postedBy: null,
          startedAt: now,
          completedAt: now,
          lastHeartbeatAt: now,
          canceled: false
        },
        now
      );
      doObj.writeSqlJson("pending_d1_sync", { attempts: 1, generation: 1 }, now);
      let d1Batches = 0;
      doObj.env.ERRORS_DB = new Proxy(origDoDb, {
        get(target, prop, receiver) {
          if (prop === "batch") {
            return async () => {
              d1Batches += 1;
              await new Promise((r) => setTimeout(r, 30));
              throw new Error("D1_ALARM_WAITER_OUTAGE_V16");
            };
          }
          return Reflect.get(target, prop, receiver);
        }
      });
      try {
        const firstFlush = doObj.flushPendingTerminalD1();
        const overlapAlarm = instance.alarm();
        await Promise.all([firstFlush, overlapAlarm]);
        // Only ONE D1 batch ran; the overlapping alarm respected the backoff written by firstFlush!
        expect(d1Batches).toBe(1);
        expect(await state.storage.getAlarm()).not.toBeNull();
        await state.storage.deleteAlarm();
      } finally {
        doObj.env.ERRORS_DB = origDoDb;
      }
    });
  });

  it("enforces Round 17 hardening: latest 200 PR comments, per-VM cleanup backoff on alarm, and immutable GitHub repo ID binding", async () => {
    const customEnv = makeEnv();
    const now = Date.now();

    // [f_3] PR detail endpoint returns the LATEST 200 cached comments in chronological order
    // (NOT stuck at the oldest 200 entries once a thread exceeds 200 entries).
    await env.ERRORS_DB.prepare(
      `INSERT INTO admin_pull_requests (
         repo, pr_number, title, body, state, draft, author_login, author_avatar,
         head_ref, head_sha, base_ref, base_sha, additions, deletions, changed_files,
         labels_json, html_url, created_at, updated_at, synced_at
       ) VALUES (?, ?, ?, ?, 'open', 0, 'alice', NULL, 'feat/long', 'sha_long_head', 'main', 'sha_long_base', 10, 2, 1, '[]', 'https://github.com/zeronsh/zeron/pull/901', ?, ?, ?)`
    )
      .bind("zeronsh/zeron", 901, "Long comment thread PR", "Body", now - 300_000, now, now)
      .run();
    const commentInsertStmts: D1PreparedStatement[] = [];
    for (let i = 1; i <= 205; i += 1) {
      commentInsertStmts.push(
        env.ERRORS_DB.prepare(
          `INSERT INTO admin_pr_comments (
             id, repo, pr_number, github_comment_id, kind, author_login, author_avatar,
             body, path, line, review_state, html_url, created_at, updated_at
           ) VALUES (?, ?, ?, ?, 'issue', 'alice', NULL, ?, NULL, NULL, NULL, NULL, ?, ?)`
        ).bind(
          `zeronsh/zeron#901:issue:${i}`,
          "zeronsh/zeron",
          901,
          10000 + i,
          `Comment #${i}`,
          now - 250_000 + i * 1000,
          now - 250_000 + i * 1000
        )
      );
    }
    await env.ERRORS_DB.batch(commentInsertStmts);
    const detailRes = await callAdmin(
      "https://admin.zeron.sh/api/prs/zeronsh/zeron/901",
      { method: "GET", headers: authHeaders() },
      customEnv
    );
    expect(detailRes.status).toBe(200);
    const detailBody = (await detailRes.json()) as { comments: { body: string }[] };
    expect(detailBody.comments).toHaveLength(200);
    expect(detailBody.comments[0]?.body).toBe("Comment #6");
    expect(detailBody.comments[199]?.body).toBe("Comment #205");

    // [f_4] Cleanup alarm MUST honor per-VM nextAttemptAt deadlines: an untried or earlier-due
    // sandbox MUST NOT pull a backed-off sandbox out of slow backoff!
    const { BoatProvider } = await import("../../src/cloud/providers/boat");
    await fetch("https://boat.test/__reset", { method: "POST" });
    const boat = new BoatProvider({ apiKey: customEnv.BOAT_API_KEY!, base: customEnv.BOAT_API_BASE });
    const backedOffId = (await boat.create({ machine: "small", ttlSeconds: 900, idempotencyKey: "r17-backed-off" })).sandboxId;
    const untriedId = (await boat.create({ machine: "small", ttlSeconds: 900, idempotencyKey: "r17-untried" })).sandboxId;
    const soonId = (await boat.create({ machine: "small", ttlSeconds: 900, idempotencyKey: "r17-soon" })).sandboxId;
    const laterId = (await boat.create({ machine: "small", ttlSeconds: 900, idempotencyKey: "r17-later" })).sandboxId;
    const boatEnv = customEnv;

    const baseTerminalState = (reviewId: string, boatSandboxId: string) => ({
      reviewId,
      repo: "zeronsh/zeron",
      prNumber: 42,
      headSha: "head222222222222222222222222222222222222",
      baseSha: "base111111111111111111111111111111111111",
      status: "completed",
      stage: "completed",
      mode: "quick",
      focus: null,
      model: "gpt-6.2-sol",
      provider: "openai_api",
      riskTier: "low",
      specialists: [],
      coverage: null,
      diffPatchId: null,
      commitPatchIds: [],
      carriedFromReviewId: null,
      carriedFromHeadSha: null,
      useBoatVm: true,
      boatSandboxId,
      boatVmStatus: "cleanup_pending",
      boatLogs: [],
      summary: "Done",
      prImpact: "low",
      score: 5,
      grade: "A+",
      penalty: 0,
      findings: [],
      droppedFindings: [],
      resolved: [],
      steps: [],
      usage: { inputTokens: 0, cachedInputTokens: 0, outputTokens: 0, reasoningTokens: 0, totalTokens: 0, llmCalls: 0, estimatedCostUsd: 0 },
      errorMessage: null,
      postedToGithubAt: null,
      postedReviewId: null,
      postedBy: null,
      startedAt: now,
      completedAt: now,
      lastHeartbeatAt: now,
      canceled: false
    });

    // Case A: mixed queue with one untried sandbox + one backed-off sandbox (+240s)
    const mixedStub = boatEnv.PR_REVIEWERS!.get(boatEnv.PR_REVIEWERS!.idFromName("rev/rev_cleanup_alarm_mixed_r17"));
    const futureBackoff = Date.now() + 240_000;
    await runInDurableObject(mixedStub, async (instance, state) => {
      const doObj = instance as unknown as {
        writeSqlJson(id: string, value: unknown, ts?: number): void;
        readSqlJson<T>(id: string): T | null;
      };
      doObj.writeSqlJson("current", baseTerminalState("rev_cleanup_alarm_mixed_r17", backedOffId), now);
      doObj.writeSqlJson(
        "pending_cleanup",
        {
          entries: [
            { sandboxId: backedOffId, role: "pr_exec", createdAt: now, nextAttemptAt: futureBackoff },
            { sandboxId: untriedId, role: "egress", createdAt: now }
          ],
          attempts: 3
        },
        now
      );
      await instance.alarm();
      const after = doObj.readSqlJson<{ entries: { sandboxId: string; nextAttemptAt?: number }[]; nextAttemptAt?: number }>("pending_cleanup");
      expect(after?.entries.map((e) => e.sandboxId)).toEqual([backedOffId]);
      expect(after?.entries[0]?.nextAttemptAt).toBe(futureBackoff);
      expect(after?.nextAttemptAt).toBe(futureBackoff);
      await state.storage.deleteAlarm();
    });
    const boatAfterMixed = (await (await fetch("https://boat.test/__state")).json()) as {
      calls: { method: string; path: string }[];
    };
    expect(boatAfterMixed.calls.filter((c) => c.method === "DELETE" && c.path.includes(untriedId))).toHaveLength(1);
    expect(boatAfterMixed.calls.filter((c) => c.method === "DELETE" && c.path.includes(backedOffId))).toHaveLength(0);

    // Case B: early-fired alarm with two backed-off sandboxes (+15s vs +240s) ONLY attempts the +15s one!
    const earlyStub = boatEnv.PR_REVIEWERS!.get(boatEnv.PR_REVIEWERS!.idFromName("rev/rev_cleanup_alarm_early_r17"));
    const soonDeadline = Date.now() + 15_000;
    const laterDeadline = Date.now() + 240_000;
    await runInDurableObject(earlyStub, async (instance, state) => {
      const doObj = instance as unknown as {
        writeSqlJson(id: string, value: unknown, ts?: number): void;
        readSqlJson<T>(id: string): T | null;
      };
      doObj.writeSqlJson("current", baseTerminalState("rev_cleanup_alarm_early_r17", laterId), now);
      doObj.writeSqlJson(
        "pending_cleanup",
        {
          entries: [
            { sandboxId: soonId, role: "egress", createdAt: now, nextAttemptAt: soonDeadline },
            { sandboxId: laterId, role: "pr_exec", createdAt: now, nextAttemptAt: laterDeadline }
          ],
          attempts: 2,
          nextAttemptAt: soonDeadline
        },
        now
      );
      await instance.alarm();
      const after = doObj.readSqlJson<{ entries: { sandboxId: string; nextAttemptAt?: number }[] }>("pending_cleanup");
      expect(after?.entries.map((e) => e.sandboxId)).toEqual([laterId]);
      expect(after?.entries[0]?.nextAttemptAt).toBe(laterDeadline);
      await state.storage.deleteAlarm();
    });
    const boatAfterEarly = (await (await fetch("https://boat.test/__state")).json()) as {
      calls: { method: string; path: string }[];
    };
    expect(boatAfterEarly.calls.filter((c) => c.method === "DELETE" && c.path.includes(soonId))).toHaveLength(1);
    expect(boatAfterEarly.calls.filter((c) => c.method === "DELETE" && c.path.includes(laterId))).toHaveLength(0);

    // [f_5] External repository approvals MUST bind to GitHub's immutable numeric repository ID:
    // replaced repositories under the same owner/name and legacy rows missing github_repo_id fail closed!
    const connectGh = await callAdmin(
      "https://admin.zeron.sh/api/connections/github/pat",
      {
        method: "POST",
        headers: authHeaders({ "content-type": "application/json" }),
        body: JSON.stringify({ token: "ghp_test_admin_personal_token_12345" })
      },
      customEnv
    );
    expect(connectGh.status).toBe(200);

    const approveExt = await callAdmin(
      "https://admin.zeron.sh/api/settings",
      {
        method: "PATCH",
        headers: authHeaders({ "content-type": "application/json" }),
        body: JSON.stringify({ syncedRepos: ["zeronsh/zeron", "alice-gh/no-bot-app", "alice-gh/personal-app"] })
      },
      customEnv
    );
    expect(approveExt.status).toBe(200);
    const storedVerified = await env.ERRORS_DB.prepare(
      "SELECT repo, github_repo_id FROM admin_verified_repos ORDER BY repo ASC"
    ).all<{ repo: string; github_repo_id: number | null }>();
    expect(storedVerified.results).toEqual([
      { repo: "alice-gh/no-bot-app", github_repo_id: 5002 },
      { repo: "alice-gh/personal-app", github_repo_id: 5001 }
    ]);

    const { getBotTokenForRepo } = await import("../../src/admin-github");
    const { loadAdminSettings } = await import("../../src/admin-settings");
    expect((await getBotTokenForRepo(customEnv, { repo: "alice-gh/no-bot-app", permissions: "read" })).ok).toBe(true);
    expect((await getBotTokenForRepo(customEnv, { repo: "alice-gh/personal-app", permissions: "read" })).ok).toBe(true);

    // Replace alice-gh/no-bot-app with a brand-new private repo (id=9999) still owned by @alice-gh:
    await fetch("https://api.github.com/__set_no_bot_repo_id", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ repoId: 9999 })
    });
    const replacedTok = await getBotTokenForRepo(customEnv, { repo: "alice-gh/no-bot-app", permissions: "read" });
    expect(replacedTok.ok).toBe(false);
    if (!replacedTok.ok) {
      expect(replacedTok.error).toContain("9999");
      expect(replacedTok.error).toContain("5002");
    }

    // Legacy approval row with github_repo_id = NULL MUST also fail closed and be excluded from active settings!
    await env.ERRORS_DB.prepare(
      "UPDATE admin_verified_repos SET github_repo_id = NULL WHERE repo = ?"
    )
      .bind("alice-gh/no-bot-app")
      .run();
    const legacyTok = await getBotTokenForRepo(customEnv, { repo: "alice-gh/no-bot-app", permissions: "read" });
    expect(legacyTok.ok).toBe(false);
    if (!legacyTok.ok) {
      expect(legacyTok.error).toContain("re-verified");
    }
    const settingsWithLegacy = await loadAdminSettings(customEnv);
    expect(settingsWithLegacy.syncedRepos).not.toContain("alice-gh/no-bot-app");

    // Re-verifying via PATCH /api/settings binds the new immutable repo ID (9999) and restores access!
    const reverifyRes = await callAdmin(
      "https://admin.zeron.sh/api/settings",
      {
        method: "PATCH",
        headers: authHeaders({ "content-type": "application/json" }),
        body: JSON.stringify({ syncedRepos: ["zeronsh/zeron", "alice-gh/no-bot-app"] })
      },
      customEnv
    );
    expect(reverifyRes.status).toBe(200);
    const reVerifiedRow = await env.ERRORS_DB.prepare(
      "SELECT repo, github_repo_id FROM admin_verified_repos ORDER BY repo ASC"
    ).all<{ repo: string; github_repo_id: number | null }>();
    // alice-gh/personal-app was removed from syncedRepos so its stale approval was revoked atomically!
    expect(reVerifiedRow.results).toEqual([{ repo: "alice-gh/no-bot-app", github_repo_id: 9999 }]);
    expect((await getBotTokenForRepo(customEnv, { repo: "alice-gh/no-bot-app", permissions: "read" })).ok).toBe(true);
    expect((await getBotTokenForRepo(customEnv, { repo: "alice-gh/personal-app", permissions: "read" })).ok).toBe(false);
  });
});



