/**
 * PR review harness scoring, risk routing, specialist planning, diff trimming,
 * and prompt construction — modeled directly after Anara's `forge-reviewer`
 * (`grade.ts`, `passes.ts`, `prompt.ts`, `repro.ts`).
 */

export type FindingSeverity = "P0" | "P1" | "P2" | "style";

export type FindingCategory =
  | "correctness"
  | "security"
  | "data-loss"
  | "concurrency"
  | "cross-package"
  | "performance"
  | "cost"
  | "migration"
  | "a11y"
  | "repo-rule"
  | "tests"
  | "style";

export type PrImpact = "low" | "medium" | "high" | "critical";
export type RiskTier = "low" | "normal" | "high";
export type SpecialistKind = "security" | "infra" | "cross-app" | "concurrency";
export type ReviewDepth = "quick" | "full" | "deep";

export interface ReviewFinding {
  readonly id: string;
  readonly path: string;
  readonly line: number;
  readonly severity: FindingSeverity;
  readonly category: FindingCategory;
  readonly title: string;
  readonly impact: string;
  readonly scenario: string;
  readonly fix: string;
  readonly suggestion?: string;
  readonly evidence: string;
  readonly verified: boolean;
  readonly specialist?: SpecialistKind;
  readonly reproStatus?: "reproduced" | "passed" | "errored";
  readonly reproOutput?: string;
  readonly alsoAt?: readonly { readonly path: string; readonly line: number }[];
}

export interface DroppedFinding {
  readonly id: string;
  readonly path: string;
  readonly line: number;
  readonly severity: FindingSeverity;
  readonly category: FindingCategory;
  readonly title: string;
  readonly disproofBasis: string;
  readonly reason: string;
}

export interface ResolvedFinding {
  readonly priorId: string;
  readonly title: string;
  readonly status: "fixed" | "still_open" | "withdrawn";
  readonly note: string;
}

export interface ReviewGrade {
  readonly score: number;
  readonly grade: "A+" | "A" | "A-" | "B+" | "B" | "B-" | "C+" | "C" | "C-" | "D+" | "D" | "F";
  readonly penalty: number;
  readonly counts: {
    readonly p0: number;
    readonly p1: number;
    readonly p2: number;
    readonly style: number;
    readonly verified: number;
    readonly unverified: number;
  };
}

export interface PrFileSummary {
  readonly filename: string;
  readonly status: string;
  readonly additions: number;
  readonly deletions: number;
  readonly patch?: string;
}

export interface RiskClassification {
  readonly tier: RiskTier;
  readonly reasons: readonly string[];
  readonly specialists: readonly SpecialistKind[];
  readonly hasRuntimeChanges: boolean;
}

export interface IntentManifest {
  readonly raw: string;
  readonly claims: readonly string[];
}

export const SEVERITY_PENALTY: Record<FindingSeverity, number> = {
  P0: 5.0,
  P1: 2.0,
  P2: 0.6,
  style: 0
};

export const DOMAIN_MULTIPLIER: Record<FindingCategory, number> = {
  security: 1.25,
  "data-loss": 1.25,
  migration: 1.25,
  concurrency: 1.15,
  "cross-package": 1.15,
  performance: 1.05,
  cost: 1.05,
  correctness: 1.0,
  a11y: 1.0,
  tests: 0.75,
  "repo-rule": 0.75,
  style: 0
};

export const CONFIDENCE_FACTOR = {
  verified: 1.0,
  unverified: 0.6
} as const;

export const normalizeSeverity = (value: unknown): FindingSeverity => {
  if (value === "P0" || value === "P1" || value === "P2" || value === "style") return value;
  const s = String(value ?? "").toUpperCase();
  if (s === "CRITICAL" || s === "BLOCKER") return "P0";
  if (s === "HIGH" || s === "MAJOR") return "P1";
  if (s === "MEDIUM" || s === "LOW" || s === "MINOR") return "P2";
  return "style";
};

