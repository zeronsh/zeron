import {
  AlertDialog,
  AlertDialogBackdrop,
  AlertDialogClose,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogTitle,
} from "@ui-sdk/solid/alert-dialog";
import {
  Menu,
  MenuContent,
  MenuItem,
  MenuItemIcon,
  MenuSeparator,
  MenuTrigger,
} from "@ui-sdk/solid/menu";
import {
  SegmentedControl,
  SegmentedControlIndicator,
  SegmentedControlItem,
} from "@ui-sdk/solid/segmented-control";
import {
  Tabs,
  TabsIndicator,
  TabsList,
  TabsPanel,
  TabsTab,
} from "@ui-sdk/solid/tabs";
import { Tooltip, TooltipContent, TooltipTrigger } from "@ui-sdk/solid/tooltip";
import { createEffect, createMemo, createSignal, For, Show } from "solid-js";
import {
  copyText,
  formatExactCount,
  formatPlatformLabel,
  formatRelativeTime,
  formatShortTimestamp,
  formatUtcTimestamp,
  parseStackTrace,
} from "../format";
import {
  CheckIcon,
  ChevronLeftIcon,
  ChevronRightIcon,
  CloseIcon,
  CopyIcon,
  LinkIcon,
  MoreIcon,
  RotateCcwIcon,
  SlashCircleIcon,
  TrashIcon,
} from "../icons";
import type {
  BreadcrumbItem,
  CountBucket,
  IssueDetailResponse,
  IssueStatus,
} from "../types";

interface IssueInspectorProps {
  detail: IssueDetailResponse | null;
  loading: boolean;
  error: string | null;
  selectedId: string;
  mobileBack?: boolean;
  onClose: () => void;
  onUpdateStatus: (issueId: string, status: IssueStatus) => Promise<void>;
  onSaveNotes: (issueId: string, notes: string) => Promise<void>;
  onDelete: (issueId: string) => Promise<void>;
  onFilterByUser: (userQuery: string) => void;
  onNotify: (kind: "default" | "success" | "error", title: string, description?: string) => void;
}

type TraceMode = "app" | "full" | "raw";

function normalizeBreadcrumbs(raw: unknown): BreadcrumbItem[] {
  if (!Array.isArray(raw)) return [];
  return raw.filter((item): item is BreadcrumbItem => Boolean(item && typeof item === "object"));
}

function formatCrumbTime(val: number | string | undefined): string {
  if (typeof val === "number" && Number.isFinite(val)) {
    const ms = val > 1e12 ? val : val * 1000;
    const d = new Date(ms);
    const pad = (n: number) => String(n).padStart(2, "0");
    return `${pad(d.getHours())}:${pad(d.getMinutes())}:${pad(d.getSeconds())}`;
  }
  if (typeof val === "string" && val.trim()) {
    return val.slice(0, 12);
  }
  return "—";
}

function BreakdownCard(props: { title: string; items: CountBucket[] }) {
  const maxVal = createMemo(() => {
    let m = 1;
    for (const item of props.items) {
      if (item.count > m) m = item.count;
    }
    return m;
  });

  return (
    <div class="breakdown-card">
      <div class="breakdown-title">{props.title}</div>
      <Show
        when={props.items.length > 0}
        fallback={<div style={{ color: "var(--ink-4)", "font-size": "11.5px" }}>No data</div>}
      >
        <For each={props.items.slice(0, 6)}>
          {(row) => (
            <div class="breakdown-row">
              <div class="breakdown-row-top">
                <span class="breakdown-name">{row.name}</span>
                <span class="breakdown-count">{formatExactCount(row.count)}</span>
              </div>
              <div class="breakdown-track">
                <div
                  class="breakdown-fill"
                  style={{ width: `${Math.max(4, Math.round((row.count / maxVal()) * 100))}%` }}
                />
              </div>
            </div>
          )}
        </For>
      </Show>
    </div>
  );
}

