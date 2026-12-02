import {
  Dialog,
  DialogBackdrop,
  DialogClose,
  DialogContent,
  DialogTitle,
} from "@ui-sdk/solid/dialog";
import { Tooltip, TooltipContent, TooltipTrigger } from "@ui-sdk/solid/tooltip";
import { createMemo, createSignal, For, Show } from "solid-js";
import {
  copyText,
  formatCount,
  formatExactCount,
  formatPlatformLabel,
  formatRelativeTime,
  formatUtcTimestamp,
  isStagingOrLocalHost,
} from "../format";
import {
  CheckCircleIcon,
  ChevronLeftIcon,
  ChevronRightIcon,
  CloseIcon,
  CopyIcon,
  TerminalIcon,
} from "../icons";
import type { ErrorIssue, IssueFilters } from "../types";

interface IssueListProps {
  issues: ErrorIssue[];
  total: number;
  limit: number;
  loading: boolean;
  error: string | null;
  filters: IssueFilters;
  hasActiveFilters: boolean;
  selectedId: string | null;
  compact: boolean;
  onSelectIssue: (id: string) => void;
  onUpdateFilters: (patch: Partial<IssueFilters>) => void;
  onResetFilters: () => void;
  onNotify: (kind: "default" | "success" | "error", title: string, description?: string) => void;
}

function dotClassForIssue(issue: ErrorIssue): string {
  if (issue.status === "resolved") return "dot dot-resolved";
  if (issue.status === "ignored") return "dot dot-ignored";
  if (issue.severity === "fatal") return "dot dot-fatal";
  if (issue.severity === "warning") return "dot dot-warning";
  return "dot dot-error";
}

