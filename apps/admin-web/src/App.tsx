import {
  createToaster,
  Toast,
  ToastDescription,
  ToastRegion,
  ToastTitle,
} from "@ui-sdk/solid/toast";
import {
  createEffect,
  createMemo,
  createSignal,
  onCleanup,
  onSettled,
  Show,
} from "solid-js";
import {
  ApiError,
  deleteIssue,
  fetchIssueDetail,
  fetchIssues,
  fetchMe,
  fetchStats,
  patchIssue,
} from "./api";
import { AppShell, type ShellSubNavItem } from "./components/AppShell";
import { AuthGate } from "./components/AuthGate";
import { CommandPalette } from "./components/CommandPalette";
import { ShortcutsDialog } from "./components/ShortcutsDialog";
import { copyText, formatCount } from "./format";
import { ADMIN_NAV_GROUPS, resolveAdminPage, type AdminPageId } from "./nav";
import { ErrorsPage } from "./pages/ErrorsPage";
import { UsersPage } from "./pages/UsersPage";
import type {
  AuthMeResponse,
  ErrorIssue,
  IssueDetailResponse,
  IssueFilters,
  IssueSort,
  IssueStatus,
  IssueStatusFilter,
  IssuesFacets,
  StatsResponse,
  TimeRange,
} from "./types";

const PAGE_LIMIT = 50;

const VALID_RANGES: readonly TimeRange[] = ["1h", "24h", "7d", "30d", "all"];
const VALID_STATUSES: readonly IssueStatusFilter[] = ["open", "resolved", "ignored", "all"];
const VALID_SORTS: readonly IssueSort[] = ["last_seen", "events", "users", "first_seen"];

function readInitialUrlState(): {
  page: AdminPageId;
  filters: IssueFilters;
  selectedId: string | null;
} {
  const params = new URLSearchParams(window.location.search);
  const rawRange = params.get("range") as TimeRange | null;
  const rawStatus = params.get("status") as IssueStatusFilter | null;
  const rawSort = params.get("sort") as IssueSort | null;
  const offsetNum = Number(params.get("offset") ?? "0");

  return {
    page: resolveAdminPage(window.location.pathname),
    filters: {
      status: rawStatus && VALID_STATUSES.includes(rawStatus) ? rawStatus : "open",
      range: rawRange && VALID_RANGES.includes(rawRange) ? rawRange : "7d",
      q: params.get("q") ?? "",
      severity: params.get("severity") ?? "",
      source: params.get("source") ?? "",
      kind: params.get("kind") ?? "",
      platform: params.get("platform") ?? "",
      version: params.get("version") ?? "",
      user: params.get("user") ?? "",
      sort: rawSort && VALID_SORTS.includes(rawSort) ? rawSort : "last_seen",
      offset: Number.isFinite(offsetNum) && offsetNum > 0 ? Math.floor(offsetNum) : 0,
    },
    selectedId: params.get("issue") || null,
  };
}

