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
  Match,
  onCleanup,
  onSettled,
  Show,
  Switch,
} from "solid-js";
import {
  ApiError,
  deleteIssue,
  deletePageApi,
  fetchChatGptConnection,
  fetchIssueDetail,
  fetchIssues,
  fetchMe,
  fetchPageDetail,
  fetchPages,
  fetchPullRequests,
  fetchStats,
  fetchSidebar,
  type SidebarSummary,
  patchIssue,
  patchPage,
  rollbackPageApi,
  syncPullRequestsApi,
} from "./api";
import { AppShell, type ShellSubNavItem } from "./components/AppShell";
import { AuthGate } from "./components/AuthGate";
import { CommandPalette } from "./components/CommandPalette";
import { RouteErrorBoundary } from "./components/RouteErrorBoundary";
import { ShortcutsDialog } from "./components/ShortcutsDialog";
import { copyText, formatCount } from "./format";
import {
  ADMIN_NAV_GROUPS,
  resolveAdminPage,
  resolveContributorLogin,
  resolvePageSlug,
  resolvePrRoute,
  resolveSettingsTab,
  type AdminPageId,
  type PrRouteTarget,
  type SettingsTabId,
} from "./nav";
import { ContributorDetailView } from "./pages/ContributorDetailView";
import { ContributorsPage } from "./pages/ContributorsPage";
import { ErrorsPage } from "./pages/ErrorsPage";
import { PageDetailView } from "./pages/PageDetailView";
import { PagesDirectoryPage } from "./pages/PagesDirectoryPage";
import { PullRequestDetailView } from "./pages/PullRequestDetailView";
import { PullRequestsPage } from "./pages/PullRequestsPage";
import { SettingsPage } from "./pages/SettingsPage";
import { CreditsPage } from "./pages/CreditsPage";
import { UsersPage } from "./pages/UsersPage";
import type {
  AdminPageSummary,
  AuthMeResponse,
  ChatGptConnectionStatus,
  ErrorIssue,
  IssueDetailResponse,
  IssueFilters,
  IssueSort,
  IssueStatus,
  IssueStatusFilter,
  IssuesFacets,
  PageDetailResponse,
  PageFilters,
  PageVisibility,
  PrFilters,
  PullRequestsMetrics,
  StatsResponse,
  SyncedPullRequest,
  TimeRange,
} from "./types";

const PAGE_LIMIT = 50;

const VALID_RANGES: readonly TimeRange[] = ["1h", "24h", "7d", "30d", "all"];
const VALID_STATUSES: readonly IssueStatusFilter[] = ["open", "resolved", "ignored", "all"];
const VALID_SORTS: readonly IssueSort[] = ["last_seen", "events", "users", "first_seen"];

