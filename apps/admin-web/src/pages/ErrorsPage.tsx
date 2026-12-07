import {
  Resizable,
  ResizableHandle,
  ResizablePanel,
} from "@ui-sdk/solid/resizable";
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
import { createMemo, createSignal, For, onSettled, Show } from "solid-js";
import { Histogram } from "../components/Histogram";
import { IssueInspector } from "../components/IssueInspector";
import { IssueList } from "../components/IssueList";
import {
  formatCount,
  formatExactCount,
  formatKindLabel,
  formatPlatformLabel,
  formatSeverityLabel,
  formatSourceLabel,
} from "../format";
import {
  CheckIcon,
  ChevronDownIcon,
  CloseIcon,
  KeyboardIcon,
  MenuIcon,
  RefreshIcon,
  SearchIcon,
} from "../icons";
import type {
  ErrorIssue,
  IssueDetailResponse,
  IssueFilters,
  IssueSort,
  IssueStatus,
  IssueStatusFilter,
  IssuesFacets,
  StatsResponse,
  TimeRange,
} from "../types";

interface ErrorsPageProps {
  stats: StatsResponse | null;
  issues: ErrorIssue[];
  total: number;
  limit: number;
  facets: IssuesFacets;
  loading: boolean;
  error: string | null;
  filters: IssueFilters;
  searchDraft: string;
  selectedId: string | null;
  detail: IssueDetailResponse | null;
  detailLoading: boolean;
  detailError: string | null;
  onSearchDraftChange: (value: string) => void;
  onSearchInputRef: (el: HTMLInputElement) => void;
  onUpdateFilters: (patch: Partial<IssueFilters>) => void;
  onResetFilters: () => void;
  onSelectIssue: (id: string) => void;
  onCloseInspector: () => void;
  onUpdateStatus: (issueId: string, status: IssueStatus) => Promise<void>;
  onSaveNotes: (issueId: string, notes: string) => Promise<void>;
  onDeleteIssue: (issueId: string) => Promise<void>;
  onFilterByUser: (userQuery: string) => void;
  onRefresh: () => void;
  onOpenMobileNav: () => void;
  onOpenShortcuts: () => void;
  onNotify: (kind: "default" | "success" | "error", title: string, description?: string) => void;
}

const ALL_SENTINEL = "__all__";

const STATUS_LABELS: Record<IssueStatusFilter, string> = {
  open: "Open",
  resolved: "Resolved",
  ignored: "Ignored",
  all: "All issues",
};

const SORT_OPTIONS: { value: IssueSort; label: string }[] = [
  { value: "last_seen", label: "Last seen" },
  { value: "events", label: "Most events" },
  { value: "users", label: "Most users" },
  { value: "first_seen", label: "Newest" },
];

function buildFacetOptions(
  allLabel: string,
  values: string[],
  activeValue: string,
  formatLabel: (value: string) => string,
): { value: string; label: string }[] {
  const unique =
    activeValue && !values.includes(activeValue) ? [activeValue, ...values] : values;
  return [
    { value: ALL_SENTINEL, label: allLabel },
    ...unique.map((v) => ({ value: v, label: formatLabel(v) })),
  ];
}

interface FacetSelectProps {
  label: string;
  value: string;
  options: { value: string; label: string }[];
  onChange: (next: string) => void;
}

function FacetSelect(props: FacetSelectProps) {
  const active = () => Boolean(props.value);
  const currentValue = () => (props.value ? props.value : ALL_SENTINEL);
  const activeLabel = createMemo(() => {
    if (!props.value) return props.label;
    return props.options.find((o) => o.value === props.value)?.label ?? props.value;
  });

  return (
    <Select
      modal={false}
      items={props.options}
      value={currentValue()}
      onValueChange={(next) => {
        if (!next) return;
        props.onChange(next === ALL_SENTINEL ? "" : next);
      }}
    >
      <SelectTrigger
        class={{ "facet-select-trigger": true, active: active() }}
        aria-label={`Filter by ${props.label}`}
      >
        <span class="facet-select-text">
          <Show when={active()} fallback={props.label}>
            <span class="facet-select-prefix">{props.label}:</span> {activeLabel()}
          </Show>
        </span>
        <ChevronDownIcon size={12} class="select-chevron" />
      </SelectTrigger>
      <SelectContent sideOffset={4} align="start">
        <For each={props.options}>
          {(opt) => (
            <SelectItem value={opt.value}>
              <span>{opt.label}</span>
              <SelectItemIndicator>
                <CheckIcon size={12} />
              </SelectItemIndicator>
            </SelectItem>
          )}
        </For>
      </SelectContent>
    </Select>
  );
}

