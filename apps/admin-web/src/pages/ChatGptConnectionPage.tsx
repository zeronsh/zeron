import {
  SegmentedControl,
  SegmentedControlIndicator,
  SegmentedControlItem,
} from "@ui-sdk/solid/segmented-control";
import { Tooltip, TooltipContent, TooltipTrigger } from "@ui-sdk/solid/tooltip";
import { createSignal, onCleanup, onSettled, Show } from "solid-js";
import {
  completeChatGptOAuth,
  disconnectChatGpt,
  fetchChatGptConnection,
  pollChatGptDevice,
  refreshChatGptConnection,
  saveOpenAiApiKey,
  startChatGptDevice,
  startChatGptOAuth,
  testChatGptConnection,
  uploadChatGptAuthJson,
} from "../api";
import { copyText, formatRelativeTime, formatUtcTimestamp } from "../format";
import {
  CheckCircleIcon,
  CopyIcon,
  ExternalLinkIcon,
  KeyIcon,
  MenuIcon,
  RefreshIcon,
  SparklesIcon,
  TrashIcon,
  UploadIcon,
} from "../icons";
import type { ChatGptConnectionStatus } from "../types";

interface ChatGptConnectionPageProps {
  onStatusChange?: (status: ChatGptConnectionStatus) => void;
  onOpenMobileNav: () => void;
  onNotify: (kind: "default" | "success" | "error", title: string, description?: string) => void;
}

type ConnectMethod = "oauth" | "device" | "apikey";

