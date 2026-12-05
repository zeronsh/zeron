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

const SNAPSHOT_TIMEOUT: Duration = Duration::from_secs(15);
const HOST_READ_TIMEOUT: Duration = Duration::from_secs(5);
const RESUBSCRIBE_DELAY: Duration = Duration::from_millis(300);

const TRANSCRIPT_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Origin {
    pub chat_id: Option<String>,
    pub device_id: Option<String>,
    pub side_chats_only: bool,
    pub waits_on_background: bool,
    pub delegation: Delegation,
    pub compact_bridge: bool,
    pub access: zeron_proto::AccessMode,
    pub cwd: Option<String>,
    pub allow_external_pool_calls: bool,
}

impl Default for Origin {
    fn default() -> Self {
        Self {
            chat_id: None,
            device_id: None,
            side_chats_only: false,
            waits_on_background: false,
            delegation: Delegation::Off,
            compact_bridge: false,
            access: zeron_proto::AccessMode::FullAccess,
            cwd: None,
            allow_external_pool_calls: true,
        }
    }
}

impl Origin {
    pub fn allows_external_pool_calls(&self) -> bool {
        self.allow_external_pool_calls
            && (!self.compact_bridge || self.access == zeron_proto::AccessMode::FullAccess)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Delegation {
    #[default]
    Off,
    Parent,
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

fn transport(error: anyhow::Error) -> RpcError {
    RpcError::Transport(format!("{error:#}"))
}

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
    pub fn available(&self) -> bool {
        self.installed && self.enabled.unwrap_or(true)
    }

    pub fn connected(&self) -> bool {
        self.available() && self.signed_in != Some(false)
    }

    pub fn steers_mid_turn(&self) -> bool {
        self.supports_steering && self.steering_mode == SteeringMode::StepBoundary
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum TurnOutcome {
    Completed,
    AwaitingInput,
    Errored,
    Interrupted,
    TimedOut,
}

pub struct Zeron {
    port: Option<u16>,
    data_dir: Option<std::path::PathBuf>,
    origin: Origin,
    rpc: Mutex<Option<Arc<RpcClient>>>,
}

impl Zeron {
    pub fn new(port: u16, data_dir: Option<std::path::PathBuf>, origin: Origin) -> Self {
        Self {
            port: Some(port),
            data_dir,
            origin,
            rpc: Mutex::new(None),
        }
    }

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
        let mut params = json!({ "harness": harness });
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

    pub async fn transcript(&self, chat_id: &str) -> anyhow::Result<Vec<SessionMessageEntry>> {
        self.transcript_on(chat_id, None).await
    }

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

    pub async fn mutate(&self, params: Value) -> anyhow::Result<Value> {
        self.call(methods::MUTATE, params).await
    }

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

    pub async fn resolve_chat(&self, key: &str) -> anyhow::Result<Chat> {
        let key = key.trim();
        if key.is_empty() {
            bail!("chat is required");
        }
        let chats = self.chats().await?;
        resolve_chat_in(&chats, key)
    }

    pub async fn resolve_space(&self, key: &str) -> anyhow::Result<Space> {
        let spaces = self.spaces().await?;
        resolve_space_in(&spaces, key.trim())
    }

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
                if zeron_proto::view::session_stale(&session, chrono::Utc::now()) {
                    last = Some(session);
                    continue;
                }
                match session.activity_status() {
                    SessionStatus::Working => {
                        saw_working |= !expect_turn || session.status == SessionStatus::Working;
                        last = Some(session);
                    }
                    SessionStatus::AwaitingInput if advanced || saw_working => {
                        return Ok((TurnOutcome::AwaitingInput, Some(session)));
                    }
                    SessionStatus::Errored if advanced || saw_working => {
                        return Ok((TurnOutcome::Errored, Some(session)));
                    }
                    SessionStatus::Idle
                        if zeron_proto::view::waiting(Some(&session), chrono::Utc::now()).is_some() =>
                    {
                        saw_working = true;
                        last = Some(session);
                    }
                    SessionStatus::Idle => {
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

#[derive(Debug, Clone)]
pub struct TranscriptView {
    pub entries: Vec<SessionMessageEntry>,
    pub info: TranscriptWindowInfo,
}

pub struct TranscriptFollow {
    rx: RpcSubscription,
    window: Option<TranscriptWindow>,
    entries: Vec<SessionMessageEntry>,
    info: Option<TranscriptWindowInfo>,
    opened: bool,
}

impl TranscriptFollow {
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

    pub fn opened(&self) -> bool {
        self.opened
    }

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

pub fn session_for(sessions: &[Session], chat: &Chat) -> Option<Session> {
    let mine: Vec<&Session> = sessions.iter().filter(|s| s.chat_id == chat.id).collect();
    mine.iter()
        .find(|s| s.device_id == chat.device_id)
        .or_else(|| mine.iter().max_by_key(|s| s.updated_at))
        .map(|s| (*s).clone())
}

/// Candidates for an ambiguous key, each as `id (device, folder, branch)`:
/// enough to tell chats of one title apart without another call.
fn candidates<'a>(chats: impl Iterator<Item = &'a Chat>) -> String {
    let mut seen = std::collections::HashSet::new();
    chats
        .filter(|c| seen.insert(c.id.as_str()))
        .map(|c| {
            let folder = c
                .cwd
                .as_deref()
                .and_then(|p| p.trim_end_matches(['/', '\\']).rsplit(['/', '\\']).next())
                .filter(|f| !f.is_empty());
            let parts: Vec<&str> = [Some(short(&c.device_id)), folder, c.branch.as_deref()]
                .into_iter()
                .flatten()
                .collect();
            format!("{} ({})", short(&c.id), parts.join(", "))
        })
        .collect::<Vec<_>>()
        .join("; ")
}

pub fn resolve_chat_in(chats: &[Chat], key: &str) -> anyhow::Result<Chat> {
    if let Some(chat) = chats.iter().find(|c| c.id == key) {
        return Ok(chat.clone());
    }
    let by_prefix: Vec<&Chat> = chats.iter().filter(|c| c.id.starts_with(key)).collect();
    let by_title: Vec<&Chat> = chats
        .iter()
        .filter(|c| {
            c.title
                .as_deref()
                .is_some_and(|t| t.trim().eq_ignore_ascii_case(key))
        })
        .collect();
    if let [one] = by_prefix.as_slice() {
        // (A key that is one chat's id prefix and another's exact title is
        // either: say so, rather than pick one silently.)
        if by_title.iter().all(|t| t.id == one.id) {
            return Ok((*one).clone());
        }
        bail!(
            "{key:?} is both the start of one chat's id and the title of another; use a full id: {}",
            candidates(by_prefix.iter().chain(by_title.iter()).copied())
        );
    }
    if let [one] = by_title.as_slice() {
        return Ok((*one).clone());
    }
    if by_prefix.len() > 1 {
        bail!(
            "{} chats start with {key:?}; be more specific: {}",
            by_prefix.len(),
            candidates(by_prefix.iter().copied())
        );
    }
    if by_title.len() > 1 {
        bail!(
            "{} chats are titled {key:?}; use an id: {}",
            by_title.len(),
            candidates(by_title.iter().copied())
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
            current.updated_at = now;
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

    #[test]
    fn same_title_names_each_candidate_by_where_it_runs() {
        let mut a = chat("aaaa1111-1", Some("School Management"));
        a.device_id = "threadripper-id".into();
        a.cwd = Some("/home/me/school".into());
        let mut b = chat("bbbb2222-2", Some("School Management"));
        b.device_id = "pc-id".into();
        b.cwd = Some("C:\\work\\school".into());
        b.branch = Some("main".into());
        let chats = vec![a, b, chat("cccc3333-3", Some("Other"))];
        let err = resolve_chat_in(&chats, "school management").unwrap_err().to_string();
        assert!(err.contains("2 chats are titled"), "{err}");
        assert!(err.contains("aaaa1111 (threadri, school)"), "{err}");
        assert!(err.contains("bbbb2222 (pc-id, school, main)"), "{err}");
        // A full id still resolves each.
        assert_eq!(resolve_chat_in(&chats, "bbbb2222-2").unwrap().id, "bbbb2222-2");
    }

    #[test]
    fn a_prefix_that_is_another_chats_title_is_ambiguous() {
        let chats = vec![chat("abcd1111-1", Some("Docs")), chat("zzzz2222-2", Some("abcd"))];
        let err = resolve_chat_in(&chats, "abcd").unwrap_err().to_string();
        assert!(err.contains("both the start of one chat's id and the title of another"), "{err}");
        // Its own title and id prefix are the same chat: fine.
        let one = vec![chat("abcd1111-1", Some("abcd"))];
        assert_eq!(resolve_chat_in(&one, "abcd").unwrap().id, "abcd1111-1");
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
        assert_eq!(resolve_space_in(&spaces, "comet").unwrap().id, "s1");
        assert!(resolve_space_in(&spaces, "GitHub").is_err());
    }
}
