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
  MenuIcon,
  RefreshIcon,
  SearchIcon,
  TrophyIcon,
  UsersIcon,
} from "../icons";
import type {
  ContributorGradeCounts,
  ContributorListResponse,
  ContributorRange,
  ContributorSort,
  ContributorSummary,
  ContributorWeeklyBucket,
} from "../types";
import { gradeToneClass } from "./PullRequestsPage";

interface ContributorsPageProps {
  onOpenContributor: (login: string) => void;
  onOpenPrs: () => void;
  onOpenMobileNav: () => void;
}

const ALL_SENTINEL = "__all__";

const RANGE_OPTIONS: { value: ContributorRange; label: string }[] = [
  { value: "7d", label: "7d" },
  { value: "30d", label: "30d" },
  { value: "90d", label: "90d" },
  { value: "all", label: "All" },
];

const SORT_OPTIONS: { value: ContributorSort; label: string }[] = [
  { value: "merged", label: "Most merged" },
  { value: "total", label: "Most PRs" },
  { value: "score", label: "Highest avg score" },
  { value: "reviewed", label: "Most reviewed" },
  { value: "cost", label: "Highest AI spend" },
  { value: "recent", label: "Recently active" },
];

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

export function GradeDistributionBar(props: { counts: ContributorGradeCounts }) {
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
    <div class="grade-dist-wrap">
      <div class="grade-dist-bar" role="img" aria-label="Grade distribution">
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
                  title={`${seg.label}: ${seg.count} (${seg.pct}%)`}
                />
              </Show>
            )}
          </For>
        </Show>
      </div>
      <div class="grade-dist-legend">
        <For each={segments().items}>
          {(seg) => (
            <div class={{ "grade-legend-item": true, muted: seg.count === 0 }}>
              <span class={`grade-legend-dot ${seg.cls}`} />
              <span class="grade-legend-label">{seg.label}</span>
              <span class="grade-legend-val mono tabular">{seg.count}</span>
              <Show when={segments().total > 0 && seg.count > 0}>
                <span class="grade-legend-pct tabular">{seg.pct}%</span>
              </Show>
            </div>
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
      viewBox="0 0 80 22"
      width="80"
      height="22"
      aria-label="8-week PR trend"
    >
      <For each={props.buckets}>
        {(b, idx) => {
          const x = () => idx() * 10 + 1;
          const totalH = () => (b.total > 0 ? Math.max(3, Math.round((b.total / maxVal()) * 18)) : 2);
          const mergedH = () =>
            b.merged > 0 ? Math.max(3, Math.round((b.merged / maxVal()) * 18)) : 0;
          return (
            <g>
              <rect
                x={x()}
                y={20 - totalH()}
                width="7"
                height={totalH()}
                rx="1.5"
                class={b.total > 0 ? "spark-bar-total" : "spark-bar-empty"}
              />
              <Show when={mergedH() > 0}>
                <rect
                  x={x()}
                  y={20 - mergedH()}
                  width="7"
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

  // Debounce search input
  createEffect(
    () => searchDraft(),
    (draft) => {
      if (draft === searchQuery()) return;
      const timer = setTimeout(() => setSearchQuery(draft), 200);
      return () => clearTimeout(timer);
    },
  );

  // Fetch contributor leaderboard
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
  const summary = () => data()?.summary;
  const repoOptions = createMemo(() => {
    const opts = [{ value: ALL_SENTINEL, label: "All repositories" }];
    for (const r of data()?.repos ?? []) {
      opts.push({ value: r, label: r });
    }
    return opts;
  });

  // Top-3 podium ordered [2nd, 1st, 3rd] for classic stepped podium visual
  const podiumOrder = createMemo(() => {
    const list = items();
    const top3: { rank: 1 | 2 | 3; person: ContributorSummary }[] = [];
    if (list[1]) top3.push({ rank: 2, person: list[1] });
    if (list[0]) top3.push({ rank: 1, person: list[0] });
    if (list[2]) top3.push({ rank: 3, person: list[2] });
    return top3;
  });

  const runnersUp = createMemo(() => items().slice(3, 10));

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
          <h1 class="page-title">Contributors</h1>
          <Show when={summary()}>
            {(s) => (
              <span class="page-count-pill mono tabular">
                {formatCount(s().totalContributors)}
              </span>
            )}
          </Show>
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

          <button
            type="button"
            class="btn btn-xs"
            disabled={loading()}
            onClick={() => setRefreshTick((n) => n + 1)}
          >
            <RefreshIcon size={12} class={loading() ? "spin" : undefined} />
            <span>Refresh</span>
          </button>
        </div>
      </header>

      {/* Main Scroll Area */}
      <div class="contributors-scroll">
        <Show when={error()}>
          {(err) => <div class="inline-alert inline-alert-danger">{err()}</div>}
        </Show>

        {/* Summary KPI Strip */}
        <Show when={summary()}>
          {(s) => (
            <div class="contrib-kpi-strip">
              <div class="contrib-kpi-card">
                <div class="contrib-kpi-label">Contributors</div>
                <div class="contrib-kpi-value tabular">{formatCount(s().totalContributors)}</div>
                <div class="contrib-kpi-sub tabular">
                  {formatCount(s().totalPrs)} synced PR{s().totalPrs === 1 ? "" : "s"}
                </div>
              </div>

              <div class="contrib-kpi-card">
                <div class="contrib-kpi-label">Merged PRs</div>
                <div class="contrib-kpi-value tabular">
                  <span>{formatCount(s().mergedPrs)}</span>
                  <Show when={s().mergeRate !== null}>
                    <span class="contrib-kpi-pill pill-success">{s().mergeRate}%</span>
                  </Show>
                </div>
                <div class="contrib-kpi-sub tabular">
                  {formatCount(s().openPrs)} open · {formatCount(s().closedUnmergedPrs)} closed
                </div>
              </div>

              <div class="contrib-kpi-card">
                <div class="contrib-kpi-label">Avg Review Grade</div>
                <div class="contrib-kpi-value tabular">
                  <Show
                    when={s().avgGrade}
                    fallback={<span class="text-muted">—</span>}
                  >
                    {(g) => (
                      <span class={`grade-pill ${gradeToneClass(g())}`}>
                        <strong>{g()}</strong>
                        <Show when={s().avgScore !== null}>
                          <span>{s().avgScore!.toFixed(2)}/5</span>
                        </Show>
                      </span>
                    )}
                  </Show>
                </div>
                <div class="contrib-kpi-sub tabular">
                  {formatCount(s().reviewedPrs)} reviewed PR{s().reviewedPrs === 1 ? "" : "s"}
                </div>
              </div>

              <div class="contrib-kpi-card">
                <div class="contrib-kpi-label">Clean Rate (A/A+)</div>
                <div class="contrib-kpi-value tabular">
                  {s().cleanRate !== null ? `${s().cleanRate}%` : "—"}
                </div>
                <div class="contrib-kpi-sub tabular">
                  {s().findings.p0} P0 · {s().findings.p1} P1 · {s().findings.p2} P2
                </div>
              </div>

              <div class="contrib-kpi-card">
                <div class="contrib-kpi-label">AI Review Spend</div>
                <div class="contrib-kpi-value mono tabular">
                  {formatUsd(s().totalCostUsd)}
                </div>
                <div class="contrib-kpi-sub mono tabular">
                  {s().costPerPr !== null ? `${formatUsd(s().costPerPr)}/PR · ` : ""}
                  {formatTokens(s().totalTokens)} tok
                </div>
              </div>
            </div>
          )}
        </Show>

        {/* Filter Toolbar */}
        <div class="contrib-toolbar">
          <div class="search-box contrib-search-box">
            <SearchIcon size={13} class="search-icon" />
            <input
              type="text"
              class="search-input"
              placeholder="Search @contributor or repo…"
              value={searchDraft()}
              onInput={(e) => setSearchDraft(e.currentTarget.value)}
            />
            <Show when={searchDraft()}>
              <button
                type="button"
                class="search-clear"
                aria-label="Clear search"
                onClick={() => {
                  setSearchDraft("");
                  setSearchQuery("");
                }}
              >
                <CloseIcon size={11} />
              </button>
            </Show>
          </div>

          <div class="contrib-toolbar-right">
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

            <Select
              value={sort()}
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

            <button
              type="button"
              class={{ "preset-pill": true, active: includeBots() }}
              onClick={() => setIncludeBots((v) => !v)}
            >
              Include bots
            </button>

            <Show when={hasActiveFilters()}>
              <button
                type="button"
                class="btn btn-ghost btn-xs"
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
        </div>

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
          {/* Two-column Hero: Podium + Team Review Quality */}
          <div class="contrib-hero-grid">
            {/* Top Shippers Podium Card */}
            <section class="contrib-card contrib-podium-card">
              <div class="contrib-card-head">
                <div class="contrib-card-title-row">
                  <TrophyIcon size={14} />
                  <h2 class="contrib-card-title">Top Contributors</h2>
                </div>
                <span class="contrib-card-sub">
                  Ranked by {SORT_OPTIONS.find((s) => s.value === sort())?.label.toLowerCase()}
                </span>
              </div>

              <div class="podium-stage">
                <For each={podiumOrder()}>
                  {(entry) => (
                    <button
                      type="button"
                      class={`podium-col podium-rank-${entry.rank}`}
                      onClick={() => props.onOpenContributor(entry.person.login)}
                    >
                      <div class="podium-person">
                        <span class={`podium-medal podium-medal-${entry.rank}`}>
                          #{entry.rank}
                        </span>
                        <ContributorAvatar
                          src={entry.person.avatarUrl}
                          login={entry.person.login}
                          size={entry.rank === 1 ? "lg" : "md"}
                        />
                        <span class="podium-login">@{entry.person.login}</span>
                        <div class="podium-stat-line">
                          <span class="podium-primary-val tabular">
                            {entry.person.mergedPrs} merged
                          </span>
                          <span class="podium-sep">/</span>
                          <span class="tabular">{entry.person.totalPrs}</span>
                        </div>
                        <Show when={entry.person.avgGrade}>
                          {(g) => (
                            <span class={`grade-pill ${gradeToneClass(g())}`}>
                              {g()}{" "}
                              {entry.person.avgScore !== null
                                ? entry.person.avgScore.toFixed(1)
                                : ""}
                            </span>
                          )}
                        </Show>
                      </div>
                      <div class={`podium-pedestal podium-pedestal-${entry.rank}`} />
                    </button>
                  )}
                </For>
              </div>

              <Show when={runnersUp().length > 0}>
                <div class="podium-runners">
                  <For each={runnersUp()}>
                    {(person, idx) => (
                      <button
                        type="button"
                        class="podium-runner-chip"
                        onClick={() => props.onOpenContributor(person.login)}
                      >
                        <span class="podium-runner-rank mono">#{idx() + 4}</span>
                        <ContributorAvatar src={person.avatarUrl} login={person.login} size="sm" />
                        <span class="podium-runner-login">@{person.login}</span>
                        <span class="podium-runner-val mono tabular">
                          {person.mergedPrs}/{person.totalPrs}
                        </span>
                        <Show when={person.avgGrade}>
                          {(g) => (
                            <span class={`grade-pill grade-pill-xs ${gradeToneClass(g())}`}>
                              {g()}
                            </span>
                          )}
                        </Show>
                      </button>
                    )}
                  </For>
                </div>
              </Show>
            </section>

            {/* Review Quality & Grade Distribution Card */}
            <Show when={summary()}>
              {(s) => (
                <section class="contrib-card">
                  <div class="contrib-card-head">
                    <div class="contrib-card-title-row">
                      <h2 class="contrib-card-title">Review Grade Distribution</h2>
                    </div>
                    <span class="contrib-card-sub tabular">
                      {formatCount(s().reviewedPrs)} of {formatCount(s().totalPrs)} PRs reviewed
                    </span>
                  </div>

                  <GradeDistributionBar counts={s().gradeCounts} />

                  <div class="contrib-findings-row">
                    <div class="contrib-finding-box">
                      <span class="sev-chip sev-p0">P0</span>
                      <span class="contrib-finding-num mono tabular">{s().findings.p0}</span>
                      <span class="contrib-finding-lbl">Critical</span>
                    </div>
                    <div class="contrib-finding-box">
                      <span class="sev-chip sev-p1">P1</span>
                      <span class="contrib-finding-num mono tabular">{s().findings.p1}</span>
                      <span class="contrib-finding-lbl">Major</span>
                    </div>
                    <div class="contrib-finding-box">
                      <span class="sev-chip sev-p2">P2</span>
                      <span class="contrib-finding-num mono tabular">{s().findings.p2}</span>
                      <span class="contrib-finding-lbl">Minor</span>
                    </div>
                  </div>
                </section>
              )}
            </Show>
          </div>

          {/* Sortable Contributors Table */}
          <section class="contrib-card contrib-table-card">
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
                    <th class="col-trend">8w Trend</th>
                    <th class="col-streak">Streak</th>
                    <th class="col-num">Open</th>
                    <th class="col-num">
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
                    <th class="col-num">Clean</th>
                    <th class="col-findings">Findings</th>
                    <th class="col-cost">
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
                      const barWidth = () =>
                        Math.max(4, Math.round((person.totalPrs / maxTotalPrs()) * 100));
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
                          <td class="col-rank mono tabular">{idx() + 1}</td>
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
                                  <span> · </span>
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
                                <strong>{person.mergedPrs}</strong>
                                <span class="text-muted"> / {person.totalPrs}</span>
                                <Show when={person.mergeRate !== null}>
                                  <span class="contrib-merge-pct">({person.mergeRate}%)</span>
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
                          <td class="col-streak tabular">
                            <Show
                              when={person.streakDays > 0 || person.bestStreakDays > 0}
                              fallback={<span class="text-muted">—</span>}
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
                          <td class="col-num mono tabular">
                            {person.openPrs > 0 ? person.openPrs : <span class="text-muted">0</span>}
                          </td>
                          <td class="col-num mono tabular">
                            {person.reviewedPrs > 0 ? (
                              person.reviewedPrs
                            ) : (
                              <span class="text-muted">0</span>
                            )}
                          </td>
                          <td class="col-grade">
                            <Show
                              when={person.avgGrade}
                              fallback={<span class="text-muted">—</span>}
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
                          <td class="col-num mono tabular">
                            {person.cleanRate !== null ? (
                              `${person.cleanRate}%`
                            ) : (
                              <span class="text-muted">—</span>
                            )}
                          </td>
                          <td class="col-findings">
                            <Show
                              when={person.findings.total > 0}
                              fallback={<span class="text-muted">—</span>}
                            >
                              <div class="contrib-findings-chips">
                                <Show when={person.findings.p0 > 0}>
                                  <span class="sev-chip sev-p0">P0 {person.findings.p0}</span>
                                </Show>
                                <Show when={person.findings.p1 > 0}>
                                  <span class="sev-chip sev-p1">P1 {person.findings.p1}</span>
                                </Show>
                                <Show when={person.findings.p2 > 0}>
                                  <span class="sev-chip sev-p2">P2 {person.findings.p2}</span>
                                </Show>
                              </div>
                            </Show>
                          </td>
                          <td class="col-cost mono tabular">
                            <Show
                              when={person.totalCostUsd > 0 || person.totalTokens > 0}
                              fallback={<span class="text-muted">—</span>}
                            >
                              <div
                                title={`${formatExactCount(person.totalTokens)} tokens across ${person.totalReviews} reviews`}
                              >
                                <div>{formatUsd(person.totalCostUsd)}</div>
                                <Show when={person.costPerPr !== null}>
                                  <div class="contrib-cost-sub">
                                    {formatUsd(person.costPerPr!)}/PR
                                  </div>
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
          </section>
        </Show>
      </div>
    </div>
  );
}