export function ChatGptConnectionPage(props: ChatGptConnectionPageProps) {
  const [status, setStatus] = createSignal<ChatGptConnectionStatus | null>(null);
  const [loading, setLoading] = createSignal(true);
  const [method, setMethod] = createSignal<ConnectMethod>("oauth");

  // OAuth PKCE browser flow state
  const [oauthFlow, setOauthFlow] = createSignal<{
    authorizeUrl: string;
    redirectUri: string;
    stateToken: string;
    expiresAt: number;
  } | null>(null);
  const [oauthStarting, setOauthStarting] = createSignal(false);
  const [callbackInput, setCallbackInput] = createSignal("");
  const [oauthCompleting, setOauthCompleting] = createSignal(false);

  // Device flow state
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

  // Action busy states
  const [testing, setTesting] = createSignal(false);
  const [testResult, setTestResult] = createSignal<{ ok: boolean; message: string } | null>(null);
  const [refreshingToken, setRefreshingToken] = createSignal(false);
  const [disconnecting, setDisconnecting] = createSignal(false);

  const stopDevicePolling = () => {
    if (deviceTimer) {
      clearTimeout(deviceTimer);
      deviceTimer = undefined;
    }
    setDevicePolling(false);
  };

  onCleanup(stopDevicePolling);

  const applyStatus = (next: ChatGptConnectionStatus) => {
    setStatus(next);
    props.onStatusChange?.(next);
  };

  const loadStatus = async () => {
    setLoading(true);
    try {
      const data = await fetchChatGptConnection();
      applyStatus(data);
    } catch (err) {
      props.onNotify(
        "error",
        "Could not load ChatGPT status",
        err instanceof Error ? err.message : String(err),
      );
    } finally {
      setLoading(false);
    }
  };

  onSettled(() => {
    void loadStatus();
  });

  const handleStartOAuth = async () => {
    setOauthStarting(true);
    try {
      const flow = await startChatGptOAuth();
      setOauthFlow(flow);
      setCallbackInput("");
      window.open(flow.authorizeUrl, "_blank", "noopener,noreferrer");
      props.onNotify(
        "default",
        "Opened ChatGPT sign-in",
        "Sign in, then paste the redirected localhost URL below.",
      );
    } catch (err) {
      props.onNotify(
        "error",
        "Failed to start ChatGPT OAuth",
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
      props.onNotify(
        "success",
        "ChatGPT connected",
        conn.email ? `Signed in as ${conn.email}` : "OAuth credentials saved.",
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
          props.onNotify(
            "success",
            "ChatGPT connected via device login",
            res.connection.email ?? undefined,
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
      props.onNotify(
        "success",
        "Imported Codex auth.json",
        conn.email ? `Connected as ${conn.email}` : "Credentials encrypted and stored.",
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
      props.onNotify("success", "OpenAI API key saved", "Encrypted in D1 as fallback provider.");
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

  const handleTest = async () => {
    setTesting(true);
    setTestResult(null);
    try {
      const res = await testChatGptConnection();
      setTestResult({ ok: res.ok, message: res.message });
      props.onNotify(res.ok ? "success" : "error", res.ok ? "Connection healthy" : "Test failed", res.message);
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      setTestResult({ ok: false, message: msg });
      props.onNotify("error", "Test failed", msg);
    } finally {
      setTesting(false);
    }
  };

  const handleRefreshToken = async () => {
    setRefreshingToken(true);
    try {
      const conn = await refreshChatGptConnection();
      applyStatus(conn);
      props.onNotify("success", "OAuth token refreshed");
    } catch (err) {
      props.onNotify(
        "error",
        "Token refresh failed",
        err instanceof Error ? err.message : String(err),
      );
    } finally {
      setRefreshingToken(false);
    }
  };

  const handleDisconnect = async (target: "chatgpt" | "openai_api") => {
    setDisconnecting(true);
    try {
      const conn = await disconnectChatGpt(target);
      applyStatus(conn);
      setTestResult(null);
      props.onNotify(
        "success",
        target === "chatgpt" ? "ChatGPT disconnected" : "OpenAI API key removed",
      );
    } catch (err) {
      props.onNotify(
        "error",
        "Disconnect failed",
        err instanceof Error ? err.message : String(err),
      );
    } finally {
      setDisconnecting(false);
    }
  };

  const statusTone = () => {
    const s = status();
    if (!s) return "neutral";
    if (s.connected) return "success";
    if (s.status === "needs_reconnect" || s.status === "error") return "warning";
    return "neutral";
  };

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
            <h1 class="page-title">ChatGPT</h1>
            <span class="page-crumb-sep" aria-hidden="true">/</span>
            <span class="page-crumb-sub">Connection</span>
          </div>
        </div>

        <div class="page-header-right">
          <Show when={status()?.connected || status()?.openaiApiKey.configured}>
            <button
              type="button"
              class="btn"
              disabled={testing()}
              onClick={() => void handleTest()}
            >
              <CheckCircleIcon size={13} />
              <span>{testing() ? "Testing…" : "Test connection"}</span>
            </button>
          </Show>
          <Tooltip delay={350}>
            <TooltipTrigger
              render={(tProps) => (
                <button
                  {...tProps}
                  type="button"
                  class="btn btn-ghost btn-icon"
                  aria-label="Refresh connection status"
                  onClick={() => void loadStatus()}
                >
                  <RefreshIcon size={14} class={loading() ? "spin" : undefined} />
                </button>
              )}
            />
            <TooltipContent side="bottom">Refresh</TooltipContent>
          </Tooltip>
        </div>
      </header>

      <div class="settings-scroll">
        <div class="settings-container">
          {/* Connection Status Hero Card */}
          <section class="conn-hero">
            <div class="conn-hero-main">
              <div class="conn-hero-icon">
                <SparklesIcon size={18} />
              </div>
              <div class="conn-hero-body">
                <div class="conn-hero-title-row">
                  <h2 class="conn-hero-title">ChatGPT Workspace Account</h2>
                  <span class={`status-pill status-pill-${statusTone()}`}>
                    <span class="status-pill-dot" />
                    {loading()
                      ? "Checking…"
                      : status()?.connected
                        ? "Connected"
                        : status()?.status === "needs_reconnect"
                          ? "Needs reconnect"
                          : status()?.status === "error"
                            ? "Error"
                            : "Not connected"}
                  </span>
                </div>
                <p class="conn-hero-desc">
                  Powers Zeron Admin&apos;s PR Review Harness (Durable Object analyzer, domain
                  specialists, and false-positive verifier). Tokens are encrypted with AES-256-GCM
                  and refreshed automatically.
                </p>

                <Show when={status()?.connected}>
                  <div class="conn-meta-grid">
                    <div class="conn-meta-item">
                      <span class="conn-meta-label">Account</span>
                      <span class="conn-meta-value">{status()?.email ?? "ChatGPT OAuth"}</span>
                    </div>
                    <Show when={status()?.plan}>
                      <div class="conn-meta-item">
                        <span class="conn-meta-label">Plan</span>
                        <span class="conn-meta-value">{status()?.plan}</span>
                      </div>
                    </Show>
                    <Show when={status()?.accountId}>
                      <div class="conn-meta-item">
                        <span class="conn-meta-label">Account ID</span>
                        <span class="conn-meta-value mono">{status()?.accountId}</span>
                      </div>
                    </Show>
                    <Show when={status()?.expiresAt}>
                      <div class="conn-meta-item">
                        <span class="conn-meta-label">Token expiry</span>
                        <span
                          class="conn-meta-value tabular"
                          title={formatUtcTimestamp(status()!.expiresAt!)}
                        >
                          {formatRelativeTime(status()!.expiresAt!)}
                        </span>
                      </div>
                    </Show>
                  </div>
                </Show>

                <Show when={status()?.lastError}>
                  <div class="inline-alert inline-alert-danger">{status()!.lastError}</div>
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
              </div>
            </div>

            <Show when={status()?.connected}>
              <div class="conn-hero-actions">
                <Show when={status()?.hasRefreshToken}>
                  <button
                    type="button"
                    class="btn"
                    disabled={refreshingToken()}
                    onClick={() => void handleRefreshToken()}
                  >
                    <RefreshIcon size={13} class={refreshingToken() ? "spin" : undefined} />
                    <span>{refreshingToken() ? "Refreshing…" : "Refresh token"}</span>
                  </button>
                </Show>
                <button
                  type="button"
                  class="btn btn-danger"
                  disabled={disconnecting()}
                  onClick={() => void handleDisconnect("chatgpt")}
                >
                  <TrashIcon size={13} />
                  <span>Disconnect</span>
                </button>
              </div>
            </Show>
          </section>

          {/* Sign-In Method Picker */}
          <section class="settings-section">
            <div class="settings-section-head">
              <div>
                <h3 class="settings-section-title">Connect ChatGPT</h3>
                <p class="settings-section-desc">
                  Choose how to authenticate ChatGPT or configure an optional OpenAI API key
                  fallback.
                </p>
              </div>
              <SegmentedControl
                value={method()}
                onValueChange={(v) => {
                  if (v) setMethod(v as ConnectMethod);
                }}
              >
                <SegmentedControlIndicator />
                <SegmentedControlItem value="oauth">Browser Sign-In</SegmentedControlItem>
                <SegmentedControlItem value="device">Device &amp; auth.json</SegmentedControlItem>
                <SegmentedControlItem value="apikey">OpenAI API Key</SegmentedControlItem>
              </SegmentedControl>
            </div>

            {/* Method 1: OAuth PKCE Browser Flow */}
            <Show when={method() === "oauth"}>
              <div class="settings-card">
                <div class="oauth-steps">
                  <div class="oauth-step">
                    <span class="oauth-step-num">1</span>
                    <div class="oauth-step-body">
                      <div class="oauth-step-title">Authorize with your ChatGPT account</div>
                      <p class="oauth-step-desc">
                        Starts an OpenAI PKCE sign-in using the official Codex OAuth client. After
                        approving, your browser will redirect to{" "}
                        <code class="mono">http://localhost:1455/auth/callback?code=…</code> (the
                        page won&apos;t load — that&apos;s expected).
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
                              ? "Generating sign-in link…"
                              : oauthFlow()
                                ? "Re-open ChatGPT Sign-In"
                                : "Sign in with ChatGPT"}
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
                      <div class="oauth-step-title">Paste the callback URL to finish</div>
                      <p class="oauth-step-desc">
                        Copy the full URL from your browser&apos;s address bar after signing in and
                        paste it here.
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
                          {oauthCompleting() ? "Verifying…" : "Complete sign-in"}
                        </button>
                      </form>
                    </div>
                  </div>
                </div>
              </div>
            </Show>

            {/* Method 2: Device Code & ~/.codex/auth.json Upload */}
            <Show when={method() === "device"}>
              <div class="settings-split-grid">
                <div class="settings-card">
                  <div class="card-head">
                    <h4 class="card-title">OpenAI Device Code</h4>
                    <p class="card-desc">
                      Approve from any browser without copying a localhost callback URL.
                    </p>
                  </div>

                  <Show
                    when={deviceFlow()}
                    fallback={
                      <button
                        type="button"
                        class="btn btn-primary"
                        disabled={deviceStarting()}
                        onClick={() => void handleStartDevice()}
                      >
                        <SparklesIcon size={13} />
                        <span>{deviceStarting() ? "Requesting code…" : "Generate device code"}</span>
                      </button>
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
                            <span>Open verification page</span>
                          </a>
                          <button
                            type="button"
                            class="btn btn-ghost"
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

                <div class="settings-card">
                  <div class="card-head">
                    <h4 class="card-title">Import ~/.codex/auth.json</h4>
                    <p class="card-desc">
                      Already signed in with Codex CLI locally? Upload or paste your{" "}
                      <code class="mono">auth.json</code> file directly.
                    </p>
                  </div>
                  <form class="stack-sm" onSubmit={(e) => void handleUploadAuthJson(e)}>
                    <div class="row-gap">
                      <label class="btn">
                        <UploadIcon size={13} />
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
                      rows={4}
                      placeholder='{"tokens":{"access_token":"...","refresh_token":"..."}}'
                      value={authJsonDraft()}
                      onInput={(e) => setAuthJsonDraft(e.currentTarget.value)}
                    />
                    <div>
                      <button
                        type="submit"
                        class="btn btn-primary"
                        disabled={!authJsonDraft().trim() || uploadingJson()}
                      >
                        {uploadingJson() ? "Importing…" : "Import credentials"}
                      </button>
                    </div>
                  </form>
                </div>
              </div>
            </Show>

            {/* Method 3: OpenAI Platform API Key Fallback */}
            <Show when={method() === "apikey"}>
              <div class="settings-card">
                <div class="card-head">
                  <div class="card-head-row">
                    <div>
                      <h4 class="card-title">OpenAI Platform API Key (Optional Fallback)</h4>
                      <p class="card-desc">
                        Used automatically if ChatGPT OAuth is unavailable or if Cloudflare Worker
                        egress to <code class="mono">chatgpt.com</code> is challenged.
                      </p>
                    </div>
                    <Show when={status()?.openaiApiKey.configured}>
                      <span class="status-pill status-pill-success">
                        <span class="status-pill-dot" />
                        Configured ({status()?.openaiApiKey.hint ?? "sk-…"})
                      </span>
                    </Show>
                  </div>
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
                  <Show when={status()?.openaiApiKey.configured}>
                    <button
                      type="button"
                      class="btn btn-danger"
                      disabled={disconnecting()}
                      onClick={() => void handleDisconnect("openai_api")}
                    >
                      Remove
                    </button>
                  </Show>
                </form>
              </div>
            </Show>
          </section>
        </div>
      </div>
    </div>
  );
}
