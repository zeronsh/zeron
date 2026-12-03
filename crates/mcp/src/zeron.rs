//! The engine client: a thin, reconnecting wrapper over `zeron_rpc` with the
//! snapshot/resolve helpers the tools share.
//!
//! Watch streams are the engine's only read surface for chats, devices,
//! spaces, sessions, and transcripts — there is no one-shot "get" RPC. A
//! snapshot here is "subscribe, take the first item, drop" (drop cancels
//! server-side), which is exactly what the sidebar does on attach.

use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, anyhow, bail};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::Mutex;
use zeron_doc::{
    SessionCommandPayload, SessionMessageEntry, TranscriptFrame, TranscriptWindow,
    TranscriptWindowInfo, apply_transcript_frame,
};
use zeron_proto::{
    Chat, Device, HarnessId, Model, ReasoningLevel, Session, SessionStatus, Space, SteeringMode,
};
use zeron_rpc::{RpcClient, RpcError, RpcSubscription, connect_ipc_as_agent, methods};

/// First-item wait for a watch snapshot. Localhost; the engine answers
/// watch attaches in milliseconds unless it is still assembling stores.
const SNAPSHOT_TIMEOUT: Duration = Duration::from_secs(15);
/// How long a read waits on a chat's host before settling for this engine's
/// replica. A sleeping Cloud machine is never woken by a read (only sends
/// wake one), so a dark host must cost a read seconds, not the call.
const HOST_READ_TIMEOUT: Duration = Duration::from_secs(5);
/// Gap between resubscribes when a watch stream ends at a lifecycle
/// boundary (chat2 cutover etc.) — the same contract the UI follows.
const RESUBSCRIBE_DELAY: Duration = Duration::from_millis(300);

/// How long a transcript read may take. A full read of a long chat crosses
/// the relay at the uplink's speed.
const TRANSCRIPT_TIMEOUT: Duration = Duration::from_secs(60);

/// Which chat this server speaks for, when the engine injected it into a
/// harness. Unset when a human runs `zeron mcp` from a terminal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Origin {
    pub chat_id: Option<String>,
    pub device_id: Option<String>,
    /// The host launched the agent without its own subagent tools
    /// ([`zeron_proto::McpServer::SIDE_CHATS_ONLY_ENV`]).
    pub side_chats_only: bool,
    /// The agent's runtime brings it back on its own as background work
    /// ends, so it may say it waits on that work
    /// ([`zeron_proto::McpServer::WAITS_ON_BACKGROUND_ENV`]).
    pub waits_on_background: bool,
    /// Orchestrators is on where the engine is
    /// ([`zeron_proto::McpServer::ORCHESTRATION_ENV`]): orchestration's tools
    /// and role prompts are offered. Off, the server is as it is without it.
    pub orchestration: bool,
    /// How the host wants this agent to delegate
    /// ([`zeron_proto::McpServer::ASYNC_DELEGATION_ENV`]).
    pub delegation: Delegation,
    /// When true, `tools/list` on the MCP endpoint exposes only the 2-tool
    /// compact discovery/call bridge (`zeron_discover` + `zeron_call`, ~850 B
    /// total instead of 58 tools / ~45 KB). Used for sandboxed harnesses whose
    /// shell cannot reach loopback TCP directly (e.g. Codex under Seatbelt).
    /// CLI callers sending `X-Zeron-Cli: 1` always receive the full tool list.
    pub compact_bridge: bool,
    /// Effective access mode of the originating run.
    pub access: zeron_proto::AccessMode,
    /// Trusted run working directory on this host (used to resolve relative
    /// paths for `show_image` / `show_visual` and scope pooled stdio launches).
    pub cwd: Option<String>,
    /// Whether this grant may dispatch external MCP server tools through
    /// Zeron's pooled bridge (`zeron_call(mcp)`, `mcp_call`, `/mcp/pool/call`).
    ///
    /// Fail-closed: `false` whenever Zeron's MCP server is pre-approved under
    /// a restricted access policy (e.g. sandboxed Codex with
    /// `access != FullAccess`), so external tools must instead run through
    /// directly attached approval-aware MCP servers.
    pub allow_external_pool_calls: bool,
}

impl Default for Origin {
    fn default() -> Self {
        Self {
            chat_id: None,
            device_id: None,
            side_chats_only: false,
            waits_on_background: false,
            orchestration: false,
            delegation: Delegation::Off,
            compact_bridge: false,
            access: zeron_proto::AccessMode::FullAccess,
            cwd: None,
            allow_external_pool_calls: true,
        }
    }
}

impl Origin {
    /// Fail-closed check for whether this origin may invoke external MCP tools
    /// through Zeron's pooled dispatch endpoints (`zeron_call(mcp)`,
    /// `mcp_call`, `/mcp/pool/call`).
    pub fn allows_external_pool_calls(&self) -> bool {
        self.allow_external_pool_calls
            && (!self.compact_bridge || self.access == zeron_proto::AccessMode::FullAccess)
    }
}

/// How an agent works with others (Settings → General).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Delegation {
    /// It waits for a child inside its turn, and messages any chat.
    #[default]
    Off,
    /// It hands work to children in the background, works with them alone,
    /// and is woken with their results.
    Parent,
    /// It is such a child: its final reply is its result.
    Child,
}

impl Delegation {
    pub fn env_value(self) -> Option<&'static str> {
        match self {
            Delegation::Off => None,
            Delegation::Parent => Some("parent"),
            Delegation::Child => Some("child"),
        }
    }

    fn from_env_value(value: Option<&str>) -> Self {
        match value {
            Some("parent") => Delegation::Parent,
            Some("child") => Delegation::Child,
            _ => Delegation::Off,
        }
    }
}

