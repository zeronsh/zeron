import {
  Menu,
  MenuContent,
  MenuItem,
  MenuItemIcon,
  MenuSeparator,
  MenuTrigger,
} from "@ui-sdk/solid/menu";
import { Tooltip, TooltipContent, TooltipTrigger } from "@ui-sdk/solid/tooltip";
import type { JSX } from "@solidjs/web";
import { createMemo, createSignal, For, Show } from "solid-js";
import { copyText, isStagingOrLocalHost } from "../format";
import {
  AlertCircleIcon,
  ChevronsUpDownIcon,
  CopyIcon,
  KeyboardIcon,
  LogOutIcon,
  PanelLeftIcon,
  SearchIcon,
  ZeronMark,
} from "../icons";
import { ADMIN_NAV_GROUPS, type AdminPageId } from "../nav";
import type { AdminUser } from "../types";

export interface ShellSubNavItem {
  id: string;
  label: string;
  dotClass?: string;
  count?: string | null;
  active: boolean;
  onSelect: () => void;
}

interface AppShellProps {
  activePage: AdminPageId;
  onNavigate: (page: AdminPageId) => void;
  user: AdminUser;
  pageBadges?: Partial<Record<AdminPageId, string | null>>;
  subNav?: ShellSubNavItem[];
  mobileOpen: boolean;
  onCloseMobile: () => void;
  onOpenCommand: () => void;
  onOpenShortcuts: () => void;
  onNotify: (kind: "default" | "success" | "error", title: string, description?: string) => void;
  banner?: JSX.Element;
  children: JSX.Element;
}

const COLLAPSE_STORAGE_KEY = "zeron-admin-sidebar-collapsed";

function readInitialCollapsed(): boolean {
  try {
    return window.localStorage.getItem(COLLAPSE_STORAGE_KEY) === "1";
  } catch {
    return false;
  }
}

function PageIcon(props: { id: AdminPageId }) {
  switch (props.id) {
    case "errors":
      return <AlertCircleIcon size={15} />;
  }
}

export function AppShell(props: AppShellProps) {
  const envLabel = isStagingOrLocalHost();
  const [collapsed, setCollapsed] = createSignal(readInitialCollapsed());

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

        {/* Expandable navigation groups */}
        <nav class="rail-nav" aria-label="Primary sections">
          <For each={ADMIN_NAV_GROUPS}>
            {(group) => (
              <div class="rail-group">
                <Show when={!collapsed()}>
                  <div class="rail-group-label">{group.label}</div>
                </Show>

                <For each={group.items}>
                  {(item) => {
                    const isActive = () => props.activePage === item.id;
                    const badge = () => props.pageBadges?.[item.id] ?? null;

                    return (
                      <div class="rail-item-block">
                        <Show
                          when={collapsed()}
                          fallback={
                            <button
                              type="button"
                              class={{ "rail-item": true, active: isActive() }}
                              aria-current={isActive() ? "page" : undefined}
                              onClick={() => {
                                props.onNavigate(item.id);
                                props.onCloseMobile();
                              }}
                            >
                              <span class="rail-item-left">
                                <span class="rail-item-icon">
                                  <PageIcon id={item.id} />
                                </span>
                                <span class="rail-item-label">{item.label}</span>
                              </span>
                              <Show
                                when={
                                  badge() &&
                                  (!isActive() || !props.subNav || props.subNav.length === 0)
                                }
                              >
                                {(b) => <span class="rail-item-count">{b()}</span>}
                              </Show>
                            </button>
                          }
                        >
                          <Tooltip delay={250}>
                            <TooltipTrigger
                              render={(tProps) => (
                                <button
                                  {...tProps}
                                  type="button"
                                  class={{
                                    "rail-item": true,
                                    "rail-item-collapsed": true,
                                    active: isActive(),
                                  }}
                                  aria-label={item.label}
                                  aria-current={isActive() ? "page" : undefined}
                                  onClick={() => {
                                    props.onNavigate(item.id);
                                    props.onCloseMobile();
                                  }}
                                >
                                  <PageIcon id={item.id} />
                                </button>
                              )}
                            />
                            <TooltipContent side="right">{item.label}</TooltipContent>
                          </Tooltip>
                        </Show>

                        {/* Contextual sub-views nested under active page */}
                        <Show
                          when={
                            !collapsed() &&
                            isActive() &&
                            props.subNav &&
                            props.subNav.length > 0
                          }
                        >
                          <div class="rail-subnav" role="group" aria-label={`${item.label} views`}>
                            <For each={props.subNav ?? []}>
                              {(sub) => (
                                <button
                                  type="button"
                                  class={{ "rail-subitem": true, active: sub.active }}
                                  onClick={() => {
                                    sub.onSelect();
                                    props.onCloseMobile();
                                  }}
                                >
                                  <span class="rail-item-left">
                                    <Show when={sub.dotClass}>
                                      {(dc) => <span class={`dot ${dc()}`} />}
                                    </Show>
                                    <span class="rail-item-label">{sub.label}</span>
                                  </span>
                                  <Show when={sub.count}>
                                    {(c) => <span class="rail-item-count">{c()}</span>}
                                  </Show>
                                </button>
                              )}
                            </For>
                          </div>
                        </Show>
                      </div>
                    );
                  }}
                </For>
              </div>
            )}
          </For>
        </nav>

        {/* Clean anchored account footer — no double borders, no cramped kbd box */}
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