export function IssueList(props: IssueListProps) {
  const [testDialogOpen, setTestDialogOpen] = createSignal(false);

  const rangeLabel = createMemo(() => {
    if (props.total === 0) return "0 issues";
    const start = props.filters.offset + 1;
    const end = Math.min(props.filters.offset + props.issues.length, props.total);
    return `${formatExactCount(start)}–${formatExactCount(end)} of ${formatExactCount(props.total)}`;
  });

  const canPrev = createMemo(() => props.filters.offset > 0);
  const canNext = createMemo(() => props.filters.offset + props.limit < props.total);

  const ingestEndpoint = createMemo(() => {
    const env = isStagingOrLocalHost();
    if (env === "staging") return "https://staging.zeron.sh/telemetry/errors";
    if (env === "local") return "http://localhost:27640/telemetry/errors";
    return "https://edge.zeron.sh/telemetry/errors";
  });

  const sampleCurl = createMemo(
    () => `curl -sS -X POST ${ingestEndpoint()} \\
  -H 'content-type: application/json' \\
  -d '{
    "events": [{
      "kind": "ui_error",
      "severity": "error",
      "source": "zgx-ui",
      "message": "duplicate virtual list child key",
      "location": "ui/components/virtual_list.luau:142",
      "appVersion": "0.3.16",
      "platform": "macos"
    }]
  }'`,
  );

  return (
    <div class={{ "ledger-pane": true, "ledger-compact": props.compact }}>
      {/* Column header in full-width ledger mode when rows exist */}
      <Show when={!props.compact && props.issues.length > 0}>
        <div class="ledger-cols-head" aria-hidden="true">
          <span>Issue</span>
          <span>Context</span>
          <span class="col-num">Events</span>
          <span class="col-num">Users</span>
          <span class="col-num">Last seen</span>
        </div>
      </Show>

      <div class="ledger-scroll" role="listbox" aria-label="Error issues">
        <Show when={props.error}>
          {(err) => (
            <div class="empty-state">
              <div class="empty-title">Failed to load issues</div>
              <p class="empty-desc mono">{err()}</p>
            </div>
          )}
        </Show>

        <Show when={!props.error && props.loading && props.issues.length === 0}>
          <div class="empty-state">
            <p class="empty-desc">Loading issues…</p>
          </div>
        </Show>

        <Show when={!props.error && !props.loading && props.issues.length === 0}>
          <div class="empty-state">
            <Show
              when={props.hasActiveFilters || props.filters.status !== "open"}
              fallback={
                <>
                  <div class="empty-icon">
                    <CheckCircleIcon size={18} />
                  </div>
                  <div class="empty-title">No errors in this window</div>
                  <p class="empty-desc">
                    Captured crashes, panics, and UI errors stream into Cloudflare D1 and index
                    automatically.
                  </p>
                  <div class="empty-actions">
                    <button
                      type="button"
                      class="btn btn-sm"
                      onClick={() => setTestDialogOpen(true)}
                    >
                      <TerminalIcon size={13} />
                      Send test event
                    </button>
                  </div>
                </>
              }
            >
              <div class="empty-title">No matching issues</div>
              <p class="empty-desc">
                No {props.filters.status === "all" ? "" : `${props.filters.status} `}issues match
                your current filters or search query.
              </p>
              <Show when={props.hasActiveFilters}>
                <div class="empty-actions">
                  <button
                    type="button"
                    class="btn btn-sm"
                    onClick={() => props.onResetFilters()}
                  >
                    Reset filters
                  </button>
                </div>
              </Show>
            </Show>
          </div>
        </Show>

        <For each={props.issues}>
          {(issue) => (
            <Show
              when={props.compact}
              fallback={
                <button
                  type="button"
                  role="option"
                  aria-selected={props.selectedId === issue.id ? "true" : "false"}
                  data-issue-id={issue.id}
                  class={{
                    "issue-row": true,
                    "issue-row-wide": true,
                    selected: props.selectedId === issue.id,
                  }}
                  onClick={() => props.onSelectIssue(issue.id)}
                >
                  <div class="issue-col-main">
                    <div class="issue-row-top">
                      <span class={dotClassForIssue(issue)} />
                      <span class="issue-row-title">{issue.title}</span>
                    </div>
                    <Show when={issue.sampleLocation}>
                      {(loc) => <div class="issue-row-loc">{loc()}</div>}
                    </Show>
                  </div>

                  <div class="issue-col-tags">
                    <span
                      class={{
                        "meta-tag": true,
                        danger: issue.severity === "fatal",
                        warning: issue.severity === "warning",
                      }}
                    >
                      {issue.kind}
                    </span>
                    <span class="meta-tag">{issue.source}</span>
                    <Show when={issue.lastVersion}>
                      {(ver) => <span class="issue-col-sub mono">v{ver()}</span>}
                    </Show>
                    <Show when={issue.lastPlatform}>
                      {(plat) => (
                        <span class="issue-col-sub">{formatPlatformLabel(plat())}</span>
                      )}
                    </Show>
                  </div>

                  <div class="issue-col-num tabular">
                    {formatCount(issue.eventCount)}
                  </div>

                  <div class="issue-col-num tabular">
                    {formatCount(issue.affectedUsers)}
                  </div>

                  <div class="issue-col-time">
                    <Tooltip delay={350}>
                      <TooltipTrigger
                        render={(tProps) => (
                          <span {...tProps} class="issue-row-time">
                            {formatRelativeTime(issue.lastSeen)}
                          </span>
                        )}
                      />
                      <TooltipContent side="left">
                        {formatUtcTimestamp(issue.lastSeen)}
                      </TooltipContent>
                    </Tooltip>
                  </div>
                </button>
              }
            >
              <button
                type="button"
                role="option"
                aria-selected={props.selectedId === issue.id ? "true" : "false"}
                data-issue-id={issue.id}
                class={{
                  "issue-row": true,
                  "issue-row-compact": true,
                  selected: props.selectedId === issue.id,
                }}
                onClick={() => props.onSelectIssue(issue.id)}
              >
                <div class="issue-row-main">
                  <div class="issue-row-top">
                    <span class={dotClassForIssue(issue)} />
                    <span class="issue-row-title">{issue.title}</span>
                  </div>

                  <Show when={issue.sampleLocation}>
                    {(loc) => <div class="issue-row-loc">{loc()}</div>}
                  </Show>

                  <div class="issue-row-meta">
                    <span
                      class={{
                        "meta-tag": true,
                        danger: issue.severity === "fatal",
                        warning: issue.severity === "warning",
                      }}
                    >
                      {issue.kind}
                    </span>
                    <span class="meta-tag">{issue.source}</span>
                    <Show when={issue.lastVersion}>
                      {(ver) => <span class="mono">v{ver()}</span>}
                    </Show>
                  </div>
                </div>

                <div class="issue-row-stats">
                  <div class="issue-row-counts">
                    <span>
                      {formatCount(issue.eventCount)}
                      <span class="issue-row-count-unit">ev</span>
                    </span>
                    <span>
                      {formatCount(issue.affectedUsers)}
                      <span class="issue-row-count-unit">u</span>
                    </span>
                  </div>
                  <Tooltip delay={350}>
                    <TooltipTrigger
                      render={(tProps) => (
                        <span {...tProps} class="issue-row-time">
                          {formatRelativeTime(issue.lastSeen)}
                        </span>
                      )}
                    />
                    <TooltipContent side="left">
                      {formatUtcTimestamp(issue.lastSeen)}
                    </TooltipContent>
                  </Tooltip>
                </div>
              </button>
            </Show>
          )}
        </For>
      </div>

      {/* Pagination Footer */}
      <Show when={props.total > props.limit}>
        <div class="ledger-foot">
          <span class="tabular">{rangeLabel()}</span>
          <div class="pager-actions">
            <button
              type="button"
              class="btn btn-xs"
              disabled={!canPrev()}
              onClick={() =>
                props.onUpdateFilters({
                  offset: Math.max(0, props.filters.offset - props.limit),
                })
              }
            >
              <ChevronLeftIcon size={12} />
              Prev
            </button>
            <button
              type="button"
              class="btn btn-xs"
              disabled={!canNext()}
              onClick={() =>
                props.onUpdateFilters({
                  offset: props.filters.offset + props.limit,
                })
              }
            >
              Next
              <ChevronRightIcon size={12} />
            </button>
          </div>
        </div>
      </Show>

      {/* On-demand test ingestion dialog (keeps empty state clean) */}
      <Dialog open={testDialogOpen()} onOpenChange={setTestDialogOpen}>
        <DialogBackdrop />
        <DialogContent class="test-event-dialog">
          <div class="shortcuts-header">
            <DialogTitle class="shortcuts-title">Send test error event</DialogTitle>
            <DialogClose class="btn btn-icon btn-ghost" aria-label="Close">
              <CloseIcon size={14} />
            </DialogClose>
          </div>
          <div class="test-event-body">
            <p class="test-event-desc">
              POST a synthetic error payload to verify ingestion into Cloudflare D1 and FTS5
              indexing:
            </p>
            <pre class="code-snippet">{sampleCurl()}</pre>
            <div class="test-event-foot">
              <button
                type="button"
                class="btn btn-sm btn-primary"
                onClick={async () => {
                  const ok = await copyText(sampleCurl());
                  props.onNotify(
                    ok ? "success" : "error",
                    ok ? "curl command copied" : "Clipboard unavailable",
                  );
                }}
              >
                <CopyIcon size={12} />
                Copy curl command
              </button>
            </div>
          </div>
        </DialogContent>
      </Dialog>
    </div>
  );
}
