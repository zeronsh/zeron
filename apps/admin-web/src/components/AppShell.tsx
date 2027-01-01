import {
  Menu,
  MenuContent,
  MenuItem,
  MenuItemIcon,
  MenuSeparator,
  MenuTrigger,
} from "@ui-sdk/solid/menu";
import { Tooltip, TooltipContent, TooltipTrigger } from "@ui-sdk/solid/tooltip";
import {
  Tree,
  TreeGroup,
  TreeItem,
  TreeItemIndicator,
  TreeItemLabel,
} from "@ui-sdk/solid/tree";
import type { JSX } from "@solidjs/web";
import { createEffect, createMemo, createSignal, For, Show } from "solid-js";
import { copyText, isStagingOrLocalHost } from "../format";
import {
  AlertCircleIcon,
  ChevronRightIcon,
  ChevronsUpDownIcon,
  CopyIcon,
  FileTextIcon,
  GitPullRequestIcon,
  KeyboardIcon,
  LogOutIcon,
  PanelLeftIcon,
  SearchIcon,
  SettingsIcon,
  PlusIcon,
  UsersIcon,
  UserXIcon,
  ZeronMark,
} from "../icons";
import { navGroupsFor, type AdminPageId } from "../nav";
import type { AdminUser } from "../types";

export interface ShellSubNavItem {
  id: string;
  label: string;
  title?: string;
  dotClass?: string;
  count?: string | null;
  muted?: boolean;
  active: boolean;
  onSelect: () => void;
}

interface AppShellProps {
  activePage: AdminPageId;
  activePageExact?: boolean;
  onNavigate: (page: AdminPageId) => void;
  user: AdminUser;
  pageBadges?: Partial<Record<AdminPageId, string | null>>;
  pageDots?: Partial<Record<AdminPageId, string | null>>;
  itemSubNav?: Partial<Record<AdminPageId, ShellSubNavItem[]>>;
  mobileOpen: boolean;
  onCloseMobile: () => void;
  onOpenCommand: () => void;
  onOpenShortcuts: () => void;
  onNotify: (kind: "default" | "success" | "error", title: string, description?: string) => void;
  banner?: JSX.Element;
  children: JSX.Element;
}

const COLLAPSE_STORAGE_KEY = "zeron-admin-sidebar-collapsed";
const EXPANDED_STORAGE_KEY = "zeron-admin-tree-expanded-v1";
const DEFAULT_EXPANDED: string[] = ["errors", "prs", "pages"];

function readInitialCollapsed(): boolean {
  try {
    return window.localStorage.getItem(COLLAPSE_STORAGE_KEY) === "1";
  } catch {
    return false;
  }
}

function readInitialExpanded(): string[] {
  try {
    const raw = window.localStorage.getItem(EXPANDED_STORAGE_KEY);
    if (!raw) return [...DEFAULT_EXPANDED];
    const parsed = JSON.parse(raw) as unknown;
    if (Array.isArray(parsed) && parsed.every((x) => typeof x === "string")) {
      return parsed;
    }
  } catch {
    // Ignore storage errors
  }
  return [...DEFAULT_EXPANDED];
}

function PageIcon(props: { id: AdminPageId }) {
  switch (props.id) {
    case "errors":
      return <AlertCircleIcon size={15} />;
    case "prs":
      return <GitPullRequestIcon size={15} />;
    case "contributors":
      return <UsersIcon size={15} />;
    case "pages":
      return <FileTextIcon size={15} />;
    case "settings":
      return <SettingsIcon size={15} />;
    case "credits":
      return <PlusIcon size={15} />;
    case "users":
      return <UserXIcon size={15} />;
  }
}