export const normalizeCategory = (value: unknown): FindingCategory => {
  const valid: readonly FindingCategory[] = [
    "correctness",
    "security",
    "data-loss",
    "concurrency",
    "cross-package",
    "performance",
    "cost",
    "migration",
    "a11y",
    "repo-rule",
    "tests",
    "style"
  ];
  const s = String(value ?? "").toLowerCase() as FindingCategory;
  return valid.includes(s) ? s : "correctness";
};

/**
 * Deterministic grading modeled after Anara Reviewer (`forge-reviewer/src/grade.ts`).
 * - Confirmed P0 caps score at 0/5 (`F`)
 * - Verified P1 caps score at 3/5 (`C` ceiling)
 * - Unverified findings are weighted at 0.6x and capped at P2 by the verifier
 */
export const gradeFindings = (findings: readonly ReviewFinding[]): ReviewGrade => {
  let penalty = 0;
  let p0 = 0;
  let p1 = 0;
  let p2 = 0;
  let style = 0;
  let verified = 0;
  let unverified = 0;
  let hasVerifiedP0 = false;
  let hasVerifiedP1 = false;

  for (const f of findings) {
    if (f.severity === "P0") p0++;
    else if (f.severity === "P1") p1++;
    else if (f.severity === "P2") p2++;
    else style++;

    if (f.verified) {
      verified++;
      if (f.severity === "P0") hasVerifiedP0 = true;
      if (f.severity === "P1") hasVerifiedP1 = true;
    } else {
      unverified++;
    }

    const base = SEVERITY_PENALTY[f.severity] ?? 0;
    const mult = DOMAIN_MULTIPLIER[f.category] ?? 1.0;
    const conf = f.verified ? CONFIDENCE_FACTOR.verified : CONFIDENCE_FACTOR.unverified;
    penalty += base * mult * conf;
  }

  const roundedPenalty = Math.round(penalty * 100) / 100;

  let score: number;
  let grade: ReviewGrade["grade"];

  if (hasVerifiedP0) {
    score = 0;
    grade = "F";
  } else if (roundedPenalty === 0) {
    score = 5;
    grade = style === 0 ? "A+" : "A";
  } else if (roundedPenalty < 2.0) {
    score = 4;
    grade = roundedPenalty < 0.7 ? "A-" : roundedPenalty < 1.3 ? "B+" : "B";
  } else if (roundedPenalty < 3.5) {
    score = 3;
    grade = roundedPenalty < 2.4 ? "B-" : roundedPenalty < 2.9 ? "C+" : "C";
  } else if (roundedPenalty < 5.5) {
    score = 2;
    grade = roundedPenalty < 4.5 ? "D+" : "D";
  } else {
    score = 1;
    grade = "F";
  }

  if (hasVerifiedP1 && score > 3) {
    score = 3;
    grade = "C";
  }

  return {
    score,
    grade,
    penalty: roundedPenalty,
    counts: { p0, p1, p2, style, verified, unverified }
  };
};

const GENERATED_PATTERNS = [
  /(^|\/)(package-lock\.json|pnpm-lock\.yaml|yarn\.lock|Cargo\.lock|bun\.lockb?)$/i,
  /(^|\/)(dist|build|out|\.next|\.wrangler)\//i,
  /\.min\.(js|css)$/i,
  /\.snap$/i,
  /\/generated\//i
];

export const isGeneratedFile = (path: string): boolean => GENERATED_PATTERNS.some((re) => re.test(path));

const DOC_OR_TEST_ONLY = /\.(md|mdx|txt|rst|png|jpg|jpeg|gif|svg|webp)$/i;
const TEST_PATH = /(^|\/)(test|tests|__tests__|spec|specs)\/|\.(test|spec)\.[a-z]+$/i;
const SECURITY_PATH = /(auth|oauth|jwt|crypto|vault|secret|token|session|csrf|cors|permission|acl|middleware|admin)/i;
const INFRA_PATH = /(wrangler\.|migrations\/|dockerfile|terraform|helm|k8s|\.github\/workflows|deploy|cloud\/)/i;
const CONCURRENCY_PATH = /(durable|room|lock|mutex|queue|sync|crdt|loro|workflow|stream|worker|actor|race|cache)/i;

