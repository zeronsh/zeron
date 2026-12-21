/**
 * PR Review Dashboard API & shared service operations (used by both the
 * `admin.zeron.sh` web UI and the `admin.zeron.sh/mcp` server).
 *
 * Routes:
 *   GET  /api/prs
 *   POST /api/prs/sync
 *   GET  /api/prs/:owner/:repo/:number
 *   POST /api/prs/:owner/:repo/:number/reviews
 *   GET  /api/prs/:owner/:repo/:number/reviews/:reviewId
 *   POST /api/prs/:owner/:repo/:number/reviews/:reviewId/cancel
 *   POST /api/prs/:owner/:repo/:number/comments
 *   POST /api/prs/:owner/:repo/:number/github-review
 *   POST /webhooks/github
 */
import { checkAdminCsrf, constantTimeEqualStrings, randomToken, resolveAdminAuth, type AdminActor } from "./admin-auth";
import { getChatGptConnectionStatus } from "./admin-chatgpt";
import { sha256Base64Url } from "./admin-crypto";
import {
  comparePullRequestFilesChecked,
  fetchSinglePullRequest,
  findGitHubPullReviewByMarker,
  getAdminGithubConnectionStatus,
  getBotTokenForRepo,
  isValidRepoName,
  listPullRequestCommentsChecked,
  listPullRequestFilesChecked,
  listRepoPullRequests,
  postGitHubInlineComment,
  postGitHubIssueComment,
  resolveCommentPostingToken,
  resolveGitHubBotIdentity,
  submitGitHubPullReview,
  type GitHubPrCommentItem,
  type GitHubPrSummary
} from "./admin-github";
import { isValidReasoningEffort, loadAdminSettings, type BoatMachineClass, type ReasoningEffort } from "./admin-settings";
import type { Env } from "./env";
import { type ReviewUsageSummary } from "./pr-review-cost";
import {
  formatFindingInlineComment,
  formatGitHubReviewMarkdown,
  gradeFindings,
  type DroppedFinding,
  type PrFileSummary,
  type ResolvedFinding,
  type ReviewCoverage,
  type ReviewDepth,
  type ReviewFinding,
  type SpecialistKind
} from "./pr-review-grade";
import {
  computeCompareRebaseSignature,
  computePrRebaseSignature,
  remapCarriedFindingsForRebase,
  verifyPatchIdenticalRebase,
  type CommitPatchFingerprint,
  type PrRebaseSignature
} from "./pr-review-rebase";
import type { BoatVmLogEntry, ReviewStepEntry, StartReviewPayload } from "./pr-reviewer-do";
import { readCapped } from "./read-capped";

export interface SyncedPullRequestView {
  readonly repo: string;
  readonly prNumber: number;
  readonly githubId: number | null;
  readonly title: string;
  readonly body: string;
  readonly state: "open" | "closed" | "merged";
  readonly draft: boolean;
  readonly authorLogin: string;
  readonly authorAvatar: string | null;
  readonly headRef: string;
  readonly headSha: string;
  readonly baseRef: string;
  readonly baseSha: string;
  readonly additions: number;
  readonly deletions: number;
  readonly changedFiles: number;
  readonly labels: readonly string[];
  readonly reviewDecision: string | null;
  readonly htmlUrl: string;
  readonly latestReviewId: string | null;
  readonly latestScore: number | null;
  readonly latestGrade: string | null;
  readonly openP0Count: number;
  readonly openP1Count: number;
  readonly openP2Count: number;
  readonly totalReviewTokens: number;
  readonly totalReviewCostUsd: number;
  readonly reviewCount: number;
  readonly createdAt: number;
  readonly updatedAt: number;
  readonly syncedAt: number;
}

export interface PrReviewRunView {
  readonly id: string;
  readonly repo: string;
  readonly prNumber: number;
  readonly headSha: string;
  readonly baseSha: string;
  readonly status: "queued" | "running" | "completed" | "failed" | "canceled";
  readonly stage: string;
  readonly mode: ReviewDepth;
  readonly focus: string | null;
  readonly model: string;
  readonly provider: string;
  readonly riskTier: string | null;
  readonly specialists: readonly string[];
  readonly coverage: ReviewCoverage | null;
  readonly diffPatchId: string | null;
  readonly commitPatchIds: readonly CommitPatchFingerprint[];
  readonly carriedFromReviewId: string | null;
  readonly carriedFromHeadSha: string | null;
  readonly useBoatVm: boolean;
  readonly boatSandboxId: string | null;
  readonly boatVmStatus: string | null;
  readonly boatLogs: readonly BoatVmLogEntry[];
  readonly summary: string | null;
  readonly prImpact: string | null;
  readonly score: number | null;
  readonly grade: string | null;
  readonly penalty: number | null;
  readonly findings: readonly ReviewFinding[];
  readonly droppedFindings: readonly DroppedFinding[];
  readonly resolved: readonly ResolvedFinding[];
  readonly steps: readonly ReviewStepEntry[];
  readonly usage: ReviewUsageSummary;
  readonly errorMessage: string | null;
  readonly triggeredByUserId: string;
  readonly triggeredByEmail: string;
  readonly postedToGithubAt: number | null;
  readonly postedReviewId: string | null;
  readonly postedBy: string | null;
  readonly createdAt: number;
  readonly startedAt: number | null;
  readonly completedAt: number | null;
}

export interface PrCommentView {
  readonly id: string;
  readonly repo: string;
  readonly prNumber: number;
  readonly githubCommentId: number | null;
  readonly kind: "issue" | "inline" | "review";
  readonly authorLogin: string;
  readonly authorAvatar: string | null;
  readonly body: string;
  readonly path: string | null;
  readonly line: number | null;
  readonly reviewState: string | null;
  readonly htmlUrl: string | null;
  readonly postedViaAdmin: boolean;
  readonly createdAt: number;
  readonly updatedAt: number;
}

const json = (body: unknown, status = 200): Response =>
  new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json; charset=utf-8", "cache-control": "no-store" }
  });

const safeJson = <T>(raw: string | null | undefined, fallback: T): T => {
  if (!raw) return fallback;
  try {
    return JSON.parse(raw) as T;
  } catch {
    return fallback;
  }
};

interface PrRow {
  repo: string;
  pr_number: number;
  github_id: number | null;
  title: string;
  body: string;
  state: string;
  draft: number;
  author_login: string;
  author_avatar: string | null;
  head_ref: string;
  head_sha: string;
  base_ref: string;
  base_sha: string;
  additions: number;
  deletions: number;
  changed_files: number;
  labels_json: string;
  review_decision: string | null;
  html_url: string;
  latest_review_id: string | null;
  latest_score: number | null;
  latest_grade: string | null;
  open_p0_count: number;
  open_p1_count: number;
  open_p2_count: number;
  total_review_tokens?: number | null;
  total_review_cost_usd?: number | null;
  review_count?: number | null;
  created_at: number;
  updated_at: number;
  synced_at: number;
}

const rowToPrView = (row: PrRow): SyncedPullRequestView => ({
  repo: row.repo,
  prNumber: row.pr_number,
  githubId: row.github_id,
  title: row.title,
  body: row.body,
  state: row.state === "merged" ? "merged" : row.state === "closed" ? "closed" : "open",
  draft: row.draft !== 0,
  authorLogin: row.author_login,
  authorAvatar: row.author_avatar,
  headRef: row.head_ref,
  headSha: row.head_sha,
  baseRef: row.base_ref,
  baseSha: row.base_sha,
  additions: row.additions,
  deletions: row.deletions,
  changedFiles: row.changed_files,
  labels: safeJson<string[]>(row.labels_json, []),
  reviewDecision: row.review_decision,
  htmlUrl: row.html_url,
  latestReviewId: row.latest_review_id,
  latestScore: row.latest_score,
  latestGrade: row.latest_grade,
  openP0Count: row.open_p0_count,
  openP1Count: row.open_p1_count,
  openP2Count: row.open_p2_count,
  totalReviewTokens: Number(row.total_review_tokens ?? 0) || 0,
  totalReviewCostUsd: Number(row.total_review_cost_usd ?? 0) || 0,
  reviewCount: Number(row.review_count ?? 0) || 0,
  createdAt: row.created_at,
  updatedAt: row.updated_at,
  syncedAt: row.synced_at
});

interface ReviewRow {
  id: string;
  repo: string;
  pr_number: number;
  head_sha: string;
  base_sha: string;
  status: string;
  stage: string;
  mode: string;
  focus: string | null;
  model: string;
  provider: string;
  risk_tier: string | null;
  specialists_json: string;
  coverage_json?: string | null;
  diff_patch_id?: string | null;
  commit_patch_ids_json?: string | null;
  carried_from_review_id?: string | null;
  carried_from_head_sha?: string | null;
  use_boat_vm: number;
  boat_sandbox_id: string | null;
  boat_vm_status: string | null;
  boat_logs_json: string;
  summary: string | null;
  pr_impact: string | null;
  score: number | null;
  grade: string | null;
  penalty: number | null;
  findings_json: string;
  dropped_findings_json: string;
  resolved_json: string;
  steps_json: string;
  input_tokens?: number | null;
  cached_input_tokens?: number | null;
  output_tokens?: number | null;
  reasoning_tokens?: number | null;
  total_tokens?: number | null;
  llm_calls?: number | null;
  estimated_cost_usd?: number | null;
  error_message: string | null;
  triggered_by_user_id: string;
  triggered_by_email: string;
  posted_to_github_at: number | null;
  posted_review_id: string | null;
  posted_by: string | null;
  created_at: number;
  started_at: number | null;
  completed_at: number | null;
}

const parseCoverageJson = (raw: string | null | undefined): ReviewCoverage | null => {
  if (!raw || raw === "{}") return null;
  const parsed = safeJson<Record<string, unknown> | null>(raw, null);
  if (!parsed || typeof parsed !== "object" || Array.isArray(parsed) || Object.keys(parsed).length === 0) {
    return null;
  }
  if (typeof parsed.effectiveMode !== "string") return null;
  return parsed as unknown as ReviewCoverage;
};

const normalizePublicReviewStage = (stage: string): string => {
  if (stage.startsWith("carry_claim:") || stage.startsWith("carry_posting:")) return "posting";
  if (stage === "carry_posting_canceled") return "canceled";
  if (stage === "carry_posting_failed") return "failed";
  return stage;
};

const rowToReviewView = (row: ReviewRow): PrReviewRunView => ({
  id: row.id,
  repo: row.repo,
  prNumber: row.pr_number,
  headSha: row.head_sha,
  baseSha: row.base_sha,
  status: row.status as PrReviewRunView["status"],
  stage: normalizePublicReviewStage(row.stage),
  mode: (row.mode === "quick" || row.mode === "deep" ? row.mode : "full") as ReviewDepth,
  focus: row.focus,
  model: row.model,
  provider: row.provider,
  riskTier: row.risk_tier,
  specialists: safeJson<string[]>(row.specialists_json, []),
  coverage: parseCoverageJson(row.coverage_json),
  diffPatchId: row.diff_patch_id ?? null,
  commitPatchIds: safeJson<CommitPatchFingerprint[]>(row.commit_patch_ids_json, []),
  carriedFromReviewId: row.carried_from_review_id ?? null,
  carriedFromHeadSha: row.carried_from_head_sha ?? null,
  useBoatVm: row.use_boat_vm !== 0,
  boatSandboxId: row.boat_sandbox_id,
  boatVmStatus: row.boat_vm_status,
  boatLogs: safeJson<BoatVmLogEntry[]>(row.boat_logs_json, []),
  summary: row.summary,
  prImpact: row.pr_impact,
  score: row.score,
  grade: row.grade,
  penalty: row.penalty,
  findings: safeJson<ReviewFinding[]>(row.findings_json, []),
  droppedFindings: safeJson<DroppedFinding[]>(row.dropped_findings_json, []),
  resolved: safeJson<ResolvedFinding[]>(row.resolved_json, []),
  steps: safeJson<ReviewStepEntry[]>(row.steps_json, []),
  usage: {
    inputTokens: Number(row.input_tokens ?? 0) || 0,
    cachedInputTokens: Number(row.cached_input_tokens ?? 0) || 0,
    outputTokens: Number(row.output_tokens ?? 0) || 0,
    reasoningTokens: Number(row.reasoning_tokens ?? 0) || 0,
    totalTokens: Number(row.total_tokens ?? 0) || 0,
    llmCalls: Number(row.llm_calls ?? 0) || 0,
    estimatedCostUsd: Number(row.estimated_cost_usd ?? 0) || 0
  },
  errorMessage: row.error_message,
  triggeredByUserId: row.triggered_by_user_id,
  triggeredByEmail: row.triggered_by_email,
  postedToGithubAt: row.posted_to_github_at,
  postedReviewId: row.posted_review_id,
  postedBy: row.posted_by,
  createdAt: row.created_at,
  startedAt: row.started_at,
  completedAt: row.completed_at
});

const STALE_QUEUED_NO_DO_MS = 30_000;
const STALE_UNREACHABLE_REVIEW_MS = 15 * 60_000;

const lastReviewActivityMs = (row: Pick<ReviewRow, "steps_json" | "started_at" | "created_at">): number => {
  const steps = safeJson<ReviewStepEntry[]>(row.steps_json, []);
  const lastStepTs = steps.length > 0 ? steps[steps.length - 1]!.ts : 0;
  return Math.max(lastStepTs || 0, row.started_at ?? 0, row.created_at ?? 0);
};

const markOrphanedReviewFailedInD1 = async (
  db: D1Database,
  row: Pick<ReviewRow, "id" | "stage" | "steps_json" | "started_at" | "created_at">,
  message: string,
  nowMs: number
): Promise<boolean> => {
  const steps = safeJson<ReviewStepEntry[]>(row.steps_json, []);
  steps.push({ ts: nowMs, stage: "failed", message });
  const observedStartedAt = row.started_at ?? row.created_at;
  // Compare-and-swap on the exact observed stage and start timestamp so a delayed status check
  // on an expired carry claim can NEVER fail a freshly reclaimed running claim.
  const res = await db
    .prepare(
      `UPDATE admin_pr_reviews
       SET status = 'failed',
           stage = CASE
             WHEN stage LIKE 'carry_posting:%' OR stage = 'posting' OR stage = 'carry_posting_failed'
             THEN 'carry_posting_failed'
             WHEN stage LIKE 'carry_claim:%' OR stage = 'carry_claim_failed'
             THEN 'carry_claim_failed'
             ELSE 'failed'
           END,
           error_message = ?,
           completed_at = ?,
           steps_json = ?
       WHERE id = ?
         AND status IN ('queued', 'running')
         AND stage = ?
         AND COALESCE(started_at, created_at) = ?`
    )
    .bind(message, nowMs, JSON.stringify(steps.slice(-80)), row.id, row.stage, observedStartedAt)
    .run()
    .catch(() => null);
  return (res?.meta?.changes ?? 0) === 1;
};

const CARRY_CLAIM_STALE_MS = 60_000;

class CarryRevisionAbortError extends Error {
  readonly stepMessage: string;
  readonly stepDetail?: string;
  readonly retryable: boolean;
  constructor(message: string, detail?: string, retryable = false) {
    super(message);
    this.name = "CarryRevisionAbortError";
    this.stepMessage = message;
    this.stepDetail = detail;
    this.retryable = retryable;
  }
}

class ApprovalRevisionError extends Error {
  readonly status: number;
  constructor(status: number, message: string) {
    super(message);
    this.name = "ApprovalRevisionError";
    this.status = status;
  }
}

const reconcileActiveReviews = async (
  env: Env,
  rows: readonly Pick<ReviewRow, "id" | "status" | "stage" | "steps_json" | "started_at" | "created_at">[],
  nowMs = Date.now()
): Promise<boolean> => {
  if (!env.ERRORS_DB) return false;
  const active = rows.filter((r) => r.status === "queued" || r.status === "running");
  if (active.length === 0) return false;

  let changed = false;
  await Promise.all(
    active.slice(0, 10).map(async (row) => {
      const lastActivity = lastReviewActivityMs(row);
      const idleMs = Math.max(0, nowMs - lastActivity);
      // Inline rebase-carry claim rows run without a PrReviewer DO; reconcile by staleness only.
      if (row.id.startsWith("rev_carry_")) {
        if (idleMs >= CARRY_CLAIM_STALE_MS) {
          const updated = await markOrphanedReviewFailedInD1(
            env.ERRORS_DB!,
            row,
            "Rebase carry claim timed out before finishing. Trigger carry again to retry safely.",
            nowMs
          );
          if (updated) changed = true;
        }
        return;
      }
      if (env.PR_REVIEWERS) {
        try {
          const stub = env.PR_REVIEWERS.get(env.PR_REVIEWERS.idFromName(`rev/${row.id}`));
          const res = await stub.fetch("https://pr-reviewer.internal/status");
          if (res.ok) {
            const live = (await res.json()) as { status?: string };
            if (live.status && live.status !== "queued" && live.status !== "running") {
              changed = true;
            }
            return;
          }
          if (res.status === 404 && idleMs >= STALE_QUEUED_NO_DO_MS) {
            await markOrphanedReviewFailedInD1(
              env.ERRORS_DB!,
              row,
              `Review never started or worker state was lost while in stage '${row.stage}'. Click Retry to run again.`,
              nowMs
            );
            changed = true;
            return;
          }
        } catch {
          // Fall through to timestamp-based staleness check
        }
      }
      if (idleMs >= STALE_UNREACHABLE_REVIEW_MS) {
        await markOrphanedReviewFailedInD1(
          env.ERRORS_DB!,
          row,
          `Review timed out after ${Math.max(1, Math.round(idleMs / 60_000))}m without progress in stage '${row.stage}'. Click Retry to run again.`,
          nowMs
        );
        changed = true;
      }
    })
  );
  return changed;
};

