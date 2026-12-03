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
export type SpecialistKind = "concurrency" | "security" | "performance" | "infra" | "cross-app";
export type ReviewDepth = "quick" | "full" | "deep";

export const SPECIALIST_PRIORITY: readonly SpecialistKind[] = [
  "concurrency",
  "security",
  "performance",
  "infra",
  "cross-app"
];

export const CRITICAL_SPECIALISTS = new Set<SpecialistKind>(["concurrency", "security", "infra"]);

export interface BenchmarkVerificationSummary {
  readonly status: "verified" | "discrepancy" | "unverified" | "not_applicable";
  readonly claims: readonly string[];
  readonly command?: string;
  readonly summary: string;
}

export interface RebaseCarryInfo {
  readonly fromReviewId: string;
  readonly fromHeadSha: string;
  readonly toHeadSha: string;
  readonly matchedCommits: number;
  readonly diffPatchId: string;
  readonly verifiedAt: number;
}

export interface ReviewCoverage {
  readonly requestedMode: ReviewDepth;
  readonly effectiveMode: ReviewDepth;
  readonly autoEscalated: boolean;
  readonly escalationReasons: readonly string[];
  readonly triggeredSpecialists: readonly SpecialistKind[];
  readonly specialistsRun: readonly SpecialistKind[];
  readonly skippedSpecialists: readonly SpecialistKind[];
  readonly verifierRan: boolean;
  readonly gradeCappedFrom?: ReviewGrade["grade"];
  readonly gradeCapReason?: string;
  readonly benchmarkVerification?: BenchmarkVerificationSummary;
  readonly rebaseCarry?: RebaseCarryInfo;
}

export interface GradeCoverageInput {
  readonly effectiveMode?: ReviewDepth;
  readonly riskTier?: RiskTier | null;
  readonly hasRuntimeChanges?: boolean;
  readonly triggeredSpecialists?: readonly SpecialistKind[];
  readonly specialistsRun?: readonly SpecialistKind[];
  readonly verifierRan?: boolean;
}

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
  readonly cappedFrom?: "A+" | "A" | "A-" | "B+" | "B" | "B-" | "C+" | "C" | "C-" | "D+" | "D" | "F";
  readonly capReason?: string;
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
  readonly previousFilename?: string;
  readonly status: string;
  readonly additions: number;
  readonly deletions: number;
  readonly patch?: string;
  readonly oldMode?: string | null;
  readonly newMode?: string | null;
}

export interface RiskClassification {
  readonly tier: RiskTier;
  readonly reasons: readonly string[];
  readonly specialists: readonly SpecialistKind[];
  readonly hasRuntimeChanges: boolean;
  readonly autoDeep: boolean;
  readonly autoDeepReasons: readonly string[];
  readonly hasPerformanceClaims: boolean;
  readonly performanceClaims: readonly string[];
}

export interface IntentManifest {
  readonly raw: string;
  readonly claims: readonly string[];
}

export const SEVERITY_PENALTY: Record<FindingSeverity, number> = {
  P0: 5.0,
  P1: 1.5,
  P2: 0.35,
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
  tests: 0.6,
  "repo-rule": 0.6,
  style: 0
};

export const CONFIDENCE_FACTOR = {
  verified: 1.0,
  unverified: 0.5
} as const;

export const MAX_P2_PER_PR = 5;

export const HIGH_STAKES_CATEGORIES = new Set<FindingCategory>(["security", "data-loss", "migration"]);

const POLICY_OR_GUARDRAIL_PATH = /(^|\/)(AGENTS|CLAUDE|SKILL)\.md$|(^|\/)docs\/agents\/.*\.md$/;
const FILE_LINE_RE = /[\w./-]+\.\w+:\d+/;
const SEVERITY_RANK: Record<FindingSeverity, number> = { P0: 0, P1: 1, P2: 2, style: 3 };

export const isPolicyOrGuardrailPath = (path: string): boolean => POLICY_OR_GUARDRAIL_PATH.test(path);

export const capForCategory = (severity: FindingSeverity, category: FindingCategory, path = ""): FindingSeverity => {
  if (category === "style") return "style";
  if (category === "tests" && (severity === "P0" || severity === "P1")) return "P2";
  if (category === "repo-rule" && severity === "P0" && !isPolicyOrGuardrailPath(path)) return "P2";
  return severity;
};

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

const letterForGrade = (
  score: number,
  penalty: number,
  counts: { readonly style: number; readonly verifiedP1: number }
): ReviewGrade["grade"] => {
  if (score <= 1) return "F";
  if (score === 5) return counts.style > 0 ? "A" : "A+";
  if (score === 4) {
    if (penalty < 0.7) return "A-";
    if (penalty < 1.3) return "B+";
    return "B";
  }
  if (score === 3) {
    if (counts.verifiedP1 === 0 && penalty < 2.75) return "B-";
    if (penalty < 2.2) return "C+";
    if (penalty < 3.0) return "C";
    return "C-";
  }
  return penalty < 4.5 ? "D+" : "D";
};

const GRADE_ORDER: readonly ReviewGrade["grade"][] = [
  "A+",
  "A",
  "A-",
  "B+",
  "B",
  "B-",
  "C+",
  "C",
  "C-",
  "D+",
  "D",
  "F"
];

const capGradeByCoverage = (
  score: number,
  grade: ReviewGrade["grade"],
  coverage?: GradeCoverageInput
): {
  readonly score: number;
  readonly grade: ReviewGrade["grade"];
  readonly cappedFrom?: ReviewGrade["grade"];
  readonly capReason?: string;
} => {
  if (!coverage) return { score, grade };

  const triggered = coverage.triggeredSpecialists ?? [];
  const ran = new Set<SpecialistKind>(coverage.specialistsRun ?? []);
  const missing = triggered.filter((s) => !ran.has(s));
  const missingCritical = missing.filter((s) => CRITICAL_SPECIALISTS.has(s));

  let maxGrade: ReviewGrade["grade"] | null = null;
  let maxScore = 5;
  let reason = "";

  if (missingCritical.length > 0) {
    maxGrade = "B+";
    maxScore = 4;
    reason = `Incomplete specialist coverage: missing ${missingCritical.join(", ")} pass`;
  } else if (coverage.effectiveMode === "quick" && coverage.hasRuntimeChanges !== false) {
    maxGrade = "A-";
    maxScore = 4;
    reason = "Quick pass only (specialists and adversarial verifier skipped)";
  } else if (missing.length > 0) {
    maxGrade = "A-";
    maxScore = 4;
    reason = `Skipped ${missing.join(", ")} specialist pass`;
  } else if (
    coverage.riskTier === "high" &&
    ran.size === 0 &&
    coverage.hasRuntimeChanges !== false
  ) {
    maxGrade = "A-";
    maxScore = 4;
    reason = "High-risk diff reviewed with no specialist passes";
  }

  if (!maxGrade) return { score, grade };
  if (GRADE_ORDER.indexOf(grade) < GRADE_ORDER.indexOf(maxGrade)) {
    return {
      score: Math.min(score, maxScore),
      grade: maxGrade,
      cappedFrom: grade,
      capReason: reason
    };
  }
  return { score, grade };
};

