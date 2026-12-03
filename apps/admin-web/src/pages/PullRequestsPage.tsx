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
import { createMemo, For, Show } from "solid-js";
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
  ExternalLinkIcon,
  GitHubIcon,
  GitPullRequestIcon,
  MenuIcon,
  RefreshIcon,
  SearchIcon,
  SparklesIcon,
} from "../icons";
import type {
  PrFilters,
  PrSort,
  PrStateFilter,
  PullRequestsMetrics,
  SyncedPullRequest,
} from "../types";

interface PullRequestsPageProps {
  items: SyncedPullRequest[];
  total: number;
  repos: string[];
  metrics: PullRequestsMetrics;
  loading: boolean;
  syncing: boolean;
  error: string | null;
  filters: PrFilters;
  searchDraft: string;
  onSearchDraftChange: (val: string) => void;
  onUpdateFilters: (patch: Partial<PrFilters>) => void;
  onResetFilters: () => void;
  onSync: (repo?: string) => void;
  onOpenPr: (repo: string, prNumber: number) => void;
  onOpenContributor?: (login: string) => void;
  onOpenSettings: () => void;
  onRefresh: () => void;
  onOpenMobileNav: () => void;
}

const ALL_SENTINEL = "__all__";

const SORT_OPTIONS: { value: PrSort; label: string }[] = [
  { value: "updated", label: "Last updated" },
  { value: "created", label: "Newest" },
  { value: "score_asc", label: "Lowest score first" },
];

export function gradeToneClass(grade: string | null | undefined): string {
  if (!grade) return "grade-none";
  if (grade.startsWith("A")) return "grade-a";
  if (grade.startsWith("B")) return "grade-b";
  if (grade.startsWith("C")) return "grade-c";
  return "grade-df";
}

