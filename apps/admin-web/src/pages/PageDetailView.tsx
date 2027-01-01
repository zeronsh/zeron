import {
  Menu,
  MenuContent,
  MenuItem,
  MenuItemIcon,
  MenuSeparator,
  MenuTrigger,
} from "@ui-sdk/solid/menu";
import { Tooltip, TooltipContent, TooltipTrigger } from "@ui-sdk/solid/tooltip";
import { createEffect, createMemo, createSignal, For, onSettled, Show } from "solid-js";
import {
  copyText,
  formatAuthorName,
  formatBytes,
  formatRelativeTime,
  formatShortTimestamp,
  formatUtcTimestamp,
} from "../format";
import {
  CheckIcon,
  ChevronLeftIcon,
  CopyIcon,
  ExternalLinkIcon,
  GlobeIcon,
  HistoryIcon,
  LinkIcon,
  LockIcon,
  MaximizeIcon,
  MenuIcon,
  MinimizeIcon,
  MoonIcon,
  MoreIcon,
  RefreshIcon,
  RotateCcwIcon,
  SunIcon,
  TrashIcon,
  UserIcon,
} from "../icons";
import type {
  AdminPageAuditEntry,
  AdminPageVersion,
  PageDetailResponse,
  PageVisibility,
} from "../types";

interface PageDetailViewProps {
  slug: string;
  detail: PageDetailResponse | null;
  loading: boolean;
  error: string | null;
  onBackToDirectory: () => void;
  onUpdateVisibility: (pageId: string, visibility: PageVisibility, expectedVersion?: number) => Promise<void>;
  onRollback: (
    pageId: string,
    version: number,
    expectedVisibility: PageVisibility,
    expectedCurrentVersion: number,
  ) => Promise<void>;
  onDelete: (pageId: string) => Promise<void>;
  onRefresh: () => void;
  onOpenMobileNav: () => void;
  onNotify: (kind: "default" | "success" | "error", title: string, description?: string) => void;
}

type OpenPanel = null | "author" | "history" | "share";

function formatAuditSummary(entry: AdminPageAuditEntry): string {
  switch (entry.action) {
    case "publish": {
      const note = typeof entry.detail?.note === "string" && entry.detail.note.trim() ? ` — ${entry.detail.note.trim()}` : "";
      return `Published v${entry.version ?? "?"}${note}`;
    }
    case "rollback": {
      const from = entry.detail?.fromVersion;
      const to = entry.detail?.toVersion ?? entry.version;
      return `Restored v${to}${from ? ` (from v${from})` : ""}`;
    }
    case "set_visibility": {
      const to = entry.detail?.to;
      return to === "public" ? "Made public on pages.zeron.sh" : "Restricted to private (admin only)";
    }
    case "update_meta":
      return "Updated page details";
    case "delete":
      return "Deleted page";
    default:
      return entry.action.replace(/_/g, " ");
  }
}

const PAGE_THEME_STORAGE_KEY = "zeron-admin-page-theme";

function loadSavedPageTheme(): "dark" | "light" {
  try {
    const v = localStorage.getItem(PAGE_THEME_STORAGE_KEY);
    return v === "light" ? "light" : "dark";
  } catch {
    return "dark";
  }
}

