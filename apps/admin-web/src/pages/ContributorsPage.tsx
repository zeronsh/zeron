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
import { fetchContributorsApi } from "../api";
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
  CloseIcon,
  FlameIcon,
  GitHubIcon,
  MenuIcon,
  RefreshIcon,
  SearchIcon,
  UsersIcon,
} from "../icons";
import type {
  ContributorGradeCounts,
  ContributorListResponse,
  ContributorRange,
  ContributorSort,
  ContributorWeeklyBucket,
} from "../types";
import { gradeToneClass } from "./PullRequestsPage";

interface ContributorsPageProps {
  onOpenContributor: (login: string) => void;
  onOpenPrs: () => void;
  onOpenMobileNav: () => void;
}

const ALL_SENTINEL = "__all__";

const RANGE_OPTIONS: { value: ContributorRange; label: string; crumb: string }[] = [
  { value: "7d", label: "7d", crumb: "Last 7 days" },
  { value: "30d", label: "30d", crumb: "Last 30 days" },
  { value: "90d", label: "90d", crumb: "Last 90 days" },
  { value: "all", label: "All", crumb: "All time" },
];

const SORT_OPTIONS: { value: ContributorSort; label: string }[] = [
  { value: "merged", label: "Most merged" },
  { value: "total", label: "Most PRs" },
  { value: "score", label: "Highest avg score" },
  { value: "reviewed", label: "Most reviewed" },
  { value: "cost", label: "Highest AI spend" },
  { value: "recent", label: "Recently active" },
];

export function gradeTextToneClass(grade: string | null | undefined): string {
  if (!grade) return "";
  if (grade.startsWith("A")) return "grade-text-a";
  if (grade.startsWith("B")) return "grade-text-b";
  if (grade.startsWith("C")) return "grade-text-c";
  return "grade-text-df";
}

export function ContributorAvatar(props: {
  src: string | null;
  login: string;
  size?: "sm" | "md" | "lg" | "xl";
}) {
  const cls = () => `contrib-avatar contrib-avatar-${props.size ?? "sm"}`;
  return (
    <Show
      when={props.src}
      fallback={
        <span class={`${cls()} contrib-avatar-fallback`} aria-hidden="true">
          {(props.login || "?").slice(0, 1).toUpperCase()}
        </span>
      }
    >
      {(src) => <img src={src()} alt={`@${props.login}`} class={cls()} />}
    </Show>
  );
}

export function GradeDistributionBar(props: {
  counts: ContributorGradeCounts;
  compact?: boolean;
}) {
  const segments = createMemo(() => {
    const c = props.counts;
    const total = c.aPlus + c.a + c.b + c.c + c.d + c.f;
    const items = [
      { key: "aPlus", label: "A+", count: c.aPlus, cls: "grade-seg-aplus" },
      { key: "a", label: "A", count: c.a, cls: "grade-seg-a" },
      { key: "b", label: "B", count: c.b, cls: "grade-seg-b" },
      { key: "c", label: "C", count: c.c, cls: "grade-seg-c" },
      { key: "d", label: "D", count: c.d, cls: "grade-seg-d" },
      { key: "f", label: "F", count: c.f, cls: "grade-seg-f" },
    ];
    return {
      total,
      items: items.map((item) => ({
        ...item,
        pct: total > 0 ? Math.round((item.count / total) * 100) : 0,
      })),
    };
  });

  return (
    <div class={{ "grade-dist-wrap": true, compact: Boolean(props.compact) }}>
      <div class="grade-dist-bar" role="img" aria-label="Review grade distribution">
        <Show
          when={segments().total > 0}
          fallback={<span class="grade-dist-empty" style={{ width: "100%" }} />}
        >
          <For each={segments().items}>
            {(seg) => (
              <Show when={seg.count > 0}>
                <span
                  class={`grade-dist-seg ${seg.cls}`}
                  style={{ width: `${(seg.count / segments().total) * 100}%` }}
                  title={`${seg.label}: ${seg.count} PR${seg.count === 1 ? "" : "s"} (${seg.pct}%)`}
                />
              </Show>
            )}
          </For>
        </Show>
      </div>
      <div class="grade-dist-legend">
        <For each={segments().items}>
          {(seg) => (
            <span
              class={{ "grade-legend-item": true, muted: seg.count === 0 }}
              title={`${seg.label}: ${seg.count} (${seg.pct}%)`}
            >
              <span class={`grade-legend-dot ${seg.cls}`} />
              <span class="grade-legend-label">{seg.label}</span>
              <span class="grade-legend-val mono tabular">{seg.count}</span>
            </span>
          )}
        </For>
      </div>
    </div>
  );
}