export function IssueInspector(props: IssueInspectorProps) {
  const [activeTab, setActiveTab] = createSignal<string>("trace");
  const [eventIdx, setEventIdx] = createSignal(0);
  const [traceMode, setTraceMode] = createSignal<TraceMode>("app");
  const [notesDraft, setNotesDraft] = createSignal("");
  const [savingNotes, setSavingNotes] = createSignal(false);
  const [mutatingStatus, setMutatingStatus] = createSignal(false);
  const [deleteOpen, setDeleteOpen] = createSignal(false);

  // Reset occurrence index and notes draft whenever the inspected issue changes
  createEffect(
    () => props.detail?.issue,
    (issue, prev) => {
      if (!issue) {
        setEventIdx(0);
        setNotesDraft("");
        return;
      }
      if (!prev || prev.id !== issue.id) {
        setEventIdx(0);
        setNotesDraft(issue.notes ?? "");
      } else if (prev.notes !== issue.notes) {
        setNotesDraft(issue.notes ?? "");
      }
    },
  );

  const issue = createMemo(() => props.detail?.issue ?? null);
  const events = createMemo(() => props.detail?.events ?? []);
  const currentEvent = createMemo(() => {
    const list = events();
    const idx = Math.min(Math.max(0, eventIdx()), Math.max(0, list.length - 1));
    return list[idx] ?? null;
  });

  const rawStack = createMemo(
    () => currentEvent()?.stack ?? issue()?.sampleStack ?? null,
  );
  const parsedFrames = createMemo(() => parseStackTrace(rawStack()));
  const appFrames = createMemo(() => parsedFrames().filter((f) => f.isApp));

  const visibleFrames = createMemo(() => {
    if (traceMode() === "app" && appFrames().length > 0) {
      return appFrames();
    }
    return parsedFrames();
  });

  const hiddenRuntimeCount = createMemo(() => {
    if (traceMode() !== "app" || appFrames().length === 0) return 0;
    return parsedFrames().length - appFrames().length;
  });

  const breadcrumbs = createMemo(() =>
    normalizeBreadcrumbs(currentEvent()?.breadcrumbs),
  );

  const notesDirty = createMemo(() => {
    const cur = issue();
    if (!cur) return false;
    return notesDraft().trim() !== (cur.notes ?? "").trim();
  });

  const runStatusChange = async (status: IssueStatus) => {
    const cur = issue();
    if (!cur || mutatingStatus()) return;
    setMutatingStatus(true);
    try {
      await props.onUpdateStatus(cur.id, status);
    } finally {
      setMutatingStatus(false);
    }
  };

  const runSaveNotes = async () => {
    const cur = issue();
    if (!cur || savingNotes() || !notesDirty()) return;
    setSavingNotes(true);
    try {
      await props.onSaveNotes(cur.id, notesDraft());
    } finally {
      setSavingNotes(false);
    }
  };

  const handleMenuAction = async (action: string) => {
    const cur = issue();
    if (!cur) return;
    if (action === "copy-stack") {
      const text = rawStack() ?? cur.sampleMessage;
      const ok = await copyText(text);
      props.onNotify(ok ? "success" : "error", ok ? "Stack trace copied" : "Clipboard unavailable");
    } else if (action === "copy-json") {
      const payload = currentEvent() ?? cur;
      const ok = await copyText(JSON.stringify(payload, null, 2));
      props.onNotify(ok ? "success" : "error", ok ? "Event JSON copied" : "Clipboard unavailable");
    } else if (action === "copy-link") {
      const url = new URL(window.location.href);
      url.searchParams.set("issue", cur.id);
      const ok = await copyText(url.toString());
      props.onNotify(ok ? "success" : "error", ok ? "Issue link copied" : "Clipboard unavailable");
    } else if (action === "copy-id") {
      const ok = await copyText(cur.id);
      props.onNotify(ok ? "success" : "error", ok ? `Copied ${cur.id}` : "Clipboard unavailable");
    } else if (action === "delete") {
      setDeleteOpen(true);
    }
  };

  return (
    <div class="inspector-pane">
      <Show when={props.mobileBack}>
        <div class="inspector-mobile-bar">
          <button
            type="button"
            class="btn btn-ghost inspector-back-btn"
            onClick={() => props.onClose()}
          >
            <ChevronLeftIcon size={15} />
            <span>Issues</span>
          </button>
          <span class="inspector-mobile-id mono">{props.selectedId}</span>
        </div>
      </Show>
      <Show
        when={issue()}
        fallback={
          <div class="inspector-empty">
            <Show
              when={props.error}
              fallback={
                <p class="inspector-empty-desc">
                  {props.loading ? "Loading issue details…" : "Issue not found."}
                </p>
              }
            >
              {(err) => (
                <>
                  <h2 class="inspector-empty-title">Could not load issue</h2>
                  <p class="inspector-empty-desc mono">{err()}</p>
                </>
              )}
            </Show>
            <button
              type="button"
              class="btn btn-sm"
              style={{ "margin-top": "12px" }}
              onClick={() => props.onClose()}
            >
              Close inspector
            </button>
          </div>
        }
      >
          {(cur) => (
            <>
              {/* Sticky Header */}
              <div class="inspector-head">
                <div class="inspector-head-row">
                  <div class="inspector-title-group">
                    <div class="inspector-badges">
                      <span
                        class={{
                          "meta-tag": true,
                          danger: cur().severity === "fatal",
                          warning: cur().severity === "warning",
                        }}
                      >
                        {cur().severity}
                      </span>
                      <span class="meta-tag">{cur().kind}</span>
                      <span class="meta-tag">{cur().source}</span>
                      <span
                        class={{
                          "meta-tag": true,
                          success: cur().status === "resolved",
                        }}
                      >
                        {cur().status}
                      </span>
                      <span class="inspector-id">{cur().id}</span>
                    </div>

                    <h1 class="inspector-title">{cur().title}</h1>

                    <Show when={cur().sampleLocation}>
                      {(loc) => <div class="inspector-location">{loc()}</div>}
                    </Show>
                  </div>

                  <div class="inspector-actions">
                    <Tooltip delay={350} shortcut="e">
                      <TooltipTrigger
                        render={(tProps) => (
                          <button
                            {...tProps}
                            type="button"
                            class={{
                              btn: true,
                              "btn-primary": cur().status === "open",
                            }}
                            disabled={mutatingStatus()}
                            onClick={() =>
                              runStatusChange(cur().status === "resolved" ? "open" : "resolved")
                            }
                          >
                            <Show
                              when={cur().status === "resolved"}
                              fallback={
                                <>
                                  <CheckIcon size={13} />
                                  Resolve
                                </>
                              }
                            >
                              <RotateCcwIcon size={13} />
                              Reopen
                            </Show>
                          </button>
                        )}
                      />
                      <TooltipContent side="bottom">
                        {cur().status === "resolved" ? "Reopen issue" : "Mark resolved"}
                        <span class="kbd">e</span>
                      </TooltipContent>
                    </Tooltip>

                    <Tooltip delay={350}>
                      <TooltipTrigger
                        render={(tProps) => (
                          <button
                            {...tProps}
                            type="button"
                            class="btn"
                            disabled={mutatingStatus()}
                            onClick={() =>
                              runStatusChange(cur().status === "ignored" ? "open" : "ignored")
                            }
                          >
                            <SlashCircleIcon size={13} />
                            {cur().status === "ignored" ? "Unignore" : "Ignore"}
                          </button>
                        )}
                      />
                      <TooltipContent side="bottom">
                        {cur().status === "ignored" ? "Restore to open" : "Mute this fingerprint"}
                        <span class="kbd">i</span>
                      </TooltipContent>
                    </Tooltip>

                    <Menu onAction={(val) => void handleMenuAction(val)}>
                      <MenuTrigger
                        class="btn btn-icon"
                        aria-label="More issue actions"
                      >
                        <MoreIcon size={14} />
                      </MenuTrigger>
                      <MenuContent side="bottom" align="end" sideOffset={4}>
                        <MenuItem value="copy-stack">
                          <MenuItemIcon>
                            <CopyIcon size={13} />
                          </MenuItemIcon>
                          Copy stack trace
                        </MenuItem>
                        <MenuItem value="copy-json">
                          <MenuItemIcon>
                            <CopyIcon size={13} />
                          </MenuItemIcon>
                          Copy event JSON
                        </MenuItem>
                        <MenuItem value="copy-link">
                          <MenuItemIcon>
                            <LinkIcon size={13} />
                          </MenuItemIcon>
                          Copy issue link
                        </MenuItem>
                        <MenuItem value="copy-id">
                          <MenuItemIcon>
                            <CopyIcon size={13} />
                          </MenuItemIcon>
                          Copy issue ID
                        </MenuItem>
                        <MenuSeparator />
                        <MenuItem value="delete" data-danger="true">
                          <MenuItemIcon>
                            <TrashIcon size={13} />
                          </MenuItemIcon>
                          Delete issue…
                        </MenuItem>
                      </MenuContent>
                    </Menu>

                    <Show when={!props.mobileBack}>
                      <Tooltip delay={350}>
                        <TooltipTrigger
                          render={(tProps) => (
                            <button
                              {...tProps}
                              type="button"
                              class="btn btn-icon btn-ghost"
                              aria-label="Close inspector"
                              onClick={() => props.onClose()}
                            >
                              <CloseIcon size={14} />
                            </button>
                          )}
                        />
                        <TooltipContent side="bottom">
                          Close <span class="kbd">esc</span>
                        </TooltipContent>
                      </Tooltip>
                    </Show>
                  </div>
                </div>

                <div class="inspector-facts">
                  <span>
                    <strong>{formatExactCount(cur().eventCount)}</strong> events
                  </span>
                  <span>
                    <strong>{formatExactCount(cur().affectedUsers)}</strong> affected users
                  </span>
                  <span>
                    First seen <strong>{formatRelativeTime(cur().firstSeen)}</strong> ago
                  </span>
                  <span>
                    Last seen <strong>{formatRelativeTime(cur().lastSeen)}</strong> ago
                  </span>
                  <Show when={cur().resolvedAt}>
                    {(ts) => (
                      <span>
                        Resolved {formatShortTimestamp(ts())}
                        <Show when={cur().resolvedBy}>
                          {(by) => ` by ${by()}`}
                        </Show>
                        <Show when={cur().resolvedVersion}>
                          {(v) => ` (v${v()})`}
                        </Show>
                      </span>
                    )}
                  </Show>
                </div>
              </div>

              {/* Occurrence Stepper */}
              <Show when={currentEvent()}>
                {(ev) => (
                  <div class="occurrence-bar">
                    <div class="occurrence-nav">
                      <Show when={events().length > 1}>
                        <button
                          type="button"
                          class="btn btn-xs btn-icon"
                          aria-label="Newer occurrence"
                          disabled={eventIdx() <= 0}
                          onClick={() => setEventIdx((i) => Math.max(0, i - 1))}
                        >
                          <ChevronLeftIcon size={12} />
                        </button>
                        <button
                          type="button"
                          class="btn btn-xs btn-icon"
                          aria-label="Older occurrence"
                          disabled={eventIdx() >= events().length - 1}
                          onClick={() =>
                            setEventIdx((i) => Math.min(events().length - 1, i + 1))
                          }
                        >
                          <ChevronRightIcon size={12} />
                        </button>
                      </Show>
                      <span class="tabular">
                        Event {eventIdx() + 1} of {events().length}
                      </span>
                    </div>

                    <div class="occurrence-meta">
                      <span>{formatUtcTimestamp(ev().createdAt)}</span>
                      <Show when={ev().appVersion}>
                        {(v) => <span>v{v()}</span>}
                      </Show>
                      <Show when={ev().platform}>
                        {(p) => (
                          <span>
                            {formatPlatformLabel(p())}
                            <Show when={ev().arch}>{(a) => `/${a()}`}</Show>
                          </span>
                        )}
                      </Show>
                      <Show when={ev().userEmail ?? ev().userId}>
                        {(u) => <span>{u()}</span>}
                      </Show>
                    </div>
                  </div>
                )}
              </Show>

              {/* Inspector Tabs */}
              <Tabs
                class="inspector-tabs"
                value={activeTab()}
                onValueChange={(next) => {
                  if (next) setActiveTab(next);
                }}
              >
                <TabsList aria-label="Issue details">
                  <TabsTab value="trace">Trace</TabsTab>
                  <TabsTab value="breadcrumbs">
                    <span>Breadcrumbs</span>
                    <Show when={breadcrumbs().length > 0}>
                      <span class="tab-count">{breadcrumbs().length}</span>
                    </Show>
                  </TabsTab>
                  <TabsTab value="context">Context</TabsTab>
                  <TabsTab value="impact">
                    <span>Impact</span>
                    <span class="tab-count">{cur().affectedUsers}</span>
                  </TabsTab>
                  <TabsIndicator />
                </TabsList>

                {/* Tab: Trace & Notes */}
                <TabsPanel value="trace">
                  <div class="detail-section">
                    <div class="detail-section-head">
                      <span class="detail-section-title">Message</span>
                      <button
                        type="button"
                        class="btn btn-xs btn-ghost"
                        onClick={async () => {
                          const msg = currentEvent()?.message ?? cur().sampleMessage;
                          const ok = await copyText(msg);
                          props.onNotify(ok ? "success" : "error", ok ? "Message copied" : "Clipboard unavailable");
                        }}
                      >
                        <CopyIcon size={12} />
                        Copy
                      </button>
                    </div>
                    <div class="message-block">
                      {currentEvent()?.message ?? cur().sampleMessage}
                    </div>
                  </div>

                  <div class="detail-section">
                    <div class="detail-section-head">
                      <span class="detail-section-title">Stack trace</span>
                      <Show when={rawStack()}>
                        <div style={{ display: "flex", "align-items": "center", gap: "6px" }}>
                          <SegmentedControl
                            class="seg-compact"
                            aria-label="Stack trace view"
                            value={traceMode()}
                            onValueChange={(next) => {
                              if (next) setTraceMode(next as TraceMode);
                            }}
                          >
                            <SegmentedControlIndicator />
                            <SegmentedControlItem
                              value="app"
                              disabled={appFrames().length === 0}
                            >
                              App ({appFrames().length})
                            </SegmentedControlItem>
                            <SegmentedControlItem value="full">
                              Full ({parsedFrames().length})
                            </SegmentedControlItem>
                            <SegmentedControlItem value="raw">Raw</SegmentedControlItem>
                          </SegmentedControl>
                          <button
                            type="button"
                            class="btn btn-xs btn-ghost"
                            onClick={() => void handleMenuAction("copy-stack")}
                          >
                            <CopyIcon size={12} />
                            Copy
                          </button>
                        </div>
                      </Show>
                    </div>

                    <Show
                      when={rawStack()}
                      fallback={
                        <div
                          class="stack-box"
                          style={{ padding: "12px", color: "var(--ink-3)", "font-size": "12px" }}
                        >
                          No stack trace was attached to this event.
                        </div>
                      }
                    >
                      {(stackStr) => (
                        <div class="stack-box">
                          <Show
                            when={traceMode() !== "raw" && parsedFrames().length > 0}
                            fallback={<pre class="stack-raw">{stackStr()}</pre>}
                          >
                            <For each={visibleFrames()}>
                              {(frame) => (
                                <div
                                  class={{
                                    "stack-frame": true,
                                    app: frame.isApp,
                                    runtime: !frame.isApp,
                                  }}
                                >
                                  <span class="stack-idx">{frame.index}</span>
                                  <div class="stack-body">
                                    <Show
                                      when={frame.symbol}
                                      fallback={<span>{frame.raw}</span>}
                                    >
                                      {(sym) => <span class="stack-symbol">{sym()}</span>}
                                    </Show>
                                    <Show when={frame.location}>
                                      {(loc) => <span class="stack-loc">{loc()}</span>}
                                    </Show>
                                  </div>
                                </div>
                              )}
                            </For>
                            <Show when={hiddenRuntimeCount() > 0}>
                              <div class="stack-muted-notice">
                                <span>
                                  {hiddenRuntimeCount()} runtime / framework frames hidden
                                </span>
                                <button
                                  type="button"
                                  class="btn btn-xs btn-ghost"
                                  onClick={() => setTraceMode("full")}
                                >
                                  Show full trace
                                </button>
                              </div>
                            </Show>
                          </Show>
                        </div>
                      )}
                    </Show>
                  </div>

                  {/* Operator Notes */}
                  <div class="detail-section">
                    <div class="detail-section-head">
                      <span class="detail-section-title">Operator notes</span>
                    </div>
                    <textarea
                      class="notes-textarea"
                      placeholder="Root cause, linked PR or commit, mitigation status…"
                      value={notesDraft()}
                      onInput={(e) => setNotesDraft(e.currentTarget.value)}
                      onKeyDown={(e) => {
                        if ((e.metaKey || e.ctrlKey) && e.key === "Enter") {
                          e.preventDefault();
                          void runSaveNotes();
                        }
                      }}
                    />
                    <div class="notes-foot">
                      <span>Press ⌘↵ to save</span>
                      <button
                        type="button"
                        class={{ btn: true, "btn-xs": true, "btn-primary": notesDirty() }}
                        disabled={!notesDirty() || savingNotes()}
                        onClick={() => void runSaveNotes()}
                      >
                        {savingNotes() ? "Saving…" : "Save notes"}
                      </button>
                    </div>
                  </div>
                </TabsPanel>

                {/* Tab: Breadcrumbs */}
                <TabsPanel value="breadcrumbs">
                  <Show
                    when={breadcrumbs().length > 0}
                    fallback={
                      <p class="inspector-empty-desc">
                        No breadcrumbs were captured on this occurrence.
                      </p>
                    }
                  >
                    <div class="crumb-list">
                      <For each={breadcrumbs()}>
                        {(crumb) => (
                          <div class="crumb-row">
                            <span class="crumb-ts">
                              {formatCrumbTime(crumb.ts ?? crumb.time)}
                            </span>
                            <span class="crumb-cat">
                              {String(crumb.cat ?? crumb.category ?? crumb.level ?? "event")}
                            </span>
                            <span class="crumb-msg">
                              {String(crumb.msg ?? crumb.message ?? JSON.stringify(crumb))}
                            </span>
                          </div>
                        )}
                      </For>
                    </div>
                  </Show>
                </TabsPanel>

                {/* Tab: Context & Metadata */}
                <TabsPanel value="context">
                  <div class="detail-section">
                    <div class="detail-section-head">
                      <span class="detail-section-title">Event metadata</span>
                    </div>
                    <div class="kv-table">
                      <div class="kv-row">
                        <span class="kv-key">Fingerprint</span>
                        <span class="kv-val">{cur().fingerprint}</span>
                      </div>
                      <Show when={currentEvent()}>
                        {(ev) => (
                          <>
                            <div class="kv-row">
                              <span class="kv-key">Event ID</span>
                              <span class="kv-val">{ev().id}</span>
                            </div>
                            <div class="kv-row">
                              <span class="kv-key">Timestamp</span>
                              <span class="kv-val">{formatUtcTimestamp(ev().createdAt)}</span>
                            </div>
                            <div class="kv-row">
                              <span class="kv-key">App version</span>
                              <span class="kv-val">{ev().appVersion ?? "—"}</span>
                            </div>
                            <div class="kv-row">
                              <span class="kv-key">Engine version</span>
                              <span class="kv-val">{ev().engineVersion ?? "—"}</span>
                            </div>
                            <div class="kv-row">
                              <span class="kv-key">Platform</span>
                              <span class="kv-val">
                                {[ev().platform, ev().arch, ev().osVersion]
                                  .filter(Boolean)
                                  .join(" · ") || "—"}
                              </span>
                            </div>
                            <div class="kv-row">
                              <span class="kv-key">Screen</span>
                              <span class="kv-val">{ev().screen ?? "—"}</span>
                            </div>
                            <div class="kv-row">
                              <span class="kv-key">User</span>
                              <span class="kv-val">
                                {[ev().userEmail, ev().userId].filter(Boolean).join(" · ") || "—"}
                              </span>
                            </div>
                            <div class="kv-row">
                              <span class="kv-key">Organization</span>
                              <span class="kv-val">{ev().orgId ?? "—"}</span>
                            </div>
                            <div class="kv-row">
                              <span class="kv-key">Device / Install</span>
                              <span class="kv-val">
                                {[ev().deviceId, ev().installId].filter(Boolean).join(" · ") || "—"}
                              </span>
                            </div>
                          </>
                        )}
                      </Show>
                    </div>
                  </div>

                  <Show when={currentEvent()?.context}>
                    {(ctx) => (
                      <div class="detail-section">
                        <div class="detail-section-head">
                          <span class="detail-section-title">Structured context</span>
                          <button
                            type="button"
                            class="btn btn-xs btn-ghost"
                            onClick={async () => {
                              const ok = await copyText(JSON.stringify(ctx(), null, 2));
                              props.onNotify(
                                ok ? "success" : "error",
                                ok ? "Context JSON copied" : "Clipboard unavailable",
                              );
                            }}
                          >
                            <CopyIcon size={12} />
                            Copy JSON
                          </button>
                        </div>
                        <pre class="code-snippet">{JSON.stringify(ctx(), null, 2)}</pre>
                      </div>
                    )}
                  </Show>
                </TabsPanel>

                {/* Tab: Impact (Users & Breakdowns) */}
                <TabsPanel value="impact">
                  <div class="detail-section">
                    <div class="detail-section-head">
                      <span class="detail-section-title">Distribution</span>
                    </div>
                    <div class="breakdown-grid">
                      <BreakdownCard
                        title="Releases"
                        items={props.detail?.breakdowns.byVersion ?? []}
                      />
                      <BreakdownCard
                        title="Platforms"
                        items={props.detail?.breakdowns.byPlatform ?? []}
                      />
                      <BreakdownCard
                        title="Screens"
                        items={props.detail?.breakdowns.byScreen ?? []}
                      />
                    </div>
                  </div>

                  <div class="detail-section">
                    <div class="detail-section-head">
                      <span class="detail-section-title">Affected users</span>
                    </div>
                    <Show
                      when={(props.detail?.affectedUsers.length ?? 0) > 0}
                      fallback={
                        <p class="inspector-empty-desc">
                          No identified user or install records for this issue.
                        </p>
                      }
                    >
                      <div class="users-table-wrap">
                        <table class="users-table">
                          <thead>
                            <tr>
                              <th>Account</th>
                              <th>Events</th>
                              <th>Last seen</th>
                            </tr>
                          </thead>
                          <tbody>
                            <For each={props.detail?.affectedUsers ?? []}>
                              {(u) => (
                                <tr>
                                  <td>
                                    <button
                                      type="button"
                                      class="user-filter-btn"
                                      onClick={() =>
                                        props.onFilterByUser(u.userId ?? u.email ?? u.actorKey)
                                      }
                                      title="Filter ledger by this user"
                                    >
                                      <div>{u.name ?? u.email ?? u.actorKey}</div>
                                      <Show when={u.email && u.name}>
                                        <div class="mono" style={{ "font-size": "11px", color: "var(--ink-3)" }}>
                                          {u.email}
                                        </div>
                                      </Show>
                                      <Show when={u.userId}>
                                        {(uid) => (
                                          <div class="mono" style={{ "font-size": "10.5px", color: "var(--ink-4)" }}>
                                            {uid()}
                                          </div>
                                        )}
                                      </Show>
                                    </button>
                                  </td>
                                  <td class="mono tabular">{formatExactCount(u.eventCount)}</td>
                                  <td class="mono tabular">{formatRelativeTime(u.lastSeen)} ago</td>
                                </tr>
                              )}
                            </For>
                          </tbody>
                        </table>
                      </div>
                    </Show>
                  </div>
                </TabsPanel>
              </Tabs>

              {/* Accessible AlertDialog for Delete Confirmation */}
              <AlertDialog
                open={deleteOpen()}
                onOpenChange={setDeleteOpen}
                pendingAnnouncement="Deleting issue"
              >
                <AlertDialogBackdrop />
                <AlertDialogContent>
                  <div>
                    <AlertDialogTitle>Delete this issue?</AlertDialogTitle>
                    <AlertDialogDescription>
                      Permanently removes <span class="mono">{cur().id}</span> and all{" "}
                      {formatExactCount(cur().eventCount)} stored events from D1. New matching
                      crashes will create a fresh issue.
                    </AlertDialogDescription>
                  </div>

                  <AlertDialogClose
                    value="confirm"
                    action={async () => {
                      await props.onDelete(cur().id);
                    }}
                    render={(closeProps, state) => (
                      <div style={{ display: "flex", "flex-direction": "column", gap: "10px" }}>
                        <Show when={state.error}>
                          <p class="alert-dialog-error" role="alert">
                            {state.error instanceof Error
                              ? state.error.message
                              : "Could not delete issue."}
                          </p>
                        </Show>
                        <div class="alert-dialog-footer">
                          <AlertDialogClose class="btn">Cancel</AlertDialogClose>
                          <button {...closeProps} class="btn btn-danger">
                            {state.pending ? "Deleting…" : "Delete issue"}
                          </button>
                        </div>
                      </div>
                    )}
                  />
                </AlertDialogContent>
              </AlertDialog>
            </>
          )}
        </Show>
    </div>
  );
}