const buildUpsertSyncedPrStmt = (
  db: D1Database,
  repo: string,
  pr: GitHubPrSummary,
  nowMs: number,
  expectedSyncedAt?: number,
  returningSyncedAt = false
): D1PreparedStatement => {
  const fenceClause =
    typeof expectedSyncedAt === "number" ? `\n       WHERE admin_pull_requests.synced_at <= ?` : "";
  const returningClause = returningSyncedAt ? "\n       RETURNING synced_at" : "";
  const binds: unknown[] = [
    repo,
    pr.number,
    pr.id,
    pr.title,
    pr.body.slice(0, 30_000),
    pr.state,
    pr.draft ? 1 : 0,
    pr.authorLogin,
    pr.authorAvatar,
    pr.headRef,
    pr.headSha,
    pr.baseRef,
    pr.baseSha,
    pr.additions,
    pr.deletions,
    pr.changedFiles,
    JSON.stringify(pr.labels),
    pr.htmlUrl,
    pr.createdAt,
    pr.updatedAt,
    nowMs
  ];
  if (typeof expectedSyncedAt === "number") {
    binds.push(expectedSyncedAt);
  }
  return db
    .prepare(
      `INSERT INTO admin_pull_requests
         (repo, pr_number, github_id, title, body, state, draft, author_login, author_avatar,
          head_ref, head_sha, base_ref, base_sha, additions, deletions, changed_files,
          labels_json, html_url, created_at, updated_at, synced_at)
       VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
       ON CONFLICT(repo, pr_number) DO UPDATE SET
         latest_review_id = CASE
           WHEN (admin_pull_requests.head_sha != '' AND admin_pull_requests.head_sha != excluded.head_sha)
             OR (admin_pull_requests.base_sha != '' AND excluded.base_sha != '' AND admin_pull_requests.base_sha != excluded.base_sha)
           THEN NULL
           ELSE admin_pull_requests.latest_review_id
         END,
         latest_score = CASE
           WHEN (admin_pull_requests.head_sha != '' AND admin_pull_requests.head_sha != excluded.head_sha)
             OR (admin_pull_requests.base_sha != '' AND excluded.base_sha != '' AND admin_pull_requests.base_sha != excluded.base_sha)
           THEN NULL
           ELSE admin_pull_requests.latest_score
         END,
         latest_grade = CASE
           WHEN (admin_pull_requests.head_sha != '' AND admin_pull_requests.head_sha != excluded.head_sha)
             OR (admin_pull_requests.base_sha != '' AND excluded.base_sha != '' AND admin_pull_requests.base_sha != excluded.base_sha)
           THEN NULL
           ELSE admin_pull_requests.latest_grade
         END,
         open_p0_count = CASE
           WHEN (admin_pull_requests.head_sha != '' AND admin_pull_requests.head_sha != excluded.head_sha)
             OR (admin_pull_requests.base_sha != '' AND excluded.base_sha != '' AND admin_pull_requests.base_sha != excluded.base_sha)
           THEN 0
           ELSE admin_pull_requests.open_p0_count
         END,
         open_p1_count = CASE
           WHEN (admin_pull_requests.head_sha != '' AND admin_pull_requests.head_sha != excluded.head_sha)
             OR (admin_pull_requests.base_sha != '' AND excluded.base_sha != '' AND admin_pull_requests.base_sha != excluded.base_sha)
           THEN 0
           ELSE admin_pull_requests.open_p1_count
         END,
         open_p2_count = CASE
           WHEN (admin_pull_requests.head_sha != '' AND admin_pull_requests.head_sha != excluded.head_sha)
             OR (admin_pull_requests.base_sha != '' AND excluded.base_sha != '' AND admin_pull_requests.base_sha != excluded.base_sha)
           THEN 0
           ELSE admin_pull_requests.open_p2_count
         END,
         github_id = excluded.github_id,
         title = excluded.title,
         body = excluded.body,
         state = excluded.state,
         draft = excluded.draft,
         author_login = excluded.author_login,
         author_avatar = excluded.author_avatar,
         head_ref = excluded.head_ref,
         head_sha = excluded.head_sha,
         base_ref = excluded.base_ref,
         base_sha = excluded.base_sha,
         additions = CASE WHEN excluded.additions > 0 OR excluded.deletions > 0 OR excluded.changed_files > 0 THEN excluded.additions ELSE admin_pull_requests.additions END,
         deletions = CASE WHEN excluded.additions > 0 OR excluded.deletions > 0 OR excluded.changed_files > 0 THEN excluded.deletions ELSE admin_pull_requests.deletions END,
         changed_files = CASE WHEN excluded.additions > 0 OR excluded.deletions > 0 OR excluded.changed_files > 0 THEN excluded.changed_files ELSE admin_pull_requests.changed_files END,
         labels_json = excluded.labels_json,
         html_url = excluded.html_url,
         updated_at = excluded.updated_at,
         synced_at = MAX(excluded.synced_at, admin_pull_requests.synced_at + 1)${fenceClause}${returningClause}`
    )
    .bind(...binds);
};

const buildInsertIgnorePrStmt = (
  db: D1Database,
  repo: string,
  pr: GitHubPrSummary,
  nowMs: number,
  returningSyncedAt = false
): D1PreparedStatement =>
  db
    .prepare(
      `INSERT OR IGNORE INTO admin_pull_requests
         (repo, pr_number, github_id, title, body, state, draft, author_login, author_avatar,
          head_ref, head_sha, base_ref, base_sha, additions, deletions, changed_files,
          labels_json, html_url, created_at, updated_at, synced_at)
       VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)${returningSyncedAt ? "\n       RETURNING synced_at" : ""}`
    )
    .bind(
      repo,
      pr.number,
      pr.id,
      pr.title,
      pr.body.slice(0, 30_000),
      pr.state,
      pr.draft ? 1 : 0,
      pr.authorLogin,
      pr.authorAvatar,
      pr.headRef,
      pr.headSha,
      pr.baseRef,
      pr.baseSha,
      pr.additions,
      pr.deletions,
      pr.changedFiles,
      JSON.stringify(pr.labels),
      pr.htmlUrl,
      pr.createdAt,
      pr.updatedAt,
      nowMs
    );

export const upsertSyncedPr = async (
  db: D1Database,
  repo: string,
  pr: GitHubPrSummary,
  nowMs: number,
  options?: { readonly expectedSyncedAt?: number | null }
): Promise<{ readonly applied: boolean; readonly syncedAt: number | null }> => {
  if (options && "expectedSyncedAt" in options && options.expectedSyncedAt === null) {
    // Row did not exist prior to this fetch: insert-only so a newer concurrent sync is never regressed.
    const row = await buildInsertIgnorePrStmt(db, repo, pr, nowMs, true).first<{ synced_at: number }>();
    return row ? { applied: true, syncedAt: row.synced_at } : { applied: false, syncedAt: null };
  }
  const row = await buildUpsertSyncedPrStmt(db, repo, pr, nowMs, options?.expectedSyncedAt ?? undefined, true).first<{
    synced_at: number;
  }>();
  return row ? { applied: true, syncedAt: row.synced_at } : { applied: false, syncedAt: null };
};

const runBatchedD1 = async (
  db: D1Database,
  stmts: readonly D1PreparedStatement[]
): Promise<D1Result[]> => {
  const results: D1Result[] = [];
  const chunkSize = 40;
  for (let i = 0; i < stmts.length; i += chunkSize) {
    const chunkRes = await db.batch([...stmts.slice(i, i + chunkSize)]);
    results.push(...chunkRes);
  }
  return results;
};

interface CheckedCommentsSnapshot {
  readonly comments: readonly GitHubPrCommentItem[];
  readonly completeKinds: {
    readonly issue: boolean;
    readonly inline: boolean;
    readonly review: boolean;
  };
}

/**
 * Apply a pre-fetched GitHub comment snapshot to D1 strictly fenced against the owning
 * PR row's monotonic `synced_at` generation so an older in-flight snapshot can never
 * recreate deleted comments or prune comments written by a newer sync/post.
 */
const canonicalRepoKey = (raw: string): string => raw.trim().toLowerCase();

const prCommentGenKey = (repo: string, prNumber: number): string =>
  `pr_comment_gen:${canonicalRepoKey(repo)}:${prNumber}`;

const readPrCommentGen = async (db: D1Database, repo: string, prNumber: number): Promise<number | null> => {
  const row = await db
    .prepare(`SELECT expires_at AS gen FROM admin_refresh_locks WHERE connection_id = ?1`)
    .bind(prCommentGenKey(repo, prNumber))
    .first<{ gen: number }>()
    .catch(() => null);
  return typeof row?.gen === "number" ? row.gen : null;
};

const buildBumpPrCommentGenStmt = (
  db: D1Database,
  repo: string,
  prNumber: number,
  nowMs: number,
  ownerTag = "post"
): D1PreparedStatement =>
  db
    .prepare(
      `INSERT INTO admin_refresh_locks (connection_id, owner_id, expires_at)
       VALUES (?1, ?2, ?3)
       ON CONFLICT(connection_id) DO UPDATE SET
         owner_id = excluded.owner_id,
         expires_at = MAX(admin_refresh_locks.expires_at + 1, excluded.expires_at)`
    )
    .bind(prCommentGenKey(repo, prNumber), ownerTag, nowMs);

const applyPrCommentsSnapshotToD1 = async (
  db: D1Database,
  repo: string,
  prNumber: number,
  snapshot: CheckedCommentsSnapshot,
  expectedCommentGen: number | null,
  nowMs: number
): Promise<{ readonly applied: boolean; readonly commentGen: number | null }> => {
  const genKey = prCommentGenKey(repo, prNumber);
  const nextGen = Math.max((expectedCommentGen ?? 0) + 1, nowMs);

  // Atomically CAS-advance the dedicated per-PR comment generation so metadata-only PR syncs
  // never discard comment refreshes, while concurrent comment syncs or local GitHub comment/review
  // posts still fence older in-flight comment snapshots cleanly.
  const claimRes =
    expectedCommentGen === null
      ? await db
          .prepare(
            `INSERT OR IGNORE INTO admin_refresh_locks (connection_id, owner_id, expires_at)
             VALUES (?1, 'comment_sync', ?2)`
          )
          .bind(genKey, nextGen)
          .run()
      : await db
          .prepare(
            `UPDATE admin_refresh_locks
             SET owner_id = 'comment_sync', expires_at = ?2
             WHERE connection_id = ?1 AND expires_at = ?3`
          )
          .bind(genKey, nextGen, expectedCommentGen)
          .run();
  if ((claimRes.meta?.changes ?? 0) !== 1) {
    return { applied: false, commentGen: null };
  }

  const stmts: D1PreparedStatement[] = [];
  const liveIdsByKind: Record<"issue" | "inline" | "review", Set<string>> = {
    issue: new Set<string>(),
    inline: new Set<string>(),
    review: new Set<string>()
  };

  for (const c of snapshot.comments) {
    const id = `gh_${c.kind}_${c.githubCommentId}`;
    liveIdsByKind[c.kind].add(id);
    stmts.push(
      db
        .prepare(
          `INSERT INTO admin_pr_comments
             (id, repo, pr_number, github_comment_id, kind, author_login, author_avatar, body, path, line, review_state, html_url, posted_via_admin, created_at, updated_at)
           SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, 0, ?13, ?14
           WHERE EXISTS (
             SELECT 1 FROM admin_refresh_locks
             WHERE connection_id = ?15 AND expires_at = ?16
           )
           ON CONFLICT(id) DO UPDATE SET
             body = excluded.body,
             review_state = excluded.review_state,
             updated_at = excluded.updated_at
           WHERE EXISTS (
             SELECT 1 FROM admin_refresh_locks
             WHERE connection_id = ?15 AND expires_at = ?16
           )`
        )
        .bind(
          id,
          repo,
          prNumber,
          c.githubCommentId,
          c.kind,
          c.authorLogin,
          c.authorAvatar,
          c.body.slice(0, 20_000),
          c.path,
          c.line,
          c.reviewState,
          c.htmlUrl,
          c.createdAt,
          c.updatedAt,
          genKey,
          nextGen
        )
    );
  }

  // Only prune deleted GitHub comments for streams whose pagination completed cleanly with no errors,
  // and guard every DELETE by the same dedicated comment generation fence.
  const completeKinds = (["issue", "inline", "review"] as const).filter((k) => snapshot.completeKinds[k]);
  if (completeKinds.length > 0) {
    const cached = await db
      .prepare(`SELECT id, kind FROM admin_pr_comments WHERE repo = ? AND pr_number = ?`)
      .bind(repo, prNumber)
      .all<{ id: string; kind: string }>()
      .catch(() => ({ results: [] as { id: string; kind: string }[] }));
    const completeSet = new Set<string>(completeKinds);
    for (const row of cached.results) {
      if (!completeSet.has(row.kind)) continue;
      const kind = row.kind as "issue" | "inline" | "review";
      if (!liveIdsByKind[kind].has(row.id)) {
        stmts.push(
          db
            .prepare(
              `DELETE FROM admin_pr_comments
               WHERE id = ?1 AND repo = ?2 AND pr_number = ?3
                 AND EXISTS (
                   SELECT 1 FROM admin_refresh_locks
                   WHERE connection_id = ?4 AND expires_at = ?5
                 )`
            )
            .bind(row.id, repo, prNumber, genKey, nextGen)
        );
      }
    }
  }

  if (stmts.length > 0) {
    await runBatchedD1(db, stmts);
  }
  const finalGen = await readPrCommentGen(db, repo, prNumber);
  return { applied: finalGen === nextGen, commentGen: finalGen };
};

// ── Shared Service Functions (HTTP + MCP) ────────────────────────────────────

export const syncPullRequestsService = async (
  env: Env,
  options: {
    readonly repos?: readonly string[];
    readonly state?: "open" | "closed" | "all";
    readonly prNumber?: number;
    readonly limitPerRepo?: number;
    readonly adminOrigin?: string;
  } = {},
  nowMs = Date.now()
): Promise<{
  readonly ok: true;
  readonly syncedRepos: readonly string[];
  readonly syncedCount: number;
  readonly carriedReviewIds?: readonly string[];
  readonly errors: readonly { readonly repo: string; readonly error: string }[];
}> => {
  if (!env.ERRORS_DB) throw new Error("ERRORS_DB is not configured.");
  const settings = await loadAdminSettings(env);
  const rawRepos = options.repos && options.repos.length > 0 ? options.repos : settings.syncedRepos;
  const targetRepos = Array.from(
    new Set(
      rawRepos
        .map((r) => canonicalRepoKey(r))
        .filter((r) => isValidRepoName(r))
    )
  );

  const syncedRepos: string[] = [];
  const carriedReviewIds: string[] = [];
  const errors: { repo: string; error: string }[] = [];
  let syncedCount = 0;

  for (const repo of targetRepos) {
    const bot = await getBotTokenForRepo(env, { repo, permissions: "read" });
    if (!bot.ok) {
      errors.push({ repo, error: bot.error });
      continue;
    }

    if (options.prNumber) {
      const MAX_SINGLE_PR_SYNC_CAS_RETRIES = 3;
      let savedPr: GitHubPrSummary | null = null;
      let fetchFailedError: string | null = null;

      for (let attempt = 0; attempt < MAX_SINGLE_PR_SYNC_CAS_RETRIES; attempt++) {
        const priorPrSnap = await env.ERRORS_DB.prepare(
          `SELECT synced_at FROM admin_pull_requests WHERE repo = ? AND pr_number = ?`
        )
          .bind(repo, options.prNumber)
          .first<{ synced_at: number }>();
        const expectedSyncedAt = priorPrSnap ? priorPrSnap.synced_at : null;

        const single = await fetchSinglePullRequest(bot.token, repo, options.prNumber);
        if (!single.ok) {
          fetchFailedError = single.error;
          break;
        }
        const upsertRes = await upsertSyncedPr(env.ERRORS_DB, repo, single.pr, nowMs, { expectedSyncedAt });
        if (upsertRes.applied) {
          savedPr = single.pr;
          break;
        }
      }

      if (!savedPr) {
        errors.push({
          repo,
          error:
            fetchFailedError ??
            `PR ${repo}#${options.prNumber} snapshot write conflicted with concurrent updates after ${MAX_SINGLE_PR_SYNC_CAS_RETRIES} attempts.`
        });
        continue;
      }

      // Apply the comment snapshot under its own monotonic comment generation so concurrent
      // metadata-only repo syncs never discard comment refreshes, and retry if another comment
      // writer advanced the comment generation mid-fetch.
      let commentsApplied = false;
      for (let attempt = 0; attempt < MAX_SINGLE_PR_SYNC_CAS_RETRIES; attempt++) {
        const expectedCommentGen = await readPrCommentGen(env.ERRORS_DB, repo, options.prNumber);
        const commentSnapshot = await listPullRequestCommentsChecked(bot.token, repo, options.prNumber);
        const applied = await applyPrCommentsSnapshotToD1(
          env.ERRORS_DB,
          repo,
          options.prNumber,
          commentSnapshot,
          expectedCommentGen,
          nowMs + attempt
        );
        if (applied.applied) {
          commentsApplied = true;
          break;
        }
      }
      if (!commentsApplied) {
        errors.push({
          repo,
          error: `PR ${repo}#${options.prNumber} comment snapshot conflicted with concurrent comment updates after ${MAX_SINGLE_PR_SYNC_CAS_RETRIES} attempts.`
        });
        continue;
      }

      const carried = await tryCarryReviewAcrossRebaseService(
        env,
        { via: "token", userId: "system:rebase-carry", email: "rebase-carry@zeron.sh", name: "Rebase Carry", superadmin: false },
        options.adminOrigin ?? "https://admin.zeron.sh",
        {
          repo,
          prNumber: options.prNumber,
          headSha: savedPr.headSha,
          baseSha: savedPr.baseSha,
          requestedMode: settings.reviewDepth
        },
        nowMs
      ).catch(() => ({ carried: false as const, reason: "rebase_check_error" }));
      if (carried.carried) {
        carriedReviewIds.push(carried.review.id);
      }
      syncedCount++;
      syncedRepos.push(repo);
      continue;
    }

    const priorSyncRows = await env.ERRORS_DB.prepare(
      `SELECT pr_number, synced_at FROM admin_pull_requests WHERE repo = ?`
    )
      .bind(repo)
      .all<{ pr_number: number; synced_at: number }>();
    const priorSyncedAtByPr = new Map<number, number>(
      priorSyncRows.results.map((r) => [r.pr_number, r.synced_at])
    );

    const listed = await listRepoPullRequests(
      bot.token,
      repo,
      options.state ?? "all",
      options.limitPerRepo ?? 30
    );
    if (!listed.ok) {
      errors.push({ repo, error: listed.error });
      continue;
    }

    // Fetch full diff stats (additions/deletions/changed_files) for the top 8 open PRs in parallel
    const openTop = listed.prs.filter((p) => p.state === "open").slice(0, 8);
    const enriched = new Map<number, GitHubPrSummary>();
    await Promise.all(
      openTop.map(async (p) => {
        const full = await fetchSinglePullRequest(bot.token, repo, p.number);
        if (full.ok) enriched.set(p.number, full.pr);
      })
    );

    const targetPrs = listed.prs.map((pr) => enriched.get(pr.number) ?? pr);
    const stmts = targetPrs.map((target) => {
      const expected = priorSyncedAtByPr.get(target.number);
      return expected === undefined
        ? buildInsertIgnorePrStmt(env.ERRORS_DB!, repo, target, nowMs, true)
        : buildUpsertSyncedPrStmt(env.ERRORS_DB!, repo, target, nowMs, expected, true);
    });
    let repoSynced = 0;
    const conflictedPrNumbers: number[] = [];
    if (stmts.length > 0) {
      const batchResults = await runBatchedD1(env.ERRORS_DB, stmts);
      for (let idx = 0; idx < targetPrs.length; idx++) {
        const res = batchResults[idx];
        const applied = (res?.results?.length ?? 0) > 0 || (res?.meta?.changes ?? 0) > 0;
        if (applied) {
          syncedCount++;
          repoSynced++;
        } else {
          conflictedPrNumbers.push(targetPrs[idx]!.number);
        }
      }
    }

    // Refetch any PRs whose fenced bulk upsert lost to a concurrent sync/carry with a bounded retry,
    // and report remaining conflicts in `errors` instead of inflating `syncedCount`.
    const MAX_BULK_CONFLICT_RETRIES = 2;
    for (const prNumber of conflictedPrNumbers) {
      let resolved = false;
      let retryFetchErr: string | null = null;
      for (let attempt = 0; attempt < MAX_BULK_CONFLICT_RETRIES; attempt++) {
        const freshSnap = await env.ERRORS_DB.prepare(
          `SELECT synced_at FROM admin_pull_requests WHERE repo = ? AND pr_number = ?`
        )
          .bind(repo, prNumber)
          .first<{ synced_at: number }>();
        const expectedSyncedAt = freshSnap ? freshSnap.synced_at : null;
        const single = await fetchSinglePullRequest(bot.token, repo, prNumber);
        if (!single.ok) {
          retryFetchErr = single.error;
          break;
        }
        const retryUpsert = await upsertSyncedPr(
          env.ERRORS_DB,
          repo,
          single.pr,
          Math.max(nowMs + attempt + 1, Date.now()),
          { expectedSyncedAt }
        );
        if (retryUpsert.applied) {
          syncedCount++;
          repoSynced++;
          resolved = true;
          break;
        }
      }
      if (!resolved) {
        errors.push({
          repo,
          error:
            retryFetchErr ??
            `PR ${repo}#${prNumber} snapshot write conflicted with concurrent updates after ${MAX_BULK_CONFLICT_RETRIES} retries.`
        });
      }
    }

    if (repoSynced > 0 || targetPrs.length === 0) {
      syncedRepos.push(repo);
    }
  }

  return {
    ok: true,
    syncedRepos,
    syncedCount,
    ...(carriedReviewIds.length > 0 ? { carriedReviewIds } : {}),
    errors
  };
};