export function AppShell(props: AppShellProps) {
  const envLabel = isStagingOrLocalHost();
  const [collapsed, setCollapsed] = createSignal(readInitialCollapsed());
  const [expanded, setExpanded] = createSignal<string[]>(readInitialExpanded());

  // Automatically expand the active section if it has sub-items
  createEffect(
    () => props.activePage,
    (page) => {
      const subs = props.itemSubNav?.[page] ?? [];
      if (subs.length === 0) return;
      const nodeId = `nav:${page}`;
      setExpanded((prev) => (prev.includes(nodeId) ? prev : [...prev, nodeId]));
    },
  );

  const persistExpanded = (next: string[]) => {
    setExpanded(next);
    try {
      window.localStorage.setItem(EXPANDED_STORAGE_KEY, JSON.stringify(next));
    } catch {
      // Ignore storage errors
    }
  };

  const toggleCollapsed = () => {
    setCollapsed((prev) => {
      const next = !prev;
      try {
        window.localStorage.setItem(COLLAPSE_STORAGE_KEY, next ? "1" : "0");
      } catch {
        // Ignore storage errors in restricted contexts
      }
      return next;
    });
  };

  const initials = createMemo(() => {
    const raw = (props.user.name || props.user.email || "Z").trim();
    const parts = raw.split(/\s+/).filter(Boolean);
    if (parts.length >= 2) {
      return `${parts[0]![0] ?? ""}${parts[1]![0] ?? ""}`.toUpperCase();
    }
    return raw.slice(0, 1).toUpperCase();
  });

  // Compute the exact `current` tree node id across all nav groups
  const currentTreeValue = createMemo<string | null>(() => {
    const page = props.activePage;
    const subs = props.itemSubNav?.[page] ?? [];
    const activeSub = subs.find((s) => s.active);
    if (activeSub && !(props.activePageExact ?? false)) {
      return `sub:${page}:${activeSub.id}`;
    }
    if (activeSub && (page === "errors" || page === "prs" || page === "settings")) {
      return `sub:${page}:${activeSub.id}`;
    }
    return `nav:${page}`;
  });

  // Normalize stored expanded ids to `nav:*` format
  const normalizedExpanded = createMemo(() => {
    const set = new Set<string>();
    for (const id of expanded()) {
      set.add(id.startsWith("nav:") ? id : `nav:${id}`);
    }
    return [...set];
  });

  const handleGroupExpandedChange = (groupItemIds: readonly AdminPageId[], nextGroupExpanded: string[]) => {
    const groupNodeSet = new Set(groupItemIds.map((id) => `nav:${id}`));
    const others = normalizedExpanded().filter((id) => !groupNodeSet.has(id));
    persistExpanded([...others, ...nextGroupExpanded]);
  };

  const handleTreeAction = (value: string) => {
    if (value.startsWith("nav:")) {
      const pageId = value.slice(4) as AdminPageId;
      props.onNavigate(pageId);
      props.onCloseMobile();
      return;
    }
    if (value.startsWith("sub:")) {
      const rest = value.slice(4);
      const sep = rest.indexOf(":");
      if (sep <= 0) return;
      const pageId = rest.slice(0, sep) as AdminPageId;
      const subId = rest.slice(sep + 1);
      const sub = (props.itemSubNav?.[pageId] ?? []).find((s) => s.id === subId);
      if (sub) {
        sub.onSelect();
        props.onCloseMobile();
      }
    }
  };

  return (
    <div class={{ "app-shell": true, "sidebar-collapsed": collapsed() }}>
      <Show when={props.mobileOpen}>
        <div
          class="rail-backdrop"
          onClick={() => props.onCloseMobile()}
          aria-hidden="true"
        />
      </Show>

      <aside
        class={{ "app-rail": true, "mobile-open": props.mobileOpen }}
        aria-label="Admin navigation"
      >
        {/* Brand header */}
        <div class="rail-header">
          <button
            type="button"
            class="rail-brand"
            onClick={() => {
              props.onNavigate("errors");
              props.onCloseMobile();
            }}
            aria-label="Zeron Admin home"
          >
            <ZeronMark height={12} class="rail-brand-mark" />
            <Show when={!collapsed()}>
              <span class="rail-brand-wordmark">Zeron</span>
              <Show
                when={envLabel}
                fallback={<span class="rail-brand-scope">Admin</span>}
              >
                {(label) => <span class="env-badge">{label()}</span>}
              </Show>
            </Show>
          </button>

          <Tooltip delay={400}>
            <TooltipTrigger
              render={(tProps) => (
                <button
                  {...tProps}
                  type="button"
                  class="rail-collapse-btn"
                  aria-label={collapsed() ? "Expand sidebar" : "Collapse sidebar"}
                  onClick={toggleCollapsed}
                >
                  <PanelLeftIcon size={14} />
                </button>
              )}
            />
            <TooltipContent side="right">
              {collapsed() ? "Expand sidebar" : "Collapse sidebar"}
            </TooltipContent>
          </Tooltip>
        </div>

        {/* Command / Quick Jump trigger */}
        <div class="rail-search-wrap">
          <Show
            when={!collapsed()}
            fallback={
              <Tooltip delay={300}>
                <TooltipTrigger
                  render={(tProps) => (
                    <button
                      {...tProps}
                      type="button"
                      class="rail-search-icon-btn"
                      aria-label="Open command menu (⌘K)"
                      onClick={() => props.onOpenCommand()}
                    >
                      <SearchIcon size={14} />
                    </button>
                  )}
                />
                <TooltipContent side="right">
                  Command menu <span class="kbd">⌘K</span>
                </TooltipContent>
              </Tooltip>
            }
          >
            <button
              type="button"
              class="rail-search-btn"
              onClick={() => props.onOpenCommand()}
              aria-label="Open command menu"
            >
              <SearchIcon size={13} class="rail-search-icon" />
              <span class="rail-search-placeholder">Search or jump…</span>
              <span class="kbd">⌘K</span>
            </button>
          </Show>
        </div>

        {/* Navigation: @ui-sdk/solid/tree in expanded mode, crisp icon rail when collapsed */}
        <nav class="rail-nav" aria-label="Primary sections">
          <Show
            when={!collapsed()}
            fallback={
              <For each={navGroupsFor(props.user.superadmin === true)}>
                {(group) => (
                  <div class="rail-group">
                    <For each={group.items}>
                      {(item) => {
                        const isSectionActive = () => props.activePage === item.id;
                        const dot = () => props.pageDots?.[item.id] ?? null;
                        return (
                          <Tooltip delay={250}>
                            <TooltipTrigger
                              render={(tProps) => (
                                <button
                                  {...tProps}
                                  type="button"
                                  class={{
                                    "rail-item": true,
                                    "rail-item-collapsed": true,
                                    active: isSectionActive(),
                                  }}
                                  aria-label={item.label}
                                  aria-current={isSectionActive() ? "page" : undefined}
                                  onClick={() => {
                                    props.onNavigate(item.id);
                                    props.onCloseMobile();
                                  }}
                                >
                                  <PageIcon id={item.id} />
                                  <Show when={dot()}>
                                    {(d) => <span class={`rail-collapsed-dot ${d()}`} />}
                                  </Show>
                                </button>
                              )}
                            />
                            <TooltipContent side="right">{item.label}</TooltipContent>
                          </Tooltip>
                        );
                      }}
                    </For>
                  </div>
                )}
              </For>
            }
          >
            <For each={navGroupsFor(props.user.superadmin === true)}>
              {(group) => {
                const groupItemIds = group.items.map((i) => i.id);
                const groupExpanded = createMemo(() =>
                  normalizedExpanded().filter((id) =>
                    groupItemIds.includes(id.slice(4) as AdminPageId),
                  ),
                );
                const groupCurrent = createMemo(() => {
                  const cur = currentTreeValue();
                  if (!cur) return null;
                  if (cur.startsWith("nav:")) {
                    return groupItemIds.includes(cur.slice(4) as AdminPageId) ? cur : null;
                  }
                  if (cur.startsWith("sub:")) {
                    const pageId = cur.slice(4).split(":")[0] as AdminPageId;
                    return groupItemIds.includes(pageId) ? cur : null;
                  }
                  return null;
                });

                return (
                  <div class="rail-group">
                    <div class="rail-group-label">{group.label}</div>
                    <Tree
                      aria-label={group.label}
                      class="rail-tree"
                      mode="none"
                      current={groupCurrent()}
                      expanded={groupExpanded()}
                      onExpandedChange={(next) => handleGroupExpandedChange(groupItemIds, next)}
                      expandOnPress={false}
                      keepMounted
                      onAction={(val) => handleTreeAction(val)}
                    >
                      <For each={group.items}>
                        {(item) => {
                          const subItems = () => props.itemSubNav?.[item.id] ?? [];
                          const hasBranch = () => subItems().length > 0;
                          const isBranchExpanded = () =>
                            hasBranch() && groupExpanded().includes(`nav:${item.id}`);
                          const badge = () => props.pageBadges?.[item.id] ?? null;
                          const dot = () => props.pageDots?.[item.id] ?? null;
                          const isParentSection = () => props.activePage === item.id;

                          return (
                            <TreeItem
                              value={`nav:${item.id}`}
                              branch={hasBranch()}
                              label={item.label}
                              class={{ "rail-tree-item": true, "section-active": isParentSection() }}
                            >
                              <TreeItemLabel class="rail-tree-label rail-tree-branch-label">
                                <span class="rail-tree-left">
                                  <Show
                                    when={hasBranch()}
                                    fallback={<span class="rail-tree-spacer" aria-hidden="true" />}
                                  >
                                    <TreeItemIndicator class="rail-tree-indicator">
                                      <ChevronRightIcon size={11} />
                                    </TreeItemIndicator>
                                  </Show>
                                  <span class="rail-item-icon">
                                    <PageIcon id={item.id} />
                                  </span>
                                  <span class="rail-item-label">{item.label}</span>
                                </span>
                                <span class="rail-tree-right">
                                  <Show when={dot() && !isBranchExpanded()}>
                                    {(d) => <span class={`dot ${d()}`} />}
                                  </Show>
                                  <Show when={badge() && !isBranchExpanded()}>
                                    {(b) => <span class="rail-item-count">{b()}</span>}
                                  </Show>
                                </span>
                              </TreeItemLabel>

                              <Show when={hasBranch()}>
                                <TreeGroup class="rail-tree-group">
                                  <For each={subItems()}>
                                    {(sub) => (
                                      <TreeItem
                                        value={`sub:${item.id}:${sub.id}`}
                                        label={sub.label}
                                        class="rail-tree-subitem"
                                      >
                                        <TreeItemLabel
                                          class={{
                                            "rail-tree-label": true,
                                            "rail-tree-leaf-label": true,
                                            "rail-subitem-more": Boolean(sub.muted),
                                          }}
                                          title={sub.title ?? sub.label}
                                        >
                                          <span class="rail-tree-left">
                                            <Show when={sub.dotClass}>
                                              {(dc) => <span class={`dot ${dc()}`} />}
                                            </Show>
                                            <span class="rail-item-label">{sub.label}</span>
                                          </span>
                                          <Show when={sub.count}>
                                            {(c) => <span class="rail-item-count">{c()}</span>}
                                          </Show>
                                        </TreeItemLabel>
                                      </TreeItem>
                                    )}
                                  </For>
                                </TreeGroup>
                              </Show>
                            </TreeItem>
                          );
                        }}
                      </For>
                    </Tree>
                  </div>
                );
              }}
            </For>
          </Show>
        </nav>

        {/* Clean anchored account footer */}
        <div class="rail-footer">
          <Menu
            onAction={(val) => {
              if (val === "copy-uid") {
                void copyText(props.user.userId).then((ok) =>
                  props.onNotify(
                    ok ? "success" : "error",
                    ok ? "WorkOS user ID copied" : "Clipboard unavailable",
                  ),
                );
              } else if (val === "settings") {
                props.onNavigate("settings");
                props.onCloseMobile();
              } else if (val === "shortcuts") {
                props.onOpenShortcuts();
              } else if (val === "logout") {
                window.location.href = "/auth/logout";
              }
            }}
          >
            <MenuTrigger
              class={{ "account-btn": true, collapsed: collapsed() }}
              aria-label="Account menu"
            >
              <span class="account-avatar" aria-hidden="true">
                {initials()}
              </span>
              <Show when={!collapsed()}>
                <span class="account-meta">
                  <span class="account-name">
                    {props.user.name || props.user.email}
                  </span>
                  <Show when={props.user.name && props.user.email}>
                    <span class="account-email">{props.user.email}</span>
                  </Show>
                </span>
                <ChevronsUpDownIcon size={13} class="account-chevron" />
              </Show>
            </MenuTrigger>

            <MenuContent side="top" align="start" sideOffset={6}>
              <div class="menu-account-header">
                <div class="menu-account-name">{props.user.name ?? "Admin"}</div>
                <div class="menu-account-email">{props.user.email}</div>
              </div>
              <MenuItem value="settings">
                <MenuItemIcon>
                  <SettingsIcon size={13} />
                </MenuItemIcon>
                Admin settings
              </MenuItem>
              <MenuItem value="copy-uid">
                <MenuItemIcon>
                  <CopyIcon size={13} />
                </MenuItemIcon>
                Copy WorkOS ID
              </MenuItem>
              <MenuItem value="shortcuts">
                <MenuItemIcon>
                  <KeyboardIcon size={13} />
                </MenuItemIcon>
                Keyboard shortcuts
              </MenuItem>
              <MenuSeparator />
              <MenuItem value="logout">
                <MenuItemIcon>
                  <LogOutIcon size={13} />
                </MenuItemIcon>
                Sign out
              </MenuItem>
            </MenuContent>
          </Menu>
        </div>
      </aside>

      {/* Main Page Frame & Lifted Window Surface */}
      <main class="page-frame">
        <div class="page-surface">
          <Show when={props.banner}>{props.banner}</Show>
          {props.children}
        </div>
      </main>
    </div>
  );
}
