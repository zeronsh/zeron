/**
 * Contributor / Author Profiles & Review Quality Leaderboard API
 * (`/api/contributors`, `/api/contributors/:login`) backed by D1
 * `admin_pull_requests` and `admin_pr_reviews`.
 *
 * Modeled after Anara's Engineering People dashboard combined with Zeron's
 * deterministic PR review scores, grades, findings, and token/cost telemetry.
 */
import { checkAdminCsrf, resolveAdminAuth } from "./admin-auth";
import type { SyncedPullRequestView } from "./admin-prs";
import type { Env } from "./env";
import type { ReviewFinding } from "./pr-review-grade";

export type ContributorRange = "7d" | "30d" | "90d" | "all";
export type ContributorSort = "merged" | "total" | "score" | "reviewed" | "cost" | "recent";

export interface ContributorGradeCounts {
  readonly aPlus: number;
  readonly a: number;
  readonly b: number;
  readonly c: number;
  readonly d: number;
  readonly f: number;
}

export interface ContributorRepoBreakdown {
  readonly repo: string;
  readonly totalPrs: number;
  readonly mergedPrs: number;
  readonly openPrs: number;
  readonly reviewedPrs: number;
  readonly avgScore: number | null;
  readonly avgGrade: string | null;
}

export interface ContributorWeeklyBucket {
  readonly weekStart: number;
  readonly merged: number;
  readonly total: number;
}

export interface ContributorSummary {
  readonly login: string;
  readonly avatarUrl: string | null;
  readonly isBot: boolean;
  readonly totalPrs: number;
  readonly mergedPrs: number;
  readonly openPrs: number;
  readonly closedUnmergedPrs: number;
  readonly draftPrs: number;
  readonly mergeRate: number | null;
  readonly closedMergeRate: number | null;
  readonly reviewedPrs: number;
  readonly totalReviews: number;
  readonly avgScore: number | null;
  readonly avgGrade: string | null;
  readonly cleanPrs: number;
  readonly cleanRate: number | null;
  readonly gradeCounts: ContributorGradeCounts;
  readonly findings: {
    readonly p0: number;
    readonly p1: number;
    readonly p2: number;
    readonly total: number;
  };
  readonly totalAdditions: number;
  readonly totalDeletions: number;
  readonly avgPrSize: number;
  readonly totalTokens: number;
  readonly totalCostUsd: number;
  readonly costPerPr: number | null;
  readonly repos: readonly ContributorRepoBreakdown[];
  readonly weeklyTrend: readonly ContributorWeeklyBucket[];
  readonly activeDays: number;
  readonly streakDays: number;
  readonly bestStreakDays: number;
  readonly lastActiveAt: number;
}

export interface ContributorListResponse {
  readonly items: readonly ContributorSummary[];
  readonly summary: {
    readonly totalContributors: number;
    readonly totalPrs: number;
    readonly mergedPrs: number;
    readonly openPrs: number;
    readonly closedUnmergedPrs: number;
    readonly reviewedPrs: number;
    readonly mergeRate: number | null;
    readonly avgScore: number | null;
    readonly avgGrade: string | null;
    readonly cleanRate: number | null;
    readonly gradeCounts: ContributorGradeCounts;
    readonly findings: {
      readonly p0: number;
      readonly p1: number;
      readonly p2: number;
      readonly total: number;
    };
    readonly totalTokens: number;
    readonly totalCostUsd: number;
    readonly costPerPr: number | null;
  };
  readonly repos: readonly string[];
  readonly range: ContributorRange;
  readonly includeBots: boolean;
}

export interface ContributorScorePoint {
  readonly repo: string;
  readonly prNumber: number;
  readonly title: string;
  readonly score: number;
  readonly grade: string;
  readonly state: "open" | "closed" | "merged";
  readonly p0: number;
  readonly p1: number;
  readonly p2: number;
  readonly costUsd: number;
  readonly createdAt: number;
  readonly updatedAt: number;
}

export interface ContributorRecentFinding {
  readonly repo: string;
  readonly prNumber: number;
  readonly prTitle: string;
  readonly severity: string;
  readonly category: string;
  readonly title: string;
  readonly path: string;
  readonly line: number;
  readonly createdAt: number;
}