export const listPullRequestsService = async (
  env: Env,
  params: {
    readonly repo?: string;
    readonly state?: "open" | "closed" | "merged" | "all";
    readonly reviewFilter?: "all" | "needs_review" | "reviewed" | "blocking";
    readonly author?: string;
    readonly q?: string;
    readonly sort?: "updated" | "created" | "score_asc";
    readonly limit?: number;
    readonly offset?: number;
  } = {}
): Promise<{
  readonly items: readonly SyncedPullRequestView[];
  readonly total: number;
  readonly repos: readonly string[];
  readonly metrics: {
    readonly open: number;
    readonly needsReview: number;
    readonly reviewed: number;
    readonly blockingP0P1: number;
    readonly activeRuns: number;
    readonly avgScore: number | null;
    readonly totalTokens: number;
    readonly totalCostUsd: number;
    readonly totalReviews: number;
  };
}> => {
  if (!env.ERRORS_DB) {
    return {
      items: [],
      total: 0,
      repos: [],
      metrics: {
        open: 0,
        needsReview: 0,
        reviewed: 0,
        blockingP0P1: 0,
        activeRuns: 0,
        avgScore: null,
        totalTokens: 0,
        totalCostUsd: 0,
        totalReviews: 0
      }
    };
  }

  const where: string[] = [];
  const binds: unknown[] = [];

  if (params.repo && params.repo !== "all") {
    where.push("LOWER(repo) = ?");
    binds.push(canonicalRepoKey(params.repo));
  }
  if (params.state && params.state !== "all") {
    where.push("state = ?");
    binds.push(params.state);
  }
  if (params.reviewFilter === "needs_review") {
    where.push("latest_review_id IS NULL");
  } else if (params.reviewFilter === "reviewed") {
    where.push("latest_review_id IS NOT NULL");
  } else if (params.reviewFilter === "blocking") {
    where.push("(open_p0_count > 0 OR open_p1_count > 0)");
  }
  if (params.author?.trim()) {
    where.push("LOWER(author_login) = LOWER(?)");
    binds.push(params.author.trim());
  }
  if (params.q?.trim()) {
    const like = `%${params.q.trim()}%`;
    where.push("(title LIKE ? OR repo LIKE ? OR author_login LIKE ? OR CAST(pr_number AS TEXT) LIKE ?)");
    binds.push(like, like, like, like);
  }

  const whereSql = where.length > 0 ? `WHERE ${where.join(" AND ")}` : "";
  const orderSql =
    params.sort === "created"
      ? "created_at DESC"
      : params.sort === "score_asc"
        ? "CASE WHEN latest_score IS NULL THEN 99 ELSE latest_score END ASC, updated_at DESC"
        : "updated_at DESC";
  const limit = Math.min(100, Math.max(1, params.limit ?? 50));
  const offset = Math.max(0, params.offset ?? 0);

  const [rows, countRow, repoRows, metricsRow, reviewMetricsRow, settings] = await Promise.all([
    env.ERRORS_DB.prepare(
      `SELECT repo, pr_number, github_id, title, '' AS body, state, draft, author_login, author_avatar,
              head_ref, head_sha, base_ref, base_sha, additions, deletions, changed_files,
              labels_json, review_decision, html_url, latest_review_id, latest_score, latest_grade,
              open_p0_count, open_p1_count, open_p2_count,
              total_review_tokens, total_review_cost_usd, review_count,
              created_at, updated_at, synced_at
       FROM admin_pull_requests ${whereSql} ORDER BY ${orderSql} LIMIT ? OFFSET ?`
    )
      .bind(...binds, limit, offset)
      .all<PrRow>(),
    env.ERRORS_DB.prepare(`SELECT COUNT(*) AS cnt FROM admin_pull_requests ${whereSql}`)
      .bind(...binds)
      .first<{ cnt: number }>(),
    env.ERRORS_DB.prepare(`SELECT DISTINCT repo FROM admin_pull_requests ORDER BY repo ASC`).all<{ repo: string }>(),
    env.ERRORS_DB.prepare(
      `SELECT
         SUM(CASE WHEN state = 'open' THEN 1 ELSE 0 END) AS open_cnt,
         SUM(CASE WHEN state = 'open' AND latest_review_id IS NULL THEN 1 ELSE 0 END) AS needs_review_cnt,
         SUM(CASE WHEN latest_review_id IS NOT NULL THEN 1 ELSE 0 END) AS reviewed_cnt,
         SUM(CASE WHEN state = 'open' AND (open_p0_count > 0 OR open_p1_count > 0) THEN 1 ELSE 0 END) AS blocking_cnt,
         AVG(CASE WHEN latest_score IS NOT NULL THEN latest_score END) AS avg_score
       FROM admin_pull_requests`
    ).first<{
      open_cnt: number | null;
      needs_review_cnt: number | null;
      reviewed_cnt: number | null;
      blocking_cnt: number | null;
      avg_score: number | null;
    }>(),
    env.ERRORS_DB.prepare(
      `SELECT
         SUM(CASE WHEN status IN ('queued', 'running') THEN 1 ELSE 0 END) AS active_cnt,
         COALESCE(SUM(total_tokens), 0) AS total_tokens,
         COALESCE(SUM(estimated_cost_usd), 0) AS total_cost_usd,
         COUNT(*) AS total_reviews
       FROM admin_pr_reviews`
    ).first<{
      active_cnt: number | null;
      total_tokens: number | null;
      total_cost_usd: number | null;
      total_reviews: number | null;
    }>(),
    loadAdminSettings(env)
  ]);

  let activeRuns = reviewMetricsRow?.active_cnt ?? 0;
  if (activeRuns > 0) {
    const activeRows = await env.ERRORS_DB.prepare(
      `SELECT id, status, stage, steps_json, started_at, created_at
       FROM admin_pr_reviews
       WHERE status IN ('queued', 'running')
       ORDER BY created_at DESC LIMIT 10`
    ).all<Pick<ReviewRow, "id" | "status" | "stage" | "steps_json" | "started_at" | "created_at">>();
    if (await reconcileActiveReviews(env, activeRows.results)) {
      const recount = await env.ERRORS_DB.prepare(
        `SELECT COUNT(*) AS cnt FROM admin_pr_reviews WHERE status IN ('queued', 'running')`
      ).first<{ cnt: number | null }>();
      activeRuns = recount?.cnt ?? 0;
    }
  }

  const repoSet = new Set<string>([...settings.syncedRepos, ...repoRows.results.map((r) => r.repo)]);

  return {
    items: rows.results.map(rowToPrView),
    total: countRow?.cnt ?? 0,
    repos: [...repoSet].sort(),
    metrics: {
      open: metricsRow?.open_cnt ?? 0,
      needsReview: metricsRow?.needs_review_cnt ?? 0,
      reviewed: metricsRow?.reviewed_cnt ?? 0,
      blockingP0P1: metricsRow?.blocking_cnt ?? 0,
      activeRuns,
      avgScore: metricsRow?.avg_score !== null && metricsRow?.avg_score !== undefined
        ? Math.round(metricsRow.avg_score * 10) / 10
        : null,
      totalTokens: Number(reviewMetricsRow?.total_tokens ?? 0) || 0,
      totalCostUsd: Math.round((Number(reviewMetricsRow?.total_cost_usd ?? 0) || 0) * 1_000_000) / 1_000_000,
      totalReviews: Number(reviewMetricsRow?.total_reviews ?? 0) || 0
    }
  };
};

const fetchVerifiedPullRequestFiles = async (
  token: string,
  repo: string,
  prNumber: number
): Promise<
  | { readonly ok: true; readonly pr: GitHubPrSummary; readonly files: readonly PrFileSummary[] }
  | { readonly ok: false; readonly pr: GitHubPrSummary | null; readonly error: string }
> => {
  let fallbackPr: GitHubPrSummary | null = null;
  let lastError = "PR revision changed while loading changed files.";
  for (let attempt = 0; attempt < 2; attempt++) {
    const beforePr = await fetchSinglePullRequest(token, repo, prNumber);
    if (!beforePr.ok) {
      return { ok: false, pr: fallbackPr, error: beforePr.error };
    }
    fallbackPr = beforePr.pr;

    // Prefer GitHub's immutable commit-SHA 3-dot compare endpoint (PR merge-base semantics) so
    // changed files and patches are cryptographically bound to (baseSha, headSha) with zero ABA race.
    if (beforePr.pr.baseSha && beforePr.pr.headSha && beforePr.pr.changedFiles < 300) {
      const compared = await comparePullRequestFilesChecked(
        token,
        repo,
        beforePr.pr.baseSha,
        beforePr.pr.headSha,
        beforePr.pr.changedFiles
      );
      if (compared.ok) {
        return { ok: true, pr: beforePr.pr, files: compared.files };
      }
      if (!compared.truncated) {
        lastError = compared.error;
        continue;
      }
    }

    // Fallback ONLY for huge PRs (>= 300 files) that exceed GitHub's compare 300-file truncation limit.
    const filesRes = await listPullRequestFilesChecked(
      token,
      repo,
      prNumber,
      10,
      beforePr.pr.changedFiles
    );
    if (!filesRes.ok) {
      lastError = filesRes.error;
      continue;
    }
    const afterPr = await fetchSinglePullRequest(token, repo, prNumber);
    if (!afterPr.ok) {
      return { ok: false, pr: fallbackPr, error: afterPr.error };
    }
    fallbackPr = afterPr.pr;
    if (
      afterPr.pr.headSha === beforePr.pr.headSha &&
      afterPr.pr.baseSha === beforePr.pr.baseSha &&
      afterPr.pr.changedFiles === filesRes.files.length
    ) {
      return { ok: true, pr: afterPr.pr, files: filesRes.files };
    }
    lastError = `PR revision moved while loading diff files (${beforePr.pr.headSha.slice(0, 8)} → ${afterPr.pr.headSha.slice(0, 8)}).`;
  }
  return { ok: false, pr: fallbackPr, error: lastError };
};

export const getPullRequestFilesService = async (
  env: Env,
  repo: string,
  prNumber: number,
  _userId?: string,
  _nowMs = Date.now(),
  expectedRevision?: { readonly headSha?: string; readonly baseSha?: string }
): Promise<
  | { readonly ok: true; readonly files: readonly PrFileSummary[]; readonly headSha: string; readonly baseSha: string }
  | { readonly ok: false; readonly status: number; readonly error: string }
> => {
  repo = canonicalRepoKey(repo);
  // Always resolve credentials through the fail-closed repository authorization policy
  // (never bypass external-repo ownership/write verification or Vault error fail-closed guards).
  const bot = await getBotTokenForRepo(env, { repo, permissions: "read" });
  if (!bot.ok) {
    const isForbidden =
      bot.error.includes("ownership-verified") ||
      bot.error.includes("write") ||
      bot.error.includes("owner") ||
      bot.error.includes("forbidden");
    return { ok: false, status: isForbidden ? 403 : 502, error: bot.error };
  }

  const fetched = await fetchVerifiedPullRequestFiles(bot.token, repo, prNumber);
  if (!fetched.ok) return { ok: false, status: 502, error: fetched.error };
  if (
    (expectedRevision?.headSha && fetched.pr.headSha !== expectedRevision.headSha) ||
    (expectedRevision?.baseSha && fetched.pr.baseSha !== expectedRevision.baseSha)
  ) {
    return {
      ok: false,
      status: 409,
      error: `PR revision changed (current ${fetched.pr.baseSha.slice(0, 8)}..${fetched.pr.headSha.slice(0, 8)}). Refresh PR details.`
    };
  }
  return { ok: true, files: fetched.files, headSha: fetched.pr.headSha, baseSha: fetched.pr.baseSha };
};

interface CommentRow {
  id: string;
  repo: string;
  pr_number: number;
  github_comment_id: number | null;
  kind: string;
  author_login: string;
  author_avatar: string | null;
  body: string;
  path: string | null;
  line: number | null;
  review_state: string | null;
  html_url: string | null;
  posted_via_admin: number;
  created_at: number;
  updated_at: number;
}

export const getPullRequestDetailService = async (
  env: Env,
  repo: string,
  prNumber: number,
  options: { readonly includeFiles?: boolean; readonly refreshFromGitHub?: boolean; readonly userId?: string } = {},
  nowMs = Date.now()
): Promise<{
  readonly pr: SyncedPullRequestView;
  readonly files: readonly PrFileSummary[];
  readonly reviews: readonly PrReviewRunView[];
  readonly comments: readonly PrCommentView[];
  readonly connections?: {
    readonly chatgpt: Awaited<ReturnType<typeof getChatGptConnectionStatus>>;
    readonly github: Awaited<ReturnType<typeof getAdminGithubConnectionStatus>>;
    readonly boatConfigured: boolean;
  };
} | null> => {
  if (!env.ERRORS_DB) throw new Error("ERRORS_DB is not configured.");
  const db = env.ERRORS_DB;
  repo = canonicalRepoKey(repo);
  const wantFiles = options.includeFiles !== false;
  const wantRefresh = Boolean(options.refreshFromGitHub);

  // Run D1 reads + connection status lookups in parallel immediately (zero GitHub wait on warm cache)
  const [initialPrRow, initialReviewRows, initialCommentRows, chatgptConn, githubConn] = await Promise.all([
    db
      .prepare(`SELECT * FROM admin_pull_requests WHERE repo = ? AND pr_number = ?`)
      .bind(repo, prNumber)
      .first<PrRow>(),
    db
      .prepare(`SELECT * FROM admin_pr_reviews WHERE repo = ? AND pr_number = ? ORDER BY created_at DESC LIMIT 20`)
      .bind(repo, prNumber)
      .all<ReviewRow>(),
    db
      .prepare(
        `SELECT * FROM (
           SELECT * FROM admin_pr_comments
           WHERE repo = ? AND pr_number = ?
           ORDER BY created_at DESC, id DESC
           LIMIT 200
         ) ORDER BY created_at ASC, id ASC`
      )
      .bind(repo, prNumber)
      .all<CommentRow>(),
    options.userId ? getChatGptConnectionStatus(env, options.userId) : Promise.resolve(null),
    options.userId ? getAdminGithubConnectionStatus(env, options.userId) : Promise.resolve(null)
  ]);

  let prRow = initialPrRow;
  let reviewRows = initialReviewRows;
  let commentRows = initialCommentRows;
  let files: readonly PrFileSummary[] = [];

  if (await reconcileActiveReviews(env, reviewRows.results, nowMs)) {
    reviewRows = await db
      .prepare(`SELECT * FROM admin_pr_reviews WHERE repo = ? AND pr_number = ? ORDER BY created_at DESC LIMIT 20`)
      .bind(repo, prNumber)
      .all<ReviewRow>();
  }

  // Only call GitHub / Vault when PR is missing from D1, explicit refresh requested, or diff files requested
  if (!prRow || wantRefresh || wantFiles) {
    const bot = await getBotTokenForRepo(env, { repo, permissions: "read" });
    if (bot.ok) {
      const expectedSyncedAt = prRow ? prRow.synced_at : null;
      let verifiedPr: GitHubPrSummary | null = null;
      let verifiedFiles: readonly PrFileSummary[] = [];
      let filesVerifiedForRevision = false;

      if (wantFiles) {
        // Bind changed files strictly to an immutable (headSha, baseSha) pair verified before and after
        // fetching the PR-number files endpoint so metadata and diff files can never be mismatched.
        const verified = await fetchVerifiedPullRequestFiles(bot.token, repo, prNumber);
        if (verified.ok) {
          verifiedPr = verified.pr;
          verifiedFiles = verified.files;
          filesVerifiedForRevision = true;
        } else if (verified.pr && (!prRow || wantRefresh)) {
          verifiedPr = verified.pr;
        }
      } else {
        const fetchedPr = await fetchSinglePullRequest(bot.token, repo, prNumber);
        if (fetchedPr.ok) verifiedPr = fetchedPr.pr;
      }

      if (verifiedPr) {
        const shouldRefreshPr = !prRow || wantRefresh || (wantFiles && (prRow.head_sha !== verifiedPr.headSha || prRow.base_sha !== verifiedPr.baseSha));
        if (shouldRefreshPr) {
          const wantCommentsRefresh = !prRow || wantRefresh;
          const expectedCommentGen = wantCommentsRefresh ? await readPrCommentGen(db, repo, prNumber) : null;
          const commentSnapshot = wantCommentsRefresh
            ? await listPullRequestCommentsChecked(bot.token, repo, prNumber)
            : null;
          await upsertSyncedPr(db, repo, verifiedPr, nowMs, { expectedSyncedAt });
          if (commentSnapshot) {
            await applyPrCommentsSnapshotToD1(db, repo, prNumber, commentSnapshot, expectedCommentGen, nowMs).catch(
              () => undefined
            );
          }
          const [refreshedPr, refreshedComments] = await Promise.all([
            db
              .prepare(`SELECT * FROM admin_pull_requests WHERE repo = ? AND pr_number = ?`)
              .bind(repo, prNumber)
              .first<PrRow>(),
            wantCommentsRefresh
              ? db
                  .prepare(
                    `SELECT * FROM (
                       SELECT * FROM admin_pr_comments
                       WHERE repo = ? AND pr_number = ?
                       ORDER BY created_at DESC, id DESC
                       LIMIT 200
                     ) ORDER BY created_at ASC, id ASC`
                  )
                  .bind(repo, prNumber)
                  .all<CommentRow>()
              : Promise.resolve(commentRows)
          ]);
          prRow = refreshedPr;
          commentRows = refreshedComments;
        }
        // Only attach files when the final returned PR row matches the exact verified (headSha, baseSha) pair!
        if (
          filesVerifiedForRevision &&
          prRow &&
          prRow.head_sha === verifiedPr.headSha &&
          prRow.base_sha === verifiedPr.baseSha
        ) {
          files = verifiedFiles;
        }
      }
    }
  }

  if (!prRow) return null;

  const comments: PrCommentView[] = commentRows.results.map((c) => ({
    id: c.id,
    repo: c.repo,
    prNumber: c.pr_number,
    githubCommentId: c.github_comment_id,
    kind: c.kind === "inline" ? "inline" : c.kind === "review" ? "review" : "issue",
    authorLogin: c.author_login,
    authorAvatar: c.author_avatar,
    body: c.body,
    path: c.path,
    line: c.line,
    reviewState: c.review_state,
    htmlUrl: c.html_url,
    postedViaAdmin: c.posted_via_admin !== 0,
    createdAt: c.created_at,
    updatedAt: c.updated_at
  }));

  const connections =
    options.userId && chatgptConn && githubConn
      ? {
          chatgpt: chatgptConn,
          github: githubConn,
          boatConfigured: Boolean(env.BOAT_API_KEY)
        }
      : undefined;

  return {
    pr: rowToPrView(prRow),
    files,
    reviews: reviewRows.results.map(rowToReviewView),
    comments,
    ...(connections ? { connections } : {})
  };
};