function isEditableElement(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false;
  const tag = target.tagName;
  if (tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT") return true;
  return target.isContentEditable;
}

export function App() {
  const initial = readInitialUrlState();
  const toaster = createToaster({ duration: 3200 });
  onCleanup(() => {
    toaster.dismiss();
  });

  const [auth, setAuth] = createSignal<AuthMeResponse | null>(null);
  const [authLoading, setAuthLoading] = createSignal(true);
  const [activePage, setActivePage] = createSignal<AdminPageId>(initial.page);

  const [filters, setFilters] = createSignal<IssueFilters>(initial.filters);
  const [searchDraft, setSearchDraft] = createSignal<string>(initial.filters.q);
  const [selectedId, setSelectedId] = createSignal<string | null>(initial.selectedId);

  const [stats, setStats] = createSignal<StatsResponse | null>(null);
  const [issues, setIssues] = createSignal<ErrorIssue[]>([]);
  const [total, setTotal] = createSignal(0);
  const [facets, setFacets] = createSignal<IssuesFacets>({
    severities: [],
    kinds: [],
    sources: [],
    platforms: [],
    versions: [],
  });
  const [listLoading, setListLoading] = createSignal(false);
  const [listError, setListError] = createSignal<string | null>(null);

  const [detail, setDetail] = createSignal<IssueDetailResponse | null>(null);
  const [detailLoading, setDetailLoading] = createSignal(false);
  const [detailError, setDetailError] = createSignal<string | null>(null);

  const [refreshTick, setRefreshTick] = createSignal(0);
  const [cmdOpen, setCmdOpen] = createSignal(false);
  const [shortcutsOpen, setShortcutsOpen] = createSignal(false);
  const [mobileNavOpen, setMobileNavOpen] = createSignal(false);

  let searchInputRef: HTMLInputElement | undefined;

  const notify = (
    kind: "default" | "success" | "error",
    title: string,
    description?: string,
  ) => {
    if (kind === "success") {
      toaster.success(title, description ? { description } : undefined);
    } else if (kind === "error") {
      toaster.error(title, description ? { description } : undefined);
    } else {
      toaster(title, description ? { description } : undefined);
    }
  };

  const navigateTo = (page: AdminPageId) => {
    setActivePage(page);
    const navItem = ADMIN_NAV_GROUPS.flatMap((g) => g.items).find((i) => i.id === page);
    if (navItem && window.location.pathname !== navItem.path) {
      const url = new URL(window.location.href);
      url.pathname = navItem.path;
      history.pushState(null, "", url.pathname + url.search);
    }
  };

  const updateFilters = (patch: Partial<IssueFilters>) => {
    setFilters((prev) => ({ ...prev, ...patch }));
  };

  const resetFilters = () => {
    setSearchDraft("");
    setFilters((prev) => ({
      ...prev,
      q: "",
      severity: "",
      source: "",
      kind: "",
      platform: "",
      version: "",
      user: "",
      offset: 0,
    }));
  };

  const triggerRefresh = () => {
    setRefreshTick((n) => n + 1);
  };

  const isAuthenticated = createMemo(() => auth()?.authenticated === true);
  const dbConfigured = createMemo(() => auth()?.dbConfigured === true);

  const selectedIssue = createMemo(() => {
    const id = selectedId();
    if (!id) return null;
    const fromDetail = detail()?.issue;
    if (fromDetail && fromDetail.id === id) return fromDetail;
    return issues().find((item) => item.id === id) ?? null;
  });

  onSettled(() => {
    const onPopState = () => {
      setActivePage(resolveAdminPage(window.location.pathname));
    };
    window.addEventListener("popstate", onPopState);
    return () => window.removeEventListener("popstate", onPopState);
  });

  onSettled(() => {
    let active = true;
    fetchMe()
      .then((res) => {
        if (!active) return;
        setAuth(res);
      })
      .catch(() => {
        if (!active) return;
        setAuth({
          authenticated: false,
          reason: "unauthenticated",
          dbConfigured: false,
        });
      })
      .finally(() => {
        if (active) setAuthLoading(false);
      });
    return () => {
      active = false;
    };
  });

  createEffect(
    () => searchDraft(),
    (draft) => {
      if (draft === filters().q) return;
      const timer = setTimeout(() => {
        setFilters((prev) => (prev.q === draft ? prev : { ...prev, q: draft, offset: 0 }));
      }, 220);
      return () => clearTimeout(timer);
    },
  );

  createEffect(
    () => ({ f: filters(), id: selectedId(), authed: isAuthenticated(), page: activePage() }),
    ({ f, id, authed, page }) => {
      if (!authed || page !== "errors") return;
      const url = new URL(window.location.href);
      const setOrDel = (key: string, val: string, def = "") => {
        if (val && val !== def) url.searchParams.set(key, val);
        else url.searchParams.delete(key);
      };
      setOrDel("status", f.status, "open");
      setOrDel("range", f.range, "7d");
      setOrDel("sort", f.sort, "last_seen");
      setOrDel("q", f.q.trim());
      setOrDel("severity", f.severity);
      setOrDel("source", f.source);
      setOrDel("kind", f.kind);
      setOrDel("platform", f.platform);
      setOrDel("version", f.version);
      setOrDel("user", f.user);
      setOrDel("offset", f.offset > 0 ? String(f.offset) : "");
      setOrDel("issue", id ?? "");
      history.replaceState(null, "", url.pathname + url.search);
    },
  );

  createEffect(
    () => ({
      authed: isAuthenticated(),
      hasDb: dbConfigured(),
      range: filters().range,
      tick: refreshTick(),
    }),
    ({ authed, hasDb, range }) => {
      if (!authed || !hasDb) return;
      const controller = new AbortController();
      fetchStats(range, controller.signal)
        .then((data) => setStats(data))
        .catch((err) => {
          if (err instanceof DOMException && err.name === "AbortError") return;
          if (err instanceof ApiError && (err.status === 401 || err.status === 403)) {
            setAuth({
              authenticated: false,
              reason: err.status === 403 ? "forbidden" : "unauthenticated",
              dbConfigured: hasDb,
            });
          }
        });
      return () => controller.abort();
    },
  );

  createEffect(
    () => ({
      authed: isAuthenticated(),
      hasDb: dbConfigured(),
      f: filters(),
      tick: refreshTick(),
    }),
    ({ authed, hasDb, f }) => {
      if (!authed || !hasDb) return;
      const controller = new AbortController();
      setListLoading(true);
      setListError(null);
      fetchIssues(f, PAGE_LIMIT, controller.signal)
        .then((res) => {
          setIssues(res.issues);
          setTotal(res.total);
          setFacets(res.facets);
        })
        .catch((err) => {
          if (err instanceof DOMException && err.name === "AbortError") return;
          if (err instanceof ApiError && (err.status === 401 || err.status === 403)) {
            setAuth({
              authenticated: false,
              reason: err.status === 403 ? "forbidden" : "unauthenticated",
              dbConfigured: hasDb,
            });
            return;
          }
          setListError(err instanceof Error ? err.message : String(err));
        })
        .finally(() => {
          if (!controller.signal.aborted) {
            setListLoading(false);
          }
        });
      return () => controller.abort();
    },
  );

  createEffect(
    () => ({
      authed: isAuthenticated(),
      hasDb: dbConfigured(),
      id: selectedId(),
      tick: refreshTick(),
    }),
    ({ authed, hasDb, id }) => {
      if (!authed || !hasDb || !id) {
        setDetail(null);
        setDetailError(null);
        return;
      }
      const controller = new AbortController();
      setDetailLoading(true);
      setDetailError(null);
      fetchIssueDetail(id, 25, controller.signal)
        .then((res) => {
          setDetail(res);
        })
        .catch((err) => {
          if (err instanceof DOMException && err.name === "AbortError") return;
          setDetailError(err instanceof Error ? err.message : String(err));
          setDetail(null);
        })
        .finally(() => {
          if (!controller.signal.aborted) {
            setDetailLoading(false);
          }
        });
      return () => controller.abort();
    },
  );

  const handleUpdateStatus = async (issueId: string, status: IssueStatus) => {
    try {
      const updated = await patchIssue(issueId, { status });
      setDetail((prev) =>
        prev && prev.issue.id === issueId ? { ...prev, issue: updated } : prev,
      );
      setIssues((prev) => prev.map((item) => (item.id === issueId ? updated : item)));
      notify(
        "success",
        status === "resolved"
          ? "Issue resolved"
          : status === "ignored"
            ? "Issue ignored"
            : "Issue reopened",
      );
      triggerRefresh();
    } catch (err) {
      notify(
        "error",
        "Could not update status",
        err instanceof Error ? err.message : String(err),
      );
    }
  };

  const handleSaveNotes = async (issueId: string, notes: string) => {
    try {
      const updated = await patchIssue(issueId, { notes });
      setDetail((prev) =>
        prev && prev.issue.id === issueId ? { ...prev, issue: updated } : prev,
      );
      setIssues((prev) => prev.map((item) => (item.id === issueId ? updated : item)));
      notify("success", "Notes saved");
    } catch (err) {
      notify(
        "error",
        "Could not save notes",
        err instanceof Error ? err.message : String(err),
      );
    }
  };

  const handleDeleteIssue = async (issueId: string) => {
    await deleteIssue(issueId);
    const list = issues();
    const idx = list.findIndex((item) => item.id === issueId);
    const next = list[idx + 1]?.id ?? list[idx - 1]?.id ?? null;
    setSelectedId(next);
    setDetail(null);
    notify("success", "Issue deleted");
    triggerRefresh();
  };

  const stepSelection = (delta: 1 | -1) => {
    const list = issues();
    if (list.length === 0) return;
    const cur = selectedId();
    const idx = cur ? list.findIndex((i) => i.id === cur) : -1;
    const nextIdx =
      idx === -1
        ? delta > 0
          ? 0
          : list.length - 1
        : Math.max(0, Math.min(list.length - 1, idx + delta));
    const target = list[nextIdx];
    if (!target) return;
    setSelectedId(target.id);
    const rowEl = document.querySelector(`[data-issue-id="${CSS.escape(target.id)}"]`);
    rowEl?.scrollIntoView({ block: "nearest" });
  };

  onSettled(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (!isAuthenticated()) return;

      if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "k") {
        e.preventDefault();
        setShortcutsOpen(false);
        setCmdOpen((v) => !v);
        return;
      }

      if (cmdOpen() || shortcutsOpen()) return;
      if (e.metaKey || e.ctrlKey || e.altKey) return;

      if (e.key === "Escape") {
        if (document.activeElement === searchInputRef) {
          searchInputRef?.blur();
          return;
        }
        if (selectedId()) {
          setSelectedId(null);
          return;
        }
        return;
      }

      if (isEditableElement(e.target)) return;

      if (e.key === "?") {
        e.preventDefault();
        setShortcutsOpen(true);
      } else if (e.key === "/") {
        e.preventDefault();
        searchInputRef?.focus();
        searchInputRef?.select();
      } else if (e.key === "j" || e.key === "ArrowDown") {
        e.preventDefault();
        stepSelection(1);
      } else if (e.key === "k" || e.key === "ArrowUp") {
        e.preventDefault();
        stepSelection(-1);
      } else if (e.key === "e") {
        const cur = selectedIssue();
        if (cur) {
          e.preventDefault();
          void handleUpdateStatus(cur.id, cur.status === "resolved" ? "open" : "resolved");
        }
      } else if (e.key === "i") {
        const cur = selectedIssue();
        if (cur) {
          e.preventDefault();
          void handleUpdateStatus(cur.id, cur.status === "ignored" ? "open" : "ignored");
        }
      } else if (e.key === "r") {
        e.preventDefault();
        triggerRefresh();
        notify("default", "Refreshed");
      }
    };

    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  });

  const errorsSubNav = createMemo<ShellSubNavItem[]>(() => {
    const s = stats();
    const curStatus = filters().status;
    return [
      {
        id: "open",
        label: "Open",
        dotClass: "dot-error",
        count: s ? formatCount(s.openIssues) : null,
        active: curStatus === "open",
        onSelect: () => updateFilters({ status: "open", offset: 0 }),
      },
      {
        id: "resolved",
        label: "Resolved",
        dotClass: "dot-resolved",
        count: null,
        active: curStatus === "resolved",
        onSelect: () => updateFilters({ status: "resolved", offset: 0 }),
      },
      {
        id: "ignored",
        label: "Ignored",
        dotClass: "dot-ignored",
        count: null,
        active: curStatus === "ignored",
        onSelect: () => updateFilters({ status: "ignored", offset: 0 }),
      },
      {
        id: "all",
        label: "All issues",
        dotClass: "dot-neutral",
        count: s ? formatCount(s.totalIssues) : null,
        active: curStatus === "all",
        onSelect: () => updateFilters({ status: "all", offset: 0 }),
      },
    ];
  });

  const pageBadges = createMemo<Partial<Record<AdminPageId, string | null>>>(() => {
    const open = stats()?.openIssues ?? 0;
    return {
      errors: open > 0 ? formatCount(open) : null,
    };
  });

  return (
    <>
      <Show
        when={!authLoading()}
        fallback={
          <div class="auth-shell">
            <div class="auth-checking">Checking session…</div>
          </div>
        }
      >
        <Show
          when={auth()?.authenticated ? auth() : null}
          fallback={
            <AuthGate
              auth={
                (auth()?.authenticated === false
                  ? auth()
                  : {
                      authenticated: false,
                      reason: "unauthenticated",
                      dbConfigured: false,
                    }) as Extract<AuthMeResponse, { authenticated: false }>
              }
            />
          }
        >
          {(authed) => {
            const user = () =>
              (authed() as Extract<AuthMeResponse, { authenticated: true }>).user;

            return (
              <>
                <AppShell
                  activePage={activePage()}
                  onNavigate={navigateTo}
                  user={user()}
                  pageBadges={pageBadges()}
                  subNav={activePage() === "errors" ? errorsSubNav() : undefined}
                  mobileOpen={mobileNavOpen()}
                  onCloseMobile={() => setMobileNavOpen(false)}
                  onOpenCommand={() => setCmdOpen(true)}
                  onOpenShortcuts={() => setShortcutsOpen(true)}
                  onNotify={notify}
                  banner={
                    <Show when={!dbConfigured()}>
                      <div class="system-banner" role="alert">
                        <span>
                          Cloudflare D1 binding <code>ERRORS_DB</code> is not configured on this
                          Worker. Create a D1 database and apply{" "}
                          <code>migrations/0001_errors.sql</code>.
                        </span>
                      </div>
                    </Show>
                  }
                >
                  <Show
                    when={activePage() === "errors"}
                    fallback={
                      <Show
                        when={user().superadmin === true}
                        fallback={
                          <div class="empty-state">
                            <div class="empty-title">Superadmins only</div>
                            <p class="empty-desc">
                              Managing user accounts is limited to members of{" "}
                              <code>ZERON_SUPERADMIN</code>.
                            </p>
                          </div>
                        }
                      >
                        <UsersPage
                          onOpenMobileNav={() => setMobileNavOpen((v) => !v)}
                          onNotify={notify}
                        />
                      </Show>
                    }
                  >
                  <ErrorsPage
                    stats={stats()}
                    issues={issues()}
                    total={total()}
                    limit={PAGE_LIMIT}
                    facets={facets()}
                    loading={listLoading()}
                    error={listError()}
                    filters={filters()}
                    searchDraft={searchDraft()}
                    selectedId={selectedId()}
                    detail={detail()}
                    detailLoading={detailLoading()}
                    detailError={detailError()}
                    onSearchDraftChange={setSearchDraft}
                    onSearchInputRef={(el) => {
                      searchInputRef = el;
                    }}
                    onUpdateFilters={updateFilters}
                    onResetFilters={resetFilters}
                    onSelectIssue={(id) =>
                      setSelectedId((prev) => (prev === id ? null : id))
                    }
                    onCloseInspector={() => setSelectedId(null)}
                    onUpdateStatus={handleUpdateStatus}
                    onSaveNotes={handleSaveNotes}
                    onDeleteIssue={handleDeleteIssue}
                    onFilterByUser={(userQuery) => {
                      updateFilters({ user: userQuery, offset: 0 });
                      notify("default", `Filtered by user ${userQuery}`);
                    }}
                    onRefresh={() => {
                      triggerRefresh();
                      notify("default", "Refreshed");
                    }}
                    onOpenMobileNav={() => setMobileNavOpen((v) => !v)}
                    onOpenShortcuts={() => setShortcutsOpen(true)}
                    onNotify={notify}
                  />
                  </Show>
                </AppShell>

                <CommandPalette
                  superadmin={user().superadmin === true}
                  open={cmdOpen()}
                  onOpenChange={setCmdOpen}
                  selectedIssue={selectedIssue()}
                  sources={facets().sources}
                  onNavigate={navigateTo}
                  onSetStatus={(status) => {
                    navigateTo("errors");
                    updateFilters({ status, offset: 0 });
                  }}
                  onSetRange={(range) => {
                    navigateTo("errors");
                    updateFilters({ range, offset: 0 });
                  }}
                  onFilterSource={(source) => {
                    navigateTo("errors");
                    updateFilters({ source, offset: 0 });
                  }}
                  onClearFilters={resetFilters}
                  onResolveSelected={() => {
                    const cur = selectedIssue();
                    if (cur) {
                      void handleUpdateStatus(
                        cur.id,
                        cur.status === "resolved" ? "open" : "resolved",
                      );
                    }
                  }}
                  onIgnoreSelected={() => {
                    const cur = selectedIssue();
                    if (cur) {
                      void handleUpdateStatus(
                        cur.id,
                        cur.status === "ignored" ? "open" : "ignored",
                      );
                    }
                  }}
                  onCopySelectedLink={() => {
                    const cur = selectedIssue();
                    if (!cur) return;
                    const url = new URL(window.location.href);
                    url.searchParams.set("issue", cur.id);
                    void copyText(url.toString()).then((ok) =>
                      notify(
                        ok ? "success" : "error",
                        ok ? "Issue link copied" : "Clipboard unavailable",
                      ),
                    );
                  }}
                  onCopySelectedStack={() => {
                    const cur = selectedIssue();
                    if (!cur) return;
                    const text =
                      detail()?.events[0]?.stack ?? cur.sampleStack ?? cur.sampleMessage;
                    void copyText(text).then((ok) =>
                      notify(
                        ok ? "success" : "error",
                        ok ? "Stack trace copied" : "Clipboard unavailable",
                      ),
                    );
                  }}
                  onRefresh={() => {
                    triggerRefresh();
                    notify("default", "Refreshed");
                  }}
                  onFocusSearch={() => {
                    navigateTo("errors");
                    searchInputRef?.focus();
                    searchInputRef?.select();
                  }}
                  onOpenShortcuts={() => setShortcutsOpen(true)}
                />

                <ShortcutsDialog
                  open={shortcutsOpen()}
                  onOpenChange={setShortcutsOpen}
                />
              </>
            );
          }}
        </Show>
      </Show>

      <ToastRegion toaster={toaster} side="bottom" align="end" maxVisible={3}>
        {() => (
          <Toast>
            <div>
              <ToastTitle />
              <ToastDescription />
            </div>
          </Toast>
        )}
      </ToastRegion>
    </>
  );
}
