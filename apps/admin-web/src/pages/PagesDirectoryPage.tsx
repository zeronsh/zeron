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
  copyText,
  formatAuthorName,
  formatBytes,
  formatCount,
  formatExactCount,
  formatRelativeTime,
  formatUtcTimestamp,
} from "../format";
import {
  CheckIcon,
  ChevronDownIcon,
  CloseIcon,
  CopyIcon,
  ExternalLinkIcon,
  FileTextIcon,
  GlobeIcon,
  LockIcon,
  MenuIcon,
  RefreshIcon,
  SearchIcon,
} from "../icons";
import type {
  AdminPageSummary,
  PageFilters,
  PageSort,
  PageVisibilityFilter,
} from "../types";

interface PagesDirectoryPageProps {
  pages: AdminPageSummary[];
  total: number;
  publicCount: number;
  privateCount: number;
  totalVersions: number;
  authors: { email: string; name: string | null; count: number }[];
  loading: boolean;
  error: string | null;
  filters: PageFilters;
  searchDraft: string;
  onSearchDraftChange: (value: string) => void;
  onUpdateFilters: (patch: Partial<PageFilters>) => void;
  onResetFilters: () => void;
  onOpenPage: (slug: string) => void;
  onRefresh: () => void;
  onOpenMobileNav: () => void;
  onNotify: (kind: "default" | "success" | "error", title: string, description?: string) => void;
}

const ALL_SENTINEL = "__all__";

const SORT_OPTIONS: { value: PageSort; label: string }[] = [
  { value: "updated", label: "Last updated" },
  { value: "created", label: "Newest" },
  { value: "title", label: "Title A–Z" },
  { value: "versions", label: "Most revisions" },
];