export const tryCarryReviewAcrossRebaseService = async (
  env: Env,
  actor: AdminActor,
  adminOrigin: string,
  options: {
    readonly repo: string;
    readonly prNumber: number;
    readonly headSha?: string;
    readonly baseSha?: string;
    readonly requestedMode?: ReviewDepth;
    readonly focus?: string;
    readonly enableSpecialists?: boolean;
    readonly autoPostReviews?: boolean;
  },
  nowMs = Date.now()
): Promise<
  | { readonly carried: true; readonly review: PrReviewRunView }
  | { readonly carried: false; readonly reason: string; readonly inProgress?: boolean; readonly review?: PrReviewRunView }
> => {
  if (!env.ERRORS_DB) return { carried: false, reason: "ERRORS_DB is not configured." };
  const canonicalRepo = canonicalRepoKey(options.repo);
  if (!isValidRepoName(canonicalRepo)) return { carried: false, reason: "Invalid repository name." };
  options = { ...options, repo: canonicalRepo };

  const prior = await env.ERRORS_DB.prepare(
    `SELECT * FROM admin_pr_reviews
     WHERE repo = ? AND pr_number = ? AND status = 'completed'
     ORDER BY created_at DESC LIMIT 1`
  )
    .bind(options.repo, options.prNumber)
    .first<ReviewRow>()
    .catch(() => null);

  if (!prior) {
    return { carried: false, reason: "No prior completed review exists for this PR." };
  }
  if (!prior.head_sha) {
    return { carried: false, reason: "Prior review is missing a recorded head commit SHA." };
  }

  const bot = await getBotTokenForRepo(env, { repo: options.repo, permissions: "read" });
  if (!bot.ok) {
    return { carried: false, reason: `GitHub token unavailable: ${bot.error}` };
  }

  // Capture the PR row's monotonic synced_at BEFORE verifying against GitHub so carry can only
  // advance a stored source revision if no newer sync has mutated admin_pull_requests since then.
  const preVerifyPrRow = await env.ERRORS_DB.prepare(
    `SELECT synced_at FROM admin_pull_requests WHERE repo = ? AND pr_number = ?`
  )
    .bind(options.repo, options.prNumber)
    .first<{ synced_at: number }>()
    .catch(() => null);
  let expectedPreCarrySyncedAt: number | null = preVerifyPrRow ? preVerifyPrRow.synced_at : null;

  let currentHeadSha = options.headSha?.trim() || "";
  let currentBaseSha = options.baseSha?.trim() || "";
  let currentChangedFiles: number | undefined;
  const fetched = await fetchSinglePullRequest(bot.token, options.repo, options.prNumber);
  if (!fetched.ok) return { carried: false, reason: fetched.error };
  // Never overwrite admin_pull_requests unconditionally during carry verification (an older carry
  // fetch could otherwise regress a newer PR snapshot stored by a concurrent sync/webhook).
  if (!currentHeadSha) currentHeadSha = fetched.pr.headSha;
  if (!currentBaseSha) currentBaseSha = fetched.pr.baseSha;
  if (fetched.pr.headSha !== currentHeadSha || fetched.pr.baseSha !== currentBaseSha) {
    return { carried: false, reason: "PR head or base revision moved before rebase verification." };
  }
  currentChangedFiles = fetched.pr.changedFiles;

  if (!currentHeadSha) {
    return { carried: false, reason: "Could not determine current PR head commit SHA." };
  }
  if (prior.head_sha === currentHeadSha) {
    return { carried: false, reason: "Latest completed review is already pinned to the current head commit." };
  }

  const settings = await loadAdminSettings(env);
  const priorCoverage = parseCoverageJson(prior.coverage_json);
  const priorMode: ReviewDepth =
    priorCoverage?.effectiveMode ??
    (prior.mode === "quick" || prior.mode === "deep" ? prior.mode : "full");
  const depthRank: Record<ReviewDepth, number> = { quick: 0, full: 1, deep: 2 };
  const effectiveRequestedMode: ReviewDepth = options.requestedMode ?? settings.reviewDepth;

  if (depthRank[effectiveRequestedMode] > depthRank[priorMode]) {
    return {
      carried: false,
      reason: `Configured or requested deeper review mode (${effectiveRequestedMode}) than prior review (${priorMode}).`
    };
  }
  const reqFocus = options.focus?.trim() ?? "";
  if (reqFocus && reqFocus !== (prior.focus ?? "").trim()) {
    return { carried: false, reason: "A different review focus was requested." };
  }
  if (priorCoverage && priorCoverage.skippedSpecialists.length > 0 && options.enableSpecialists !== false) {
    return {
      carried: false,
      reason: `Prior review skipped required specialist(s) (${priorCoverage.skippedSpecialists.join(", ")}) and cannot be carried forward.`
    };
  }
  if (priorCoverage?.gradeCapReason) {
    return {
      carried: false,
      reason: `Prior review had incomplete coverage (${priorCoverage.gradeCapReason}) and cannot be carried forward.`
    };
  }

  let priorSig: PrRebaseSignature = {
    diffPatchId: prior.diff_patch_id ?? null,
    commitPatchIds: safeJson<CommitPatchFingerprint[]>(prior.commit_patch_ids_json, [])
  };
  const hasV2Prior =
    Boolean(priorSig.diffPatchId?.startsWith("v2:")) &&
    priorSig.commitPatchIds.length > 0 &&
    priorSig.commitPatchIds.every((c) => c.patchId.startsWith("v2:"));
  if (!hasV2Prior) {
    priorSig = await computeCompareRebaseSignature(
      bot.token,
      options.repo,
      prior.base_sha,
      prior.head_sha
    );
    if (priorSig.diffPatchId && priorSig.commitPatchIds.length > 0) {
      await env.ERRORS_DB.prepare(
        `UPDATE admin_pr_reviews SET diff_patch_id = ?, commit_patch_ids_json = ? WHERE id = ?`
      )
        .bind(priorSig.diffPatchId, JSON.stringify(priorSig.commitPatchIds), prior.id)
        .run()
        .catch(() => undefined);
    }
  }

  const currentSig = await computePrRebaseSignature(
    bot.token,
    options.repo,
    options.prNumber,
    undefined,
    {
      expectedHeadSha: currentHeadSha,
      baseSha: currentBaseSha,
      expectedFileCount: currentChangedFiles
    }
  );
  // Recheck PR head/base after PR-number endpoints to ensure files and commits belong to one immutable revision.
  const verifyPr = await fetchSinglePullRequest(bot.token, options.repo, options.prNumber);
  if (
    !verifyPr.ok ||
    verifyPr.pr.headSha !== currentHeadSha ||
    verifyPr.pr.baseSha !== currentBaseSha ||
    verifyPr.pr.changedFiles !== currentChangedFiles
  ) {
    return { carried: false, reason: "PR head or base revision moved during rebase verification." };
  }
  const check = verifyPatchIdenticalRebase(priorSig, currentSig);
  if (!check.identical) {
    return { carried: false, reason: check.reason };
  }

  const autoPost =
    typeof options.autoPostReviews === "boolean" ? options.autoPostReviews : settings.autoPostReviews;

  const priorFindings = safeJson<ReviewFinding[]>(prior.findings_json, []);
  const priorDropped = safeJson<DroppedFinding[]>(prior.dropped_findings_json, []);
  const priorSpecialists = safeJson<SpecialistKind[]>(prior.specialists_json, []);

  // Remap finding line coordinates from the source diff hunks to the rebased diff hunks so
  // carried findings never carry stale line numbers after base-branch insertions shift hunks.
  let carriedFindings: readonly ReviewFinding[] = priorFindings;
  if (priorFindings.length > 0) {
    if (!prior.base_sha || !currentBaseSha) {
      return {
        carried: false,
        reason: "Cannot remap finding line numbers across rebase without recorded base commit SHAs."
      };
    }
    const [priorDiff, currentDiff] = await Promise.all([
      comparePullRequestFilesChecked(bot.token, options.repo, prior.base_sha, prior.head_sha),
      comparePullRequestFilesChecked(bot.token, options.repo, currentBaseSha, currentHeadSha, currentChangedFiles)
    ]);
    if (!priorDiff.ok || !currentDiff.ok) {
      return {
        carried: false,
        reason: `Unable to fetch commit-pinned diffs to remap carried finding line numbers (${!priorDiff.ok ? priorDiff.error : !currentDiff.ok ? currentDiff.error : ""}).`
      };
    }
    const remapped = remapCarriedFindingsForRebase(priorFindings, priorDiff.files, currentDiff.files);
    if (!remapped.ok) {
      return { carried: false, reason: remapped.reason };
    }
    carriedFindings = remapped.findings;
  }
  const carriedFindingsJson = JSON.stringify(carriedFindings);

  // Deterministic review ID keyed strictly by target revision (repo, prNumber, currentHeadSha, currentBaseSha)
  // acts as a durable primary-key claim and GitHub reconciliation marker BEFORE any GitHub submission so
  // overlapping carry requests — even if they selected different completed source reviews — never create
  // duplicate rows or post duplicate bot reviews for the same PR revision.
  const carryKeyHash = await sha256Base64Url(
    `carry:v2:${options.repo.toLowerCase()}:${options.prNumber}:${currentHeadSha}:${currentBaseSha}`
  );
  const reviewId = `rev_carry_${carryKeyHash.replace(/[^A-Za-z0-9]/g, "").slice(0, 20)}`;
  const reviewMarker = `<!-- zeron-review-id:${reviewId} -->`;

  const carriedCoverage: ReviewCoverage = {
    requestedMode: priorCoverage?.requestedMode ?? priorMode,
    effectiveMode: priorMode,
    autoEscalated: priorCoverage?.autoEscalated ?? false,
    escalationReasons: priorCoverage?.escalationReasons ?? [],
    triggeredSpecialists: priorCoverage?.triggeredSpecialists ?? priorSpecialists,
    specialistsRun: priorCoverage?.specialistsRun ?? priorSpecialists,
    skippedSpecialists: priorCoverage?.skippedSpecialists ?? [],
    verifierRan: priorCoverage?.verifierRan ?? priorMode !== "quick",
    ...(priorCoverage?.benchmarkVerification
      ? { benchmarkVerification: priorCoverage.benchmarkVerification }
      : {}),
    rebaseCarry: {
      fromReviewId: prior.id,
      fromHeadSha: prior.head_sha,
      toHeadSha: currentHeadSha,
      matchedCommits: check.matchedCommits,
      diffPatchId: check.diffPatchId,
      verifiedAt: nowMs
    }
  };

  const steps: ReviewStepEntry[] = [
    {
      ts: nowMs,
      stage: "scoping",
      message: `Verified patch-identical rebase from ${prior.head_sha.slice(0, 8)} → ${currentHeadSha.slice(0, 8)} (${check.matchedCommits}/${check.matchedCommits} commit${check.matchedCommits === 1 ? "" : "s"} unchanged)`,
      detail: `diff patch-id ${check.diffPatchId.slice(0, 16)} · source review ${prior.id}`
    }
  ];

  // Start the claim lease at the moment the claim is written (AFTER slow GitHub/fingerprint calls)
  // and bind it to an owner token so entering posting and finalizing are strictly owner-fenced.
  const ownerToken = randomToken(10).replace(/[^A-Za-z0-9]/g, "").slice(0, 12);
  const claimStage = `carry_claim:${ownerToken}`;
  const postingStage = `carry_posting:${ownerToken}`;
  const claimNow = Math.max(nowMs, Date.now());

  // Atomically claim the carry row in D1 before dispatching to GitHub.
  const claimRes = await env.ERRORS_DB.prepare(
    `INSERT OR IGNORE INTO admin_pr_reviews
       (id, repo, pr_number, head_sha, base_sha, status, stage, mode, focus, model, provider,
        risk_tier, specialists_json, coverage_json, diff_patch_id, commit_patch_ids_json,
        carried_from_review_id, carried_from_head_sha,
        use_boat_vm, boat_sandbox_id, boat_vm_status, boat_logs_json,
        summary, pr_impact, score, grade, penalty,
        findings_json, dropped_findings_json, resolved_json, steps_json,
        input_tokens, cached_input_tokens, output_tokens, reasoning_tokens, total_tokens, llm_calls, estimated_cost_usd,
        error_message, triggered_by_user_id, triggered_by_email,
        posted_to_github_at, posted_review_id, posted_by, created_at, started_at, completed_at)
     VALUES (?, ?, ?, ?, ?, 'running', ?, ?, ?, ?, ?,
             ?, ?, ?, ?, ?,
             ?, ?,
             0, NULL, 'unused', '[]',
             ?, ?, ?, ?, ?,
             ?, ?, ?, ?,
             0, 0, 0, 0, 0, 0, 0,
             NULL, ?, ?,
             NULL, NULL, NULL, ?, ?, NULL)`
  )
    .bind(
      reviewId,
      options.repo,
      options.prNumber,
      currentHeadSha,
      currentBaseSha,
      claimStage,
      priorMode,
      prior.focus,
      prior.model,
      prior.provider,
      prior.risk_tier,
      prior.specialists_json,
      JSON.stringify(carriedCoverage),
      check.diffPatchId,
      JSON.stringify(currentSig.commitPatchIds),
      prior.id,
      prior.head_sha,
      prior.summary,
      prior.pr_impact,
      prior.score,
      prior.grade,
      prior.penalty,
      carriedFindingsJson,
      prior.dropped_findings_json,
      prior.resolved_json,
      JSON.stringify(steps),
      actor.userId,
      actor.email,
      nowMs,
      claimNow
    )
    .run();

  let reconcileOnly = false;
  let finalScore = prior.score;
  let finalGrade = prior.grade;
  let finalFindings: readonly ReviewFinding[] = carriedFindings;
  let finalSourceHeadSha = prior.head_sha;
  let finalSourceBaseSha = prior.base_sha;
  if ((claimRes.meta?.changes ?? 0) === 0) {
    const existingClaim = await env.ERRORS_DB.prepare(`SELECT * FROM admin_pr_reviews WHERE id = ?`)
      .bind(reviewId)
      .first<ReviewRow>();
    if (!existingClaim) {
      return { carried: false, reason: "Concurrent carry claim could not be resolved." };
    }
    if (existingClaim.status === "completed") {
      return { carried: true, review: rowToReviewView(existingClaim) };
    }
    const startedAt = existingClaim.started_at ?? existingClaim.created_at;
    const isStaleRunning = existingClaim.status === "running" && claimNow - startedAt >= CARRY_CLAIM_STALE_MS;
    if (existingClaim.status === "running" && !isStaleRunning) {
      return {
        carried: false,
        inProgress: true,
        review: rowToReviewView(existingClaim),
        reason: "Rebase carry is already in progress for this revision."
      };
    }
    // Only treat a prior claim as reconciliation-only if it already entered posting (or failed
    // under a legacy stage without pre-post provenance). A known pre-post failure (`carry_claim_failed`),
    // stale `carry_claim:*`, or pre-post `canceled` never dispatched to GitHub and may safely post on retry.
    const priorEnteredPosting =
      existingClaim.stage.startsWith("carry_posting") ||
      existingClaim.stage === "posting" ||
      (existingClaim.status === "failed" && existingClaim.stage !== "carry_claim_failed");
    const reclaimRes = priorEnteredPosting
      ? await env.ERRORS_DB.prepare(
          `UPDATE admin_pr_reviews
           SET status = 'running', stage = ?, error_message = NULL, started_at = ?, completed_at = NULL
           WHERE id = ? AND status = ? AND stage = ? AND COALESCE(started_at, created_at) = ?`
        )
          .bind(postingStage, claimNow, reviewId, existingClaim.status, existingClaim.stage, startedAt)
          .run()
      : await env.ERRORS_DB.prepare(
          `UPDATE admin_pr_reviews
           SET status = 'running',
               stage = ?,
               mode = ?,
               focus = ?,
               model = ?,
               provider = ?,
               risk_tier = ?,
               specialists_json = ?,
               coverage_json = ?,
               diff_patch_id = ?,
               commit_patch_ids_json = ?,
               carried_from_review_id = ?,
               carried_from_head_sha = ?,
               summary = ?,
               pr_impact = ?,
               score = ?,
               grade = ?,
               penalty = ?,
               findings_json = ?,
               dropped_findings_json = ?,
               resolved_json = ?,
               steps_json = ?,
               error_message = NULL,
               triggered_by_user_id = ?,
               triggered_by_email = ?,
               started_at = ?,
               completed_at = NULL
           WHERE id = ? AND status = ? AND stage = ? AND COALESCE(started_at, created_at) = ?`
        )
          .bind(
            claimStage,
            priorMode,
            prior.focus,
            prior.model,
            prior.provider,
            prior.risk_tier,
            prior.specialists_json,
            JSON.stringify(carriedCoverage),
            check.diffPatchId,
            JSON.stringify(currentSig.commitPatchIds),
            prior.id,
            prior.head_sha,
            prior.summary,
            prior.pr_impact,
            prior.score,
            prior.grade,
            prior.penalty,
            carriedFindingsJson,
            prior.dropped_findings_json,
            prior.resolved_json,
            JSON.stringify(steps),
            actor.userId,
            actor.email,
            claimNow,
            reviewId,
            existingClaim.status,
            existingClaim.stage,
            startedAt
          )
          .run();
    if ((reclaimRes.meta?.changes ?? 0) !== 1) {
      const latestClaim = await env.ERRORS_DB.prepare(`SELECT * FROM admin_pr_reviews WHERE id = ?`)
        .bind(reviewId)
        .first<ReviewRow>();
      if (latestClaim?.status === "completed") {
        return { carried: true, review: rowToReviewView(latestClaim) };
      }
      return {
        carried: false,
        inProgress: true,
        ...(latestClaim ? { review: rowToReviewView(latestClaim) } : {}),
        reason: "Rebase carry is already in progress for this revision."
      };
    }
    reconcileOnly = priorEnteredPosting;
    if (priorEnteredPosting) {
      finalScore = existingClaim.score;
      finalGrade = existingClaim.grade;
      finalFindings = safeJson<ReviewFinding[]>(existingClaim.findings_json, []);
      if (existingClaim.carried_from_head_sha) {
        finalSourceHeadSha = existingClaim.carried_from_head_sha;
        if (existingClaim.carried_from_review_id !== prior.id) {
          finalSourceBaseSha = "";
        }
      }
    }
  }

  let postedToGithubAt: number | null = null;
  let postedReviewId: string | null = null;
  let postedBy: string | null = null;

  try {
    if (autoPost) {
      const writeTok = await getBotTokenForRepo(env, { repo: options.repo, permissions: "write" });
      if (!writeTok.ok) {
        steps.push({
          ts: nowMs,
          stage: "posting",
          message: "Auto-post to GitHub unavailable",
          detail: writeTok.error
        });
      } else if (reconcileOnly) {
        const botIdentity = await resolveGitHubBotIdentity(
          writeTok.token,
          writeTok.identityLabel || "zeronsh[bot]"
        );
        if (!botIdentity.ok) {
          steps.push({
            ts: nowMs,
            stage: "posting",
            message: "Skipped duplicate GitHub auto-post during carry recovery",
            detail: `Unable to verify bot identity for reconciliation: ${botIdentity.error}`
          });
        } else {
          const existingRes = await findGitHubPullReviewByMarker(
            writeTok.token,
            options.repo,
            options.prNumber,
            reviewMarker,
            {
              expectedCommitId: currentHeadSha,
              expectedAuthorId: botIdentity.id,
              expectedAuthorLogin: botIdentity.login,
              requireBotAuthor: true
            }
          );
          if (existingRes.ok && existingRes.found) {
            postedToGithubAt = existingRes.found.submittedAt;
            postedReviewId = String(existingRes.found.id);
            postedBy = existingRes.found.login;
            steps.push({
              ts: nowMs,
              stage: "posting",
              message: `Reconciled existing carried GitHub review #${existingRes.found.id} posted by ${postedBy}`
            });
          } else {
            steps.push({
              ts: nowMs,
              stage: "posting",
              message: "Skipped duplicate GitHub auto-post during carry recovery",
              detail: !existingRes.ok
                ? existingRes.error
                : "A previous carry attempt already entered posting; keeping carried review in dashboard without dispatching a concurrent duplicate."
            });
          }
        }
      } else {
        const verifyCarryRevision = async (): Promise<void> => {
          const livePr = await fetchSinglePullRequest(writeTok.token, options.repo, options.prNumber);
          if (!livePr.ok) {
            throw new CarryRevisionAbortError(
              "Skipped GitHub auto-post: unable to verify current PR revision",
              livePr.error,
              true
            );
          }
          if (
            livePr.pr.headSha !== currentHeadSha ||
            (currentBaseSha && livePr.pr.baseSha !== currentBaseSha)
          ) {
            throw new CarryRevisionAbortError(
              `Skipped GitHub auto-post: PR revision moved during rebase carry (${currentHeadSha.slice(0, 8)} → ${livePr.pr.headSha.slice(0, 8)})`,
              `Verified ${currentBaseSha.slice(0, 8)}..${currentHeadSha.slice(0, 8)}; current PR is ${livePr.pr.baseSha.slice(0, 8)}..${livePr.pr.headSha.slice(0, 8)}.`,
              false
            );
          }
        };

        const md = `${formatGitHubReviewMarkdown({
          grade: prior.grade ?? "—",
          score: prior.score ?? 0,
          penalty: prior.penalty ?? 0,
          riskTier: prior.risk_tier,
          headSha: currentHeadSha,
          mode: priorMode,
          coverage: carriedCoverage,
          summary: prior.summary ?? "Carried forward from previous review after verifying identical commit patches.",
          findings: carriedFindings,
          droppedCount: priorDropped.length,
          boatVmUsed: false,
          usage: null,
          model: prior.model,
          adminUrl: `${adminOrigin}/prs/${options.repo}/${options.prNumber}`
        })}\n${reviewMarker}`;
        const hasVerifiedP0 = carriedFindings.some((f) => f.severity === "P0" && f.verified);

        let dispatchAttempted = false;
        try {
          await verifyCarryRevision();
          // Atomically transition from claim -> posting fenced by our ownerToken so a superseded
          // caller that lost its lease can NEVER dispatch a GitHub review POST.
          const postNow = Math.max(nowMs, Date.now());
          const enterPostRes = await env.ERRORS_DB.prepare(
            `UPDATE admin_pr_reviews
             SET stage = ?, started_at = ?
             WHERE id = ? AND status = 'running' AND stage = ?`
          )
            .bind(postingStage, postNow, reviewId, claimStage)
            .run();
          if ((enterPostRes.meta?.changes ?? 0) !== 1) {
            const latestRow = await env.ERRORS_DB.prepare(`SELECT * FROM admin_pr_reviews WHERE id = ?`)
              .bind(reviewId)
              .first<ReviewRow>();
            if (latestRow?.status === "completed") {
              return { carried: true, review: rowToReviewView(latestRow) };
            }
            return {
              carried: false,
              inProgress: true,
              ...(latestRow ? { review: rowToReviewView(latestRow) } : {}),
              reason: "Rebase carry claim was superseded before GitHub posting."
            };
          }

          const verifyCarryDispatchAuthorized = async (): Promise<void> => {
            await verifyCarryRevision();
            // Recheck our exact owner-fenced posting stage in D1 immediately before EVERY GitHub
            // POST (both initial and 422 fallbacks) so a canceled or superseded carry never dispatches.
            const liveClaim = await env.ERRORS_DB!.prepare(
              `SELECT status, stage FROM admin_pr_reviews WHERE id = ?`
            )
              .bind(reviewId)
              .first<{ status: string; stage: string }>();
            if (!liveClaim || liveClaim.status !== "running" || liveClaim.stage !== postingStage) {
              throw new CarryRevisionAbortError(
                "Skipped GitHub auto-post: rebase carry was canceled or superseded before dispatch",
                `Current carry row state is ${liveClaim ? `${liveClaim.status}/${liveClaim.stage}` : "missing"}.`,
                false
              );
            }
          };

          const posted = await submitGitHubPullReview(writeTok.token, options.repo, options.prNumber, {
            commitId: currentHeadSha,
            body: md,
            event: hasVerifiedP0 ? "REQUEST_CHANGES" : "COMMENT",
            requireCommitPin: true,
            beforeDispatch: async (attempt) => {
              await verifyCarryDispatchAuthorized();
              if (attempt === "initial") {
                dispatchAttempted = true;
              }
            }
          });
          if (posted.ok) {
            postedToGithubAt = nowMs;
            postedReviewId = String(posted.id);
            postedBy = posted.login || "zeronsh[bot]";
            steps.push({
              ts: nowMs,
              stage: "posting",
              message: `Posted carried review to GitHub on ${currentHeadSha.slice(0, 8)} as ${postedBy}`
            });
            // Cache the posted review (preserving newer GitHub edits on conflict), idempotently
            // record confirmed GitHub posting metadata on the deterministic carry row even if
            // claim ownership changed, and advance the parent PR's monotonic synced_at in ONE
            // atomic D1 batch.
            const cacheBatch = await env.ERRORS_DB.batch([
              env.ERRORS_DB.prepare(
                `SELECT synced_at FROM admin_pull_requests WHERE repo = ? AND pr_number = ?`
              ).bind(options.repo, options.prNumber),
              env.ERRORS_DB.prepare(
                `INSERT INTO admin_pr_comments
                   (id, repo, pr_number, github_comment_id, kind, author_login, author_avatar, body, review_state, html_url, posted_via_admin, created_at, updated_at)
                 VALUES (?, ?, ?, ?, 'review', ?, ?, ?, ?, ?, 1, ?, ?)
                 ON CONFLICT(id) DO UPDATE SET posted_via_admin = 1`
              ).bind(
                `gh_review_${posted.id}`,
                options.repo,
                options.prNumber,
                posted.id,
                postedBy,
                posted.avatarUrl,
                md,
                posted.effectiveEvent ?? (hasVerifiedP0 ? "REQUEST_CHANGES" : "COMMENT"),
                posted.htmlUrl,
                nowMs,
                nowMs
              ),
              env.ERRORS_DB.prepare(
                `UPDATE admin_pull_requests
                 SET synced_at = MAX(synced_at + 1, ?)
                 WHERE repo = ? AND pr_number = ?
                 RETURNING synced_at`
              ).bind(nowMs, options.repo, options.prNumber),
              buildBumpPrCommentGenStmt(env.ERRORS_DB, options.repo, options.prNumber, nowMs, "carry_post"),
              env.ERRORS_DB.prepare(
                `UPDATE admin_pr_reviews
                 SET posted_to_github_at = COALESCE(posted_to_github_at, ?1),
                     posted_review_id = COALESCE(posted_review_id, ?2),
                     posted_by = COALESCE(posted_by, ?3)
                 WHERE id = ?4 AND head_sha = ?5 AND base_sha = ?6 AND posted_review_id IS NULL`
              ).bind(nowMs, String(posted.id), postedBy, reviewId, currentHeadSha, currentBaseSha)
            ]).catch(() => null);
            if (cacheBatch && expectedPreCarrySyncedAt !== null) {
              const beforeRow = (cacheBatch[0]?.results as { synced_at?: number }[] | undefined)?.[0];
              const afterRow = (cacheBatch[2]?.results as { synced_at?: number }[] | undefined)?.[0];
              if (
                typeof beforeRow?.synced_at === "number" &&
                beforeRow.synced_at === expectedPreCarrySyncedAt &&
                typeof afterRow?.synced_at === "number"
              ) {
                expectedPreCarrySyncedAt = afterRow.synced_at;
              }
            }
          } else {
            steps.push({
              ts: nowMs,
              stage: "posting",
              message: "Auto-post to GitHub failed",
              detail: posted.error
            });
          }
        } catch (err) {
          if (err instanceof CarryRevisionAbortError) {
            steps.push({
              ts: nowMs,
              stage: "posting",
              message: err.stepMessage,
              ...(err.stepDetail ? { detail: err.stepDetail } : {})
            });
            // If a transient GitHub read error aborted BEFORE any initial POST was dispatched,
            // leave the carry row in retryable `carry_claim_failed` instead of completing locally
            // with an unsent review, so the next retry cleanly dispatches the requested GitHub post.
            if (err.retryable && !dispatchAttempted) {
              const reasonText = err.stepDetail ? `${err.stepMessage}: ${err.stepDetail}` : err.stepMessage;
              await env.ERRORS_DB.prepare(
                `UPDATE admin_pr_reviews
                 SET status = 'failed',
                     stage = 'carry_claim_failed',
                     steps_json = ?,
                     error_message = ?,
                     completed_at = ?
                 WHERE id = ? AND status = 'running' AND stage IN (?, ?)`
              )
                .bind(JSON.stringify(steps), reasonText, nowMs, reviewId, claimStage, postingStage)
                .run()
                .catch(() => undefined);
              return { carried: false, reason: reasonText };
            }
          } else {
            throw err;
          }
        }
      }
    }

    steps.push({
      ts: nowMs,
      stage: "completed",
      message: `Carried ${finalGrade ?? "—"} (${finalScore ?? 0}/5) across rebase without re-running LLM ($0.00)`
    });

    const counts = gradeFindings(finalFindings).counts;
    // Finalize the claimed carry review (strictly fenced by our ownerToken), insert the PR row
    // ONLY if absent, conditionally promote the PR summary ONLY if our review finalized to completed
    // and the PR row still matches the verified target (or advances from verified source), and update
    // review_count in ONE atomic D1 batch.
    await env.ERRORS_DB.batch([
      env.ERRORS_DB.prepare(
        `UPDATE admin_pr_reviews
         SET status = 'completed',
             stage = 'completed',
             steps_json = ?,
             error_message = NULL,
             posted_to_github_at = COALESCE(?, posted_to_github_at),
             posted_review_id = COALESCE(?, posted_review_id),
             posted_by = COALESCE(?, posted_by),
             completed_at = ?
         WHERE id = ? AND status = 'running' AND stage IN (?, ?)`
      ).bind(
        JSON.stringify(steps),
        postedToGithubAt,
        postedReviewId,
        postedBy,
        nowMs,
        reviewId,
        claimStage,
        postingStage
      ),
      buildInsertIgnorePrStmt(env.ERRORS_DB, options.repo, fetched.pr, nowMs),
      env.ERRORS_DB.prepare(
        `UPDATE admin_pull_requests SET
           head_sha = CASE WHEN head_sha = '' OR (head_sha = ?12 AND ?14 IS NOT NULL AND synced_at = ?14) THEN ?9 ELSE head_sha END,
           base_sha = CASE WHEN base_sha = '' OR (head_sha = ?12 AND ?14 IS NOT NULL AND synced_at = ?14) THEN ?10 ELSE base_sha END,
           synced_at = MAX(synced_at + 1, ?11),
           latest_review_id = ?1,
           latest_score = ?2,
           latest_grade = ?3,
           open_p0_count = ?4,
           open_p1_count = ?5,
           open_p2_count = ?6
         WHERE repo = ?7 AND pr_number = ?8
           AND EXISTS (
             SELECT 1 FROM admin_pr_reviews own
             WHERE own.id = ?1 AND own.status = 'completed'
           )
           AND (
             ((head_sha = '' OR head_sha = ?9) AND (base_sha = '' OR base_sha = ?10))
             OR (head_sha = ?12 AND (base_sha = '' OR ?13 = '' OR base_sha = ?13) AND ?14 IS NOT NULL AND synced_at = ?14)
           )
           AND (
             latest_review_id IS NULL
             OR latest_review_id = ?1
             OR NOT EXISTS (
               SELECT 1 FROM admin_pr_reviews cur
               WHERE cur.id = admin_pull_requests.latest_review_id
                 AND cur.status = 'completed'
                 AND cur.head_sha = ?9
                 AND (?10 = '' OR cur.base_sha = ?10)
                 AND COALESCE(cur.completed_at, cur.created_at) >= ?11
             )
           )`
      ).bind(
        reviewId,
        finalScore,
        finalGrade,
        counts.p0,
        counts.p1,
        counts.p2,
        options.repo,
        options.prNumber,
        currentHeadSha,
        currentBaseSha,
        nowMs,
        finalSourceHeadSha,
        finalSourceBaseSha,
        expectedPreCarrySyncedAt
      ),
      env.ERRORS_DB.prepare(
        `UPDATE admin_pull_requests SET
           review_count = COALESCE((SELECT COUNT(*) FROM admin_pr_reviews WHERE repo = ? AND pr_number = ?), 0)
         WHERE repo = ? AND pr_number = ?`
      ).bind(options.repo, options.prNumber, options.repo, options.prNumber)
    ]);
  } catch (err) {
    const errMsg = err instanceof Error ? err.message : String(err);
    await env.ERRORS_DB.prepare(
      `UPDATE admin_pr_reviews
       SET status = 'failed',
           stage = CASE
             WHEN stage LIKE 'carry_posting:%' OR stage = 'carry_posting_failed'
             THEN 'carry_posting_failed'
             WHEN stage LIKE 'carry_claim:%' OR stage = 'carry_claim_failed'
             THEN 'carry_claim_failed'
             ELSE 'failed'
           END,
           error_message = ?,
           completed_at = ?
       WHERE id = ? AND status = 'running' AND stage IN (?, ?)`
    )
      .bind(`Rebase carry failed: ${errMsg}`, Date.now(), reviewId, claimStage, postingStage)
      .run()
      .catch(() => undefined);
    throw err;
  }

  const saved = await env.ERRORS_DB.prepare(`SELECT * FROM admin_pr_reviews WHERE id = ?`)
    .bind(reviewId)
    .first<ReviewRow>();
  if (!saved) {
    return { carried: false, reason: "Carried review row could not be loaded after finalization." };
  }
  if (saved.status !== "completed") {
    return {
      carried: false,
      ...(saved.status === "running" || saved.status === "queued" ? { inProgress: true } : {}),
      review: rowToReviewView(saved),
      reason: "Rebase carry claim was superseded before finalization."
    };
  }
  return { carried: true, review: rowToReviewView(saved) };
};

