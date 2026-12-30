import {
  SegmentedControl,
  SegmentedControlIndicator,
  SegmentedControlItem,
} from "@ui-sdk/solid/segmented-control";
import { createEffect, createMemo, createSignal, For, onCleanup, onSettled, Show } from "solid-js";
import {
  completeChatGptOAuth,
  completeChatGptSiwc,
  disconnectChatGpt,
  pollChatGptDevice,
  refreshChatGptConnection,
  saveOpenAiApiKey,
  startChatGptDevice,
  startChatGptOAuth,
  startChatGptSiwc,
  testChatGptConnection,
  toggleChatGptPoolAccount,
  uploadChatGptAuthJson,
} from "../api";
import { copyText, formatRelativeTime, formatUtcTimestamp } from "../format";
import {
  CheckCircleIcon,
  ChevronRightIcon,
  CopyIcon,
  ExternalLinkIcon,
  KeyIcon,
  RefreshIcon,
  SparklesIcon,
  TrashIcon,
  UploadIcon,
} from "../icons";
import type { ChatGptAuthMethod, ChatGptConnectionStatus, ChatGptPoolAccountItem } from "../types";

interface ChatGptConnectionPanelProps {
  status: ChatGptConnectionStatus | null;
  onStatusChange: (status: ChatGptConnectionStatus) => void;
  onNotify: (kind: "default" | "success" | "error", title: string, description?: string) => void;
}

type ConnectMethod = "siwc" | "device" | "oauth" | "apikey";

function authMethodLabel(method: ChatGptAuthMethod): string {
  switch (method) {
    case "siwc":
      return "Sign in with ChatGPT";
    case "codex_device":
      return "Codex Device";
    case "auth_json":
      return "auth.json";
    default:
      return "Codex OAuth";
  }
}

