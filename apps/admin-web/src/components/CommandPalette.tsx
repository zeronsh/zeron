import {
  Command,
  CommandEmpty,
  CommandGroup,
  CommandGroupLabel,
  CommandInput,
  CommandItem,
  CommandItemIcon,
  CommandItemText,
  CommandList,
  CommandSeparator,
  CommandShortcut,
} from "@ui-sdk/solid/command";
import {
  Dialog,
  DialogBackdrop,
  DialogContent,
  DialogTitle,
} from "@ui-sdk/solid/dialog";
import { For, Show } from "solid-js";
import {
  AlertCircleIcon,
  CheckIcon,
  CopyIcon,
  FileTextIcon,
  FilterIcon,
  GitPullRequestIcon,
  KeyboardIcon,
  LinkIcon,
  LogOutIcon,
  RefreshIcon,
  RotateCcwIcon,
  SearchIcon,
  SettingsIcon,
  SlashCircleIcon,
  SparklesIcon,
  UsersIcon,
} from "../icons";
import { navGroupsFor, type AdminPageId } from "../nav";
import type { AdminPageSummary, ErrorIssue, IssueStatusFilter, TimeRange } from "../types";

interface CommandPaletteProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  selectedIssue: ErrorIssue | null;
  sources: string[];
  recentPages: AdminPageSummary[];
  onNavigate: (page: AdminPageId) => void;
  onOpenSettingsTab?: (tab: "general" | "reviewer" | "connections" | "access") => void;
  onOpenPage: (slug: string) => void;
  onSetStatus: (status: IssueStatusFilter) => void;
  onSetRange: (range: TimeRange) => void;
  onFilterSource: (source: string) => void;
  onClearFilters: () => void;
  onResolveSelected: () => void;
  onIgnoreSelected: () => void;
  onCopySelectedLink: () => void;
  onCopySelectedStack: () => void;
  onRefresh: () => void;
  onFocusSearch: () => void;
  onOpenShortcuts: () => void;
  superadmin: boolean;
}

const TIME_RANGES: { value: TimeRange; label: string }[] = [
  { value: "1h", label: "Last 1 hour" },
  { value: "24h", label: "Last 24 hours" },
  { value: "7d", label: "Last 7 days" },
  { value: "30d", label: "Last 30 days" },
  { value: "all", label: "All time" },
];