export const triggerPrReviewService = async (
  env: Env,
  actor: AdminActor,
  adminOrigin: string,
  options: {
    readonly repo: string;
    readonly prNumber: number;
    readonly mode?: ReviewDepth;
    readonly focus?: string;
    readonly model?: string;
    readonly reasoningEffort?: ReasoningEffort;
    readonly enableSpecialists?: boolean;
    readonly useBoatVm?: boolean;
    readonly boatMachine?: BoatMachineClass;
    readonly autoPostReviews?: boolean;
    readonly force?: boolean;
    readonly idempotencyKey?: string;
  },
  nowMs = Date.now()
): Promise<
  | { readonly ok: true; readonly review: PrReviewRunView; readonly carried?: boolean }
  | { readonly ok: false; readonly status: number; readonly error: string; readonly reviewId?: string }
> => {
  if (!env.ERRORS_DB) return { ok: false, status: 503, error: "ERRORS_DB is not configured." };
  if (!env.PR_REVIEWERS) return { ok: false, status: 503, error: "PR_REVIEWERS Durable Object is not configured." };
  const canonicalRepo = canonicalRepoKey(options.repo);
  if (!isValidRepoName(canonicalRepo)) return { ok: false, status: 400, error: "Invalid repo name (expected owner/name)." };
  options = { ...options, repo: canonicalRepo };

  const settings = await loadAdminSettings(env);
  const idempotencyKey = (options as { readonly idempotencyKey?: string }).idempotencyKey?.trim();
  const reviewId = idempotencyKey
    ? `rev_idem_${(await sha256Base64Url(`review-idem:v1:${canonicalRepo}:${options.prNumber}:${idempotencyKey}`)).replace(/[^A-Za-z0-9]/g, "").slice(0, 20)}`
    : `rev_${randomToken(12).replace(/[^A-Za-z0-9]/g, "").slice(0, 16)}`;
  const mode: ReviewDepth =
    options.mode === "quick" || options.mode === "full" || options.mode === "deep"
      ? options.mode
      : settings.reviewDepth;
  const model = options.model?.trim() || settings.defaultModel;
  const reasoningEffort: ReasoningEffort = isValidReasoningEffort(options.reasoningEffort)
    ? options.reasoningEffort
    : settings.defaultReasoningEffort;
  const enableSpecialists =
    typeof options.enableSpecialists === "boolean" ? options.enableSpecialists : settings.enableSpecialists;
  const useBoatVm =
    typeof options.useBoatVm === "boolean" ? options.useBoatVm : settings.enableBoatVm;
  const boatMachine: BoatMachineClass =
    options.boatMachine === "small" || options.boatMachine === "default" || options.boatMachine === "large"
      ? options.boatMachine
      : settings.boatMachine;
  const autoPostReviews =
    typeof options.autoPostReviews === "boolean" ? options.autoPostReviews : settings.autoPostReviews;

  // Ensure PR exists in DB and check if head SHA changed after a rebase
  const [existingPrRow, latestCompleted] = await Promise.all([
    env.ERRORS_DB.prepare(
      `SELECT head_sha, base_sha, synced_at FROM admin_pull_requests WHERE repo = ? AND pr_number = ?`
    )
      .bind(options.repo, options.prNumber)
      .first<{ head_sha: string; base_sha: string; synced_at: number }>(),
    !options.force
      ? env.ERRORS_DB.prepare(
          `SELECT id, head_sha FROM admin_pr_reviews
           WHERE repo = ? AND pr_number = ? AND status = 'completed'
           ORDER BY created_at DESC LIMIT 1`
        )
          .bind(options.repo, options.prNumber)
          .first<{ id: string; head_sha: string }>()
          .catch(() => null)
      : Promise.resolve(null)
  ]);

  let prRow: { head_sha: string; base_sha: string } | null = existingPrRow;
  if (!prRow || !prRow.head_sha || !prRow.base_sha || (latestCompleted && !options.force)) {
    const expectedSyncedAt = existingPrRow ? existingPrRow.synced_at : null;
    const bot = await getBotTokenForRepo(env, { repo: options.repo, permissions: "read" });
    if (bot.ok) {
      const fetched = await fetchSinglePullRequest(bot.token, options.repo, options.prNumber);
      if (fetched.ok) {
        const upsertRes = await upsertSyncedPr(env.ERRORS_DB, options.repo, fetched.pr, nowMs, {
          expectedSyncedAt
        });
        if (upsertRes.applied) {
          prRow = { head_sha: fetched.pr.headSha, base_sha: fetched.pr.baseSha };
        } else {
          // A newer concurrent sync/webhook won the CAS fence: reload the winning snapshot instead of regressing!
          const winner = await env.ERRORS_DB.prepare(
            `SELECT head_sha, base_sha FROM admin_pull_requests WHERE repo = ? AND pr_number = ?`
          )
            .bind(options.repo, options.prNumber)
            .first<{ head_sha: string; base_sha: string }>();
          if (winner) prRow = winner;
        }
      }
    }
  }

  // If the PR was rebased to a new headSha and caller didn't pass `force: true`,
  // carry the prior completed review forward when every commit's patch is identical.
  if (
    !options.force &&
    latestCompleted?.head_sha &&
    prRow?.head_sha &&
    prRow.head_sha !== latestCompleted.head_sha
  ) {
    const carried = await tryCarryReviewAcrossRebaseService(
      env,
      actor,
      adminOrigin,
      {
        repo: options.repo,
        prNumber: options.prNumber,
        headSha: prRow.head_sha,
        baseSha: prRow.base_sha,
        requestedMode: mode,
        focus: options.focus,
        enableSpecialists,
        autoPostReviews
      },
      nowMs
    ).catch(() => ({
      carried: false as const,
      reason: "rebase_check_error",
      inProgress: false as const,
      review: undefined as PrReviewRunView | undefined
    }));
    if (carried.carried) {
      return { ok: true, review: carried.review, carried: true };
    }
    if (carried.inProgress && carried.review) {
      return { ok: true, review: carried.review, carried: true };
    }
  }

  // Treat any already-created idempotencyKey review ID as immutable (including failed/canceled)
  // so reusing an idempotency key never resets an initialized DO or wipes its pending Boat cleanup.
  if (idempotencyKey) {
    const existingIdem = await env.ERRORS_DB.prepare(`SELECT * FROM admin_pr_reviews WHERE id = ?`)
      .bind(reviewId)
      .first<ReviewRow>();
    if (existingIdem) {
      const reconciled =
        existingIdem.status === "queued" || existingIdem.status === "running"
          ? await getPrReviewService(env, reviewId, nowMs)
          : null;
      return { ok: true, review: reconciled ?? rowToReviewView(existingIdem) };
    }
  }

  const targetHeadSha = prRow?.head_sha ?? "";
  const targetBaseSha = prRow?.base_sha ?? "";

  // Never dispatch an unclaimed non-forced review when the target PR revision cannot be resolved
  // (e.g. unsynced PR during a transient GitHub outage), otherwise concurrent triggers can launch
  // duplicate paid reviews for the same revision once GitHub recovers.
  if (!options.force && (!targetHeadSha || !targetBaseSha)) {
    return {
      ok: false,
      status: 503,
      error: "Unable to resolve PR revision (head/base SHA) from GitHub; retry shortly."
    };
  }

  const activeMatchesTargetRevision = (active: PrReviewRunView): boolean => {
    if (!targetHeadSha) return true;
    const isUnscoped = active.stage === "queued" || !active.headSha;
    if (isUnscoped) {
      // Unscoped queued run: only reuse if its provisional SHAs are empty or match BOTH target SHAs.
      if (active.headSha && active.headSha !== targetHeadSha) return false;
      if (targetBaseSha && active.baseSha && active.baseSha !== targetBaseSha) return false;
      return true;
    }
    if (active.headSha !== targetHeadSha) return false;
    if (targetBaseSha && active.baseSha !== targetBaseSha) return false;
    return true;
  };

  // Deduplicate against an already-active run on the same PR & exact (head, base) revision when not forced.
  if (!options.force) {
    const activeRuns = await env.ERRORS_DB.prepare(
      `SELECT * FROM admin_pr_reviews
       WHERE repo = ? AND pr_number = ? AND status IN ('queued', 'running') AND id NOT LIKE 'rev_carry_%'
       ORDER BY created_at DESC LIMIT 5`
    )
      .bind(options.repo, options.prNumber)
      .all<ReviewRow>();
    for (const activeRun of activeRuns.results) {
      const reconciledActive = await getPrReviewService(env, activeRun.id, nowMs);
      if (
        reconciledActive &&
        (reconciledActive.status === "queued" || reconciledActive.status === "running") &&
        activeMatchesTargetRevision(reconciledActive)
      ) {
        return { ok: true, review: reconciledActive };
      }
    }
  }

  const initialSteps = JSON.stringify([{ ts: nowMs, stage: "queued", message: `Queued by ${actor.email}` }]);

  // Route ALL non-forced triggers (regardless of idempotencyKey) through ONE atomic D1 claim +
  // insert transaction keyed by exact (repo, prNumber, headSha, baseSha), so concurrent admins or
  // callers using distinct idempotency keys can never launch duplicate paid reviews of the same revision.
  if (!options.force) {
    const activeClaimKey = `review_start:${options.repo}:${options.prNumber}:${targetHeadSha}:${targetBaseSha}`;
    const claimBatch = await env.ERRORS_DB.batch([
      env.ERRORS_DB.prepare(
        `INSERT INTO admin_refresh_locks (connection_id, owner_id, expires_at)
         SELECT ?1, ?2, ?3
         FROM (SELECT 1)
         WHERE NOT EXISTS (
           SELECT 1 FROM admin_pr_reviews WHERE id = ?2
         )
         ON CONFLICT(connection_id) DO UPDATE SET
           owner_id = excluded.owner_id,
           expires_at = excluded.expires_at
         WHERE admin_refresh_locks.expires_at <= ?4
            OR NOT EXISTS (
              SELECT 1 FROM admin_pr_reviews r
              WHERE r.id = admin_refresh_locks.owner_id
                AND r.status IN ('queued', 'running')
                AND r.head_sha = ?5
                AND r.base_sha = ?6
            )`
      ).bind(activeClaimKey, reviewId, nowMs + 600_000, nowMs, targetHeadSha, targetBaseSha),
      env.ERRORS_DB.prepare(
        `INSERT OR IGNORE INTO admin_pr_reviews
           (id, repo, pr_number, head_sha, base_sha, status, stage, mode, focus, model, provider,
            use_boat_vm, boat_vm_status, steps_json, triggered_by_user_id, triggered_by_email, created_at)
         SELECT ?1, ?2, ?3, ?4, ?5, 'queued', 'queued', ?6, ?7, ?8, 'chatgpt', ?9, 'unused', ?10, ?11, ?12, ?13
         WHERE EXISTS (
           SELECT 1 FROM admin_refresh_locks
           WHERE connection_id = ?14 AND owner_id = ?1
         )`
      ).bind(
        reviewId,
        options.repo,
        options.prNumber,
        targetHeadSha,
        targetBaseSha,
        mode,
        options.focus?.trim() || null,
        model,
        useBoatVm ? 1 : 0,
        initialSteps,
        actor.userId,
        actor.email,
        nowMs,
        activeClaimKey
      )
    ]);
    const insertedChanges = claimBatch[1]?.meta?.changes ?? 0;
    if (insertedChanges === 0) {
      if (idempotencyKey) {
        const sameKeyExisting = await getPrReviewService(env, reviewId, nowMs);
        if (sameKeyExisting) {
          return { ok: true, review: sameKeyExisting };
        }
      }
      const winnerLock = await env.ERRORS_DB.prepare(
        `SELECT owner_id FROM admin_refresh_locks WHERE connection_id = ?`
      )
        .bind(activeClaimKey)
        .first<{ owner_id: string }>();
      if (winnerLock?.owner_id) {
        const winnerRev = await getPrReviewService(env, winnerLock.owner_id, nowMs);
        if (
          winnerRev &&
          (winnerRev.status === "queued" || winnerRev.status === "running") &&
          winnerRev.headSha === targetHeadSha &&
          winnerRev.baseSha === targetBaseSha
        ) {
          return { ok: true, review: winnerRev };
        }
      }
      return { ok: false, status: 409, error: "A review for this PR revision is already starting." };
    }
  } else {
    const insertRes = await env.ERRORS_DB.prepare(
      `INSERT OR IGNORE INTO admin_pr_reviews
         (id, repo, pr_number, head_sha, base_sha, status, stage, mode, focus, model, provider,
          use_boat_vm, boat_vm_status, steps_json, triggered_by_user_id, triggered_by_email, created_at)
       VALUES (?, ?, ?, ?, ?, 'queued', 'queued', ?, ?, ?, 'chatgpt', ?, 'unused', ?, ?, ?, ?)`
    )
      .bind(
        reviewId,
        options.repo,
        options.prNumber,
        targetHeadSha,
        targetBaseSha,
        mode,
        options.focus?.trim() || null,
        model,
        useBoatVm ? 1 : 0,
        initialSteps,
        actor.userId,
        actor.email,
        nowMs
      )
      .run();
    if (idempotencyKey && (insertRes.meta?.changes ?? 0) === 0) {
      const existingWinner = await getPrReviewService(env, reviewId, nowMs);
      if (existingWinner) {
        return { ok: true, review: existingWinner };
      }
    }
  }

  const stub = env.PR_REVIEWERS.get(env.PR_REVIEWERS.idFromName(`rev/${reviewId}`));
  const startPayload: StartReviewPayload = {
    reviewId,
    repo: options.repo,
    prNumber: options.prNumber,
    ...(!options.force && targetHeadSha && targetBaseSha
      ? { claimedHeadSha: targetHeadSha, claimedBaseSha: targetBaseSha }
      : {}),
    mode,
    ...(options.focus?.trim() ? { focus: options.focus.trim() } : {}),
    model,
    reasoningEffort,
    enableSpecialists,
    useBoatVm,
    boatMachine,
    autoPostReviews,
    customInstructions: settings.customInstructions,
    adminOrigin,
    triggeredByUserId: actor.userId,
    triggeredByEmail: actor.email
  };

  const probeAcceptedStart = async (): Promise<
    | { readonly state: "accepted"; readonly review: PrReviewRunView }
    | { readonly state: "not_initialized" }
    | { readonly state: "unknown" }
  > => {
    try {
      const probe = await stub.fetch("https://pr-reviewer.internal/status");
      if (probe.ok) {
        const live = (await probe.json().catch(() => null)) as { status?: string } | null;
        if (
          live?.status === "running" ||
          live?.status === "completed" ||
          live?.status === "canceled" ||
          live?.status === "failed"
        ) {
          const saved = await env.ERRORS_DB!.prepare(`SELECT * FROM admin_pr_reviews WHERE id = ?`)
            .bind(reviewId)
            .first<ReviewRow>();
          if (saved) {
            return { state: "accepted", review: rowToReviewView(saved) };
          }
        }
        return { state: "unknown" };
      }
      if (probe.status === 404) {
        return { state: "not_initialized" };
      }
      return { state: "unknown" };
    } catch {
      return { state: "unknown" };
    }
  };

  let startRes: Response | null = null;
  let startErr: unknown = null;
  try {
    startRes = await stub.fetch("https://pr-reviewer.internal/start", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(startPayload)
    });
  } catch (err) {
    startErr = err;
  }

  // On ambiguous transport failure, DO NOT immediately mark the review failed: the DO may have
  // already accepted /start and armed its alarm. Reconcile against the SAME DO first!
  if (startErr !== null) {
    const firstProbe = await probeAcceptedStart();
    if (firstProbe.state === "accepted") {
      return { ok: true, review: firstProbe.review };
    }
    if (firstProbe.state === "not_initialized") {
      // Confirmed the DO never initialized state: retry idempotent /start once, distinguishing a
      // transport exception (re-probe!) from a confirmed HTTP error response.
      let retryRes: Response | null = null;
      let retryThrew: unknown = null;
      try {
        retryRes = await stub.fetch("https://pr-reviewer.internal/start", {
          method: "POST",
          headers: { "content-type": "application/json" },
          body: JSON.stringify(startPayload)
        });
      } catch (err) {
        retryThrew = err;
      }

      if (retryRes?.ok) {
        startRes = retryRes;
        startErr = null;
      } else if (retryThrew !== null) {
        const secondProbe = await probeAcceptedStart();
        if (secondProbe.state === "accepted") {
          return { ok: true, review: secondProbe.review };
        }
        if (secondProbe.state === "not_initialized") {
          const errMsg = `Failed to start PrReviewer DO: ${retryThrew instanceof Error ? retryThrew.message : String(retryThrew)}`;
          await markOrphanedReviewFailedInD1(
            env.ERRORS_DB,
            { id: reviewId, stage: "queued", steps_json: initialSteps, started_at: null, created_at: nowMs },
            errMsg,
            Date.now()
          );
          return { ok: false, status: 500, error: errMsg, reviewId };
        }
        // Still unknown after second transport error: preserve queued row and return reviewId.
        const errMsg = `Ambiguous PrReviewer DO start retry (${retryThrew instanceof Error ? retryThrew.message : String(retryThrew)}); check review ${reviewId} before retrying.`;
        return { ok: false, status: 503, error: errMsg, reviewId };
      } else {
        const retryStatus = retryRes?.status;
        const errMsg = `Failed to start PrReviewer DO (HTTP ${retryStatus ?? "unknown"})`;
        if (retryStatus === 503) {
          const after503Probe = await probeAcceptedStart();
          if (after503Probe.state === "not_initialized") {
            await markOrphanedReviewFailedInD1(
              env.ERRORS_DB,
              { id: reviewId, stage: "queued", steps_json: initialSteps, started_at: null, created_at: nowMs },
              errMsg,
              Date.now()
            );
          }
          return { ok: false, status: 503, error: errMsg, reviewId };
        }
        await markOrphanedReviewFailedInD1(
          env.ERRORS_DB,
          { id: reviewId, stage: "queued", steps_json: initialSteps, started_at: null, created_at: nowMs },
          errMsg,
          Date.now()
        );
        return { ok: false, status: 500, error: errMsg, reviewId };
      }
    }

    if (startErr !== null) {
      const errMsg = `Ambiguous PrReviewer DO start (${startErr instanceof Error ? startErr.message : String(startErr)}); check review ${reviewId} before retrying.`;
      return { ok: false, status: 503, error: errMsg, reviewId };
    }
  }

  if (!startRes || !startRes.ok) {
    const httpStatus = startRes?.status;
    const errMsg = `Failed to start PrReviewer DO (HTTP ${httpStatus ?? "unknown"})`;
    if (httpStatus === 503) {
      const after503Probe = await probeAcceptedStart();
      if (after503Probe.state === "not_initialized") {
        await markOrphanedReviewFailedInD1(
          env.ERRORS_DB,
          { id: reviewId, stage: "queued", steps_json: initialSteps, started_at: null, created_at: nowMs },
          errMsg,
          Date.now()
        );
      }
      return { ok: false, status: 503, error: errMsg, reviewId };
    }
    await markOrphanedReviewFailedInD1(
      env.ERRORS_DB,
      { id: reviewId, stage: "queued", steps_json: initialSteps, started_at: null, created_at: nowMs },
      errMsg,
      Date.now()
    );
    return { ok: false, status: 500, error: errMsg, reviewId };
  }

  const saved = await env.ERRORS_DB.prepare(`SELECT * FROM admin_pr_reviews WHERE id = ?`)
    .bind(reviewId)
    .first<ReviewRow>();
  return { ok: true, review: rowToReviewView(saved!) };
};