export function ChatGptConnectionPanel(props: ChatGptConnectionPanelProps) {
  const [method, setMethod] = createSignal<ConnectMethod>("siwc");
  const [setupExpanded, setSetupExpanded] = createSignal(false);

  // Official Sign in with ChatGPT (SIWC) flow state
  const [siwcFlow, setSiwcFlow] = createSignal<{
    mode: "web_redirect" | "dynamic_loopback";
    authorizeUrl: string;
    redirectUri: string;
    stateToken: string;
    expiresAt: number;
  } | null>(null);
  const [siwcStarting, setSiwcStarting] = createSignal(false);
  const [siwcCallbackInput, setSiwcCallbackInput] = createSignal("");
  const [siwcCompleting, setSiwcCompleting] = createSignal(false);

  // Codex OAuth PKCE browser flow state
  const [oauthFlow, setOauthFlow] = createSignal<{
    authorizeUrl: string;
    redirectUri: string;
    stateToken: string;
    expiresAt: number;
  } | null>(null);
  const [oauthStarting, setOauthStarting] = createSignal(false);
  const [callbackInput, setCallbackInput] = createSignal("");
  const [oauthCompleting, setOauthCompleting] = createSignal(false);

  // Codex Device flow state
  const [deviceFlow, setDeviceFlow] = createSignal<{
    deviceAuthId: string;
    userCode: string;
    verificationUri: string;
    intervalSecs: number;
  } | null>(null);
  const [deviceStarting, setDeviceStarting] = createSignal(false);
  const [devicePolling, setDevicePolling] = createSignal(false);
  let deviceTimer: ReturnType<typeof setTimeout> | undefined;

  // auth.json upload state
  const [authJsonDraft, setAuthJsonDraft] = createSignal("");
  const [uploadingJson, setUploadingJson] = createSignal(false);

  // OpenAI API key fallback state
  const [apiKeyDraft, setApiKeyDraft] = createSignal("");
  const [savingApiKey, setSavingApiKey] = createSignal(false);

  // Per-account busy states
  const [testingId, setTestingId] = createSignal<string | null>(null);
  const [testResult, setTestResult] = createSignal<{ ok: boolean; message: string } | null>(null);
  const [refreshingId, setRefreshingId] = createSignal<string | null>(null);
  const [togglingId, setTogglingId] = createSignal<string | null>(null);
  const [removingId, setRemovingId] = createSignal<string | null>(null);

  const accounts = createMemo<ChatGptPoolAccountItem[]>(() => {
    const s = props.status;
    if (!s) return [];
    if (s.accounts && s.accounts.length > 0) return s.accounts;
    if (s.connected) {
      return [
        {
          id: "workspace:chatgpt",
          status: s.status === "needs_reconnect" ? "needs_reconnect" : s.status === "error" ? "error" : "connected",
          email: s.email,
          label: s.email ?? s.accountId ?? "ChatGPT Account",
          accountId: s.accountId,
          plan: s.plan,
          authMethod: "codex_oauth",
          ownerUserId: "",
          ownerEmail: null,
          isMine: true,
          enabled: true,
          hasRefreshToken: s.hasRefreshToken,
          useCount: 0,
          errorCount: 0,
          lastUsedAt: null,
          rateLimitedUntil: null,
          expiresAt: s.expiresAt,
          lastRefreshAt: s.lastRefreshAt,
          lastError: s.lastError,
          updatedAt: s.updatedAt ?? 0,
        },
      ];
    }
    return [];
  });

  const poolSummary = () => props.status?.poolSummary;

  // Surface feedback after 1-click official SIWC web callback redirect
  onSettled(() => {
    const params = new URLSearchParams(window.location.search);
    const siwcStatus = params.get("chatgpt");
    const siwcEmail = params.get("chatgpt_email");
    const siwcErr = params.get("chatgpt_error");
    if (siwcStatus === "connected" || siwcErr) {
      if (siwcStatus === "connected") {
        props.onNotify(
          "success",
          "Added to ChatGPT review pool",
          siwcEmail ? `Signed in as ${siwcEmail}` : "Official Sign in with ChatGPT connected.",
        );
      } else if (siwcErr) {
        props.onNotify("error", "Sign in with ChatGPT failed", siwcErr);
      }
      params.delete("chatgpt");
      params.delete("chatgpt_email");
      params.delete("chatgpt_error");
      const nextSearch = params.toString();
      const nextUrl = `${window.location.pathname}${nextSearch ? `?${nextSearch}` : ""}${window.location.hash}`;
      window.history.replaceState(null, "", nextUrl);
    }
  });

  // Auto-open the add-account drawer when pool has zero connected accounts
  createEffect(
    () => accounts().length === 0 && !(props.status?.connected ?? false),
    (empty) => {
      if (empty) setSetupExpanded(true);
    },
  );

  const stopDevicePolling = () => {
    if (deviceTimer) {
      clearTimeout(deviceTimer);
      deviceTimer = undefined;
    }
    setDevicePolling(false);
  };

  onCleanup(stopDevicePolling);

  const applyStatus = (next: ChatGptConnectionStatus) => {
    props.onStatusChange(next);
  };

  const handleStartSiwc = async () => {
    setSiwcStarting(true);
    try {
      const flow = await startChatGptSiwc();
      if (flow.mode === "web_redirect") {
        // 1-click official web redirect back to admin.zeron.sh/connections/chatgpt/siwc/callback
        window.location.assign(flow.authorizeUrl);
        return;
      }
      setSiwcFlow(flow);
      setSiwcCallbackInput("");
      window.open(flow.authorizeUrl, "_blank", "noopener,noreferrer");
      props.onNotify(
        "default",
        "Opened official Sign in with ChatGPT",
        "Approve Zeron Admin, then paste the redirected 127.0.0.1 callback URL below.",
      );
    } catch (err) {
      props.onNotify(
        "error",
        "Failed to start Sign in with ChatGPT",
        err instanceof Error ? err.message : String(err),
      );
    } finally {
      setSiwcStarting(false);
    }
  };

  const handleCompleteSiwc = async (e: Event) => {
    e.preventDefault();
    const flow = siwcFlow();
    const raw = siwcCallbackInput().trim();
    if (!flow || !raw) return;
    setSiwcCompleting(true);
    try {
      const conn = await completeChatGptSiwc(raw, flow.stateToken);
      applyStatus(conn);
      setSiwcFlow(null);
      setSiwcCallbackInput("");
      setTestResult(null);
      setSetupExpanded(false);
      props.onNotify(
        "success",
        "Added ChatGPT account to review pool",
        "Signed in via official Sign in with ChatGPT.",
      );
    } catch (err) {
      props.onNotify(
        "error",
        "Sign in with ChatGPT failed",
        err instanceof Error ? err.message : String(err),
      );
    } finally {
      setSiwcCompleting(false);
    }
  };

  const handleStartOAuth = async () => {
    setOauthStarting(true);
    try {
      const flow = await startChatGptOAuth();
      setOauthFlow(flow);
      setCallbackInput("");
      window.open(flow.authorizeUrl, "_blank", "noopener,noreferrer");
      props.onNotify(
        "default",
        "Opened Codex OAuth sign-in",
        "Sign in, then paste the redirected localhost URL below.",
      );
    } catch (err) {
      props.onNotify(
        "error",
        "Failed to start Codex OAuth",
        err instanceof Error ? err.message : String(err),
      );
    } finally {
      setOauthStarting(false);
    }
  };

  const handleCompleteOAuth = async (e: Event) => {
    e.preventDefault();
    const flow = oauthFlow();
    const raw = callbackInput().trim();
    if (!flow || !raw) return;
    setOauthCompleting(true);
    try {
      const conn = await completeChatGptOAuth(raw, flow.stateToken);
      applyStatus(conn);
      setOauthFlow(null);
      setCallbackInput("");
      setTestResult(null);
      setSetupExpanded(false);
      props.onNotify(
        "success",
        "Added ChatGPT account to review pool",
        conn.email ? `Pool updated (${conn.accounts?.length ?? 1} account(s))` : "Credentials saved.",
      );
    } catch (err) {
      props.onNotify(
        "error",
        "OAuth completion failed",
        err instanceof Error ? err.message : String(err),
      );
    } finally {
      setOauthCompleting(false);
    }
  };

  const scheduleDevicePoll = (flow: {
    deviceAuthId: string;
    userCode: string;
    verificationUri: string;
    intervalSecs: number;
  }) => {
    stopDevicePolling();
    setDevicePolling(true);
    const delayMs = Math.max(3, flow.intervalSecs) * 1000;
    deviceTimer = setTimeout(async () => {
      try {
        const res = await pollChatGptDevice(flow.deviceAuthId, flow.userCode);
        if (res.state === "connected" && res.connection) {
          stopDevicePolling();
          setDeviceFlow(null);
          applyStatus(res.connection);
          setSetupExpanded(false);
          props.onNotify(
            "success",
            "Added ChatGPT account via device login",
            `Pool now has ${res.connection.accounts?.length ?? 1} connected account(s).`,
          );
          return;
        }
        if (res.state === "failed") {
          stopDevicePolling();
          props.onNotify("error", "Device login failed", res.error ?? "Authorization failed.");
          return;
        }
        if (deviceFlow()) {
          scheduleDevicePoll(flow);
        }
      } catch (err) {
        stopDevicePolling();
        props.onNotify(
          "error",
          "Device polling error",
          err instanceof Error ? err.message : String(err),
        );
      }
    }, delayMs);
  };

  const handleStartDevice = async () => {
    setDeviceStarting(true);
    try {
      const flow = await startChatGptDevice();
      setDeviceFlow(flow);
      void copyText(flow.userCode);
      scheduleDevicePoll(flow);
      props.onNotify(
        "default",
        "Device code ready",
        `Code ${flow.userCode} copied. Open the verification page to approve.`,
      );
    } catch (err) {
      props.onNotify(
        "error",
        "Could not start device flow",
        err instanceof Error ? err.message : String(err),
      );
    } finally {
      setDeviceStarting(false);
    }
  };

  const handleAuthJsonFile = async (e: Event) => {
    const input = e.currentTarget as HTMLInputElement;
    const file = input.files?.[0];
    if (!file) return;
    const text = await file.text();
    setAuthJsonDraft(text);
    input.value = "";
  };

  const handleUploadAuthJson = async (e: Event) => {
    e.preventDefault();
    const raw = authJsonDraft().trim();
    if (!raw) return;
    setUploadingJson(true);
    try {
      const conn = await uploadChatGptAuthJson(raw);
      applyStatus(conn);
      setAuthJsonDraft("");
      setTestResult(null);
      setSetupExpanded(false);
      props.onNotify(
        "success",
        "Imported Codex auth.json into pool",
        `Pool now has ${conn.accounts?.length ?? 1} connected account(s).`,
      );
    } catch (err) {
      props.onNotify(
        "error",
        "Import failed",
        err instanceof Error ? err.message : String(err),
      );
    } finally {
      setUploadingJson(false);
    }
  };

  const handleSaveApiKey = async (e: Event) => {
    e.preventDefault();
    const key = apiKeyDraft().trim();
    if (!key) return;
    setSavingApiKey(true);
    try {
      const conn = await saveOpenAiApiKey(key);
      applyStatus(conn);
      setApiKeyDraft("");
      props.onNotify("success", "OpenAI API key saved", "Encrypted in D1 as workspace fallback.");
    } catch (err) {
      props.onNotify(
        "error",
        "Could not save API key",
        err instanceof Error ? err.message : String(err),
      );
    } finally {
      setSavingApiKey(false);
    }
  };

  const handleTest = async (id?: string) => {
    setTestingId(id ?? "__primary__");
    setTestResult(null);
    try {
      const res = await testChatGptConnection(id);
      setTestResult({ ok: res.ok, message: res.message });
      props.onNotify(
        res.ok ? "success" : "error",
        res.ok ? "Connection healthy" : "Test failed",
        res.message,
      );
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      setTestResult({ ok: false, message: msg });
      props.onNotify("error", "Test failed", msg);
    } finally {
      setTestingId(null);
    }
  };

  const handleRefreshToken = async (id: string) => {
    setRefreshingId(id);
    try {
      const conn = await refreshChatGptConnection(id);
      applyStatus(conn);
      props.onNotify("success", "OAuth token refreshed");
    } catch (err) {
      props.onNotify(
        "error",
        "Token refresh failed",
        err instanceof Error ? err.message : String(err),
      );
    } finally {
      setRefreshingId(null);
    }
  };

  const handleToggleAccount = async (acc: ChatGptPoolAccountItem) => {
    setTogglingId(acc.id);
    try {
      const conn = await toggleChatGptPoolAccount(acc.id, !acc.enabled);
      applyStatus(conn);
      props.onNotify(
        "success",
        acc.enabled ? "Paused in review pool" : "Resumed in review pool",
        acc.email ?? acc.label,
      );
    } catch (err) {
      props.onNotify(
        "error",
        "Could not update account state",
        err instanceof Error ? err.message : String(err),
      );
    } finally {
      setTogglingId(null);
    }
  };

  const handleDisconnect = async (target: "chatgpt" | "openai_api", id?: string) => {
    setRemovingId(id ?? target);
    try {
      const conn = await disconnectChatGpt(target, id);
      applyStatus(conn);
      setTestResult(null);
      props.onNotify(
        "success",
        target === "openai_api" ? "OpenAI API key removed" : "ChatGPT account removed from pool",
      );
    } catch (err) {
      props.onNotify(
        "error",
        "Remove failed",
        err instanceof Error ? err.message : String(err),
      );
    } finally {
      setRemovingId(null);
    }
  };

  const statusTone = () => {
    const s = props.status;
    if (!s) return "neutral";
    const active = s.poolSummary?.activeAccounts ?? (s.connected ? 1 : 0);
    if (active > 0) return "success";
    if (s.openaiApiKey.configured) return "success";
    if (s.connected || s.status === "needs_reconnect" || s.status === "error") return "warning";
    return "neutral";
  };

  const statusLabel = () => {
    const s = props.status;
    if (!s) return "Checking…";
    const summary = s.poolSummary;
    if (summary && summary.totalAccounts > 0) {
      if (summary.activeAccounts > 0) {
        return `${summary.activeAccounts} active${summary.totalAccounts > summary.activeAccounts ? ` / ${summary.totalAccounts}` : ""}`;
      }
      if (summary.coolingDownAccounts > 0) return "Cooling down";
      if (summary.pausedAccounts > 0) return "All paused";
      return "Needs reconnect";
    }
    if (s.connected) return "Connected";
    if (s.openaiApiKey.configured) return "API key active";
    return "Not connected";
  };

  return (
    <div class="settings-card stack-md">
      {/* Header Row */}
      <div class="card-head-row">
        <div class="conn-row-left">
          <div class="conn-mini-icon conn-mini-icon-accent">
            <SparklesIcon size={15} />
          </div>
          <div>
            <h4 class="card-title">ChatGPT &amp; OpenAI Review Pool</h4>
            <p class="card-desc">
              PR reviews automatically load-balance (least-recently-used + failover) across all
              connected ChatGPT accounts from every Zeron Admin. Tokens are encrypted with
              AES-256-GCM and refreshed automatically.
            </p>
          </div>
        </div>

        <div class="row-gap">
          <span class={`status-pill status-pill-${statusTone()}`}>
            <span class="status-pill-dot" />
            {statusLabel()}
          </span>
          <Show when={props.status?.openaiApiKey.configured}>
            <span class="badge-muted mono" title="Fallback OpenAI API key configured">
              fallback {props.status?.openaiApiKey.hint}
            </span>
          </Show>
        </div>
      </div>

      {/* Shared Multi-Admin Pool Account List */}
      <Show when={accounts().length > 0}>
        <div class="gh-accounts-list">
          <For each={accounts()}>
            {(acc) => {
              const isCooling = () => Boolean(acc.rateLimitedUntil && acc.rateLimitedUntil > Date.now());
              return (
                <div class="conn-connected-bar gh-account-row">
                  <div class="conn-connected-identity">
                    <div>
                      <div class="gh-account-title-row">
                        <span class="conn-identity-name">{acc.email ?? acc.label}</span>
                        <Show when={acc.plan}>
                          {(plan) => <span class="badge-accent">{plan()}</span>}
                        </Show>
                        <span class="badge-muted">{authMethodLabel(acc.authMethod)}</span>
                        <Show when={!acc.enabled}>
                          <span class="badge-muted">paused</span>
                        </Show>
                        <Show when={isCooling()}>
                          <span class="badge-danger" title={acc.rateLimitedUntil ? formatUtcTimestamp(acc.rateLimitedUntil) : undefined}>
                            rate-limited
                          </span>
                        </Show>
                        <Show when={acc.status !== "connected"}>
                          <span class="badge-danger">
                            {acc.status === "needs_reconnect" ? "reconnect needed" : "error"}
                          </span>
                        </Show>
                      </div>
                      <div class="conn-identity-sub">
                        <Show when={acc.ownerEmail}>
                          {(owner) => <span>added by {owner()} · </span>}
                        </Show>
                        <span class="tabular">
                          {acc.useCount} review call{acc.useCount === 1 ? "" : "s"}
                        </span>
                        <Show when={acc.lastUsedAt}>
                          {(ts) => (
                            <span title={formatUtcTimestamp(ts())}>
                              {" "}
                              · used {formatRelativeTime(ts())}
                            </span>
                          )}
                        </Show>
                        <Show when={acc.expiresAt}>
                          {(exp) => (
                            <span title={formatUtcTimestamp(exp())}>
                              {" "}
                              · token {exp() > Date.now() ? `expires ${formatRelativeTime(exp())}` : "expired"}
                            </span>
                          )}
                        </Show>
                        <Show when={acc.lastError}>
                          {(err) => <span> · {err()}</span>}
                        </Show>
                      </div>
                    </div>
                  </div>

                  <div class="gh-account-actions">
                    <button
                      type="button"
                      class="btn btn-ghost btn-xs"
                      disabled={testingId() === acc.id}
                      onClick={() => void handleTest(acc.id)}
                    >
                      <CheckCircleIcon size={12} />
                      <span>{testingId() === acc.id ? "Testing…" : "Test"}</span>
                    </button>
                    <Show when={acc.hasRefreshToken}>
                      <button
                        type="button"
                        class="btn btn-ghost btn-xs"
                        disabled={refreshingId() === acc.id}
                        onClick={() => void handleRefreshToken(acc.id)}
                      >
                        <RefreshIcon size={12} class={refreshingId() === acc.id ? "spin" : undefined} />
                        <span>Refresh</span>
                      </button>
                    </Show>
                    <button
                      type="button"
                      class="btn btn-ghost btn-xs"
                      disabled={togglingId() === acc.id}
                      onClick={() => void handleToggleAccount(acc)}
                    >
                      <span>{acc.enabled ? "Pause" : "Resume"}</span>
                    </button>
                    <button
                      type="button"
                      class="btn btn-danger btn-xs"
                      disabled={removingId() === acc.id}
                      onClick={() => void handleDisconnect("chatgpt", acc.id)}
                    >
                      <TrashIcon size={12} />
                      <span>Remove</span>
                    </button>
                  </div>
                </div>
              );
            }}
          </For>
        </div>
      </Show>

      <Show when={testResult()}>
        {(res) => (
          <div
            class={{
              "inline-alert": true,
              "inline-alert-success": res().ok,
              "inline-alert-danger": !res().ok,
            }}
          >
            {res().message}
          </div>
        )}
      </Show>

      {/* Collapsible toggle when pool already has connected accounts */}
      <Show when={accounts().length > 0}>
        <button
          type="button"
          class="collapse-head-btn"
          onClick={() => setSetupExpanded((v) => !v)}
        >
          <ChevronRightIcon size={12} class={setupExpanded() ? "rot-90" : undefined} />
          <span>
            {setupExpanded()
              ? "Hide add-account options"
              : "Add another ChatGPT account to the pool or configure OpenAI API key fallback"}
          </span>
        </button>
      </Show>

      {/* Add Account / Fallback Auth Methods */}
      <Show when={accounts().length === 0 || setupExpanded()}>
        <div class="conn-auth-body stack-md">
          <div class="row-between">
            <span class="field-label">Connect account method</span>
            <SegmentedControl
              class="seg-sans"
              value={method()}
              onValueChange={(v) => {
                if (v) setMethod(v as ConnectMethod);
              }}
            >
              <SegmentedControlIndicator />
              <SegmentedControlItem value="siwc">Sign in with ChatGPT</SegmentedControlItem>
              <SegmentedControlItem value="device">Device &amp; auth.json</SegmentedControlItem>
              <SegmentedControlItem value="oauth">Codex OAuth</SegmentedControlItem>
              <SegmentedControlItem value="apikey">API Key</SegmentedControlItem>
            </SegmentedControl>
          </div>

          {/* Method 1: Official Sign in with ChatGPT (SIWC) */}
          <Show when={method() === "siwc"}>
            <Show
              when={poolSummary()?.siwcWebConfigured}
              fallback={
                <div class="oauth-steps">
                  <div class="oauth-step">
                    <span class="oauth-step-num">1</span>
                    <div class="oauth-step-body">
                      <div class="oauth-step-title">
                        Sign in with ChatGPT (Official Plan Usage OAuth)
                      </div>
                      <p class="oauth-step-desc">
                        Uses OpenAI&apos;s official{" "}
                        <code class="mono">auth.openai.com/api/accounts/authorize</code> flow with{" "}
                        <code class="mono">chatgpt.tokens.use.direct</code> to call{" "}
                        <code class="mono">api.openai.com/v1/responses</code> directly using your
                        ChatGPT Plus/Pro plan (no Codex backend WAF). After approving, copy the{" "}
                        <code class="mono">http://127.0.0.1:1455/auth/callback?…</code> URL from
                        the browser address bar.
                      </p>
                      <div class="oauth-step-actions">
                        <button
                          type="button"
                          class="btn btn-primary"
                          disabled={siwcStarting()}
                          onClick={() => void handleStartSiwc()}
                        >
                          <ExternalLinkIcon size={13} />
                          <span>
                            {siwcStarting()
                              ? "Preparing link…"
                              : siwcFlow()
                                ? "Re-open Sign in with ChatGPT"
                                : "Continue with ChatGPT"}
                          </span>
                        </button>
                        <Show when={siwcFlow()}>
                          {(flow) => (
                            <button
                              type="button"
                              class="btn btn-ghost"
                              onClick={() =>
                                void copyText(flow().authorizeUrl).then((ok) =>
                                  props.onNotify(
                                    ok ? "success" : "error",
                                    ok ? "Sign-in URL copied" : "Clipboard unavailable",
                                  ),
                                )
                              }
                            >
                              <CopyIcon size={13} />
                              <span>Copy link</span>
                            </button>
                          )}
                        </Show>
                      </div>
                    </div>
                  </div>

                  <div class={{ "oauth-step": true, "oauth-step-muted": !siwcFlow() }}>
                    <span class="oauth-step-num">2</span>
                    <div class="oauth-step-body">
                      <div class="oauth-step-title">Paste the callback URL to add to the pool</div>
                      <p class="oauth-step-desc">
                        OpenAI redirects to <code class="mono">127.0.0.1:1455</code> with your code
                        and issued <code class="mono">client_id</code> (<code class="mono">oaiapp_…</code>).
                        Paste the full address bar URL below.
                      </p>
                      <form class="oauth-complete-form" onSubmit={(e) => void handleCompleteSiwc(e)}>
                        <input
                          type="text"
                          class="field-input mono"
                          placeholder="http://127.0.0.1:1455/auth/callback?code=...&state=...&client_id=oaiapp_..."
                          value={siwcCallbackInput()}
                          disabled={!siwcFlow() || siwcCompleting()}
                          onInput={(e) => setSiwcCallbackInput(e.currentTarget.value)}
                        />
                        <button
                          type="submit"
                          class="btn btn-primary"
                          disabled={!siwcFlow() || !siwcCallbackInput().trim() || siwcCompleting()}
                        >
                          {siwcCompleting() ? "Adding account…" : "Add to pool"}
                        </button>
                      </form>
                      <Show when={poolSummary()?.siwcCallbackUrl}>
                        {(cbUrl) => (
                          <div class="field-hint">
                            Tip: Configure <code class="mono">OPENAI_SIWC_CLIENT_ID</code> on the
                            Worker with callback <code class="mono">{cbUrl()}</code> for 1-click
                            automatic web redirects (no URL copy-paste). For Codex-only models like{" "}
                            <code class="mono">gpt-6.2-sol</code>, connect at least one Codex Device
                            or Codex OAuth account too.
                          </div>
                        )}
                      </Show>
                    </div>
                  </div>
                </div>
              }
            >
              <div class="sub-panel stack-sm">
                <div class="oauth-step-title">Sign in with ChatGPT (1-Click Web OAuth)</div>
                <p class="oauth-step-desc">
                  Redirects directly to OpenAI&apos;s official Sign in with ChatGPT consent page and
                  adds your ChatGPT account to the shared PR review pool automatically.
                </p>
                <div class="oauth-step-actions">
                  <button
                    type="button"
                    class="btn btn-primary"
                    disabled={siwcStarting()}
                    onClick={() => void handleStartSiwc()}
                  >
                    <SparklesIcon size={13} />
                    <span>{siwcStarting() ? "Redirecting…" : "Sign in with ChatGPT"}</span>
                  </button>
                </div>
              </div>
            </Show>
          </Show>

          {/* Method 2: Codex Device Code & ~/.codex/auth.json Upload */}
          <Show when={method() === "device"}>
            <div class="settings-split-grid">
              <div class="sub-panel stack-sm">
                <div>
                  <div class="oauth-step-title">Codex Device Code (Recommended for gpt-6.2-sol)</div>
                  <p class="oauth-step-desc">
                    Zero URL copy-paste: approve the 8-character code in any browser to add an
                    account to the review pool.
                  </p>
                </div>

                <Show
                  when={deviceFlow()}
                  fallback={
                    <div>
                      <button
                        type="button"
                        class="btn btn-primary"
                        disabled={deviceStarting()}
                        onClick={() => void handleStartDevice()}
                      >
                        <SparklesIcon size={13} />
                        <span>{deviceStarting() ? "Requesting code…" : "Generate device code"}</span>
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
                          <span>Copy</span>
                        </button>
                        <a
                          href={flow().verificationUri}
                          target="_blank"
                          rel="noopener noreferrer"
                          class="btn btn-primary btn-xs"
                        >
                          <ExternalLinkIcon size={12} />
                          <span>Open verification page</span>
                        </a>
                        <button
                          type="button"
                          class="btn btn-ghost btn-xs"
                          onClick={() => {
                            stopDevicePolling();
                            setDeviceFlow(null);
                          }}
                        >
                          Cancel
                        </button>
                      </div>
                      <Show when={devicePolling()}>
                        <div class="device-poll-hint">Waiting for approval in browser…</div>
                      </Show>
                    </div>
                  )}
                </Show>
              </div>

              <div class="sub-panel stack-sm">
                <div>
                  <div class="oauth-step-title">Import ~/.codex/auth.json</div>
                  <p class="oauth-step-desc">
                    Already signed in with Codex CLI locally? Upload or paste your{" "}
                    <code class="mono">auth.json</code> to add that account to the pool.
                  </p>
                </div>
                <form class="stack-sm" onSubmit={(e) => void handleUploadAuthJson(e)}>
                  <div class="row-gap">
                    <label class="btn btn-xs">
                      <UploadIcon size={12} />
                      <span>Choose auth.json</span>
                      <input
                        type="file"
                        accept=".json,application/json"
                        class="sr-only"
                        onChange={(e) => void handleAuthJsonFile(e)}
                      />
                    </label>
                  </div>
                  <textarea
                    class="field-textarea mono"
                    rows={3}
                    placeholder='{"tokens":{"access_token":"...","refresh_token":"..."}}'
                    value={authJsonDraft()}
                    onInput={(e) => setAuthJsonDraft(e.currentTarget.value)}
                  />
                  <div>
                    <button
                      type="submit"
                      class="btn btn-primary btn-xs"
                      disabled={!authJsonDraft().trim() || uploadingJson()}
                    >
                      {uploadingJson() ? "Importing…" : "Add to pool"}
                    </button>
                  </div>
                </form>
              </div>
            </div>
          </Show>

          {/* Method 3: Codex Browser OAuth PKCE */}
          <Show when={method() === "oauth"}>
            <div class="oauth-steps">
              <div class="oauth-step">
                <span class="oauth-step-num">1</span>
                <div class="oauth-step-body">
                  <div class="oauth-step-title">Authorize with Codex OAuth</div>
                  <p class="oauth-step-desc">
                    Signs into the Codex Responses backend (supports all Codex models including{" "}
                    <code class="mono">gpt-6.2-sol</code>). After approving, copy the{" "}
                    <code class="mono">http://localhost:1455/auth/callback?code=…</code> URL from
                    your browser.
                  </p>
                  <div class="oauth-step-actions">
                    <button
                      type="button"
                      class="btn btn-primary"
                      disabled={oauthStarting()}
                      onClick={() => void handleStartOAuth()}
                    >
                      <ExternalLinkIcon size={13} />
                      <span>
                        {oauthStarting()
                          ? "Generating link…"
                          : oauthFlow()
                            ? "Re-open Codex Sign-In"
                            : "Open Codex Sign-In"}
                      </span>
                    </button>
                    <Show when={oauthFlow()}>
                      {(flow) => (
                        <button
                          type="button"
                          class="btn btn-ghost"
                          onClick={() =>
                            void copyText(flow().authorizeUrl).then((ok) =>
                              props.onNotify(
                                ok ? "success" : "error",
                                ok ? "Authorize URL copied" : "Clipboard unavailable",
                              ),
                            )
                          }
                        >
                          <CopyIcon size={13} />
                          <span>Copy link</span>
                        </button>
                      )}
                    </Show>
                  </div>
                </div>
              </div>

              <div class={{ "oauth-step": true, "oauth-step-muted": !oauthFlow() }}>
                <span class="oauth-step-num">2</span>
                <div class="oauth-step-body">
                  <div class="oauth-step-title">Paste the callback URL to add to the pool</div>
                  <p class="oauth-step-desc">
                    Copy the full URL from your browser&apos;s address bar after signing in and
                    paste it below.
                  </p>
                  <form class="oauth-complete-form" onSubmit={(e) => void handleCompleteOAuth(e)}>
                    <input
                      type="text"
                      class="field-input mono"
                      placeholder="http://localhost:1455/auth/callback?code=...&state=..."
                      value={callbackInput()}
                      disabled={!oauthFlow() || oauthCompleting()}
                      onInput={(e) => setCallbackInput(e.currentTarget.value)}
                    />
                    <button
                      type="submit"
                      class="btn btn-primary"
                      disabled={!oauthFlow() || !callbackInput().trim() || oauthCompleting()}
                    >
                      {oauthCompleting() ? "Verifying…" : "Add to pool"}
                    </button>
                  </form>
                </div>
              </div>
            </div>
          </Show>

          {/* Method 4: OpenAI Platform API Key Fallback */}
          <Show when={method() === "apikey"}>
            <div class="sub-panel stack-sm">
              <div class="row-between">
                <div>
                  <div class="oauth-step-title">OpenAI Platform API Key (Optional Fallback)</div>
                  <p class="oauth-step-desc">
                    Used automatically only if every pooled ChatGPT account is rate-limited or
                    unavailable.
                  </p>
                </div>
                <Show when={props.status?.openaiApiKey.configured}>
                  <span class="status-pill status-pill-success">
                    <span class="status-pill-dot" />
                    {props.status?.openaiApiKey.hint ?? "sk-…"}
                  </span>
                </Show>
              </div>

              <form class="oauth-complete-form" onSubmit={(e) => void handleSaveApiKey(e)}>
                <input
                  type="password"
                  class="field-input mono"
                  placeholder="sk-proj-..."
                  value={apiKeyDraft()}
                  onInput={(e) => setApiKeyDraft(e.currentTarget.value)}
                />
                <button
                  type="submit"
                  class="btn btn-primary"
                  disabled={!apiKeyDraft().trim() || savingApiKey()}
                >
                  <KeyIcon size={13} />
                  <span>{savingApiKey() ? "Saving…" : "Save API key"}</span>
                </button>
                <Show when={props.status?.openaiApiKey.configured}>
                  <button
                    type="button"
                    class="btn btn-danger"
                    disabled={removingId() === "openai_api"}
                    onClick={() => void handleDisconnect("openai_api")}
                  >
                    Remove
                  </button>
                </Show>
              </form>
            </div>
          </Show>
        </div>
      </Show>
    </div>
  );
}
