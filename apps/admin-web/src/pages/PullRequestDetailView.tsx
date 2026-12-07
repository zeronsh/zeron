import {
  createEffect,
  createMemo,
  createSignal,
  Errored,
  For,
  Show,
} from "solid-js";
import {
  ApiError,
  cancelPrReviewRun,
  carryPrReviewRebaseApi,
  fetchPrReviewRun,
  fetchPullRequestDetail,
  fetchPullRequestFiles,
  postPrCommentApi,
  submitPrGithubReviewApi,
  triggerPrReviewApi,
} from "../api";
import { MarkdownBody } from "../components/MarkdownBody";
import {
  formatExactCount,
  formatRelativeTime,
  formatTokens,
  formatUsd,
  formatUtcTimestamp,
} from "../format";
import {
  AlertCircleIcon,
  CheckCircleIcon,
  ChevronLeftIcon,
  ChevronRightIcon,
  CopyIcon,
  ExternalLinkIcon,
  GitHubIcon,
  MenuIcon,
  PlusIcon,
  RefreshIcon,
  SendIcon,
  SettingsIcon,
  SparklesIcon,
  StopIcon,
  TerminalIcon,
} from "../icons";
import type {
  AdminGithubAccountItem,
  PrComment,
  PrFileSummary,
  PrReviewRun,
  PullRequestDetailResponse,
  ReviewFinding,
} from "../types";
import { gradeToneClass } from "./PullRequestsPage";

interface PullRequestDetailViewProps {
  owner: string;
  repo: string;
  prNumber: number;
  onBack: () => void;
  onOpenContributor?: (login: string) => void;
  onOpenChatGptSettings: () => void;
  onOpenGithubSettings: () => void;
  onOpenMobileNav: () => void;
  onNotify: (kind: "default" | "success" | "error", title: string, description?: string) => void;
}

type DetailTab = "activity" | "diff";

interface ParsedDiffLine {
  kind: "hunk" | "add" | "del" | "ctx";
  text: string;
  oldLine: number | null;
  newLine: number | null;
}

type TimelineItem =
  | { kind: "comment"; id: string; ts: number; comment: PrComment }
  | { kind: "review"; id: string; ts: number; review: PrReviewRun };

const SEVERITY_ORDER: Record<string, number> = { P0: 0, P1: 1, P2: 2, style: 3 };

function parsePatchLines(patch: string | undefined): ParsedDiffLine[] {
  if (!patch) return [];
  const raw = patch.split("\n");
  const out: ParsedDiffLine[] = [];
  let oldNum = 0;
  let newNum = 0;
  for (const line of raw) {
    const hunk = /^@@ -(\d+)(?:,\d+)? \+(\d+)(?:,\d+)? @@/.exec(line);
    if (hunk) {
      oldNum = Number(hunk[1]);
      newNum = Number(hunk[2]);
      out.push({ kind: "hunk", text: line, oldLine: null, newLine: null });
      continue;
    }
    if (line.startsWith("+") && !line.startsWith("+++")) {
      out.push({ kind: "add", text: line, oldLine: null, newLine: newNum++ });
    } else if (line.startsWith("-") && !line.startsWith("---")) {
      out.push({ kind: "del", text: line, oldLine: oldNum++, newLine: null });
    } else {
      out.push({ kind: "ctx", text: line, oldLine: oldNum++, newLine: newNum++ });
    }
  }
  return out;
}

function formatStepDelta(ts: number, baseTs: number): string {
  const diffSec = Math.max(0, (ts - baseTs) / 1000);
  if (diffSec < 60) return `+${diffSec.toFixed(1)}s`;
  const mins = Math.floor(diffSec / 60);
  const secs = Math.floor(diffSec % 60);
  return `+${mins}m${secs.toString().padStart(2, "0")}s`;
}

function formatReviewStateLabel(state: string): { label: string; tone: string } {
  switch (state.toUpperCase()) {
    case "APPROVED":
      return { label: "Approved", tone: "approved" };
    case "CHANGES_REQUESTED":
      return { label: "Requested changes", tone: "changes" };
    case "DISMISSED":
      return { label: "Dismissed", tone: "muted" };
    default:
      return { label: "Reviewed", tone: "muted" };
  }
}

function formatInlineFindingBody(finding: ReviewFinding): string {
  const parts = [
    `**[${finding.severity}] ${finding.title}** (\`${finding.category}\`${finding.verified ? " · verified" : ""})`,
    "",
    finding.impact,
    "",
    `**Fix:** ${finding.fix}`,
  ];
  if (finding.suggestion) {
    parts.push("", "```suggestion", finding.suggestion, "```");
  }
  if (finding.scenario || finding.evidence) {
    parts.push("", "<details><summary>Details & evidence</summary>", "");
    if (finding.scenario) parts.push(`**Scenario:** ${finding.scenario}`);
    if (finding.evidence) parts.push(`**Evidence:** ${finding.evidence}`);
    parts.push("", "</details>");
  }
  return parts.join("\n");
}

function AvatarBadge(props: { src?: string | null; name: string }) {
  const initial = () => (props.name.replace(/^@/, "").slice(0, 1) || "?").toUpperCase();
  return (
    <Show
      when={props.src}
      fallback={<span class="pr-avatar-fallback">{initial()}</span>}
    >
      {(src) => <img src={src()} alt="" class="pr-feed-avatar" />}
    </Show>
  );
}

interface FindingRowProps {
  finding: ReviewFinding;
  posting: boolean;
  onJumpToFile: (path: string) => void;
  onPostInline: (finding: ReviewFinding) => void;
}

function FindingRow(props: FindingRowProps) {
  const [expanded, setExpanded] = createSignal(false);
  const hasDetails = () =>
    Boolean(
      props.finding.scenario?.trim() ||
        props.finding.evidence?.trim() ||
        props.finding.reproOutput?.trim() ||
        (props.finding.alsoAt && props.finding.alsoAt.length > 0),
    );

  return (
    <div class={`pr-finding-row severity-${props.finding.severity.toLowerCase()}`}>
      <div class="pr-finding-head">
        <div class="pr-finding-head-left">
          <span class={`sev-pill sev-${props.finding.severity.toLowerCase()}`}>
            {props.finding.severity}
          </span>
          <span class="pr-finding-title">{props.finding.title}</span>
          <Show when={props.finding.verified}>
            <span class="pr-verified-chip">verified</span>
          </Show>
        </div>

        <div class="pr-finding-head-right">
          <button
            type="button"
            class="pr-file-jump mono"
            title={`View ${props.finding.path} at line ${props.finding.line}`}
            onClick={() => props.onJumpToFile(props.finding.path)}
          >
            {props.finding.path}:{props.finding.line}
          </button>

          <button
            type="button"
            class="btn btn-ghost btn-xs pr-finding-inline-btn"
            disabled={props.posting}
            title="Post as inline GitHub comment"
            onClick={() => props.onPostInline(props.finding)}
          >
            <SendIcon size={11} />
            <span>{props.posting ? "Posting…" : "Post inline"}</span>
          </button>
        </div>
      </div>

      <div class="pr-finding-body">
        <MarkdownBody text={props.finding.impact} compact />

        <Show when={props.finding.fix?.trim()}>
          <div class="pr-finding-fix">
            <span class="pr-finding-fix-label">Fix</span>
            <div class="pr-finding-fix-copy">
              <MarkdownBody text={props.finding.fix} compact />
            </div>
          </div>
        </Show>

        <Show when={props.finding.suggestion?.trim()}>
          <MarkdownBody
            text={`\`\`\`suggestion\n${props.finding.suggestion}\n\`\`\``}
            compact
          />
        </Show>

        <Show when={hasDetails()}>
          <div class="pr-finding-details-wrap">
            <button
              type="button"
              class="pr-subtle-toggle"
              aria-expanded={expanded() ? "true" : "false"}
              onClick={() => setExpanded((v) => !v)}
            >
              <ChevronRightIcon size={11} class={expanded() ? "rot-90" : undefined} />
              <span>Details &amp; evidence</span>
            </button>

            <Show when={expanded()}>
              <dl class="finding-kv">
                <Show when={props.finding.scenario?.trim()}>
                  <div class="finding-kv-row">
                    <dt>Scenario</dt>
                    <dd>
                      <MarkdownBody text={props.finding.scenario} compact />
                    </dd>
                  </div>
                </Show>
                <Show when={props.finding.evidence?.trim()}>
                  <div class="finding-kv-row">
                    <dt>Evidence</dt>
                    <dd>
                      <MarkdownBody text={props.finding.evidence} compact />
                    </dd>
                  </div>
                </Show>
                <Show when={props.finding.alsoAt && props.finding.alsoAt.length > 0}>
                  <div class="finding-kv-row">
                    <dt>Also at</dt>
                    <dd class="row-gap">
                      <For each={props.finding.alsoAt ?? []}>
                        {(loc) => (
                          <button
                            type="button"
                            class="pr-file-jump mono"
                            onClick={() => props.onJumpToFile(loc.path)}
                          >
                            {loc.path}:{loc.line}
                          </button>
                        )}
                      </For>
                    </dd>
                  </div>
                </Show>
                <Show when={props.finding.reproOutput?.trim()}>
                  <div class="finding-kv-row">
                    <dt>VM output</dt>
                    <dd>
                      <pre class="vm-log-output mono">{props.finding.reproOutput}</pre>
                    </dd>
                  </div>
                </Show>
              </dl>
            </Show>
          </div>
        </Show>
      </div>
    </div>
  );
}

interface AiReviewCardProps {
  run: PrReviewRun;
  prHtmlUrl: string;
  postingFindingId: string | null;
  publishingId: string | null;
  onJumpToFile: (path: string) => void;
  onPostInline: (finding: ReviewFinding) => void;
  onPublishToGithub: (run: PrReviewRun) => void;
  onCancel: (reviewId: string) => void;
  onRetry: () => void;
}