export const getPrReviewService = async (
  env: Env,
  reviewId: string,
  nowMs = Date.now()
): Promise<PrReviewRunView | null> => {
  if (!env.ERRORS_DB) return null;
  const row = await env.ERRORS_DB.prepare(`SELECT * FROM admin_pr_reviews WHERE id = ?`)
    .bind(reviewId)
    .first<ReviewRow>();
  if (!row) return null;
  const view = rowToReviewView(row);

  // Keep terminal reviews with pending Boat sandbox cleanup eligible for status-driven
  // DO cleanup retries and missing-alarm repair while leaving settled historical reviews D1-only.
  const needsTerminalCleanupPoll =
    view.status !== "queued" &&
    view.status !== "running" &&
    !row.id.startsWith("rev_carry_") &&
    (row.boat_vm_status === "cleanup_pending" || (row.use_boat_vm !== 0 && row.boat_vm_status === "running"));

  if (needsTerminalCleanupPoll && env.PR_REVIEWERS) {
    try {
      const stub = env.PR_REVIEWERS.get(env.PR_REVIEWERS.idFromName(`rev/${reviewId}`));
      const res = await stub.fetch("https://pr-reviewer.internal/status");
      if (res.ok) {
        const live = (await res.json()) as Partial<PrReviewRunView>;
        return {
          ...view,
          boatSandboxId: live.boatSandboxId ?? view.boatSandboxId,
          boatVmStatus: live.boatVmStatus ?? view.boatVmStatus,
          boatLogs: live.boatLogs ?? view.boatLogs,
          steps: live.steps ?? view.steps
        };
      }
    } catch {
      // Return D1 snapshot on transient DO failure
    }
  }

  // If actively running, overlay fresh live progress from the Durable Object
  if (view.status === "queued" || view.status === "running") {
    const idleMs = Math.max(0, nowMs - lastReviewActivityMs(row));
    if (row.id.startsWith("rev_carry_")) {
      if (idleMs >= CARRY_CLAIM_STALE_MS) {
        await markOrphanedReviewFailedInD1(
          env.ERRORS_DB,
          row,
          "Rebase carry claim timed out before finishing. Trigger carry again to retry safely.",
          nowMs
        );
        const refreshed = await env.ERRORS_DB.prepare(`SELECT * FROM admin_pr_reviews WHERE id = ?`)
          .bind(reviewId)
          .first<ReviewRow>();
        return refreshed ? rowToReviewView(refreshed) : view;
      }
      return view;
    }
    if (env.PR_REVIEWERS) {
      try {
        const stub = env.PR_REVIEWERS.get(env.PR_REVIEWERS.idFromName(`rev/${reviewId}`));
        const res = await stub.fetch("https://pr-reviewer.internal/status");
        if (res.ok) {
          const live = (await res.json()) as Partial<PrReviewRunView>;
          return {
            ...view,
            headSha: live.headSha || view.headSha,
            baseSha: live.baseSha || view.baseSha,
            status: live.status ?? view.status,
            stage: live.stage ?? view.stage,
            mode: live.mode ?? view.mode,
            riskTier: live.riskTier ?? view.riskTier,
            specialists: live.specialists ?? view.specialists,
            coverage: live.coverage ?? view.coverage,
            diffPatchId: live.diffPatchId ?? view.diffPatchId,
            commitPatchIds: live.commitPatchIds ?? view.commitPatchIds,
            carriedFromReviewId: live.carriedFromReviewId ?? view.carriedFromReviewId,
            carriedFromHeadSha: live.carriedFromHeadSha ?? view.carriedFromHeadSha,
            boatSandboxId: live.boatSandboxId ?? view.boatSandboxId,
            boatVmStatus: live.boatVmStatus ?? view.boatVmStatus,
            boatLogs: live.boatLogs ?? view.boatLogs,
            summary: live.summary ?? view.summary,
            prImpact: live.prImpact ?? view.prImpact,
            score: live.score ?? view.score,
            grade: live.grade ?? view.grade,
            penalty: live.penalty ?? view.penalty,
            findings: live.findings ?? view.findings,
            droppedFindings: live.droppedFindings ?? view.droppedFindings,
            resolved: live.resolved ?? view.resolved,
            steps: live.steps ?? view.steps,
            usage: live.usage ?? view.usage,
            errorMessage: live.errorMessage ?? view.errorMessage,
            postedToGithubAt: live.postedToGithubAt ?? view.postedToGithubAt,
            postedReviewId: live.postedReviewId ?? view.postedReviewId,
            postedBy: live.postedBy ?? view.postedBy,
            startedAt: live.startedAt ?? view.startedAt,
            completedAt: live.completedAt ?? view.completedAt
          };
        }
        if (res.status === 404 && idleMs >= STALE_QUEUED_NO_DO_MS) {
          await markOrphanedReviewFailedInD1(
            env.ERRORS_DB,
            row,
            `Review never started or worker state was lost while in stage '${row.stage}'. Click Retry to run again.`,
            nowMs
          );
          const refreshed = await env.ERRORS_DB.prepare(`SELECT * FROM admin_pr_reviews WHERE id = ?`)
            .bind(reviewId)
            .first<ReviewRow>();
          return refreshed ? rowToReviewView(refreshed) : view;
        }
      } catch {
        // Fall through to timestamp-based staleness check
      }
    }
    if (idleMs >= STALE_UNREACHABLE_REVIEW_MS) {
      await markOrphanedReviewFailedInD1(
        env.ERRORS_DB,
        row,
        `Review timed out after ${Math.max(1, Math.round(idleMs / 60_000))}m without progress in stage '${row.stage}'. Click Retry to run again.`,
        nowMs
      );
      const refreshed = await env.ERRORS_DB.prepare(`SELECT * FROM admin_pr_reviews WHERE id = ?`)
        .bind(reviewId)
        .first<ReviewRow>();
      return refreshed ? rowToReviewView(refreshed) : view;
    }
  }
  return view;
};