export function PagesDirectoryPage(props: PagesDirectoryPageProps) {
  const totalAll = () => props.publicCount + props.privateCount;

  const hasActiveFilters = createMemo(() =>
    Boolean(
      props.filters.q.trim() ||
        props.filters.visibility !== "all" ||
        props.filters.author,
    ),
  );

  const authorOptions = createMemo(() => {
    const base = [{ value: ALL_SENTINEL, label: "All authors" }];
    for (const a of props.authors) {
      const label = a.name ? `${a.name} (${a.count})` : `${a.email} (${a.count})`;
      base.push({ value: a.email, label });
    }
    return base;
  });

  const activeAuthorLabel = createMemo(() => {
    if (!props.filters.author) return "Author";
    const match = props.authors.find((a) => a.email === props.filters.author);
    return match ? formatAuthorName(match) : props.filters.author;
  });

  const copyPublicLink = (e: MouseEvent, page: AdminPageSummary) => {
    e.stopPropagation();
    if (!page.publicUrl) return;
    void copyText(page.publicUrl).then((ok) =>
      props.onNotify(
        ok ? "success" : "error",
        ok ? "Public link copied" : "Clipboard unavailable",
        ok ? page.publicUrl ?? undefined : undefined,
      ),
    );
  };

  return (
    <div class="page-view pages-dir-view">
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

          <div class="page-breadcrumb">
            <h1 class="page-title">Pages</h1>
            <span class="page-breadcrumb-sep" aria-hidden="true">/</span>
            <span class="page-breadcrumb-sub">Directory</span>
          </div>
        </div>

        <div class="page-header-right">
          <Tooltip delay={300}>
            <TooltipTrigger
              render={(tProps) => (
                <button
                  {...tProps}
                  type="button"
                  class="btn btn-ghost btn-icon"
                  aria-label="Refresh pages"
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

      <div class="pages-dir-scroll">
        {/* Open typographic overview band */}
        <section class="overview-band" aria-label="Pages overview">
          <div class="overview-grid pages-overview-grid">
            <div class="overview-stat">
              <div class="overview-label">Total pages</div>
              <div class="overview-value" title={formatExactCount(totalAll())}>
                {formatCount(totalAll())}
              </div>
            </div>
            <div class="overview-stat">
              <div class="overview-label">Public</div>
              <div class="overview-value pages-stat-public" title={formatExactCount(props.publicCount)}>
                {formatCount(props.publicCount)}
              </div>
            </div>
            <div class="overview-stat">
              <div class="overview-label">Private</div>
              <div class="overview-value" title={formatExactCount(props.privateCount)}>
                {formatCount(props.privateCount)}
              </div>
            </div>
            <div class="overview-stat">
              <div class="overview-label">Revisions</div>
              <div class="overview-value" title={formatExactCount(props.totalVersions)}>
                {formatCount(props.totalVersions)}
              </div>
            </div>
          </div>
        </section>

        {/* Filter bar */}
        <section class="filter-bar" aria-label="Filter pages">
          <div class="filter-bar-left">
            <div class="search-field">
              <SearchIcon size={13} class="search-field-icon" />
              <input
                type="search"
                class="search-input"
                placeholder="Search title, slug, description, or author…"
                aria-label="Search pages"
                value={props.searchDraft}
                onInput={(e) => props.onSearchDraftChange(e.currentTarget.value)}
              />
              <Show when={props.searchDraft.length > 0}>
                <button
                  type="button"
                  class="search-clear"
                  aria-label="Clear search"
                  onClick={() => props.onSearchDraftChange("")}
                >
                  <CloseIcon size={12} />
                </button>
              </Show>
            </div>

            <SegmentedControl
              value={props.filters.visibility}
              onValueChange={(next) => {
                if (next === "all" || next === "private" || next === "public") {
                  props.onUpdateFilters({ visibility: next as PageVisibilityFilter, offset: 0 });
                }
              }}
              class="seg-control"
              aria-label="Visibility filter"
            >
              <SegmentedControlIndicator class="seg-indicator" />
              <SegmentedControlItem value="all" class="seg-item">All</SegmentedControlItem>
              <SegmentedControlItem value="private" class="seg-item">Private</SegmentedControlItem>
              <SegmentedControlItem value="public" class="seg-item">Public</SegmentedControlItem>
            </SegmentedControl>

            <Show when={props.authors.length > 0}>
              <Select
                modal={false}
                items={authorOptions()}
                value={props.filters.author || ALL_SENTINEL}
                onValueChange={(next) => {
                  if (!next) return;
                  props.onUpdateFilters({
                    author: next === ALL_SENTINEL ? "" : next,
                    offset: 0,
                  });
                }}
              >
                <SelectTrigger
                  class={{ "facet-select-trigger": true, active: Boolean(props.filters.author) }}
                  aria-label="Filter by author"
                >
                  <span class="facet-select-label">{activeAuthorLabel()}</span>
                  <ChevronDownIcon size={12} class="facet-select-chevron" />
                </SelectTrigger>
                <SelectContent class="select-content" sideOffset={4}>
                  <For each={authorOptions()}>
                    {(opt) => (
                      <SelectItem value={opt.value} class="select-item">
                        <span>{opt.label}</span>
                        <SelectItemIndicator class="select-item-check">
                          <CheckIcon size={12} />
                        </SelectItemIndicator>
                      </SelectItem>
                    )}
                  </For>
                </SelectContent>
              </Select>
            </Show>

            <Show when={hasActiveFilters()}>
              <button
                type="button"
                class="btn btn-ghost btn-xs"
                onClick={() => props.onResetFilters()}
              >
                Reset
              </button>
            </Show>
          </div>

          <div class="filter-bar-right">
            <span class="filter-count">
              {formatExactCount(props.total)} {props.total === 1 ? "page" : "pages"}
            </span>

            <Select
              modal={false}
              items={SORT_OPTIONS}
              value={props.filters.sort}
              onValueChange={(next) => {
                if (next === "updated" || next === "created" || next === "title" || next === "versions") {
                  props.onUpdateFilters({ sort: next, offset: 0 });
                }
              }}
            >
              <SelectTrigger class="facet-select-trigger" aria-label="Sort pages">
                <SelectValue />
                <ChevronDownIcon size={12} class="facet-select-chevron" />
              </SelectTrigger>
              <SelectContent class="select-content" sideOffset={4} align="end">
                <For each={SORT_OPTIONS}>
                  {(opt) => (
                    <SelectItem value={opt.value} class="select-item">
                      <span>{opt.label}</span>
                      <SelectItemIndicator class="select-item-check">
                        <CheckIcon size={12} />
                      </SelectItemIndicator>
                    </SelectItem>
                  )}
                </For>
              </SelectContent>
            </Select>
          </div>
        </section>

        {/* Error banner */}
        <Show when={props.error}>
          {(err) => (
            <div class="pages-error-state">
              <span>Failed to load pages: {err()}</span>
              <button type="button" class="btn btn-xs" onClick={() => props.onRefresh()}>
                Retry
              </button>
            </div>
          )}
        </Show>

        {/* Directory listing */}
        <Show
          when={props.pages.length > 0}
          fallback={
            <Show
              when={!props.loading}
              fallback={<div class="pages-empty-state">Loading pages…</div>}
            >
              <div class="pages-empty-state">
                <div class="pages-empty-icon">
                  <FileTextIcon size={20} />
                </div>
                <h2 class="pages-empty-title">
                  {hasActiveFilters() ? "No matching pages" : "No pages published yet"}
                </h2>
                <p class="pages-empty-desc">
                  {hasActiveFilters()
                    ? "Try clearing your search or visibility filters."
                    : "Publish editorial reports, postmortems, or interactive briefs directly from any agent connected to the Zeron Admin MCP."}
                </p>
                <Show when={!hasActiveFilters()}>
                  <div class="pages-empty-hint">
                    <code>get_pages_guide</code> → <code>publish_page</code>
                  </div>
                </Show>
              </div>
            </Show>
          }
        >
          <div class="pages-table-wrap">
            <table class="pages-table">
              <thead>
                <tr>
                  <th>Page</th>
                  <th class="col-author">Built by</th>
                  <th class="col-vis">Visibility</th>
                  <th class="col-ver">Revision</th>
                  <th class="col-updated">Updated</th>
                  <th class="col-actions" aria-label="Actions" />
                </tr>
              </thead>
              <tbody>
                <For each={props.pages}>
                  {(page) => {
                    const creatorName = () => formatAuthorName(page.createdBy);
                    const updatedByOther = () =>
                      page.updatedBy.email !== page.createdBy.email;

                    return (
                      <tr
                        class="pages-row"
                        tabindex="0"
                        onClick={() => props.onOpenPage(page.slug)}
                        onKeyDown={(e) => {
                          if (e.key === "Enter" || e.key === " ") {
                            e.preventDefault();
                            props.onOpenPage(page.slug);
                          }
                        }}
                      >
                        <td class="pages-cell-main">
                          <div class="pages-row-title">{page.title}</div>
                          <Show when={page.description}>
                            {(desc) => <div class="pages-row-desc">{desc()}</div>}
                          </Show>
                          <div class="pages-row-slug">/{page.slug}</div>
                        </td>
                        <td class="col-author">
                          <div class="pages-author-cell" title={page.createdBy.email}>
                            <span class="pages-author-name">{creatorName()}</span>
                            <Show when={updatedByOther()}>
                              <span class="pages-author-sub">
                                Edited by {formatAuthorName(page.updatedBy)}
                              </span>
                            </Show>
                          </div>
                        </td>
                        <td class="col-vis">
                          <Show
                            when={page.visibility === "public"}
                            fallback={
                              <span class="vis-pill vis-private">
                                <LockIcon size={11} />
                                <span>Private</span>
                              </span>
                            }
                          >
                            <span class="vis-pill vis-public">
                              <GlobeIcon size={11} />
                              <span>Public</span>
                            </span>
                          </Show>
                        </td>
                        <td class="col-ver">
                          <span class="ver-pill">v{page.currentVersion}</span>
                          <span class="pages-size">{formatBytes(page.currentSizeBytes)}</span>
                        </td>
                        <td class="col-updated" title={formatUtcTimestamp(page.updatedAt)}>
                          <span class="pages-time">{formatRelativeTime(page.updatedAt)}</span>
                        </td>
                        <td class="col-actions">
                          <Show when={page.publicUrl}>
                            {(pubUrl) => (
                              <div class="pages-row-actions">
                                <button
                                  type="button"
                                  class="btn btn-ghost btn-icon btn-xs"
                                  title="Copy public link"
                                  aria-label={`Copy public link for ${page.title}`}
                                  onClick={(e) => copyPublicLink(e, page)}
                                >
                                  <CopyIcon size={12} />
                                </button>
                                <a
                                  href={pubUrl()}
                                  target="_blank"
                                  rel="noopener noreferrer"
                                  class="btn btn-ghost btn-icon btn-xs"
                                  title="Open public page"
                                  aria-label={`Open public page ${page.title}`}
                                  onClick={(e) => e.stopPropagation()}
                                >
                                  <ExternalLinkIcon size={12} />
                                </a>
                              </div>
                            )}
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