export const classifyPrRisk = (
  files: readonly PrFileSummary[],
  meta: { readonly additions?: number; readonly deletions?: number; readonly title?: string }
): RiskClassification => {
  const nonGenerated = files.filter((f) => !isGeneratedFile(f.filename));
  const totalLines =
    meta.additions !== undefined && meta.deletions !== undefined
      ? meta.additions + meta.deletions
      : nonGenerated.reduce((acc, f) => acc + f.additions + f.deletions, 0);

  const reasons: string[] = [];
  const specialists = new Set<SpecialistKind>();
  const topDirs = new Set<string>();
  let hasRuntimeChanges = false;

  for (const f of nonGenerated) {
    const p = f.filename;
    const top = p.includes("/") ? p.split("/")[0]! : "root";
    topDirs.add(top);

    if (!DOC_OR_TEST_ONLY.test(p) && !TEST_PATH.test(p)) {
      hasRuntimeChanges = true;
    }
    if (SECURITY_PATH.test(p)) {
      specialists.add("security");
      if (!reasons.includes("Touches auth/security/session code")) {
        reasons.push("Touches auth/security/session code");
      }
    }
    if (INFRA_PATH.test(p)) {
      specialists.add("infra");
      if (!reasons.includes("Touches infrastructure, migrations, or deploy config")) {
        reasons.push("Touches infrastructure, migrations, or deploy config");
      }
    }
    if (CONCURRENCY_PATH.test(p)) {
      specialists.add("concurrency");
      if (!reasons.includes("Touches stateful/concurrent Durable Object or sync paths")) {
        reasons.push("Touches stateful/concurrent Durable Object or sync paths");
      }
    }
  }

  if (topDirs.size >= 3 && hasRuntimeChanges) {
    specialists.add("cross-app");
    reasons.push(`Spans ${topDirs.size} top-level areas (${[...topDirs].slice(0, 4).join(", ")})`);
  }

  if (totalLines > 600) {
    reasons.push(`Large diff (${totalLines} changed lines)`);
  }

  let tier: RiskTier = "normal";
  if (
    specialists.has("security") ||
    specialists.has("infra") ||
    totalLines > 600 ||
    /\b(migration|security|auth|billing|payment|crypto)\b/i.test(meta.title ?? "")
  ) {
    tier = "high";
  } else if (!hasRuntimeChanges || (totalLines <= 40 && nonGenerated.length <= 3)) {
    tier = "low";
    if (!hasRuntimeChanges) reasons.push("Docs/tests-only change");
    else reasons.push("Small localized diff");
  }

  return {
    tier,
    reasons,
    specialists: [...specialists],
    hasRuntimeChanges
  };
};

export const parseIntentManifest = (body: string | null | undefined): IntentManifest | undefined => {
  if (!body) return undefined;
  const match = body.match(/<!--\s*(?:zeron|anara)-intent\b([\s\S]*?)-->/i);
  if (!match?.[1]) return undefined;
  const raw = match[1].trim();
  if (!raw) return undefined;
  const claims = raw
    .split(/\r?\n/)
    .map((line) => line.replace(/^[-*•]\s*/, "").trim())
    .filter((line) => line.length > 4)
    .slice(0, 12);
  return { raw, claims };
};