impl Origin {
    pub fn from_env() -> Self {
        let read = |key: &str| {
            std::env::var(key)
                .ok()
                .map(|v| v.trim().to_owned())
                .filter(|v| !v.is_empty())
        };
        Self {
            chat_id: read("ZERON_CHAT_ID"),
            device_id: read("ZERON_DEVICE_ID"),
            side_chats_only: read(zeron_proto::McpServer::SIDE_CHATS_ONLY_ENV).as_deref()
                == Some("1"),
            waits_on_background: read(zeron_proto::McpServer::WAITS_ON_BACKGROUND_ENV)
                .as_deref()
                == Some("1"),
            orchestration: read(zeron_proto::McpServer::ORCHESTRATION_ENV).as_deref() == Some("1"),
            delegation: Delegation::from_env_value(
                read(zeron_proto::McpServer::ASYNC_DELEGATION_ENV).as_deref(),
            ),
            compact_bridge: false,
            access: zeron_proto::AccessMode::FullAccess,
            cwd: std::env::current_dir()
                .ok()
                .map(|p| p.to_string_lossy().into_owned()),
            allow_external_pool_calls: read("ZERON_RESTRICT_EXTERNAL_POOL").as_deref() != Some("1"),
        }
    }
}

/// A dial failure as an RPC error.
fn transport(error: anyhow::Error) -> RpcError {
    RpcError::Transport(format!("{error:#}"))
}

/// `ListHarnesses` row — the engine's `HarnessDescriptor`, re-declared here
/// so this crate does not link the engine.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HarnessInfo {
    pub id: HarnessId,
    pub name: String,
    #[serde(default)]
    pub supports_steering: bool,
    #[serde(default = "default_steering_mode")]
    pub steering_mode: SteeringMode,
    #[serde(default)]
    pub reasoning_levels: Vec<ReasoningLevel>,
    #[serde(default = "default_true")]
    pub installed: bool,
    #[serde(default)]
    pub enabled: Option<bool>,
    #[serde(default)]
    pub access_modes: Vec<zeron_proto::AccessMode>,
    #[serde(default)]
    pub supports_plan: bool,
    /// Whether a login for this harness is present on the device, from
    /// `ListAgentAccounts`. `None` = not asked or not answerable. Advisory:
    /// detection does not see every credential source (an API key in the
    /// environment, say), so only an explicit `false` counts against a harness.
    #[serde(skip)]
    pub signed_in: Option<bool>,
}

fn default_true() -> bool {
    true
}

fn default_steering_mode() -> SteeringMode {
    SteeringMode::TurnBoundary
}

impl HarnessInfo {
    /// Offered on this device: installed and not switched off in Settings.
    pub fn available(&self) -> bool {
        self.installed && self.enabled.unwrap_or(true)
    }

    /// Ready to take work: installed, enabled, and not known to be signed out.
    /// What an agent picking a delegate should choose from.
    pub fn connected(&self) -> bool {
        self.available() && self.signed_in != Some(false)
    }

    /// Can take a prompt inside the running turn (the composer's "Steer").
    pub fn steers_mid_turn(&self) -> bool {
        self.supports_steering && self.steering_mode == SteeringMode::StepBoundary
    }
}

/// Why a `wait_for_turn` returned.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum TurnOutcome {
    /// The chat finished a turn (or was already idle with nothing pending).
    Completed,
    /// The agent asked a question and is blocked on `respond_to_input`.
    AwaitingInput,
    /// The run failed.
    Errored,
    /// The native turn was interrupted; no success receipt was produced.
    Interrupted,
    /// The deadline passed with the chat still working (or never starting).
    TimedOut,
}

pub struct Zeron {
    /// Engine IPC port; `None` = wrapped client only (no redial).
    port: Option<u16>,
    /// Data dir whose `ipc-token` authenticates each (re)dial.
    data_dir: Option<std::path::PathBuf>,
    origin: Origin,
    rpc: Mutex<Option<Arc<RpcClient>>>,
}

impl Zeron {
    /// Lazy dialer: nothing connects until the first tool call, so `zeron
    /// mcp` starts (and answers `initialize`) even before the engine is up.
    /// Every (re)dial re-reads the engine's agent-scoped IPC token
    /// ([`connect_ipc_as_agent`]).
    pub fn new(port: u16, data_dir: Option<std::path::PathBuf>, origin: Origin) -> Self {
        Self {
            port: Some(port),
            data_dir,
            origin,
            rpc: Mutex::new(None),
        }
    }

    /// Wrap an already-connected client (tests, in-process embedding).
    pub fn with_client(client: RpcClient, origin: Origin) -> Self {
        Self {
            port: None,
            data_dir: None,
            origin,
            rpc: Mutex::new(Some(Arc::new(client))),
        }
    }

    pub fn origin(&self) -> &Origin {
        &self.origin
    }

    async fn client(&self) -> anyhow::Result<Arc<RpcClient>> {
        let mut slot = self.rpc.lock().await;
        if let Some(client) = slot.as_ref() {
            return Ok(client.clone());
        }
        let Some(port) = self.port else {
            bail!("engine connection closed");
        };
        // The agent-scoped token only: this server speaks for an agent.
        let client = connect_ipc_as_agent(port, self.data_dir.as_deref())
            .await
            .map_err(|e| {
                anyhow!(
                    "no Zeron engine reachable at ws://127.0.0.1:{port} ({e}) — is Zeron running?"
                )
            })?;
        let client = Arc::new(client);
        *slot = Some(client.clone());
        Ok(client)
    }

    async fn forget_client(&self) {
        self.rpc.lock().await.take();
    }

    /// Unary call with one reconnect on a closed socket (the engine
    /// restarted underneath a long-lived agent session).
    pub async fn call(&self, method: &str, params: Value) -> anyhow::Result<Value> {
        let client = self.client().await?;
        match client.call(method, params.clone()).await {
            Err(RpcError::Closed) => {
                self.forget_client().await;
                let client = self.client().await?;
                client
                    .call(method, params)
                    .await
                    .map_err(|e| anyhow!("{method}: {e}"))
            }
            other => other.map_err(|e| anyhow!("{method}: {e}")),
        }
    }