export function CommandPalette(props: CommandPaletteProps) {
  const navItems = () => navGroupsFor(props.superadmin).flatMap((g) => g.items);

  const handleAction = (value: string) => {
    props.onOpenChange(false);

    if (value.startsWith("page:")) {
      props.onNavigate(value.slice(5) as AdminPageId);
      return;
    }
    if (value.startsWith("settings:")) {
      const tab = value.slice(9) as "general" | "reviewer" | "connections" | "access";
      props.onOpenSettingsTab?.(tab);
      return;
    }
    if (value.startsWith("zpage:")) {
      props.onOpenPage(value.slice(6));
      return;
    }
    if (value.startsWith("status:")) {
      props.onSetStatus(value.slice(7) as IssueStatusFilter);
      return;
    }
    if (value.startsWith("range:")) {
      props.onSetRange(value.slice(6) as TimeRange);
      return;
    }
    if (value.startsWith("source:")) {
      props.onFilterSource(value.slice(7));
      return;
    }

    switch (value) {
      case "issue:resolve":
        props.onResolveSelected();
        break;
      case "issue:ignore":
        props.onIgnoreSelected();
        break;
      case "issue:copy-link":
        props.onCopySelectedLink();
        break;
      case "issue:copy-stack":
        props.onCopySelectedStack();
        break;
      case "nav:refresh":
        props.onRefresh();
        break;
      case "nav:search":
        props.onFocusSearch();
        break;
      case "nav:clear":
        props.onClearFilters();
        break;
      case "nav:shortcuts":
        props.onOpenShortcuts();
        break;
      case "auth:logout":
        window.location.href = "/auth/logout";
        break;
    }
  };

  return (
    <Dialog open={props.open} onOpenChange={(next) => props.onOpenChange(next)}>
      <DialogBackdrop />
      <DialogContent class="cmd-dialog">
        <DialogTitle class="sr-only">Command menu</DialogTitle>
        <Command onAction={handleAction}>
          <div class="cmd-input-row">
            <SearchIcon size={14} class="cmd-search-icon" />
            <CommandInput
              aria-label="Search commands"
              placeholder="Jump to a page, filter errors, or run an action…"
            />
            <span class="kbd">esc</span>
          </div>

          <CommandList>
            <CommandEmpty>No matching commands.</CommandEmpty>

            <Show when={props.selectedIssue}>
              {(issue) => (
                <>
                  <CommandGroup>
                    <CommandGroupLabel>Selected issue</CommandGroupLabel>
                    <CommandItem
                      value="issue:resolve"
                      keywords={["close", "reopen", "fix", "done"]}
                    >
                      <CommandItemIcon>
                        <Show
                          when={issue().status === "resolved"}
                          fallback={<CheckIcon size={13} />}
                        >
                          <RotateCcwIcon size={13} />
                        </Show>
                      </CommandItemIcon>
                      <CommandItemText>
                        {issue().status === "resolved"
                          ? "Reopen selected issue"
                          : "Resolve selected issue"}
                      </CommandItemText>
                      <CommandShortcut>e</CommandShortcut>
                    </CommandItem>
                    <CommandItem
                      value="issue:ignore"
                      keywords={["mute", "suppress", "silence"]}
                    >
                      <CommandItemIcon>
                        <SlashCircleIcon size={13} />
                      </CommandItemIcon>
                      <CommandItemText>
                        {issue().status === "ignored"
                          ? "Unignore selected issue"
                          : "Ignore selected issue"}
                      </CommandItemText>
                      <CommandShortcut>i</CommandShortcut>
                    </CommandItem>
                    <CommandItem value="issue:copy-stack" keywords={["backtrace", "trace"]}>
                      <CommandItemIcon>
                        <CopyIcon size={13} />
                      </CommandItemIcon>
                      <CommandItemText>Copy stack trace</CommandItemText>
                    </CommandItem>
                    <CommandItem value="issue:copy-link" keywords={["url", "share"]}>
                      <CommandItemIcon>
                        <LinkIcon size={13} />
                      </CommandItemIcon>
                      <CommandItemText>Copy issue permalink</CommandItemText>
                    </CommandItem>
                  </CommandGroup>
                  <CommandSeparator />
                </>
              )}
            </Show>

            <CommandGroup>
              <CommandGroupLabel>Sections</CommandGroupLabel>
              <For each={navItems()}>
                {(item) => (
                  <CommandItem value={`page:${item.id}`} keywords={item.keywords}>
                    <CommandItemIcon>
                      {item.id === "pages" ? (
                        <FileTextIcon size={13} />
                      ) : item.id === "prs" ? (
                        <GitPullRequestIcon size={13} />
                      ) : item.id === "contributors" ? (
                        <UsersIcon size={13} />
                      ) : item.id === "settings" ? (
                        <SettingsIcon size={13} />
                      ) : (
                        <AlertCircleIcon size={13} />
                      )}
                    </CommandItemIcon>
                    <CommandItemText>{`Go to ${item.label}`}</CommandItemText>
                  </CommandItem>
                )}
              </For>
              <CommandItem
                value="settings:connections"
                keywords={["chatgpt", "openai", "oauth", "github", "login", "api key", "boat"]}
              >
                <CommandItemIcon>
                  <SparklesIcon size={13} />
                </CommandItemIcon>
                <CommandItemText>Settings → Connections (ChatGPT &amp; GitHub)</CommandItemText>
              </CommandItem>
              <CommandItem
                value="settings:reviewer"
                keywords={["model", "codex", "reasoning", "boat", "vm", "harness"]}
              >
                <CommandItemIcon>
                  <SettingsIcon size={13} />
                </CommandItemIcon>
                <CommandItemText>Settings → Reviewer &amp; Boat VM</CommandItemText>
              </CommandItem>
            </CommandGroup>

            <Show when={props.recentPages.length > 0}>
              <>
                <CommandSeparator />
                <CommandGroup>
                  <CommandGroupLabel>Recent pages</CommandGroupLabel>
                  <For each={props.recentPages}>
                    {(p) => (
                      <CommandItem
                        value={`zpage:${p.slug}`}
                        keywords={[p.slug, p.createdBy.email, p.visibility]}
                      >
                        <CommandItemIcon>
                          <FileTextIcon size={13} />
                        </CommandItemIcon>
                        <CommandItemText>{p.title}</CommandItemText>
                      </CommandItem>
                    )}
                  </For>
                </CommandGroup>
              </>
            </Show>

            <CommandSeparator />

            <CommandGroup>
              <CommandGroupLabel>Error views</CommandGroupLabel>
              <CommandItem value="status:open" keywords={["triage", "unresolved"]}>
                <CommandItemIcon>
                  <FilterIcon size={13} />
                </CommandItemIcon>
                <CommandItemText>Open issues</CommandItemText>
              </CommandItem>
              <CommandItem value="status:resolved" keywords={["fixed", "closed"]}>
                <CommandItemIcon>
                  <CheckIcon size={13} />
                </CommandItemIcon>
                <CommandItemText>Resolved issues</CommandItemText>
              </CommandItem>
              <CommandItem value="status:ignored" keywords={["muted"]}>
                <CommandItemIcon>
                  <SlashCircleIcon size={13} />
                </CommandItemIcon>
                <CommandItemText>Ignored issues</CommandItemText>
              </CommandItem>
              <CommandItem value="status:all" keywords={["everything"]}>
                <CommandItemIcon>
                  <FilterIcon size={13} />
                </CommandItemIcon>
                <CommandItemText>All issues</CommandItemText>
              </CommandItem>
              <CommandItem value="nav:clear" keywords={["reset", "filters"]}>
                <CommandItemIcon>
                  <RotateCcwIcon size={13} />
                </CommandItemIcon>
                <CommandItemText>Reset all filters</CommandItemText>
              </CommandItem>
            </CommandGroup>

            <CommandSeparator />

            <CommandGroup>
              <CommandGroupLabel>Time window</CommandGroupLabel>
              <For each={TIME_RANGES}>
                {(r) => (
                  <CommandItem value={`range:${r.value}`} keywords={["time", "window", r.value]}>
                    <CommandItemText>{r.label}</CommandItemText>
                  </CommandItem>
                )}
              </For>
            </CommandGroup>

            <Show when={props.sources.length > 0}>
              <CommandSeparator />
              <CommandGroup>
                <CommandGroupLabel>Filter by source</CommandGroupLabel>
                <For each={props.sources}>
                  {(src) => (
                    <CommandItem value={`source:${src}`} keywords={["source", src]}>
                      <CommandItemIcon>
                        <FilterIcon size={13} />
                      </CommandItemIcon>
                      <CommandItemText>{src}</CommandItemText>
                    </CommandItem>
                  )}
                </For>
              </CommandGroup>
            </Show>

            <CommandSeparator />

            <CommandGroup>
              <CommandGroupLabel>System</CommandGroupLabel>
              <CommandItem value="nav:refresh" keywords={["reload", "sync"]}>
                <CommandItemIcon>
                  <RefreshIcon size={13} />
                </CommandItemIcon>
                <CommandItemText>Refresh data</CommandItemText>
                <CommandShortcut>r</CommandShortcut>
              </CommandItem>
              <CommandItem value="nav:search" keywords={["find", "query", "fts"]}>
                <CommandItemIcon>
                  <SearchIcon size={13} />
                </CommandItemIcon>
                <CommandItemText>Focus search input</CommandItemText>
                <CommandShortcut>/</CommandShortcut>
              </CommandItem>
              <CommandItem value="nav:shortcuts" keywords={["keys", "hotkeys", "help"]}>
                <CommandItemIcon>
                  <KeyboardIcon size={13} />
                </CommandItemIcon>
                <CommandItemText>Keyboard shortcuts</CommandItemText>
                <CommandShortcut>?</CommandShortcut>
              </CommandItem>
              <CommandItem value="auth:logout" keywords={["sign out", "account"]}>
                <CommandItemIcon>
                  <LogOutIcon size={13} />
                </CommandItemIcon>
                <CommandItemText>Sign out</CommandItemText>
              </CommandItem>
            </CommandGroup>
          </CommandList>

          <div class="cmd-footer" aria-hidden="true">
            <span class="cmd-footer-hint">
              <span class="kbd">↑</span>
              <span class="kbd">↓</span>
              <span>Navigate</span>
            </span>
            <span class="cmd-footer-hint">
              <span class="kbd">↵</span>
              <span>Run</span>
            </span>
            <span class="cmd-footer-hint">
              <span class="kbd">esc</span>
              <span>Close</span>
            </span>
          </div>
        </Command>
      </DialogContent>
    </Dialog>
  );
}
