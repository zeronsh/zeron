import {
  SegmentedControl,
  SegmentedControlIndicator,
  SegmentedControlItem,
} from "@ui-sdk/solid/segmented-control";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectItemIndicator,
  SelectTrigger,
  SelectValue,
} from "@ui-sdk/solid/select";
import { Tooltip, TooltipContent, TooltipTrigger } from "@ui-sdk/solid/tooltip";
import { createEffect, createMemo, createSignal, For, Show } from "solid-js";
import { fetchContributorProfileApi } from "../api";
import {
  formatCount,
  formatExactCount,
  formatRelativeTime,
  formatTokens,
  formatUsd,
  formatUtcTimestamp,
} from "../format";
import {
  CheckIcon,
  ChevronDownIcon,
  ChevronLeftIcon,
  ExternalLinkIcon,
  FlameIcon,
  GitHubIcon,
  MenuIcon,
  RefreshIcon,
} from "../icons";
import type { ContributorProfileResponse, ContributorRange } from "../types";
import {
  ContributorAvatar,
  GradeDistributionBar,
  gradeTextToneClass,
} from "./ContributorsPage";
import { gradeToneClass } from "./PullRequestsPage";

interface ContributorDetailViewProps {
  login: string;
  onBack: () => void;
  onOpenPr: (repo: string, prNumber: number) => void;
  onOpenMobileNav: () => void;
}

const ALL_SENTINEL = "__all__";

const RANGE_OPTIONS: { value: ContributorRange; label: string }[] = [
  { value: "7d", label: "7d" },
  { value: "30d", label: "30d" },
  { value: "90d", label: "90d" },
  { value: "all", label: "All" },
];

type PrTabState = "all" | "merged" | "open" | "closed";