    /// Open a watch stream (reconnecting once if the socket is gone).
    pub async fn subscribe(&self, method: &str, params: Value) -> anyhow::Result<RpcSubscription> {
        let client = self.client().await?;
        match client.subscribe_scoped(method, params.clone()).await {
            Err(RpcError::Closed) => {
                self.forget_client().await;
                let client = self.client().await?;
                client
                    .subscribe_scoped(method, params)
                    .await
                    .map_err(|e| anyhow!("{method}: {e}"))
            }
            other => other.map_err(|e| anyhow!("{method}: {e}")),
        }
    }

    /// [`Self::call`] keeping the engine's error as is, so a tool can show
    /// a `Failed` message in its own words (no method prefix) and tell an
    /// engine that lacks the method apart.
    pub async fn call_rpc(&self, method: &str, params: Value) -> Result<Value, RpcError> {
        let client = self.client().await.map_err(transport)?;
        match client.call(method, params.clone()).await {
            Err(RpcError::Closed) => {
                self.forget_client().await;
                let client = self.client().await.map_err(transport)?;
                client.call(method, params).await
            }
            other => other,
        }
    }

    /// A watch stream acknowledged by the engine before it returns, so an
    /// engine without the method answers `UnknownMethod` instead of a
    /// silent stream (reconnecting once if the socket is gone).
    pub async fn subscribe_checked(
        &self,
        method: &str,
        params: Value,
    ) -> Result<RpcSubscription, RpcError> {
        let client = self.client().await.map_err(transport)?;
        match client.subscribe_checked(method, params.clone()).await {
            Err(RpcError::Closed) => {
                self.forget_client().await;
                let client = self.client().await.map_err(transport)?;
                client.subscribe_checked(method, params).await
            }
            other => other,
        }
    }

    /// First item of a watch stream, then cancel it.
    pub async fn snapshot(&self, method: &str, params: Value) -> anyhow::Result<Value> {
        let mut rx = self.subscribe(method, params).await?;
        match tokio::time::timeout(SNAPSHOT_TIMEOUT, rx.recv()).await {
            Ok(Some(item)) => Ok(item),
            Ok(None) => bail!("{method}: stream ended before its first snapshot"),
            Err(_) => bail!(
                "{method}: no snapshot within {}s",
                SNAPSHOT_TIMEOUT.as_secs()
            ),
        }
    }

    async fn snapshot_as<T: serde::de::DeserializeOwned>(
        &self,
        method: &str,
        params: Value,
    ) -> anyhow::Result<T> {
        let value = self.snapshot(method, params).await?;
        serde_json::from_value(value).with_context(|| format!("{method}: unexpected shape"))
    }

    // ---- reads -------------------------------------------------------------