export function PageDetailView(props: PageDetailViewProps) {
  const [openPanel, setOpenPanel] = createSignal<OpenPanel>(null);
  const [historyTab, setHistoryTab] = createSignal<"versions" | "activity">("versions");
  const [previewVersion, setPreviewVersion] = createSignal<number | null>(null);
  const [fullscreen, setFullscreen] = createSignal(false);
  const [iframeTick, setIframeTick] = createSignal(0);
  const [busyAction, setBusyAction] = createSignal(false);
  const [confirmDelete, setConfirmDelete] = createSignal(false);
  const [pageTheme, setPageTheme] = createSignal<"dark" | "light">(loadSavedPageTheme());
  let iframeRef: HTMLIFrameElement | undefined;

  const postThemeToFrame = (theme: "dark" | "light") => {
    try {
      iframeRef?.contentWindow?.postMessage(
        { type: "zeron-page-theme", theme, hostToggle: true },
        "*",
      );
    } catch {
      // ignore cross-frame postMessage errors
    }
  };

  const togglePageTheme = () => {
    const next = pageTheme() === "light" ? "dark" : "light";
    setPageTheme(next);
    try {
      localStorage.setItem(PAGE_THEME_STORAGE_KEY, next);
    } catch {
      // ignore storage errors
    }
    postThemeToFrame(next);
  };

  onSettled(() => {
    const onMessage = (e: MessageEvent) => {
      if (!iframeRef || e.source !== iframeRef.contentWindow) return;
      if (e.data && typeof e.data === "object" && (e.data as { type?: string }).type === "zeron-page-ready") {
        const msg = e.data as { pageId?: unknown; version?: unknown; nonce?: unknown };
        const spec = targetPreviewSpec();
        // Only mark the preview loaded when an HTTP 200 sandboxed page preview confirms
        // the exact page ID, version number, and per-load nonce (error pages never emit this).
        if (
          spec &&
          msg.pageId === spec.pageId &&
          msg.version === spec.version &&
          msg.nonce === spec.nonce
        ) {
          setLoadedPreview(spec);
        }
        postThemeToFrame(pageTheme());
      }
    };
    window.addEventListener("message", onMessage);
    return () => window.removeEventListener("message", onMessage);
  });

  const [loadedPreview, setLoadedPreview] = createSignal<{
    pageId: string;
    version: number;
    nonce: string;
    src: string;
  } | null>(null);

  // Reset preview version, loaded preview state, and popovers whenever navigating to a different page
  createEffect(
    () => props.slug,
    () => {
      setPreviewVersion(null);
      setLoadedPreview(null);
      setOpenPanel(null);
      setConfirmDelete(false);
    },
  );

  // Strictly bind rendered page details and mutation controls to the active route slug.
  const page = createMemo(() => {
    const d = props.detail;
    if (!d || d.page.slug !== props.slug) return null;
    return d.page;
  });
  const versions = createMemo(() => (page() ? (props.detail?.versions ?? []) : []));
  const audit = createMemo(() => (page() ? (props.detail?.audit ?? []) : []));

  const activePreviewMeta = createMemo<AdminPageVersion | null>(() => {
    const pv = previewVersion();
    if (pv === null) return null;
    return versions().find((v) => v.version === pv) ?? null;
  });

  const makePreviewNonce = (): string => {
    try {
      const bytes = new Uint8Array(12);
      crypto.getRandomValues(bytes);
      return Array.from(bytes, (b) => b.toString(16).padStart(2, "0")).join("");
    } catch {
      return `${Date.now().toString(16)}${Math.floor(Math.random() * 1e12).toString(16)}`.padEnd(24, "0").slice(0, 24);
    }
  };

  const targetPreviewSpec = createMemo<{
    pageId: string;
    version: number;
    nonce: string;
    src: string;
  } | null>(() => {
    const p = page();
    if (!p) return null;
    const version = previewVersion() ?? p.currentVersion;
    const nonce = makePreviewNonce();
    const qs = new URLSearchParams();
    // Always request by immutable page ID, explicit version number, and per-load nonce so
    // live previews are pinned to a specific HTTP 200 document render before enabling sharing.
    qs.set("v", String(version));
    qs.set("_h", previewVersion() !== null ? String(version) : p.currentHash.slice(0, 12));
    qs.set("_n", nonce);
    if (iframeTick() > 0) qs.set("_r", String(iframeTick()));
    return {
      pageId: p.id,
      version,
      nonce,
      src: `/api/pages/${encodeURIComponent(p.id)}/raw?${qs.toString()}`,
    };
  });

  const iframeSrc = createMemo(() => targetPreviewSpec()?.src ?? "");

  // Clear loaded preview state whenever the requested page/version URL changes until the 200 bridge confirms it.
  createEffect(
    () => targetPreviewSpec()?.src ?? "",
    (nextSrc) => {
      setLoadedPreview((cur) => (cur && cur.src === nextSrc ? cur : null));
    },
  );

  // Exact version whose HTTP 200 document has actually confirmed load inside the preview iframe.
  const loadedPreviewVersion = createMemo<number | null>(() => {
    const spec = targetPreviewSpec();
    const loaded = loadedPreview();
    if (!spec || !loaded) return null;
    if (
      loaded.pageId !== spec.pageId ||
      loaded.version !== spec.version ||
      loaded.nonce !== spec.nonce ||
      loaded.src !== spec.src
    ) {
      return null;
    }
    return loaded.version;
  });

  const togglePanel = (panel: Exclude<OpenPanel, null>) => {
    setConfirmDelete(false);
    setOpenPanel((cur) => (cur === panel ? null : panel));
  };

  const handleSetVisibility = async (next: PageVisibility) => {
    const p = page();
    if (!p || p.slug !== props.slug || p.visibility === next || busyAction()) return;
    let expectedVersion: number | undefined;
    if (next === "public") {
      // Only allow making public once the target preview document has actually loaded,
      // and bind the request to that loaded version rather than unrendered metadata.
      const loadedVer = loadedPreviewVersion();
      if (loadedVer === null) return;
      expectedVersion = loadedVer;
    }
    setBusyAction(true);
    try {
      await props.onUpdateVisibility(p.id, next, expectedVersion);
    } finally {
      setBusyAction(false);
    }
  };

  const handleRollback = async (version: number) => {
    const p = page();
    if (!p || p.slug !== props.slug || busyAction()) return;
    setBusyAction(true);
    try {
      await props.onRollback(p.id, version, p.visibility, p.currentVersion);
      setPreviewVersion(null);
      setOpenPanel(null);
    } finally {
      setBusyAction(false);
    }
  };

  const handleDelete = async () => {
    const p = page();
    if (!p || p.slug !== props.slug || busyAction()) return;
    setBusyAction(true);
    try {
      await props.onDelete(p.id);
    } finally {
      setBusyAction(false);
    }
  };

  const copyUrl = (value: string, label: string) => {
    void copyText(value).then((ok) =>
      props.onNotify(
        ok ? "success" : "error",
        ok ? `${label} copied` : "Clipboard unavailable",
        ok ? value : undefined,
      ),
    );
  };

  return (
    <div class={{ "page-view": true, "pages-detail-view": true, "pages-fullscreen": fullscreen() }}>
      {/* Click-outside capture layer (also captures clicks over iframe!) */}
      <Show when={openPanel() !== null}>
        <div
          class="pages-popover-backdrop"
          aria-hidden="true"
          onClick={() => setOpenPanel(null)}
        />
      </Show>

      {/* Unified header inside shared admin surface */}
      <header class="page-header pages-detail-header">
        <div class="page-header-left pages-detail-left">
          <button
            type="button"
            class="btn btn-ghost btn-icon mobile-nav-btn"
            aria-label="Open navigation"
            onClick={() => props.onOpenMobileNav()}
          >
            <MenuIcon size={15} />
          </button>

          <button
            type="button"
            class="pages-crumb-back"
            onClick={() => props.onBackToDirectory()}
            title="Back to Pages directory"
          >
            <ChevronLeftIcon size={13} />
            <span>Pages</span>
          </button>
          <span class="page-crumb-sep" aria-hidden="true">/</span>
          <h1 class="page-title pages-detail-title" title={page()?.title ?? props.slug}>
            {page()?.title ?? props.slug}
          </h1>
        </div>

        <Show when={page()}>
          {(p) => (
            <div class="page-header-right pages-detail-controls">
              {/* Author attribution trigger + popover */}
              <div class="pages-popover-anchor">
                <button
                  type="button"
                  class={{ "btn": true, "btn-ghost": true, "pages-ctrl-btn": true, active: openPanel() === "author" }}
                  onClick={() => togglePanel("author")}
                  title={`Built by ${p().createdBy.name || p().createdBy.email}`}
                >
                  <UserIcon size={13} />
                  <span class="pages-ctrl-label">{formatAuthorName(p().createdBy)}</span>
                </button>

                <Show when={openPanel() === "author"}>
                  <div class="pages-popover pages-author-popover" role="dialog" aria-label="Page details and attribution">
                    <div class="pages-popover-head">
                      <span class="pages-popover-title">Page attribution</span>
                      <span class="ver-pill">v{p().currentVersion}</span>
                    </div>
                    <div class="pages-meta-rows">
                      <div class="pages-meta-row">
                        <span class="pages-meta-key">Built by</span>
                        <span class="pages-meta-val">
                          <strong>{p().createdBy.name || p().createdBy.email}</strong>
                          <Show when={p().createdBy.name}>
                            <span class="pages-meta-sub">{p().createdBy.email}</span>
                          </Show>
                        </span>
                      </div>
                      <div class="pages-meta-row">
                        <span class="pages-meta-key">Created</span>
                        <span class="pages-meta-val" title={formatUtcTimestamp(p().createdAt)}>
                          {formatShortTimestamp(p().createdAt)}
                        </span>
                      </div>
                      <div class="pages-meta-row">
                        <span class="pages-meta-key">Last updated by</span>
                        <span class="pages-meta-val">
                          <span>{p().updatedBy.name || p().updatedBy.email}</span>
                          <span class="pages-meta-sub" title={formatUtcTimestamp(p().updatedAt)}>
                            {formatRelativeTime(p().updatedAt)} ago · {formatBytes(p().currentSizeBytes)}
                          </span>
                        </span>
                      </div>
                      <div class="pages-meta-row">
                        <span class="pages-meta-key">Slug</span>
                        <span class="pages-meta-val mono">/{p().slug}</span>
                      </div>
                      <div class="pages-meta-row">
                        <span class="pages-meta-key">Page ID</span>
                        <button
                          type="button"
                          class="pages-id-copy"
                          onClick={() => copyUrl(p().id, "Page ID")}
                          title="Copy page ID"
                        >
                          <span>{p().id}</span>
                          <CopyIcon size={11} />
                        </button>
                      </div>
                    </div>
                  </div>
                </Show>
              </div>

              {/* Version history trigger + popover */}
              <div class="pages-popover-anchor">
                <button
                  type="button"
                  class={{ "btn": true, "pages-ctrl-btn": true, active: openPanel() === "history" }}
                  onClick={() => togglePanel("history")}
                  title="Page version history and activity"
                >
                  <HistoryIcon size={13} />
                  <span class="mono">v{previewVersion() ?? p().currentVersion}</span>
                </button>

                <Show when={openPanel() === "history"}>
                  <div class="pages-popover pages-history-popover" role="dialog" aria-label="Page version history">
                    <div class="pages-popover-head">
                      <span class="pages-popover-title">History</span>
                      <div class="pages-tab-strip" role="tablist">
                        <button
                          type="button"
                          role="tab"
                          aria-selected={historyTab() === "versions" ? "true" : "false"}
                          class={{ "pages-tab-btn": true, active: historyTab() === "versions" }}
                          onClick={() => setHistoryTab("versions")}
                        >
                          Versions ({versions().length})
                        </button>
                        <button
                          type="button"
                          role="tab"
                          aria-selected={historyTab() === "activity" ? "true" : "false"}
                          class={{ "pages-tab-btn": true, active: historyTab() === "activity" }}
                          onClick={() => setHistoryTab("activity")}
                        >
                          Activity ({audit().length})
                        </button>
                      </div>
                    </div>

                    <div class="pages-history-list">
                      <Show
                        when={historyTab() === "versions"}
                        fallback={
                          <For each={audit()}>
                            {(entry) => (
                              <div class="pages-audit-item">
                                <div class="pages-audit-summary">{formatAuditSummary(entry)}</div>
                                <div class="pages-audit-meta">
                                  <span>{entry.actor.name || entry.actor.email}</span>
                                  <span>·</span>
                                  <span title={formatUtcTimestamp(entry.createdAt)}>
                                    {formatRelativeTime(entry.createdAt)} ago
                                  </span>
                                </div>
                              </div>
                            )}
                          </For>
                        }
                      >
                        <For each={versions()}>
                          {(ver) => {
                            const isViewing = () =>
                              previewVersion() !== null
                                ? previewVersion() === ver.version
                                : ver.isCurrent;

                            return (
                              <div
                                class={{
                                  "pages-ver-item": true,
                                  current: ver.isCurrent,
                                  viewing: isViewing(),
                                }}
                                onClick={() => {
                                  setPreviewVersion(ver.isCurrent ? null : ver.version);
                                }}
                              >
                                <div class="pages-ver-top">
                                  <div class="pages-ver-badges">
                                    <span class="ver-pill">v{ver.version}</span>
                                    <Show when={ver.isCurrent}>
                                      <span class="pages-badge-live">Live</span>
                                    </Show>
                                    <Show when={!ver.isCurrent && isViewing()}>
                                      <span class="pages-badge-viewing">Previewing</span>
                                    </Show>
                                  </div>
                                  <div class="pages-ver-actions">
                                    <Show when={!ver.isCurrent}>
                                      <button
                                        type="button"
                                        class="btn btn-xs"
                                        disabled={busyAction()}
                                        onClick={(e) => {
                                          e.stopPropagation();
                                          void handleRollback(ver.version);
                                        }}
                                      >
                                        <RotateCcwIcon size={11} />
                                        <span>Restore</span>
                                      </button>
                                    </Show>
                                  </div>
                                </div>
                                <Show when={ver.note}>
                                  {(note) => <div class="pages-ver-note">{note()}</div>}
                                </Show>
                                <div class="pages-ver-meta">
                                  <span title={ver.createdBy.email}>
                                    {ver.createdBy.name || ver.createdBy.email}
                                  </span>
                                  <span>·</span>
                                  <span title={formatUtcTimestamp(ver.createdAt)}>
                                    {formatShortTimestamp(ver.createdAt)}
                                  </span>
                                  <span>·</span>
                                  <span>{formatBytes(ver.sizeBytes)}</span>
                                </div>
                              </div>
                            );
                          }}
                        </For>
                      </Show>
                    </div>
                  </div>
                </Show>
              </div>

              {/* Share / Visibility trigger + popover */}
              <div class="pages-popover-anchor">
                <button
                  type="button"
                  class={{
                    "btn": true,
                    "pages-share-btn": true,
                    "is-public": p().visibility === "public",
                    active: openPanel() === "share",
                  }}
                  onClick={() => togglePanel("share")}
                >
                  <Show
                    when={p().visibility === "public"}
                    fallback={
                      <>
                        <LockIcon size={12} />
                        <span>Private</span>
                      </>
                    }
                  >
                    <>
                      <GlobeIcon size={12} />
                      <span>Public</span>
                    </>
                  </Show>
                </button>

                <Show when={openPanel() === "share"}>
                  <div class="pages-popover pages-share-popover" role="dialog" aria-label="Page visibility and sharing">
                    <div class="pages-popover-head">
                      <span class="pages-popover-title">Visibility</span>
                    </div>

                    <div class="pages-vis-options">
                      <button
                        type="button"
                        class={{ "pages-vis-option": true, selected: p().visibility === "private" }}
                        disabled={busyAction()}
                        onClick={() => void handleSetVisibility("private")}
                      >
                        <span class="pages-vis-option-icon"><LockIcon size={14} /></span>
                        <span class="pages-vis-option-copy">
                          <strong>Private</strong>
                          <span>Only authorized Zeron Admins on admin.zeron.sh.</span>
                        </span>
                        <Show when={p().visibility === "private"}>
                          <CheckIcon size={13} class="pages-vis-check" />
                        </Show>
                      </button>

                      <button
                        type="button"
                        class={{ "pages-vis-option": true, selected: p().visibility === "public" }}
                        disabled={
                          busyAction() ||
                          (p().visibility !== "public" && loadedPreviewVersion() === null)
                        }
                        title={
                          p().visibility !== "public" && loadedPreviewVersion() === null
                            ? "Wait for the current preview version to finish loading before making public."
                            : undefined
                        }
                        onClick={() => void handleSetVisibility("public")}
                      >
                        <span class="pages-vis-option-icon is-public"><GlobeIcon size={14} /></span>
                        <span class="pages-vis-option-copy">
                          <strong>Public</strong>
                          <span>
                            {p().visibility !== "public" && loadedPreviewVersion() === null
                              ? `Loading v${targetPreviewSpec()?.version ?? p().currentVersion} preview before sharing…`
                              : "Anyone with the link on pages.zeron.sh (isolated layout, hides admin)."}
                          </span>
                        </span>
                        <Show when={p().visibility === "public"}>
                          <CheckIcon size={13} class="pages-vis-check" />
                        </Show>
                      </button>
                    </div>

                    <Show when={p().visibility === "public" && p().publicUrl}>
                      {(pubUrl) => (
                        <div class="pages-share-link-box">
                          <div class="pages-share-link-label">Shareable public URL</div>
                          <div class="pages-share-link-row">
                            <input
                              type="text"
                              readonly
                              class="pages-share-link-input"
                              value={pubUrl()}
                              onFocus={(e) => e.currentTarget.select()}
                            />
                            <button
                              type="button"
                              class="btn btn-primary btn-xs"
                              onClick={() => copyUrl(pubUrl(), "Public link")}
                            >
                              <CopyIcon size={11} />
                              <span>Copy</span>
                            </button>
                            <a
                              href={pubUrl()}
                              target="_blank"
                              rel="noopener noreferrer"
                              class="btn btn-xs btn-icon"
                              title="Open public page"
                              aria-label="Open public page in new tab"
                            >
                              <ExternalLinkIcon size={12} />
                            </a>
                          </div>
                        </div>
                      )}
                    </Show>
                  </div>
                </Show>
              </div>

              <span class="header-divider desktop-only" aria-hidden="true" />

              {/* Page light/dark mode toggle */}
              <Tooltip delay={300}>
                <TooltipTrigger
                  render={(tProps) => (
                    <button
                      {...tProps}
                      type="button"
                      class="btn btn-ghost btn-icon"
                      aria-label={pageTheme() === "light" ? "Switch page to dark mode" : "Switch page to light mode"}
                      onClick={() => togglePageTheme()}
                    >
                      <Show when={pageTheme() === "light"} fallback={<SunIcon size={14} />}>
                        <MoonIcon size={14} />
                      </Show>
                    </button>
                  )}
                />
                <TooltipContent side="bottom">
                  {pageTheme() === "light" ? "Dark mode" : "Light mode"}
                </TooltipContent>
              </Tooltip>

              {/* Fullscreen toggle */}
              <Tooltip delay={300}>
                <TooltipTrigger
                  render={(tProps) => (
                    <button
                      {...tProps}
                      type="button"
                      class="btn btn-ghost btn-icon"
                      aria-label={fullscreen() ? "Exit fullscreen" : "Expand page"}
                      onClick={() => setFullscreen((v) => !v)}
                    >
                      <Show when={fullscreen()} fallback={<MaximizeIcon size={13} />}>
                        <MinimizeIcon size={13} />
                      </Show>
                    </button>
                  )}
                />
                <TooltipContent side="bottom">
                  {fullscreen() ? "Exit fullscreen" : "Expand preview"}
                </TooltipContent>
              </Tooltip>

              {/* More actions menu */}
              <Menu
                onAction={(val) => {
                  if (val === "copy-admin") {
                    copyUrl(p().adminUrl, "Admin link");
                  } else if (val === "reload") {
                    setIframeTick((n) => n + 1);
                    props.onRefresh();
                  } else if (val === "delete") {
                    setConfirmDelete(true);
                  }
                }}
              >
                <MenuTrigger class="btn btn-ghost btn-icon" aria-label="More page actions">
                  <MoreIcon size={14} />
                </MenuTrigger>
                <MenuContent side="bottom" align="end" sideOffset={6}>
                  <MenuItem value="copy-admin">
                    <MenuItemIcon><LinkIcon size={13} /></MenuItemIcon>
                    Copy admin link
                  </MenuItem>
                  <MenuItem value="reload">
                    <MenuItemIcon><RefreshIcon size={13} /></MenuItemIcon>
                    Reload page
                  </MenuItem>
                  <MenuSeparator />
                  <MenuItem value="delete" data-danger="true">
                    <MenuItemIcon><TrashIcon size={13} /></MenuItemIcon>
                    Delete page
                  </MenuItem>
                </MenuContent>
              </Menu>
            </div>
          )}
        </Show>
      </header>

      {/* Delete confirmation bar */}
      <Show when={confirmDelete() && page()}>
        {(p) => (
          <div class="pages-inline-banner pages-danger-banner">
            <span>
              Delete <strong>{p().title}</strong>? It will immediately disappear from admin and pages.zeron.sh.
            </span>
            <div class="pages-inline-banner-actions">
              <button type="button" class="btn btn-xs" onClick={() => setConfirmDelete(false)}>
                Cancel
              </button>
              <button
                type="button"
                class="btn btn-danger btn-xs"
                disabled={busyAction()}
                onClick={() => void handleDelete()}
              >
                Delete permanently
              </button>
            </div>
          </div>
        )}
      </Show>

      {/* Historical version preview banner */}
      <Show when={previewVersion() !== null && page()}>
        {(p) => (
          <div class="pages-inline-banner pages-preview-banner">
            <span>
              Previewing <strong>v{previewVersion()}</strong> (live is v{p().currentVersion})
              <Show when={activePreviewMeta()}>
                {(m) => (
                  <>
                    {" · "}Built by {m().createdBy.name || m().createdBy.email} · {formatShortTimestamp(m().createdAt)}
                  </>
                )}
              </Show>
            </span>
            <div class="pages-inline-banner-actions">
              <button
                type="button"
                class="btn btn-xs"
                onClick={() => setPreviewVersion(null)}
              >
                Back to live v{p().currentVersion}
              </button>
              <button
                type="button"
                class="btn btn-primary btn-xs"
                disabled={busyAction()}
                onClick={() => void handleRollback(previewVersion()!)}
              >
                <RotateCcwIcon size={11} />
                <span>Restore v{previewVersion()}</span>
              </button>
            </div>
          </div>
        )}
      </Show>

      {/* Sandboxed page content frame */}
      <div class={{ "pages-frame-stage": true, "is-light": pageTheme() === "light" }}>
        <Show when={fullscreen()}>
          <button
            type="button"
            class="pages-fullscreen-exit"
            onClick={() => setFullscreen(false)}
          >
            <MinimizeIcon size={12} />
            <span>Exit fullscreen</span>
          </button>
        </Show>

        <Show
          when={!props.error}
          fallback={
            <div class="empty-state">
              <div class="empty-title">Page unavailable</div>
              <div class="empty-desc">{props.error}</div>
              <button type="button" class="btn btn-primary pages-empty-action" onClick={() => props.onRefresh()}>
                Try again
              </button>
              <button
                type="button"
                class="btn btn-sm pages-empty-action"
                onClick={() => props.onBackToDirectory()}
              >
                Back to Pages directory
              </button>
            </div>
          }
        >
          <Show
            when={page()}
            fallback={
              <div class="empty-state">
                <div class="empty-desc">Loading page…</div>
              </div>
            }
          >
            {(p) => (
              <iframe
                ref={(el) => {
                  iframeRef = el;
                }}
                class="pages-iframe"
                src={iframeSrc()}
                title={p().title}
                sandbox="allow-scripts allow-popups allow-popups-to-escape-sandbox"
                referrerpolicy="no-referrer"
                onLoad={() => {
                  postThemeToFrame(pageTheme());
                }}
              />
            )}
          </Show>
        </Show>
      </div>
    </div>
  );
}
