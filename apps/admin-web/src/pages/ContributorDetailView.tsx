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
import { ContributorAvatar, GradeDistributionBar } from "./ContributorsPage";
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
    // Show up to the most recent 28 reviewed PRs in chronological order
    return hist.slice(-28);
  });

  return (
    <div class="page-view contributor-detail-view">
      {/* Header */}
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
              onValueChange={(v) => setRepo(!v || v === ALL_SENTINEL ? "" : v)}
            >
              <SelectTrigger class="sort-select-trigger" aria-label="Filter by repository">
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

          <button
            type="button"
            class="btn btn-xs"
            disabled={loading()}
            onClick={() => setRefreshTick((n) => n + 1)}
          >
            <RefreshIcon size={12} class={loading() ? "spin" : undefined} />
            <span>Refresh</span>
          </button>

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

      <div class="contributors-scroll">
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
              {/* Profile Hero Card */}
              <section class="contrib-card contrib-profile-hero">
                <div class="contrib-profile-identity">
                  <ContributorAvatar src={p().avatarUrl} login={p().login} size="xl" />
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
                      <span>{p().activeDays} active day{p().activeDays === 1 ? "" : "s"}</span>
                      <Show when={p().bestStreakDays > 0}>
                        <span> · best streak {p().bestStreakDays}d</span>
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

                <div class="contrib-profile-grade-box">
                  <Show
                    when={p().avgGrade}
                    fallback={
                      <div class="contrib-unreviewed-pill">No completed reviews yet</div>
                    }
                  >
                    {(g) => (
                      <div class="contrib-grade-hero">
                        <span class={`grade-pill grade-pill-lg ${gradeToneClass(g())}`}>
                          <strong>{g()}</strong>
                          <Show when={p().avgScore !== null}>
                            <span class="tabular">{p().avgScore!.toFixed(2)} / 5</span>
                          </Show>
                        </span>
                        <span class="contrib-grade-hero-sub">
                          Avg across {p().reviewedPrs} reviewed PR
                          {p().reviewedPrs === 1 ? "" : "s"}
                        </span>
                      </div>
                    )}
                  </Show>
                </div>
              </section>

              {/* Profile KPI Strip */}
              <div class="contrib-kpi-strip">
                <div class="contrib-kpi-card">
                  <div class="contrib-kpi-label">Total PRs</div>
                  <div class="contrib-kpi-value tabular">{formatCount(p().totalPrs)}</div>
                  <div class="contrib-kpi-sub tabular">
                    {p().repos.length} repo{p().repos.length === 1 ? "" : "s"}
                  </div>
                </div>

                <div class="contrib-kpi-card">
                  <div class="contrib-kpi-label">Merged</div>
                  <div class="contrib-kpi-value tabular">
                    <span>{formatCount(p().mergedPrs)}</span>
                    <Show when={p().mergeRate !== null}>
                      <span class="contrib-kpi-pill pill-success">{p().mergeRate}%</span>
                    </Show>
                  </div>
                  <div class="contrib-kpi-sub tabular">
                    {p().openPrs} open · {p().closedUnmergedPrs} closed unmerged
                  </div>
                </div>

                <div class="contrib-kpi-card">
                  <div class="contrib-kpi-label">Clean Reviews (A/A+)</div>
                  <div class="contrib-kpi-value tabular">
                    {p().cleanRate !== null ? `${p().cleanRate}%` : "—"}
                  </div>
                  <div class="contrib-kpi-sub tabular">
                    {p().cleanPrs} of {p().reviewedPrs} reviewed PRs
                  </div>
                </div>

                <div class="contrib-kpi-card">
                  <div class="contrib-kpi-label">Findings</div>
                  <div class="contrib-kpi-value tabular">{p().findings.total}</div>
                  <div class="contrib-kpi-sub tabular">
                    {p().findings.p0} P0 · {p().findings.p1} P1 · {p().findings.p2} P2
                  </div>
                </div>

                <div class="contrib-kpi-card">
                  <div class="contrib-kpi-label">AI Review Cost</div>
                  <div class="contrib-kpi-value mono tabular">
                    {formatUsd(p().totalCostUsd)}
                  </div>
                  <div class="contrib-kpi-sub mono tabular">
                    {p().costPerPr !== null ? `${formatUsd(p().costPerPr!)}/PR · ` : ""}
                    {formatTokens(p().totalTokens)} tok
                  </div>
                </div>
              </div>

              {/* Analytics Grid: Score Trajectory + Grade Dist & Repos */}
              <div class="contrib-hero-grid">
                {/* Score Trajectory Chart */}
                <section class="contrib-card">
                  <div class="contrib-card-head">
                    <h3 class="contrib-card-title">Review Score Trajectory</h3>
                    <span class="contrib-card-sub">
                      {scorePoints().length > 0
                        ? `Last ${scorePoints().length} reviewed PR${scorePoints().length === 1 ? "" : "s"} (click a bar to inspect)`
                        : "No reviewed PRs in range"}
                    </span>
                  </div>

                  <Show
                    when={scorePoints().length > 0}
                    fallback={
                      <div class="contrib-empty-chart">
                        Run AI reviews on @{p().login}&apos;s pull requests to see their score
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

                {/* Grade Distribution + Repositories */}
                <section class="contrib-card stack-md">
                  <div>
                    <div class="contrib-card-head">
                      <h3 class="contrib-card-title">Grade Distribution</h3>
                      <span class="contrib-card-sub tabular">
                        {p().totalReviews} total review run{p().totalReviews === 1 ? "" : "s"}
                      </span>
                    </div>
                    <GradeDistributionBar counts={p().gradeCounts} />
                  </div>

                  <Show when={p().repos.length > 0}>
                    <div class="contrib-repo-breakdown">
                      <div class="contrib-sub-heading">Repositories ({p().repos.length})</div>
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
                                  <Show when={r.avgGrade}>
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
                    </div>
                  </Show>
                </section>
              </div>

              {/* Recent Findings Card */}
              <Show when={(data()?.recentFindings.length ?? 0) > 0}>
                <section class="contrib-card">
                  <div class="contrib-card-head">
                    <h3 class="contrib-card-title">Recent Review Findings</h3>
                    <span class="contrib-card-sub">
                      Latest {data()!.recentFindings.length} finding
                      {data()!.recentFindings.length === 1 ? "" : "s"} across reviewed PRs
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
                          <span
                            class={`sev-chip sev-${f.severity.toLowerCase()}`}
                          >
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

              {/* Pull Requests History Table */}
              <section class="contrib-card contrib-table-card">
                <div class="contrib-prs-head">
                  <h3 class="contrib-card-title">
                    Pull Requests ({filteredPrs().length})
                  </h3>
                  <div class="contrib-pr-tabs">
                    <button
                      type="button"
                      class={{ "preset-pill": true, active: prStateTab() === "all" }}
                      onClick={() => setPrStateTab("all")}
                    >
                      All ({data()?.prs.length ?? 0})
                    </button>
                    <button
                      type="button"
                      class={{ "preset-pill": true, active: prStateTab() === "merged" }}
                      onClick={() => setPrStateTab("merged")}
                    >
                      Merged ({p().mergedPrs})
                    </button>
                    <button
                      type="button"
                      class={{ "preset-pill": true, active: prStateTab() === "open" }}
                      onClick={() => setPrStateTab("open")}
                    >
                      Open ({p().openPrs})
                    </button>
                    <button
                      type="button"
                      class={{ "preset-pill": true, active: prStateTab() === "closed" }}
                      onClick={() => setPrStateTab("closed")}
                    >
                      Closed ({p().closedUnmergedPrs})
                    </button>
                  </div>
                </div>

                <Show
                  when={filteredPrs().length > 0}
                  fallback={
                    <div class="empty-state">No pull requests in this state for the selected range.</div>
                  }
                >
                  <div class="contrib-table-wrap">
                    <table class="contrib-table">
                      <thead>
                        <tr>
                          <th>Pull Request</th>
                          <th>State</th>
                          <th>Grade</th>
                          <th>Findings</th>
                          <th>Diff</th>
                          <th>AI Cost</th>
                          <th>Updated</th>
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
                                  fallback={<span class="text-muted">—</span>}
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
                                  fallback={<span class="text-muted">—</span>}
                                >
                                  <div class="contrib-findings-chips">
                                    <Show when={pr.openP0Count > 0}>
                                      <span class="sev-chip sev-p0">P0 {pr.openP0Count}</span>
                                    </Show>
                                    <Show when={pr.openP1Count > 0}>
                                      <span class="sev-chip sev-p1">P1 {pr.openP1Count}</span>
                                    </Show>
                                    <Show when={pr.openP2Count > 0}>
                                      <span class="sev-chip sev-p2">P2 {pr.openP2Count}</span>
                                    </Show>
                                  </div>
                                </Show>
                              </td>
                              <td class="mono tabular">
                                <span class="diff-add">+{pr.additions}</span>{" "}
                                <span class="diff-del">-{pr.deletions}</span>
                              </td>
                              <td class="mono tabular">
                                <Show
                                  when={pr.totalReviewCostUsd > 0 || pr.totalReviewTokens > 0}
                                  fallback={<span class="text-muted">—</span>}
                                >
                                  <span
                                    title={`${formatExactCount(pr.totalReviewTokens)} tokens`}
                                  >
                                    {formatUsd(pr.totalReviewCostUsd)}
                                  </span>
                                </Show>
                              </td>
                              <td class="tabular" title={formatUtcTimestamp(pr.updatedAt)}>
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
            </>
          )}
        </Show>
      </div>
    </div>
  );
}