    pub async fn local_device_id(&self) -> anyhow::Result<String> {
        let value = self.call(methods::LOCAL_DEVICE, json!({})).await?;
        value
            .get("deviceId")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| anyhow!("LocalDevice reply missing deviceId"))
    }

    pub async fn engine_info(&self) -> anyhow::Result<Value> {
        self.call(methods::ENGINE_INFO, json!({})).await
    }

    pub async fn devices(&self) -> anyhow::Result<Vec<Device>> {
        self.snapshot_as(methods::WATCH_DEVICES, json!({})).await
    }

    pub async fn spaces(&self) -> anyhow::Result<Vec<Space>> {
        self.snapshot_as(methods::WATCH_SPACES, json!({})).await
    }

    pub async fn chats(&self) -> anyhow::Result<Vec<Chat>> {
        self.snapshot_as(methods::WATCH_CHATS, json!({})).await
    }

    pub async fn sessions(&self) -> anyhow::Result<Vec<Session>> {
        self.snapshot_as(methods::WATCH_SESSIONS, json!({})).await
    }

    /// The harness catalog with each row's login state filled in. The login
    /// lookup is best-effort: when the accounts listing is unavailable every
    /// `signed_in` stays `None` and nothing is held against a harness.
    pub async fn harnesses(&self) -> anyhow::Result<Vec<HarnessInfo>> {
        self.harnesses_on(None).await
    }

    pub async fn harnesses_on(&self, device: Option<&str>) -> anyhow::Result<Vec<HarnessInfo>> {
        let mut params = json!({});
        if let Some(device) = device {
            params["targetDeviceId"] = json!(device);
        }
        let value = self
            .call(methods::LIST_HARNESSES, params.clone())
            .await
            .with_context(|| format!("harness catalog on device {}", device.unwrap_or("local")))?;
        let mut harnesses: Vec<HarnessInfo> = serde_json::from_value(value).with_context(|| {
            format!(
                "ListHarnesses: unexpected catalog on device {}",
                device.unwrap_or("local")
            )
        })?;
        let accounts = self
            .call(methods::LIST_AGENT_ACCOUNTS, params)
            .await
            .ok()
            .and_then(|v| serde_json::from_value::<zeron_proto::AgentAccountsSnapshot>(v).ok());
        if let Some(snapshot) = accounts {
            for harness in &mut harnesses {
                harness.signed_in = Some(
                    snapshot
                        .accounts
                        .iter()
                        .any(|a| a.harness == harness.id && a.active),
                );
            }
        }
        Ok(harnesses)
    }

    pub async fn models(&self, harness: HarnessId) -> anyhow::Result<Vec<Model>> {
        self.models_on(harness, None).await
    }

    pub async fn models_on(
        &self,
        harness: HarnessId,
        device: Option<&str>,
    ) -> anyhow::Result<Vec<Model>> {
        self.models_listed(harness, device, false).await
    }

    /// The catalog as the agent lists it now: `force` asks it again instead
    /// of answering from what the engine kept (a failure or an empty list
    /// is kept for a while too, and a sign-in since may have changed it).
    pub async fn models_listed(
        &self,
        harness: HarnessId,
        device: Option<&str>,
        force: bool,
    ) -> anyhow::Result<Vec<Model>> {
        let mut params = json!({ "harness": harness });
        if force {
            params["force"] = json!(true);
        }
        if let Some(device) = device {
            params["targetDeviceId"] = json!(device);
        }
        let value = self
            .call(methods::LIST_MODELS, params)
            .await
            .with_context(|| format!("model catalog on device {}", device.unwrap_or("local")))?;
        serde_json::from_value(value).with_context(|| {
            format!(
                "ListModels: unexpected catalog on device {}",
                device.unwrap_or("local")
            )
        })
    }

    /// The full transcript: attach, take the opening `reset` frame, detach.
    pub async fn transcript(&self, chat_id: &str) -> anyhow::Result<Vec<SessionMessageEntry>> {
        self.transcript_on(chat_id, None).await
    }

    /// One window of a chat's transcript: from its host within
    /// [`HOST_READ_TIMEOUT`] (freshest), else from this engine's replica of
    /// the chat, as a sleeping or unreachable host can't answer.
    pub async fn window_of(&self, chat: &Chat, window: TranscriptWindow) -> anyhow::Result<TranscriptView> {
        if self.local_device_id().await.ok().as_deref() == Some(chat.device_id.as_str()) {
            return self.transcript_window(&chat.id, None, window).await;
        }
        match tokio::time::timeout(
            HOST_READ_TIMEOUT,
            self.transcript_window(&chat.id, Some(&chat.device_id), window.clone()),
        )
        .await
        {
            Ok(Ok(view)) => Ok(view),
            Ok(Err(err)) => {
                tracing::debug!(chat = %chat.id, error = %err, "host transcript unavailable; reading the local replica");
                self.transcript_window(&chat.id, None, window).await
            }
            Err(_) => {
                tracing::debug!(chat = %chat.id, "host transcript slow; reading the local replica");
                self.transcript_window(&chat.id, None, window).await
            }
        }
    }

    pub async fn transcript_on(
        &self,
        chat_id: &str,
        device: Option<&str>,
    ) -> anyhow::Result<Vec<SessionMessageEntry>> {
        let mut follow = self.open_transcript(chat_id, device, None).await?;
        tokio::time::timeout(TRANSCRIPT_TIMEOUT, follow.next())
            .await
            .map_err(|_| no_transcript())??;
        Ok(follow.entries)
    }

    /// One window of the transcript, read and released.
    pub async fn transcript_window(
        &self,
        chat_id: &str,
        device: Option<&str>,
        window: TranscriptWindow,
    ) -> anyhow::Result<TranscriptView> {
        let mut follow = self.open_transcript(chat_id, device, Some(window)).await?;
        tokio::time::timeout(TRANSCRIPT_TIMEOUT, follow.next())
            .await
            .map_err(|_| no_transcript())??;
        Ok(follow.view())
    }

    /// A window kept up to date by the host's deltas: call
    /// [`TranscriptFollow::next`] for each change, the first being the window
    /// as it stands.
    pub async fn follow_transcript(
        &self,
        chat_id: &str,
        device: Option<&str>,
        window: TranscriptWindow,
    ) -> anyhow::Result<TranscriptFollow> {
        self.open_transcript(chat_id, device, Some(window)).await
    }

    async fn open_transcript(
        &self,
        chat_id: &str,
        device: Option<&str>,
        window: Option<TranscriptWindow>,
    ) -> anyhow::Result<TranscriptFollow> {
        let mut params = json!({ "chatId": chat_id });
        if let Some(device) = device {
            params["targetDeviceId"] = json!(device);
        }
        if let Some(window) = &window {
            params["window"] = json!(window);
        }
        let rx = self.subscribe(methods::WATCH_DOC_MESSAGES, params).await?;
        Ok(TranscriptFollow {
            rx,
            window,
            entries: Vec::new(),
            info: None,
            opened: false,
        })
    }

    // ---- writes ------------------------------------------------------------

    pub async fn mutate(&self, params: Value) -> anyhow::Result<Value> {
        self.call(methods::MUTATE, params).await
    }

    /// Durable command into the chat doc; the host device drains it.
    pub async fn queue_command(
        &self,
        chat_id: &str,
        payload: &SessionCommandPayload,
    ) -> anyhow::Result<String> {
        let command = serde_json::to_value(payload).context("serialize command")?;
        let reply = self
            .call(
                methods::QUEUE_COMMAND,
                json!({ "chatId": chat_id, "command": command }),
            )
            .await?;
        Ok(reply
            .get("commandId")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned())
    }

    /// [`Self::queue_command`], and why the host held it instead (its
    /// thread's card is paused by the person: it waits in the thread's
    /// queue), when it did.
    pub async fn queue_command_or_held(
        &self,
        chat_id: &str,
        payload: &SessionCommandPayload,
    ) -> anyhow::Result<(String, Option<String>)> {
        let command = serde_json::to_value(payload).context("serialize command")?;
        let reply = self.call(methods::QUEUE_COMMAND, json!({ "chatId": chat_id, "command": command })).await?;
        let id = reply.get("commandId").and_then(Value::as_str).unwrap_or_default().to_owned();
        Ok((id, held_reason(&reply)))
    }

    /// [`Self::queue_message`], and why the host held it, when it did.
    pub async fn queue_message_or_held(&self, chat_id: &str, text: &str) -> anyhow::Result<(String, Option<String>)> {
        let reply = self
            .call(methods::QUEUE_MESSAGE, json!({ "chatId": chat_id, "text": text, "holdForTurnEnd": true }))
            .await?;
        let id = reply.get("id").and_then(Value::as_str).unwrap_or_default().to_owned();
        Ok((id, held_reason(&reply)))
    }

    /// Queue-row send for a busy chat whose harness cannot steer mid-turn:
    /// the host promotes it when the live turn ends.
    pub async fn queue_message(&self, chat_id: &str, text: &str) -> anyhow::Result<String> {
        let reply = self
            .call(
                methods::QUEUE_MESSAGE,
                json!({ "chatId": chat_id, "text": text, "holdForTurnEnd": true }),
            )
            .await?;
        Ok(reply
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned())
    }

    // ---- resolution --------------------------------------------------------

    /// Full id, unique id prefix, or exact (case-insensitive) title.
    pub async fn resolve_chat(&self, key: &str) -> anyhow::Result<Chat> {
        let key = key.trim();
        if key.is_empty() {
            bail!("chat is required");
        }
        let chats = self.chats().await?;
        resolve_chat_in(&chats, key)
    }

    /// Space id, exact path, display name, or unique path suffix.
    pub async fn resolve_space(&self, key: &str) -> anyhow::Result<Space> {
        let spaces = self.spaces().await?;
        resolve_space_in(&spaces, key.trim())
    }

    /// Resolve the host first when specified, so repeated project names/paths
    /// on other machines cannot influence selection.
    pub async fn resolve_target(
        &self,
        project: Option<&str>,
        device: Option<&str>,
    ) -> anyhow::Result<(Option<Space>, String)> {
        let device = device.map(str::trim).filter(|d| !d.is_empty());
        let host = match device {
            Some(key) => Some(self.resolve_device_id(Some(key)).await?),
            None => None,
        };
        if let Some(project) = project {
            let mut spaces = self.spaces().await?;
            if let Some(host) = &host {
                if let Some(space) = spaces.iter().find(|s| s.id == project.trim()) {
                    anyhow::ensure!(
                        space.device_id == *host,
                        "project {} belongs to device {}, not device {host}",
                        space.id,
                        space.device_id
                    );
                }
                spaces.retain(|s| s.device_id == *host);
            }
            let space = resolve_space_in(&spaces, project.trim())?;
            return Ok((Some(space.clone()), space.device_id));
        }
        Ok((
            None,
            match host {
                Some(host) => host,
                None => self.local_device_id().await?,
            },
        ))
    }

    /// Device id or exact name; `None` means this engine's own device.
    pub async fn resolve_device_id(&self, key: Option<&str>) -> anyhow::Result<String> {
        let Some(key) = key.map(str::trim).filter(|k| !k.is_empty()) else {
            return self.local_device_id().await;
        };
        let devices = self.devices().await?;
        if let Some(device) = devices.iter().find(|d| d.id == key) {
            return Ok(device.id.clone());
        }
        let by_name: Vec<&Device> = devices
            .iter()
            .filter(|d| d.name.eq_ignore_ascii_case(key))
            .collect();
        match by_name.as_slice() {
            [one] => Ok(one.id.clone()),
            [] => bail!(
                "no device matches {key:?}; known: {}",
                devices
                    .iter()
                    .map(|d| format!("{} ({})", d.name, d.id))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            many => bail!(
                "{} devices are named {key:?}; use an id: {}",
                many.len(),
                many.iter()
                    .map(|d| d.id.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        }
    }

    // ---- turn waiting ------------------------------------------------------

    /// Block until `chat`'s turn settles.
    ///
    /// `expect_turn` says a send is in flight: the wait then ends only when
    /// the session row moves past `baseline` (a new `last_completed_turn`,
    /// an `awaitingInput`/`errored` stamp newer than the baseline, or a
    /// working→idle edge) — a chat with no row yet, or an idle row identical
    /// to the baseline, is a run that has not started and keeps waiting.
    /// Without `expect_turn` the current posture is answered immediately
    /// unless the chat is working.
    pub async fn wait_for_turn(
        &self,
        chat: &Chat,
        baseline: Option<&Session>,
        expect_turn: bool,
        timeout: Duration,
    ) -> anyhow::Result<(TurnOutcome, Option<Session>)> {
        let deadline = Instant::now() + timeout;
        let mut saw_working = false;
        let mut last: Option<Session> = baseline.cloned();
        'resubscribe: loop {
            if deadline.saturating_duration_since(Instant::now()).is_zero() {
                return Ok((TurnOutcome::TimedOut, last));
            }
            let mut rx = self.subscribe(methods::WATCH_SESSIONS, json!({})).await?;
            loop {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    return Ok((TurnOutcome::TimedOut, last));
                }
                let item = match tokio::time::timeout(remaining, rx.recv()).await {
                    Ok(Some(item)) => item,
                    Ok(None) => {
                        tokio::time::sleep(RESUBSCRIBE_DELAY).await;
                        continue 'resubscribe;
                    }
                    Err(_) => return Ok((TurnOutcome::TimedOut, last)),
                };
                let sessions: Vec<Session> = match serde_json::from_value(item) {
                    Ok(sessions) => sessions,
                    Err(err) => {
                        tracing::warn!(error = %err, "WatchSessions: unexpected item");
                        continue;
                    }
                };
                let Some(session) = session_for(&sessions, chat) else {
                    // No row at all: the chat never ran. With a send in
                    // flight the row appears when the host picks it up.
                    if expect_turn {
                        continue;
                    }
                    return Ok((TurnOutcome::Completed, None));
                };
                let advanced = baseline.is_none_or(|b| {
                    session.updated_at > b.updated_at
                        || session.last_completed_turn != b.last_completed_turn
                        || session.last_turn_outcome != b.last_turn_outcome
                });
                // Liveness expiry is not a completion edge. Keep waiting for
                // fresh evidence (or the deadline), just like the sidebar.
                if zeron_proto::view::session_stale(&session, chrono::Utc::now()) {
                    last = Some(session);
                    continue;
                }
                match session.activity_status() {
                    SessionStatus::Working => {
                        // A terminal may be working beside an idle native
                        // session. It cannot satisfy a pending native send.
                        saw_working |= !expect_turn || session.status == SessionStatus::Working;
                        last = Some(session);
                    }
                    SessionStatus::AwaitingInput if advanced || saw_working => {
                        return Ok((TurnOutcome::AwaitingInput, Some(session)));
                    }
                    SessionStatus::Errored if advanced || saw_working => {
                        return Ok((TurnOutcome::Errored, Some(session)));
                    }
                    // Its turn ended into a wait on background work that will
                    // wake its agent: it isn't done yet, and its finish is
                    // marked when the wait is over.
                    SessionStatus::Idle
                        if zeron_proto::view::waiting(Some(&session), chrono::Utc::now()).is_some() =>
                    {
                        saw_working = true;
                        last = Some(session);
                    }
                    SessionStatus::Idle => {
                        // (Cut off by its engine's own stop, the turn goes on
                        // once that starts again.)
                        if session
                            .last_turn_outcome
                            .is_some_and(|o| o.status == zeron_proto::DoneStatus::Interrupted && !o.resumes)
                            && (!expect_turn
                                || saw_working
                                || advanced
                                    && baseline.is_none_or(|b| {
                                        b.last_turn_outcome != session.last_turn_outcome
                                    }))
                        {
                            return Ok((TurnOutcome::Interrupted, Some(session)));
                        }
                        let turn_changed = match baseline {
                            Some(b) => b.last_completed_turn != session.last_completed_turn,
                            // A row that did not exist at send time only
                            // counts once it records a finished turn.
                            None if expect_turn => session.last_completed_turn.is_some(),
                            None => true,
                        };
                        if turn_changed || saw_working {
                            return Ok((TurnOutcome::Completed, Some(session)));
                        }
                        last = Some(session);
                    }
                    _ => {
                        last = Some(session);
                    }
                }
            }
        }
    }
}