export const postPrCommentService = async (
  env: Env,
  actor: AdminActor,
  options: {
    readonly repo: string;
    readonly prNumber: number;
    readonly body: string;
    readonly path?: string;
    readonly line?: number;
    readonly side?: "LEFT" | "RIGHT";
    readonly headSha?: string;
    readonly baseSha?: string;
    readonly postAs?: "user" | "bot" | "auto";
    readonly githubLogin?: string;
  },
  nowMs = Date.now()
): Promise<
  | { readonly ok: true; readonly comment: PrCommentView; readonly postedAs: string }
  | { readonly ok: false; readonly status: number; readonly error: string }
> => {
  if (!env.ERRORS_DB) return { ok: false, status: 503, error: "ERRORS_DB is not configured." };
  const canonicalRepo = canonicalRepoKey(options.repo);
  if (!isValidRepoName(canonicalRepo)) return { ok: false, status: 400, error: "Invalid repo name (expected owner/name)." };
  options = { ...options, repo: canonicalRepo };
  const text = options.body.trim();
  if (!text) return { ok: false, status: 400, error: "Comment body cannot be empty." };

  const tok = await resolveCommentPostingToken(
    env,
    actor,
    options.repo,
    options.postAs ?? "user",
    nowMs,
    options.githubLogin
  );
  if (!tok.ok) return { ok: false, status: 400, error: tok.error };

  let kind: "issue" | "inline" = "issue";
  let result:
    | { readonly ok: true; readonly id: number; readonly htmlUrl: string; readonly login: string; readonly avatarUrl: string | null }
    | { readonly ok: false; readonly error: string };

  if (options.path && options.line) {
    kind = "inline";
    const expectedHeadSha = options.headSha?.trim() || "";
    const expectedBaseSha = options.baseSha?.trim() || "";
    if (!expectedHeadSha) {
      return {
        ok: false,
        status: 400,
        error: "headSha is required when posting an inline diff comment so it stays pinned to the viewed diff."
      };
    }

    const verifyInlineRevision = async (): Promise<
      { readonly ok: true } | { readonly ok: false; readonly status: number; readonly error: string }
    > => {
      const livePr = await fetchSinglePullRequest(tok.token, options.repo, options.prNumber);
      if (!livePr.ok) {
        return { ok: false, status: 502, error: `Unable to verify PR revision before posting inline comment: ${livePr.error}` };
      }
      if (
        livePr.pr.headSha !== expectedHeadSha ||
        (expectedBaseSha && livePr.pr.baseSha !== expectedBaseSha)
      ) {
        return {
          ok: false,
          status: 409,
          error: `PR revision changed since this diff was viewed (viewed ${expectedBaseSha ? `${expectedBaseSha.slice(0, 8)}..` : ""}${expectedHeadSha.slice(0, 8)}, current ${livePr.pr.baseSha.slice(0, 8)}..${livePr.pr.headSha.slice(0, 8)}). Refresh the diff before commenting.`
        };
      }
      return { ok: true };
    };

    const preCheck = await verifyInlineRevision();
    if (!preCheck.ok) return preCheck;

    const inline = await postGitHubInlineComment(tok.token, options.repo, options.prNumber, {
      body: text,
      commitId: expectedHeadSha,
      path: options.path,
      line: options.line,
      side: options.side ?? "RIGHT"
    });
    if (!inline.ok && inline.status === 422) {
      // Never fall back to an issue comment if the PR revision changed underneath the inline attempt.
      const fallbackCheck = await verifyInlineRevision();
      if (!fallbackCheck.ok) return fallbackCheck;
      kind = "issue";
      result = await postGitHubIssueComment(
        tok.token,
        options.repo,
        options.prNumber,
        `> \`${options.path}:${options.line}\`\n\n${text}`
      );
    } else {
      result = inline;
    }
  } else {
    result = await postGitHubIssueComment(tok.token, options.repo, options.prNumber, text);
  }

  if (!result.ok) return { ok: false, status: 502, error: result.error };

  const id = `gh_${kind}_${result.id}`;
  try {
    await env.ERRORS_DB.batch([
      env.ERRORS_DB.prepare(
        `INSERT INTO admin_pr_comments
           (id, repo, pr_number, github_comment_id, kind, author_login, author_avatar, body, path, line, html_url, posted_via_admin, created_at, updated_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 1, ?, ?)
         ON CONFLICT(id) DO UPDATE SET posted_via_admin = 1`
      ).bind(
        id,
        options.repo,
        options.prNumber,
        result.id,
        kind,
        result.login,
        result.avatarUrl,
        text,
        kind === "inline" ? options.path ?? null : null,
        kind === "inline" ? options.line ?? null : null,
        result.htmlUrl,
        nowMs,
        nowMs
      ),
      env.ERRORS_DB.prepare(
        `UPDATE admin_pull_requests SET synced_at = MAX(synced_at + 1, ?) WHERE repo = ? AND pr_number = ?`
      ).bind(nowMs, options.repo, options.prNumber),
      buildBumpPrCommentGenStmt(env.ERRORS_DB, options.repo, options.prNumber, nowMs, "comment_post")
    ]);
  } catch (err) {
    console.error(
      "postPrCommentService: failed to cache confirmed GitHub comment in D1",
      err instanceof Error ? err.message : String(err)
    );
  }

  return {
    ok: true,
    postedAs: tok.label,
    comment: {
      id,
      repo: options.repo,
      prNumber: options.prNumber,
      githubCommentId: result.id,
      kind,
      authorLogin: result.login,
      authorAvatar: result.avatarUrl,
      body: text,
      path: kind === "inline" ? options.path ?? null : null,
      line: kind === "inline" ? options.line ?? null : null,
      reviewState: null,
      htmlUrl: result.htmlUrl,
      postedViaAdmin: true,
      createdAt: nowMs,
      updatedAt: nowMs
    }
  };
};

export const submitPrReviewService = async (
  env: Env,
  actor: AdminActor,
  adminOrigin: string,
  options: {
    readonly repo: string;
    readonly prNumber: number;
    readonly event: "APPROVE" | "REQUEST_CHANGES" | "COMMENT";
    readonly body?: string;
    readonly reviewId?: string;
    readonly includeFindingIds?: readonly string[];
    readonly postAs?: "user" | "bot" | "auto";
    readonly githubLogin?: string;
  },
  nowMs = Date.now()
): Promise<
  | {
      readonly ok: true;
      readonly githubReviewId: number;
      readonly htmlUrl: string;
      readonly postedAs: string;
      readonly fallbackWithoutInline?: boolean;
      readonly cacheWarning?: string;
    }
  | { readonly ok: false; readonly status: number; readonly error: string }
> => {
  if (!env.ERRORS_DB) return { ok: false, status: 503, error: "ERRORS_DB is not configured." };
  const canonicalRepo = canonicalRepoKey(options.repo);
  if (!isValidRepoName(canonicalRepo)) return { ok: false, status: 400, error: "Invalid repo name (expected owner/name)." };
  options = { ...options, repo: canonicalRepo };
  const tok = await resolveCommentPostingToken(
    env,
    actor,
    options.repo,
    options.postAs ?? "user",
    nowMs,
    options.githubLogin
  );
  if (!tok.ok) return { ok: false, status: 400, error: tok.error };

  let bodyText = options.body?.trim() ?? "";
  let inlineComments: { path: string; line: number; body: string }[] = [];
  let headSha: string | undefined;
  let baseSha: string | undefined;

  if (options.reviewId) {
    const rev = await getPrReviewService(env, options.reviewId);
    if (
      !rev ||
      rev.repo.toLowerCase() !== options.repo.toLowerCase() ||
      rev.prNumber !== options.prNumber
    ) {
      return {
        ok: false,
        status: 404,
        error: `Review ${options.reviewId} not found for ${options.repo}#${options.prNumber}.`
      };
    }
    headSha = rev.headSha || undefined;
    baseSha = rev.baseSha || undefined;
    const isDecisionEvent = options.event === "APPROVE" || options.event === "REQUEST_CHANGES";
    if (isDecisionEvent && (!headSha || !baseSha)) {
      return {
        ok: false,
        status: 409,
        error: `Saved review ${options.reviewId} is missing recorded head/base commit SHAs and cannot be submitted as ${options.event}.`
      };
    }
    const chosen =
      options.includeFindingIds && options.includeFindingIds.length > 0
        ? rev.findings.filter((f) => options.includeFindingIds!.includes(f.id))
        : rev.findings.filter((f) => f.severity !== "style");

    if (!bodyText) {
      bodyText = formatGitHubReviewMarkdown({
        grade: rev.grade ?? "—",
        score: rev.score ?? 0,
        penalty: rev.penalty ?? 0,
        riskTier: rev.riskTier,
        headSha: rev.headSha || null,
        mode: rev.mode,
        coverage: rev.coverage,
        summary: rev.summary ?? "",
        findings: chosen,
        droppedCount: rev.droppedFindings.length,
        boatVmUsed: rev.boatLogs.length > 0,
        usage: rev.usage,
        model: rev.model,
        adminUrl: `${adminOrigin}/prs/${options.repo}/${options.prNumber}`
      });
    }
    inlineComments = chosen.slice(0, 15).map((f) => ({
      path: f.path,
      line: f.line,
      body: formatFindingInlineComment(f)
    }));
  }

  if (!bodyText && options.event !== "APPROVE") {
    return { ok: false, status: 400, error: "Review body is required for COMMENT or REQUEST_CHANGES." };
  }

  // For decision reviews (APPROVE or REQUEST_CHANGES) backed by a saved review, verify BOTH recorded
  // head and base SHAs match the live PR immediately before initial submission AND before any 422 fallback.
  const requiresSavedDecisionCheck =
    Boolean(options.reviewId) && (options.event === "APPROVE" || options.event === "REQUEST_CHANGES");
  const verifySavedDecisionRevision = async (): Promise<void> => {
    if (!requiresSavedDecisionCheck) return;
    if (!headSha || !baseSha) {
      throw new ApprovalRevisionError(
        409,
        `Saved review ${options.reviewId} is missing recorded head/base commit SHAs.`
      );
    }
    const livePr = await fetchSinglePullRequest(tok.token, options.repo, options.prNumber);
    if (!livePr.ok) {
      throw new ApprovalRevisionError(502, `Unable to verify current PR revision before ${options.event}: ${livePr.error}`);
    }
    if (livePr.pr.headSha !== headSha || livePr.pr.baseSha !== baseSha) {
      throw new ApprovalRevisionError(
        409,
        `PR revision changed since review ${options.reviewId} (reviewed ${baseSha.slice(0, 8)}..${headSha.slice(0, 8)}, current ${livePr.pr.baseSha.slice(0, 8)}..${livePr.pr.headSha.slice(0, 8)}). Re-review before submitting ${options.event}.`
      );
    }
  };

  let submitted: Awaited<ReturnType<typeof submitGitHubPullReview>>;
  try {
    await verifySavedDecisionRevision();
    submitted = await submitGitHubPullReview(tok.token, options.repo, options.prNumber, {
      ...(headSha ? { commitId: headSha } : {}),
      body: bodyText,
      event: options.event,
      comments: inlineComments,
      ...(options.reviewId && headSha ? { requireCommitPin: true } : {}),
      ...(requiresSavedDecisionCheck
        ? {
            beforeDispatch: async (attempt) => {
              if (attempt !== "initial") {
                await verifySavedDecisionRevision();
              }
            }
          }
        : {})
    });
  } catch (err) {
    if (err instanceof ApprovalRevisionError) {
      return { ok: false, status: err.status, error: err.message };
    }
    throw err;
  }
  if (!submitted.ok) return { ok: false, status: 502, error: submitted.error };

  const effectiveEvent = submitted.effectiveEvent ?? options.event;
  const id = `gh_review_${submitted.id}`;
  const reviewCacheStmts: D1PreparedStatement[] = [
    env.ERRORS_DB.prepare(
      `INSERT INTO admin_pr_comments
         (id, repo, pr_number, github_comment_id, kind, author_login, author_avatar, body, review_state, html_url, posted_via_admin, created_at, updated_at)
       VALUES (?, ?, ?, ?, 'review', ?, ?, ?, ?, ?, 1, ?, ?)
       ON CONFLICT(id) DO UPDATE SET posted_via_admin = 1`
    ).bind(
      id,
      options.repo,
      options.prNumber,
      submitted.id,
      submitted.login,
      submitted.avatarUrl,
      bodyText || `Submitted review: ${effectiveEvent}`,
      effectiveEvent,
      submitted.htmlUrl,
      nowMs,
      nowMs
    ),
    env.ERRORS_DB.prepare(
      `UPDATE admin_pull_requests SET synced_at = MAX(synced_at + 1, ?) WHERE repo = ? AND pr_number = ?`
    ).bind(nowMs, options.repo, options.prNumber),
    buildBumpPrCommentGenStmt(env.ERRORS_DB, options.repo, options.prNumber, nowMs, "review_post")
  ];
  if (options.reviewId) {
    reviewCacheStmts.push(
      env.ERRORS_DB.prepare(
        `UPDATE admin_pr_reviews
         SET posted_to_github_at = MAX(COALESCE(posted_to_github_at, 0) + 1, ?1),
             posted_review_id = ?2,
             posted_by = ?3
         WHERE id = ?4 AND LOWER(repo) = LOWER(?5) AND pr_number = ?6`
      ).bind(nowMs, String(submitted.id), tok.label, options.reviewId, options.repo, options.prNumber)
    );
  }
  let cacheWriteFailed = false;
  try {
    await env.ERRORS_DB.batch(reviewCacheStmts);
  } catch (err) {
    cacheWriteFailed = true;
    console.error(
      "submitPrReviewService: failed to cache confirmed GitHub review in D1",
      err instanceof Error ? err.message : String(err)
    );
  }

  return {
    ok: true,
    githubReviewId: submitted.id,
    htmlUrl: submitted.htmlUrl,
    postedAs: tok.label,
    ...(submitted.fallbackWithoutInline ? { fallbackWithoutInline: true } : {}),
    ...(cacheWriteFailed ? { cacheWarning: "GitHub review posted, but local cache update failed; refresh PR to sync." } : {})
  };
};

// ── GitHub Webhook (`POST /webhooks/github`) ─────────────────────────────────

const MAX_GITHUB_WEBHOOK_BODY_BYTES = 1024 * 1024; // 1 MiB
const GITHUB_WEBHOOK_SIG_RE = /^sha256=[0-9a-f]{64}$/i;
const GITHUB_WEBHOOK_DEDUP_TTL_MS = 24 * 60 * 60 * 1000; // 24 hours
const GITHUB_WEBHOOK_PR_COOLDOWN_MS = 10_000; // 10 seconds per (repo, prNumber)

const sha256HexBytes = async (rawBytes: Uint8Array): Promise<string> => {
  const digest = await crypto.subtle.digest("SHA-256", rawBytes as BufferSource);
  return Array.from(new Uint8Array(digest), (b) => b.toString(16).padStart(2, "0")).join("");
};

const verifyGitHubWebhookSig = async (
  secret: string,
  rawBytes: Uint8Array,
  header: string
): Promise<boolean> => {
  if (!GITHUB_WEBHOOK_SIG_RE.test(header)) return false;
  const key = await crypto.subtle.importKey(
    "raw",
    new TextEncoder().encode(secret),
    { name: "HMAC", hash: "SHA-256" },
    false,
    ["sign"]
  );
  const sig = await crypto.subtle.sign("HMAC", key, rawBytes as BufferSource);
  const hex = Array.from(new Uint8Array(sig))
    .map((b) => b.toString(16).padStart(2, "0"))
    .join("");
  return constantTimeEqualStrings(`sha256=${hex}`, header.toLowerCase());
};