export function ContributorDetailView(props: ContributorDetailViewProps) {
  const [range, setRange] = createSignal<ContributorRange>("90d");
  const [repo, setRepo] = createSignal("");
  const [prStateTab, setPrStateTab] = createSignal<PrTabState>("all");
  const [refreshTick, setRefreshTick] = createSignal(0);

  const [data, setData] = createSignal<ContributorProfileResponse | null>(null);
  const [loading, setLoading] = createSignal(true);
  const [error, setError] = createSignal<string | null>(null);

  createEffect(
    () => ({
      login: props.login,
      range: range(),
      repo: repo(),
      tick: refreshTick(),
    }),
    ({ login, range: r, repo: rp }) => {
      const controller = new AbortController();
      setLoading(true);
      setError(null);
      fetchContributorProfileApi(
        login,
        {
          range: r,
          repo: rp || undefined,
        },
        controller.signal,
      )
        .then((res) => setData(res))
        .catch((err) => {
          if (err instanceof DOMException && err.name === "AbortError") return;
          setError(err instanceof Error ? err.message : String(err));
          setData(null);
        })
        .finally(() => {
          if (!controller.signal.aborted) setLoading(false);
        });
      return () => controller.abort();
    },
  );

  const profile = () => data()?.profile ?? null;
  const repoOptions = createMemo(() => {
    const opts = [{ value: ALL_SENTINEL, label: "All repositories" }];
    for (const r of data()?.repos ?? []) {
      opts.push({ value: r, label: r });
    }
    return opts;
  });

  const filteredPrs = createMemo(() => {
    const all = data()?.prs ?? [];
    const st = prStateTab();
    if (st === "all") return all;
    return all.filter((pr) => pr.state === st);
  });

  const scorePoints = createMemo(() => {
    const hist = data()?.scoreHistory ?? [];
    return hist.slice(-28);
  });

  return (
    <div class="page-view contributor-detail-view">
      {/* 52px Page Header */}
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
            <span>Contributors</span>
          </button>

          <span class="page-crumb-sep" aria-hidden="true">/</span>
          <span class="page-crumb-sub mono">@{props.login}</span>
        </div>

        <div class="page-header-right">
          <SegmentedControl
            class="seg-sans"
            value={range()}
            onValueChange={(v) => {
              if (v) setRange(v as ContributorRange);
            }}
            aria-label="Time range"
          >
            <SegmentedControlIndicator />
            <For each={RANGE_OPTIONS}>
              {(opt) => (
                <SegmentedControlItem value={opt.value}>{opt.label}</SegmentedControlItem>
              )}
            </For>
          </SegmentedControl>

          <Show when={(data()?.repos.length ?? 0) > 1}>
            <Select
              value={repo() || ALL_SENTINEL}
              items={repoOptions()}
              modal={false}
              onValueChange={(v) => setRepo(!v || v === ALL_SENTINEL ? "" : v)}
            >
              <SelectTrigger
                class={{ "facet-select-trigger": true, active: Boolean(repo()) }}
                aria-label="Filter by repository"
              >
                <GitHubIcon size={12} />
                <SelectValue>{repo() || "All repositories"}</SelectValue>
                <ChevronDownIcon size={11} />
              </SelectTrigger>
              <SelectContent>
                <For each={repoOptions()}>
                  {(opt) => (
                    <SelectItem value={opt.value}>
                      <SelectItemIndicator>
                        <CheckIcon size={12} />
                      </SelectItemIndicator>
                      <span>{opt.label}</span>
                    </SelectItem>
                  )}
                </For>
              </SelectContent>
            </Select>
          </Show>

          <Tooltip delay={350}>
            <TooltipTrigger
              render={(tProps) => (
                <button
                  {...tProps}
                  type="button"
                  class="btn btn-ghost btn-icon"
                  aria-label="Refresh profile"
                  disabled={loading()}
                  onClick={() => setRefreshTick((n) => n + 1)}
                >
                  <RefreshIcon size={14} class={loading() ? "spin" : undefined} />
                </button>
              )}
            />
            <TooltipContent side="bottom">Refresh</TooltipContent>
          </Tooltip>

          <a
            href={`https://github.com/${encodeURIComponent(props.login)}`}
            target="_blank"
            rel="noopener noreferrer"
            class="btn btn-ghost btn-xs"
          >
            <GitHubIcon size={13} />
            <span>GitHub</span>
            <ExternalLinkIcon size={11} />
          </a>
        </div>
      </header>

      <div class="contrib-detail-scroll">
        <Show
          when={!loading() && profile()}
          fallback={
            <div class="empty-state-block">
              <Show
                when={error()}
                fallback={
                  <div class="pr-loading-state">
                    <RefreshIcon size={14} class="spin" />
                    <span>Loading @{props.login} profile…</span>
                  </div>
                }
              >
                {(err) => (
                  <div class="pr-error-stack">
                    <div class="inline-alert inline-alert-danger">{err()}</div>
                    <button
                      type="button"
                      class="btn btn-xs"
                      onClick={() => setRefreshTick((n) => n + 1)}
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
          {(p) => (
            <>
              {/* Borderless Profile Identity Band */}
              <section class="contrib-profile-band">
                <div class="contrib-profile-identity">
                  <ContributorAvatar src={p().avatarUrl} login={p().login} size="lg" />
                  <div class="contrib-profile-meta">
                    <div class="contrib-profile-name-row">
                      <h2 class="contrib-profile-login">@{p().login}</h2>
                      <Show when={p().isBot}>
                        <span class="badge-muted">bot</span>
                      </Show>
                      <Show when={p().streakDays > 0}>
                        <span
                          class={{ "contrib-streak-pill": true, hot: p().streakDays >= 3 }}
                          title={`Best streak: ${p().bestStreakDays}d`}
                        >
                          <FlameIcon size={11} />
                          <span>{p().streakDays}d streak</span>
                        </span>
                      </Show>
                    </div>
                    <div class="contrib-profile-sub">
                      <span>
                        {p().activeDays} active day{p().activeDays === 1 ? "" : "s"}
                      </span>
                      <Show when={p().bestStreakDays > 0}>
                        <span> · best {p().bestStreakDays}d</span>
                      </Show>
                      <span> · </span>
                      <span class="mono tabular">
                        <span class="diff-add">+{formatCount(p().totalAdditions)}</span>{" "}
                        <span class="diff-del">-{formatCount(p().totalDeletions)}</span>
                      </span>
                      <Show when={p().avgPrSize > 0}>
                        <span> (avg {formatCount(p().avgPrSize)} lines/PR)</span>
                      </Show>
                      <Show when={p().lastActiveAt > 0}>
                        <span> · active </span>
                        <span title={formatUtcTimestamp(p().lastActiveAt)}>
                          {formatRelativeTime(p().lastActiveAt)}
                        </span>
                      </Show>
                    </div>
                  </div>
                </div>

                <div class="contrib-grade-hero">
                  <Show
                    when={p().avgGrade}
                    fallback={<span class="contrib-muted">No completed reviews yet</span>}
                  >
                    {(g) => (
                      <>
                        <span class={`grade-pill grade-pill-lg ${gradeToneClass(g())}`}>
                          <strong>{g()}</strong>
                          <Show when={p().avgScore !== null}>
                            <span class="tabular">{p().avgScore!.toFixed(2)} / 5</span>
                          </Show>
                        </span>
                        <span class="contrib-grade-hero-sub">
                          {p().reviewedPrs} reviewed PR{p().reviewedPrs === 1 ? "" : "s"} ·{" "}
                          {p().totalReviews} run{p().totalReviews === 1 ? "" : "s"}
                        </span>
                      </>
                    )}
                  </Show>
                </div>
              </section>

              {/* Open Typographic Metrics Band */}
              <section class="overview-band contrib-overview-band" aria-label="Author metrics">
                <div class="metrics-row">
                  <div class="metric-item">
                    <span class="metric-label">Total PRs</span>
                    <div class="metric-value-stack">
                      <span class="metric-value tabular">{formatCount(p().totalPrs)}</span>
                      <span class="metric-sub tabular">
                        {p().repos.length} repo{p().repos.length === 1 ? "" : "s"}
                      </span>
                    </div>
                  </div>

                  <div class="metric-item">
                    <span class="metric-label">Merged</span>
                    <div class="metric-value-stack">
                      <span class="metric-value tabular">{formatCount(p().mergedPrs)}</span>
                      <Show when={p().mergeRate !== null}>
                        <span class="metric-sub tabular">
                          {p().mergeRate}% · {p().openPrs} open
                        </span>
                      </Show>
                    </div>
                  </div>

                  <div class="metric-item">
                    <span class="metric-label">Avg grade</span>
                    <div class="metric-value-stack">
                      <span class={`metric-value tabular ${gradeTextToneClass(p().avgGrade)}`}>
                        {p().avgGrade ?? "—"}
                      </span>
                      <Show when={p().avgScore !== null}>
                        <span class="metric-sub tabular">{p().avgScore!.toFixed(2)} / 5</span>
                      </Show>
                    </div>
                  </div>

                  <div class="metric-item">
                    <span class="metric-label">Clean rate</span>
                    <div class="metric-value-stack">
                      <span class="metric-value tabular">
                        {p().cleanRate !== null ? `${p().cleanRate}%` : "—"}
                      </span>
                      <Show when={p().findings.total > 0}>
                        <span class="metric-sub tabular">
                          {p().findings.p0} P0 · {p().findings.p1} P1 · {p().findings.p2} P2
                        </span>
                      </Show>
                    </div>
                  </div>

                  <div
                    class="metric-item"
                    title={
                      p().totalTokens > 0
                        ? `${formatExactCount(p().totalTokens)} total tokens`
                        : undefined
                    }
                  >
                    <span class="metric-label">AI spend</span>
                    <div class="metric-value-stack">
                      <span class="metric-value tabular">
                        {p().totalCostUsd > 0 || p().totalTokens > 0
                          ? formatUsd(p().totalCostUsd)
                          : "—"}
                      </span>
                      <Show when={p().totalTokens > 0}>
                        <span class="metric-sub tabular">
                          {p().costPerPr !== null ? `${formatUsd(p().costPerPr!)}/PR · ` : ""}
                          {formatTokens(p().totalTokens)} tok
                        </span>
                      </Show>
                    </div>
                  </div>
                </div>

                <div class="contrib-grade-widget">
                  <div class="activity-chart-head">
                    <span class="activity-chart-label">Review grades</span>
                    <span class="activity-chart-readout">
                      {p().reviewedPrs} / {p().totalPrs} reviewed
                    </span>
                  </div>
                  <GradeDistributionBar counts={p().gradeCounts} compact />
                </div>
              </section>

              {/* Insights Split: Score Trajectory + Repositories */}
              <div class="contrib-detail-body">
                <div class="contrib-insights-grid">
                  {/* Score Trajectory Chart */}
                  <section class="contrib-panel">
                    <div class="contrib-panel-head">
                      <h3 class="contrib-panel-title">Review score trajectory</h3>
                      <span class="contrib-panel-sub">
                        {scorePoints().length > 0
                          ? `Last ${scorePoints().length} reviewed PR${scorePoints().length === 1 ? "" : "s"}`
                          : "No reviewed PRs in range"}
                      </span>
                    </div>

                    <Show
                      when={scorePoints().length > 0}
                      fallback={
                        <div class="contrib-empty-chart">
                          Run AI reviews on @{p().login}&apos;s pull requests to chart score
                          history over time.
                        </div>
                      }
                    >
                      <div class="score-chart-wrap">
                        <div class="score-chart-bars">
                          <For each={scorePoints()}>
                            {(pt) => {
                              const pct = () => Math.max(8, Math.round((pt.score / 5) * 100));
                              return (
                                <button
                                  type="button"
                                  class="score-bar-col"
                                  title={`${pt.repo}#${pt.prNumber}: ${pt.title}\nGrade ${pt.grade} (${pt.score.toFixed(1)}/5) · ${pt.state}`}
                                  onClick={() => props.onOpenPr(pt.repo, pt.prNumber)}
                                >
                                  <span class="score-bar-val mono tabular">
                                    {pt.score.toFixed(1)}
                                  </span>
                                  <span class="score-bar-track">
                                    <span
                                      class={`score-bar-fill ${gradeToneClass(pt.grade)}`}
                                      style={{ height: `${pct()}%` }}
                                    />
                                  </span>
                                  <span class="score-bar-label mono">#{pt.prNumber}</span>
                                </button>
                              );
                            }}
                          </For>
                        </div>
                      </div>
                    </Show>
                  </section>

                  {/* Repositories Breakdown */}
                  <section class="contrib-panel">
                    <div class="contrib-panel-head">
                      <h3 class="contrib-panel-title">Repositories</h3>
                      <span class="contrib-panel-sub tabular">
                        {p().repos.length} repo{p().repos.length === 1 ? "" : "s"}
                      </span>
                    </div>

                    <Show
                      when={p().repos.length > 0}
                      fallback={<div class="contrib-empty-chart">No synced repositories.</div>}
                    >
                      <div class="contrib-repo-list">
                        <For each={p().repos}>
                          {(r) => {
                            const mergedPct = () =>
                              r.totalPrs > 0 ? Math.round((r.mergedPrs / r.totalPrs) * 100) : 0;
                            return (
                              <div class="contrib-repo-row">
                                <div class="contrib-repo-left">
                                  <span class="mono contrib-repo-name">{r.repo}</span>
                                  <span class="contrib-repo-nums tabular">
                                    {r.mergedPrs} merged / {r.totalPrs} total ({mergedPct()}%)
                                  </span>
                                </div>
                                <div class="contrib-repo-right">
                                  <Show
                                    when={r.avgGrade}
                                    fallback={<span class="contrib-muted">—</span>}
                                  >
                                    {(g) => (
                                      <span
                                        class={`grade-pill grade-pill-xs ${gradeToneClass(g())}`}
                                      >
                                        {g()}
                                      </span>
                                    )}
                                  </Show>
                                </div>
                              </div>
                            );
                          }}
                        </For>
                      </div>
                    </Show>
                  </section>
                </div>

                {/* Recent Findings */}
                <Show when={(data()?.recentFindings.length ?? 0) > 0}>
                  <section class="contrib-panel">
                    <div class="contrib-panel-head">
                      <h3 class="contrib-panel-title">Recent review findings</h3>
                      <span class="contrib-panel-sub">
                        Latest {data()!.recentFindings.length} finding
                        {data()!.recentFindings.length === 1 ? "" : "s"}
                      </span>
                    </div>
                    <div class="contrib-findings-list">
                      <For each={data()!.recentFindings}>
                        {(f) => (
                          <button
                            type="button"
                            class="contrib-finding-row"
                            onClick={() => props.onOpenPr(f.repo, f.prNumber)}
                          >
                            <span class={`sev-pill sev-${f.severity.toLowerCase()}`}>
                              {f.severity}
                            </span>
                            <div class="contrib-finding-main">
                              <div class="contrib-finding-title">{f.title}</div>
                              <div class="contrib-finding-meta mono">
                                <span>
                                  {f.repo}#{f.prNumber}
                                </span>
                                <Show when={f.path}>
                                  <span>
                                    {" "}
                                    · {f.path}
                                    {f.line > 0 ? `:${f.line}` : ""}
                                  </span>
                                </Show>
                              </div>
                            </div>
                            <span class="contrib-finding-time tabular">
                              {formatRelativeTime(f.createdAt)}
                            </span>
                          </button>
                        )}
                      </For>
                    </div>
                  </section>
                </Show>

                {/* Pull Requests History */}
                <section class="contrib-panel contrib-panel-table">
                  <div class="contrib-prs-head">
                    <h3 class="contrib-panel-title">
                      Pull Requests ({filteredPrs().length})
                    </h3>
                    <SegmentedControl
                      class="seg-sans"
                      value={prStateTab()}
                      onValueChange={(v) => {
                        if (v) setPrStateTab(v as PrTabState);
                      }}
                      aria-label="Filter pull requests by state"
                    >
                      <SegmentedControlIndicator />
                      <SegmentedControlItem value="all">
                        All ({data()?.prs.length ?? 0})
                      </SegmentedControlItem>
                      <SegmentedControlItem value="merged">
                        Merged ({p().mergedPrs})
                      </SegmentedControlItem>
                      <SegmentedControlItem value="open">
                        Open ({p().openPrs})
                      </SegmentedControlItem>
                      <SegmentedControlItem value="closed">
                        Closed ({p().closedUnmergedPrs})
                      </SegmentedControlItem>
                    </SegmentedControl>
                  </div>

                  <Show
                    when={filteredPrs().length > 0}
                    fallback={
                      <div class="contrib-empty-inline">
                        No pull requests in this state for the selected range.
                      </div>
                    }
                  >
                    <div class="contrib-table-wrap">
                      <table class="contrib-table contrib-detail-table">
                        <thead>
                          <tr>
                            <th>Pull Request</th>
                            <th>State</th>
                            <th>Grade</th>
                            <th>Findings</th>
                            <th class="is-num">Diff</th>
                            <th class="is-num">AI Cost</th>
                            <th class="is-num">Updated</th>
                          </tr>
                        </thead>
                        <tbody>
                          <For each={filteredPrs()}>
                            {(pr) => (
                              <tr
                                class="contrib-row"
                                tabindex="0"
                                onClick={() => props.onOpenPr(pr.repo, pr.prNumber)}
                                onKeyDown={(e) => {
                                  if (e.key === "Enter" || e.key === " ") {
                                    e.preventDefault();
                                    props.onOpenPr(pr.repo, pr.prNumber);
                                  }
                                }}
                              >
                                <td>
                                  <div class="contrib-pr-title-cell">
                                    <span class="mono contrib-pr-ref">
                                      {pr.repo}#{pr.prNumber}
                                    </span>
                                    <span class="contrib-pr-title">{pr.title}</span>
                                  </div>
                                </td>
                                <td>
                                  <span
                                    class={`pr-state-pill pr-state-pill-${pr.draft ? "draft" : pr.state}`}
                                  >
                                    {pr.draft ? "Draft" : pr.state}
                                  </span>
                                </td>
                                <td>
                                  <Show
                                    when={pr.latestGrade}
                                    fallback={<span class="contrib-muted">—</span>}
                                  >
                                    {(g) => (
                                      <span class={`grade-pill ${gradeToneClass(g())}`}>
                                        <strong>{g()}</strong>
                                        <Show when={pr.latestScore !== null}>
                                          <span class="tabular">{pr.latestScore!.toFixed(1)}</span>
                                        </Show>
                                      </span>
                                    )}
                                  </Show>
                                </td>
                                <td>
                                  <Show
                                    when={
                                      pr.openP0Count > 0 ||
                                      pr.openP1Count > 0 ||
                                      pr.openP2Count > 0
                                    }
                                    fallback={<span class="contrib-muted">—</span>}
                                  >
                                    <div class="contrib-findings-chips">
                                      <Show when={pr.openP0Count > 0}>
                                        <span class="sev-pill sev-p0">P0 {pr.openP0Count}</span>
                                      </Show>
                                      <Show when={pr.openP1Count > 0}>
                                        <span class="sev-pill sev-p1">P1 {pr.openP1Count}</span>
                                      </Show>
                                      <Show when={pr.openP2Count > 0}>
                                        <span class="sev-pill sev-p2">P2 {pr.openP2Count}</span>
                                      </Show>
                                    </div>
                                  </Show>
                                </td>
                                <td class="is-num mono tabular">
                                  <span class="diff-add">+{pr.additions}</span>{" "}
                                  <span class="diff-del">-{pr.deletions}</span>
                                </td>
                                <td class="is-num mono tabular">
                                  <Show
                                    when={pr.totalReviewCostUsd > 0 || pr.totalReviewTokens > 0}
                                    fallback={<span class="contrib-muted">—</span>}
                                  >
                                    <span
                                      title={`${formatExactCount(pr.totalReviewTokens)} tokens`}
                                    >
                                      {formatUsd(pr.totalReviewCostUsd)}
                                    </span>
                                  </Show>
                                </td>
                                <td
                                  class="is-num tabular contrib-updated-cell"
                                  title={formatUtcTimestamp(pr.updatedAt)}
                                >
                                  {formatRelativeTime(pr.updatedAt)}
                                </td>
                              </tr>
                            )}
                          </For>
                        </tbody>
                      </table>
                    </div>
                  </Show>
                </section>
              </div>
            </>
          )}
        </Show>
      </div>
    </div>
  );
}