export function ErrorsPage(props: ErrorsPageProps) {
  const [isMobile, setIsMobile] = createSignal(
    typeof window !== "undefined" ? window.matchMedia("(max-width: 960px)").matches : false,
  );

  onSettled(() => {
    const mq = window.matchMedia("(max-width: 960px)");
    setIsMobile(mq.matches);
    const onChange = (e: MediaQueryListEvent) => setIsMobile(e.matches);
    mq.addEventListener("change", onChange);
    return () => mq.removeEventListener("change", onChange);
  });

  const mobileInspecting = () => isMobile() && Boolean(props.selectedId);

  const severityValues = () => props.facets.severities ?? [];

  const severityOptions = createMemo(() =>
    buildFacetOptions(
      "All severities",
      severityValues(),
      props.filters.severity,
      formatSeverityLabel,
    ),
  );

  const sourceOptions = createMemo(() =>
    buildFacetOptions("All sources", props.facets.sources, props.filters.source, formatSourceLabel),
  );

  const kindOptions = createMemo(() =>
    buildFacetOptions("All kinds", props.facets.kinds, props.filters.kind, formatKindLabel),
  );

  const platformOptions = createMemo(() =>
    buildFacetOptions(
      "All platforms",
      props.facets.platforms,
      props.filters.platform,
      formatPlatformLabel,
    ),
  );

  const versionOptions = createMemo(() =>
    buildFacetOptions(
      "All releases",
      props.facets.versions,
      props.filters.version,
      (v) => `v${v}`,
    ),
  );

  const showSeverityFacet = () => severityValues().length > 1 || Boolean(props.filters.severity);
  const showSourceFacet = () => props.facets.sources.length > 1 || Boolean(props.filters.source);
  const showKindFacet = () => props.facets.kinds.length > 1 || Boolean(props.filters.kind);
  const showPlatformFacet = () =>
    props.facets.platforms.length > 1 || Boolean(props.filters.platform);
  const showVersionFacet = () =>
    props.facets.versions.length > 1 || Boolean(props.filters.version);
  const showSortSelect = () => props.total > 1 || props.filters.sort !== "last_seen";

  const hasActiveFilters = createMemo(() =>
    Boolean(
      props.filters.q.trim() ||
        props.filters.severity ||
        props.filters.source ||
        props.filters.kind ||
        props.filters.platform ||
        props.filters.version ||
        props.filters.user,
    ),
  );

  const countLabel = createMemo(() => {
    if (props.loading && props.issues.length === 0) return "Loading…";
    if (props.total === 0) return "0 issues";
    if (props.total <= props.limit && props.filters.offset === 0) {
      return `${formatExactCount(props.total)} ${props.total === 1 ? "issue" : "issues"}`;
    }
    const start = props.filters.offset + 1;
    const end = Math.min(props.filters.offset + props.issues.length, props.total);
    return `${formatExactCount(start)}–${formatExactCount(end)} of ${formatExactCount(props.total)}`;
  });

  return (
    <div class={{ "errors-page": true, "mobile-inspecting": mobileInspecting() }}>
      {/* 52px Page Header (hidden on mobile while inspecting a single issue) */}
      <Show when={!mobileInspecting()}>
      <header class="page-header">
        <div class="page-header-left">
          <button
            type="button"
            class="btn btn-icon btn-ghost mobile-nav-btn"
            aria-label="Open navigation"
            onClick={() => props.onOpenMobileNav()}
          >
            <MenuIcon size={15} />
          </button>

          <div class="page-breadcrumb">
            <h1 class="page-title">Errors</h1>
            <span class="page-crumb-sep" aria-hidden="true">
              /
            </span>
            <span class="page-crumb-sub">{STATUS_LABELS[props.filters.status]}</span>
          </div>
        </div>

        <div class="page-header-right">
          <SegmentedControl
            aria-label="Time window"
            value={props.filters.range}
            onValueChange={(next) => {
              if (next) {
                props.onUpdateFilters({ range: next as TimeRange, offset: 0 });
              }
            }}
          >
            <SegmentedControlIndicator />
            <SegmentedControlItem value="1h">1h</SegmentedControlItem>
            <SegmentedControlItem value="24h">24h</SegmentedControlItem>
            <SegmentedControlItem value="7d">7d</SegmentedControlItem>
            <SegmentedControlItem value="30d">30d</SegmentedControlItem>
            <SegmentedControlItem value="all">All</SegmentedControlItem>
          </SegmentedControl>

          <span class="header-divider desktop-only" aria-hidden="true" />

          <Tooltip delay={350}>
            <TooltipTrigger
              render={(tProps) => (
                <button
                  {...tProps}
                  type="button"
                  class="btn btn-icon btn-ghost"
                  aria-label="Refresh issues"
                  onClick={() => props.onRefresh()}
                >
                  <RefreshIcon size={14} />
                </button>
              )}
            />
            <TooltipContent side="bottom">
              Refresh <span class="kbd">r</span>
            </TooltipContent>
          </Tooltip>

          <Tooltip delay={350}>
            <TooltipTrigger
              render={(tProps) => (
                <button
                  {...tProps}
                  type="button"
                  class="btn btn-icon btn-ghost desktop-only"
                  aria-label="Keyboard shortcuts"
                  onClick={() => props.onOpenShortcuts()}
                >
                  <KeyboardIcon size={14} />
                </button>
              )}
            />
            <TooltipContent side="bottom">
              Shortcuts <span class="kbd">?</span>
            </TooltipContent>
          </Tooltip>
        </div>
      </header>

      {/* Open Typographic Overview Band + Borderless Activity Histogram */}
      <section class="overview-band" aria-label="Error summary">
        <div class="metrics-row">
          <button
            type="button"
            class={{
              "metric-item": true,
              "metric-interactive": true,
              active: props.filters.status === "open" && !props.filters.severity,
            }}
            onClick={() => props.onUpdateFilters({ status: "open", severity: "", offset: 0 })}
          >
            <span class="metric-label">Open</span>
            <span class="metric-value tabular">
              {props.stats ? formatCount(props.stats.openIssues) : "—"}
            </span>
          </button>

          <button
            type="button"
            class={{
              "metric-item": true,
              "metric-interactive": true,
              active: props.filters.severity === "fatal",
            }}
            onClick={() =>
              props.onUpdateFilters({
                severity: props.filters.severity === "fatal" ? "" : "fatal",
                offset: 0,
              })
            }
          >
            <span class="metric-label">Fatal</span>
            <span
              class={{
                "metric-value": true,
                tabular: true,
                danger: (props.stats?.fatalIssues ?? 0) > 0,
              }}
            >
              {props.stats ? formatCount(props.stats.fatalIssues) : "—"}
            </span>
          </button>

          <div class="metric-item">
            <span class="metric-label">
              Events{" "}
              <span class="metric-label-sub">
                ({props.filters.range === "all" ? "all" : props.filters.range})
              </span>
            </span>
            <span class="metric-value tabular">
              {props.stats ? formatCount(props.stats.eventsInRange) : "—"}
            </span>
          </div>

          <div class="metric-item">
            <span class="metric-label">Affected users</span>
            <span class="metric-value tabular">
              {props.stats ? formatCount(props.stats.affectedUsers) : "—"}
            </span>
          </div>
        </div>

        <Histogram
          trend={props.stats?.trend ?? []}
          bucketMs={props.stats?.bucketMs ?? 86_400_000}
          range={props.filters.range}
        />
      </section>

      {/* Single-Row Search & Facet Filter Bar */}
      <div class="filter-bar">
        <div class="filter-bar-left">
          <div class="inline-search">
            <SearchIcon size={13} class="inline-search-icon" />
            <input
              ref={(el) => props.onSearchInputRef(el)}
              type="search"
              class="inline-search-input"
              aria-label="Search errors, stack traces, locations, or issue ID"
              placeholder="Filter issues, stacks, or IDs…"
              value={props.searchDraft}
              onInput={(e) => props.onSearchDraftChange(e.currentTarget.value)}
            />
            <Show
              when={props.searchDraft.length > 0}
              fallback={<span class="kbd">/</span>}
            >
              <button
                type="button"
                class="search-clear-btn"
                aria-label="Clear search"
                onClick={() => {
                  props.onSearchDraftChange("");
                  props.onUpdateFilters({ q: "", offset: 0 });
                }}
              >
                <CloseIcon size={12} />
              </button>
            </Show>
          </div>

          <Show
            when={
              showSeverityFacet() ||
              showSourceFacet() ||
              showKindFacet() ||
              showPlatformFacet() ||
              showVersionFacet() ||
              Boolean(props.filters.user) ||
              hasActiveFilters()
            }
          >
            <div class="filter-facets">
              <Show when={showSeverityFacet()}>
                <FacetSelect
                  label="Severity"
                  value={props.filters.severity}
                  options={severityOptions()}
                  onChange={(severity) => props.onUpdateFilters({ severity, offset: 0 })}
                />
              </Show>

              <Show when={showSourceFacet()}>
                <FacetSelect
                  label="Source"
                  value={props.filters.source}
                  options={sourceOptions()}
                  onChange={(source) => props.onUpdateFilters({ source, offset: 0 })}
                />
              </Show>

              <Show when={showKindFacet()}>
                <FacetSelect
                  label="Kind"
                  value={props.filters.kind}
                  options={kindOptions()}
                  onChange={(kind) => props.onUpdateFilters({ kind, offset: 0 })}
                />
              </Show>

              <Show when={showPlatformFacet()}>
                <FacetSelect
                  label="Platform"
                  value={props.filters.platform}
                  options={platformOptions()}
                  onChange={(platform) => props.onUpdateFilters({ platform, offset: 0 })}
                />
              </Show>

              <Show when={showVersionFacet()}>
                <FacetSelect
                  label="Release"
                  value={props.filters.version}
                  options={versionOptions()}
                  onChange={(version) => props.onUpdateFilters({ version, offset: 0 })}
                />
              </Show>

              <Show when={props.filters.user}>
                {(u) => (
                  <button
                    type="button"
                    class="filter-chip"
                    onClick={() => props.onUpdateFilters({ user: "", offset: 0 })}
                    aria-label={`Remove user filter ${u()}`}
                  >
                    <span>user:{u()}</span>
                    <CloseIcon size={11} />
                  </button>
                )}
              </Show>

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
          </Show>
        </div>

        <div class="filter-bar-right">
          <span class="filter-count tabular">{countLabel()}</span>

          <Show when={showSortSelect()}>
            <Select
              modal={false}
              items={SORT_OPTIONS}
              value={props.filters.sort}
              onValueChange={(next) => {
                if (next) {
                  props.onUpdateFilters({ sort: next as IssueSort, offset: 0 });
                }
              }}
            >
              <SelectTrigger class="sort-select-trigger" aria-label="Sort issues">
                <SelectValue />
                <ChevronDownIcon size={12} class="select-chevron" />
              </SelectTrigger>
              <SelectContent sideOffset={4} align="end">
                <For each={SORT_OPTIONS}>
                  {(opt) => (
                    <SelectItem value={opt.value}>
                      <span>{opt.label}</span>
                      <SelectItemIndicator>
                        <CheckIcon size={12} />
                      </SelectItemIndicator>
                    </SelectItem>
                  )}
                </For>
              </SelectContent>
            </Select>
          </Show>
        </div>
      </div>
      </Show>

      {/* Adaptive Body: Full-Width Ledger <-> Resizable Split Inspector (or single-pane on mobile) */}
      <div class="errors-body">
        <Show
          when={props.selectedId}
          fallback={
            <IssueList
              issues={props.issues}
              total={props.total}
              limit={props.limit}
              loading={props.loading}
              error={props.error}
              filters={props.filters}
              hasActiveFilters={hasActiveFilters()}
              selectedId={null}
              compact={isMobile()}
              onSelectIssue={props.onSelectIssue}
              onUpdateFilters={props.onUpdateFilters}
              onResetFilters={props.onResetFilters}
              onNotify={props.onNotify}
            />
          }
        >
          {(selId) => (
            <Show
              when={!isMobile()}
              fallback={
                <IssueInspector
                  detail={props.detail}
                  loading={props.detailLoading}
                  error={props.detailError}
                  selectedId={selId()}
                  mobileBack={true}
                  onClose={props.onCloseInspector}
                  onUpdateStatus={props.onUpdateStatus}
                  onSaveNotes={props.onSaveNotes}
                  onDelete={props.onDeleteIssue}
                  onFilterByUser={props.onFilterByUser}
                  onNotify={props.onNotify}
                />
              }
            >
              <Resizable autoSaveId="zeron-admin-errors-split-v2">
                <ResizablePanel id="ledger" defaultSize={40} minSize={28}>
                  <IssueList
                    issues={props.issues}
                    total={props.total}
                    limit={props.limit}
                    loading={props.loading}
                    error={props.error}
                    filters={props.filters}
                    hasActiveFilters={hasActiveFilters()}
                    selectedId={selId()}
                    compact={true}
                    onSelectIssue={props.onSelectIssue}
                    onUpdateFilters={props.onUpdateFilters}
                    onResetFilters={props.onResetFilters}
                    onNotify={props.onNotify}
                  />
                </ResizablePanel>

                <ResizableHandle aria-label="Resize issue list and inspector" />

                <ResizablePanel id="inspector" defaultSize={60} minSize={38}>
                  <IssueInspector
                    detail={props.detail}
                    loading={props.detailLoading}
                    error={props.detailError}
                    selectedId={selId()}
                    onClose={props.onCloseInspector}
                    onUpdateStatus={props.onUpdateStatus}
                    onSaveNotes={props.onSaveNotes}
                    onDelete={props.onDeleteIssue}
                    onFilterByUser={props.onFilterByUser}
                    onNotify={props.onNotify}
                  />
                </ResizablePanel>
              </Resizable>
            </Show>
          )}
        </Show>
      </div>
    </div>
  );
}