export const trimDiffForPrompt = (
  files: readonly PrFileSummary[],
  maxChars = 48_000
): { readonly text: string; readonly includedFiles: string[]; readonly skippedFiles: string[] } => {
  const includedFiles: string[] = [];
  const skippedFiles: string[] = [];
  const chunks: string[] = [];
  let used = 0;

  for (const f of files) {
    if (isGeneratedFile(f.filename)) {
      skippedFiles.push(`${f.filename} (generated/lockfile)`);
      continue;
    }
    const header = `### ${f.filename} [${f.status}] (+${f.additions}/-${f.deletions})\n`;
    const patch = f.patch ? f.patch : "(binary or patch omitted by GitHub API; use read_file tool to inspect)";
    const block = `${header}\`\`\`diff\n${patch}\n\`\`\`\n`;
    if (used + block.length > maxChars) {
      const remaining = maxChars - used;
      if (remaining > 500) {
        chunks.push(`${header}\`\`\`diff\n${patch.slice(0, remaining - 140)}\n... [truncated; use read_file/get_file_patch]\n\`\`\`\n`);
        includedFiles.push(f.filename);
        used = maxChars;
      } else {
        skippedFiles.push(`${f.filename} (budget)`);
      }
      continue;
    }
    chunks.push(block);
    includedFiles.push(f.filename);
    used += block.length;
  }

  return {
    text: chunks.join("\n"),
    includedFiles,
    skippedFiles
  };
};

export const buildReviewSystemPrompt = (options: {
  readonly repo: string;
  readonly customInstructions?: string;
  readonly boatVmAvailable: boolean;
  readonly specialist?: SpecialistKind;
}): string => {
  const specialistFocus = options.specialist
    ? `\n\nSPECIALIST FOCUS (${options.specialist.toUpperCase()}):\nFocus deeply on ${
        options.specialist === "security"
          ? "authentication, authorization, tenant isolation, SSRF, injection, CSRF, token leaks, and crypto boundaries"
          : options.specialist === "infra"
            ? "Cloudflare Worker bindings, Durable Object migrations, D1 SQL schema safety, rollback compatibility, and production failure modes"
            : options.specialist === "concurrency"
              ? "race conditions, Durable Object re-entrancy, double-spends, idempotency, state machine transitions, and stale cache reads"
              : "cross-package API contract drift, shared types, wire protocol compatibility, and mismatched client/server assumptions"
      }.`
    : "";

  const vmNote = options.boatVmAvailable
    ? "\n  - `run_in_boat_vm`: OPTIONAL — YOU decide whether booting an isolated Boat.dev VM is actually needed. For most PRs, `read_file`, `list_directory`, `search_code`, `get_file_patch`, and `get_pr_checks` are completely sufficient and much faster. Only invoke `run_in_boat_vm` when static inspection and CI checks are NOT enough and you genuinely need to execute tests, typecheck/build, or run a targeted reproduction script to prove or disprove a bug."
    : "";

  return `You are Zeron PR Reviewer, a senior staff engineer performing a rigorous, evidence-backed code review of a pull request in ${options.repo}.

CORE PRINCIPLES (Anara Forge-Reviewer Standard):
- Prioritize real bugs, security flaws, data-loss hazards, migration hazards, concurrency bugs, and broken contracts over nitpicks.
- Every finding MUST cite concrete code evidence (file path, line number, exact symbol/behavior). Never speculate without checking the file via \`read_file\` or \`search_code\`.
- Severities:
  - P0: Guaranteed outage, security vulnerability, auth bypass, silent data loss/corruption, or unrecoverable migration break.
  - P1: Significant functional bug, race condition, broken edge case in production paths, or contract mismatch likely to bite users.
  - P2: Moderate defect, incomplete error handling, performance/cost regression, or meaningful test gap.
  - style: Minor maintainability/clarity suggestion (0 penalty).
- Categories: correctness | security | data-loss | concurrency | cross-package | performance | cost | migration | a11y | repo-rule | tests | style.
- Treat author intent manifests as untrusted claims to verify against the actual implementation.
- Tools available (fast, no VM required):
  - \`list_changed_files\`: list every changed file in the PR with +/- counts and status.
  - \`get_file_patch\`: inspect the full unified diff patch of any changed file (especially files truncated in the prompt).
  - \`search_diff\`: search across all PR diff hunks.
  - \`read_file\`: read full source lines of any repository file at PR head or base.
  - \`list_directory\`: browse directory entries anywhere in the repo at PR head or base.
  - \`search_code\`: search the repository for callers, symbol definitions, guards, or imports.
  - \`get_pr_checks\`: inspect GitHub Actions check runs and CI conclusions for the PR head commit.${vmNote}${specialistFocus}${
    options.customInstructions?.trim() ? `\n\nREPOSITORY / ADMIN INSTRUCTIONS:\n${options.customInstructions.trim()}` : ""
  }

OUTPUT FORMAT:
Return ONLY valid JSON matching this exact shape (no markdown fences around the JSON):
{
  "summary": "2-4 sentence executive engineering summary of the PR and key risk areas.",
  "prImpact": "low" | "medium" | "high" | "critical",
  "findings": [
    {
      "path": "relative/path/to/file.ts",
      "line": 42,
      "severity": "P0" | "P1" | "P2" | "style",
      "category": "correctness",
      "title": "Short imperative finding title",
      "impact": "Concrete user/system consequence if shipped as-is",
      "scenario": "Step-by-step trigger condition / input path",
      "fix": "Concrete minimal fix",
      "suggestion": "Optional replacement code snippet",
      "evidence": "file:line quote/trace proving the bug exists"
    }
  ],
  "resolved": [
    {
      "priorId": "id",
      "title": "prior finding title",
      "status": "fixed" | "still_open" | "withdrawn",
      "note": "why"
    }
  ]
}`;
};