export interface ContributorProfileResponse {
  readonly profile: ContributorSummary;
  readonly prs: readonly SyncedPullRequestView[];
  readonly scoreHistory: readonly ContributorScorePoint[];
  readonly recentFindings: readonly ContributorRecentFinding[];
  readonly repos: readonly string[];
  readonly range: ContributorRange;
}

const DAY_MS = 24 * 60 * 60 * 1000;
const WEEK_MS = 7 * DAY_MS;

const KNOWN_BOT_LOGINS = new Set([
  "dependabot",
  "renovate",
  "github-actions",
  "zeronsh",
  "vercel",
  "coderabbitai",
  "copilot",
  "snyk-bot",
  "codecov"
]);

export const isBotLogin = (login: string): boolean => {
  const lower = login.trim().toLowerCase();
  if (!lower) return false;
  if (lower.endsWith("[bot]") || lower.endsWith("-bot")) return true;
  return KNOWN_BOT_LOGINS.has(lower);
};

export const normalizeContributorRange = (raw: string | null | undefined): ContributorRange => {
  if (raw === "7d" || raw === "30d" || raw === "90d" || raw === "all") return raw;
  return "all";
};

export const rangeCutoffMs = (range: ContributorRange, nowMs: number): number | null => {
  if (range === "7d") return nowMs - 7 * DAY_MS;
  if (range === "30d") return nowMs - 30 * DAY_MS;
  if (range === "90d") return nowMs - 90 * DAY_MS;
  return null;
};

export const scoreToAverageGrade = (avgScore: number | null): string | null => {
  if (avgScore === null || !Number.isFinite(avgScore)) return null;
  if (avgScore >= 4.85) return "A+";
  if (avgScore >= 4.5) return "A";
  if (avgScore >= 4.15) return "A-";
  if (avgScore >= 3.8) return "B+";
  if (avgScore >= 3.4) return "B";
  if (avgScore >= 3.0) return "B-";
  if (avgScore >= 2.6) return "C+";
  if (avgScore >= 2.2) return "C";
  if (avgScore >= 1.8) return "C-";
  if (avgScore >= 1.2) return "D+";
  if (avgScore >= 0.7) return "D";
  return "F";
};

const emptyGradeCounts = (): { aPlus: number; a: number; b: number; c: number; d: number; f: number } => ({
  aPlus: 0,
  a: 0,
  b: 0,
  c: 0,
  d: 0,
  f: 0
});

const bumpGradeBucket = (
  counts: { aPlus: number; a: number; b: number; c: number; d: number; f: number },
  grade: string | null,
  score: number | null
): void => {
  const g = (grade ?? "").trim().toUpperCase();
  if (g === "A+") {
    counts.aPlus++;
    return;
  }
  if (g === "A" || g === "A-") {
    counts.a++;
    return;
  }
  if (g.startsWith("B")) {
    counts.b++;
    return;
  }
  if (g.startsWith("C")) {
    counts.c++;
    return;
  }
  if (g.startsWith("D")) {
    counts.d++;
    return;
  }
  if (g === "F") {
    counts.f++;
    return;
  }
  if (score !== null && Number.isFinite(score)) {
    const inferred = scoreToAverageGrade(score);
    if (inferred) bumpGradeBucket(counts, inferred, null);
  }
};

const isCleanGrade = (grade: string | null, score: number | null): boolean => {
  const g = (grade ?? "").trim().toUpperCase();
  if (g === "A+" || g === "A" || g === "A-") return true;
  if (!g && score !== null && score >= 4.5) return true;
  return false;
};

const round1 = (n: number): number => Math.round(n * 10) / 10;
const round2 = (n: number): number => Math.round(n * 100) / 100;
const round6 = (n: number): number => Math.round(n * 1_000_000) / 1_000_000;

const utcDayIndex = (ms: number): number => Math.floor(ms / DAY_MS);