fn no_transcript() -> anyhow::Error {
    anyhow!(
        "WatchDocMessages: no transcript within {}s",
        TRANSCRIPT_TIMEOUT.as_secs()
    )
}

/// A window of a transcript and the facts about the rest of it.
#[derive(Debug, Clone)]
pub struct TranscriptView {
    pub entries: Vec<SessionMessageEntry>,
    pub info: TranscriptWindowInfo,
}

/// A live `WatchDocMessages` subscription. Dropping it cancels on the host.
pub struct TranscriptFollow {
    rx: RpcSubscription,
    window: Option<TranscriptWindow>,
    /// The slice from a host that applied the window, else everything.
    entries: Vec<SessionMessageEntry>,
    info: Option<TranscriptWindowInfo>,
    opened: bool,
}

impl TranscriptFollow {
    /// Wait for the next change. Before the opening `reset` nothing else
    /// counts; an error means this subscription is over.
    pub async fn next(&mut self) -> anyhow::Result<()> {
        loop {
            let Some(mut item) = self.rx.recv().await else {
                bail!("WatchDocMessages: stream ended before the transcript arrived");
            };
            let is_reset = item.get("reset").is_some();
            if let Some(info) = item.get_mut("window").map(Value::take) {
                self.info =
                    Some(serde_json::from_value(info).context("WatchDocMessages: bad window")?);
            }
            let frame: TranscriptFrame =
                serde_json::from_value(item).context("WatchDocMessages: bad frame")?;
            apply_transcript_frame(&mut self.entries, frame)
                .map_err(|e| anyhow!("transcript: {e}"))?;
            self.opened |= is_reset;
            if self.opened {
                return Ok(());
            }
        }
    }

