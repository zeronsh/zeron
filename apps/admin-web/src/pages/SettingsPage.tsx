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
import { createEffect, createMemo, createSignal, For, onCleanup, onSettled, Show } from "solid-js";
import {
  disconnectAdminGithub,
  fetchAdminSettings,
  fetchBotAppRepos,
  patchAdminSettings,
  pollAdminGithubDevice,
  saveAdminGithubPat,
  setDefaultAdminGithub,
  startAdminGithubDevice,
} from "../api";
import { ChatGptConnectionPanel } from "../components/ChatGptConnectionPanel";
import { SwitchControl } from "../components/SwitchControl";
import { copyText, formatRelativeTime } from "../format";
import {
  CheckCircleIcon,
  CheckIcon,
  ChevronDownIcon,
  CopyIcon,
  CpuIcon,
  ExternalLinkIcon,
  GitHubIcon,
  KeyIcon,
  MenuIcon,
  PlusIcon,
  RefreshIcon,
  ShieldIcon,
  StarIcon,
  TrashIcon,
} from "../icons";
import type { SettingsTabId } from "../nav";
import type {
  AdminEnvironmentInfo,
  AdminGithubAccountItem,
  AdminGithubConnectionStatus,
  AdminSettings,
  BoatMachineClass,
  BotAppReposResponse,
  ChatGptConnectionStatus,
  ReasoningEffort,
  ReviewDepth,
  ReviewModelOption,
} from "../types";

interface SettingsPageProps {
  activeTab: SettingsTabId;
  onSelectTab: (tab: SettingsTabId) => void;
  onConnectionsUpdated?: (conns: {
    chatgpt: ChatGptConnectionStatus;
    github: AdminGithubConnectionStatus;
  }) => void;
  onOpenMobileNav: () => void;
  onNotify: (kind: "default" | "success" | "error", title: string, description?: string) => void;
}

export const FALLBACK_REVIEW_MODELS: readonly ReviewModelOption[] = [
  {
    id: "gpt-6.3-astra",
    label: "GPT-6.3-Astra",
    description: "Our most capable model for complex coding and professional work.",
    defaultEffort: "high",
    efforts: ["low", "medium", "high", "xhigh", "max", "ultra"],
  },
  {
    id: "gpt-6.2-sol",
    label: "GPT-6.2-Sol",
    description: "Fast, go-to model for coding and everyday work.",
    defaultEffort: "high",
    efforts: ["low", "medium", "high", "xhigh", "max", "ultra"],
    isDefault: true,
  },
  {
    id: "gpt-6.2-astra",
    label: "GPT-6.2-Astra",
    description: "Our most capable model for complex coding and professional work.",
    defaultEffort: "high",
    efforts: ["low", "medium", "high", "xhigh", "max", "ultra"],
  },
  {
    id: "gpt-6.1-terra",
    label: "GPT-6.1 Terra",
    description: "Efficient model that excels at visual understanding and computer use.",
    defaultEffort: "high",
    efforts: ["low", "medium", "high", "xhigh", "max", "ultra"],
  },
  {
    id: "gpt-6.1-sol",
    label: "GPT-6.1-Sol",
    description: "Previous generation model for coding and everyday work.",
    defaultEffort: "high",
    efforts: ["low", "medium", "high", "xhigh", "max", "ultra"],
  },
  {
    id: "gpt-6-astra",
    label: "GPT-6-Astra",
    description: "Previous generation model for complex coding and professional work.",
    defaultEffort: "high",
    efforts: ["low", "medium", "high", "xhigh", "max", "ultra"],
  },
  {
    id: "gpt-6-sol",
    label: "GPT-6-Sol",
    description: "Legacy model for coding and everyday work.",
    defaultEffort: "high",
    efforts: ["low", "medium", "high", "xhigh", "max", "ultra"],
  },
  {
    id: "gpt-6-luna",
    label: "GPT-6-Luna",
    description: "Fast and affordable model for easier tasks.",
    defaultEffort: "medium",
    efforts: ["low", "medium", "high", "xhigh", "max"],
  },
  {
    id: "gpt-5.6-luna",
    label: "GPT-5.6-Luna",
    description: "Legacy fast model for simpler tasks.",
    defaultEffort: "medium",
    efforts: ["low", "medium", "high", "xhigh", "max"],
  },
];

const EFFORT_LABELS: Record<ReasoningEffort, string> = {
  low: "Low",
  medium: "Medium",
  high: "High",
  xhigh: "X-High",
  max: "Max",
  ultra: "Ultra",
};

const MCP_TOOLS_SUMMARY = [
  "list_pull_requests",
  "sync_pull_requests",
  "get_pull_request",
  "trigger_pr_review",
  "get_pr_review",
  "list_pr_reviews",
  "post_pr_comment",
  "submit_pr_review",
  "list_pr_contributors",
  "get_pr_contributor",
  "get_admin_settings",
  "update_admin_settings",
  "get_error_stats",
  "list_error_issues",
  "publish_page",
  "list_pages",
];