function AiReviewCard(props: AiReviewCardProps) {
  const isActive = () => props.run.status === "queued" || props.run.status === "running";
  const isFailed = () => props.run.status === "failed" || props.run.status === "canceled";

  const findings = () => props.run.findings ?? [];
  const steps = () => props.run.steps ?? [];
  const boatLogs = () => props.run.boatLogs ?? [];
  const droppedFindings = () => props.run.droppedFindings ?? [];
  const resolvedItems = () => props.run.resolved ?? [];

  const usage = () => props.run.usage;
  const hasUsage = () => {
    const u = usage();
    return Boolean(u && (u.totalTokens > 0 || u.estimatedCostUsd > 0 || u.llmCalls > 0));
  };
  const cacheHitPct = () => {
    const u = usage();
    if (!u || u.inputTokens <= 0) return 0;
    return Math.min(100, Math.round((u.cachedInputTokens / u.inputTokens) * 100));
  };

  // Trace opens automatically while actively running, stays collapsed on completed runs
  const [traceOverride, setTraceOverride] = createSignal<boolean | null>(null);
  const [vmOverride, setVmOverride] = createSignal<boolean | null>(null);
  const [showDropped, setShowDropped] = createSignal(false);
  const [showUsage, setShowUsage] = createSignal(false);
  const [expandedLogs, setExpandedLogs] = createSignal<Record<number, boolean>>({});
  const [copiedLogIdx, setCopiedLogIdx] = createSignal<number | null>(null);

  const showTrace = () => {
    const o = traceOverride();
    return o !== null ? o : isActive();
  };
  const showVmLogs = () => {
    const o = vmOverride();
    return o !== null ? o : isActive() && boatLogs().length > 0;
  };

  const sortedFindings = createMemo(() =>
    [...findings()].sort(
      (a, b) => (SEVERITY_ORDER[a.severity] ?? 9) - (SEVERITY_ORDER[b.severity] ?? 9),
    ),
  );

  const severityCounts = createMemo(() => {
    let p0 = 0;
    let p1 = 0;
    let p2 = 0;
    for (const f of findings()) {
      if (f.severity === "P0") p0++;
      else if (f.severity === "P1") p1++;
      else if (f.severity === "P2") p2++;
    }
    return { p0, p1, p2 };
  });

  const latestStep = () => {
    const list = steps();
    return list.length > 0 ? list[list.length - 1]! : null;
  };

  const baseStepTs = () => steps()[0]?.ts ?? props.run.startedAt ?? props.run.createdAt;

  const githubReviewUrl = () => {
    if (!props.run.postedReviewId || !props.prHtmlUrl) return null;
    return `${props.prHtmlUrl}#pullrequestreview-${props.run.postedReviewId}`;
  };

  const handleCopyLog = (idx: number, text: string) => {
    if (typeof navigator !== "undefined" && navigator.clipboard) {
      void navigator.clipboard.writeText(text).then(() => {
        setCopiedLogIdx(idx);
        setTimeout(() => {
          setCopiedLogIdx((cur) => (cur === idx ? null : cur));
        }, 1500);
      });
    }
  };

  return (
    <article
      id={`review-${props.run.id}`}
      class={{
        "pr-ai-card": true,
        "is-active": isActive(),
        "is-failed": isFailed(),
      }}
    >
      {/* Header */}
      <div class="pr-ai-card-head">
        <div class="pr-ai-card-head-left">
          <span class="pr-ai-badge-icon">
            <Show
              when={!isActive()}
              fallback={<RefreshIcon size={12} class="spin" />}
            >
              <SparklesIcon size={12} />
            </Show>
          </span>
          <span class="pr-ai-card-title">Zeron AI Review</span>

          <Show when={isActive()}>
            <span class="pr-live-stage mono">{props.run.stage}</span>
          </Show>

          <Show when={props.run.status === "completed" && props.run.grade}>
            {(grade) => (
              <span class={`grade-pill ${gradeToneClass(grade())}`}>
                <strong>{grade()}</strong>
                <Show when={props.run.score !== null}>
                  <span class="tabular">{props.run.score!.toFixed(1)}/5</span>
                </Show>
              </span>
            )}
          </Show>

          <Show when={props.run.status === "completed"}>
            <div class="pr-ai-sev-summary">
              <Show when={severityCounts().p0 > 0}>
                <span class="sev-pill sev-p0">{severityCounts().p0} P0</span>
              </Show>
              <Show when={severityCounts().p1 > 0}>
                <span class="sev-pill sev-p1">{severityCounts().p1} P1</span>
              </Show>
              <Show when={severityCounts().p2 > 0}>
                <span class="sev-pill sev-p2">{severityCounts().p2} P2</span>
              </Show>
              <Show when={findings().length === 0}>
                <span class="pr-clean-chip">
                  <CheckCircleIcon size={11} />
                  <span>No issues found</span>
                </span>
              </Show>
            </div>
          </Show>

          <Show when={isFailed()}>
            <span class="badge-danger">
              {props.run.status === "canceled" ? "Canceled" : "Failed"}
            </span>
          </Show>
        </div>

        <div class="pr-ai-card-head-right">
          <Show when={hasUsage()}>
            <button
              type="button"
              class={{ "pr-cost-pill": true, "pr-cost-pill-btn": true, active: showUsage() }}
              title={`Estimated cost ${formatUsd(usage()!.estimatedCostUsd)} · ${formatExactCount(usage()!.totalTokens)} total tokens (${usage()!.llmCalls} LLM ${usage()!.llmCalls === 1 ? "call" : "calls"}) — click for breakdown`}
              onClick={() => setShowUsage((v) => !v)}
            >
              <span class="tabular">{formatUsd(usage()!.estimatedCostUsd)}</span>
              <span class="pr-cost-sep" aria-hidden="true">·</span>
              <span class="tabular">{formatTokens(usage()!.totalTokens)}</span>
            </button>
          </Show>

          <Show when={isActive()}>
            <button
              type="button"
              class="btn btn-xs"
              onClick={() => props.onCancel(props.run.id)}
            >
              <StopIcon size={11} />
              <span>Cancel</span>
            </button>
          </Show>

          <Show when={isFailed()}>
            <button type="button" class="btn btn-xs" onClick={() => props.onRetry()}>
              <RefreshIcon size={11} />
              <span>Retry</span>
            </button>
          </Show>

          <Show when={props.run.status === "completed"}>
            <Show
              when={props.run.postedToGithubAt}
              fallback={
                <button
                  type="button"
                  class="btn btn-xs"
                  disabled={props.publishingId === props.run.id}
                  onClick={() => props.onPublishToGithub(props.run)}
                >
                  <GitHubIcon size={11} />
                  <span>
                    {props.publishingId === props.run.id ? "Posting…" : "Post to GitHub"}
                  </span>
                </button>
              }
            >
              <Show
                when={githubReviewUrl()}
                fallback={
                  <span class="pr-posted-pill">
                    <CheckCircleIcon size={11} />
                    <span>Posted to GitHub</span>
                  </span>
                }
              >
                {(url) => (
                  <a
                    href={url()}
                    target="_blank"
                    rel="noopener noreferrer"
                    class="pr-posted-pill pr-posted-pill-link"
                  >
                    <CheckCircleIcon size={11} />
                    <span>Posted to GitHub</span>
                    <ExternalLinkIcon size={10} />
                  </a>
                )}
              </Show>
            </Show>
          </Show>

          <span
            class="pr-feed-time tabular"
            title={formatUtcTimestamp(props.run.completedAt ?? props.run.createdAt)}
          >
            {formatRelativeTime(props.run.completedAt ?? props.run.createdAt)}
          </span>
        </div>
      </div>

      {/* Coverage Strip: always show depth, risk tier, specialist passes, benchmarks, and rebase provenance */}
      <Show when={props.run.status === "completed" || props.run.coverage}>
        {(() => {
          const cov = () => props.run.coverage ?? null;
          const effectiveMode = () => cov()?.effectiveMode ?? props.run.mode;
          const specialistsRun = () =>
            cov()?.specialistsRun ?? (props.run.specialists ?? []);
          const skippedSpecialists = () => cov()?.skippedSpecialists ?? [];
          const bench = () => {
            const b = cov()?.benchmarkVerification;
            return b && b.status !== "not_applicable" ? b : null;
          };
          const rebaseCarry = () => cov()?.rebaseCarry ?? null;
          const carriedSha = () =>
            rebaseCarry()?.fromHeadSha ?? props.run.carriedFromHeadSha ?? null;

          return (
            <div class="pr-coverage-strip">
              <span
                class={{
                  "pr-cov-pill": true,
                  "pr-cov-accent": effectiveMode() === "deep",
                  "pr-cov-warn": effectiveMode() === "quick",
                }}
                title={
                  cov()?.autoEscalated && cov()?.escalationReasons.length
                    ? `Auto-escalated from ${cov()!.requestedMode}: ${cov()!.escalationReasons.join("; ")}`
                    : `Review depth: ${effectiveMode()}`
                }
              >
                {effectiveMode()}
                {cov()?.autoEscalated ? " · auto" : ""}
              </span>

              <Show when={props.run.riskTier}>
                {(tier) => (
                  <span
                    class={{
                      "pr-cov-pill": true,
                      "pr-cov-warn": tier() === "high",
                    }}
                  >
                    risk: {tier()}
                  </span>
                )}
              </Show>

              <Show
                when={specialistsRun().length > 0}
                fallback={
                  <span
                    class="pr-cov-pill pr-cov-muted"
                    title="No specialist passes ran on this review"
                  >
                    no specialists
                  </span>
                }
              >
                <For each={specialistsRun()}>
                  {(spec) => (
                    <span class="pr-cov-pill pr-cov-ok">
                      specialist: {spec}
                    </span>
                  )}
                </For>
              </Show>

              <For each={skippedSpecialists()}>
                {(spec) => (
                  <span
                    class="pr-cov-pill pr-cov-warn"
                    title={`Triggered ${spec} specialist did not run`}
                  >
                    skipped: {spec}
                  </span>
                )}
              </For>

              <Show when={bench()}>
                {(b) => (
                  <span
                    class={{
                      "pr-cov-pill": true,
                      "pr-cov-ok": b().status === "verified",
                      "pr-cov-danger": b().status === "discrepancy",
                      "pr-cov-warn": b().status === "unverified",
                    }}
                    title={b().summary}
                  >
                    benchmarks:{" "}
                    {b().status === "verified"
                      ? "VM verified"
                      : b().status === "discrepancy"
                        ? "discrepancy"
                        : "unverified"}
                  </span>
                )}
              </Show>

              <Show when={carriedSha()}>
                {(fromSha) => (
                  <span
                    class="pr-cov-pill pr-cov-accent mono"
                    title={
                      rebaseCarry()
                        ? `Verified ${rebaseCarry()!.matchedCommits}/${rebaseCarry()!.matchedCommits} commit patches identical`
                        : `Carried forward from ${fromSha()}`
                    }
                  >
                    carried from {fromSha().slice(0, 8)}
                    {rebaseCarry() ? ` (${rebaseCarry()!.matchedCommits}/${rebaseCarry()!.matchedCommits})` : ""}
                  </span>
                )}
              </Show>
            </div>
          );
        })()}
      </Show>

      {/* Grade Cap Warning Banner */}
      <Show when={props.run.status === "completed" && props.run.coverage?.gradeCapReason}>
        <div class="pr-coverage-callout">
          <AlertCircleIcon size={12} />
          <span>
            <strong>
              Grade capped
              {props.run.coverage?.gradeCappedFrom && props.run.grade
                ? ` (${props.run.coverage.gradeCappedFrom} → ${props.run.grade})`
                : ""}
              :
            </strong>{" "}
            {props.run.coverage!.gradeCapReason}
          </span>
        </div>
      </Show>

      {/* Live progress message */}
      <Show when={isActive()}>
        <div class="pr-ai-live-body">
          <div class="pr-ai-live-msg">
            {latestStep()?.message ?? "Starting Durable Object review harness…"}
          </div>
          <Show when={latestStep()?.detail}>
            {(d) => <div class="pr-ai-live-detail mono">{d()}</div>}
          </Show>
        </div>
      </Show>

      {/* Error banner */}
      <Show when={isFailed() && props.run.errorMessage}>
        {(msg) => (
          <div class="pr-ai-error-body">
            <AlertCircleIcon size={13} />
            <span>{msg()}</span>
          </div>
        )}
      </Show>

      {/* Completed Summary & Findings */}
      <Show when={props.run.status === "completed"}>
        <div class="pr-ai-summary">
          <Show
            when={props.run.summary?.trim()}
            fallback={<p class="pr-muted-copy">Review completed with no summary.</p>}
          >
            {(sum) => <MarkdownBody text={sum()} />}
          </Show>

          <Show
            when={
              props.run.prImpact?.trim() &&
              props.run.prImpact.trim() !== props.run.summary?.trim()
            }
          >
            <div class="pr-ai-impact">
              <Show
                when={/^(low|medium|high|critical)$/i.test(props.run.prImpact!.trim())}
                fallback={<MarkdownBody text={props.run.prImpact!} compact />}
              >
                <span class="pr-muted-copy">
                  PR impact: <strong>{props.run.prImpact!.trim()}</strong>
                </span>
              </Show>
            </div>
          </Show>
          <Show
            when={
              props.run.coverage?.benchmarkVerification &&
              props.run.coverage.benchmarkVerification.status !== "not_applicable"
            }
          >
            {(() => {
              const bv = () => props.run.coverage!.benchmarkVerification!;
              return (
                <div class={`pr-bench-box is-${bv().status}`}>
                  <div class="pr-bench-head">
                    <strong>
                      Benchmark verification ·{" "}
                      {bv().status === "verified"
                        ? "VM verified"
                        : bv().status === "discrepancy"
                          ? "Discrepancy detected"
                          : "Unverified (not run in VM)"}
                    </strong>
                    <Show when={bv().command}>
                      {(cmd) => <code class="mono">{cmd()}</code>}
                    </Show>
                  </div>
                  <p class="pr-bench-summary">{bv().summary}</p>
                </div>
              );
            })()}
          </Show>
        </div>

        <Show when={sortedFindings().length > 0}>
          <div class="pr-findings-wrap">
            <For each={sortedFindings()}>
              {(finding) => (
                <FindingRow
                  finding={finding}
                  posting={props.postingFindingId === finding.id}
                  onJumpToFile={props.onJumpToFile}
                  onPostInline={props.onPostInline}
                />
              )}
            </For>
          </div>
        </Show>

        <Show when={resolvedItems().length > 0}>
          <div class="pr-resolved-wrap">
            <div class="pr-resolved-label">Resolved from previous review</div>
            <For each={resolvedItems()}>
              {(res) => (
                <div class="pr-resolved-item">
                  <span class="badge-success">{res.status}</span>
                  <strong>{res.title}</strong>
                  <span class="pr-resolved-note">{res.note}</span>
                </div>
              )}
            </For>
          </div>
        </Show>
      </Show>

      {/* Footer Metadata & Collapsible Drawers (Usage / Trace / VM Logs / Filtered) */}
      <Show
        when={
          hasUsage() ||
          steps().length > 0 ||
          boatLogs().length > 0 ||
          droppedFindings().length > 0
        }
      >
        <div class="pr-ai-card-foot">
          <div class="pr-ai-drawer-toggles">
            <Show when={hasUsage()}>
              <button
                type="button"
                class={{ "pr-drawer-chip": true, active: showUsage() }}
                onClick={() => setShowUsage((v) => !v)}
              >
                <ChevronRightIcon size={11} class={showUsage() ? "rot-90" : undefined} />
                <span class="tabular">
                  Tokens ({formatTokens(usage()!.totalTokens)} · {formatUsd(usage()!.estimatedCostUsd)})
                </span>
              </button>
            </Show>

            <Show when={steps().length > 0}>
              <button
                type="button"
                class={{ "pr-drawer-chip": true, active: showTrace() }}
                onClick={() => setTraceOverride(!showTrace())}
              >
                <ChevronRightIcon size={11} class={showTrace() ? "rot-90" : undefined} />
                <span>Trace ({steps().length})</span>
              </button>
            </Show>

            <Show when={boatLogs().length > 0}>
              <button
                type="button"
                class={{ "pr-drawer-chip": true, active: showVmLogs() }}
                onClick={() => setVmOverride(!showVmLogs())}
              >
                <TerminalIcon size={11} />
                <span>VM logs ({boatLogs().length})</span>
              </button>
            </Show>

            <Show when={droppedFindings().length > 0}>
              <button
                type="button"
                class={{ "pr-drawer-chip": true, active: showDropped() }}
                onClick={() => setShowDropped((v) => !v)}
              >
                <ChevronRightIcon size={11} class={showDropped() ? "rot-90" : undefined} />
                <span>Filtered ({droppedFindings().length})</span>
              </button>
            </Show>
          </div>

          <span class="pr-ai-model-meta mono">
            {props.run.model}
            {props.run.headSha ? ` · ${props.run.headSha.slice(0, 7)}` : ""}
          </span>
        </div>

        {/* Token Usage & Cost Breakdown Drawer */}
        <Show when={showUsage() && hasUsage()}>
          {(() => {
            const u = () => usage()!;
            const uncachedInput = () => Math.max(0, u().inputTokens - u().cachedInputTokens);
            return (
              <div class="pr-ai-drawer-panel pr-usage-panel">
                <div class="pr-usage-grid">
                  <div class="pr-usage-stat">
                    <span class="pr-usage-label">Estimated cost</span>
                    <span class="pr-usage-value mono tabular">
                      {formatUsd(u().estimatedCostUsd)}
                    </span>
                    <span class="pr-usage-sub">
                      {props.run.provider === "chatgpt" ? "API-equivalent rate" : "OpenAI API rate"}
                    </span>
                  </div>
                  <div class="pr-usage-stat">
                    <span class="pr-usage-label">Total tokens</span>
                    <span class="pr-usage-value mono tabular">
                      {formatExactCount(u().totalTokens)}
                    </span>
                    <span class="pr-usage-sub tabular">
                      {u().llmCalls} LLM {u().llmCalls === 1 ? "call" : "calls"}
                    </span>
                  </div>
                  <div class="pr-usage-stat">
                    <span class="pr-usage-label">Input tokens</span>
                    <span class="pr-usage-value mono tabular">
                      {formatExactCount(u().inputTokens)}
                    </span>
                    <span class="pr-usage-sub tabular">
                      {u().cachedInputTokens > 0
                        ? `${formatTokens(uncachedInput())} fresh · ${formatTokens(u().cachedInputTokens)} cached (${cacheHitPct()}%)`
                        : "0 cached"}
                    </span>
                  </div>
                  <div class="pr-usage-stat">
                    <span class="pr-usage-label">Output tokens</span>
                    <span class="pr-usage-value mono tabular">
                      {formatExactCount(u().outputTokens)}
                    </span>
                    <span class="pr-usage-sub tabular">
                      {u().reasoningTokens > 0
                        ? `incl. ${formatTokens(u().reasoningTokens)} reasoning`
                        : "completion"}
                    </span>
                  </div>
                </div>
              </div>
            );
          })()}
        </Show>

        {/* VM Logs Drawer (keyed={false} preserves DOM scroll position on live polls) */}
        <Show when={showVmLogs() && boatLogs().length > 0}>
          <div class="pr-ai-drawer-panel">
            <div class="vm-logs-stack">
              <For each={boatLogs()} keyed={false}>
                {(entry, idx) => {
                  const combinedOut = () =>
                    [entry().stdout, entry().stderr].filter(Boolean).join("\n").trim();
                  const isExpanded = () => Boolean(expandedLogs()[idx]);
                  return (
                    <div class="vm-terminal-block">
                      <div class="vm-terminal-bar">
                        <span class="vm-log-cmd mono" title={entry().command}>
                          $ {entry().command}
                        </span>
                        <div class="vm-terminal-actions">
                          <span
                            class={`badge-${entry().exitCode === 0 ? "success" : "danger"}`}
                          >
                            exit {entry().exitCode ?? "?"}
                          </span>
                          <span class="mono vm-log-dur tabular">
                            {Math.round(entry().durationMs)}ms
                          </span>
                          <Show when={combinedOut().length > 0}>
                            <button
                              type="button"
                              class="btn btn-ghost btn-xs"
                              onClick={() => handleCopyLog(idx, combinedOut())}
                            >
                              <CopyIcon size={11} />
                              <span>{copiedLogIdx() === idx ? "Copied" : "Copy"}</span>
                            </button>
                            <button
                              type="button"
                              class="btn btn-ghost btn-xs"
                              onClick={() =>
                                setExpandedLogs((prev) => ({
                                  ...prev,
                                  [idx]: !prev[idx],
                                }))
                              }
                            >
                              <span>{isExpanded() ? "Collapse" : "Expand"}</span>
                            </button>
                          </Show>
                        </div>
                      </div>
                      <Show when={entry().reason}>
                        <div class="vm-log-reason">{entry().reason}</div>
                      </Show>
                      <Show when={combinedOut().length > 0}>
                        <pre
                          class={{
                            "vm-log-output": true,
                            mono: true,
                            "is-expanded": isExpanded(),
                          }}
                          tabindex="0"
                        >
                          {combinedOut()}
                        </pre>
                      </Show>
                    </div>
                  );
                }}
              </For>
            </div>
          </div>
        </Show>

        {/* Filtered False Positives Drawer */}
        <Show when={showDropped() && droppedFindings().length > 0}>
          <div class="pr-ai-drawer-panel">
            <div class="pr-dropped-list">
              <For each={droppedFindings()}>
                {(df) => (
                  <div class="dropped-row">
                    <div class="row-gap">
                      <span class="badge-muted">{df.severity}</span>
                      <span class="mono">
                        {df.path}:{df.line}
                      </span>
                      <strong>{df.title}</strong>
                    </div>
                    <div class="dropped-reason">
                      Disproved ({df.disproofBasis}): {df.reason}
                    </div>
                  </div>
                )}
              </For>
            </div>
          </div>
        </Show>

        {/* Trace Drawer */}
        <Show when={showTrace() && steps().length > 0}>
          <div class="pr-ai-drawer-panel">
            <div class="step-trace-list">
              <For each={steps()} keyed={false}>
                {(step) => (
                  <div class="step-trace-row">
                    <span class="step-delta mono tabular">
                      {formatStepDelta(step().ts, baseStepTs())}
                    </span>
                    <span class={`step-stage-pill step-stage-${step().stage} mono`}>
                      {step().stage}
                    </span>
                    <div class="step-content">
                      <div class="step-msg">{step().message}</div>
                      <Show when={step().detail}>
                        <div class="step-detail mono">{step().detail}</div>
                      </Show>
                    </div>
                  </div>
                )}
              </For>
            </div>
          </div>
        </Show>
      </Show>
    </article>
  );
}