const computeDayStreaks = (daySet: ReadonlySet<number>, nowMs: number): { current: number; best: number } => {
  if (daySet.size === 0) return { current: 0, best: 0 };
  const sorted = [...daySet].sort((a, b) => a - b);
  let best = 1;
  let run = 1;
  for (let i = 1; i < sorted.length; i++) {
    if (sorted[i]! === sorted[i - 1]! + 1) {
      run++;
      if (run > best) best = run;
    } else {
      run = 1;
    }
  }
  const today = utcDayIndex(nowMs);
  let current = 0;
  let cursor = daySet.has(today) ? today : daySet.has(today - 1) ? today - 1 : -1;
  while (cursor >= 0 && daySet.has(cursor)) {
    current++;
    cursor--;
  }
  return { current, best };
};

interface PrAggRow {
  repo: string;
  pr_number: number;
  github_id: number | null;
  title: string;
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
  total_review_tokens: number | null;
  total_review_cost_usd: number | null;
  review_count: number | null;
  created_at: number;
  updated_at: number;
  synced_at: number;
}

const safeJson = <T>(raw: string | null | undefined, fallback: T): T => {
  if (!raw) return fallback;
  try {
    return JSON.parse(raw) as T;
  } catch {
    return fallback;
  }
};

const rowToPrView = (row: PrAggRow): SyncedPullRequestView => ({
  repo: row.repo,
  prNumber: row.pr_number,
  githubId: row.github_id,
  title: row.title,
  body: "",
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

const buildContributorSummary = (rows: readonly PrAggRow[], nowMs: number): ContributorSummary => {
  const sortedByUpdated = [...rows].sort((a, b) => b.updated_at - a.updated_at);
  const newest = sortedByUpdated[0]!;
  const login = newest.author_login;
  const avatarUrl = sortedByUpdated.find((r) => Boolean(r.author_avatar))?.author_avatar ?? null;
  const isBot = isBotLogin(login);

  let mergedPrs = 0;
  let openPrs = 0;
  let closedUnmergedPrs = 0;
  let draftPrs = 0;
  let reviewedPrs = 0;
  let totalReviews = 0;
  let scoreSum = 0;
  let cleanPrs = 0;
  let p0 = 0;
  let p1 = 0;
  let p2 = 0;
  let totalAdditions = 0;
  let totalDeletions = 0;
  let sizedPrCount = 0;
  let totalTokens = 0;
  let totalCostUsd = 0;
  let lastActiveAt = 0;

  const gradeCounts = emptyGradeCounts();
  const activeDaySet = new Set<number>();

  // 8 weekly buckets ending at current week
  const weekCount = 8;
  const currentWeekStart = Math.floor(nowMs / WEEK_MS) * WEEK_MS;
  const firstWeekStart = currentWeekStart - (weekCount - 1) * WEEK_MS;
  const weeklyBuckets: { weekStart: number; merged: number; total: number }[] = [];
  for (let i = 0; i < weekCount; i++) {
    weeklyBuckets.push({ weekStart: firstWeekStart + i * WEEK_MS, merged: 0, total: 0 });
  }

  const repoMap = new Map<
    string,
    { totalPrs: number; mergedPrs: number; openPrs: number; reviewedPrs: number; scoreSum: number }
  >();

  for (const r of rows) {
    const state = r.state === "merged" ? "merged" : r.state === "closed" ? "closed" : "open";
    if (state === "merged") mergedPrs++;
    else if (state === "closed") closedUnmergedPrs++;
    else openPrs++;

    if (r.draft !== 0) draftPrs++;

    const activityTs = Math.max(r.updated_at || 0, r.created_at || 0);
    if (activityTs > lastActiveAt) lastActiveAt = activityTs;
    if (r.created_at > 0) activeDaySet.add(utcDayIndex(r.created_at));
    if (state === "merged" && r.updated_at > 0) activeDaySet.add(utcDayIndex(r.updated_at));

    const bucketRefTs = state === "merged" ? r.updated_at || r.created_at : r.created_at || r.updated_at;
    if (bucketRefTs >= firstWeekStart) {
      const idx = Math.min(weekCount - 1, Math.max(0, Math.floor((bucketRefTs - firstWeekStart) / WEEK_MS)));
      const bucket = weeklyBuckets[idx]!;
      bucket.total++;
      if (state === "merged") bucket.merged++;
    }

    const revCount = Number(r.review_count ?? 0) || (r.latest_review_id ? 1 : 0);
    totalReviews += revCount;
    totalTokens += Number(r.total_review_tokens ?? 0) || 0;
    totalCostUsd += Number(r.total_review_cost_usd ?? 0) || 0;

    if (r.additions > 0 || r.deletions > 0 || r.changed_files > 0) {
      totalAdditions += r.additions;
      totalDeletions += r.deletions;
      sizedPrCount++;
    }

    let repoEntry = repoMap.get(r.repo);
    if (!repoEntry) {
      repoEntry = { totalPrs: 0, mergedPrs: 0, openPrs: 0, reviewedPrs: 0, scoreSum: 0 };
      repoMap.set(r.repo, repoEntry);
    }
    repoEntry.totalPrs++;
    if (state === "merged") repoEntry.mergedPrs++;
    if (state === "open") repoEntry.openPrs++;

    if (r.latest_score !== null && Number.isFinite(r.latest_score)) {
      reviewedPrs++;
      scoreSum += r.latest_score;
      bumpGradeBucket(gradeCounts, r.latest_grade, r.latest_score);
      if (isCleanGrade(r.latest_grade, r.latest_score)) cleanPrs++;
      p0 += r.open_p0_count || 0;
      p1 += r.open_p1_count || 0;
      p2 += r.open_p2_count || 0;
      repoEntry.reviewedPrs++;
      repoEntry.scoreSum += r.latest_score;
    }
  }

  const totalPrs = rows.length;
  const closedTotal = mergedPrs + closedUnmergedPrs;
  const avgScore = reviewedPrs > 0 ? round2(scoreSum / reviewedPrs) : null;
  const avgGrade = scoreToAverageGrade(avgScore);
  const roundedCost = round6(totalCostUsd);
  const costPerPr = reviewedPrs > 0 ? round6(roundedCost / reviewedPrs) : null;
  const streaks = computeDayStreaks(activeDaySet, nowMs);

  const repos: ContributorRepoBreakdown[] = [...repoMap.entries()]
    .map(([repo, stats]) => {
      const repoAvg = stats.reviewedPrs > 0 ? round2(stats.scoreSum / stats.reviewedPrs) : null;
      return {
        repo,
        totalPrs: stats.totalPrs,
        mergedPrs: stats.mergedPrs,
        openPrs: stats.openPrs,
        reviewedPrs: stats.reviewedPrs,
        avgScore: repoAvg,
        avgGrade: scoreToAverageGrade(repoAvg)
      };
    })
    .sort((a, b) => b.mergedPrs - a.mergedPrs || b.totalPrs - a.totalPrs || a.repo.localeCompare(b.repo));

  return {
    login,
    avatarUrl,
    isBot,
    totalPrs,
    mergedPrs,
    openPrs,
    closedUnmergedPrs,
    draftPrs,
    mergeRate: totalPrs > 0 ? round1((mergedPrs / totalPrs) * 100) : null,
    closedMergeRate: closedTotal > 0 ? round1((mergedPrs / closedTotal) * 100) : null,
    reviewedPrs,
    totalReviews,
    avgScore,
    avgGrade,
    cleanPrs,
    cleanRate: reviewedPrs > 0 ? round1((cleanPrs / reviewedPrs) * 100) : null,
    gradeCounts,
    findings: { p0, p1, p2, total: p0 + p1 + p2 },
    totalAdditions,
    totalDeletions,
    avgPrSize: sizedPrCount > 0 ? Math.round((totalAdditions + totalDeletions) / sizedPrCount) : 0,
    totalTokens,
    totalCostUsd: roundedCost,
    costPerPr,
    repos,
    weeklyTrend: weeklyBuckets,
    activeDays: activeDaySet.size,
    streakDays: streaks.current,
    bestStreakDays: streaks.best,
    lastActiveAt
  };
};

const json = (body: unknown, status = 200): Response =>
  new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json; charset=utf-8", "cache-control": "no-store" }
  });