    /// Whether the opening `reset` arrived on this subscription.
    pub fn opened(&self) -> bool {
        self.opened
    }

    /// The window as of the last [`Self::next`]. An older host ignored the
    /// window and sent everything: the same slice is taken here.
    pub fn view(&self) -> TranscriptView {
        match (&self.info, &self.window) {
            (Some(info), _) => TranscriptView {
                entries: self.entries.clone(),
                info: info.clone(),
            },
            (None, Some(window)) => {
                let (slice, info) = window.apply(&self.entries);
                TranscriptView {
                    entries: slice.to_vec(),
                    info,
                }
            }
            (None, None) => {
                let window = TranscriptWindow::tail(self.entries.len());
                let (slice, info) = window.apply(&self.entries);
                TranscriptView {
                    entries: slice.to_vec(),
                    info,
                }
            }
        }
    }
}

/// The session row that speaks for `chat`: the host device's, else the
/// freshest one (a chat re-homed mid-flight can briefly have two).
pub fn session_for(sessions: &[Session], chat: &Chat) -> Option<Session> {
    let mine: Vec<&Session> = sessions.iter().filter(|s| s.chat_id == chat.id).collect();
    mine.iter()
        .find(|s| s.device_id == chat.device_id)
        .or_else(|| mine.iter().max_by_key(|s| s.updated_at))
        .map(|s| (*s).clone())
}