export function PullRequestsPage(props: PullRequestsPageProps) {
  const hasActiveFilters = createMemo(() =>
    Boolean(
      props.filters.q.trim() ||
        props.filters.repo ||
        props.filters.reviewFilter !== "all" ||
        props.filters.author,
    ),
  );

  const repoOptions = createMemo(() => {
    const opts = [{ value: ALL_SENTINEL, label: "All repositories" }];
    for (const r of props.repos) {
      opts.push({ value: r, label: r });
    }
    return opts;
  });

  const filterSubtitle = createMemo(() => {
    switch (props.filters.reviewFilter) {
      case "needs_review":
        return "Needs review";
      case "reviewed":
        return "Reviewed";
      case "blocking":
        return "Blocking P0/P1";
      default:
        return "All";
    }
  });

  return (
    <div class="page-view prs-view">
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

          <div class="page-breadcrumb">
            <h1 class="page-title">Pull Requests</h1>
            <span class="page-crumb-sep" aria-hidden="true">/</span>
            <span class="page-crumb-sub">{filterSubtitle()}</span>
          </div>
        </div>

        <div class="page-header-right">
          <button
            type="button"
            class="btn btn-primary"
            disabled={props.syncing}
            onClick={() => props.onSync(props.filters.repo || undefined)}
          >
            <RefreshIcon size={13} class={props.syncing ? "spin" : undefined} />
            <span>{props.syncing ? "Syncing PRs…" : "Sync PRs"}</span>
          </button>

          <Tooltip delay={350}>
            <TooltipTrigger
              render={(tProps) => (
                <button
                  {...tProps}
                  type="button"
                  class="btn btn-ghost btn-icon"
                  aria-label="Refresh list"
                  onClick={() => props.onRefresh()}
                >
                  <RefreshIcon size={14} class={props.loading ? "spin" : undefined} />
                </button>
              )}
            />
            <TooltipContent side="bottom">Refresh</TooltipContent>
          </Tooltip>
        </div>
      </header>

      {/* Open Typographic Overview Band (matches ErrorsPage & PagesDirectoryPage) */}
      <section class="overview-band" aria-label="PR Review overview">
        <div class="metrics-row">
          <button
            type="button"
            class={{
              "metric-item": true,
              "metric-interactive": true,
              active: props.filters.state === "open" && props.filters.reviewFilter === "all",
            }}
            onClick={() =>
              props.onUpdateFilters({ state: "open", reviewFilter: "all", offset: 0 })
            }
          >
            <span class="metric-label">Open PRs</span>
            <span class="metric-value tabular">{formatCount(props.metrics.open)}</span>
          </button>

          <button
            type="button"
            class={{
              "metric-item": true,
              "metric-interactive": true,
              active: props.filters.reviewFilter === "needs_review",
            }}
            onClick={() =>
              props.onUpdateFilters({ state: "open", reviewFilter: "needs_review", offset: 0 })
            }
          >
            <span class="metric-label">Needs review</span>
            <span class="metric-value tabular">{formatCount(props.metrics.needsReview)}</span>
          </button>

          <button
            type="button"
            class={{
              "metric-item": true,
              "metric-interactive": true,
              active: props.filters.reviewFilter === "blocking",
            }}
            onClick={() =>
              props.onUpdateFilters({ state: "open", reviewFilter: "blocking", offset: 0 })
            }
          >
            <span class="metric-label">Blocking P0/P1</span>
            <span
              class={{
                "metric-value": true,
                tabular: true,
                "metric-danger": props.metrics.blockingP0P1 > 0,
              }}
            >
              {formatCount(props.metrics.blockingP0P1)}
            </span>
          </button>

          <button
            type="button"
            class={{
              "metric-item": true,
              "metric-interactive": true,
              active: props.filters.reviewFilter === "reviewed",
            }}
            onClick={() => props.onUpdateFilters({ reviewFilter: "reviewed", offset: 0 })}
          >
            <span class="metric-label">Avg AI score</span>
            <span class="metric-value tabular">
              {props.metrics.avgScore !== null ? `${props.metrics.avgScore.toFixed(1)} / 5` : "—"}
            </span>
          </button>

          <div class="metric-item">
            <span class="metric-label">Active runs</span>
            <span
              class={{
                "metric-value": true,
                tabular: true,
                "metric-accent": props.metrics.activeRuns > 0,
              }}
            >
              {formatCount(props.metrics.activeRuns)}
            </span>
          </div>

          <div
            class="metric-item"
            title={
              props.metrics.totalTokens > 0
                ? `${formatExactCount(props.metrics.totalTokens)} total tokens across ${props.metrics.totalReviews} AI review${props.metrics.totalReviews === 1 ? "" : "s"}`
                : "Total estimated Codex cost and token usage across AI PR reviews"
            }
          >
            <span class="metric-label">AI spend</span>
            <div class="metric-value-stack">
              <span class="metric-value tabular">
                {props.metrics.totalTokens > 0 || props.metrics.totalCostUsd > 0
                  ? formatUsd(props.metrics.totalCostUsd)
                  : "—"}
              </span>
              <Show when={props.metrics.totalTokens > 0}>
                <span class="metric-sub mono tabular">
                  {formatTokens(props.metrics.totalTokens)} tok
                </span>
              </Show>
            </div>
          </div>
        </div>
      </section>

      {/* Single-Row Search & Filter Bar (matches ErrorsPage & PagesDirectoryPage) */}
      <div class="filter-bar" role="region" aria-label="Filter pull requests">
        <div class="filter-bar-left">
          <div class="inline-search">
            <SearchIcon size={13} class="inline-search-icon" />
            <input
              type="search"
              class="inline-search-input"
              placeholder="Filter PRs, repo, author, #number…"
              aria-label="Filter pull requests"
              value={props.searchDraft}
              onInput={(e) => props.onSearchDraftChange(e.currentTarget.value)}
            />
            <Show when={props.searchDraft.length > 0}>
              <button
                type="button"
                class="search-clear-btn"
                aria-label="Clear search"
                onClick={() => props.onSearchDraftChange("")}
              >
                <CloseIcon size={12} />
              </button>
            </Show>
          </div>

          <SegmentedControl
            class="seg-sans"
            value={props.filters.state}
            onValueChange={(v) => {
              if (v) props.onUpdateFilters({ state: v as PrStateFilter, offset: 0 });
            }}
            aria-label="PR state filter"
          >
            <SegmentedControlIndicator />
            <SegmentedControlItem value="open">Open</SegmentedControlItem>
            <SegmentedControlItem value="merged">Merged</SegmentedControlItem>
            <SegmentedControlItem value="closed">Closed</SegmentedControlItem>
            <SegmentedControlItem value="all">All</SegmentedControlItem>
          </SegmentedControl>

          <Select
            value={props.filters.repo || ALL_SENTINEL}
            items={repoOptions()}
            modal={false}
            onValueChange={(v) =>
              props.onUpdateFilters({
                repo: !v || v === ALL_SENTINEL ? "" : v,
                offset: 0,
              })
            }
          >
            <SelectTrigger
              class={{
                "facet-select-trigger": true,
                "has-value": Boolean(props.filters.repo),
              }}
              aria-label="Filter by repository"
            >
              <GitHubIcon size={12} />
              <SelectValue>{props.filters.repo || "All repositories"}</SelectValue>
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

          <Show when={hasActiveFilters()}>
            <button
              type="button"
              class="filter-reset-btn"
              onClick={() => props.onResetFilters()}
            >
              Reset
            </button>
          </Show>
        </div>

        <div class="filter-bar-right">
          <span class="filter-count tabular">
            {formatCount(props.total)} {props.total === 1 ? "PR" : "PRs"}
          </span>

          <Select
            value={props.filters.sort}
            items={SORT_OPTIONS}
            modal={false}
            onValueChange={(v) => {
              if (v) props.onUpdateFilters({ sort: v as PrSort, offset: 0 });
            }}
          >
            <SelectTrigger class="sort-select-trigger" aria-label="Sort pull requests">
              <SelectValue>
                {SORT_OPTIONS.find((s) => s.value === props.filters.sort)?.label ?? "Last updated"}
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

      {/* PR Ledger */}
      <div class="pr-ledger-scroll">
        <Show when={props.error}>
          {(err) => <div class="inline-alert inline-alert-danger m-16">{err()}</div>}
        </Show>

        <Show
          when={props.items.length > 0}
          fallback={
            <div class="empty-state-block">
              <div class="empty-state-icon">
                <GitPullRequestIcon size={20} />
              </div>
              <div class="empty-state-title">
                {props.loading ? "Loading pull requests…" : "No synced pull requests"}
              </div>
              <p class="empty-state-desc">
                Sync pull requests from your Zeron Bot repositories to inspect diffs, run Durable
                Object AI reviews with on-demand Boat.dev VMs, and comment directly on GitHub.
              </p>
              <Show when={!props.loading}>
                <div class="row-gap">
                  <button
                    type="button"
                    class="btn btn-primary"
                    disabled={props.syncing}
                    onClick={() => props.onSync()}
                  >
                    <RefreshIcon size={13} class={props.syncing ? "spin" : undefined} />
                    <span>{props.syncing ? "Syncing…" : "Sync PRs via Zeron Bot"}</span>
                  </button>
                  <button
                    type="button"
                    class="btn"
                    onClick={() => props.onOpenSettings()}
                  >
                    Configure repos
                  </button>
                </div>
              </Show>
            </div>
          }
        >
          <div class="pr-cols-head" aria-hidden="true">
            <span>Pull request</span>
            <span class="pr-cols-right">AI review</span>
          </div>

          <div
            class={{ "pr-list": true, "is-reloading": props.loading && props.items.length > 0 }}
            role="list"
          >
            <For each={props.items}>
              {(pr) => (
                <div
                  role="listitem"
                  class="pr-row"
                  tabindex="0"
                  onClick={() => props.onOpenPr(pr.repo, pr.prNumber)}
                  onKeyDown={(e) => {
                    if (e.key === "Enter" || e.key === " ") {
                      e.preventDefault();
                      props.onOpenPr(pr.repo, pr.prNumber);
                    }
                  }}
                >
                  <div class="pr-row-main">
                    <div class="pr-row-top">
                      <span class={`pr-state-dot pr-state-${pr.draft ? "draft" : pr.state}`} />
                      <span class="pr-row-repo mono">
                        {pr.repo}#{pr.prNumber}
                      </span>
                      <span class="pr-row-title">{pr.title}</span>
                      <Show when={pr.draft}>
                        <span class="badge-muted">draft</span>
                      </Show>
                      <Show when={pr.state === "merged"}>
                        <span class="badge-accent">merged</span>
                      </Show>
                      <Show when={pr.state === "closed"}>
                        <span class="badge-muted">closed</span>
                      </Show>
                    </div>

                    <div class="pr-row-meta">
                      <button
                        type="button"
                        class="pr-meta-author pr-author-link"
                        onClick={(e) => {
                          if (!props.onOpenContributor) return;
                          e.stopPropagation();
                          props.onOpenContributor(pr.authorLogin);
                        }}
                        title={`View @${pr.authorLogin} contributor profile`}
                      >
                        <Show when={pr.authorAvatar}>
                          {(src) => <img src={src()} alt="" class="pr-mini-avatar" />}
                        </Show>
                        <span>@{pr.authorLogin}</span>
                      </button>
                      <span class="pr-meta-sep">·</span>
                      <span class="mono pr-meta-branch">
                        {pr.baseRef} ← {pr.headRef}
                      </span>
                      <Show when={pr.additions > 0 || pr.deletions > 0 || pr.changedFiles > 0}>
                        <span class="pr-meta-sep">·</span>
                        <span class="mono tabular pr-diff-stat">
                          <span class="diff-add">+{pr.additions}</span>{" "}
                          <span class="diff-del">-{pr.deletions}</span>
                          {pr.changedFiles > 0 ? ` (${pr.changedFiles}f)` : ""}
                        </span>
                      </Show>
                      <span class="pr-meta-sep">·</span>
                      <span class="tabular" title={formatUtcTimestamp(pr.updatedAt)}>
                        {formatRelativeTime(pr.updatedAt)}
                      </span>
                    </div>
                  </div>

                  <div class="pr-row-right">
                    <Show when={(pr.totalReviewTokens ?? 0) > 0 || (pr.totalReviewCostUsd ?? 0) > 0}>
                      <span
                        class="pr-cost-pill mono tabular"
                        title={`${formatUsd(pr.totalReviewCostUsd)} · ${formatExactCount(pr.totalReviewTokens)} tokens across ${pr.reviewCount || 1} review${(pr.reviewCount || 1) === 1 ? "" : "s"}`}
                      >
                        <span class="pr-cost-usd">{formatUsd(pr.totalReviewCostUsd)}</span>
                        <Show when={(pr.totalReviewTokens ?? 0) > 0}>
                          <span class="pr-cost-sep">·</span>
                          <span class="pr-cost-tok">{formatTokens(pr.totalReviewTokens)}</span>
                        </Show>
                      </span>
                    </Show>

                    <Show when={pr.openP0Count > 0}>
                      <span class="sev-pill sev-p0">{pr.openP0Count} P0</span>
                    </Show>
                    <Show when={pr.openP1Count > 0}>
                      <span class="sev-pill sev-p1">{pr.openP1Count} P1</span>
                    </Show>
                    <Show when={pr.openP2Count > 0 && pr.openP0Count === 0 && pr.openP1Count === 0}>
                      <span class="sev-pill sev-p2">{pr.openP2Count} P2</span>
                    </Show>

                    <Show
                      when={pr.latestGrade}
                      fallback={
                        <span class="grade-pill grade-none">
                          <SparklesIcon size={11} />
                          <span>Unreviewed</span>
                        </span>
                      }
                    >
                      {(grade) => (
                        <span class={`grade-pill ${gradeToneClass(grade())}`}>
                          <strong>{grade()}</strong>
                          <Show when={pr.latestScore !== null}>
                            <span class="tabular">{pr.latestScore!.toFixed(1)}</span>
                          </Show>
                        </span>
                      )}
                    </Show>

                    <a
                      href={pr.htmlUrl}
                      target="_blank"
                      rel="noopener noreferrer"
                      class="btn btn-ghost btn-icon btn-xs pr-ext-link"
                      aria-label="Open on GitHub"
                      onClick={(e) => e.stopPropagation()}
                    >
                      <ExternalLinkIcon size={12} />
                    </a>
                  </div>
                </div>
              )}
            </For>
          </div>
        </Show>
      </div>
    </div>
  );
}