export function SettingsPage(props: SettingsPageProps) {
  const [loading, setLoading] = createSignal(true);
  const [saving, setSaving] = createSignal(false);
  const [serverSettings, setServerSettings] = createSignal<AdminSettings | null>(null);
  const [draft, setDraft] = createSignal<AdminSettings | null>(null);
  const [modelCatalog, setModelCatalog] = createSignal<ReviewModelOption[]>([
    ...FALLBACK_REVIEW_MODELS,
  ]);
  const [showCustomModel, setShowCustomModel] = createSignal(false);
  const [envInfo, setEnvInfo] = createSignal<AdminEnvironmentInfo | null>(null);
  const [chatgpt, setChatgpt] = createSignal<ChatGptConnectionStatus | null>(null);
  const [github, setGithub] = createSignal<AdminGithubConnectionStatus | null>(null);

  // Zeron Bot repos
  const [botRepos, setBotRepos] = createSignal<BotAppReposResponse | null>(null);
  const [reposLoading, setReposLoading] = createSignal(false);
  const [customRepoInput, setCustomRepoInput] = createSignal("");

  // Personal GitHub Device Flow & PAT state (supports multiple accounts)
  const [ghDeviceFlow, setGhDeviceFlow] = createSignal<{
    flowToken: string;
    userCode: string;
    verificationUri: string;
    intervalSecs: number;
  } | null>(null);
  const [ghStarting, setGhStarting] = createSignal(false);
  const [ghPolling, setGhPolling] = createSignal(false);
  const [showPatForm, setShowPatForm] = createSignal(false);
  const [patDraft, setPatDraft] = createSignal("");
  const [savingPat, setSavingPat] = createSignal(false);
  const [disconnectingGhLogin, setDisconnectingGhLogin] = createSignal<string | null>(null);
  const [settingDefaultGhLogin, setSettingDefaultGhLogin] = createSignal<string | null>(null);
  let ghTimer: ReturnType<typeof setTimeout> | undefined;

  const stopGhPolling = () => {
    if (ghTimer) {
      clearTimeout(ghTimer);
      ghTimer = undefined;
    }
    setGhPolling(false);
  };

  onCleanup(stopGhPolling);

  const loadAll = async () => {
    setLoading(true);
    try {
      const res = await fetchAdminSettings();
      setServerSettings(res.settings);
      setDraft({ ...res.settings, syncedRepos: [...res.settings.syncedRepos] });
      if (res.models && res.models.length > 0) {
        setModelCatalog(res.models);
      }
      setEnvInfo(res.environment);
      setChatgpt(res.connections.chatgpt);
      setGithub(res.connections.github);
      props.onConnectionsUpdated?.(res.connections);
    } catch (err) {
      props.onNotify(
        "error",
        "Could not load settings",
        err instanceof Error ? err.message : String(err),
      );
    } finally {
      setLoading(false);
    }
  };

  const loadBotRepos = async () => {
    setReposLoading(true);
    try {
      const res = await fetchBotAppRepos();
      setBotRepos(res);
    } catch {
      // Non-fatal: manual repo input still works
    } finally {
      setReposLoading(false);
    }
  };

  onSettled(() => {
    void loadAll();
    void loadBotRepos();
  });

  const isDirty = createMemo(() => {
    const s = serverSettings();
    const d = draft();
    if (!s || !d) return false;
    return (
      JSON.stringify(s.syncedRepos) !== JSON.stringify(d.syncedRepos) ||
      s.autoSyncEnabled !== d.autoSyncEnabled ||
      s.defaultModel !== d.defaultModel ||
      s.defaultReasoningEffort !== d.defaultReasoningEffort ||
      s.reviewDepth !== d.reviewDepth ||
      s.enableSpecialists !== d.enableSpecialists ||
      s.enableBoatVm !== d.enableBoatVm ||
      s.boatMachine !== d.boatMachine ||
      s.autoPostReviews !== d.autoPostReviews ||
      s.customInstructions !== d.customInstructions
    );
  });

  const updateDraft = (patch: Partial<AdminSettings>) => {
    setDraft((prev) => (prev ? { ...prev, ...patch } : prev));
  };

  const selectedModelMeta = createMemo(() => {
    const cur = draft()?.defaultModel ?? "";
    return modelCatalog().find((m) => m.id === cur) ?? null;
  });

  const availableEfforts = createMemo<ReasoningEffort[]>(() => {
    const meta = selectedModelMeta();
    const list = Array.isArray(meta?.efforts) ? meta.efforts : [];
    return list.length > 0 ? list : ["low", "medium", "high", "xhigh", "max", "ultra"];
  });

  const modelSelectItems = createMemo(() => {
    const list = modelCatalog();
    const cur = draft()?.defaultModel ?? "";
    const items = list.map((m) => ({ value: m.id, label: m.label }));
    if (cur && !list.some((m) => m.id === cur)) {
      items.unshift({ value: cur, label: `${cur} (legacy / custom)` });
    }
    return items;
  });

  const handleSelectModel = (modelId: string) => {
    const meta = modelCatalog().find((m) => m.id === modelId);
    const curEffort = draft()?.defaultReasoningEffort ?? "high";
    const supported = Array.isArray(meta?.efforts) ? meta.efforts : [];
    const nextEffort =
      meta && supported.length > 0 && !supported.includes(curEffort)
        ? (meta.defaultEffort ?? "high")
        : curEffort;
    updateDraft({ defaultModel: modelId, defaultReasoningEffort: nextEffort });
  };

  const toggleRepo = (fullName: string) => {
    const cur = draft()?.syncedRepos ?? [];
    const target = fullName.toLowerCase();
    if (cur.some((r) => r.toLowerCase() === target)) {
      updateDraft({ syncedRepos: cur.filter((r) => r.toLowerCase() !== target) });
    } else {
      updateDraft({ syncedRepos: [...cur, fullName] });
    }
  };

  const handleAddCustomRepo = (e: Event) => {
    e.preventDefault();
    const val = customRepoInput().trim();
    if (!/^[A-Za-z0-9](?:[A-Za-z0-9-]{0,38})\/[A-Za-z0-9._-]{1,100}$/.test(val)) {
      props.onNotify("error", "Invalid repository name", "Use owner/repo format, e.g. zeronsh/zeron or your-user/repo");
      return;
    }
    if (!val.toLowerCase().startsWith("zeronsh/") && !github()?.connected) {
      props.onNotify(
        "error",
        "Connect GitHub to verify ownership",
        "Connect your personal GitHub account under Settings → Connections before adding repositories outside zeronsh.",
      );
      return;
    }
    const cur = draft()?.syncedRepos ?? [];
    if (!cur.some((r) => r.toLowerCase() === val.toLowerCase())) {
      updateDraft({ syncedRepos: [...cur, val] });
    }
    setCustomRepoInput("");
  };

  const buildChangedSettingsPatch = (s: AdminSettings, d: AdminSettings): Partial<AdminSettings> => {
    const patch: Partial<AdminSettings> = {};
    const reposChanged =
      s.syncedRepos.length !== d.syncedRepos.length ||
      s.syncedRepos.some((repo, idx) => repo !== d.syncedRepos[idx]);
    if (reposChanged) patch.syncedRepos = d.syncedRepos;
    if (s.autoSyncEnabled !== d.autoSyncEnabled) patch.autoSyncEnabled = d.autoSyncEnabled;
    if (s.defaultModel !== d.defaultModel) patch.defaultModel = d.defaultModel;
    if (s.defaultReasoningEffort !== d.defaultReasoningEffort) {
      patch.defaultReasoningEffort = d.defaultReasoningEffort;
    }
    if (s.reviewDepth !== d.reviewDepth) patch.reviewDepth = d.reviewDepth;
    if (s.enableSpecialists !== d.enableSpecialists) patch.enableSpecialists = d.enableSpecialists;
    if (s.enableBoatVm !== d.enableBoatVm) patch.enableBoatVm = d.enableBoatVm;
    if (s.boatMachine !== d.boatMachine) patch.boatMachine = d.boatMachine;
    if (s.autoPostReviews !== d.autoPostReviews) patch.autoPostReviews = d.autoPostReviews;
    if (s.customInstructions !== d.customInstructions) patch.customInstructions = d.customInstructions;
    return patch;
  };

  const handleSave = async () => {
    const d = draft();
    const s = serverSettings();
    if (!d || !s) return;
    const patch = buildChangedSettingsPatch(s, d);
    if (Object.keys(patch).length === 0) return;
    setSaving(true);
    try {
      const updated = await patchAdminSettings(patch);
      setServerSettings(updated);
      setDraft({ ...updated, syncedRepos: [...updated.syncedRepos] });
      props.onNotify("success", "Admin settings saved");
    } catch (err) {
      props.onNotify(
        "error",
        "Failed to save settings",
        err instanceof Error ? err.message : String(err),
      );
    } finally {
      setSaving(false);
    }
  };

  const handleChatGptChange = (next: ChatGptConnectionStatus) => {
    setChatgpt(next);
    if (github()) {
      props.onConnectionsUpdated?.({ chatgpt: next, github: github()! });
    }
  };

  const connectedGithubAccounts = createMemo<AdminGithubAccountItem[]>(() => {
    const gh = github();
    if (!gh) return [];
    if (gh.accounts && gh.accounts.length > 0) return gh.accounts;
    if (gh.connected && gh.login) {
      return [
        {
          login: gh.login,
          avatarUrl: gh.avatarUrl,
          kind: gh.kind ?? "pat",
          status: gh.status === "disconnected" ? "connected" : gh.status,
          isDefault: true,
          expiresAt: gh.expiresAt,
          updatedAt: gh.updatedAt,
          lastError: gh.lastError,
        },
      ];
    }
    return [];
  });

  // GitHub Device Flow polling
  const scheduleGhPoll = (flow: {
    flowToken: string;
    userCode: string;
    verificationUri: string;
    intervalSecs: number;
  }) => {
    stopGhPolling();
    setGhPolling(true);
    const delayMs = Math.max(4, flow.intervalSecs) * 1000;
    ghTimer = setTimeout(async () => {
      try {
        const res = await pollAdminGithubDevice(flow.flowToken);
        if (res.state === "connected" && res.connection) {
          stopGhPolling();
          setGhDeviceFlow(null);
          setGithub(res.connection);
          if (chatgpt()) {
            props.onConnectionsUpdated?.({ chatgpt: chatgpt()!, github: res.connection });
          }
          void loadBotRepos();
          const connectedLogin = res.addedLogin ?? res.connection.login;
          props.onNotify(
            "success",
            "GitHub account connected",
            connectedLogin ? `Connected @${connectedLogin}` : undefined,
          );
          return;
        }
        if (res.state === "expired" || res.state === "denied" || res.state === "failed") {
          stopGhPolling();
          setGhDeviceFlow(null);
          props.onNotify(
            "error",
            res.state === "expired" ? "Device code expired" : "GitHub authorization failed",
            res.error,
          );
          return;
        }
        if (ghDeviceFlow()) {
          scheduleGhPoll({
            ...flow,
            intervalSecs: res.intervalSecs ?? flow.intervalSecs,
          });
        }
      } catch (err) {
        stopGhPolling();
        props.onNotify(
          "error",
          "GitHub polling failed",
          err instanceof Error ? err.message : String(err),
        );
      }
    }, delayMs);
  };

  const handleStartGhDevice = async () => {
    setGhStarting(true);
    try {
      const flow = await startAdminGithubDevice();
      setGhDeviceFlow(flow);
      void copyText(flow.userCode);
      scheduleGhPoll(flow);
      props.onNotify(
        "default",
        "GitHub device code ready",
        `Code ${flow.userCode} copied. Authorize at github.com/login/device.`,
      );
    } catch (err) {
      props.onNotify(
        "error",
        "Could not start GitHub Device Flow",
        err instanceof Error ? err.message : String(err),
      );
    } finally {
      setGhStarting(false);
    }
  };

  const handleSavePat = async (e: Event) => {
    e.preventDefault();
    const token = patDraft().trim();
    if (!token) return;
    setSavingPat(true);
    try {
      const { connection: conn, addedLogin } = await saveAdminGithubPat(token);
      setGithub(conn);
      if (chatgpt()) {
        props.onConnectionsUpdated?.({ chatgpt: chatgpt()!, github: conn });
      }
      setPatDraft("");
      setShowPatForm(false);
      void loadBotRepos();
      const login = addedLogin ?? conn.login;
      props.onNotify(
        "success",
        "GitHub account connected",
        login ? `Connected @${login}` : undefined,
      );
    } catch (err) {
      props.onNotify(
        "error",
        "Invalid GitHub token",
        err instanceof Error ? err.message : String(err),
      );
    } finally {
      setSavingPat(false);
    }
  };

  const handleSetDefaultGh = async (login: string) => {
    setSettingDefaultGhLogin(login);
    try {
      const conn = await setDefaultAdminGithub(login);
      setGithub(conn);
      if (chatgpt()) {
        props.onConnectionsUpdated?.({ chatgpt: chatgpt()!, github: conn });
      }
      props.onNotify("success", `@${login} set as default GitHub account`);
    } catch (err) {
      props.onNotify(
        "error",
        "Could not change default account",
        err instanceof Error ? err.message : String(err),
      );
    } finally {
      setSettingDefaultGhLogin(null);
    }
  };

  const handleDisconnectGh = async (login?: string) => {
    setDisconnectingGhLogin(login ?? "__all__");
    try {
      const conn = await disconnectAdminGithub(login);
      setGithub(conn);
      if (chatgpt()) {
        props.onConnectionsUpdated?.({ chatgpt: chatgpt()!, github: conn });
      }
      void loadBotRepos();
      props.onNotify("success", login ? `Disconnected @${login}` : "GitHub disconnected");
    } catch (err) {
      props.onNotify(
        "error",
        "Could not disconnect GitHub",
        err instanceof Error ? err.message : String(err),
      );
    } finally {
      setDisconnectingGhLogin(null);
    }
  };

  // Stop polling if user navigates away from Connections tab
  createEffect(
    () => props.activeTab,
    (tab) => {
      if (tab !== "connections" && !ghDeviceFlow()) {
        stopGhPolling();
      }
    },
  );

  const tabTitle = () => {
    switch (props.activeTab) {
      case "general":
        return "General & Sync";
      case "reviewer":
        return "Reviewer & Boat VM";
      case "connections":
        return "Connections";
      case "access":
        return "Access & MCP";
    }
  };

  const mcpConfigSnippet = createMemo(() => {
    const url = envInfo()?.mcpUrl ?? "https://admin.zeron.sh/mcp";
    return JSON.stringify(
      {
        mcpServers: {
          zeron_admin: {
            url,
          },
        },
      },
      null,
      2,
    );
  });

  return (
    <div class="page-view settings-view">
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
            <h1 class="page-title">Settings</h1>
            <span class="page-crumb-sep" aria-hidden="true">/</span>
            <span class="page-crumb-sub">{tabTitle()}</span>
          </div>
        </div>

        <div class="page-header-right">
          <Show when={isDirty()}>
            <button
              type="button"
              class="btn btn-ghost"
              disabled={saving()}
              onClick={() => {
                const s = serverSettings();
                if (s) setDraft({ ...s, syncedRepos: [...s.syncedRepos] });
              }}
            >
              Discard
            </button>
            <button
              type="button"
              class="btn btn-primary"
              disabled={saving()}
              onClick={() => void handleSave()}
            >
              {saving() ? "Saving…" : "Save changes"}
            </button>
          </Show>

          <Tooltip delay={350}>
            <TooltipTrigger
              render={(tProps) => (
                <button
                  {...tProps}
                  type="button"
                  class="btn btn-ghost btn-icon"
                  aria-label="Refresh settings"
                  onClick={() => {
                    void loadAll();
                    void loadBotRepos();
                  }}
                >
                  <RefreshIcon size={14} class={loading() ? "spin" : undefined} />
                </button>
              )}
            />
            <TooltipContent side="bottom">Refresh</TooltipContent>
          </Tooltip>
        </div>
      </header>

      {/* Sub-navigation tab bar */}
      <div class="settings-tabs-bar">
        <SegmentedControl
          class="seg-sans"
          value={props.activeTab}
          onValueChange={(v) => {
            if (v) props.onSelectTab(v as SettingsTabId);
          }}
        >
          <SegmentedControlIndicator />
          <SegmentedControlItem value="general">General &amp; Sync</SegmentedControlItem>
          <SegmentedControlItem value="reviewer">Reviewer &amp; Boat VM</SegmentedControlItem>
          <SegmentedControlItem value="connections">Connections</SegmentedControlItem>
          <SegmentedControlItem value="access">Access &amp; MCP</SegmentedControlItem>
        </SegmentedControl>
      </div>

      <div class="settings-scroll">
        <div class="settings-container">
          <Show
            when={!loading() && draft()}
            fallback={<div class="empty-state">Loading settings…</div>}
          >
            {(d) => (
              <>
                {/* TAB 1: General & Sync */}
                <Show when={props.activeTab === "general"}>
                  <section class="settings-section">
                    <div class="settings-section-head">
                      <div>
                        <h3 class="settings-section-title">Synced Repositories</h3>
                        <p class="settings-section-desc">
                          Sync first-party <code>zeronsh</code> repositories or external
                          repositories verified via your connected GitHub account. Other
                          customers&apos; Zeron Bot installations are never enumerated.
                        </p>
                      </div>
                      <Show when={botRepos()?.configured}>
                        <span class="status-pill status-pill-success">
                          <span class="status-pill-dot" />
                          {botRepos()?.slug ?? "zeronsh"} app connected
                        </span>
                      </Show>
                    </div>

                    <div class="settings-card stack-md">
                      <div class="repo-chips">
                        <For each={d().syncedRepos}>
                          {(repo) => (
                            <span class="repo-chip">
                              <GitHubIcon size={12} />
                              <span class="mono">{repo}</span>
                              <button
                                type="button"
                                class="repo-chip-remove"
                                aria-label={`Remove ${repo}`}
                                onClick={() => toggleRepo(repo)}
                              >
                                ×
                              </button>
                            </span>
                          )}
                        </For>
                      </div>

                      <form class="oauth-complete-form" onSubmit={handleAddCustomRepo}>
                        <input
                          type="text"
                          class="field-input mono"
                          placeholder="owner/repo (e.g. zeronsh/zeron or your-user/repo)"
                          value={customRepoInput()}
                          onInput={(e) => setCustomRepoInput(e.currentTarget.value)}
                        />
                        <button type="submit" class="btn">
                          <PlusIcon size={13} />
                          <span>Add repo</span>
                        </button>
                      </form>

                      <Show when={(botRepos()?.repos.length ?? 0) > 0}>
                        <div class="bot-repos-picker">
                          <div class="field-label">
                            Available in zeronsh ({botRepos()!.repos.length})
                          </div>
                          <div class="bot-repos-grid">
                            <For each={botRepos()!.repos}>
                              {(r) => {
                                const selected = () =>
                                  d().syncedRepos.some(
                                    (s) => s.toLowerCase() === r.fullName.toLowerCase(),
                                  );
                                return (
                                  <button
                                    type="button"
                                    class={{ "repo-pick-item": true, selected: selected() }}
                                    onClick={() => toggleRepo(r.fullName)}
                                  >
                                    <span class="repo-pick-check">
                                      {selected() ? "✓" : ""}
                                    </span>
                                    <span class="mono repo-pick-name">{r.fullName}</span>
                                    <Show when={r.private}>
                                      <span class="badge-muted">private</span>
                                    </Show>
                                  </button>
                                );
                              }}
                            </For>
                          </div>
                        </div>
                      </Show>

                      <Show when={(botRepos()?.personalRepos?.length ?? 0) > 0}>
                        <div class="bot-repos-picker">
                          <div class="field-label">
                            Your GitHub repositories
                            {(botRepos()?.githubLogins?.length ?? 0) > 0
                              ? ` (${botRepos()!.githubLogins!.map((l) => `@${l}`).join(", ")})`
                              : botRepos()?.githubLogin
                                ? ` (@${botRepos()!.githubLogin})`
                                : ""}{" "}
                            ({botRepos()!.personalRepos!.length})
                          </div>
                          <div class="bot-repos-grid">
                            <For each={botRepos()!.personalRepos!}>
                              {(r) => {
                                const selected = () =>
                                  d().syncedRepos.some(
                                    (s) => s.toLowerCase() === r.fullName.toLowerCase(),
                                  );
                                const showAccountTag = () =>
                                  (botRepos()?.githubLogins?.length ?? 0) > 1 && Boolean(r.accountLogin);
                                return (
                                  <button
                                    type="button"
                                    class={{ "repo-pick-item": true, selected: selected() }}
                                    onClick={() => toggleRepo(r.fullName)}
                                  >
                                    <span class="repo-pick-check">
                                      {selected() ? "✓" : ""}
                                    </span>
                                    <span class="mono repo-pick-name">{r.fullName}</span>
                                    <Show when={showAccountTag()}>
                                      <span class="badge-muted">@{r.accountLogin}</span>
                                    </Show>
                                    <Show when={r.private}>
                                      <span class="badge-muted">private</span>
                                    </Show>
                                  </button>
                                );
                              }}
                            </For>
                          </div>
                        </div>
                      </Show>

                      <Show when={!reposLoading() && !github()?.connected}>
                        <div class="field-hint">
                          Connect your personal GitHub account under <strong>Connections</strong> to
                          add repositories you own outside <code>zeronsh</code>.
                        </div>
                      </Show>

                      <Show when={reposLoading()}>
                        <div class="field-hint">Loading available repositories…</div>
                      </Show>
                    </div>
                  </section>

                  <section class="settings-section">
                    <div class="settings-section-head">
                      <div>
                        <h3 class="settings-section-title">Webhook &amp; Auto-Sync</h3>
                        <p class="settings-section-desc">
                          Point GitHub App PR webhooks at this endpoint to keep PRs and review
                          comments in sync automatically.
                        </p>
                      </div>
                    </div>

                    <div class="settings-card settings-list">
                      <div class="settings-row">
                        <div class="settings-row-info">
                          <div class="toggle-title">Auto-sync on GitHub PR webhooks</div>
                          <div class="toggle-desc">
                            Upsert opened, updated, and merged pull requests automatically when
                            GitHub delivers events.
                          </div>
                        </div>
                        <SwitchControl
                          aria-label="Auto-sync on GitHub PR webhooks"
                          checked={d().autoSyncEnabled}
                          onChange={(checked) => updateDraft({ autoSyncEnabled: checked })}
                        />
                      </div>

                      <div class="settings-row settings-row-col">
                        <div class="field-label">GitHub Webhook Endpoint</div>
                        <div class="copy-row">
                          <code class="copy-row-code mono">
                            {envInfo()?.webhookUrl ?? "https://admin.zeron.sh/webhooks/github"}
                          </code>
                          <button
                            type="button"
                            class="btn btn-xs"
                            onClick={() =>
                              void copyText(
                                envInfo()?.webhookUrl ?? "https://admin.zeron.sh/webhooks/github",
                              ).then((ok) =>
                                props.onNotify(
                                  ok ? "success" : "error",
                                  ok ? "Webhook URL copied" : "Clipboard unavailable",
                                ),
                              )
                            }
                          >
                            <CopyIcon size={12} />
                            <span>Copy</span>
                          </button>
                        </div>
                        <div class="field-hint">
                          HMAC secret verification:{" "}
                          <strong>
                            {envInfo()?.webhookSecretConfigured ? "Configured" : "Not configured"}
                          </strong>
                        </div>
                      </div>
                    </div>
                  </section>
                </Show>

                {/* TAB 2: Reviewer & Boat.dev VM */}
                <Show when={props.activeTab === "reviewer"}>
                  <section class="settings-section">
                    <div class="settings-section-head">
                      <div>
                        <h3 class="settings-section-title">Model &amp; Reasoning</h3>
                        <p class="settings-section-desc">
                          Synced with Zeron&apos;s live Codex model catalog. Drives the Durable
                          Object analyzer, domain specialists, and adversarial verifier.
                        </p>
                      </div>
                      <span class="badge-muted mono">Codex 0.169 catalog</span>
                    </div>

                    <div class="settings-card settings-list">
                      <div class="settings-row settings-row-col">
                        <div class="field-label-row">
                          <span class="field-label">Default Review Model</span>
                          <button
                            type="button"
                            class="btn btn-ghost btn-xs"
                            onClick={() => setShowCustomModel((v) => !v)}
                          >
                            {showCustomModel() ? "Use catalog picker" : "Custom model ID"}
                          </button>
                        </div>

                        <Show
                          when={!showCustomModel()}
                          fallback={
                            <input
                              id="settings-default-model"
                              type="text"
                              class="field-input mono"
                              placeholder="e.g. gpt-6.2-sol"
                              value={d().defaultModel}
                              onInput={(e) => updateDraft({ defaultModel: e.currentTarget.value })}
                            />
                          }
                        >
                          <div class="model-picker-row">
                            <Select
                              value={d().defaultModel}
                              items={modelSelectItems()}
                              modal={false}
                              onValueChange={(v) => {
                                if (v) handleSelectModel(v);
                              }}
                            >
                              <SelectTrigger class="model-select-trigger">
                                <SelectValue>
                                  <span class="model-trigger-label">
                                    <strong>
                                      {selectedModelMeta()?.label ?? d().defaultModel}
                                    </strong>
                                    <span class="mono model-trigger-id">{d().defaultModel}</span>
                                  </span>
                                </SelectValue>
                                <ChevronDownIcon size={12} />
                              </SelectTrigger>
                              <SelectContent class="model-select-content">
                                <For each={modelCatalog()}>
                                  {(m) => (
                                    <SelectItem value={m.id} class="model-select-item">
                                      <SelectItemIndicator>
                                        <CheckIcon size={12} />
                                      </SelectItemIndicator>
                                      <div class="model-option-body">
                                        <div class="model-option-top">
                                          <span class="model-option-name">{m.label}</span>
                                          <span class="mono model-option-id">{m.id}</span>
                                          <Show when={m.isDefault}>
                                            <span class="badge-accent">default</span>
                                          </Show>
                                        </div>
                                        <div class="model-option-desc">{m.description}</div>
                                      </div>
                                    </SelectItem>
                                  )}
                                </For>
                              </SelectContent>
                            </Select>
                          </div>

                          <Show when={selectedModelMeta()}>
                            {(meta) => (
                              <div class="field-hint">{meta().description}</div>
                            )}
                          </Show>
                          <Show when={!selectedModelMeta() && d().defaultModel}>
                            <div class="inline-alert inline-alert-warning row-between">
                              <span>
                                Saved model <code class="mono">{d().defaultModel}</code> is
                                outdated or custom. Switch to{" "}
                                <strong>{modelCatalog()[0]?.label ?? "GPT-6.2-Sol"}</strong> for
                                best results.
                              </span>
                              <button
                                type="button"
                                class="btn btn-xs btn-primary"
                                onClick={() =>
                                  handleSelectModel(modelCatalog()[0]?.id ?? "gpt-6.2-sol")
                                }
                              >
                                Upgrade to {modelCatalog()[0]?.label ?? "GPT-6.2-Sol"}
                              </button>
                            </div>
                          </Show>
                        </Show>
                      </div>

                      <div class="settings-row">
                        <div class="settings-row-info">
                          <div class="toggle-title">Reasoning Effort</div>
                          <div class="toggle-desc">
                            Higher effort spends more reasoning tokens on tricky concurrency, auth,
                            and data-integrity paths.
                          </div>
                        </div>
                        <SegmentedControl
                          class="seg-sans"
                          value={d().defaultReasoningEffort}
                          onValueChange={(v) => {
                            if (v) updateDraft({ defaultReasoningEffort: v as ReasoningEffort });
                          }}
                        >
                          <SegmentedControlIndicator />
                          <For each={availableEfforts()}>
                            {(eff) => (
                              <SegmentedControlItem value={eff}>
                                {EFFORT_LABELS[eff]}
                              </SegmentedControlItem>
                            )}
                          </For>
                        </SegmentedControl>
                      </div>

                      <div class="settings-row">
                        <div class="settings-row-info">
                          <div class="toggle-title">Default Review Depth</div>
                          <div class="toggle-desc">
                            Full runs specialists + adversarial verification; Deep increases tool
                            budget and Boat.dev VM test checks.
                          </div>
                        </div>
                        <SegmentedControl
                          class="seg-sans"
                          value={d().reviewDepth}
                          onValueChange={(v) => {
                            if (v) updateDraft({ reviewDepth: v as ReviewDepth });
                          }}
                        >
                          <SegmentedControlIndicator />
                          <SegmentedControlItem value="quick">Quick</SegmentedControlItem>
                          <SegmentedControlItem value="full">Full</SegmentedControlItem>
                          <SegmentedControlItem value="deep">Deep</SegmentedControlItem>
                        </SegmentedControl>
                      </div>
                    </div>
                  </section>

                  <section class="settings-section">
                    <div class="settings-section-head">
                      <div>
                        <h3 class="settings-section-title">Harness &amp; Boat.dev VM</h3>
                        <p class="settings-section-desc">
                          Control specialist passes, on-demand ephemeral sandbox VMs, and GitHub
                          publishing defaults.
                        </p>
                      </div>
                    </div>

                    <div class="settings-card settings-list">
                      <div class="settings-row">
                        <div class="settings-row-info">
                          <div class="toggle-title">Domain specialist passes</div>
                          <div class="toggle-desc">
                            Automatically dispatch Security, Infra, Concurrency, and Cross-App
                            specialists when diff signals warrant deeper inspection.
                          </div>
                        </div>
                        <SwitchControl
                          aria-label="Domain specialist passes"
                          checked={d().enableSpecialists}
                          onChange={(checked) => updateDraft({ enableSpecialists: checked })}
                        />
                      </div>

                      <div class="settings-row">
                        <div class="settings-row-info">
                          <div class="toggle-title">
                            <span>On-demand Boat.dev VM testing</span>
                            <span
                              class={`status-pill status-pill-${envInfo()?.boatConfigured ? "success" : "warning"}`}
                            >
                              <span class="status-pill-dot" />
                              {envInfo()?.boatConfigured ? "BOAT_API_KEY ready" : "Not configured"}
                            </span>
                          </div>
                          <div class="toggle-desc">
                            Allow the Durable Object harness to boot an isolated Boat.dev VM, check
                            out the PR branch, run tests or repro commands, and tear down
                            automatically when complete.
                          </div>
                        </div>
                        <SwitchControl
                          aria-label="On-demand Boat.dev VM testing"
                          checked={d().enableBoatVm}
                          onChange={(checked) => updateDraft({ enableBoatVm: checked })}
                        />
                      </div>

                      <Show when={d().enableBoatVm}>
                        <div class="settings-row settings-row-sub">
                          <div class="settings-row-info">
                            <div class="toggle-title">Boat.dev VM Machine Class</div>
                            <div class="toggle-desc">
                              Size of the ephemeral sandbox provisioned for PR checkout and test
                              runs.
                            </div>
                          </div>
                          <SegmentedControl
                            class="seg-sans"
                            value={d().boatMachine}
                            onValueChange={(v) => {
                              if (v) updateDraft({ boatMachine: v as BoatMachineClass });
                            }}
                          >
                            <SegmentedControlIndicator />
                            <SegmentedControlItem value="small">Small</SegmentedControlItem>
                            <SegmentedControlItem value="default">Default</SegmentedControlItem>
                            <SegmentedControlItem value="large">Large</SegmentedControlItem>
                          </SegmentedControl>
                        </div>
                      </Show>

                      <div class="settings-row">
                        <div class="settings-row-info">
                          <div class="toggle-title">Auto-post completed reviews to GitHub</div>
                          <div class="toggle-desc">
                            When off (recommended), reviews stay inside Zeron Admin so you can
                            inspect findings and publish selectively as yourself or Zeron Bot.
                          </div>
                        </div>
                        <SwitchControl
                          aria-label="Auto-post completed reviews to GitHub"
                          checked={d().autoPostReviews}
                          onChange={(checked) => updateDraft({ autoPostReviews: checked })}
                        />
                      </div>

                      <div class="settings-row settings-row-col">
                        <label class="field-label" for="settings-custom-instructions">
                          Custom Review Instructions
                        </label>
                        <textarea
                          id="settings-custom-instructions"
                          class="field-textarea"
                          rows={4}
                          placeholder="Optional extra instructions appended to every PR review prompt (e.g. project invariants, critical paths, migration rules)…"
                          value={d().customInstructions}
                          onInput={(e) =>
                            updateDraft({ customInstructions: e.currentTarget.value })
                          }
                        />
                      </div>
                    </div>
                  </section>
                </Show>

                {/* TAB 3: Connections (ChatGPT Sign-In + Personal GitHub + Boat.dev VM) */}
                <Show when={props.activeTab === "connections"}>
                  <section class="settings-section">
                    <div class="settings-section-head">
                      <div>
                        <h3 class="settings-section-title">Connected Accounts &amp; Providers</h3>
                        <p class="settings-section-desc">
                          Sign in to ChatGPT for automated PR reviews, connect your personal GitHub
                          account to comment as yourself, and monitor Boat.dev VM status.
                        </p>
                      </div>
                    </div>

                    <div class="stack-md">
                      {/* Full Embedded ChatGPT Sign-In & OpenAI API Key Panel */}
                      <ChatGptConnectionPanel
                        status={chatgpt()}
                        onStatusChange={handleChatGptChange}
                        onNotify={props.onNotify}
                      />

                      {/* GitHub Accounts Connection (supports multiple accounts) */}
                      <div class="settings-card stack-md">
                        <div class="card-head-row">
                          <div class="conn-row-left">
                            <div class="conn-mini-icon">
                              <GitHubIcon size={15} />
                            </div>
                            <div>
                              <h4 class="card-title">GitHub Accounts</h4>
                              <p class="card-desc">
                                Scoped to your admin account. Connect one or more GitHub accounts to
                                sync repositories you own outside <code>zeronsh</code> and post PR
                                comments or approvals under any connected identity.
                              </p>
                            </div>
                          </div>
                          <span
                            class={`status-pill status-pill-${connectedGithubAccounts().length > 0 ? "success" : "neutral"}`}
                          >
                            <span class="status-pill-dot" />
                            {connectedGithubAccounts().length === 0
                              ? "Not connected"
                              : connectedGithubAccounts().length === 1
                                ? `@${connectedGithubAccounts()[0]!.login}`
                                : `${connectedGithubAccounts().length} connected`}
                          </span>
                        </div>

                        <Show when={connectedGithubAccounts().length > 0}>
                          <div class="gh-accounts-list">
                            <For each={connectedGithubAccounts()}>
                              {(acc) => (
                                <div class="conn-connected-bar gh-account-row">
                                  <div class="conn-connected-identity">
                                    <Show when={acc.avatarUrl}>
                                      {(src) => (
                                        <img
                                          src={src()}
                                          alt={acc.login}
                                          class="gh-avatar"
                                        />
                                      )}
                                    </Show>
                                    <div>
                                      <div class="gh-account-title-row">
                                        <span class="conn-identity-name">@{acc.login}</span>
                                        <Show when={acc.isDefault}>
                                          <span class="badge-accent">default</span>
                                        </Show>
                                        <Show when={acc.status !== "connected"}>
                                          <span class="badge-danger">
                                            {acc.status === "needs_reconnect"
                                              ? "reconnect needed"
                                              : "error"}
                                          </span>
                                        </Show>
                                      </div>
                                      <div class="conn-identity-sub">
                                        Connected via{" "}
                                        {acc.kind === "pat"
                                          ? "Personal Access Token"
                                          : "GitHub OAuth Device Flow"}
                                        {acc.updatedAt
                                          ? ` · updated ${formatRelativeTime(acc.updatedAt)}`
                                          : ""}
                                        {acc.lastError ? ` · ${acc.lastError}` : ""}
                                      </div>
                                    </div>
                                  </div>
                                  <div class="gh-account-actions">
                                    <Show
                                      when={
                                        !acc.isDefault && connectedGithubAccounts().length > 1
                                      }
                                    >
                                      <button
                                        type="button"
                                        class="btn btn-ghost btn-xs"
                                        disabled={settingDefaultGhLogin() === acc.login}
                                        onClick={() => void handleSetDefaultGh(acc.login)}
                                      >
                                        <StarIcon size={12} />
                                        <span>
                                          {settingDefaultGhLogin() === acc.login
                                            ? "Setting…"
                                            : "Set default"}
                                        </span>
                                      </button>
                                    </Show>
                                    <button
                                      type="button"
                                      class="btn btn-danger btn-xs"
                                      disabled={
                                        disconnectingGhLogin() === acc.login ||
                                        disconnectingGhLogin() === "__all__"
                                      }
                                      onClick={() => void handleDisconnectGh(acc.login)}
                                    >
                                      <TrashIcon size={12} />
                                      <span>Disconnect</span>
                                    </button>
                                  </div>
                                </div>
                              )}
                            </For>
                          </div>
                        </Show>

                        <div class="stack-sm">
                          <Show
                            when={ghDeviceFlow()}
                            fallback={
                              <div class="row-gap">
                                <button
                                  type="button"
                                  class={
                                    connectedGithubAccounts().length > 0
                                      ? "btn"
                                      : "btn btn-primary"
                                  }
                                  disabled={ghStarting()}
                                  onClick={() => void handleStartGhDevice()}
                                >
                                  <GitHubIcon size={13} />
                                  <span>
                                    {ghStarting()
                                      ? "Starting GitHub Device Flow…"
                                      : connectedGithubAccounts().length > 0
                                        ? "Connect another GitHub account"
                                        : "Connect GitHub account"}
                                  </span>
                                </button>
                                <button
                                  type="button"
                                  class="btn btn-ghost"
                                  onClick={() => setShowPatForm((v) => !v)}
                                >
                                  <KeyIcon size={13} />
                                  <span>
                                    {connectedGithubAccounts().length > 0
                                      ? "Add via Personal Access Token"
                                      : "Use Personal Access Token"}
                                  </span>
                                </button>
                              </div>
                            }
                          >
                            {(flow) => (
                              <div class="device-code-box">
                                <div class="device-code-value mono">{flow().userCode}</div>
                                <div class="device-code-actions">
                                  <button
                                    type="button"
                                    class="btn btn-xs"
                                    onClick={() =>
                                      void copyText(flow().userCode).then((ok) =>
                                        props.onNotify(
                                          ok ? "success" : "error",
                                          ok ? "Code copied" : "Clipboard unavailable",
                                        ),
                                      )
                                    }
                                  >
                                    <CopyIcon size={12} />
                                    <span>Copy code</span>
                                  </button>
                                  <a
                                    href={flow().verificationUri}
                                    target="_blank"
                                    rel="noopener noreferrer"
                                    class="btn btn-primary btn-xs"
                                  >
                                    <ExternalLinkIcon size={12} />
                                    <span>Open github.com/login/device</span>
                                  </a>
                                  <button
                                    type="button"
                                    class="btn btn-ghost btn-xs"
                                    onClick={() => {
                                      stopGhPolling();
                                      setGhDeviceFlow(null);
                                    }}
                                  >
                                    Cancel
                                  </button>
                                </div>
                                <Show when={ghPolling()}>
                                  <div class="device-poll-hint">
                                    Waiting for GitHub authorization…
                                  </div>
                                </Show>
                              </div>
                            )}
                          </Show>

                          <Show when={showPatForm()}>
                            <form
                              class="oauth-complete-form"
                              onSubmit={(e) => void handleSavePat(e)}
                            >
                              <input
                                type="password"
                                class="field-input mono"
                                placeholder="ghp_... or github_pat_... (needs repo / pull_requests write)"
                                value={patDraft()}
                                onInput={(e) => setPatDraft(e.currentTarget.value)}
                              />
                              <button
                                type="submit"
                                class="btn btn-primary"
                                disabled={!patDraft().trim() || savingPat()}
                              >
                                {savingPat() ? "Verifying…" : "Save token"}
                              </button>
                            </form>
                          </Show>
                        </div>
                      </div>

                      {/* Boat.dev VM Provider Card */}
                      <div class="settings-card">
                        <div class="card-head-row">
                          <div class="conn-row-left">
                            <div class="conn-mini-icon">
                              <CpuIcon size={15} />
                            </div>
                            <div>
                              <h4 class="card-title">Boat.dev Ephemeral Sandbox VMs</h4>
                              <p class="card-desc">
                                Endpoint: <code class="mono">{envInfo()?.boatApiBase}</code> ·
                                Provisioned on demand by the PR Reviewer Durable Object and always
                                destroyed on completion.
                              </p>
                            </div>
                          </div>
                          <span
                            class={`status-pill status-pill-${envInfo()?.boatConfigured ? "success" : "warning"}`}
                          >
                            <span class="status-pill-dot" />
                            {envInfo()?.boatConfigured ? "Ready" : "Missing BOAT_API_KEY"}
                          </span>
                        </div>
                      </div>
                    </div>
                  </section>
                </Show>

                {/* TAB 4: Access & MCP */}
                <Show when={props.activeTab === "access"}>
                  <section class="settings-section">
                    <div class="settings-section-head">
                      <div>
                        <h3 class="settings-section-title">Zeron Admin MCP</h3>
                        <p class="settings-section-desc">
                          Connect AI agents to Zeron Admin over WorkOS-authenticated MCP to sync
                          PRs, trigger reviews, inspect findings, post comments, and publish pages.
                        </p>
                      </div>
                    </div>

                    <div class="settings-card stack-md">
                      <div class="field-group">
                        <div class="field-label">MCP Streamable HTTP Endpoint</div>
                        <div class="copy-row">
                          <code class="copy-row-code mono">
                            {envInfo()?.mcpUrl ?? "https://admin.zeron.sh/mcp"}
                          </code>
                          <button
                            type="button"
                            class="btn btn-xs"
                            onClick={() =>
                              void copyText(
                                envInfo()?.mcpUrl ?? "https://admin.zeron.sh/mcp",
                              ).then((ok) =>
                                props.onNotify(
                                  ok ? "success" : "error",
                                  ok ? "MCP URL copied" : "Clipboard unavailable",
                                ),
                              )
                            }
                          >
                            <CopyIcon size={12} />
                            <span>Copy</span>
                          </button>
                        </div>
                      </div>

                      <div class="field-group">
                        <div class="field-label-row">
                          <span class="field-label">Client Config Snippet</span>
                          <button
                            type="button"
                            class="btn btn-ghost btn-xs"
                            onClick={() =>
                              void copyText(mcpConfigSnippet()).then((ok) =>
                                props.onNotify(
                                  ok ? "success" : "error",
                                  ok ? "Config copied" : "Clipboard unavailable",
                                ),
                              )
                            }
                          >
                            <CopyIcon size={12} />
                            <span>Copy JSON</span>
                          </button>
                        </div>
                        <pre class="code-block mono">{mcpConfigSnippet()}</pre>
                      </div>

                      <div class="field-group">
                        <div class="field-label">Exposed MCP Tools</div>
                        <div class="tool-pills">
                          <For each={MCP_TOOLS_SUMMARY}>
                            {(t) => <code class="tool-pill mono">{t}</code>}
                          </For>
                        </div>
                      </div>
                    </div>
                  </section>

                  <section class="settings-section">
                    <div class="settings-section-head">
                      <div>
                        <h3 class="settings-section-title">Runtime &amp; WorkOS Access</h3>
                      </div>
                    </div>

                    <div class="settings-card">
                      <div class="health-grid">
                        <div class="health-cell">
                          <span class="health-label">Auth mode</span>
                          <span class="health-val mono">{envInfo()?.authMode ?? "workos"}</span>
                        </div>
                        <div class="health-cell">
                          <span class="health-label">ADMIN_ACCESS entries</span>
                          <span class="health-val tabular">
                            <ShieldIcon size={12} /> {envInfo()?.adminAccessCount ?? 0}
                          </span>
                        </div>
                        <div class="health-cell">
                          <span class="health-label">D1 Database</span>
                          <span class="health-val">
                            <CheckCircleIcon size={12} />{" "}
                            {envInfo()?.dbConfigured ? "Bound" : "Missing"}
                          </span>
                        </div>
                        <div class="health-cell">
                          <span class="health-label">Vault Service Binding</span>
                          <span class="health-val">
                            <CheckCircleIcon size={12} />{" "}
                            {envInfo()?.vaultConfigured ? "Bound" : "Missing"}
                          </span>
                        </div>
                        <div class="health-cell">
                          <span class="health-label">PrReviewer Durable Object</span>
                          <span class="health-val">
                            <CheckCircleIcon size={12} />{" "}
                            {envInfo()?.prReviewerConfigured ? "Bound" : "Missing"}
                          </span>
                        </div>
                      </div>
                    </div>
                  </section>
                </Show>
              </>
            )}
          </Show>
        </div>
      </div>
    </div>
  );
}