pub fn resolve_chat_in(chats: &[Chat], key: &str) -> anyhow::Result<Chat> {
    if let Some(chat) = chats.iter().find(|c| c.id == key) {
        return Ok(chat.clone());
    }
    let by_prefix: Vec<&Chat> = chats.iter().filter(|c| c.id.starts_with(key)).collect();
    if let [one] = by_prefix.as_slice() {
        return Ok((*one).clone());
    }
    let by_title: Vec<&Chat> = chats
        .iter()
        .filter(|c| {
            c.title
                .as_deref()
                .is_some_and(|t| t.trim().eq_ignore_ascii_case(key))
        })
        .collect();
    if let [one] = by_title.as_slice() {
        return Ok((*one).clone());
    }
    if by_prefix.len() > 1 {
        bail!(
            "{} chats start with {key:?}; be more specific: {}",
            by_prefix.len(),
            by_prefix
                .iter()
                .map(|c| short(&c.id))
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
    if by_title.len() > 1 {
        bail!(
            "{} chats are titled {key:?}; use an id: {}",
            by_title.len(),
            by_title
                .iter()
                .map(|c| short(&c.id))
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
    bail!("no chat matches {key:?} (id, id prefix, or exact title); try list_chats")
}

pub fn resolve_space_in(spaces: &[Space], key: &str) -> anyhow::Result<Space> {
    if key.is_empty() {
        bail!("project is required");
    }
    if let Some(space) = spaces.iter().find(|s| s.id == key) {
        return Ok(space.clone());
    }
    let normalized = key.trim_end_matches(['/', '\\']);
    let by_path: Vec<&Space> = spaces
        .iter()
        .filter(|s| s.path.trim_end_matches(['/', '\\']) == normalized)
        .collect();
    let by_name: Vec<&Space> = spaces
        .iter()
        .filter(|s| s.display_name().eq_ignore_ascii_case(normalized))
        .collect();
    let by_suffix: Vec<&Space> = spaces
        .iter()
        .filter(|s| {
            let path = s.path.trim_end_matches(['/', '\\']);
            path.ends_with(normalized) || path.contains(normalized)
        })
        .collect();
    let candidates = if !by_path.is_empty() {
        &by_path
    } else if !by_name.is_empty() {
        &by_name
    } else {
        &by_suffix
    };
    if let [one] = candidates.as_slice() {
        return Ok((*one).clone());
    }
    if candidates.len() > 1 {
        bail!(
            "{} projects match {key:?}; use an id: {}",
            candidates.len(),
            candidates
                .iter()
                .map(|s| format!("{} (id {}, device {})", s.path, s.id, s.device_id))
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
    bail!("no project matches {key:?} (id, path, or name); try list_projects")
}

/// Eight-char id prefix, the sidebar's convention.
pub fn short(id: &str) -> &str {
    &id[..id.len().min(8)]
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;

    #[tokio::test]
    async fn coalesced_repeated_interrupts_need_fresh_native_outcome_evidence() {
        use futures::StreamExt;
        struct Service(Session);
        #[async_trait::async_trait]
        impl zeron_rpc::RpcService for Service {
            async fn handle(&self, _: &str, _: Value) -> Result<zeron_rpc::RpcReply, RpcError> {
                Ok(zeron_rpc::RpcReply::Stream(
                    futures::stream::iter([json!([self.0])])
                        .chain(futures::stream::pending())
                        .boxed(),
                ))
            }
        }
        let now = Utc::now();
        let earlier = now - chrono::Duration::seconds(1);
        let baseline: Session = serde_json::from_value(json!({
            "chatId":"chat", "deviceId":"dev", "status":"idle", "updatedAt":earlier,
            "lastTurnOutcome":{"status":"interrupted", "finishedAt":earlier}
        }))
        .unwrap();
        for native_finished in [false, true] {
            let mut current = baseline.clone();
            current.updated_at = now; // Could also be a terminal liveness update.
            if native_finished {
                current.last_turn_outcome.as_mut().unwrap().finished_at = now;
            }
            let rpc = zeron_rpc::memory_client(Arc::new(Service(current)));
            let client = Zeron::with_client(rpc, Origin::default());
            let (outcome, _) = client
                .wait_for_turn(
                    &chat("chat", None),
                    Some(&baseline),
                    true,
                    Duration::from_millis(50),
                )
                .await
                .unwrap();
            assert_eq!(
                outcome,
                if native_finished {
                    TurnOutcome::Interrupted
                } else {
                    TurnOutcome::TimedOut
                }
            );
        }
    }

    #[tokio::test]
    async fn a_turn_ending_into_a_wait_is_not_its_finish() {
        use futures::StreamExt;
        struct Service(Vec<Session>);
        #[async_trait::async_trait]
        impl zeron_rpc::RpcService for Service {
            async fn handle(&self, _: &str, _: Value) -> Result<zeron_rpc::RpcReply, RpcError> {
                let frames: Vec<Value> = self.0.iter().map(|s| json!([s])).collect();
                Ok(zeron_rpc::RpcReply::Stream(
                    futures::stream::iter(frames).chain(futures::stream::pending()).boxed(),
                ))
            }
        }
        let now = Utc::now();
        let row = |status: &str, completed: Option<&str>, waiting: bool| -> Session {
            let mut v = json!({
                "chatId": "chat", "deviceId": "dev", "status": status, "updatedAt": now,
                "lastCompletedTurn": completed,
            });
            if waiting {
                v["waiting"] = json!({ "since": now, "on": [{ "id": "bn1", "kind": "process", "label": "cargo test" }] });
            }
            serde_json::from_value(v).unwrap()
        };
        let baseline = row("idle", Some("t0"), false);
        // Working, then its turn ends into a wait: still going.
        let rpc = zeron_rpc::memory_client(Arc::new(Service(vec![
            row("working", Some("t0"), false),
            row("idle", Some("t0"), true),
        ])));
        let client = Zeron::with_client(rpc, Origin::default());
        let (outcome, _) = client
            .wait_for_turn(&chat("chat", None), Some(&baseline), true, Duration::from_millis(80))
            .await
            .unwrap();
        assert_eq!(outcome, TurnOutcome::TimedOut);
        // The wait over, its finish marked: completed.
        let rpc = zeron_rpc::memory_client(Arc::new(Service(vec![
            row("working", Some("t0"), false),
            row("idle", Some("t0"), true),
            row("idle", Some("t1"), false),
        ])));
        let client = Zeron::with_client(rpc, Origin::default());
        let (outcome, _) = client
            .wait_for_turn(&chat("chat", None), Some(&baseline), true, Duration::from_millis(80))
            .await
            .unwrap();
        assert_eq!(outcome, TurnOutcome::Completed);
    }

    #[tokio::test]
    async fn one_shot_reads_release_quiet_watches() {
        use futures::StreamExt;
        struct Service(tokio::sync::watch::Sender<()>);
        #[async_trait::async_trait]
        impl zeron_rpc::RpcService for Service {
            async fn handle(
                &self,
                method: &str,
                _: Value,
            ) -> Result<zeron_rpc::RpcReply, RpcError> {
                let first = if method == methods::WATCH_DOC_MESSAGES {
                    json!({"reset":[]})
                } else {
                    json!([])
                };
                let rx = self.0.subscribe();
                Ok(zeron_rpc::RpcReply::Stream(
                    futures::stream::unfold((Some(first), rx), |(first, mut rx)| async move {
                        if let Some(item) = first {
                            return Some((item, (None, rx)));
                        }
                        rx.changed().await.ok()?;
                        Some((json!([]), (None, rx)))
                    })
                    .boxed(),
                ))
            }
        }
        let (watched, _) = tokio::sync::watch::channel(());
        let rpc = zeron_rpc::memory_client(Arc::new(Service(watched.clone())));
        let client = Zeron::with_client(rpc, Origin::default());
        for _ in 0..16 {
            assert!(client.transcript("quiet").await.unwrap().is_empty());
            client
                .snapshot(methods::WATCH_CHATS, json!({}))
                .await
                .unwrap();
            tokio::time::timeout(Duration::from_secs(1), async {
                while watched.receiver_count() != 0 {
                    tokio::task::yield_now().await;
                }
            })
            .await
            .expect("one-shot watch cancelled without another event");
        }
        // Keep the RPC connection alive throughout: disconnect must not be the cleanup.
        client
            .snapshot(methods::WATCH_DEVICES, json!({}))
            .await
            .unwrap();
    }

    fn chat(id: &str, title: Option<&str>) -> Chat {
        Chat {
            id: id.into(),
            device_id: "dev".into(),
            title: title.map(str::to_owned),
            archived: false,
            cwd: None,
            branch: None,
            checkout_id: None,
            source_context: None,
            config: None,
            last_message_preview: None,
            last_message_at: None,
            created_at: Utc::now(),
            harness_session_id: None,
            harness_session_cwd: None,
            harness_session_harness: None,
            parent_chat_id: None,
            child_kind: None,
            space_id: None,
            last_seen_at: None,
            room_gen: None,
            sleep: None,
            started_by: None,
        }
    }

    #[test]
    fn chat_resolution_prefers_id_then_prefix_then_title() {
        let chats = vec![
            chat("aaaa1111-1", Some("Fix login")),
            chat("aaaa2222-2", Some("Fix Login")),
            chat("bbbb3333-3", Some("Docs")),
        ];
        assert_eq!(
            resolve_chat_in(&chats, "bbbb3333-3").unwrap().id,
            "bbbb3333-3"
        );
        assert_eq!(resolve_chat_in(&chats, "bbbb").unwrap().id, "bbbb3333-3");
        assert_eq!(resolve_chat_in(&chats, "docs").unwrap().id, "bbbb3333-3");
        let err = resolve_chat_in(&chats, "aaaa").unwrap_err().to_string();
        assert!(err.contains("2 chats start with"), "{err}");
        let err = resolve_chat_in(&chats, "fix login")
            .unwrap_err()
            .to_string();
        assert!(err.contains("2 chats are titled"), "{err}");
        assert!(resolve_chat_in(&chats, "zzz").is_err());
    }

    fn space(id: &str, path: &str, name: Option<&str>) -> Space {
        Space {
            id: id.into(),
            device_id: "dev".into(),
            path: path.into(),
            name: name.map(str::to_owned),
            git_detected: true,
            git_checked_at: None,
            checkout_id: None,
            repository_id: None,
            github_repo: None,
            icon: None,
            created_at: Utc::now(),
        }
    }

    #[test]
    fn repeated_exact_paths_and_names_do_not_select_the_first_project() {
        let mut remote = space("s2", "/repo/comet", Some("remote"));
        remote.device_id = "other-device".into();
        let spaces = [space("s1", "/repo/comet", None), remote];
        let err = resolve_space_in(&spaces, "/repo/comet/")
            .unwrap_err()
            .to_string();
        for candidate in ["s1", "s2", "dev", "other-device"] {
            assert!(err.contains(candidate), "{err}");
        }
        // A unique path suffix must not override ambiguous display names.
        let spaces = [
            space("s1", "/repo/comet", None),
            space("s2", "/repo/other", Some("comet")),
        ];
        assert!(resolve_space_in(&spaces, "comet").is_err());
    }

    #[test]
    fn space_resolution_accepts_id_path_name_or_suffix() {
        let spaces = vec![
            space("s1", "/home/u/GitHub/comet", None),
            space("s2", "/home/u/GitHub/comet-ios", Some("iOS")),
        ];
        assert_eq!(resolve_space_in(&spaces, "s2").unwrap().id, "s2");
        assert_eq!(
            resolve_space_in(&spaces, "/home/u/GitHub/comet")
                .unwrap()
                .id,
            "s1"
        );
        assert_eq!(resolve_space_in(&spaces, "ios").unwrap().id, "s2");
        assert_eq!(resolve_space_in(&spaces, "comet-ios").unwrap().id, "s2");
        // "comet" is the exact display name of s1 even though it is also a
        // substring of s2's path.
        assert_eq!(resolve_space_in(&spaces, "comet").unwrap().id, "s1");
        assert!(resolve_space_in(&spaces, "GitHub").is_err());
    }
}


/// Why a send's reply says the host held it (`delivery: "held"`), if it does.
fn held_reason(reply: &Value) -> Option<String> {
    (reply.get("delivery").and_then(Value::as_str) == Some("held")).then(|| {
        reply["held"]["reason"].as_str().unwrap_or("its thread's card is paused by the person").to_owned()
    })
}