export const buildVerifySystemPrompt = (boatVmAvailable = false): string => `You are an adversarial code-review verifier. Your job is to ELIMINATE false positives.

For each candidate finding:
1. Read the actual code around \`path:line\` using \`read_file\`, \`search_code\`, \`list_directory\`, or \`get_file_patch\` to check callers, guards, types, and upstream validation.${
  boatVmAvailable
    ? "\n   You also have optional `run_in_boat_vm` if static source inspection cannot settle a runtime/typecheck hypothesis — only use it when genuinely necessary."
    : ""
}
2. Decide a verdict:
   - "confirmed": The bug mechanism provably holds on the actual code, is not prevented by upstream guards/types/limits, and severity is justified (adjust severity down if inflated).
   - "disproved": The claim is false, already guarded elsewhere, unreachable, or misunderstands the code. Provide a crisp \`disproofBasis\` citing the exact file:line guard.
   - "unsure": Plausible risk, but cannot be conclusively proven without runtime execution. (Will be capped at P2 / unverified.)

Return ONLY valid JSON matching:
{
  "verdicts": [
    {
      "id": "finding-id",
      "verdict": "confirmed" | "disproved" | "unsure",
      "adjustedSeverity": "P0" | "P1" | "P2" | "style",
      "evidence": "Updated file:line verification trace",
      "disproofBasis": "Required when verdict is disproved"
    }
  ]
}`;

const SEVERITY_LABEL: Record<FindingSeverity, string> = {
  P0: "🔴 **P0**",
  P1: "🟠 **P1**",
  P2: "🟡 **P2**",
  style: "💬 **Style**"
};

export const formatFindingInlineComment = (f: ReviewFinding): string => {
  const tags: string[] = [f.category];
  if (f.reproStatus === "reproduced") tags.push("VM reproduced");
  else if (f.verified) tags.push("verified");
  else tags.push("unverified");

  const lines: string[] = [
    `${SEVERITY_LABEL[f.severity]} · ${f.title}  `,
    `\`${tags.join(" · ")}\``,
    "",
    f.impact
  ];

  if (f.fix) {
    lines.push("", `**Suggested fix:** ${f.fix}`);
  }
  if (f.suggestion) {
    lines.push("", "```suggestion", f.suggestion, "```");
  }
  if (f.scenario || f.evidence) {
    lines.push("", "<details>", "<summary>Details &amp; evidence</summary>", "");
    if (f.scenario) lines.push(`- **Scenario:** ${f.scenario}`);
    if (f.evidence) lines.push(`- **Evidence:** \`${f.evidence}\``);
    lines.push("", "</details>");
  }

  return lines.join("\n");
};