export const listContributorsService = async (
  env: Env,
  params: {
    readonly range?: string;
    readonly repo?: string;
    readonly q?: string;
    readonly sort?: string;
    readonly includeBots?: boolean;
  } = {},
  nowMs = Date.now()
): Promise<ContributorListResponse> => {
  const range = normalizeContributorRange(params.range);
  const includeBots = Boolean(params.includeBots);
  const emptySummary: ContributorListResponse["summary"] = {
    totalContributors: 0,
    totalPrs: 0,
    mergedPrs: 0,
    openPrs: 0,
    closedUnmergedPrs: 0,
    reviewedPrs: 0,
    mergeRate: null,
    avgScore: null,
    avgGrade: null,
    cleanRate: null,
    gradeCounts: emptyGradeCounts(),
    findings: { p0: 0, p1: 0, p2: 0, total: 0 },
    totalTokens: 0,
    totalCostUsd: 0,
    costPerPr: null
  };

  if (!env.ERRORS_DB) {
    return { items: [], summary: emptySummary, repos: [], range, includeBots };
  }

  const cutoff = rangeCutoffMs(range, nowMs);
  const where: string[] = [];
  const binds: unknown[] = [];

  if (params.repo && params.repo !== "all") {
    where.push("p.repo = ?");
    binds.push(params.repo);
  }
  if (cutoff !== null) {
    where.push("(p.updated_at >= ? OR p.created_at >= ?)");
    binds.push(cutoff, cutoff);
  }

  const whereSql = where.length > 0 ? `WHERE ${where.join(" AND ")}` : "";
  const [prRowsRes, repoRowsRes] = await Promise.all([
    env.ERRORS_DB.prepare(
      `SELECT p.repo, p.pr_number, p.github_id, p.title, p.state, p.draft, p.author_login, p.author_avatar,
              p.head_ref, p.head_sha, p.base_ref, p.base_sha, p.additions, p.deletions, p.changed_files,
              p.labels_json, p.review_decision, p.html_url, p.latest_review_id, p.latest_score, p.latest_grade,
              p.open_p0_count, p.open_p1_count, p.open_p2_count,
              MAX(COALESCE(p.total_review_tokens, 0), COALESCE(r.sum_tokens, 0)) AS total_review_tokens,
              MAX(COALESCE(p.total_review_cost_usd, 0), COALESCE(r.sum_cost, 0)) AS total_review_cost_usd,
              MAX(COALESCE(p.review_count, 0), COALESCE(r.rev_count, 0)) AS review_count,
              p.created_at, p.updated_at, p.synced_at
       FROM admin_pull_requests p
       LEFT JOIN (
         SELECT repo, pr_number,
                SUM(COALESCE(total_tokens, 0)) AS sum_tokens,
                SUM(COALESCE(estimated_cost_usd, 0)) AS sum_cost,
                COUNT(*) AS rev_count
         FROM admin_pr_reviews
         GROUP BY repo, pr_number
       ) r ON r.repo = p.repo AND r.pr_number = p.pr_number
       ${whereSql}
       ORDER BY p.updated_at DESC
       LIMIT 2000`
    )
      .bind(...binds)
      .all<PrAggRow>(),
    env.ERRORS_DB.prepare(`SELECT DISTINCT repo FROM admin_pull_requests ORDER BY repo ASC`).all<{ repo: string }>()
  ]);

  const byAuthor = new Map<string, PrAggRow[]>();
  for (const row of prRowsRes.results ?? []) {
    const login = (row.author_login ?? "").trim();
    if (!login) continue;
    const key = login.toLowerCase();
    let arr = byAuthor.get(key);
    if (!arr) {
      arr = [];
      byAuthor.set(key, arr);
    }
    arr.push(row);
  }

  const qLower = (params.q ?? "").trim().toLowerCase();
  const items: ContributorSummary[] = [];
  for (const rows of byAuthor.values()) {
    const summary = buildContributorSummary(rows, nowMs);
    if (!includeBots && summary.isBot) continue;
    if (qLower) {
      const matchesLogin = summary.login.toLowerCase().includes(qLower);
      const matchesRepo = summary.repos.some((r) => r.repo.toLowerCase().includes(qLower));
      if (!matchesLogin && !matchesRepo) continue;
    }
    items.push(summary);
  }

  const sort = (params.sort ?? "merged") as ContributorSort;
  items.sort((a, b) => {
    if (sort === "total") {
      return b.totalPrs - a.totalPrs || b.mergedPrs - a.mergedPrs || a.login.localeCompare(b.login);
    }
    if (sort === "score") {
      const aScore = a.avgScore ?? -1;
      const bScore = b.avgScore ?? -1;
      return bScore - aScore || b.reviewedPrs - a.reviewedPrs || b.mergedPrs - a.mergedPrs;
    }
    if (sort === "reviewed") {
      return b.reviewedPrs - a.reviewedPrs || b.totalReviews - a.totalReviews || b.mergedPrs - a.mergedPrs;
    }
    if (sort === "cost") {
      return b.totalCostUsd - a.totalCostUsd || b.totalTokens - a.totalTokens;
    }
    if (sort === "recent") {
      return b.lastActiveAt - a.lastActiveAt || b.mergedPrs - a.mergedPrs;
    }
    // default: merged
    return b.mergedPrs - a.mergedPrs || b.totalPrs - a.totalPrs || (b.avgScore ?? -1) - (a.avgScore ?? -1);
  });

  // Aggregate top-level summary across matched contributors
  let totalPrs = 0;
  let mergedPrs = 0;
  let openPrs = 0;
  let closedUnmergedPrs = 0;
  let reviewedPrs = 0;
  let weightedScoreSum = 0;
  let cleanPrs = 0;
  let p0 = 0;
  let p1 = 0;
  let p2 = 0;
  let totalTokens = 0;
  let totalCostUsd = 0;
  const gradeCounts = emptyGradeCounts();

  for (const c of items) {
    totalPrs += c.totalPrs;
    mergedPrs += c.mergedPrs;
    openPrs += c.openPrs;
    closedUnmergedPrs += c.closedUnmergedPrs;
    reviewedPrs += c.reviewedPrs;
    if (c.avgScore !== null && c.reviewedPrs > 0) {
      weightedScoreSum += c.avgScore * c.reviewedPrs;
    }
    cleanPrs += c.cleanPrs;
    gradeCounts.aPlus += c.gradeCounts.aPlus;
    gradeCounts.a += c.gradeCounts.a;
    gradeCounts.b += c.gradeCounts.b;
    gradeCounts.c += c.gradeCounts.c;
    gradeCounts.d += c.gradeCounts.d;
    gradeCounts.f += c.gradeCounts.f;
    p0 += c.findings.p0;
    p1 += c.findings.p1;
    p2 += c.findings.p2;
    totalTokens += c.totalTokens;
    totalCostUsd += c.totalCostUsd;
  }

  const avgScore = reviewedPrs > 0 ? round2(weightedScoreSum / reviewedPrs) : null;
  const roundedCost = round6(totalCostUsd);

  return {
    items,
    summary: {
      totalContributors: items.length,
      totalPrs,
      mergedPrs,
      openPrs,
      closedUnmergedPrs,
      reviewedPrs,
      mergeRate: totalPrs > 0 ? round1((mergedPrs / totalPrs) * 100) : null,
      avgScore,
      avgGrade: scoreToAverageGrade(avgScore),
      cleanRate: reviewedPrs > 0 ? round1((cleanPrs / reviewedPrs) * 100) : null,
      gradeCounts,
      findings: { p0, p1, p2, total: p0 + p1 + p2 },
      totalTokens,
      totalCostUsd: roundedCost,
      costPerPr: reviewedPrs > 0 ? round6(roundedCost / reviewedPrs) : null
    },
    repos: (repoRowsRes.results ?? []).map((r) => r.repo),
    range,
    includeBots
  };
};