function WeeklySparkline(props: { buckets: readonly ContributorWeeklyBucket[] }) {
  const maxVal = createMemo(() => {
    let m = 1;
    for (const b of props.buckets) {
      if (b.total > m) m = b.total;
    }
    return m;
  });

  return (
    <svg
      class="contrib-sparkline"
      viewBox="0 0 72 20"
      width="72"
      height="20"
      aria-label="8-week PR trend"
    >
      <For each={props.buckets}>
        {(b, idx) => {
          const x = () => idx() * 9 + 1;
          const totalH = () => (b.total > 0 ? Math.max(3, Math.round((b.total / maxVal()) * 16)) : 2);
          const mergedH = () =>
            b.merged > 0 ? Math.max(3, Math.round((b.merged / maxVal()) * 16)) : 0;
          return (
            <g>
              <rect
                x={x()}
                y={18 - totalH()}
                width="6"
                height={totalH()}
                rx="1.5"
                class={b.total > 0 ? "spark-bar-total" : "spark-bar-empty"}
              />
              <Show when={mergedH() > 0}>
                <rect
                  x={x()}
                  y={18 - mergedH()}
                  width="6"
                  height={mergedH()}
                  rx="1.5"
                  class="spark-bar-merged"
                />
              </Show>
            </g>
          );
        }}
      </For>
    </svg>
  );
}