/**
 * Deterministic grading modeled after Anara Reviewer (`forge-reviewer/src/grade.ts`),
 * calibrated so minor (P2/tests/repo-rule/style) issues cannot drag clean PRs to D/F
 * while coverage-aware caps prevent dangerous false A+ ratings on under-reviewed PRs:
 * - Confirmed P0 caps score at 0/5 (`F`)
 * - Verified P1 caps score at 3/5 (`C+`/`C`/`C-` based on penalty)
 * - Minor P2s weigh 0.35 (up to 5 inline P2s max), so P2-only PRs stay in A-/B+/B
 * - Unverified findings are weighted at 0.5x
 * - Missing critical specialists (concurrency/security/infra) cap max grade at B+ (4/5)
 * - Quick mode or skipped specialists on runtime diffs never award A+
 */
export const gradeFindings = (
  findings: readonly ReviewFinding[],
  coverage?: GradeCoverageInput
): ReviewGrade => {
  let penalty = 0;
  let p0 = 0;
  let p1 = 0;
  let p2 = 0;
  let style = 0;
  let verified = 0;
  let unverified = 0;
  let confirmedP0 = 0;
  let verifiedP1 = 0;

  for (const f of findings) {
    if (f.severity === "P0") p0++;
    else if (f.severity === "P1") p1++;
    else if (f.severity === "P2") p2++;
    else style++;

    if (f.verified) {
      verified++;
      if (f.severity === "P0") confirmedP0++;
      if (f.severity === "P1") verifiedP1++;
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
  if (confirmedP0 > 0) score = 0;
  else if (roundedPenalty === 0) score = 5;
  else if (roundedPenalty < 2.0) score = 4;
  else if (roundedPenalty < 3.5) score = 3;
  else if (roundedPenalty < 5.5) score = 2;
  else score = 1;

  if (verifiedP1 > 0 && score > 3) score = 3;

  const rawGrade = letterForGrade(score, roundedPenalty, { style, verifiedP1 });
  const capped = capGradeByCoverage(score, rawGrade, coverage);

  return {
    score: capped.score,
    grade: capped.grade,
    penalty: roundedPenalty,
    ...(capped.cappedFrom ? { cappedFrom: capped.cappedFrom } : {}),
    ...(capped.capReason ? { capReason: capped.capReason } : {}),
    counts: { p0, p1, p2, style, verified, unverified }
  };
};

export interface VerifyVerdictInput {
  readonly verdict?: unknown;
  readonly adjustedSeverity?: unknown;
  readonly severity?: unknown;
  readonly evidence?: unknown;
  readonly disproofBasis?: unknown;
  readonly mechanismHolds?: unknown;
  readonly limit?: unknown;
  readonly limitPreventsImpact?: unknown;
  readonly sameAs?: unknown;
}

export type SettledFindingResult =
  | { readonly kind: "post"; readonly finding: ReviewFinding; readonly verdict: "confirmed" | "unsure" }
  | { readonly kind: "style"; readonly finding: ReviewFinding; readonly reason: string }
  | { readonly kind: "drop"; readonly dropped: DroppedFinding };

const WEAK_DISPROOF_BASES = new Set(["none", "env-config-only", "policy-interpretation"]);

/**
 * Deterministic verification settlement modeled after Anara `forge-reviewer/src/settle.ts`:
 * - Missing verdicts never silently confirm; they settle as `unsure` (unverified, capped at P2).
 * - `low-value-nit` disproofs on non-high-stakes P2s fold into `style` notes (0 penalty).
 * - `intentional-design` disproofs drop documented trade-offs (never P0 or policy guardrails).
 * - `env-config-only` / `policy-interpretation` / `none` never drop a real mechanism; they settle as `unsure`.
 * - `tests` findings are capped at P2; `style` findings always remain `style`.
 */
export const settleFinding = (
  f: ReviewFinding,
  v: VerifyVerdictInput | undefined
): SettledFindingResult => {
  const verdictRaw = typeof v?.verdict === "string" ? v.verdict.toLowerCase().trim() : "";
  const evidence = typeof v?.evidence === "string" ? v.evidence.trim() : "";
  const disproofBasis = typeof v?.disproofBasis === "string" ? v.disproofBasis.trim() : "";
  const basisLower = disproofBasis.toLowerCase();
  const mechanismHolds = v?.mechanismHolds === true;
  const limit = typeof v?.limit === "string" ? v.limit.trim() : "";
  const limitPreventsImpact = v?.limitPreventsImpact === true;

  const settleUnsure = (note?: string): SettledFindingResult => {
    const retainHighStakesP1 =
      verdictRaw === "unsure" &&
      mechanismHolds &&
      (f.severity === "P0" || f.severity === "P1") &&
      (f.category === "concurrency" || HIGH_STAKES_CATEGORIES.has(f.category));
    const targetSeverity: FindingSeverity = retainHighStakesP1
      ? "P1"
      : f.severity === "P0" || f.severity === "P1"
        ? "P2"
        : f.severity;
    const capped = capForCategory(targetSeverity, f.category, f.path);
    const nextEvidence = [evidence || f.evidence, note].filter(Boolean).join(" — ");
    const nextFinding: ReviewFinding = {
      ...f,
      severity: capped,
      verified: false,
      evidence: nextEvidence
    };
    if (capped === "style") {
      return { kind: "style", finding: nextFinding, reason: note || "unverified style note" };
    }
    return { kind: "post", finding: nextFinding, verdict: "unsure" };
  };

  // Skipped by verifier -> never silently confirmed
  if (!v || (verdictRaw !== "confirmed" && verdictRaw !== "disproved" && verdictRaw !== "unsure")) {
    return settleUnsure("Unverified (verifier did not return a verdict)");
  }

  if (verdictRaw === "unsure") {
    return settleUnsure();
  }

  if (verdictRaw === "disproved") {
    if (basisLower === "low-value-nit") {
      const reasonText = evidence || disproofBasis;
      if (
        f.severity === "P2" &&
        !HIGH_STAKES_CATEGORIES.has(f.category) &&
        !isPolicyOrGuardrailPath(f.path) &&
        reasonText.length >= 15
      ) {
        return {
          kind: "style",
          finding: { ...f, severity: "style", verified: true, evidence: evidence || f.evidence },
          reason: `low-value nit: ${reasonText}`
        };
      }
      return settleUnsure("disproof basis \"low-value-nit\" does not apply to P0/P1 or high-stakes categories");
    }

    if (basisLower === "intentional-design") {
      if (f.severity === "P0" || isPolicyOrGuardrailPath(f.path) || evidence.length < 20) {
        return settleUnsure("intentional-design requires >=20 char PR context quote and never drops P0/policy guardrails");
      }
      return {
        kind: "drop",
        dropped: {
          id: f.id,
          path: f.path,
          line: f.line,
          severity: f.severity,
          category: f.category,
          title: f.title,
          disproofBasis: "intentional-design",
          reason: evidence
        }
      };
    }

    if (WEAK_DISPROOF_BASES.has(basisLower)) {
      return settleUnsure(`disproof basis "${basisLower}" does not rule out the mechanism`);
    }

    const structuredStrictBasis =
      basisLower === "misread-code" || basisLower === "guard-prevents" || basisLower === "unreachable-dead-code";
    if (structuredStrictBasis) {
      if (mechanismHolds && basisLower !== "guard-prevents") {
        return settleUnsure(`mechanism holds under "${basisLower}"`);
      }
      if (isPolicyOrGuardrailPath(f.path) && mechanismHolds && basisLower !== "misread-code") {
        return settleUnsure("policy guardrail deletion cannot be disproved while mechanism holds");
      }
      if (!evidence || (!FILE_LINE_RE.test(evidence) && evidence.length < 20)) {
        return settleUnsure(`disproof "${basisLower}" lacked concrete file:line evidence`);
      }
    }

    return {
      kind: "drop",
      dropped: {
        id: f.id,
        path: f.path,
        line: f.line,
        severity: f.severity,
        category: f.category,
        title: f.title,
        disproofBasis: disproofBasis || "Disproved by verification pass",
        reason: evidence || disproofBasis || "Not reproducible against actual source"
      }
    };
  }

  // Confirmed: respect verifier's calibrated severity (or guard-based limit downgrade)
  const rawAdjusted = v.adjustedSeverity ?? v.severity;
  let finalSev: FindingSeverity = rawAdjusted ? normalizeSeverity(rawAdjusted) : f.severity;
  const hasConcreteLimit = limitPreventsImpact && Boolean(limit) && FILE_LINE_RE.test(limit);

  // If verifier tried to upgrade to P0 despite a concrete limiting guard, keep original severity
  if (finalSev === "P0" && f.severity !== "P0" && hasConcreteLimit) {
    finalSev = f.severity;
  }
  // If verifier confirmed a P0 but cited a concrete guard limiting impact, lower to P1
  if (finalSev === "P0" && hasConcreteLimit) {
    finalSev = "P1";
  }
  // If verifier kept severity unchanged on P1 despite a concrete limiting guard, lower to P2
  if (finalSev === "P1" && f.severity === "P1" && hasConcreteLimit && SEVERITY_RANK[finalSev] <= SEVERITY_RANK.P1) {
    finalSev = "P2";
  }

  finalSev = capForCategory(finalSev, f.category, f.path);
  const nextEvidence = limit ? `${evidence || f.evidence} (Limit: ${limit})` : evidence || f.evidence;
  const settledFinding: ReviewFinding = {
    ...f,
    severity: finalSev,
    verified: true,
    evidence: nextEvidence
  };

  if (finalSev === "style") {
    return {
      kind: "style",
      finding: settledFinding,
      reason: `downgraded to style during verification${limit ? ` (${limit})` : ""}`
    };
  }
  return { kind: "post", finding: settledFinding, verdict: "confirmed" };
};

/**
 * Extracts right-side commentable line numbers from GitHub unified diff patches.
 * Files whose patch was omitted by the GitHub API are tracked separately so
 * we do not mistakenly treat them as off-diff.
 */
export const parseCommentableLines = (
  files: readonly PrFileSummary[]
): { readonly linesByPath: Map<string, Set<number>>; readonly patchOmittedPaths: Set<string> } => {
  const linesByPath = new Map<string, Set<number>>();
  const patchOmittedPaths = new Set<string>();

  for (const file of files) {
    if (!file.patch) {
      patchOmittedPaths.add(file.filename);
      continue;
    }
    const lineSet = new Set<number>();
    let currentLine = 0;
    for (const rawLine of file.patch.split(/\r?\n/)) {
      const hunk = /^@@ -\d+(?:,\d+)? \+(\d+)(?:,\d+)? @@/.exec(rawLine);
      if (hunk) {
        currentLine = Number(hunk[1]);
        continue;
      }
      if (currentLine <= 0) continue;
      if (rawLine.startsWith("+") && !rawLine.startsWith("+++")) {
        lineSet.add(currentLine);
        currentLine++;
      } else if (rawLine.startsWith("-") && !rawLine.startsWith("---")) {
        // deletion only advances left-side counter
      } else if (!rawLine.startsWith("\\")) {
        lineSet.add(currentLine);
        currentLine++;
      }
    }
    linesByPath.set(file.filename, lineSet);
  }

  return { linesByPath, patchOmittedPaths };
};

/**
 * Matches Anara `forge-reviewer/src/review.ts` (`foldOffDiffP2`):
 * non-high-stakes P2 findings outside commentable diff lines fold into style notes (0 penalty).
 */
export const foldOffDiffP2 = (
  f: ReviewFinding,
  commentable: { readonly linesByPath: Map<string, Set<number>>; readonly patchOmittedPaths: Set<string> }
): boolean => {
  if (f.severity !== "P2") return false;
  if (HIGH_STAKES_CATEGORIES.has(f.category)) return false;
  if (isPolicyOrGuardrailPath(f.path)) return false;
  if (commentable.patchOmittedPaths.has(f.path)) return false;
  const lineSet = commentable.linesByPath.get(f.path);
  return !lineSet || !lineSet.has(f.line);
};

const P2_DOMAIN_PRIORITY: Partial<Record<FindingCategory, number>> = {
  security: 3,
  "data-loss": 3,
  migration: 3,
  concurrency: 2,
  "cross-package": 2,
  correctness: 1
};

/**
 * Matches Anara `forge-reviewer/src/review.ts` (`capP2Findings`):
 * keeps all P0/P1 findings and at most `maxP2` highest-signal P2 findings,
 * folding overflow P2s into `style` notes (0 penalty) so minor issues cannot pile up.
 */
export const capP2Findings = (
  findings: readonly ReviewFinding[],
  commentable: { readonly linesByPath: Map<string, Set<number>>; readonly patchOmittedPaths: Set<string> },
  maxP2 = MAX_P2_PER_PR
): { readonly kept: ReviewFinding[]; readonly overflow: ReviewFinding[] } => {
  if (maxP2 <= 0) return { kept: [...findings], overflow: [] };
  const p2s = findings.filter((f) => f.severity === "P2");
  if (p2s.length <= maxP2) return { kept: [...findings], overflow: [] };

  const rankScore = (f: ReviewFinding): number => {
    const inline = commentable.linesByPath.get(f.path)?.has(f.line) ? 4 : 0;
    const verified = f.verified ? 3 : 0;
    const domain = P2_DOMAIN_PRIORITY[f.category] ?? 0;
    return inline + verified + domain;
  };

  const ranked = p2s
    .map((f, idx) => ({ f, idx, s: rankScore(f) }))
    .sort((a, b) => b.s - a.s || a.idx - b.idx);
  const keepSet = new Set(ranked.slice(0, maxP2).map((x) => x.f));

  const kept: ReviewFinding[] = [];
  const overflow: ReviewFinding[] = [];
  for (const f of findings) {
    if (f.severity !== "P2" || keepSet.has(f)) kept.push(f);
    else overflow.push({ ...f, severity: "style" });
  }
  return { kept, overflow };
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
const SYSTEMS_CODE_PATH = /\.(odin|rs|c|cc|cpp|cxx|h|hpp|hh|zig|m|mm|go|swift)$/i;
const SECURITY_PATH = /(auth|oauth|jwt|crypto|vault|secret|token|session|csrf|cors|permission|acl|middleware|admin)/i;
const INFRA_PATH = /(wrangler\.|migrations\/|dockerfile|terraform|helm|k8s|\.github\/workflows|deploy|cloud\/)/i;
const CONCURRENCY_PATH =
  /(durable|room|lock|mutex|rwlock|spinlock|futex|condvar|semaphore|barrier|atomic|thread|threads|pthread|worker|actor|queue|channel|inbox|wake|sync|crdt|loro|workflow|stream|race|cache|event_loop|scheduler|executor|lifetime|teardown|refcount)/i;
const PERF_PATH = /(^|\/)(bench|benches|benchmark|benchmarks|perf)\/|ratchet\.json$|PERFORMANCE\.md$/i;

const ATOMIC_PATCH_RE =
  /\b(atomic_[a-z0-9_]+|std::atomic|sync\.atomic|sync\/atomic|Atomic(?:Bool|I\d+|U\d+|Isize|Usize|Ptr)|atomic\.(?:Load|Store|Add|Swap|CompareAndSwap|Value)|memory_order_(?:relaxed|consume|acquire|release|acq_rel|seq_cst)|__atomic_[a-z_]+|__sync_[a-z_]+|Atomics\.(?:load|store|wait|notify|compareExchange|add|sub)|compare_exchange(?:_weak|_strong)?|cmpxchg|seq_cst|acq_rel|thread_fence|compiler_fence)\b/;
const THREAD_SYNC_PATCH_RE =
  /\b(futex(?:_wait|_wake|_broadcast|_signal)?|pthread_(?:create|join|detach|mutex|cond|rwlock)|std::(?:thread|jthread|mutex|shared_mutex|recursive_mutex|condition_variable|unique_lock|lock_guard|scoped_lock)|sync\.(?:Mutex|RWMutex|Cond|WaitGroup|Once)|thread\.(?:create|spawn|join|park|unpark)|thread_park|ulock_wait|WakeByAddress|WaitOnAddress|Condvar|RwLock|SpinLock|Semaphore|WaitGroup|thread_local|SharedArrayBuffer|mpsc::|crossbeam::|tokio::sync)\b/;
const LIFETIME_TEARDOWN_PATCH_RE =
  /\b(in_flight|wake_target|signal_inbox|clear_[a-z0-9_]*wake|use[-_ ]after[-_ ]free|double[-_ ]free|WeakTicket|mprotect|VirtualProtect|ManuallyDrop|MaybeUninit|drop_in_place|transmute|ref_?count)\b/;
const SECURITY_PATCH_RE =
  /\b(timingSafeEqual|constant_time|subtle\.verify|jwtVerify|verifyToken|verifySession|dangerouslySetInnerHTML)\b/;
const CONCURRENCY_TEXT_RE =
  /\b(thread(?:ing|s|ed)?|multi[- ]?thread(?:ed|ing)?|cross[- ]?thread|atomic(?:s)?|futex|mutex|rwlock|spinlock|condvar|lock[- ]?free|wait[- ]?free|memory[- ]?order(?:ing)?|seq_cst|acquire\/release|lost wake(?:up)?|race condition|data race|deadlock|use[- ]after[- ]free|memory[- ]?lifetime|teardown race|aba problem|concurrency)\b/i;

const PERF_CLAIM_LINE_RE =
  /(?:\b\d+(?:\.\d+)?\s*(?:to|->|→|=>)\s*\d+(?:\.\d+)?\s*(?:ns|µs|us|ms|s\b|kb|mb|gb|bytes?|allocs?|allocations?|ops\/s|fps|x|%))|(?:\b\d+(?:\.\d+)?\s*(?:ns|µs|us|ms)\s*(?:\/|\bper\b|to|->|→))|(?:\b\d+(?:\.\d+)?\s*(?:ops\/s|req\/s|mb\/s|gb\/s|allocs?\/frame|bytes?\/frame)\b)|(?:\b\d+(?:\.\d+)?\s*x\s*(?:faster|slower|speedup|improvement|reduction)\b)|(?:\b\d+(?:\.\d+)?%\s*(?:faster|slower|speedup|reduction|less|lower|improvement)\b)|(?:\b(?:p50|p95|p99)\b[^\n]{0,40}\d)/i;
const PERF_HEADING_RE = /^#{1,4}\s+.*\b(measured|benchmark|benchmarks|performance|latency|throughput)\b/i;

export const extractPerformanceClaims = (title?: string, body?: string): string[] => {
  const claims: string[] = [];
  const seen = new Set<string>();
  const addClaim = (raw: string) => {
    const clean = raw.replace(/^[-*•>\s]+/, "").replace(/\s+/g, " ").trim().slice(0, 180);
    if (!clean || clean.length < 6) return;
    const key = clean.toLowerCase();
    if (seen.has(key)) return;
    seen.add(key);
    claims.push(clean);
  };

  if (title && PERF_CLAIM_LINE_RE.test(title)) {
    addClaim(title);
  }
  if (body) {
    const lines = body.split(/\r?\n/);
    let inPerfSection = false;
    for (const line of lines) {
      const trimmed = line.trim();
      if (/^#{1,4}\s+/.test(trimmed)) {
        inPerfSection = PERF_HEADING_RE.test(trimmed);
        continue;
      }
      if (!trimmed || /^\|?[-:\s|]+\|?$/.test(trimmed)) continue;
      if (PERF_CLAIM_LINE_RE.test(trimmed)) {
        addClaim(trimmed);
      } else if (
        inPerfSection &&
        trimmed.startsWith("|") &&
        /\d/.test(trimmed) &&
        !/^\|\s*workload\b/i.test(trimmed)
      ) {
        addClaim(trimmed);
      }
      if (claims.length >= 6) break;
    }
  }
  return claims;
};

export const classifyPrRisk = (
  files: readonly PrFileSummary[],
  meta: {
    readonly additions?: number;
    readonly deletions?: number;
    readonly title?: string;
    readonly body?: string;
    readonly focus?: string;
  }
): RiskClassification => {
  const nonGenerated = files.filter((f) => !isGeneratedFile(f.filename));
  const totalLines =
    meta.additions !== undefined && meta.deletions !== undefined
      ? meta.additions + meta.deletions
      : nonGenerated.reduce((acc, f) => acc + f.additions + f.deletions, 0);

  const reasons: string[] = [];
  const autoDeepReasons: string[] = [];
  const specialists = new Set<SpecialistKind>();
  const topDirs = new Set<string>();
  let hasRuntimeChanges = false;
  let touchedAtomics = false;
  let touchedThreadSync = false;
  let touchedLifetimeTeardown = false;
  let touchedPerfFiles = false;

  const pushReason = (msg: string) => {
    if (!reasons.includes(msg)) reasons.push(msg);
  };
  const pushAutoDeep = (msg: string) => {
    pushReason(msg);
    if (!autoDeepReasons.includes(msg)) autoDeepReasons.push(msg);
  };

  for (const f of nonGenerated) {
    const p = f.filename;
    const top = p.includes("/") ? p.split("/")[0]! : "root";
    topDirs.add(top);

    const isDocOrTest = DOC_OR_TEST_ONLY.test(p) || TEST_PATH.test(p);
    if (!isDocOrTest) {
      hasRuntimeChanges = true;
    }
    if (SECURITY_PATH.test(p)) {
      specialists.add("security");
      pushReason("Touches auth/security/session code");
    }
    if (INFRA_PATH.test(p)) {
      specialists.add("infra");
      pushReason("Touches infrastructure, migrations, or deploy config");
    }
    if (CONCURRENCY_PATH.test(p)) {
      specialists.add("concurrency");
      pushReason("Touches threading, synchronization, or concurrent state paths");
    }
    if (PERF_PATH.test(p)) {
      touchedPerfFiles = true;
      specialists.add("performance");
      pushReason("Modifies benchmark or performance ratchet files");
    }

    // Content-aware diff scanning (skip pure docs/images)
    if (!DOC_OR_TEST_ONLY.test(p) && f.patch) {
      const diffBody = f.patch
        .split(/\r?\n/)
        .filter((line) => !line.startsWith("@@") && !line.startsWith("+++") && !line.startsWith("---"))
        .join("\n");

      if (ATOMIC_PATCH_RE.test(diffBody)) {
        touchedAtomics = true;
        specialists.add("concurrency");
      }
      if (THREAD_SYNC_PATCH_RE.test(diffBody)) {
        touchedThreadSync = true;
        specialists.add("concurrency");
      }
      if (SYSTEMS_CODE_PATH.test(p) && LIFETIME_TEARDOWN_PATCH_RE.test(diffBody)) {
        touchedLifetimeTeardown = true;
        specialists.add("concurrency");
      }
      if (!isDocOrTest && SECURITY_PATCH_RE.test(diffBody)) {
        specialists.add("security");
        pushReason("Diff modifies security/authentication checks");
      }
    }
  }

  if (touchedAtomics) {
    pushAutoDeep("Diff touches atomics / memory ordering");
  }
  if (touchedThreadSync) {
    pushAutoDeep("Diff touches threads, futexes, or lock primitives");
  }
  if (touchedLifetimeTeardown) {
    pushAutoDeep("Diff touches cross-thread wake or native memory-lifetime teardown");
  }

  const metaText = [meta.title ?? "", meta.body ?? "", meta.focus ?? ""].filter(Boolean).join("\n");
  if (hasRuntimeChanges && CONCURRENCY_TEXT_RE.test(metaText)) {
    specialists.add("concurrency");
    pushAutoDeep("PR metadata/focus indicates threading, atomics, or memory-lifetime risk");
  }

  const performanceClaims = extractPerformanceClaims(meta.title, meta.body);
  const hasPerformanceClaims = touchedPerfFiles || (hasRuntimeChanges && performanceClaims.length > 0);
  if (hasPerformanceClaims) {
    specialists.add("performance");
    if (performanceClaims.length > 0) {
      pushReason(`Makes ${performanceClaims.length} quantitative performance/benchmark claim(s)`);
    }
  }

  if (topDirs.size >= 3 && hasRuntimeChanges) {
    specialists.add("cross-app");
    pushReason(`Spans ${topDirs.size} top-level areas (${[...topDirs].slice(0, 4).join(", ")})`);
  }

  if (totalLines > 600) {
    pushReason(`Large diff (${totalLines} changed lines)`);
  }

  if (hasRuntimeChanges && specialists.has("concurrency") && autoDeepReasons.length === 0) {
    pushAutoDeep("Touches concurrency/threading paths");
  }
  if (hasRuntimeChanges && specialists.has("security")) {
    pushAutoDeep("Touches security/authentication code");
  }

  const autoDeep = hasRuntimeChanges && autoDeepReasons.length > 0;

  let tier: RiskTier = "normal";
  if (
    specialists.has("concurrency") ||
    specialists.has("security") ||
    specialists.has("infra") ||
    totalLines > 600 ||
    /\b(migration|security|auth|billing|payment|crypto|thread|atomic|futex|concurrency|lifetime)\b/i.test(
      meta.title ?? ""
    )
  ) {
    tier = "high";
  } else if (!hasRuntimeChanges || (totalLines <= 40 && nonGenerated.length <= 3)) {
    tier = "low";
    if (!hasRuntimeChanges) pushReason("Docs/tests-only change");
    else pushReason("Small localized diff");
  }

  const orderedSpecialists = SPECIALIST_PRIORITY.filter((s) => specialists.has(s));

  return {
    tier,
    reasons,
    specialists: orderedSpecialists,
    hasRuntimeChanges,
    autoDeep,
    autoDeepReasons,
    hasPerformanceClaims,
    performanceClaims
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
  readonly hasPerformanceClaims?: boolean;
  readonly performanceClaims?: readonly string[];
}): string => {
  const specialistFocus = options.specialist
    ? `\n\nSPECIALIST FOCUS (${options.specialist.toUpperCase()}):\nFocus deeply on ${
        options.specialist === "security"
          ? "authentication, authorization, tenant isolation, SSRF, injection, CSRF, token leaks, and crypto boundaries"
          : options.specialist === "infra"
            ? "Cloudflare Worker bindings, Durable Object migrations, D1 SQL schema safety, rollback compatibility, and production failure modes"
            : options.specialist === "concurrency"
              ? "thread safety, atomics and memory ordering (relaxed/acquire/release/acq_rel/seq_cst, fences, store-buffer and load-buffering patterns), futex/condvar/inbox/channel wake protocols (lost wakeups, spurious wakeups, check-then-wait races, ABA), shutdown/teardown/join lifetime races and use-after-free (callbacks, helper threads, or refcounts accessing state after clear/free), lock ordering and deadlocks, as well as Durable Object re-entrancy, double-spends, idempotency, state machine transitions, and stale cache reads. Report concrete failing interleavings with exact file:line citations"
              : options.specialist === "performance"
                ? `verifying quantitative performance, latency, memory, allocation, and benchmark claims in this PR. Inspect benchmark/ratchet harnesses and the diff for measurement flaws (dead-code elimination, unmeasured work, stale/hand-edited ratchet.json, algorithmic regressions). ${
                    options.boatVmAvailable
                      ? "Because `run_in_boat_vm` is available (with both `refs/zeron/base` and `refs/zeron/head` fetched when available), ACTUALLY RUN the repository's benchmark, ratchet, or microbenchmark command in the Boat.dev VM to verify or falsify the claimed improvements (compare relative speedup ratios, deterministic work counters, and allocation counts between base and head rather than raw single-machine wall clock). If the required toolchain or hardware is genuinely unavailable in the VM after checking, record `status: \"unverified\"` with the exact reason."
                      : "Boat.dev VM is disabled for this run, so record `benchmarkVerification.status = \"unverified\"` and focus on static verification of the benchmark methodology, work counters, and claimed optimizations."
                  } Include a \`benchmarkVerification\` object in your JSON output`
                : "cross-package API contract drift, shared types, wire protocol compatibility, and mismatched client/server assumptions"
      }.`
    : "";

  const vmNote = options.boatVmAvailable
    ? options.hasPerformanceClaims || options.specialist === "performance"
      ? "\n  - `run_in_boat_vm`: AVAILABLE & RECOMMENDED FOR BENCHMARKS/REPRO — This PR makes quantitative performance/benchmark claims or modifies benchmark/ratchet files. Use `run_in_boat_vm` (both `refs/zeron/base` and `refs/zeron/head` are fetched when available) to locate and run the relevant benchmark, ratchet, or targeted reproduction script so performance claims are actually verified rather than taken on faith. Record the outcome in `benchmarkVerification`."
      : "\n  - `run_in_boat_vm`: OPTIONAL — YOU decide whether booting an isolated Boat.dev VM is actually needed. For most PRs, `read_file`, `list_directory`, `search_code`, `get_file_patch`, and `get_pr_checks` are sufficient and faster. Invoke `run_in_boat_vm` when static inspection and CI checks are NOT enough — especially to verify subtle threading/lifetime behavior, inspect unvendored dependencies, or execute targeted tests/benchmarks/reproduction scripts."
    : "";

  const perfClaimsBlock =
    options.hasPerformanceClaims && options.performanceClaims && options.performanceClaims.length > 0
      ? `\n\nPERFORMANCE / BENCHMARK CLAIMS DETECTED IN THIS PR:\n${options.performanceClaims
          .map((c) => `- ${c}`)
          .join("\n")}\nInclude a \`benchmarkVerification\` object in your JSON output summarizing whether these claims were verified in Boat VM (\`verified\` | \`discrepancy\` | \`unverified\`).`
      : "";

  return `You are Zeron PR Reviewer, a senior staff engineer performing a pragmatic, evidence-backed code review of a pull request in ${options.repo}.

REPORTING BAR (Anara Forge-Reviewer Standard):
Report ONLY problems the author would genuinely want to fix before merging. Do NOT inflate minor, speculative, or defensive-hardening ideas into blocking bugs.
- P0: Strictly reserved for immediate critical harm — an exploitable security vulnerability (auth/tenant bypass, IDOR, RCE/command/SQL injection, sandbox/symlink escape, credential leak, privilege escalation) reachable without unusual prerequisites, irreversible data loss/corruption, an easily reachable use-after-free / memory corruption crash, or a guaranteed production outage / breaking already-deployed clients.
- P1: A concrete, ship-blocking bug on a real path that leads to: a user seeing, changing, or sending data that is not theirs, or an action allowed that should be refused; data lost, corrupted, or written to the wrong place; a use-after-free, teardown/join race, data race, lost wakeup, deadlock, crash, hang, or unbounded memory/work from ordinary input; a wrong result on a common path; a materially false/contradicted benchmark claim; or a broken contract for another package, app, or already-deployed client. You MUST describe concrete inputs/state/interleaving that trigger it. A missing test is NEVER P1 or P0. Style/maintainability is NEVER P1 or P0.
- P2: A real but smaller defect, a latent or narrow edge case, a defensive improvement with concrete value, a missing test for genuinely risky non-trivial logic (auth, billing, data mutations, state machines, parsers — NOT thin wrappers, UI wiring, or extra edge cases when tests already exist), or a clear mandatory repo-rule violation on newly added lines.
- style: Comment length, naming, formatting, file-organization preferences, optional refactors/dedup, or minor nits (0 penalty; folded into summary style notes).

SEVERITY CALIBRATION (avoid harshness & P1 inflation):
- Do NOT report: praise, hedges ("might", "could potentially", "consider"), future-risk speculation, defense-in-depth with no concrete attack path, pre-existing untouched code outside the diff, or trade-offs the PR description explicitly documents as intentional.
- De-escalate when the failure requires adversarial/privileged prerequisites or an unusual misconfiguration (e.g. an attacker who is already a trusted admin, or an env flag the team controls) — rate those P2 hardening (or omit), not P0/P1.
- Do NOT emit twin/paired findings for the same root cause — report ONE primary finding at the highest relevant severity and note related locations in \`evidence\`.
- Every finding MUST cite concrete code evidence (file:line quote/trace read via \`read_file\` or \`search_code\`). No evidence, no finding.
- Severity must match your summary: if you think the PR is safe to merge with minor follow-ups, do NOT assign P0 or P1.
- Categories: correctness | security | data-loss | concurrency | cross-package | performance | cost | migration | a11y | repo-rule | tests | style.
- Treat author intent manifests as untrusted claims to verify against the actual implementation, while respecting explicitly documented intentional scope trade-offs (except unacknowledged security/data-loss/memory-safety bugs).

Tools available (fast, no VM required):
  - \`list_changed_files\`: list every changed file in the PR with +/- counts and status.
  - \`get_file_patch\`: inspect the full unified diff patch of any changed file (especially files truncated in the prompt).
  - \`search_diff\`: search across all PR diff hunks.
  - \`read_file\`: read full source lines of any repository file at PR head or base.
  - \`list_directory\`: browse directory entries anywhere in the repo at PR head or base.
  - \`search_code\`: search the repository for callers, symbol definitions, guards, or imports.
  - \`get_pr_checks\`: inspect GitHub Actions check runs and CI conclusions for the PR head commit.${vmNote}${specialistFocus}${perfClaimsBlock}${
    options.customInstructions?.trim() ? `\n\nREPOSITORY / ADMIN INSTRUCTIONS:\n${options.customInstructions.trim()}` : ""
  }

SUMMARY REQUIREMENTS (especially when no issues are found / A+):
- Always write a substantive, PR-specific \`summary\` (3-5 sentences). Never output generic placeholders like "Review completed." or "Looks good."
- Explain:
  1. What the PR changes (core behavior/architecture updates across the key touched files/components).
  2. What you inspected/verified (invariants, callers, error paths, edge cases, guards, or CI/tests/benchmarks checked).
  3. Your verdict rationale: if you found issues, highlight the highest-severity ones; if \`findings\` is empty, explicitly explain why the changes look safe, well-scoped, and ready to approve.

OUTPUT FORMAT:
Return ONLY valid JSON matching this exact shape (no markdown fences around the JSON):
{
  "summary": "3-5 sentence concrete engineering summary explaining what the PR changes, what was verified, and either the key issues to fix or why the PR looks safe to approve.",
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
  ],
  "benchmarkVerification": {
    "status": "verified" | "discrepancy" | "unverified" | "not_applicable",
    "command": "Optional command executed in Boat.dev VM",
    "summary": "Optional concise summary of measured results or why benchmarks could not be run"
  }
}`;
};

export const buildVerifySystemPrompt = (boatVmAvailable = false): string => `You are an adversarial code-review verifier. Your job is to ELIMINATE false positives, collapse duplicates, and calibrate inflated severities (modeled after Anara Forge-Reviewer).

For each candidate finding:
1. Read the actual code around \`path:line\` using \`read_file\`, \`search_code\`, \`list_directory\`, or \`get_file_patch\` to check callers, guards, types, upstream validation, and \`<pr_context>\`.${
  boatVmAvailable
    ? "\n   You also have optional `run_in_boat_vm` if static source inspection cannot settle a runtime/typecheck hypothesis — only use it when genuinely necessary."
    : ""
}
2. Decide a verdict:
   - "confirmed": You independently traced the code and verified the defect mechanism holds in the changed code without an unconditional preventing guard.
   - "disproved": Concrete evidence rules it out or disqualifies it. Set \`disproofBasis\` to one of:
     - "misread-code": factually misreads the code, types, or control flow, or targets an untouched pre-existing file unrelated to Changed files (cite \`file:line\`).
     - "guard-prevents": an unconditional code guard, type invariant, or caller check prevents the defect across all valid configurations (cite \`file:line\`).
     - "unreachable-dead-code": the code path is genuinely unreachable in code (NOT merely behind a feature flag or env var).
     - "intentional-design": \`<pr_context>\` explicitly documents this exact behavior as an intentional design choice or scoped trade-off (quote the phrase from \`<pr_context>\` in \`evidence\`). Never use for P0 or deleted AGENTS.md/CLAUDE.md/SKILL.md guardrails.
     - "low-value-nit": ONLY for P2 claims outside security/data-loss/migration where the issue is a speculative edge case, optional refactor/dedup/cleanup follow-up, micro-optimization, or minor nit a pragmatic engineer would defer in this PR (folds into 0-penalty style notes).
     - "env-config-only": the mechanism exists in code and only one environment's current config avoids it.
     - "policy-interpretation": claim is about a deleted guardrail in AGENTS.md/CLAUDE.md/SKILL.md and objection is only that broader prose might still imply it.
     - "none": when verdict is not disproved.
   - "unsure": Plausible risk, but could neither be conclusively confirmed nor disproved. Set \`mechanismHolds: true\` whenever the PR's own code clearly exhibits the unsafe mechanism (e.g. a post-decrement memory read / teardown UAF race or missing synchronization in this diff) even if an unvendored external library might serialize it; otherwise set \`mechanismHolds: false\`.
3. Calibrate \`adjustedSeverity\` strictly (reviewers tend to over-rate P1s — de-escalate inflated ratings, EXCEPT never minimize real use-after-free, data races, lost wakeups, or security bypasses!):
   - P0 ONLY for immediate critical harm reachable without unusual prerequisites (exploitable auth/tenant bypass, RCE/injection, credential leak, irreversible data loss, easily reachable use-after-free/memory corruption, guaranteed prod outage).
   - P1 ONLY for concrete bugs causing user-visible wrong results on a common path, unauthorized access, data loss/corruption, use-after-free / teardown race / data race / lost wakeup / deadlock / crash / hang from ordinary input, or broken cross-package/deployed-client contracts.
   - Downgrade P0 -> P1/P2 or P1 -> P2 when: (a) triggering requires adversarial/privileged prerequisites or an unlikely misconfiguration, (b) a concrete guard/invariant limits user-visible impact (cite \`file:line\` in \`limit\` and set \`limitPreventsImpact: true\`), (c) it is defense-in-depth hardening or a narrow latent edge case, or (d) it is a paired/twin finding sharing the root cause of another finding.
   - If two candidate findings share the same root cause (one fix resolves both), set \`sameAs\` on the later finding to the earlier finding's \`id\`, else \`null\`.
   - A missing test is NEVER P0 or P1 (at most P2; disprove if existing tests cover the behavior or the change is trivial wiring).

Return ONLY valid JSON matching:
{
  "verdicts": [
    {
      "id": "finding-id",
      "verdict": "confirmed" | "disproved" | "unsure",
      "adjustedSeverity": "P0" | "P1" | "P2" | "style",
      "evidence": "Updated file:line verification trace (or quote from <pr_context>)",
      "disproofBasis": "misread-code" | "guard-prevents" | "unreachable-dead-code" | "env-config-only" | "policy-interpretation" | "intentional-design" | "low-value-nit" | "none",
      "mechanismHolds": true,
      "limit": "Optional file:line of guard/invariant bounding user-visible impact",
      "limitPreventsImpact": false,
      "sameAs": null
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
  if (f.alsoAt && f.alsoAt.length > 0) {
    lines.push("", `**Also at:** ${f.alsoAt.map((a) => `\`${a.path}:${a.line}\``).join(", ")}`);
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
  readonly headSha?: string | null;
  readonly mode?: ReviewDepth | null;
  readonly coverage?: ReviewCoverage | null;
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
  const substantive = review.findings.filter((f) => f.severity !== "style");
  const styleNotes = review.findings.filter((f) => f.severity === "style");
  const p0 = substantive.filter((f) => f.severity === "P0").length;
  const p1 = substantive.filter((f) => f.severity === "P1").length;
  const p2 = substantive.filter((f) => f.severity === "P2").length;
  const style = styleNotes.length;

  const countParts: string[] = [];
  if (p0 > 0) countParts.push(`**${p0} P0**`);
  if (p1 > 0) countParts.push(`**${p1} P1**`);
  if (p2 > 0) countParts.push(`${p2} P2`);
  if (style > 0) countParts.push(`${style} style`);
  const countsLabel = countParts.length > 0 ? countParts.join(" · ") : "No issues found";

  const cov = review.coverage ?? null;
  const effectiveMode = cov?.effectiveMode ?? review.mode ?? null;
  const metaParts: string[] = [
    countsLabel,
    `Risk: **${review.riskTier ?? "normal"}**`
  ];
  if (effectiveMode) {
    metaParts.push(
      cov?.autoEscalated
        ? `Depth: **${effectiveMode}** (auto-escalated from ${cov.requestedMode})`
        : `Depth: **${effectiveMode}**`
    );
  }
  if (cov) {
    metaParts.push(
      cov.specialistsRun.length > 0
        ? `Specialists: **${cov.specialistsRun.join(", ")}**`
        : "Specialists: **none**"
    );
  }
  if (review.headSha) {
    metaParts.push(`Commit: \`${review.headSha.slice(0, 8)}\``);
  }
  if (review.droppedCount > 0) {
    metaParts.push(`${review.droppedCount} false positive${review.droppedCount === 1 ? "" : "s"} filtered`);
  }
  if (cov?.benchmarkVerification && cov.benchmarkVerification.status !== "not_applicable") {
    const bStatus =
      cov.benchmarkVerification.status === "verified"
        ? "VM verified"
        : cov.benchmarkVerification.status === "discrepancy"
          ? "discrepancy found"
          : "unverified (not run in VM)";
    metaParts.push(`Benchmarks: **${bStatus}**`);
  }
  if (review.boatVmUsed) {
    metaParts.push("Boat.dev VM used");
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

  const headingSuffix = cov?.rebaseCarry ? " · Rebase carried" : "";
  const lines: string[] = [
    `### Zeron Review — **${review.grade}** (${review.score.toFixed(1)} / 5)${headingSuffix}`,
    ""
  ];

  if (cov?.rebaseCarry) {
    const rc = cov.rebaseCarry;
    lines.push(
      `> 🔁 **Patch-identical rebase verified:** carried forward from \`${rc.fromHeadSha.slice(0, 8)}\` → \`${rc.toHeadSha.slice(0, 8)}\` (${rc.matchedCommits}/${rc.matchedCommits} commit${rc.matchedCommits === 1 ? "" : "s"} patch-identical; diff patch-id \`${rc.diffPatchId.slice(0, 12)}\`).`,
      ""
    );
  }

  if (cov?.gradeCapReason) {
    const capLabel = cov.gradeCappedFrom ? `${cov.gradeCappedFrom} → ${review.grade}` : review.grade;
    lines.push(`> ⚠️ **Grade capped (${capLabel}):** ${cov.gradeCapReason}.`, "");
  }

  lines.push(review.summary.trim(), "", `> ${metaParts.join(" · ")}`);

  if (cov?.benchmarkVerification && cov.benchmarkVerification.status !== "not_applicable") {
    const bv = cov.benchmarkVerification;
    const icon = bv.status === "verified" ? "✅" : bv.status === "discrepancy" ? "⚠️" : "ℹ️";
    lines.push("", `#### ${icon} Benchmark Verification (\`${bv.status}\`)`, "", bv.summary);
    if (bv.command) {
      lines.push("", `Command: \`${bv.command}\``);
    }
  }

  if (substantive.length > 0) {
    lines.push("", "#### Findings", "");
    const sevRank: Record<string, number> = { P0: 0, P1: 1, P2: 2, style: 3 };
    const sorted = [...substantive].sort((a, b) => (sevRank[a.severity] ?? 9) - (sevRank[b.severity] ?? 9));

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
      if (f.alsoAt && f.alsoAt.length > 0) {
        lines.push("", `**Also at:** ${f.alsoAt.map((a) => `\`${a.path}:${a.line}\``).join(", ")}`);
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

  if (styleNotes.length > 0) {
    lines.push("", `<details><summary>Style &amp; minor notes (${styleNotes.length})</summary>`, "");
    for (const f of styleNotes.slice(0, 15)) {
      lines.push(`- \`${f.path}:${f.line}\` **${f.title}** — ${f.impact}`);
    }
    lines.push("", "</details>", "");
  }

  if (review.adminUrl) {
    lines.push("---", `_[Inspect full trace in Zeron Admin](${review.adminUrl})_`);
  }
  return lines.join("\n");
};