function readInitialUrlState(): {
  page: AdminPageId;
  pageSlug: string | null;
  prTarget: PrRouteTarget | null;
  contributorLogin: string | null;
  settingsTab: SettingsTabId;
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
    pageSlug: resolvePageSlug(window.location.pathname),
    prTarget: resolvePrRoute(window.location.pathname),
    contributorLogin: resolveContributorLogin(window.location.pathname),
    settingsTab: resolveSettingsTab(window.location.pathname),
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
  const [activePageSlug, setActivePageSlug] = createSignal<string | null>(initial.pageSlug);
  const [activePrTarget, setActivePrTarget] = createSignal<PrRouteTarget | null>(initial.prTarget);
  const [activeContributorLogin, setActiveContributorLogin] = createSignal<string | null>(
    initial.contributorLogin,
  );
  const [settingsTab, setSettingsTab] = createSignal<SettingsTabId>(initial.settingsTab);

  // Pull Requests Dashboard state
  const [prFilters, setPrFilters] = createSignal<PrFilters>({
    repo: "",
    state: "open",
    reviewFilter: "all",
    author: "",
    q: "",
    sort: "updated",
    offset: 0,
  });
  const [prSearchDraft, setPrSearchDraft] = createSignal("");
  const [prItems, setPrItems] = createSignal<SyncedPullRequest[]>([]);
  const [prTotal, setPrTotal] = createSignal(0);
  const [prRepos, setPrRepos] = createSignal<string[]>([]);
  const [prMetrics, setPrMetrics] = createSignal<PullRequestsMetrics>({
    open: 0,
    needsReview: 0,
    reviewed: 0,
    blockingP0P1: 0,
    activeRuns: 0,
    avgScore: null,
    totalTokens: 0,
    totalCostUsd: 0,
    totalReviews: 0,
  });
  const [prMetricsLoaded, setPrMetricsLoaded] = createSignal(false);
  const [prLoading, setPrLoading] = createSignal(false);
  const [prSyncing, setPrSyncing] = createSignal(false);
  const [prError, setPrError] = createSignal<string | null>(null);
  const [prRefreshTick, setPrRefreshTick] = createSignal(0);

  // Connection badge status for sidebar tree
  const [chatgptStatus, setChatgptStatus] = createSignal<ChatGptConnectionStatus | null>(null);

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

  // Zeron Pages state (sidebar recent 5 + directory + active page detail)
  const [sidebar, setSidebar] = createSignal<SidebarSummary | null>(null);
  const [recentPages, setRecentPages] = createSignal<AdminPageSummary[]>([]);
  const [recentPagesTotal, setRecentPagesTotal] = createSignal(0);
  const [pagesFilters, setPagesFilters] = createSignal<PageFilters>({
    q: "",
    visibility: "all",
    author: "",
    sort: "updated",
    offset: 0,
  });
  const [pagesSearchDraft, setPagesSearchDraft] = createSignal("");
  const [dirPages, setDirPages] = createSignal<AdminPageSummary[]>([]);
  const [dirTotal, setDirTotal] = createSignal(0);
  const [dirPublicCount, setDirPublicCount] = createSignal(0);
  const [dirPrivateCount, setDirPrivateCount] = createSignal(0);
  const [dirTotalVersions, setDirTotalVersions] = createSignal(0);
  const [dirAuthors, setDirAuthors] = createSignal<{ email: string; name: string | null; count: number }[]>([]);
  const [dirLoading, setDirLoading] = createSignal(false);
  const [dirError, setDirError] = createSignal<string | null>(null);

  const [pageDetail, setPageDetail] = createSignal<PageDetailResponse | null>(null);
  const [pageDetailRouteSlug, setPageDetailRouteSlug] = createSignal<string | null>(null);
  const [pageDetailLoading, setPageDetailLoading] = createSignal(false);
  const [pageDetailError, setPageDetailError] = createSignal<string | null>(null);
  const [pagesRefreshTick, setPagesRefreshTick] = createSignal(0);

  const activePageDetail = createMemo<PageDetailResponse | null>(() => {
    const slug = activePageSlug();
    const detail = pageDetail();
    if (!slug || !detail) return null;
    if (pageDetailRouteSlug() !== slug && detail.page.slug !== slug) return null;
    return detail;
  });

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
    setActivePageSlug(null);
    setActivePrTarget(null);
    setActiveContributorLogin(null);
    if (page === "settings") {
      setSettingsTab("general");
    }
    const navItem = ADMIN_NAV_GROUPS.flatMap((g) => g.items).find((i) => i.id === page);
    if (navItem) {
      const targetPath = navItem.path;
      if (window.location.pathname !== targetPath || (page !== "errors" && window.location.search)) {
        history.pushState(null, "", targetPath);
      }
    }
  };

  const openPageBySlug = (slug: string) => {
    setActivePage("pages");
    setActivePageSlug(slug);
    setActivePrTarget(null);
    setActiveContributorLogin(null);
    const targetPath = `/pages/${encodeURIComponent(slug)}`;
    if (window.location.pathname !== targetPath) {
      history.pushState(null, "", targetPath);
    }
  };

  const openPrTarget = (repoFullName: string, prNumber: number) => {
    const [owner, repo] = repoFullName.split("/");
    if (!owner || !repo) return;
    setActivePage("prs");
    setActivePageSlug(null);
    setActiveContributorLogin(null);
    setActivePrTarget({ owner, repo, prNumber });
    const targetPath = `/prs/${encodeURIComponent(owner)}/${encodeURIComponent(repo)}/${prNumber}`;
    if (window.location.pathname !== targetPath) {
      history.pushState(null, "", targetPath);
    }
  };

  const openContributorProfile = (login: string) => {
    const clean = login.trim();
    if (!clean) return;
    setActivePage("contributors");
    setActivePageSlug(null);
    setActivePrTarget(null);
    setActiveContributorLogin(clean);
    const targetPath = `/contributors/${encodeURIComponent(clean)}`;
    if (window.location.pathname !== targetPath) {
      history.pushState(null, "", targetPath);
    }
  };

  const navigateSettingsTab = (tab: SettingsTabId) => {
    setActivePage("settings");
    setActivePageSlug(null);
    setActivePrTarget(null);
    setActiveContributorLogin(null);
    setSettingsTab(tab);
    const targetPath = tab === "general" ? "/settings" : `/settings/${tab}`;
    if (window.location.pathname !== targetPath) {
      history.pushState(null, "", targetPath);
    }
  };

  const updatePrFilters = (patch: Partial<PrFilters>) => {
    setPrFilters((prev) => ({ ...prev, ...patch }));
  };

  const resetPrFilters = () => {
    setPrSearchDraft("");
    setPrFilters({
      repo: "",
      state: "open",
      reviewFilter: "all",
      author: "",
      q: "",
      sort: "updated",
      offset: 0,
    });
  };

  const handleSyncPrs = async (repo?: string) => {
    setPrSyncing(true);
    try {
      const res = await syncPullRequestsApi(repo ? { repo } : {});
      setPrRefreshTick((n) => n + 1);
      if (res.errors.length > 0 && res.syncedCount === 0) {
        notify("error", "PR sync failed", res.errors[0]?.error);
      } else {
        notify(
          "success",
          `Synced ${res.syncedCount} pull ${res.syncedCount === 1 ? "request" : "requests"}`,
          res.syncedRepos.length > 0 ? res.syncedRepos.join(", ") : undefined,
        );
      }
    } catch (err) {
      notify(
        "error",
        "PR sync failed",
        err instanceof Error ? err.message : String(err),
      );
    } finally {
      setPrSyncing(false);
    }
  };

  const updateFilters = (patch: Partial<IssueFilters>) => {
    setFilters((prev) => ({ ...prev, ...patch }));
  };

  const updatePagesFilters = (patch: Partial<PageFilters>) => {
    setPagesFilters((prev) => ({ ...prev, ...patch }));
  };

  const resetPagesFilters = () => {
    setPagesSearchDraft("");
    setPagesFilters({
      q: "",
      visibility: "all",
      author: "",
      sort: "updated",
      offset: 0,
    });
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
    setPagesRefreshTick((n) => n + 1);
    setPrRefreshTick((n) => n + 1);
  };

  const triggerPagesRefresh = () => {
    setPagesRefreshTick((n) => n + 1);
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

  // Handle browser back/forward navigation across all admin surfaces
  onSettled(() => {
    const onPopState = () => {
      const pathname = window.location.pathname;
      setActivePage(resolveAdminPage(pathname));
      setActivePageSlug(resolvePageSlug(pathname));
      setActivePrTarget(resolvePrRoute(pathname));
      setActiveContributorLogin(resolveContributorLogin(pathname));
      setSettingsTab(resolveSettingsTab(pathname));
    };
    window.addEventListener("popstate", onPopState);
    return () => window.removeEventListener("popstate", onPopState);
  });

  // Initial /api/me check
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
          reason: "upstream_unavailable",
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

  // Debounce searchDraft -> filters.q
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

  // Sync URL query params without polluting browser history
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

  // Load summary stats when range or refreshTick changes
  createEffect(
    () => ({
      authed: isAuthenticated() && activePage() === "errors",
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

  // Load issue ledger when filters or refreshTick changes
  createEffect(
    () => ({
      authed: isAuthenticated() && activePage() === "errors",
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

  // Load inspected issue detail when selectedId or refreshTick changes
  createEffect(
    () => ({
      authed: isAuthenticated() && activePage() === "errors",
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

  // Global keyboard shortcuts (Linear / Sentry cadence)
  onSettled(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (!isAuthenticated()) return;

      // ⌘K / Ctrl+K toggles command menu from anywhere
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
      } else if (e.key === "r") {
        e.preventDefault();
        triggerRefresh();
        notify("default", "Refreshed");
      } else if (activePage() === "errors") {
        if (e.key === "/") {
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
        }
      }
    };

    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  });

  // Debounce pagesSearchDraft -> pagesFilters.q
  createEffect(
    () => pagesSearchDraft(),
    (draft) => {
      if (draft === pagesFilters().q) return;
      const timer = setTimeout(() => {
        setPagesFilters((prev) => (prev.q === draft ? prev : { ...prev, q: draft, offset: 0 }));
      }, 220);
      return () => clearTimeout(timer);
    },
  );

  // Sidebar counts and recent pages share one lightweight request.
  createEffect(
    () => ({
      authed: isAuthenticated(),
      hasDb: dbConfigured(),
      tick: pagesRefreshTick(),
    }),
    ({ authed, hasDb }) => {
      if (!authed || !hasDb) return;
      const controller = new AbortController();
      fetchSidebar(controller.signal)
        .then((res) => {
          setSidebar(res);
          setRecentPages(res.pages);
          setRecentPagesTotal(res.total);
        })
        .catch((err) => {
          if (err instanceof DOMException && err.name === "AbortError") return;
        });
      return () => controller.abort();
    },
  );

  // Load full filtered Pages Directory when viewing /pages
  createEffect(
    () => ({
      authed: isAuthenticated(),
      hasDb: dbConfigured(),
      isDir: activePage() === "pages" && activePageSlug() === null,
      f: pagesFilters(),
      tick: pagesRefreshTick(),
    }),
    ({ authed, hasDb, isDir, f }) => {
      if (!authed || !hasDb || !isDir) return;
      const controller = new AbortController();
      setDirLoading(true);
      setDirError(null);
      fetchPages(
        {
          q: f.q,
          visibility: f.visibility,
          author: f.author || undefined,
          sort: f.sort,
          limit: 50,
          offset: f.offset,
        },
        controller.signal,
      )
        .then((res) => {
          setDirPages(res.pages);
          setDirTotal(res.total);
          setDirPublicCount(res.publicCount);
          setDirPrivateCount(res.privateCount);
          setDirTotalVersions(res.totalVersions);
          setDirAuthors(res.authors);
        })
        .catch((err) => {
          if (err instanceof DOMException && err.name === "AbortError") return;
          setDirError(err instanceof Error ? err.message : String(err));
        })
        .finally(() => {
          if (!controller.signal.aborted) setDirLoading(false);
        });
      return () => controller.abort();
    },
  );

  // Load active page detail + version history when viewing /pages/:slug
  createEffect(
    () => ({
      authed: isAuthenticated(),
      hasDb: dbConfigured(),
      slug: activePage() === "pages" ? activePageSlug() : null,
      tick: pagesRefreshTick(),
    }),
    ({ authed, hasDb, slug }) => {
      if (!authed || !hasDb || !slug) {
        setPageDetail(null);
        setPageDetailRouteSlug(null);
        setPageDetailError(null);
        return;
      }
      // Clear stale detail immediately when navigating to a different page slug so mutation
      // controls for the previous page cannot remain mounted while the next page loads.
      if (pageDetailRouteSlug() !== slug) {
        setPageDetail(null);
        setPageDetailRouteSlug(slug);
      }
      const controller = new AbortController();
      setPageDetailLoading(true);
      setPageDetailError(null);
      fetchPageDetail(slug, controller.signal)
        .then((res) => {
          if (controller.signal.aborted || activePageSlug() !== slug) return;
          setPageDetail(res);
          setPageDetailRouteSlug(slug);
        })
        .catch((err) => {
          if (err instanceof DOMException && err.name === "AbortError") return;
          if (controller.signal.aborted || activePageSlug() !== slug) return;
          setPageDetailError(
            err instanceof ApiError && err.status === 404
              ? "This page was not found or has been deleted."
              : "Couldn’t load this page. Try again in a moment.",
          );
          setPageDetail(null);
        })
        .finally(() => {
          if (!controller.signal.aborted) setPageDetailLoading(false);
        });
      return () => controller.abort();
    },
  );

  // Debounce prSearchDraft -> prFilters.q
  createEffect(
    () => prSearchDraft(),
    (draft) => {
      if (draft === prFilters().q) return;
      const timer = setTimeout(() => {
        setPrFilters((prev) => (prev.q === draft ? prev : { ...prev, q: draft, offset: 0 }));
      }, 220);
      return () => clearTimeout(timer);
    },
  );

  // Load ChatGPT connection status once authenticated (for sidebar status indicator)
  createEffect(
    () => ({ authed: isAuthenticated(), hasDb: dbConfigured() }),
    ({ authed, hasDb }) => {
      if (!authed || !hasDb) return;
      const controller = new AbortController();
      fetchChatGptConnection(controller.signal)
        .then((res) => setChatgptStatus(res))
        .catch(() => undefined);
      return () => controller.abort();
    },
  );

  // Only the list view needs the full PR ledger.
  createEffect(
    () => ({
      authed: isAuthenticated() && activePage() === "prs" && !activePrTarget(),
      hasDb: dbConfigured(),
      f: prFilters(),
      tick: prRefreshTick(),
    }),
    ({ authed, hasDb, f }) => {
      if (!authed || !hasDb) return;
      const controller = new AbortController();
      setPrLoading(true);
      setPrError(null);
      fetchPullRequests(f, PAGE_LIMIT, controller.signal)
        .then((res) => {
          setPrMetricsLoaded(true);
          setPrItems(res.items);
          setPrTotal(res.total);
          setPrRepos(res.repos);
          setPrMetrics({
            ...res.metrics,
            totalTokens: res.metrics.totalTokens ?? 0,
            totalCostUsd: res.metrics.totalCostUsd ?? 0,
            totalReviews: res.metrics.totalReviews ?? 0,
          });
        })
        .catch((err) => {
          if (err instanceof DOMException && err.name === "AbortError") return;
          setPrError(err instanceof Error ? err.message : String(err));
        })
        .finally(() => {
          if (!controller.signal.aborted) setPrLoading(false);
        });
      return () => controller.abort();
    },
  );

  // Keep document.title synchronized with active admin surface
  createEffect(
    () => ({
      page: activePage(),
      slug: activePageSlug(),
      pr: activePrTarget(),
      contributor: activeContributorLogin(),
      title: activePageDetail()?.page.title ?? null,
    }),
    ({ page, slug, pr, contributor, title }) => {
      if (page === "pages") {
        document.title = slug
          ? `${title ?? slug} — Pages · Zeron Admin`
          : "Pages — Zeron Admin";
      } else if (page === "prs") {
        document.title = pr
          ? `${pr.owner}/${pr.repo}#${pr.prNumber} — Pull Requests · Zeron Admin`
          : "Pull Requests — Zeron Admin";
      } else if (page === "contributors") {
        document.title = contributor
          ? `@${contributor} — Contributors · Zeron Admin`
          : "Contributors — Zeron Admin";
      } else if (page === "settings") {
        document.title = "Settings — Zeron Admin";
      } else {
        document.title = "Errors — Zeron Admin";
      }
    },
  );

  const handleUpdatePageVisibility = async (
    pageId: string,
    visibility: PageVisibility,
    expectedVersion?: number,
  ) => {
    if (visibility === "public" && typeof expectedVersion !== "number") return;
    try {
      const updated = await patchPage(pageId, {
        visibility,
        ...(visibility === "public" ? { expectedVersion } : {}),
      });
      setPageDetail((prev) => (prev && prev.page.id === pageId ? { ...prev, page: updated } : prev));
      notify(
        "success",
        visibility === "public" ? "Page is now public" : "Page is now private",
        visibility === "public" && updated.publicUrl
          ? updated.publicUrl
          : "Only authorized admins can view this page.",
      );
      triggerPagesRefresh();
    } catch (err) {
      notify(
        "error",
        "Could not update visibility",
        err instanceof Error ? err.message : String(err),
      );
      if (err instanceof ApiError && err.status === 409) {
        triggerPagesRefresh();
      }
    }
  };

  const handleRollbackPage = async (
    pageId: string,
    version: number,
    expectedVisibility: PageVisibility,
    expectedCurrentVersion: number,
  ) => {
    try {
      const updated = await rollbackPageApi(pageId, version, {
        expectedVisibility,
        expectedCurrentVersion,
      });
      setPageDetail((prev) => (prev && prev.page.id === pageId ? { ...prev, page: updated } : prev));
      notify("success", `Restored v${version}`, `Live version is now v${version}.`);
      triggerPagesRefresh();
    } catch (err) {
      notify(
        "error",
        "Could not restore version",
        err instanceof Error ? err.message : String(err),
      );
      if (err instanceof ApiError && err.status === 409) {
        triggerPagesRefresh();
      }
    }
  };

  const handleDeletePage = async (pageId: string) => {
    try {
      await deletePageApi(pageId);
      notify("success", "Page deleted");
      if (pageDetail()?.page.id === pageId) {
        setPageDetail(null);
        setPageDetailRouteSlug(null);
        navigateTo("pages");
      }
      triggerPagesRefresh();
    } catch (err) {
      notify(
        "error",
        "Could not delete page",
        err instanceof Error ? err.message : String(err),
      );
    }
  };

  // Contextual sub-navigation rendered under Errors in AppShell Tree
  const errorsSubNav = createMemo<ShellSubNavItem[]>(() => {
    const s = stats() ?? sidebar()?.issues;
    const curStatus = filters().status;
    return [
      {
        id: "open",
        label: "Open",
        dotClass: "dot-error",
        count: s ? formatCount(s.openIssues) : null,
        active: activePage() === "errors" && curStatus === "open",
        onSelect: () => {
          if (activePage() !== "errors") navigateTo("errors");
          updateFilters({ status: "open", offset: 0 });
        },
      },
      {
        id: "resolved",
        label: "Resolved",
        dotClass: "dot-resolved",
        count: null,
        active: activePage() === "errors" && curStatus === "resolved",
        onSelect: () => {
          if (activePage() !== "errors") navigateTo("errors");
          updateFilters({ status: "resolved", offset: 0 });
        },
      },
      {
        id: "ignored",
        label: "Ignored",
        dotClass: "dot-ignored",
        count: null,
        active: activePage() === "errors" && curStatus === "ignored",
        onSelect: () => {
          if (activePage() !== "errors") navigateTo("errors");
          updateFilters({ status: "ignored", offset: 0 });
        },
      },
      {
        id: "all",
        label: "All issues",
        dotClass: "dot-neutral",
        count: s ? formatCount(s.totalIssues) : null,
        active: activePage() === "errors" && curStatus === "all",
        onSelect: () => {
          if (activePage() !== "errors") navigateTo("errors");
          updateFilters({ status: "all", offset: 0 });
        },
      },
    ];
  });

  // Contextual sub-navigation rendered under Pull Requests in AppShell Tree
  const prsSubNav = createMemo<ShellSubNavItem[]>(() => {
    const m = prMetricsLoaded() ? prMetrics() : sidebar()?.prs ?? prMetrics();
    const f = prFilters();
    const onPrList = activePage() === "prs" && activePrTarget() === null;
    return [
      {
        id: "open",
        label: "Open",
        dotClass: "dot-public",
        count: m.open > 0 ? formatCount(m.open) : null,
        active: onPrList && f.state === "open" && f.reviewFilter === "all",
        onSelect: () => {
          navigateTo("prs");
          updatePrFilters({ state: "open", reviewFilter: "all", offset: 0 });
        },
      },
      {
        id: "needs_review",
        label: "Needs review",
        dotClass: "dot-warning",
        count: m.needsReview > 0 ? formatCount(m.needsReview) : null,
        active: onPrList && f.reviewFilter === "needs_review",
        onSelect: () => {
          navigateTo("prs");
          updatePrFilters({ state: "open", reviewFilter: "needs_review", offset: 0 });
        },
      },
      {
        id: "blocking",
        label: "Blocking P0/P1",
        dotClass: "dot-error",
        count: m.blockingP0P1 > 0 ? formatCount(m.blockingP0P1) : null,
        active: onPrList && f.reviewFilter === "blocking",
        onSelect: () => {
          navigateTo("prs");
          updatePrFilters({ state: "open", reviewFilter: "blocking", offset: 0 });
        },
      },
      {
        id: "reviewed",
        label: "Reviewed",
        dotClass: "dot-resolved",
        count: m.reviewed > 0 ? formatCount(m.reviewed) : null,
        active: onPrList && f.reviewFilter === "reviewed",
        onSelect: () => {
          navigateTo("prs");
          updatePrFilters({ reviewFilter: "reviewed", offset: 0 });
        },
      },
    ];
  });

  // Nested 5 most recent pages + "Show more" rendered under Pages in AppShell Tree
  const pagesSubNav = createMemo<ShellSubNavItem[]>(() => {
    const items = recentPages();
    const curSlug = activePage() === "pages" ? activePageSlug() : null;
    if (items.length === 0) return [];

    const nav: ShellSubNavItem[] = items.slice(0, 5).map((p) => ({
      id: `page-${p.id}`,
      label: p.title,
      title: `${p.title} (${p.visibility === "public" ? "Public" : "Private"} · v${p.currentVersion})`,
      dotClass: p.visibility === "public" ? "dot-public" : "dot-private",
      active: curSlug === p.slug || curSlug === p.id,
      onSelect: () => openPageBySlug(p.slug),
    }));

    const extra = Math.max(0, recentPagesTotal() - items.length);
    nav.push({
      id: "pages-show-more",
      label: extra > 0 ? `Show more (${formatCount(recentPagesTotal())})` : "Show more",
      muted: true,
      active: activePage() === "pages" && activePageSlug() === null,
      onSelect: () => navigateTo("pages"),
    });

    return nav;
  });

  // Nested tabs under Settings in AppShell Tree
  const settingsSubNav = createMemo<ShellSubNavItem[]>(() => {
    const curTab = settingsTab();
    const onSettings = activePage() === "settings";
    const cg = chatgptStatus();
    const connDot = cg
      ? cg.connected || cg.openaiApiKey.configured
        ? "dot-public"
        : "dot-warning"
      : undefined;
    return [
      {
        id: "general",
        label: "General & Sync",
        active: onSettings && curTab === "general",
        onSelect: () => navigateSettingsTab("general"),
      },
      {
        id: "reviewer",
        label: "Reviewer & Boat VM",
        active: onSettings && curTab === "reviewer",
        onSelect: () => navigateSettingsTab("reviewer"),
      },
      {
        id: "connections",
        label: "Connections",
        dotClass: connDot,
        active: onSettings && curTab === "connections",
        onSelect: () => navigateSettingsTab("connections"),
      },
      {
        id: "access",
        label: "Access & MCP",
        active: onSettings && curTab === "access",
        onSelect: () => navigateSettingsTab("access"),
      },
    ];
  });

  const itemSubNav = createMemo<Partial<Record<AdminPageId, ShellSubNavItem[]>>>(() => ({
    errors: errorsSubNav(),
    prs: prsSubNav(),
    pages: pagesSubNav(),
    settings: settingsSubNav(),
  }));

  const pageBadges = createMemo<Partial<Record<AdminPageId, string | null>>>(() => {
    const open = stats()?.openIssues ?? sidebar()?.issues.openIssues ?? 0;
    const openPrs = prMetricsLoaded() ? prMetrics().open : sidebar()?.prs.open ?? 0;
    const totalPages = recentPagesTotal();
    return {
      errors: open > 0 ? formatCount(open) : null,
      prs: openPrs > 0 ? formatCount(openPrs) : null,
      pages: totalPages > 0 ? formatCount(totalPages) : null,
    };
  });

  const pageDots = createMemo<Partial<Record<AdminPageId, string | null>>>(() => {
    const cg = chatgptStatus();
    return {
      settings: cg
        ? cg.connected || cg.openaiApiKey.configured
          ? "dot-public"
          : "dot-warning"
        : null,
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
                  activePageExact={
                    (activePage() !== "pages" || activePageSlug() === null) &&
                    (activePage() !== "prs" || activePrTarget() === null) &&
                    (activePage() !== "contributors" || activeContributorLogin() === null)
                  }
                  onNavigate={navigateTo}
                  user={user()}
                  pageBadges={pageBadges()}
                  pageDots={pageDots()}
                  itemSubNav={itemSubNav()}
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
                  <RouteErrorBoundary
                    routeKey={
                      activePage() === "prs"
                        ? activePrTarget()
                          ? `prs:${activePrTarget()!.owner}/${activePrTarget()!.repo}#${activePrTarget()!.prNumber}`
                          : "prs:list"
                        : activePage() === "contributors"
                          ? activeContributorLogin()
                            ? `contributors:${activeContributorLogin()}`
                            : "contributors:list"
                          : activePage() === "pages"
                            ? activePageSlug()
                              ? `pages:${activePageSlug()}`
                              : "pages:list"
                            : activePage() === "settings"
                              ? `settings:${settingsTab()}`
                              : `page:${activePage()}`
                    }
                    onGoHome={() => navigateTo("prs")}
                    onOpenMobileNav={() => setMobileNavOpen((v) => !v)}
                  >
                    <Switch
                      fallback={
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
                      }
                    >
                      <Match when={activePage() === "prs"}>
                        <Show
                          when={activePrTarget()}
                          fallback={
                            <PullRequestsPage
                              items={prItems()}
                              total={prTotal()}
                              repos={prRepos()}
                              metrics={prMetrics()}
                              loading={prLoading()}
                              syncing={prSyncing()}
                              error={prError()}
                              filters={prFilters()}
                              searchDraft={prSearchDraft()}
                              onSearchDraftChange={setPrSearchDraft}
                              onUpdateFilters={updatePrFilters}
                              onResetFilters={resetPrFilters}
                              onSync={(repo) => void handleSyncPrs(repo)}
                              onOpenPr={openPrTarget}
                              onOpenContributor={openContributorProfile}
                              onOpenSettings={() => navigateSettingsTab("general")}
                              onRefresh={() => {
                                setPrRefreshTick((n) => n + 1);
                                notify("default", "Refreshed");
                              }}
                              onOpenMobileNav={() => setMobileNavOpen((v) => !v)}
                            />
                          }
                        >
                          {(target) => (
                            <PullRequestDetailView
                              owner={target().owner}
                              repo={target().repo}
                              prNumber={target().prNumber}
                              onBack={() => navigateTo("prs")}
                              onOpenContributor={openContributorProfile}
                              onOpenChatGptSettings={() => navigateSettingsTab("connections")}
                              onOpenGithubSettings={() => navigateSettingsTab("connections")}
                              onOpenMobileNav={() => setMobileNavOpen((v) => !v)}
                              onNotify={notify}
                            />
                          )}
                        </Show>
                      </Match>

                      <Match when={activePage() === "contributors"}>
                        <Show
                          when={activeContributorLogin()}
                          fallback={
                            <ContributorsPage
                              onOpenContributor={openContributorProfile}
                              onOpenPrs={() => navigateTo("prs")}
                              onOpenMobileNav={() => setMobileNavOpen((v) => !v)}
                            />
                          }
                        >
                          {(login) => (
                            <ContributorDetailView
                              login={login()}
                              onBack={() => navigateTo("contributors")}
                              onOpenPr={openPrTarget}
                              onOpenMobileNav={() => setMobileNavOpen((v) => !v)}
                            />
                          )}
                        </Show>
                      </Match>

                      <Match when={activePage() === "pages"}>
                        <Show
                          when={activePageSlug()}
                          fallback={
                            <PagesDirectoryPage
                              pages={dirPages()}
                              total={dirTotal()}
                              publicCount={dirPublicCount()}
                              privateCount={dirPrivateCount()}
                              totalVersions={dirTotalVersions()}
                              authors={dirAuthors()}
                              loading={dirLoading()}
                              error={dirError()}
                              filters={pagesFilters()}
                              searchDraft={pagesSearchDraft()}
                              onSearchDraftChange={setPagesSearchDraft}
                              onUpdateFilters={updatePagesFilters}
                              onResetFilters={resetPagesFilters}
                              onOpenPage={openPageBySlug}
                              onRefresh={() => {
                                triggerPagesRefresh();
                                notify("default", "Refreshed");
                              }}
                              onOpenMobileNav={() => setMobileNavOpen((v) => !v)}
                              onNotify={notify}
                            />
                          }
                        >
                          {(slug) => (
                            <PageDetailView
                              slug={slug()}
                              detail={activePageDetail()}
                              loading={pageDetailLoading()}
                              error={pageDetailError()}
                              onBackToDirectory={() => navigateTo("pages")}
                              onUpdateVisibility={handleUpdatePageVisibility}
                              onRollback={handleRollbackPage}
                              onDelete={handleDeletePage}
                              onRefresh={triggerPagesRefresh}
                              onOpenMobileNav={() => setMobileNavOpen((v) => !v)}
                              onNotify={notify}
                            />
                          )}
                        </Show>
                      </Match>

                      <Match when={activePage() === "settings"}>
                        <SettingsPage
                          activeTab={settingsTab()}
                          onSelectTab={navigateSettingsTab}
                          onConnectionsUpdated={(c) => setChatgptStatus(c.chatgpt)}
                          onOpenMobileNav={() => setMobileNavOpen((v) => !v)}
                          onNotify={notify}
                        />
                      </Match>
                      <Match when={activePage() === "credits"}>
                        <Show when={user().superadmin === true} fallback={<div class="empty-state">Superadmins only</div>}>
                          <CreditsPage onOpenMobileNav={() => setMobileNavOpen(v => !v)} />
                        </Show>
                      </Match>
                      <Match when={activePage() === "users"}>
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
                      </Match>
                    </Switch>
                  </RouteErrorBoundary>
                </AppShell>

                <CommandPalette
                  superadmin={user().superadmin === true}
                  open={cmdOpen()}
                  onOpenChange={setCmdOpen}
                  selectedIssue={activePage() === "errors" ? selectedIssue() : null}
                  sources={facets().sources}
                  recentPages={recentPages()}
                  onNavigate={navigateTo}
                  onOpenSettingsTab={navigateSettingsTab}
                  onOpenPage={openPageBySlug}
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
