import {
  SegmentedControl,
  SegmentedControlIndicator,
  SegmentedControlItem,
} from "@ui-sdk/solid/segmented-control";
import { Tooltip, TooltipContent, TooltipTrigger } from "@ui-sdk/solid/tooltip";
import { createEffect, createMemo, createSignal, For, onCleanup, onSettled, Show } from "solid-js";
import {
  disconnectAdminGithub,
  fetchAdminSettings,
  fetchBotAppRepos,
  patchAdminSettings,
  pollAdminGithubDevice,
  saveAdminGithubPat,
  startAdminGithubDevice,
} from "../api";
import { copyText, formatRelativeTime } from "../format";
import {
  CheckCircleIcon,
  CopyIcon,
  CpuIcon,
  ExternalLinkIcon,
  GitHubIcon,
  KeyIcon,
  MenuIcon,
  PlusIcon,
  RefreshIcon,
  ShieldIcon,
  SparklesIcon,
  TrashIcon,
} from "../icons";
import type { SettingsTabId } from "../nav";
import type {
  AdminEnvironmentInfo,
  AdminGithubConnectionStatus,
  AdminSettings,
  BoatMachineClass,
  BotAppReposResponse,
  ChatGptConnectionStatus,
  ReasoningEffort,
  ReviewDepth,
} from "../types";

interface SettingsPageProps {
  activeTab: SettingsTabId;
  onSelectTab: (tab: SettingsTabId) => void;
  onOpenChatGpt: () => void;
  onConnectionsUpdated?: (conns: {
    chatgpt: ChatGptConnectionStatus;
    github: AdminGithubConnectionStatus;
  }) => void;
  onOpenMobileNav: () => void;
  onNotify: (kind: "default" | "success" | "error", title: string, description?: string) => void;
}

const MODEL_PRESETS = ["gpt-5.4", "gpt-5.3-codex", "gpt-5.2-codex", "gpt-5", "o3"];