export const getContributorProfileService = async (
  env: Env,
  login: string,
  params: { readonly range?: string; readonly repo?: string } = {},
  nowMs = Date.now()
): Promise<ContributorProfileResponse | null> => {
  if (!env.ERRORS_DB) return null;
  const target = login.trim();
  if (!target) return null;

  const range = normalizeContributorRange(params.range);
  const cutoff = rangeCutoffMs(range, nowMs);

  const where: string[] = ["LOWER(p.author_login) = LOWER(?)"];
  const binds: unknown[] = [target];
  if (params.repo && params.repo !== "all") {
    where.push("p.repo = ?");
    binds.push(params.repo);
  }
  if (cutoff !== null) {
    where.push("(p.updated_at >= ? OR p.created_at >= ?)");
    binds.push(cutoff, cutoff);
  }

  const [prRowsRes, allReposRes] = await Promise.all([
    env.ERRORS_DB.prepare(
      `SELECT p.repo, p.pr_number, p.github_id, p.title, p.state, p.draft, p.author_login, p.author_avatar,
              p.head_ref, p.head_sha, p.base_ref, p.base_sha, p.additions, p.deletions, p.changed_files,
              p.labels_json, p.review_decision, p.html_url, p.latest_review_id, p.latest_score, p.latest_grade,
              p.open_p0_count, p.open_p1_count, p.open_p2_count,
              MAX(COALESCE(p.total_review_tokens, 0), COALESCE(r.sum_tokens, 0)) AS total_review_tokens,
              MAX(COALESCE(p.total_review_cost_usd, 0), COALESCE(r.sum_cost, 0)) AS total_review_cost_usd,
              MAX(COALESCE(p.review_count, 0), COALESCE(r.rev_count, 0)) AS review_count,
              p.created_at, p.updated_at, p.synced_at
       FROM admin_pull_requests p
       LEFT JOIN (
         SELECT repo, pr_number,
                SUM(COALESCE(total_tokens, 0)) AS sum_tokens,
                SUM(COALESCE(estimated_cost_usd, 0)) AS sum_cost,
                COUNT(*) AS rev_count
         FROM admin_pr_reviews
         GROUP BY repo, pr_number
       ) r ON r.repo = p.repo AND r.pr_number = p.pr_number
       WHERE ${where.join(" AND ")}
       ORDER BY p.updated_at DESC
       LIMIT 500`
    )
      .bind(...binds)
      .all<PrAggRow>(),
    env.ERRORS_DB.prepare(
      `SELECT DISTINCT repo FROM admin_pull_requests WHERE LOWER(author_login) = LOWER(?) ORDER BY repo ASC`
    )
      .bind(target)
      .all<{ repo: string }>()
  ]);

  const rows = prRowsRes.results ?? [];
  if (rows.length === 0) {
    // Check if the contributor exists at all outside the selected range/repo
    const anyRepoCount = allReposRes.results?.length ?? 0;
    if (anyRepoCount === 0) return null;
    const stubProfile: ContributorSummary = {
      login: target,
      avatarUrl: null,
      isBot: isBotLogin(target),
      totalPrs: 0,
      mergedPrs: 0,
      openPrs: 0,
      closedUnmergedPrs: 0,
      draftPrs: 0,
      mergeRate: null,
      closedMergeRate: null,
      reviewedPrs: 0,
      totalReviews: 0,
      avgScore: null,
      avgGrade: null,
      cleanPrs: 0,
      cleanRate: null,
      gradeCounts: emptyGradeCounts(),
      findings: { p0: 0, p1: 0, p2: 0, total: 0 },
      totalAdditions: 0,
      totalDeletions: 0,
      avgPrSize: 0,
      totalTokens: 0,
      totalCostUsd: 0,
      costPerPr: null,
      repos: [],
      weeklyTrend: [],
      activeDays: 0,
      streakDays: 0,
      bestStreakDays: 0,
      lastActiveAt: 0
    };
    return {
      profile: stubProfile,
      prs: [],
      scoreHistory: [],
      recentFindings: [],
      repos: (allReposRes.results ?? []).map((r) => r.repo),
      range
    };
  }

  const profile = buildContributorSummary(rows, nowMs);
  const prs = rows.map(rowToPrView);

  const scoreHistory: ContributorScorePoint[] = rows
    .filter((r) => r.latest_score !== null && Number.isFinite(r.latest_score))
    .map((r) => ({
      repo: r.repo,
      prNumber: r.pr_number,
      title: r.title,
      score: r.latest_score!,
      grade: r.latest_grade ?? scoreToAverageGrade(r.latest_score!) ?? "—",
      state: (r.state === "merged" ? "merged" : r.state === "closed" ? "closed" : "open") as
        | "open"
        | "closed"
        | "merged",
      p0: r.open_p0_count || 0,
      p1: r.open_p1_count || 0,
      p2: r.open_p2_count || 0,
      costUsd: Number(r.total_review_cost_usd ?? 0) || 0,
      createdAt: r.created_at,
      updatedAt: r.updated_at
    }))
    .sort((a, b) => a.createdAt - b.createdAt);

  // Pull recent findings from latest completed reviews for this author's PRs
  const latestReviewIds = rows
    .map((r) => r.latest_review_id)
    .filter((id): id is string => typeof id === "string" && id.length > 0)
    .slice(0, 25);

  const recentFindings: ContributorRecentFinding[] = [];
  if (latestReviewIds.length > 0) {
    const titleByPr = new Map<string, string>();
    for (const r of rows) {
      titleByPr.set(`${r.repo}#${r.pr_number}`, r.title);
    }
    const placeholders = latestReviewIds.map(() => "?").join(", ");
    const revRows = await env.ERRORS_DB.prepare(
      `SELECT repo, pr_number, findings_json, created_at
       FROM admin_pr_reviews
       WHERE id IN (${placeholders}) AND status = 'completed'
       ORDER BY created_at DESC`
    )
      .bind(...latestReviewIds)
      .all<{ repo: string; pr_number: number; findings_json: string; created_at: number }>()
      .catch(() => ({ results: [] }));

    for (const rev of revRows.results ?? []) {
      const findings = safeJson<ReviewFinding[]>(rev.findings_json, []);
      for (const f of findings) {
        if (f.severity === "style") continue;
        recentFindings.push({
          repo: rev.repo,
          prNumber: rev.pr_number,
          prTitle: titleByPr.get(`${rev.repo}#${rev.pr_number}`) ?? `#${rev.pr_number}`,
          severity: f.severity,
          category: f.category,
          title: f.title,
          path: f.path,
          line: f.line,
          createdAt: rev.created_at
        });
        if (recentFindings.length >= 20) break;
      }
      if (recentFindings.length >= 20) break;
    }
  }

  return {
    profile,
    prs,
    scoreHistory,
    recentFindings,
    repos: (allReposRes.results ?? []).map((r) => r.repo),
    range
  };
};