export function ContributorsPage(props: ContributorsPageProps) {
  const [range, setRange] = createSignal<ContributorRange>("90d");
  const [repo, setRepo] = createSignal("");
  const [sort, setSort] = createSignal<ContributorSort>("merged");
  const [includeBots, setIncludeBots] = createSignal(false);
  const [searchDraft, setSearchDraft] = createSignal("");
  const [searchQuery, setSearchQuery] = createSignal("");
  const [refreshTick, setRefreshTick] = createSignal(0);

  const [data, setData] = createSignal<ContributorListResponse | null>(null);
  const [loading, setLoading] = createSignal(true);
  const [error, setError] = createSignal<string | null>(null);

  createEffect(
    () => searchDraft(),
    (draft) => {
      if (draft === searchQuery()) return;
      const timer = setTimeout(() => setSearchQuery(draft), 200);
      return () => clearTimeout(timer);
    },
  );

  createEffect(
    () => ({
      range: range(),
      repo: repo(),
      sort: sort(),
      includeBots: includeBots(),
      q: searchQuery(),
      tick: refreshTick(),
    }),
    ({ range: r, repo: rp, sort: s, includeBots: bots, q }) => {
      const controller = new AbortController();
      setLoading(true);
      setError(null);
      fetchContributorsApi(
        {
          range: r,
          repo: rp || undefined,
          sort: s,
          includeBots: bots,
          q: q.trim() || undefined,
        },
        controller.signal,
      )
        .then((res) => {
          setData(res);
        })
        .catch((err) => {
          if (err instanceof DOMException && err.name === "AbortError") return;
          setError(err instanceof Error ? err.message : String(err));
        })
        .finally(() => {
          if (!controller.signal.aborted) setLoading(false);
        });
      return () => controller.abort();
    },
  );

  const items = () => data()?.items ?? [];
  const summary = () => data()?.summary ?? null;

  const rangeCrumb = createMemo(
    () => RANGE_OPTIONS.find((r) => r.value === range())?.crumb ?? "Last 90 days",
  );

  const repoOptions = createMemo(() => {
    const opts = [{ value: ALL_SENTINEL, label: "All repositories" }];
    for (const r of data()?.repos ?? []) {
      opts.push({ value: r, label: r });
    }
    return opts;
  });

  const maxTotalPrs = createMemo(() => {
    let m = 1;
    for (const c of items()) {
      if (c.totalPrs > m) m = c.totalPrs;
    }
    return m;
  });

  const hasActiveFilters = createMemo(() =>
    Boolean(repo() || searchQuery().trim() || includeBots()),
  );

  return (
    <div class="page-view contributors-page">
      {/* 52px Page Header (matches PullRequestsPage & ErrorsPage) */}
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

          <div class="page-breadcrumb">
            <h1 class="page-title">Contributors</h1>
            <span class="page-crumb-sep" aria-hidden="true">/</span>
            <span class="page-crumb-sub">{rangeCrumb()}</span>
          </div>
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

          <Tooltip delay={350}>
            <TooltipTrigger
              render={(tProps) => (
                <button
                  {...tProps}
                  type="button"
                  class="btn btn-ghost btn-icon"
                  aria-label="Refresh contributors"
                  disabled={loading()}
                  onClick={() => setRefreshTick((n) => n + 1)}
                >
                  <RefreshIcon size={14} class={loading() ? "spin" : undefined} />
                </button>
              )}
            />
            <TooltipContent side="bottom">Refresh</TooltipContent>
          </Tooltip>
        </div>
      </header>

      {/* Open Typographic Overview Band (zero boxes, matches ErrorsPage & PullRequestsPage) */}
      <section class="overview-band contrib-overview-band" aria-label="Contributors summary">
        <div class="metrics-row">
          <div class="metric-item">
            <span class="metric-label">Contributors</span>
            <div class="metric-value-stack">
              <span class="metric-value tabular">
                {summary() ? formatCount(summary()!.totalContributors) : "—"}
              </span>
              <Show when={summary()}>
                {(s) => (
                  <span class="metric-sub tabular">{formatCount(s().totalPrs)} PRs</span>
                )}
              </Show>
            </div>
          </div>

          <div
            class="metric-item"
            title={
              summary()
                ? `${summary()!.mergedPrs} merged · ${summary()!.openPrs} open · ${summary()!.closedUnmergedPrs} closed unmerged`
                : undefined
            }
          >
            <span class="metric-label">Merged</span>
            <div class="metric-value-stack">
              <span class="metric-value tabular">
                {summary() ? formatCount(summary()!.mergedPrs) : "—"}
              </span>
              <Show when={summary()?.mergeRate !== null && summary()?.mergeRate !== undefined}>
                <span class="metric-sub tabular">{summary()!.mergeRate}%</span>
              </Show>
            </div>
          </div>

          <div
            class="metric-item"
            title={
              summary()
                ? `Average review score across ${summary()!.reviewedPrs} reviewed PRs`
                : undefined
            }
          >
            <span class="metric-label">Avg grade</span>
            <div class="metric-value-stack">
              <span
                class={`metric-value tabular ${gradeTextToneClass(summary()?.avgGrade)}`}
              >
                {summary()?.avgGrade ?? "—"}
              </span>
              <Show when={summary()?.avgScore !== null && summary()?.avgScore !== undefined}>
                <span class="metric-sub tabular">
                  {summary()!.avgScore!.toFixed(2)} / 5
                </span>
              </Show>
            </div>
          </div>

          <div
            class="metric-item"
            title={
              summary()
                ? `Findings: ${summary()!.findings.p0} P0 · ${summary()!.findings.p1} P1 · ${summary()!.findings.p2} P2`
                : undefined
            }
          >
            <span class="metric-label">Clean rate</span>
            <div class="metric-value-stack">
              <span class="metric-value tabular">
                {summary()?.cleanRate !== null && summary()?.cleanRate !== undefined
                  ? `${summary()!.cleanRate}%`
                  : "—"}
              </span>
              <Show when={summary() && summary()!.findings.total > 0}>
                <span class="metric-sub tabular">
                  {summary()!.findings.p0} P0 · {summary()!.findings.p1} P1 ·{" "}
                  {summary()!.findings.p2} P2
                </span>
              </Show>
            </div>
          </div>

          <div
            class="metric-item"
            title={
              summary() && summary()!.totalTokens > 0
                ? `${formatExactCount(summary()!.totalTokens)} total tokens`
                : undefined
            }
          >
            <span class="metric-label">AI spend</span>
            <div class="metric-value-stack">
              <span class="metric-value tabular">
                {summary() && (summary()!.totalCostUsd > 0 || summary()!.totalTokens > 0)
                  ? formatUsd(summary()!.totalCostUsd)
                  : "—"}
              </span>
              <Show when={summary() && summary()!.totalTokens > 0}>
                <span class="metric-sub tabular">
                  {summary()!.costPerPr !== null
                    ? `${formatUsd(summary()!.costPerPr!)}/PR · `
                    : ""}
                  {formatTokens(summary()!.totalTokens)} tok
                </span>
              </Show>
            </div>
          </div>
        </div>

        {/* Inline Borderless Grade Distribution Widget (matches ErrorsPage activity chart slot) */}
        <Show when={summary()}>
          {(s) => (
            <div class="contrib-grade-widget">
              <div class="activity-chart-head">
                <span class="activity-chart-label">Review grades</span>
                <span class="activity-chart-readout">
                  {formatCount(s().reviewedPrs)} / {formatCount(s().totalPrs)} reviewed
                </span>
              </div>
              <GradeDistributionBar counts={s().gradeCounts} compact />
            </div>
          )}
        </Show>
      </section>

      {/* Single-Row Native Filter & Search Bar */}
      <div class="filter-bar" role="region" aria-label="Filter contributors">
        <div class="filter-bar-left">
          <div class="inline-search">
            <SearchIcon size={13} class="inline-search-icon" />
            <input
              type="search"
              class="inline-search-input"
              placeholder="Filter @contributor or repo…"
              aria-label="Filter contributors"
              value={searchDraft()}
              onInput={(e) => setSearchDraft(e.currentTarget.value)}
            />
            <Show when={searchDraft().length > 0}>
              <button
                type="button"
                class="search-clear-btn"
                aria-label="Clear search"
                onClick={() => {
                  setSearchDraft("");
                  setSearchQuery("");
                }}
              >
                <CloseIcon size={12} />
              </button>
            </Show>
          </div>

          <Select
            value={repo() || ALL_SENTINEL}
            items={repoOptions()}
            modal={false}
            onValueChange={(v) => setRepo(!v || v === ALL_SENTINEL ? "" : v)}
          >
            <SelectTrigger
              class={{
                "facet-select-trigger": true,
                active: Boolean(repo()),
              }}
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

          <button
            type="button"
            class={{ "facet-select-trigger": true, "contrib-bot-toggle": true, active: includeBots() }}
            aria-pressed={includeBots() ? "true" : "false"}
            onClick={() => setIncludeBots((v) => !v)}
          >
            Include bots
          </button>

          <Show when={hasActiveFilters()}>
            <button
              type="button"
              class="filter-reset-btn"
              onClick={() => {
                setRepo("");
                setSearchDraft("");
                setSearchQuery("");
                setIncludeBots(false);
              }}
            >
              Reset
            </button>
          </Show>
        </div>

        <div class="filter-bar-right">
          <span class="filter-count tabular">
            {formatCount(items().length)}{" "}
            {items().length === 1 ? "contributor" : "contributors"}
          </span>

          <Select
            value={sort()}
            items={SORT_OPTIONS}
            modal={false}
            onValueChange={(v) => {
              if (v) setSort(v as ContributorSort);
            }}
          >
            <SelectTrigger class="sort-select-trigger" aria-label="Sort contributors">
              <SelectValue>
                {SORT_OPTIONS.find((s) => s.value === sort())?.label ?? "Most merged"}
              </SelectValue>
              <ChevronDownIcon size={11} />
            </SelectTrigger>
            <SelectContent>
              <For each={SORT_OPTIONS}>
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
        </div>
      </div>

      {/* Full-Bleed Contributors Ledger */}
      <div class="contrib-ledger-scroll">
        <Show when={error()}>
          {(err) => <div class="inline-alert inline-alert-danger m-16">{err()}</div>}
        </Show>

        <Show
          when={items().length > 0}
          fallback={
            <div class="empty-state-block">
              <div class="empty-state-icon">
                <UsersIcon size={20} />
              </div>
              <div class="empty-state-title">
                {loading() ? "Loading contributor profiles…" : "No contributors found"}
              </div>
              <p class="empty-state-desc">
                {hasActiveFilters()
                  ? "No PR authors match your current filters or time range."
                  : "Sync pull requests and run AI reviews to track author merge rates, grades, scores, and review spend."}
              </p>
              <Show when={!loading() && !hasActiveFilters()}>
                <button type="button" class="btn btn-primary" onClick={() => props.onOpenPrs()}>
                  Go to Pull Requests
                </button>
              </Show>
            </div>
          }
        >
          <div class="contrib-table-wrap">
            <table class={{ "contrib-table": true, "is-reloading": loading() }}>
              <thead>
                <tr>
                  <th class="col-rank">#</th>
                  <th class="col-person">Contributor</th>
                  <th class="col-prs">
                    <button
                      type="button"
                      class={{ "th-sort-btn": true, active: sort() === "merged" }}
                      onClick={() => setSort("merged")}
                    >
                      Merged / Total
                    </button>
                  </th>
                  <th class="col-trend">8w Activity</th>
                  <th class="col-streak is-num">Streak</th>
                  <th class="is-num col-compact">Open</th>
                  <th class="is-num col-compact">
                    <button
                      type="button"
                      class={{ "th-sort-btn": true, active: sort() === "reviewed" }}
                      onClick={() => setSort("reviewed")}
                    >
                      Reviewed
                    </button>
                  </th>
                  <th class="col-grade">
                    <button
                      type="button"
                      class={{ "th-sort-btn": true, active: sort() === "score" }}
                      onClick={() => setSort("score")}
                    >
                      Avg Grade
                    </button>
                  </th>
                  <th class="is-num col-compact">Clean</th>
                  <th class="col-findings">Findings</th>
                  <th class="is-num col-cost">
                    <button
                      type="button"
                      class={{ "th-sort-btn": true, active: sort() === "cost" }}
                      onClick={() => setSort("cost")}
                    >
                      AI Cost
                    </button>
                  </th>
                </tr>
              </thead>
              <tbody>
                <For each={items()}>
                  {(person, idx) => {
                    const rank = () => idx() + 1;
                    const barWidth = () =>
                      Math.max(5, Math.round((person.totalPrs / maxTotalPrs()) * 100));
                    const mergedShare = () =>
                      person.totalPrs > 0
                        ? Math.round((person.mergedPrs / person.totalPrs) * 100)
                        : 0;
                    const topRepo = () => person.repos[0]?.repo ?? null;

                    return (
                      <tr
                        class="contrib-row"
                        tabindex="0"
                        onClick={() => props.onOpenContributor(person.login)}
                        onKeyDown={(e) => {
                          if (e.key === "Enter" || e.key === " ") {
                            e.preventDefault();
                            props.onOpenContributor(person.login);
                          }
                        }}
                      >
                        <td class="col-rank mono tabular">
                          <span
                            class={{
                              "rank-num": true,
                              "rank-1": rank() === 1,
                              "rank-2": rank() === 2,
                              "rank-3": rank() === 3,
                            }}
                          >
                            {rank()}
                          </span>
                        </td>

                        <td class="col-person">
                          <div class="contrib-person-cell">
                            <ContributorAvatar
                              src={person.avatarUrl}
                              login={person.login}
                              size="sm"
                            />
                            <div class="contrib-person-meta">
                              <div class="contrib-person-name-row">
                                <span class="contrib-person-login">@{person.login}</span>
                                <Show when={person.isBot}>
                                  <span class="badge-muted">bot</span>
                                </Show>
                              </div>
                              <div class="contrib-person-sub">
                                <Show when={topRepo()}>
                                  {(r) => <span class="mono">{r()}</span>}
                                </Show>
                                <Show when={person.repos.length > 1}>
                                  <span> +{person.repos.length - 1}</span>
                                </Show>
                                <span class="contrib-sub-dot">·</span>
                                <span title={formatUtcTimestamp(person.lastActiveAt)}>
                                  {formatRelativeTime(person.lastActiveAt)}
                                </span>
                              </div>
                            </div>
                          </div>
                        </td>

                        <td class="col-prs">
                          <div class="contrib-pr-bar-cell">
                            <div class="contrib-pr-nums tabular">
                              <span>
                                <strong>{person.mergedPrs}</strong>
                                <span class="contrib-muted"> / {person.totalPrs}</span>
                              </span>
                              <Show when={person.mergeRate !== null}>
                                <span class="contrib-merge-pct">{person.mergeRate}%</span>
                              </Show>
                            </div>
                            <div class="contrib-pr-track" aria-hidden="true">
                              <div
                                class="contrib-pr-total-fill"
                                style={{ width: `${barWidth()}%` }}
                              >
                                <div
                                  class="contrib-pr-merged-fill"
                                  style={{ width: `${mergedShare()}%` }}
                                />
                              </div>
                            </div>
                          </div>
                        </td>

                        <td class="col-trend">
                          <WeeklySparkline buckets={person.weeklyTrend} />
                        </td>

                        <td class="col-streak is-num tabular">
                          <Show
                            when={person.streakDays > 0}
                            fallback={<span class="contrib-muted">—</span>}
                          >
                            <span
                              class={{
                                "contrib-streak-pill": true,
                                hot: person.streakDays >= 3,
                              }}
                              title={`Current streak: ${person.streakDays}d · Best: ${person.bestStreakDays}d · Active days: ${person.activeDays}`}
                            >
                              <FlameIcon size={11} />
                              <span>{person.streakDays}d</span>
                            </span>
                          </Show>
                        </td>

                        <td class="is-num col-compact mono tabular">
                          {person.openPrs > 0 ? (
                            person.openPrs
                          ) : (
                            <span class="contrib-muted">0</span>
                          )}
                        </td>

                        <td class="is-num col-compact mono tabular">
                          {person.reviewedPrs > 0 ? (
                            person.reviewedPrs
                          ) : (
                            <span class="contrib-muted">0</span>
                          )}
                        </td>

                        <td class="col-grade">
                          <Show
                            when={person.avgGrade}
                            fallback={<span class="contrib-muted">—</span>}
                          >
                            {(g) => (
                              <span class={`grade-pill ${gradeToneClass(g())}`}>
                                <strong>{g()}</strong>
                                <Show when={person.avgScore !== null}>
                                  <span class="tabular">{person.avgScore!.toFixed(2)}</span>
                                </Show>
                              </span>
                            )}
                          </Show>
                        </td>

                        <td class="is-num col-compact mono tabular">
                          {person.cleanRate !== null ? (
                            `${person.cleanRate}%`
                          ) : (
                            <span class="contrib-muted">—</span>
                          )}
                        </td>

                        <td class="col-findings">
                          <Show
                            when={person.findings.total > 0}
                            fallback={<span class="contrib-muted">—</span>}
                          >
                            <div class="contrib-findings-chips">
                              <Show when={person.findings.p0 > 0}>
                                <span class="sev-pill sev-p0">P0 {person.findings.p0}</span>
                              </Show>
                              <Show when={person.findings.p1 > 0}>
                                <span class="sev-pill sev-p1">P1 {person.findings.p1}</span>
                              </Show>
                              <Show when={person.findings.p2 > 0}>
                                <span class="sev-pill sev-p2">P2 {person.findings.p2}</span>
                              </Show>
                            </div>
                          </Show>
                        </td>

                        <td class="is-num col-cost mono tabular">
                          <Show
                            when={person.totalCostUsd > 0 || person.totalTokens > 0}
                            fallback={<span class="contrib-muted">—</span>}
                          >
                            <div
                              class="contrib-cost-stack"
                              title={`${formatExactCount(person.totalTokens)} tokens across ${person.totalReviews} reviews`}
                            >
                              <span class="contrib-cost-main">
                                {formatUsd(person.totalCostUsd)}
                              </span>
                              <Show when={person.costPerPr !== null}>
                                <span class="contrib-cost-sub">
                                  {formatUsd(person.costPerPr!)}/PR
                                </span>
                              </Show>
                            </div>
                          </Show>
                        </td>
                      </tr>
                    );
                  }}
                </For>
              </tbody>
            </table>
          </div>
        </Show>
      </div>
    </div>
  );
}