const MCP_TOOLS_SUMMARY = [
  "list_pull_requests",
  "sync_pull_requests",
  "get_pull_request",
  "trigger_pr_review",
  "get_pr_review",
  "list_pr_reviews",
  "post_pr_comment",
  "submit_pr_review",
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
  const [envInfo, setEnvInfo] = createSignal<AdminEnvironmentInfo | null>(null);
  const [chatgpt, setChatgpt] = createSignal<ChatGptConnectionStatus | null>(null);
  const [github, setGithub] = createSignal<AdminGithubConnectionStatus | null>(null);

  // Zeron Bot repos
  const [botRepos, setBotRepos] = createSignal<BotAppReposResponse | null>(null);
  const [reposLoading, setReposLoading] = createSignal(false);
  const [customRepoInput, setCustomRepoInput] = createSignal("");

  // Personal GitHub Device Flow & PAT state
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
  const [disconnectingGh, setDisconnectingGh] = createSignal(false);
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

  const toggleRepo = (fullName: string) => {
    const cur = draft()?.syncedRepos ?? [];
    if (cur.includes(fullName)) {
      updateDraft({ syncedRepos: cur.filter((r) => r !== fullName) });
    } else {
      updateDraft({ syncedRepos: [...cur, fullName] });
    }
  };

  const handleAddCustomRepo = (e: Event) => {
    e.preventDefault();
    const val = customRepoInput().trim();
    if (!/^[A-Za-z0-9](?:[A-Za-z0-9-]{0,38})\/[A-Za-z0-9._-]{1,100}$/.test(val)) {
      props.onNotify("error", "Invalid repository name", "Use owner/repo format, e.g. zeronsh/zeron");
      return;
    }
    const cur = draft()?.syncedRepos ?? [];
    if (!cur.includes(val)) {
      updateDraft({ syncedRepos: [...cur, val] });
    }
    setCustomRepoInput("");
  };

  const handleSave = async () => {
    const d = draft();
    if (!d) return;
    setSaving(true);
    try {
      const updated = await patchAdminSettings({
        syncedRepos: d.syncedRepos,
        autoSyncEnabled: d.autoSyncEnabled,
        defaultModel: d.defaultModel,
        defaultReasoningEffort: d.defaultReasoningEffort,
        reviewDepth: d.reviewDepth,
        enableSpecialists: d.enableSpecialists,
        enableBoatVm: d.enableBoatVm,
        boatMachine: d.boatMachine,
        autoPostReviews: d.autoPostReviews,
        customInstructions: d.customInstructions,
      });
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
          props.onNotify(
            "success",
            "GitHub account connected",
            res.connection.login ? `Signed in as @${res.connection.login}` : undefined,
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
      const conn = await saveAdminGithubPat(token);
      setGithub(conn);
      if (chatgpt()) {
        props.onConnectionsUpdated?.({ chatgpt: chatgpt()!, github: conn });
      }
      setPatDraft("");
      setShowPatForm(false);
      props.onNotify(
        "success",
        "GitHub token connected",
        conn.login ? `Signed in as @${conn.login}` : undefined,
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

  const handleDisconnectGh = async () => {
    setDisconnectingGh(true);
    try {
      const conn = await disconnectAdminGithub();
      setGithub(conn);
      if (chatgpt()) {
        props.onConnectionsUpdated?.({ chatgpt: chatgpt()!, github: conn });
      }
      props.onNotify("success", "GitHub disconnected");
    } catch (err) {
      props.onNotify(
        "error",
        "Could not disconnect GitHub",
        err instanceof Error ? err.message : String(err),
      );
    } finally {
      setDisconnectingGh(false);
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
        return "Reviewer & VM";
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
                        <h3 class="settings-section-title">Synced Repositories (Zeron Bot)</h3>
                        <p class="settings-section-desc">
                          Repositories synced into Zeron Admin&apos;s PR Review Dashboard using the
                          installed Zeron Bot GitHub App.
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
                          placeholder="owner/repo (e.g. zeronsh/zeron)"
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
                            Available via Zeron Bot ({botRepos()!.repos.length})
                          </div>
                          <div class="bot-repos-grid">
                            <For each={botRepos()!.repos}>
                              {(r) => {
                                const selected = () => d().syncedRepos.includes(r.fullName);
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

                      <Show when={reposLoading()}>
                        <div class="field-hint">Loading Zeron Bot installations…</div>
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

                    <div class="settings-card stack-md">
                      <label class="toggle-row">
                        <div>
                          <div class="toggle-title">Auto-sync on GitHub PR webhooks</div>
                          <div class="toggle-desc">
                            Upsert opened, updated, and merged pull requests automatically when
                            GitHub delivers events.
                          </div>
                        </div>
                        <input
                          type="checkbox"
                          class="toggle-checkbox"
                          checked={d().autoSyncEnabled}
                          onChange={(e) => updateDraft({ autoSyncEnabled: e.currentTarget.checked })}
                        />
                      </label>

                      <div class="field-group">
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
                        <h3 class="settings-section-title">PR Review Harness Defaults</h3>
                        <p class="settings-section-desc">
                          Anara-style multi-stage Durable Object harness: scoping → tool-calling
                          review → domain specialists → adversarial verification → deterministic
                          0–5 grading.
                        </p>
                      </div>
                    </div>

                    <div class="settings-card stack-lg">
                      <div class="settings-field-grid">
                        <div class="field-group">
                          <label class="field-label" for="settings-default-model">
                            Default Model
                          </label>
                          <input
                            id="settings-default-model"
                            type="text"
                            class="field-input mono"
                            value={d().defaultModel}
                            onInput={(e) => updateDraft({ defaultModel: e.currentTarget.value })}
                          />
                          <div class="preset-pills">
                            <For each={MODEL_PRESETS}>
                              {(m) => (
                                <button
                                  type="button"
                                  class={{
                                    "preset-pill": true,
                                    active: d().defaultModel === m,
                                  }}
                                  onClick={() => updateDraft({ defaultModel: m })}
                                >
                                  {m}
                                </button>
                              )}
                            </For>
                          </div>
                        </div>

                        <div class="field-group">
                          <div class="field-label">Reasoning Effort</div>
                          <SegmentedControl
                            value={d().defaultReasoningEffort}
                            onValueChange={(v) => {
                              if (v) updateDraft({ defaultReasoningEffort: v as ReasoningEffort });
                            }}
                          >
                            <SegmentedControlIndicator />
                            <SegmentedControlItem value="low">Low</SegmentedControlItem>
                            <SegmentedControlItem value="medium">Medium</SegmentedControlItem>
                            <SegmentedControlItem value="high">High</SegmentedControlItem>
                          </SegmentedControl>
                        </div>

                        <div class="field-group">
                          <div class="field-label">Default Review Depth</div>
                          <SegmentedControl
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
                          <div class="field-hint">
                            Full runs verification + specialists; Deep adds extra tool budget and
                            thorough VM checks.
                          </div>
                        </div>
                      </div>

                      <div class="settings-divider" />

                      <label class="toggle-row">
                        <div>
                          <div class="toggle-title">Domain specialist passes</div>
                          <div class="toggle-desc">
                            Automatically dispatch Security, Infra, Concurrency, and Cross-App
                            specialists when diff signals warrant deeper inspection.
                          </div>
                        </div>
                        <input
                          type="checkbox"
                          class="toggle-checkbox"
                          checked={d().enableSpecialists}
                          onChange={(e) =>
                            updateDraft({ enableSpecialists: e.currentTarget.checked })
                          }
                        />
                      </label>

                      <label class="toggle-row">
                        <div>
                          <div class="toggle-title">
                            On-demand Boat.dev VM testing{" "}
                            <span
                              class={`status-pill status-pill-${envInfo()?.boatConfigured ? "success" : "warning"}`}
                            >
                              {envInfo()?.boatConfigured ? "BOAT_API_KEY ready" : "Not configured"}
                            </span>
                          </div>
                          <div class="toggle-desc">
                            Allow the review harness Durable Object to boot an ephemeral Boat.dev
                            sandbox VM, check out the PR branch, run targeted tests or repro
                            commands, and tear down the VM automatically when done.
                          </div>
                        </div>
                        <input
                          type="checkbox"
                          class="toggle-checkbox"
                          checked={d().enableBoatVm}
                          onChange={(e) => updateDraft({ enableBoatVm: e.currentTarget.checked })}
                        />
                      </label>

                      <Show when={d().enableBoatVm}>
                        <div class="field-group indent-group">
                          <div class="field-label">Boat.dev VM Machine Class</div>
                          <SegmentedControl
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

                      <label class="toggle-row">
                        <div>
                          <div class="toggle-title">Auto-post completed reviews to GitHub</div>
                          <div class="toggle-desc">
                            When off (recommended), reviews are saved in Zeron Admin so you can
                            inspect findings and publish selectively as yourself or Zeron Bot.
                          </div>
                        </div>
                        <input
                          type="checkbox"
                          class="toggle-checkbox"
                          checked={d().autoPostReviews}
                          onChange={(e) =>
                            updateDraft({ autoPostReviews: e.currentTarget.checked })
                          }
                        />
                      </label>

                      <div class="field-group">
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

                {/* TAB 3: Connections */}
                <Show when={props.activeTab === "connections"}>
                  <section class="settings-section">
                    <div class="settings-section-head">
                      <div>
                        <h3 class="settings-section-title">Connected Accounts &amp; Providers</h3>
                        <p class="settings-section-desc">
                          Connect your personal GitHub account to post comments and reviews as
                          yourself, and manage workspace-level ChatGPT credentials.
                        </p>
                      </div>
                    </div>

                    <div class="stack-md">
                      {/* Personal GitHub Connection */}
                      <div class="settings-card stack-md">
                        <div class="card-head-row">
                          <div class="conn-row-left">
                            <div class="conn-mini-icon">
                              <GitHubIcon size={16} />
                            </div>
                            <div>
                              <h4 class="card-title">Personal GitHub Account</h4>
                              <p class="card-desc">
                                Scoped to your admin account. Used when posting PR comments, inline
                                diff notes, and approvals directly from Zeron Admin.
                              </p>
                            </div>
                          </div>
                          <span
                            class={`status-pill status-pill-${github()?.connected ? "success" : "neutral"}`}
                          >
                            <span class="status-pill-dot" />
                            {github()?.connected ? `@${github()?.login}` : "Not connected"}
                          </span>
                        </div>

                        <Show
                          when={github()?.connected}
                          fallback={
                            <div class="stack-sm">
                              <Show
                                when={ghDeviceFlow()}
                                fallback={
                                  <div class="row-gap">
                                    <button
                                      type="button"
                                      class="btn btn-primary"
                                      disabled={ghStarting()}
                                      onClick={() => void handleStartGhDevice()}
                                    >
                                      <GitHubIcon size={13} />
                                      <span>
                                        {ghStarting()
                                          ? "Starting GitHub Device Flow…"
                                          : "Connect GitHub account"}
                                      </span>
                                    </button>
                                    <button
                                      type="button"
                                      class="btn btn-ghost"
                                      onClick={() => setShowPatForm((v) => !v)}
                                    >
                                      <KeyIcon size={13} />
                                      <span>Use Personal Access Token</span>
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
                                        class="btn"
                                        onClick={() =>
                                          void copyText(flow().userCode).then((ok) =>
                                            props.onNotify(
                                              ok ? "success" : "error",
                                              ok ? "Code copied" : "Clipboard unavailable",
                                            ),
                                          )
                                        }
                                      >
                                        <CopyIcon size={13} />
                                        <span>Copy code</span>
                                      </button>
                                      <a
                                        href={flow().verificationUri}
                                        target="_blank"
                                        rel="noopener noreferrer"
                                        class="btn btn-primary"
                                      >
                                        <ExternalLinkIcon size={13} />
                                        <span>Open github.com/login/device</span>
                                      </a>
                                      <button
                                        type="button"
                                        class="btn btn-ghost"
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
                          }
                        >
                          <div class="conn-connected-bar">
                            <div class="conn-connected-identity">
                              <Show when={github()?.avatarUrl}>
                                {(src) => (
                                  <img
                                    src={src()}
                                    alt={github()?.login ?? "GitHub"}
                                    class="gh-avatar"
                                  />
                                )}
                              </Show>
                              <div>
                                <div class="conn-identity-name">@{github()?.login}</div>
                                <div class="conn-identity-sub">
                                  Connected via{" "}
                                  {github()?.kind === "pat"
                                    ? "Personal Access Token"
                                    : "GitHub OAuth Device Flow"}
                                  {github()?.updatedAt
                                    ? ` · updated ${formatRelativeTime(github()!.updatedAt!)}`
                                    : ""}
                                </div>
                              </div>
                            </div>
                            <button
                              type="button"
                              class="btn btn-danger"
                              disabled={disconnectingGh()}
                              onClick={() => void handleDisconnectGh()}
                            >
                              <TrashIcon size={13} />
                              <span>Disconnect</span>
                            </button>
                          </div>
                        </Show>
                      </div>

                      {/* ChatGPT Connection Summary */}
                      <div class="settings-card">
                        <div class="card-head-row">
                          <div class="conn-row-left">
                            <div class="conn-mini-icon">
                              <SparklesIcon size={16} />
                            </div>
                            <div>
                              <h4 class="card-title">ChatGPT / OpenAI Reviewer Auth</h4>
                              <p class="card-desc">
                                {chatgpt()?.connected
                                  ? `Connected as ${chatgpt()?.email ?? "ChatGPT OAuth"}${chatgpt()?.plan ? ` (${chatgpt()?.plan})` : ""}`
                                  : chatgpt()?.openaiApiKey.configured
                                    ? `OpenAI API key fallback configured (${chatgpt()?.openaiApiKey.hint})`
                                    : "Connect ChatGPT to power automated PR reviews."}
                              </p>
                            </div>
                          </div>
                          <div class="row-gap">
                            <span
                              class={`status-pill status-pill-${chatgpt()?.connected || chatgpt()?.openaiApiKey.configured ? "success" : "warning"}`}
                            >
                              <span class="status-pill-dot" />
                              {chatgpt()?.connected
                                ? "Connected"
                                : chatgpt()?.openaiApiKey.configured
                                  ? "API key"
                                  : "Not connected"}
                            </span>
                            <button
                              type="button"
                              class="btn"
                              onClick={() => props.onOpenChatGpt()}
                            >
                              Manage
                            </button>
                          </div>
                        </div>
                      </div>

                      {/* Boat.dev VM Provider Card */}
                      <div class="settings-card">
                        <div class="card-head-row">
                          <div class="conn-row-left">
                            <div class="conn-mini-icon">
                              <CpuIcon size={16} />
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