export const handleAdminContributorsApi = async (
  request: Request,
  env: Env,
  url: URL,
  nowMs = Date.now()
): Promise<Response | undefined> => {
  if (url.pathname !== "/api/contributors" && !url.pathname.startsWith("/api/contributors/")) {
    return undefined;
  }

  const auth = await resolveAdminAuth(request, env, url, nowMs);
  if (!auth.ok) return json({ error: auth.reason }, auth.status);
  if (!checkAdminCsrf(request, url, auth.actor)) return json({ error: "csrf_failed" }, 403);
  if (!env.ERRORS_DB) return json({ error: "db_not_configured" }, 503);

  if (url.pathname === "/api/contributors" && request.method === "GET") {
    const data = await listContributorsService(
      env,
      {
        range: url.searchParams.get("range") ?? "all",
        repo: url.searchParams.get("repo") ?? undefined,
        q: url.searchParams.get("q") ?? undefined,
        sort: url.searchParams.get("sort") ?? "merged",
        includeBots: url.searchParams.get("includeBots") === "1" || url.searchParams.get("includeBots") === "true"
      },
      nowMs
    );
    return json(data);
  }

  if (url.pathname.startsWith("/api/contributors/") && request.method === "GET") {
    const rawLogin = url.pathname.slice("/api/contributors/".length).replace(/\/+$/, "");
    if (!rawLogin || rawLogin.includes("/")) return undefined;
    const login = decodeURIComponent(rawLogin);
    const detail = await getContributorProfileService(
      env,
      login,
      {
        range: url.searchParams.get("range") ?? "all",
        repo: url.searchParams.get("repo") ?? undefined
      },
      nowMs
    );
    if (!detail) return json({ error: "not_found", message: `Contributor @${login} not found.` }, 404);
    return json(detail);
  }

  return undefined;
};