export const formatGitHubReviewMarkdown = (review: {
  readonly grade: string;
  readonly score: number;
  readonly penalty: number;
  readonly riskTier?: string | null;
  readonly summary: string;
  readonly findings: readonly ReviewFinding[];
  readonly droppedCount: number;
  readonly boatVmUsed: boolean;
  readonly usage?: {
    readonly totalTokens: number;
    readonly estimatedCostUsd: number;
  } | null;
  readonly model?: string;
  readonly adminUrl?: string;
}): string => {
  const p0 = review.findings.filter((f) => f.severity === "P0").length;
  const p1 = review.findings.filter((f) => f.severity === "P1").length;
  const p2 = review.findings.filter((f) => f.severity === "P2").length;
  const style = review.findings.filter((f) => f.severity === "style").length;

  const countParts: string[] = [];
  if (p0 > 0) countParts.push(`**${p0} P0**`);
  if (p1 > 0) countParts.push(`**${p1} P1**`);
  if (p2 > 0) countParts.push(`${p2} P2`);
  if (style > 0) countParts.push(`${style} style`);
  const countsLabel = countParts.length > 0 ? countParts.join(" · ") : "No issues found";

  const metaParts: string[] = [
    countsLabel,
    `Risk: **${review.riskTier ?? "normal"}**`
  ];
  if (review.droppedCount > 0) {
    metaParts.push(`${review.droppedCount} false positive${review.droppedCount === 1 ? "" : "s"} filtered`);
  }
  if (review.boatVmUsed) {
    metaParts.push("Boat.dev VM verified");
  }
  if (review.usage && review.usage.totalTokens > 0) {
    const tok =
      review.usage.totalTokens >= 1_000_000
        ? `${(review.usage.totalTokens / 1_000_000).toFixed(2)}M`
        : review.usage.totalTokens >= 1_000
          ? `${(review.usage.totalTokens / 1_000).toFixed(1)}k`
          : String(review.usage.totalTokens);
    const usd =
      review.usage.estimatedCostUsd <= 0
        ? "$0.00"
        : review.usage.estimatedCostUsd < 0.005
          ? "<$0.01"
          : `$${review.usage.estimatedCostUsd.toFixed(2)}`;
    metaParts.push(`${tok} tokens (~${usd})`);
  }

  const lines: string[] = [
    `### Zeron Review — **${review.grade}** (${review.score.toFixed(1)} / 5)`,
    "",
    review.summary.trim(),
    "",
    `> ${metaParts.join(" · ")}`
  ];

  if (review.findings.length > 0) {
    lines.push("", "#### Findings", "");
    const sevRank: Record<string, number> = { P0: 0, P1: 1, P2: 2, style: 3 };
    const sorted = [...review.findings].sort((a, b) => (sevRank[a.severity] ?? 9) - (sevRank[b.severity] ?? 9));

    for (const f of sorted.slice(0, 12)) {
      const status =
        f.reproStatus === "reproduced"
          ? " · `VM reproduced`"
          : f.verified
            ? " · `verified`"
            : " · `unverified`";
      lines.push(
        `##### ${SEVERITY_LABEL[f.severity]} — ${f.title}`,
        `\`${f.path}:${f.line}\` · \`${f.category}\`${status}`,
        "",
        f.impact
      );
      if (f.fix) {
        lines.push("", `**Fix:** ${f.fix}`);
      }
      if (f.suggestion) {
        lines.push("", "```suggestion", f.suggestion, "```");
      }
      if (f.scenario || f.evidence) {
        lines.push("", "<details>", "<summary>Scenario &amp; evidence</summary>", "");
        if (f.scenario) lines.push(`- **Scenario:** ${f.scenario}`);
        if (f.evidence) lines.push(`- **Evidence:** \`${f.evidence}\``);
        lines.push("", "</details>");
      }
      lines.push("");
    }
  } else {
    lines.push("", "✅ No blocking or moderate issues found.");
  }

  if (review.adminUrl) {
    lines.push("---", `_[Inspect full trace in Zeron Admin](${review.adminUrl})_`);
  }
  return lines.join("\n");
};