const tryAcquireWebhookWindow = async (
  db: D1Database,
  key: string,
  ownerId: string,
  nowMs: number,
  ttlMs: number
): Promise<boolean> => {
  const res = await db
    .prepare(
      `INSERT INTO admin_refresh_locks (connection_id, owner_id, expires_at)
       VALUES (?1, ?2, ?3)
       ON CONFLICT(connection_id) DO UPDATE SET
         owner_id = excluded.owner_id,
         expires_at = excluded.expires_at
       WHERE admin_refresh_locks.expires_at <= ?4`
    )
    .bind(key, ownerId, nowMs + ttlMs, nowMs)
    .run();
  return (res.meta?.changes ?? 0) === 1;
};

const releaseWebhookWindow = async (db: D1Database, key: string, ownerId: string): Promise<void> => {
  await db
    .prepare(`DELETE FROM admin_refresh_locks WHERE connection_id = ?1 AND owner_id = ?2`)
    .bind(key, ownerId)
    .run()
    .catch(() => undefined);
};

export const handleGitHubWebhook = async (
  request: Request,
  env: Env,
  url: URL,
  nowMs = Date.now()
): Promise<Response | undefined> => {
  if (url.pathname !== "/webhooks/github" || request.method !== "POST") return undefined;
  if (!env.ERRORS_DB) {
    request.body?.cancel().catch(() => {});
    return json({ error: "db_not_configured" }, 503);
  }
  if (!env.GITHUB_WEBHOOK_SECRET) {
    request.body?.cancel().catch(() => {});
    return json({ error: "webhook_secret_not_configured" }, 503);
  }
  const sigHeader = request.headers.get("x-hub-signature-256") ?? "";
  if (!GITHUB_WEBHOOK_SIG_RE.test(sigHeader)) {
    request.body?.cancel().catch(() => {});
    return json({ error: "invalid_signature" }, 401);
  }

  const rawBytes = await readCapped(request, MAX_GITHUB_WEBHOOK_BODY_BYTES);
  if (rawBytes === undefined) {
    return json({ error: "payload_too_large" }, 413);
  }
  const valid = await verifyGitHubWebhookSig(env.GITHUB_WEBHOOK_SECRET, rawBytes, sigHeader);
  if (!valid) return json({ error: "invalid_signature" }, 401);

  const event = request.headers.get("x-github-event") ?? "";
  let payload: Record<string, unknown>;
  try {
    payload = JSON.parse(new TextDecoder().decode(rawBytes)) as Record<string, unknown>;
  } catch {
    return json({ error: "bad_json" }, 400);
  }

  const repoObj = payload.repository as Record<string, unknown> | undefined;
  const fullName = typeof repoObj?.full_name === "string" ? canonicalRepoKey(repoObj.full_name) : "";
  if (event === "pull_request" && fullName && isValidRepoName(fullName)) {
    const settings = await loadAdminSettings(env);
    const isSynced = settings.syncedRepos.some((r) => canonicalRepoKey(r) === fullName);
    const pr = payload.pull_request as Record<string, unknown> | undefined;
    if (isSynced && pr && typeof pr.number === "number" && Number.isInteger(pr.number) && pr.number > 0) {
      const bodyDigest = await sha256HexBytes(rawBytes);

      // Route through the per-PR webhook coordinator Durable Object so repeated deliveries are
      // atomically deduplicated by body digest AND deliveries arriving during the 10-second cooldown
      // durably schedule a coalesced trailing sync alarm instead of being dropped!
      if (env.PR_REVIEWERS) {
        try {
          const whStub = env.PR_REVIEWERS.get(env.PR_REVIEWERS.idFromName(`wh-sync/${fullName}/${pr.number}`));
          const whRes = await whStub.fetch("https://pr-reviewer.internal/webhook-sync", {
            method: "POST",
            headers: { "content-type": "application/json" },
            body: JSON.stringify({
              repo: fullName,
              prNumber: pr.number,
              adminOrigin: url.origin,
              bodyDigest,
              event,
              nowMs
            })
          });
          const whBody = await whRes.json().catch(() => ({ ok: whRes.ok, event }));
          return json(whBody, whRes.status);
        } catch (err) {
          return json(
            { error: "webhook_coordinator_unavailable", event, message: err instanceof Error ? err.message : String(err) },
            503
          );
        }
      }

      // Fallback when PR_REVIEWERS DO binding is absent
      const ownerId = randomToken(16);
      const digestKey = `gh_wh_digest:${bodyDigest}`;
      const rateKey = `gh_wh_pr:${fullName}:${pr.number}`;
      await env.ERRORS_DB.prepare(
        `DELETE FROM admin_refresh_locks WHERE connection_id LIKE 'gh_wh_%' AND expires_at <= ?1`
      )
        .bind(nowMs)
        .run()
        .catch(() => undefined);
      let acquiredDigest = false;
      try {
        acquiredDigest = await tryAcquireWebhookWindow(
          env.ERRORS_DB,
          digestKey,
          ownerId,
          nowMs,
          GITHUB_WEBHOOK_DEDUP_TTL_MS
        );
      } catch {
        return json({ error: "webhook_dedup_unavailable", event }, 503);
      }
      if (!acquiredDigest) {
        return json({ ok: true, event, deduplicated: true });
      }
      let acquiredRate = false;
      try {
        acquiredRate = await tryAcquireWebhookWindow(
          env.ERRORS_DB,
          rateKey,
          ownerId,
          nowMs,
          GITHUB_WEBHOOK_PR_COOLDOWN_MS
        );
      } catch {
        await releaseWebhookWindow(env.ERRORS_DB, digestKey, ownerId);
        return json({ error: "webhook_rate_limit_unavailable", event }, 503);
      }
      if (!acquiredRate) {
        await releaseWebhookWindow(env.ERRORS_DB, digestKey, ownerId);
        return new Response(JSON.stringify({ error: "rate_limited", event }), {
          status: 429,
          headers: {
            "content-type": "application/json; charset=utf-8",
            "cache-control": "no-store",
            "retry-after": String(Math.ceil(GITHUB_WEBHOOK_PR_COOLDOWN_MS / 1000))
          }
        });
      }
      try {
        const syncResult = await syncPullRequestsService(
          env,
          { repos: [fullName], prNumber: pr.number, adminOrigin: url.origin },
          nowMs
        );
        if (syncResult.errors.length > 0 || syncResult.syncedCount === 0) {
          await releaseWebhookWindow(env.ERRORS_DB, digestKey, ownerId);
          await releaseWebhookWindow(env.ERRORS_DB, rateKey, ownerId);
          return json({ error: "sync_failed", event, errors: syncResult.errors }, 502);
        }
      } catch (err) {
        await releaseWebhookWindow(env.ERRORS_DB, digestKey, ownerId);
        await releaseWebhookWindow(env.ERRORS_DB, rateKey, ownerId);
        return json(
          { error: "sync_failed", event, message: err instanceof Error ? err.message : String(err) },
          502
        );
      }
    }
  }
  return json({ ok: true, event });
};

// ── HTTP Router (`/api/prs*`) ────────────────────────────────────────────────

export const handleAdminPrsApi = async (
  request: Request,
  env: Env,
  url: URL,
  nowMs = Date.now()
): Promise<Response | undefined> => {
  if (url.pathname === "/webhooks/github") {
    return handleGitHubWebhook(request, env, url, nowMs);
  }
  if (!url.pathname.startsWith("/api/prs")) return undefined;

  const auth = await resolveAdminAuth(request, env, url, nowMs);
  if (!auth.ok) return json({ error: auth.reason }, auth.status);
  if (!checkAdminCsrf(request, url, auth.actor)) return json({ error: "csrf_failed" }, 403);
  if (!env.ERRORS_DB) return json({ error: "db_not_configured" }, 503);

  const sub = url.pathname.slice("/api/prs".length);

  // GET /api/prs
  if ((sub === "" || sub === "/") && request.method === "GET") {
    const data = await listPullRequestsService(env, {
      repo: url.searchParams.get("repo") ?? undefined,
      state: (url.searchParams.get("state") as "open" | "closed" | "merged" | "all") ?? "open",
      reviewFilter: (url.searchParams.get("reviewStatus") as "all" | "needs_review" | "reviewed" | "blocking") ?? "all",
      author: url.searchParams.get("author") ?? undefined,
      q: url.searchParams.get("q") ?? undefined,
      sort: (url.searchParams.get("sort") as "updated" | "created" | "score_asc") ?? "updated",
      limit: Number(url.searchParams.get("limit") ?? 50) || 50,
      offset: Number(url.searchParams.get("offset") ?? 0) || 0
    });
    return json(data);
  }

  // POST /api/prs/sync
  if (sub === "/sync" && request.method === "POST") {
    const body = (await request.json().catch(() => ({}))) as {
      readonly repos?: string[];
      readonly repo?: string;
      readonly state?: "open" | "closed" | "all";
      readonly prNumber?: number;
      readonly limitPerRepo?: number;
    };
    const repos = body.repos ?? (body.repo ? [body.repo] : undefined);
    const result = await syncPullRequestsService(
      env,
      {
        repos,
        state: body.state ?? "all",
        prNumber: typeof body.prNumber === "number" ? body.prNumber : undefined,
        limitPerRepo: typeof body.limitPerRepo === "number" ? body.limitPerRepo : 30,
        adminOrigin: url.origin
      },
      nowMs
    );
    return json(result);
  }

  // Match /api/prs/:owner/:repo/:number[/...]
  const parts = sub.split("/").filter(Boolean);
  if (parts.length < 3) return undefined;
  const owner = decodeURIComponent(parts[0]!);
  const repoName = decodeURIComponent(parts[1]!);
  const repo = canonicalRepoKey(`${owner}/${repoName}`);
  const prNumber = Number(parts[2]);
  if (!isValidRepoName(repo) || !Number.isInteger(prNumber) || prNumber <= 0) {
    return json({ error: "bad_request", message: "Invalid repository or PR number." }, 400);
  }

  // GET /api/prs/:owner/:repo/:number
  if (parts.length === 3 && request.method === "GET") {
    if (url.searchParams.get("onlyFiles") === "1") {
      const expectedHeadSha = url.searchParams.get("headSha")?.trim() || undefined;
      const expectedBaseSha = url.searchParams.get("baseSha")?.trim() || undefined;
      const filesRes = await getPullRequestFilesService(
        env,
        repo,
        prNumber,
        auth.actor.userId,
        nowMs,
        expectedHeadSha || expectedBaseSha ? { headSha: expectedHeadSha, baseSha: expectedBaseSha } : undefined
      );
      if (!filesRes.ok) {
        return json(
          { error: filesRes.status === 409 ? "revision_mismatch" : "files_fetch_failed", message: filesRes.error },
          filesRes.status
        );
      }
      return json({ files: filesRes.files, headSha: filesRes.headSha, baseSha: filesRes.baseSha });
    }
    const refresh = url.searchParams.get("refresh") === "1";
    const includeFiles = url.searchParams.get("files") !== "0";
    const detail = await getPullRequestDetailService(
      env,
      repo,
      prNumber,
      { includeFiles, refreshFromGitHub: refresh, userId: auth.actor.userId },
      nowMs
    );
    if (!detail) return json({ error: "not_found", message: `PR ${repo}#${prNumber} not found.` }, 404);
    return json(detail);
  }

  // POST /api/prs/:owner/:repo/:number/reviews
  if (parts.length === 4 && parts[3] === "reviews" && request.method === "POST") {
    const body = (await request.json().catch(() => ({}))) as {
      readonly mode?: ReviewDepth;
      readonly focus?: string;
      readonly model?: string;
      readonly reasoningEffort?: ReasoningEffort;
      readonly enableSpecialists?: boolean;
      readonly useBoatVm?: boolean;
      readonly boatMachine?: BoatMachineClass;
      readonly autoPostReviews?: boolean;
      readonly force?: boolean;
      readonly idempotencyKey?: string;
    };
    const started = await triggerPrReviewService(
      env,
      auth.actor,
      url.origin,
      { repo, prNumber, ...body },
      nowMs
    );
    if (!started.ok) {
      return json(
        { error: "trigger_failed", message: started.error, ...(started.reviewId ? { reviewId: started.reviewId } : {}) },
        started.status
      );
    }
    return json(
      { ok: true, review: started.review, ...(started.carried ? { carried: true } : {}) },
      started.carried ? 200 : 202
    );
  }

  // POST /api/prs/:owner/:repo/:number/reviews/carry-rebase
  if (parts.length === 5 && parts[3] === "reviews" && parts[4] === "carry-rebase" && request.method === "POST") {
    const body = (await request.json().catch(() => ({}))) as {
      readonly autoPostReviews?: boolean;
    };
    const carried = await tryCarryReviewAcrossRebaseService(
      env,
      auth.actor,
      url.origin,
      {
        repo,
        prNumber,
        ...(typeof body.autoPostReviews === "boolean" ? { autoPostReviews: body.autoPostReviews } : {})
      },
      nowMs
    );
    if (carried.carried) {
      return json({ ok: true, carried: true, review: carried.review });
    }
    if (carried.inProgress) {
      return json(
        {
          ok: true,
          carried: false,
          inProgress: true,
          reason: carried.reason,
          ...(carried.review ? { review: carried.review } : {})
        },
        202
      );
    }
    return json({ ok: true, carried: false, reason: carried.reason });
  }

  // GET /api/prs/:owner/:repo/:number/reviews/:reviewId
  if (parts.length === 5 && parts[3] === "reviews" && request.method === "GET") {
    const rev = await getPrReviewService(env, decodeURIComponent(parts[4]!), nowMs);
    if (!rev || rev.repo !== repo || rev.prNumber !== prNumber) {
      return json({ error: "not_found" }, 404);
    }
    return json({ review: rev });
  }

  // POST /api/prs/:owner/:repo/:number/reviews/:reviewId/cancel
  if (parts.length === 6 && parts[3] === "reviews" && parts[5] === "cancel" && request.method === "POST") {
    const reviewId = decodeURIComponent(parts[4]!);
    if (!env.PR_REVIEWERS) return json({ error: "unavailable" }, 503);
    const ownedReview = await env.ERRORS_DB.prepare(
      `SELECT id, repo, pr_number FROM admin_pr_reviews WHERE id = ?`
    )
      .bind(reviewId)
      .first<{ id: string; repo: string; pr_number: number }>();
    if (
      !ownedReview ||
      ownedReview.repo.toLowerCase() !== repo.toLowerCase() ||
      ownedReview.pr_number !== prNumber
    ) {
      return json({ error: "not_found" }, 404);
    }
    let canceledViaDo = false;
    let doPreStart = false;
    if (!reviewId.startsWith("rev_carry_")) {
      const stub = env.PR_REVIEWERS.get(env.PR_REVIEWERS.idFromName(`rev/${reviewId}`));
      const res = await stub.fetch("https://pr-reviewer.internal/cancel", { method: "POST" });
      if (res.ok) {
        canceledViaDo = true;
        const body = (await res.json().catch(() => null)) as { preStart?: boolean } | null;
        doPreStart = body?.preStart === true;
      }
    }
    if (!canceledViaDo || doPreStart) {
      let cancelRes: D1Result;
      try {
        cancelRes = await env.ERRORS_DB.prepare(
          `UPDATE admin_pr_reviews
           SET status = 'canceled',
               stage = CASE
                 WHEN stage LIKE 'carry_posting:%' OR stage = 'posting' OR stage = 'carry_posting_canceled'
                 THEN 'carry_posting_canceled'
                 ELSE 'canceled'
               END,
               completed_at = COALESCE(completed_at, ?)
           WHERE id = ? AND repo = ? AND pr_number = ? AND status IN ('queued', 'running')`
        )
          .bind(nowMs, reviewId, ownedReview.repo, ownedReview.pr_number)
          .run();
      } catch {
        return json({ error: "cancel_failed", message: "Could not persist review cancellation." }, 503);
      }
      if ((cancelRes.meta?.changes ?? 0) === 0) {
        const current = await env.ERRORS_DB.prepare(
          `SELECT status FROM admin_pr_reviews WHERE id = ? AND repo = ? AND pr_number = ?`
        )
          .bind(reviewId, ownedReview.repo, ownedReview.pr_number)
          .first<{ status: string }>()
          .catch(() => null);
        if (!current) {
          return json({ error: "not_found" }, 404);
        }
        if (current.status === "queued" || current.status === "running") {
          return json(
            { error: "cancel_failed", message: "Review is still active; please retry cancellation." },
            503
          );
        }
        return json({ ok: true, status: current.status });
      }
    }
    return json({ ok: true });
  }

  // POST /api/prs/:owner/:repo/:number/comments
  if (parts.length === 4 && parts[3] === "comments" && request.method === "POST") {
    const body = (await request.json().catch(() => null)) as {
      readonly body?: string;
      readonly path?: string;
      readonly line?: number;
      readonly side?: "LEFT" | "RIGHT";
      readonly headSha?: string;
      readonly baseSha?: string;
      readonly postAs?: "user" | "bot" | "auto";
      readonly githubLogin?: string;
    } | null;
    if (!body?.body) return json({ error: "bad_request", message: "body is required" }, 400);
    const posted = await postPrCommentService(
      env,
      auth.actor,
      {
        repo,
        prNumber,
        body: body.body,
        path: body.path,
        line: typeof body.line === "number" ? body.line : undefined,
        side: body.side,
        headSha: typeof body.headSha === "string" ? body.headSha : undefined,
        baseSha: typeof body.baseSha === "string" ? body.baseSha : undefined,
        postAs: body.postAs ?? "user",
        githubLogin: typeof body.githubLogin === "string" ? body.githubLogin : undefined
      },
      nowMs
    );
    if (!posted.ok) return json({ error: "comment_failed", message: posted.error }, posted.status);
    return json(posted, 201);
  }

  // POST /api/prs/:owner/:repo/:number/github-review
  if (parts.length === 4 && parts[3] === "github-review" && request.method === "POST") {
    const body = (await request.json().catch(() => null)) as {
      readonly event?: "APPROVE" | "REQUEST_CHANGES" | "COMMENT";
      readonly body?: string;
      readonly reviewId?: string;
      readonly includeFindingIds?: string[];
      readonly postAs?: "user" | "bot" | "auto";
      readonly githubLogin?: string;
    } | null;
    const event =
      body?.event === "APPROVE" || body?.event === "REQUEST_CHANGES" || body?.event === "COMMENT"
        ? body.event
        : "COMMENT";
    const submitted = await submitPrReviewService(
      env,
      auth.actor,
      url.origin,
      {
        repo,
        prNumber,
        event,
        body: body?.body,
        reviewId: body?.reviewId,
        includeFindingIds: body?.includeFindingIds,
        postAs: body?.postAs ?? "user",
        githubLogin: typeof body?.githubLogin === "string" ? body.githubLogin : undefined
      },
      nowMs
    );
    if (!submitted.ok) return json({ error: "review_submit_failed", message: submitted.error }, submitted.status);
    return json(submitted, 201);
  }

  return undefined;
};