export function PullRequestDetailView(props: PullRequestDetailViewProps) {
  const [detail, setDetail] = createSignal<PullRequestDetailResponse | null>(null);
  const [loading, setLoading] = createSignal(true);
  const [syncing, setSyncing] = createSignal(false);
  const [error, setError] = createSignal<string | null>(null);
  const [tab, setTab] = createSignal<DetailTab>("activity");
  const [descExpanded, setDescExpanded] = createSignal(false);

  // Lazy Diff state (fetched only when Files changed tab is opened)
  const [diffFiles, setDiffFiles] = createSignal<PrFileSummary[]>([]);
  const [filesLoaded, setFilesLoaded] = createSignal(false);
  const [filesLoading, setFilesLoading] = createSignal(false);
  const [filesError, setFilesError] = createSignal<string | null>(null);

  // Actions state
  const [launching, setLaunching] = createSignal(false);
  const [carryingRebase, setCarryingRebase] = createSignal(false);
  const [publishingId, setPublishingId] = createSignal<string | null>(null);
  const [postingFindingId, setPostingFindingId] = createSignal<string | null>(null);
  const [postAs, setPostAs] = createSignal<"auto" | "user" | "bot">("auto");
  const [postGithubLogin, setPostGithubLogin] = createSignal<string | null>(null);

  // Diff viewer + inline line composer
  const [activeFile, setActiveFile] = createSignal<string | null>(null);
  const [inlineDraft, setInlineDraft] = createSignal<{
    path: string;
    line: number;
    side: "LEFT" | "RIGHT";
    body: string;
  } | null>(null);
  const [postingInline, setPostingInline] = createSignal(false);

  // Activity composer
  const [composerMode, setComposerMode] = createSignal<"write" | "preview">("write");
  const [commentBody, setCommentBody] = createSignal("");
  const [postingComment, setPostingComment] = createSignal(false);

  // Track which review runs have already toasted so we NEVER spam notifications
  const notifiedRunIds = new Set<string>();
  let detailReqSeq = 0;
  let filesReqSeq = 0;

  const [diffRevision, setDiffRevision] = createSignal<{
    headSha: string;
    baseSha: string;
  } | null>(null);

  const loadDiffFiles = async (force = false) => {
    if (!force && (filesLoaded() || filesLoading())) return;
    const seq = ++filesReqSeq;
    const currentPr = detail()?.pr;
    setFilesLoading(true);
    setFilesError(null);
    try {
      const res = await fetchPullRequestFiles(props.owner, props.repo, props.prNumber, {
        headSha: currentPr?.headSha || undefined,
        baseSha: currentPr?.baseSha || undefined,
      });
      if (seq !== filesReqSeq) return;
      setDiffFiles(res.files);
      setDiffRevision(
        res.headSha
          ? { headSha: res.headSha, baseSha: res.baseSha ?? currentPr?.baseSha ?? "" }
          : currentPr?.headSha
            ? { headSha: currentPr.headSha, baseSha: currentPr.baseSha }
            : null,
      );
      setFilesLoaded(true);
      if (res.files.length > 0 && !activeFile()) {
        setActiveFile(res.files[0]!.filename);
      }
    } catch (err) {
      if (seq !== filesReqSeq) return;
      if (err instanceof ApiError && err.status === 409) {
        // PR head/base moved since metadata loaded: refresh metadata + diff together atomically.
        await loadDetail(true, true);
        return;
      }
      setFilesError(err instanceof Error ? err.message : String(err));
    } finally {
      if (seq === filesReqSeq) {
        setFilesLoading(false);
      }
    }
  };

  const loadDetail = async (refresh = false, quiet = false) => {
    const seq = ++detailReqSeq;
    if (refresh) setSyncing(true);
    else if (!quiet) setLoading(true);
    if (!quiet) setError(null);
    try {
      const wantFilesNow = refresh && (tab() === "diff" || filesLoaded());
      const res = await fetchPullRequestDetail(props.owner, props.repo, props.prNumber, {
        refresh,
        files: wantFilesNow,
      });
      if (seq !== detailReqSeq) return;
      // Seed notifiedRunIds for any reviews already finished on initial load
      for (const r of res.reviews) {
        if (r.status === "completed" || r.status === "failed" || r.status === "canceled") {
          notifiedRunIds.add(r.id);
        }
      }
      setDetail(res);
      if (wantFilesNow) {
        setDiffFiles(res.files);
        setDiffRevision(
          res.pr.headSha ? { headSha: res.pr.headSha, baseSha: res.pr.baseSha } : null,
        );
        setFilesLoaded(true);
        if (res.files.length > 0 && !activeFile()) {
          setActiveFile(res.files[0]!.filename);
        }
      }
    } catch (err) {
      if (seq !== detailReqSeq) return;
      if (!quiet) {
        setError(err instanceof Error ? err.message : String(err));
      }
    } finally {
      if (seq === detailReqSeq) {
        if (!quiet) setLoading(false);
        setSyncing(false);
      }
    }
  };

  const prKey = createMemo(() => `${props.owner}/${props.repo}#${props.prNumber}`);

  createEffect(
    () => prKey(),
    () => {
      filesReqSeq++;
      setDetail(null);
      setDiffRevision(null);
      setTab("activity");
      setDescExpanded(false);
      setActiveFile(null);
      setInlineDraft(null);
      setDiffFiles([]);
      setFilesLoaded(false);
      setFilesLoading(false);
      setFilesError(null);
      notifiedRunIds.clear();
      void loadDetail(false);
    },
  );

  // Lazily fetch diff files only when user switches to Files changed tab
  const diffLoadTrigger = createMemo(() =>
    tab() === "diff" && !filesLoaded() && !filesError() ? prKey() : null,
  );
  createEffect(
    () => diffLoadTrigger(),
    (key) => {
      if (key) {
        void loadDiffFiles(false);
      }
    },
  );

  // Active (queued/running) review ID — memoized so effect ONLY restarts when the ID actually changes
  const activeRun = createMemo<PrReviewRun | null>(
    () =>
      (detail()?.reviews ?? []).find((r) => r.status === "queued" || r.status === "running") ?? null,
  );
  const runningReviewId = createMemo<string | null>(() => activeRun()?.id ?? null);

  // Poll the Durable Object cleanly (Solid 2.0: MUST return cleanup from apply fn!)
  createEffect(
    () => runningReviewId(),
    (runningId) => {
      if (!runningId) return;
      let stopped = false;
      let timer: ReturnType<typeof setTimeout> | undefined;

      const poll = async () => {
        if (stopped) return;
        try {
          const latest = await fetchPrReviewRun(
            props.owner,
            props.repo,
            props.prNumber,
            runningId,
          );
          if (stopped) return;

          setDetail((prev) => {
            if (!prev) return prev;
            const prevReviews = prev.reviews ?? [];
            const idx = prevReviews.findIndex((r) => r.id === latest.id);
            const nextReviews =
              idx >= 0
                ? prevReviews.map((r) => (r.id === latest.id ? latest : r))
                : [latest, ...prevReviews];
            return {
              ...prev,
              pr:
                latest.status === "completed" && latest.grade
                  ? {
                      ...prev.pr,
                      latestReviewId: latest.id,
                      latestGrade: latest.grade,
                      latestScore: latest.score,
                    }
                  : prev.pr,
              reviews: nextReviews,
            };
          });

          if (latest.status === "queued" || latest.status === "running") {
            timer = setTimeout(() => void poll(), 2500);
          } else if (!notifiedRunIds.has(latest.id)) {
            notifiedRunIds.add(latest.id);
            if (latest.status === "completed") {
              props.onNotify(
                "success",
                `Review complete · ${latest.grade ?? "Done"}`,
                latest.postedToGithubAt
                  ? "Posted to GitHub automatically."
                  : latest.score !== null
                    ? `Score ${latest.score.toFixed(1)} / 5.0`
                    : undefined,
              );
              // Quietly reload detail so auto-posted comments/metrics sync in
              void loadDetail(false, true);
            } else if (latest.status === "failed") {
              props.onNotify("error", "PR review failed", latest.errorMessage ?? undefined);
            }
          }
        } catch {
          if (!stopped) timer = setTimeout(() => void poll(), 4000);
        }
      };

      timer = setTimeout(() => void poll(), 2000);

      return () => {
        stopped = true;
        if (timer) clearTimeout(timer);
      };
    },
  );

  // Unified chronological Activity feed (comments + AI reviews, deduplicating auto-posted reviews)
  const timelineItems = createMemo<TimelineItem[]>(() => {
    const d = detail();
    if (!d) return [];

    const reviews = d.reviews ?? [];
    const comments = d.comments ?? [];

    const postedReviewIds = new Set<string>();
    for (const r of reviews) {
      if (r.postedReviewId) postedReviewIds.add(String(r.postedReviewId));
    }

    const items: TimelineItem[] = [];
    for (const c of comments) {
      if (
        c.kind === "review" &&
        c.githubCommentId !== null &&
        postedReviewIds.has(String(c.githubCommentId))
      ) {
        continue;
      }
      if (!(c.body ?? "").trim() && c.kind === "review" && c.reviewState === "COMMENTED") {
        continue;
      }
      items.push({ kind: "comment", id: `c:${c.id}`, ts: c.createdAt, comment: c });
    }
    for (const r of reviews) {
      items.push({ kind: "review", id: `r:${r.id}`, ts: r.createdAt, review: r });
    }
    items.sort((a, b) => a.ts - b.ts);
    return items;
  });

  const latestCompletedReview = createMemo<PrReviewRun | null>(
    () => (detail()?.reviews ?? []).find((r) => r.status === "completed") ?? null,
  );

  const isLatestReviewStale = createMemo<boolean>(() => {
    const prSha = detail()?.pr.headSha?.trim();
    const revSha = latestCompletedReview()?.headSha?.trim();
    return Boolean(prSha && revSha && prSha !== revSha);
  });

  const prUsageTotals = createMemo(() => {
    const d = detail();
    if (!d) return { tokens: 0, costUsd: 0, reviewCount: 0 };
    const reviews = d.reviews ?? [];
    let sumTokens = 0;
    let sumCost = 0;
    for (const r of reviews) {
      if (r.usage) {
        sumTokens += r.usage.totalTokens || 0;
        sumCost += r.usage.estimatedCostUsd || 0;
      }
    }
    return {
      tokens: Math.max(d.pr.totalReviewTokens ?? 0, sumTokens),
      costUsd: Math.max(d.pr.totalReviewCostUsd ?? 0, sumCost),
      reviewCount: Math.max(d.pr.reviewCount ?? 0, reviews.length),
    };
  });

  const currentFileSummary = createMemo<PrFileSummary | null>(() => {
    const files = diffFiles();
    if (files.length === 0) return null;
    const target = activeFile();
    return files.find((f) => f.filename === target) ?? files[0] ?? null;
  });

  const parsedDiffLines = createMemo(() => parsePatchLines(currentFileSummary()?.patch));

  const inlineCommentsByLine = createMemo(() => {
    const file = currentFileSummary();
    const d = detail();
    const map = new Map<number, PrComment[]>();
    if (!file || !d) return map;
    for (const c of d.comments ?? []) {
      if (c.kind === "inline" && c.path === file.filename && c.line) {
        const list = map.get(c.line) ?? [];
        list.push(c);
        map.set(c.line, list);
      }
    }
    return map;
  });

  const ghConn = () => detail()?.connections?.github;
  const chatgptConn = () => detail()?.connections?.chatgpt;
  const llmReady = () =>
    Boolean(chatgptConn()?.connected || chatgptConn()?.openaiApiKey.configured);

  const connectedGhAccounts = createMemo<AdminGithubAccountItem[]>(() => {
    const gh = ghConn();
    if (!gh) return [];
    if (gh.accounts && gh.accounts.length > 0) return gh.accounts;
    if (gh.connected && gh.login) {
      return [
        {
          login: gh.login,
          avatarUrl: gh.avatarUrl,
          kind: gh.kind ?? "pat",
          status: gh.status === "disconnected" ? "connected" : gh.status,
          isDefault: true,
          expiresAt: gh.expiresAt,
          updatedAt: gh.updatedAt,
          lastError: gh.lastError,
        },
      ];
    }
    return [];
  });

  const effectiveGithubLogin = createMemo<string | null>(() => {
    const accounts = connectedGhAccounts();
    if (accounts.length === 0) return null;
    const explicit = postGithubLogin();
    if (explicit) {
      const match = accounts.find((a) => a.login.toLowerCase() === explicit.toLowerCase());
      if (match) return match.login;
    }
    const ownerMatch = accounts.find(
      (a) => a.login.toLowerCase() === props.owner.toLowerCase(),
    );
    if (ownerMatch) return ownerMatch.login;
    return accounts.find((a) => a.isDefault)?.login ?? accounts[0]!.login;
  });

  const selectedGithubLoginForApi = () =>
    postAs() === "bot" ? undefined : (effectiveGithubLogin() ?? undefined);

  const effectiveIdentityLabel = () => {
    if (postAs() === "bot") return "zeronsh[bot]";
    const login = effectiveGithubLogin();
    if (login) return `@${login}`;
    return "zeronsh[bot]";
  };

  const handleLaunchReview = async (force = false) => {
    if (launching() || activeRun()) return;
    setLaunching(true);
    try {
      const run = await triggerPrReviewApi(props.owner, props.repo, props.prNumber, {
        autoPostReviews: true,
        ...(force ? { force: true } : {}),
      });
      setDetail((prev) =>
        prev
          ? {
              ...prev,
              pr:
                run.status === "completed" && run.grade
                  ? {
                      ...prev.pr,
                      latestReviewId: run.id,
                      latestGrade: run.grade,
                      latestScore: run.score,
                    }
                  : prev.pr,
              reviews: [run, ...prev.reviews],
            }
          : prev,
      );
      setTab("activity");
      if (run.carriedFromHeadSha) {
        notifiedRunIds.add(run.id);
        props.onNotify(
          "success",
          `Review carried across rebase · ${run.grade ?? "Done"}`,
          `Patch-identical rebase from ${run.carriedFromHeadSha.slice(0, 8)} → ${run.headSha.slice(0, 8)} ($0.00).`,
        );
      } else {
        props.onNotify("success", "AI review started", "Will auto-post to GitHub when complete.");
      }
      requestAnimationFrame(() => {
        document.getElementById(`review-${run.id}`)?.scrollIntoView({
          behavior: "smooth",
          block: "center",
        });
      });
    } catch (err) {
      props.onNotify(
        "error",
        "Could not start review",
        err instanceof Error ? err.message : String(err),
      );
    } finally {
      setLaunching(false);
    }
  };

  const handleCarryRebase = async () => {
    if (carryingRebase() || activeRun()) return;
    setCarryingRebase(true);
    try {
      const res = await carryPrReviewRebaseApi(props.owner, props.repo, props.prNumber, {
        autoPostReviews: true,
      });
      if (res.carried) {
        notifiedRunIds.add(res.review.id);
        setDetail((prev) =>
          prev
            ? {
                ...prev,
                pr: {
                  ...prev.pr,
                  latestReviewId: res.review.id,
                  latestGrade: res.review.grade,
                  latestScore: res.review.score,
                },
                reviews: [res.review, ...prev.reviews],
              }
            : prev,
        );
        props.onNotify(
          "success",
          `Carried ${res.review.grade ?? "review"} to ${res.review.headSha.slice(0, 8)}`,
          "Every commit's patch was verified identical ($0.00).",
        );
      } else {
        props.onNotify("default", "Rebase changed patch — re-review needed", res.reason);
      }
    } catch (err) {
      props.onNotify(
        "error",
        "Rebase check failed",
        err instanceof Error ? err.message : String(err),
      );
    } finally {
      setCarryingRebase(false);
    }
  };

  const handleCancelRun = async (reviewId: string) => {
    try {
      await cancelPrReviewRun(props.owner, props.repo, props.prNumber, reviewId);
      props.onNotify("default", "Cancellation requested");
      void loadDetail(false, true);
    } catch (err) {
      props.onNotify(
        "error",
        "Cancel failed",
        err instanceof Error ? err.message : String(err),
      );
    }
  };

  const handlePostFindingInline = async (finding: ReviewFinding, run: PrReviewRun) => {
    setPostingFindingId(finding.id);
    try {
      const res = await postPrCommentApi(props.owner, props.repo, props.prNumber, {
        body: formatInlineFindingBody(finding),
        path: finding.path,
        line: finding.line,
        side: "RIGHT",
        headSha: run.headSha || detail()?.pr.headSha || undefined,
        baseSha: run.baseSha || detail()?.pr.baseSha || undefined,
        postAs: postAs(),
        githubLogin: selectedGithubLoginForApi(),
      });
      setDetail((prev) =>
        prev ? { ...prev, comments: [...prev.comments, res.comment] } : prev,
      );
      props.onNotify("success", `Inline comment posted as ${res.postedAs}`);
    } catch (err) {
      props.onNotify(
        "error",
        "Could not post inline comment",
        err instanceof Error ? err.message : String(err),
      );
    } finally {
      setPostingFindingId(null);
    }
  };

  const handlePublishReviewToGitHub = async (run: PrReviewRun) => {
    setPublishingId(run.id);
    try {
      const hasBlocking = run.findings.some((f) => f.severity === "P0" || f.severity === "P1");
      const res = await submitPrGithubReviewApi(props.owner, props.repo, props.prNumber, {
        event: hasBlocking ? "REQUEST_CHANGES" : "COMMENT",
        reviewId: run.id,
        postAs: postAs(),
        githubLogin: selectedGithubLoginForApi(),
      });
      props.onNotify(
        "success",
        `Review posted to GitHub as ${res.postedAs}`,
        res.fallbackWithoutInline
          ? "Posted as summary review (some lines were outside diff hunks)."
          : undefined,
      );
      void loadDetail(false, true);
    } catch (err) {
      props.onNotify(
        "error",
        "Failed to post review",
        err instanceof Error ? err.message : String(err),
      );
    } finally {
      setPublishingId(null);
    }
  };

  const handlePostInlineDiffComment = async (e: Event) => {
    e.preventDefault();
    const draft = inlineDraft();
    if (!draft || !draft.body.trim()) return;
    const rev = diffRevision() ?? (detail()?.pr.headSha ? { headSha: detail()!.pr.headSha, baseSha: detail()!.pr.baseSha } : null);
    setPostingInline(true);
    try {
      const res = await postPrCommentApi(props.owner, props.repo, props.prNumber, {
        body: draft.body.trim(),
        path: draft.path,
        line: draft.line,
        side: draft.side,
        headSha: rev?.headSha || undefined,
        baseSha: rev?.baseSha || undefined,
        postAs: postAs(),
        githubLogin: selectedGithubLoginForApi(),
      });
      setDetail((prev) =>
        prev ? { ...prev, comments: [...prev.comments, res.comment] } : prev,
      );
      setInlineDraft(null);
      props.onNotify("success", `Inline comment posted as ${res.postedAs}`);
    } catch (err) {
      props.onNotify(
        "error",
        "Could not post inline comment",
        err instanceof Error ? err.message : String(err),
      );
    } finally {
      setPostingInline(false);
    }
  };

  const handlePostConversationComment = async (
    mode: "comment" | "APPROVE" | "REQUEST_CHANGES",
  ) => {
    const body = commentBody().trim();
    if (mode === "comment" && !body) return;
    setPostingComment(true);
    try {
      if (mode === "comment") {
        const res = await postPrCommentApi(props.owner, props.repo, props.prNumber, {
          body,
          postAs: postAs(),
          githubLogin: selectedGithubLoginForApi(),
        });
        setDetail((prev) =>
          prev ? { ...prev, comments: [...prev.comments, res.comment] } : prev,
        );
        setCommentBody("");
        setComposerMode("write");
        props.onNotify("success", `Comment posted as ${res.postedAs}`);
      } else {
        const res = await submitPrGithubReviewApi(props.owner, props.repo, props.prNumber, {
          event: mode,
          body: body || undefined,
          postAs: postAs(),
          githubLogin: selectedGithubLoginForApi(),
        });
        setCommentBody("");
        setComposerMode("write");
        props.onNotify(
          "success",
          `${mode === "APPROVE" ? "Approved" : "Requested changes"} as ${res.postedAs}`,
        );
        void loadDetail(true, true);
      }
    } catch (err) {
      props.onNotify(
        "error",
        "GitHub action failed",
        err instanceof Error ? err.message : String(err),
      );
    } finally {
      setPostingComment(false);
    }
  };

  const jumpToDiffFile = (path: string) => {
    setActiveFile(path);
    setTab("diff");
    if (!filesLoaded() && !filesLoading()) {
      void loadDiffFiles(false);
    }
  };

  const scrollToReview = (id: string) => {
    setTab("activity");
    requestAnimationFrame(() => {
      document.getElementById(`review-${id}`)?.scrollIntoView({
        behavior: "smooth",
        block: "start",
      });
    });
  };

  return (
    <div class="page-view pr-detail-view">
      {/* Compact 52px Breadcrumb + Primary Action Bar */}
      <header class="page-header">
        <div class="page-header-left">
          <button
            type="button"
            class="btn btn-ghost btn-icon mobile-nav-btn"
            aria-label="Open navigation"
            onClick={() => props.onOpenMobileNav()}
          >
            <MenuIcon size={15} />
          </button>

          <button type="button" class="btn btn-ghost btn-xs" onClick={() => props.onBack()}>
            <ChevronLeftIcon size={13} />
            <span>Pull Requests</span>
          </button>

          <span class="page-crumb-sep" aria-hidden="true">/</span>
          <span class="page-crumb-sub mono">
            {props.owner}/{props.repo}#{props.prNumber}
          </span>
        </div>

        <div class="page-header-right">
          <Show
            when={activeRun()}
            fallback={
              <button
                type="button"
                class="btn btn-primary btn-xs"
                disabled={launching() || !llmReady() || loading()}
                title={
                  llmReady()
                    ? "Run AI review with workspace defaults (auto-posts to GitHub)"
                    : "Connect ChatGPT or OpenAI API key in Settings first"
                }
                onClick={() => void handleLaunchReview()}
              >
                <SparklesIcon size={12} />
                <span>{launching() ? "Starting…" : "Run AI Review"}</span>
              </button>
            }
          >
            {(run) => (
              <div class="pr-header-running">
                <span class="pr-running-pill">
                  <RefreshIcon size={11} class="spin" />
                  <span>Reviewing · {run().stage}</span>
                </span>
                <button
                  type="button"
                  class="btn btn-ghost btn-xs"
                  onClick={() => void handleCancelRun(run().id)}
                >
                  Cancel
                </button>
              </div>
            )}
          </Show>

          <button
            type="button"
            class="btn btn-xs"
            disabled={syncing()}
            onClick={() => void loadDetail(true)}
          >
            <RefreshIcon size={12} class={syncing() ? "spin" : undefined} />
            <span>{syncing() ? "Syncing…" : "Sync"}</span>
          </button>

          <Show when={detail()?.pr.htmlUrl}>
            {(url) => (
              <a
                href={url()}
                target="_blank"
                rel="noopener noreferrer"
                class="btn btn-ghost btn-xs"
              >
                <GitHubIcon size={13} />
                <span>GitHub</span>
                <ExternalLinkIcon size={11} />
              </a>
            )}
          </Show>
        </div>
      </header>

      <Show
        when={!loading() && detail()}
        fallback={
          <div class="empty-state-block">
            <Show
              when={error()}
              fallback={
                <div class="pr-loading-state">
                  <RefreshIcon size={14} class="spin" />
                  <span>Loading pull request…</span>
                </div>
              }
            >
              {(err) => (
                <div class="pr-error-stack">
                  <div class="inline-alert inline-alert-danger">{err()}</div>
                  <button
                    type="button"
                    class="btn btn-xs"
                    onClick={() => void loadDetail(false)}
                  >
                    <RefreshIcon size={12} />
                    <span>Retry</span>
                  </button>
                </div>
              )}
            </Show>
          </div>
        }
      >
        {(d) => {
          const totalDiffLines = () => Math.max(1, (d().pr.additions ?? 0) + (d().pr.deletions ?? 0));
          const addPct = () => Math.round(((d().pr.additions ?? 0) / totalDiffLines()) * 100);
          const prBody = () => d().pr.body ?? "";
          const isLongDescription = () => prBody().trim().length > 1600;

          return (
            <>
              {/* Clean Editorial PR Hero + 2 Underline Tabs */}
              <div class="pr-hero-band">
                <div class="pr-hero-top">
                  <div class="pr-hero-title-wrap">
                    <span
                      class={`pr-state-pill pr-state-pill-${d().pr.draft ? "draft" : d().pr.state}`}
                    >
                      {d().pr.draft ? "Draft" : d().pr.state}
                    </span>
                    <h2 class="pr-hero-title">{d().pr.title}</h2>
                  </div>

                  <Show when={d().pr.latestGrade}>
                    {(grade) => (
                      <span class={`grade-pill grade-pill-lg ${gradeToneClass(grade())}`}>
                        <strong>{grade()}</strong>
                        <Show when={d().pr.latestScore !== null}>
                          <span class="tabular">{d().pr.latestScore!.toFixed(1)} / 5</span>
                        </Show>
                      </span>
                    )}
                  </Show>
                </div>

                <div class="pr-hero-meta">
                  <button
                    type="button"
                    class="pr-meta-author pr-author-link"
                    onClick={() => props.onOpenContributor?.(d().pr.authorLogin)}
                    title={`View @${d().pr.authorLogin} contributor profile`}
                  >
                    <Show when={d().pr.authorAvatar}>
                      {(src) => <img src={src()} alt="" class="pr-mini-avatar" />}
                    </Show>
                    <span>@{d().pr.authorLogin}</span>
                  </button>
                  <span class="pr-meta-sep">·</span>
                  <span class="pr-branch-chip mono">
                    {d().pr.baseRef} ← {d().pr.headRef}
                  </span>
                  <span class="pr-meta-sep">·</span>
                  <span class="mono tabular">
                    <span class="diff-add">+{d().pr.additions}</span>{" "}
                    <span class="diff-del">-{d().pr.deletions}</span>{" "}
                    <span class="pr-meta-files">({d().pr.changedFiles} files)</span>
                  </span>
                  <Show when={prUsageTotals().tokens > 0 || prUsageTotals().costUsd > 0}>
                    <span class="pr-meta-sep">·</span>
                    <span
                      class="pr-hero-cost mono tabular"
                      title={`Total AI review cost on this PR across ${prUsageTotals().reviewCount} ${prUsageTotals().reviewCount === 1 ? "run" : "runs"}: ${formatUsd(prUsageTotals().costUsd)} (${formatExactCount(prUsageTotals().tokens)} tokens)`}
                    >
                      AI {formatUsd(prUsageTotals().costUsd)} · {formatTokens(prUsageTotals().tokens)}{" "}
                      tok
                    </span>
                  </Show>
                  <span class="pr-meta-sep">·</span>
                  <span title={formatUtcTimestamp(d().pr.updatedAt)}>
                    updated {formatRelativeTime(d().pr.updatedAt)}
                  </span>
                </div>

                {/* 2 Clean Tabs: Activity (default) & Files changed */}
                <div class="pr-tab-strip" role="tablist" aria-label="Pull request views">
                  <div class="pr-tab-list">
                    <button
                      type="button"
                      role="tab"
                      aria-selected={tab() === "activity" ? "true" : "false"}
                      class={{ "pr-tab-btn": true, active: tab() === "activity" }}
                      onClick={() => setTab("activity")}
                    >
                      <span>Activity</span>
                      <span class="pr-tab-count tabular">{timelineItems().length}</span>
                    </button>

                    <button
                      type="button"
                      role="tab"
                      aria-selected={tab() === "diff" ? "true" : "false"}
                      class={{ "pr-tab-btn": true, active: tab() === "diff" }}
                      onClick={() => setTab("diff")}
                    >
                      <span>Files changed</span>
                      <span class="pr-tab-count tabular">
                        {filesLoaded() ? diffFiles().length : d().pr.changedFiles}
                      </span>
                    </button>
                  </div>
                </div>
              </div>

              {/* TAB 1: UNIFIED ACTIVITY FEED (2-Column: Chronological Stream + Metadata Sidebar) */}
              <Show when={tab() === "activity"}>
                <div class="pr-tab-scroll">
                  <div class="pr-activity-layout">
                    <div class="pr-activity-main">
                      {/* Missing LLM notice (only shown when disconnected) */}
                      <Show when={!llmReady()}>
                        <div class="inline-alert inline-alert-warning row-between pr-setup-banner">
                          <span>
                            Connect ChatGPT or an OpenAI API key in Settings to run automated AI
                            reviews.
                          </span>
                          <button
                            type="button"
                            class="btn btn-xs btn-primary"
                            onClick={() => props.onOpenChatGptSettings()}
                          >
                            <SettingsIcon size={11} />
                            <span>Settings</span>
                          </button>
                        </div>
                      </Show>

                      {/* PR Description Card */}
                      <article class="pr-feed-card pr-desc-card">
                        <div class="pr-feed-card-head">
                          <div class="pr-feed-author">
                            <AvatarBadge src={d().pr.authorAvatar} name={d().pr.authorLogin} />
                            <span class="pr-feed-login">@{d().pr.authorLogin}</span>
                            <span class="pr-feed-action">opened this pull request</span>
                          </div>
                          <span
                            class="pr-feed-time tabular"
                            title={formatUtcTimestamp(d().pr.createdAt)}
                          >
                            {formatRelativeTime(d().pr.createdAt)}
                          </span>
                        </div>

                        <div class="pr-feed-card-body">
                          <Show
                            when={prBody().trim()}
                            fallback={
                              <p class="pr-muted-copy">No description provided.</p>
                            }
                          >
                            <div
                              class={{
                                "pr-desc-collapsible": isLongDescription() && !descExpanded(),
                              }}
                            >
                              <MarkdownBody text={prBody()} />
                            </div>
                            <Show when={isLongDescription()}>
                              <button
                                type="button"
                                class="pr-desc-expand-btn"
                                onClick={() => setDescExpanded((v) => !v)}
                              >
                                {descExpanded() ? "Collapse description" : "Show full description"}
                              </button>
                            </Show>
                          </Show>
                        </div>
                      </article>

                      {/* Chronological Activity Spine */}
                      <Show when={timelineItems().length > 0}>
                        <div class="pr-timeline">
                          <For each={timelineItems()}>
                            {(item) => (
                              <div class="pr-timeline-item">
                                <span
                                  class={{
                                    "pr-timeline-dot": true,
                                    "is-ai": item.kind === "review",
                                  }}
                                  aria-hidden="true"
                                />

                                <Show
                                  when={item.kind === "review"}
                                  fallback={(() => {
                                    const c = (
                                      item as Extract<TimelineItem, { kind: "comment" }>
                                    ).comment;
                                    const stateInfo = c.reviewState
                                      ? formatReviewStateLabel(c.reviewState)
                                      : null;
                                    return (
                                      <article class="pr-feed-card">
                                        <div class="pr-feed-card-head">
                                          <div class="pr-feed-author">
                                            <AvatarBadge
                                              src={c.authorAvatar}
                                              name={c.authorLogin}
                                            />
                                            <span class="pr-feed-login">@{c.authorLogin}</span>
                                            <Show when={stateInfo}>
                                              {(st) => (
                                                <span
                                                  class={`pr-review-state-pill tone-${st().tone}`}
                                                >
                                                  {st().label}
                                                </span>
                                              )}
                                            </Show>
                                            <Show when={c.kind === "inline" && c.path}>
                                              <button
                                                type="button"
                                                class="pr-file-jump mono"
                                                onClick={() => jumpToDiffFile(c.path!)}
                                              >
                                                {c.path}
                                                {c.line ? `:${c.line}` : ""}
                                              </button>
                                            </Show>
                                            <Show when={c.postedViaAdmin}>
                                              <span class="pr-via-chip">via Admin</span>
                                            </Show>
                                          </div>

                                          <div class="pr-feed-head-right">
                                            <span
                                              class="pr-feed-time tabular"
                                              title={formatUtcTimestamp(c.createdAt)}
                                            >
                                              {formatRelativeTime(c.createdAt)}
                                            </span>
                                            <Show when={c.htmlUrl}>
                                              {(url) => (
                                                <a
                                                  href={url()}
                                                  target="_blank"
                                                  rel="noopener noreferrer"
                                                  class="btn btn-ghost btn-icon btn-xs"
                                                  aria-label="Open on GitHub"
                                                >
                                                  <ExternalLinkIcon size={11} />
                                                </a>
                                              )}
                                            </Show>
                                          </div>
                                        </div>

                                        <Show when={(c.body ?? "").trim()}>
                                          <div class="pr-feed-card-body">
                                            <MarkdownBody text={c.body ?? ""} />
                                          </div>
                                        </Show>
                                      </article>
                                    );
                                  })()}
                                >
                                  <Errored
                                    fallback={(err, reset) => (
                                      <article class="pr-ai-card is-failed">
                                        <div class="pr-ai-error-body row-between">
                                          <div class="row-gap">
                                            <AlertCircleIcon size={13} />
                                            <span>
                                              Failed to render review card:{" "}
                                              {err() instanceof Error
                                                ? (err() as Error).message
                                                : String(err())}
                                            </span>
                                          </div>
                                          <button
                                            type="button"
                                            class="btn btn-xs"
                                            onClick={() => reset()}
                                          >
                                            Retry
                                          </button>
                                        </div>
                                      </article>
                                    )}
                                  >
                                    <AiReviewCard
                                      run={
                                        (item as Extract<TimelineItem, { kind: "review" }>).review
                                      }
                                      prHtmlUrl={d().pr.htmlUrl}
                                      postingFindingId={postingFindingId()}
                                      publishingId={publishingId()}
                                      onJumpToFile={jumpToDiffFile}
                                      onPostInline={(f) =>
                                        void handlePostFindingInline(
                                          f,
                                          (item as Extract<TimelineItem, { kind: "review" }>).review,
                                        )
                                      }
                                      onPublishToGithub={(r) =>
                                        void handlePublishReviewToGitHub(r)
                                      }
                                      onCancel={(id) => void handleCancelRun(id)}
                                      onRetry={() => void handleLaunchReview()}
                                    />
                                  </Errored>
                                </Show>
                              </div>
                            )}
                          </For>
                        </div>
                      </Show>

                      {/* Bottom Comment & Review Composer */}
                      <section class="pr-composer-card">
                        <div class="pr-composer-head">
                          <div class="pr-composer-tabs" role="tablist">
                            <button
                              type="button"
                              role="tab"
                              aria-selected={composerMode() === "write" ? "true" : "false"}
                              class={{
                                "pr-composer-tab": true,
                                active: composerMode() === "write",
                              }}
                              onClick={() => setComposerMode("write")}
                            >
                              Write
                            </button>
                            <button
                              type="button"
                              role="tab"
                              aria-selected={composerMode() === "preview" ? "true" : "false"}
                              class={{
                                "pr-composer-tab": true,
                                active: composerMode() === "preview",
                              }}
                              onClick={() => setComposerMode("preview")}
                            >
                              Preview
                            </button>
                          </div>

                          <div class="pr-composer-identity">
                            <Show
                              when={connectedGhAccounts().length > 0}
                              fallback={
                                <button
                                  type="button"
                                  class="pr-subtle-link"
                                  onClick={() => props.onOpenGithubSettings()}
                                >
                                  <GitHubIcon size={11} />
                                  <span>Connect GitHub to post as yourself</span>
                                </button>
                              }
                            >
                              <span class="pr-identity-caption">as</span>
                              <For each={connectedGhAccounts()}>
                                {(acc) => (
                                  <button
                                    type="button"
                                    class={{
                                      "preset-pill": true,
                                      active:
                                        postAs() !== "bot" &&
                                        effectiveGithubLogin()?.toLowerCase() ===
                                          acc.login.toLowerCase(),
                                    }}
                                    onClick={() => {
                                      setPostAs("user");
                                      setPostGithubLogin(acc.login);
                                    }}
                                  >
                                    @{acc.login}
                                  </button>
                                )}
                              </For>
                              <button
                                type="button"
                                class={{
                                  "preset-pill": true,
                                  active: postAs() === "bot",
                                }}
                                onClick={() => setPostAs("bot")}
                              >
                                zeronsh[bot]
                              </button>
                            </Show>
                          </div>
                        </div>

                        <div class="pr-composer-body">
                          <Show
                            when={composerMode() === "write"}
                            fallback={
                              <div class="pr-composer-preview">
                                <Show
                                  when={commentBody().trim()}
                                  fallback={
                                    <p class="pr-muted-copy">Nothing to preview yet.</p>
                                  }
                                >
                                  <MarkdownBody text={commentBody()} />
                                </Show>
                              </div>
                            }
                          >
                            <textarea
                              class="pr-composer-textarea"
                              rows={4}
                              placeholder="Leave a comment or review summary… (Markdown supported, ⌘↵ to comment)"
                              value={commentBody()}
                              onInput={(e) => setCommentBody(e.currentTarget.value)}
                              onKeyDown={(e) => {
                                if ((e.metaKey || e.ctrlKey) && e.key === "Enter") {
                                  e.preventDefault();
                                  if (commentBody().trim() && !postingComment()) {
                                    void handlePostConversationComment("comment");
                                  }
                                }
                              }}
                            />
                          </Show>
                        </div>

                        <div class="pr-composer-foot">
                          <div class="row-gap">
                            <button
                              type="button"
                              class="btn btn-xs"
                              disabled={postingComment()}
                              onClick={() => void handlePostConversationComment("APPROVE")}
                            >
                              <CheckCircleIcon size={12} />
                              <span>Approve</span>
                            </button>
                            <button
                              type="button"
                              class="btn btn-danger btn-xs"
                              disabled={postingComment() || !commentBody().trim()}
                              onClick={() =>
                                void handlePostConversationComment("REQUEST_CHANGES")
                              }
                            >
                              <span>Request changes</span>
                            </button>
                          </div>

                          <button
                            type="button"
                            class="btn btn-primary btn-xs"
                            disabled={postingComment() || !commentBody().trim()}
                            onClick={() => void handlePostConversationComment("comment")}
                          >
                            <SendIcon size={11} />
                            <span>
                              {postingComment()
                                ? "Posting…"
                                : `Comment as ${effectiveIdentityLabel()}`}
                            </span>
                          </button>
                        </div>
                      </section>
                    </div>

                    {/* Right Metadata & AI Review Sidebar */}
                    <aside class="pr-sidebar">
                      {/* AI Review Status Box */}
                      <div class="pr-side-section">
                        <div class="pr-side-head">
                          <span class="pr-side-label">AI Review</span>
                          <button
                            type="button"
                            class="pr-subtle-link"
                            onClick={() => props.onOpenChatGptSettings()}
                          >
                            Defaults
                          </button>
                        </div>

                        <Show
                          when={latestCompletedReview()}
                          fallback={
                            <p class="pr-side-empty">
                              No completed AI review yet. Runs use workspace defaults and post
                              automatically to GitHub.
                            </p>
                          }
                        >
                          {(rev) => (
                            <div class="pr-side-grade-row">
                              <Show when={rev().grade}>
                                {(g) => (
                                  <span class={`grade-pill grade-pill-lg ${gradeToneClass(g())}`}>
                                    <strong>{g()}</strong>
                                    <Show when={rev().score !== null}>
                                      <span class="tabular">
                                        {rev().score!.toFixed(1)}/5
                                      </span>
                                    </Show>
                                  </span>
                                )}
                              </Show>
                              <div class="pr-side-grade-meta">
                                <div>
                                  {(rev().findings ?? []).length === 0
                                    ? "Clean review"
                                    : `${(rev().findings ?? []).length} finding${(rev().findings ?? []).length === 1 ? "" : "s"}`}
                                </div>
                                <div class="pr-side-sub">
                                  {formatRelativeTime(rev().completedAt ?? rev().createdAt)}
                                </div>
                              </div>
                            </div>
                          )}
                        </Show>

                        <Show when={isLatestReviewStale() && latestCompletedReview()}>
                          {(rev) => (
                            <div class="pr-stale-box">
                              <div class="pr-stale-msg">
                                Reviewed at <code class="mono">{rev().headSha.slice(0, 8)}</code> ·
                                PR head is <code class="mono">{d().pr.headSha.slice(0, 8)}</code>
                              </div>
                              <button
                                type="button"
                                class="btn btn-xs pr-side-cta"
                                disabled={carryingRebase() || Boolean(activeRun())}
                                onClick={() => void handleCarryRebase()}
                              >
                                <RefreshIcon
                                  size={11}
                                  class={carryingRebase() ? "spin" : undefined}
                                />
                                <span>
                                  {carryingRebase()
                                    ? "Verifying rebase…"
                                    : "Verify rebase & carry"}
                                </span>
                              </button>
                            </div>
                          )}
                        </Show>

                        <button
                          type="button"
                          class="btn btn-primary pr-side-cta"
                          disabled={launching() || Boolean(activeRun()) || !llmReady()}
                          onClick={() => void handleLaunchReview()}
                        >
                          <Show
                            when={activeRun()}
                            fallback={
                              <>
                                <SparklesIcon size={12} />
                                <span>
                                  {launching()
                                    ? "Starting…"
                                    : (d().reviews ?? []).length > 0
                                      ? "Re-run AI Review"
                                      : "Run AI Review"}
                                </span>
                              </>
                            }
                          >
                            <RefreshIcon size={12} class="spin" />
                            <span>Review in progress…</span>
                          </Show>
                        </button>
                        <div class="pr-side-hint">Auto-posts formatted review to GitHub</div>
                      </div>

                      {/* PR Metadata */}
                      <div class="pr-side-section">
                        <div class="pr-side-label">Details</div>
                        <dl class="pr-side-kv">
                          <div class="pr-side-kv-row">
                            <dt>Author</dt>
                            <dd>
                              <button
                                type="button"
                                class="pr-meta-author pr-author-link"
                                onClick={() => props.onOpenContributor?.(d().pr.authorLogin)}
                                title={`View @${d().pr.authorLogin} contributor profile`}
                              >
                                <Show when={d().pr.authorAvatar}>
                                  {(src) => <img src={src()} alt="" class="pr-mini-avatar" />}
                                </Show>
                                <span>@{d().pr.authorLogin}</span>
                              </button>
                            </dd>
                          </div>
                          <div class="pr-side-kv-row">
                            <dt>Branch</dt>
                            <dd class="mono pr-side-branch" title={`${d().pr.baseRef} ← ${d().pr.headRef}`}>
                              {d().pr.headRef}
                            </dd>
                          </div>
                          <div class="pr-side-kv-row">
                            <dt>Changes</dt>
                            <dd>
                              <div class="mono tabular pr-side-diff-nums">
                                <span class="diff-add">+{d().pr.additions}</span>{" "}
                                <span class="diff-del">-{d().pr.deletions}</span>{" "}
                                <span class="pr-meta-files">· {d().pr.changedFiles} files</span>
                              </div>
                              <div class="pr-diff-bar" aria-hidden="true">
                                <span
                                  class="pr-diff-bar-add"
                                  style={{ width: `${addPct()}%` }}
                                />
                              </div>
                            </dd>
                          </div>
                          <Show when={prUsageTotals().tokens > 0 || prUsageTotals().costUsd > 0}>
                            <div class="pr-side-kv-row">
                              <dt>AI spend</dt>
                              <dd class="pr-side-usage">
                                <span class="mono tabular pr-side-cost-val">
                                  {formatUsd(prUsageTotals().costUsd)}
                                </span>
                                <span class="pr-side-sub mono tabular">
                                  {formatTokens(prUsageTotals().tokens)} tok
                                </span>
                              </dd>
                            </div>
                          </Show>
                          <Show when={(d().pr.labels ?? []).length > 0}>
                            <div class="pr-side-kv-row">
                              <dt>Labels</dt>
                              <dd class="pr-side-labels">
                                <For each={d().pr.labels ?? []}>
                                  {(lbl) => <span class="pr-label-chip">{lbl}</span>}
                                </For>
                              </dd>
                            </div>
                          </Show>
                          <div class="pr-side-kv-row">
                            <dt>Synced</dt>
                            <dd class="tabular">{formatRelativeTime(d().pr.syncedAt)}</dd>
                          </div>
                        </dl>
                      </div>

                      {/* Review Runs Quick Jump */}
                      <Show when={(d().reviews ?? []).length > 0}>
                        <div class="pr-side-section">
                          <div class="pr-side-label">
                            Review runs ({(d().reviews ?? []).length})
                          </div>
                          <div class="pr-side-runs">
                            <For each={(d().reviews ?? []).slice(0, 6)}>
                              {(r) => (
                                <button
                                  type="button"
                                  class="pr-side-run-row"
                                  onClick={() => scrollToReview(r.id)}
                                >
                                  <span class="pr-side-run-left">
                                    <Show
                                      when={r.grade}
                                      fallback={
                                        <span class="pr-side-run-status mono">{r.status}</span>
                                      }
                                    >
                                      {(g) => (
                                        <span class={`grade-pill ${gradeToneClass(g())}`}>
                                          {g()}
                                        </span>
                                      )}
                                    </Show>
                                    <span class="pr-side-run-count">
                                      {r.status === "completed"
                                        ? `${(r.findings ?? []).length} finding${(r.findings ?? []).length === 1 ? "" : "s"}`
                                        : r.stage}
                                    </span>
                                  </span>
                                  <span class="pr-side-run-right">
                                    <Show
                                      when={
                                        r.usage &&
                                        (r.usage.totalTokens > 0 || r.usage.estimatedCostUsd > 0)
                                      }
                                    >
                                      <span
                                        class="pr-side-run-cost mono tabular"
                                        title={`${formatExactCount(r.usage!.totalTokens)} tokens`}
                                      >
                                        {formatUsd(r.usage!.estimatedCostUsd)}
                                      </span>
                                    </Show>
                                    <span class="pr-feed-time tabular">
                                      {formatRelativeTime(r.createdAt)}
                                    </span>
                                  </span>
                                </button>
                              )}
                            </For>
                          </div>
                        </div>
                      </Show>
                    </aside>
                  </div>
                </div>
              </Show>

              {/* TAB 2: FILES CHANGED (LAZY DIFF VIEWER + INLINE COMMENTING) */}
              <Show when={tab() === "diff"}>
                <Show
                  when={!filesLoading() || diffFiles().length > 0}
                  fallback={
                    <div class="empty-state-block">
                      <div class="pr-loading-state">
                        <RefreshIcon size={14} class="spin" />
                        <span>Loading changed files from GitHub…</span>
                      </div>
                    </div>
                  }
                >
                  <Show
                    when={!filesError() || diffFiles().length > 0}
                    fallback={
                      <div class="empty-state-block">
                        <div class="pr-error-stack">
                          <div class="inline-alert inline-alert-danger">{filesError()}</div>
                          <button
                            type="button"
                            class="btn btn-xs"
                            onClick={() => void loadDiffFiles(true)}
                          >
                            <RefreshIcon size={12} />
                            <span>Retry loading diff</span>
                          </button>
                        </div>
                      </div>
                    }
                  >
                    <div class="diff-workspace">
                      <aside class="diff-file-list" aria-label="Changed files">
                        <For each={diffFiles()}>
                          {(f) => (
                            <button
                              type="button"
                              class={{
                                "diff-file-btn": true,
                                active: currentFileSummary()?.filename === f.filename,
                              }}
                              onClick={() => {
                                setActiveFile(f.filename);
                                setInlineDraft(null);
                              }}
                            >
                              <span class="diff-file-name mono" title={f.filename}>
                                {f.filename}
                              </span>
                              <span class="diff-file-counts mono tabular">
                                <span class="diff-add">+{f.additions}</span>{" "}
                                <span class="diff-del">-{f.deletions}</span>
                              </span>
                            </button>
                          )}
                        </For>
                      </aside>

                      <div class="diff-code-pane">
                        <Errored
                          fallback={(err, reset) => (
                            <div class="empty-state-block">
                              <div class="pr-error-stack">
                                <div class="inline-alert inline-alert-danger">
                                  Failed to render diff:{" "}
                                  {err() instanceof Error
                                    ? (err() as Error).message
                                    : String(err())}
                                </div>
                                <button
                                  type="button"
                                  class="btn btn-xs"
                                  onClick={() => reset()}
                                >
                                  <RefreshIcon size={12} />
                                  <span>Retry diff</span>
                                </button>
                              </div>
                            </div>
                          )}
                        >
                        <Show
                          when={currentFileSummary()}
                          fallback={<div class="empty-state">No changed files in this PR.</div>}
                        >
                          {(file) => (
                            <>
                              <div class="diff-file-header">
                                <span class="mono">{file().filename}</span>
                                <span class="badge-muted">{file().status}</span>
                              </div>
                              <Show
                                when={parsedDiffLines().length > 0}
                                fallback={
                                  <div class="empty-state">
                                    Binary file or patch omitted by GitHub API.
                                  </div>
                                }
                              >
                                <div class="diff-table">
                                  <For each={parsedDiffLines()}>
                                    {(line) => {
                                      const commentableLine = () => line.newLine ?? line.oldLine;
                                      const commentSide = () =>
                                        line.kind === "del"
                                          ? ("LEFT" as const)
                                          : ("RIGHT" as const);
                                      const isDraftingHere = () => {
                                        const dr = inlineDraft();
                                        return (
                                          dr &&
                                          dr.path === file().filename &&
                                          dr.line === commentableLine() &&
                                          dr.side === commentSide()
                                        );
                                      };
                                      const lineComments = () =>
                                        line.newLine
                                          ? (inlineCommentsByLine().get(line.newLine) ?? [])
                                          : [];

                                      return (
                                        <>
                                          <div class={`diff-line diff-line-${line.kind}`}>
                                            <span class="diff-gutter-action">
                                              <Show when={line.kind !== "hunk" && commentableLine()}>
                                                <button
                                                  type="button"
                                                  class="diff-add-comment-btn"
                                                  title="Add inline GitHub comment"
                                                  onClick={() =>
                                                    setInlineDraft({
                                                      path: file().filename,
                                                      line: commentableLine()!,
                                                      side: commentSide(),
                                                      body: "",
                                                    })
                                                  }
                                                >
                                                  <PlusIcon size={11} />
                                                </button>
                                              </Show>
                                            </span>
                                            <span class="diff-ln mono tabular">
                                              {line.oldLine ?? ""}
                                            </span>
                                            <span class="diff-ln mono tabular">
                                              {line.newLine ?? ""}
                                            </span>
                                            <span class="diff-code mono">{line.text}</span>
                                          </div>

                                          <Show when={lineComments().length > 0}>
                                            <div class="diff-inline-thread">
                                              <For each={lineComments()}>
                                                {(c) => (
                                                  <div class="diff-inline-comment">
                                                    <div class="diff-inline-comment-head">
                                                      <AvatarBadge
                                                        src={c.authorAvatar}
                                                        name={c.authorLogin}
                                                      />
                                                      <span class="pr-feed-login">
                                                        @{c.authorLogin}
                                                      </span>
                                                      <span class="pr-feed-time tabular">
                                                        {formatRelativeTime(c.createdAt)}
                                                      </span>
                                                    </div>
                                                    <MarkdownBody text={c.body} compact />
                                                  </div>
                                                )}
                                              </For>
                                            </div>
                                          </Show>

                                          <Show when={isDraftingHere()}>
                                            <form
                                              class="inline-comment-composer"
                                              onSubmit={(e) => void handlePostInlineDiffComment(e)}
                                            >
                                              <div class="inline-composer-head">
                                                <span class="mono">
                                                  Comment on {file().filename}:{commentableLine()}{" "}
                                                  as <strong>{effectiveIdentityLabel()}</strong>
                                                </span>
                                                <button
                                                  type="button"
                                                  class="btn btn-ghost btn-xs"
                                                  onClick={() => setInlineDraft(null)}
                                                >
                                                  Cancel
                                                </button>
                                              </div>
                                              <textarea
                                                class="field-textarea"
                                                rows={3}
                                                placeholder="Write an inline review comment (Markdown supported)…"
                                                value={inlineDraft()?.body ?? ""}
                                                onInput={(e) =>
                                                  setInlineDraft((prev) =>
                                                    prev
                                                      ? { ...prev, body: e.currentTarget.value }
                                                      : prev,
                                                  )
                                                }
                                              />
                                              <div class="row-end">
                                                <button
                                                  type="submit"
                                                  class="btn btn-primary btn-xs"
                                                  disabled={
                                                    postingInline() || !inlineDraft()?.body.trim()
                                                  }
                                                >
                                                  <SendIcon size={11} />
                                                  <span>
                                                    {postingInline()
                                                      ? "Posting…"
                                                      : "Post inline comment"}
                                                  </span>
                                                </button>
                                              </div>
                                            </form>
                                          </Show>
                                        </>
                                      );
                                    }}
                                  </For>
                                </div>
                              </Show>
                            </>
                          )}
                        </Show>
                        </Errored>
                      </div>
                    </div>
                  </Show>
                </Show>
              </Show>
            </>
          );
        }}
      </Show>
    </div>
  );
}
