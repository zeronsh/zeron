use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use chrono::Utc;
use futures::StreamExt;
use tokio::sync::{broadcast, mpsc, oneshot, watch};

use zeron_doc::{
    DocError, MessagePart, MessageRole, MessageStatus, STREAM_COMMIT_MS, SegmentWriter, SessionDoc,
    SessionMessageEntry, fold_event_into_parts, sanitize_tool_call,
};
use zeron_harness::{CancellationToken, Harness, RunControls, SteerMessage, TurnControl};
use zeron_proto::{
    AgentEvent, DoneStatus, HarnessId, RunRequest, Session, SessionStatus, UserInputAnswer,
    UserInputQuestion,
};

use crate::doc_host::{ChatDocHandle, DocHost};

#[path = "session_activity.rs"]
mod activity;
use crate::registry::{HarnessDescriptor, HarnessRegistry};
use crate::run_journal::RunJournal;
use crate::{EngineError, new_id, now_ms};

#[derive(Debug, Clone)]
pub struct JournaledEvent {
    pub seq: u64,
    pub event: AgentEvent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SteerOutcome {
    Accepted,
    DeferredByUpdate,
    NotSteerable,
}

struct PendingInput {
    turn_gen: u64,
    tx: oneshot::Sender<Vec<UserInputAnswer>>,
}

type PendingInputs = Arc<Mutex<HashMap<String, PendingInput>>>;

fn release_deferred_inputs(
    deferred: &mut std::collections::VecDeque<(u64, AgentEvent)>,
    prepared: &mut std::collections::VecDeque<AgentEvent>,
    current_gen: u64,
) {
    if deferred.is_empty() {
        return;
    }
    let mut keep = std::collections::VecDeque::new();
    while let Some((entry_gen, ev)) = deferred.pop_front() {
        if entry_gen <= current_gen {
            prepared.push_back(ev);
        } else {
            keep.push_back((entry_gen, ev));
        }
    }
    *deferred = keep;
}

fn drain_pending_inputs_up_to(
    pending: &PendingInputs,
    max_gen: u64,
) -> Vec<oneshot::Sender<Vec<UserInputAnswer>>> {
    let mut map = lock(pending);
    let keys: Vec<String> = map
        .iter()
        .filter_map(|(k, entry)| (entry.turn_gen <= max_gen).then(|| k.clone()))
        .collect();
    let mut drained = Vec::with_capacity(keys.len());
    for key in keys {
        if let Some(entry) = map.remove(&key) {
            drained.push(entry.tx);
        }
    }
    drained
}

#[derive(Debug, Clone)]
struct HarnessSessionRef {
    session_id: String,
    cwd: String,
    harness: Option<HarnessId>,
}

#[derive(Clone)]
struct RuntimeConfig {
    harness_id: HarnessId,
    request: RunRequest,
    harness: Arc<dyn Harness>,
}

impl RuntimeConfig {
    fn new(harness_id: HarnessId, request: &RunRequest, harness: Arc<dyn Harness>) -> Self {
        Self {
            harness_id,
            request: request.clone(),
            harness,
        }
    }

    fn can_route(&self, harness_id: HarnessId, request: &RunRequest) -> bool {
        self.harness_id == harness_id && self.harness.same_runtime(&self.request, request)
    }

    fn route(&self, harness_id: HarnessId, request: &RunRequest) -> Option<bool> {
        if self.can_route(harness_id, request) {
            Some(false)
        } else if self.harness_id == harness_id
            && self.harness.reconfigures_in_place(&self.request, request)
        {
            Some(true)
        } else {
            None
        }
    }
}

#[derive(Default)]
pub(crate) struct VoiceActivity {
    calls: std::sync::atomic::AtomicUsize,
    ended: tokio::sync::Notify,
}
impl VoiceActivity {
    pub(crate) fn live(&self) -> bool {
        self.calls.load(std::sync::atomic::Ordering::Acquire) > 0
    }
    pub(crate) fn call(self: &Arc<Self>) -> VoiceCall {
        self.calls.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        VoiceCall(self.clone())
    }
}
pub(crate) struct VoiceCall(Arc<VoiceActivity>);
impl Drop for VoiceCall {
    fn drop(&mut self) {
        self.0
            .calls
            .fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
        self.0.ended.notify_one();
    }
}

struct TurnState {
    generation: u64,
    active: bool,
    stop_requested_gen: Option<u64>,
    redeliver_on_stop_gen: Option<u64>,
}

impl TurnState {
    fn new(idle: bool) -> Self {
        Self {
            generation: if idle { 0 } else { 1 },
            active: !idle,
            stop_requested_gen: None,
            redeliver_on_stop_gen: None,
        }
    }

    fn assign_steer_generation(&mut self, preserve_post_stop: bool) -> u64 {
        if !self.active {
            self.generation += 1;
            self.active = true;
            self.generation
        } else if preserve_post_stop && self.stop_requested_gen == Some(self.generation) {
            self.generation + 1
        } else {
            self.generation
        }
    }

    fn stop_target(&mut self, in_flight: bool) -> Option<u64> {
        if !self.active {
            if !in_flight {
                return None;
            }
            self.generation += 1;
            self.active = true;
        }
        Some(self.generation)
    }

    fn begin_turn(&mut self) -> u64 {
        if !self.active {
            self.generation += 1;
            self.active = true;
        }
        self.generation
    }
}

fn signal_stop(turn: &TurnControl, generation: u64) {
    if turn.generation_scoped_stop() {
        turn.stop_turn_for(generation);
    } else {
        turn.stop_turn();
    }
}

#[derive(Default)]
struct RoutedSteerLedger {
    entries: std::collections::VecDeque<RoutedSteer>,
    closed: bool,
}

struct RunHandle {
    voice: Option<zeron_harness::codex::realtime::RealtimeHandle>,
    voice_active: Arc<VoiceActivity>,
    run_id: String,
    steerable: bool,
    runtime_config: RuntimeConfig,
    steer_tx: mpsc::Sender<SteerMessage>,
    interrupt_token: CancellationToken,
    turn: TurnControl,
    stops_turn_in_place: bool,
    steer_stops_tool: bool,
    open_tools: Arc<std::sync::atomic::AtomicUsize>,
    turn_state: Arc<Mutex<TurnState>>,
    redeliver: Arc<Mutex<Vec<RoutedSteer>>>,
    started: Arc<std::sync::atomic::AtomicBool>,
    cancel: watch::Sender<bool>,
    engine_tx: mpsc::UnboundedSender<AgentEvent>,
    pending_inputs: PendingInputs,
    routed_steers: Arc<Mutex<RoutedSteerLedger>>,
    fork_history_sent: Arc<std::sync::atomic::AtomicBool>,
    retiring: Arc<std::sync::atomic::AtomicBool>,
    shutdown_cut: std::sync::atomic::AtomicBool,
    credential: Option<String>,
    binary: Option<String>,
    side_chats_only: bool,
    code_mode: bool,
    zeron_mcp_only: bool,
    delegation: zeron_mcp::Delegation,
    extra_mcp_key: [u8; 32],
    tools_mode: ZeronToolsMode,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ZeronToolsMode {
    None,
    CliOnly,
    CompactBridge,
    LegacyMcp,
}

pub(super) struct ZeronToolsSetup {
    pub(super) mode: ZeronToolsMode,
    pub(super) mcp: Option<zeron_proto::McpServer>,
    pub(super) grant: Option<zeron_mcp::http::Grant>,
    pub(super) run_file: Option<std::path::PathBuf>,
    pub(super) include_managed_external_mcp: bool,
    pub(super) system_instructions: Option<String>,
    pub(super) disable_native_subagents: bool,
}

pub(super) fn extra_mcp_digest(servers: &[zeron_proto::McpServer]) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    let mut ordered: Vec<&zeron_proto::McpServer> = servers.iter().collect();
    ordered.sort_by(|a, b| a.name.cmp(&b.name));
    let mut h = Sha256::new();
    let feed_str = |h: &mut Sha256, s: &str| {
        h.update((s.len() as u64).to_le_bytes());
        h.update(s.as_bytes());
    };
    h.update((ordered.len() as u64).to_le_bytes());
    for s in ordered {
        feed_str(&mut h, &s.name);
        feed_str(&mut h, &s.command);
        h.update((s.args.len() as u64).to_le_bytes());
        for a in &s.args {
            feed_str(&mut h, a);
        }
        if let Some(http) = &s.http {
            h.update([1u8]);
            feed_str(&mut h, &http.url);
            let mut hdrs: Vec<(&String, &String)> = http
                .headers
                .iter()
                .filter(|(k, _)| !k.eq_ignore_ascii_case("authorization"))
                .collect();
            hdrs.sort_by(|a, b| a.0.cmp(b.0));
            h.update((hdrs.len() as u64).to_le_bytes());
            for (k, v) in hdrs {
                feed_str(&mut h, k);
                feed_str(&mut h, v);
            }
        } else {
            h.update([0u8]);
        }
        let env_filtered: Vec<(&String, &String)> = s
            .env
            .iter()
            .filter(|(k, _)| {
                k.as_str() != zeron_proto::McpServer::TOKEN_ENV
                    && k.as_str() != zeron_proto::McpServer::TOKEN_FILE_ENV
                    && k.as_str() != zeron_proto::McpServer::RUN_FILE_ENV
            })
            .collect();
        h.update((env_filtered.len() as u64).to_le_bytes());
        for (k, v) in env_filtered {
            feed_str(&mut h, k);
            feed_str(&mut h, v);
        }
    }
    h.finalize().into()
}

fn legacy_mcp_enabled() -> bool {
    std::env::var("ZERON_LEGACY_MCP")
        .ok()
        .is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
}

fn direct_mcp_enabled() -> bool {
    std::env::var("ZERON_DIRECT_MCP")
        .ok()
        .is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
}

fn binary_identity(harness: &dyn Harness) -> Option<String> {
    let path = std::fs::canonicalize(harness.executable_path()?).ok()?;
    let metadata = path.metadata().ok()?;
    Some(format!(
        "{}:{:?}:{}",
        path.display(),
        metadata.modified().ok(),
        metadata.len()
    ))
}

#[derive(Debug, Clone)]
struct RoutedSteer {
    prompt: String,
    message_id: String,
    fork_history: bool,
    after_stop: bool,
    request: Option<Box<RunRequest>>,
    turn_gen: u64,
}

#[derive(Debug, Clone)]
struct Revival {
    message_id: String,
    continuation: Option<String>,
}

struct Inner {
    voice: crate::voice::VoiceManager,
    device_id: String,
    runtime_tasks: Mutex<HashMap<String, Vec<zeron_proto::BackgroundTask>>>,
    command_tasks: Mutex<HashMap<String, Vec<crate::commands::CommandTask>>>,
    shutting_down: std::sync::atomic::AtomicBool,
    revive_after_shutdown: std::sync::atomic::AtomicBool,
    revivals: Mutex<HashMap<String, Revival>>,
    revivals_starting: Mutex<std::collections::HashSet<String>>,
    cancelled_sends: Mutex<HashMap<String, std::collections::HashSet<String>>>,
    user_stops: Mutex<HashMap<String, u64>>,
    ipc_port: std::sync::atomic::AtomicU16,
    ipc_ready: tokio::sync::Notify,
    ipc_expected: std::sync::atomic::AtomicBool,
    ipc_none: std::sync::atomic::AtomicBool,
    ipc_token_file: Mutex<Option<std::path::PathBuf>>,
    mcp_endpoint: Mutex<Option<Arc<zeron_mcp::http::McpHttpServer>>>,
    viewers: Arc<Viewers>,
    journal: Arc<RunJournal>,
    registry: Arc<HarnessRegistry>,
    doc_host: Mutex<Option<DocHost>>,
    runs: Mutex<HashMap<String, RunHandle>>,
    hubs: Mutex<HashMap<String, broadcast::Sender<JournaledEvent>>>,
    statuses: Mutex<HashMap<String, Session>>,
    sessions_tx: watch::Sender<Vec<Session>>,
    activity_tx: OnceLock<watch::Sender<Vec<Session>>>,
    activity_task: Mutex<Option<tokio::task::JoinHandle<()>>>,
    last_requests: Mutex<HashMap<String, RunRequest>>,
    harness_sessions: Mutex<HashMap<String, HarnessSessionRef>>,
    rejected_resumes: Mutex<HashMap<String, std::collections::HashSet<String>>>,
    fresh_start_notices: Mutex<std::collections::HashSet<String>>,
    titles: OnceLock<crate::titles::TitleGenerator>,
    generated_images: OnceLock<(crate::uploads::Uploads, std::path::PathBuf)>,
    scratch_root: OnceLock<std::path::PathBuf>,
    turn_listener: OnceLock<TurnListener>,
    plugins: OnceLock<crate::plugins::Plugins>,
    mcp_servers: OnceLock<Arc<crate::mcp_servers::McpServers>>,
    warm: Mutex<HashMap<String, warm_start::WarmStart>>,
    warm_leases: Mutex<Option<(std::time::Duration, std::time::Duration)>>,
    delegations: OnceLock<crate::delegation::Delegations>,
    async_delegation: OnceLock<Arc<crate::orchestration::AsyncDelegation>>,
    held_ends: Mutex<HashMap<String, HeldEnd>>,
    resuming: Mutex<std::collections::HashSet<String>>,
    runtime_waits: Mutex<HashMap<String, zeron_proto::SessionWaiting>>,
    cli_shim_ready: std::sync::atomic::AtomicBool,
    wait_state: Mutex<HashMap<String, ChatWaitState>>,
    auth_dispatches: Mutex<HashMap<String, HashMap<Option<u64>, GrantDispatchBuffer>>>,
    dispatch_wakes: Mutex<HashMap<String, Arc<tokio::sync::Notify>>>,
}

#[derive(Debug, Clone)]
struct ObservedCliDispatch {
    dispatch: zeron_mcp::AuthenticatedToolDispatch,
}

#[derive(Debug, Default)]
struct GrantDispatchBuffer {
    dispatches: Vec<ObservedCliDispatch>,
    overflowed: bool,
}

#[derive(Debug, Default)]
struct DrainedCliDispatches {
    dispatches: Vec<ObservedCliDispatch>,
    overflowed: bool,
}

impl DrainedCliDispatches {
    fn is_empty(&self) -> bool {
        self.dispatches.is_empty() && !self.overflowed
    }
}

#[derive(Default)]
struct ChatWaitState {
    open_tools: usize,
    auth_wait_ids: std::collections::HashSet<u64>,
}

impl ChatWaitState {
    fn is_blocked(&self) -> bool {
        !self.auth_wait_ids.is_empty()
            && (self.open_tools == 0 || self.auth_wait_ids.len() >= self.open_tools)
    }
}

struct HeldEnd {
    since: chrono::DateTime<Utc>,
    completed_turn: Option<String>,
    outcome: Option<DoneStatus>,
}

pub const AGENT_IDLE_STOP: std::time::Duration = std::time::Duration::from_secs(120);

const SESSION_IDLE: std::time::Duration = std::time::Duration::from_secs(30 * 60);

const SUBAGENT_SILENCE: std::time::Duration = std::time::Duration::from_secs(4 * 60 * 60);

pub const UNWATCHED_IDLE_STOP: std::time::Duration = std::time::Duration::from_secs(30);

#[derive(Default)]
struct Viewers {
    open: Mutex<HashMap<String, ViewState>>,
    changed: OnceLock<watch::Sender<u64>>,
}

#[derive(Default, Clone, Copy)]
struct ViewState {
    count: usize,
    left_at: Option<tokio::time::Instant>,
}

impl Viewers {
    fn sender(&self) -> &watch::Sender<u64> {
        self.changed.get_or_init(|| watch::channel(0).0)
    }

    fn bump(&self) {
        self.sender().send_modify(|generation| *generation = generation.wrapping_add(1));
    }

    fn state(&self, chat_id: &str) -> ViewState {
        lock(&self.open).get(chat_id).copied().unwrap_or_default()
    }
}

pub struct Viewer {
    viewers: Arc<Viewers>,
    chat_id: String,
}

impl Drop for Viewer {
    fn drop(&mut self) {
        {
            let mut open = lock(&self.viewers.open);
            if let Some(state) = open.get_mut(&self.chat_id) {
                state.count = state.count.saturating_sub(1);
                if state.count == 0 {
                    state.left_at = Some(tokio::time::Instant::now());
                }
            }
        }
        self.viewers.bump();
    }
}

fn window_now(
    inner: &Inner,
    chat_id: &str,
    watched_idle: std::time::Duration,
    unwatched_idle: std::time::Duration,
) -> std::time::Duration {
    if inner.view_state(chat_id).0 {
        watched_idle
    } else {
        unwatched_idle
    }
}

pub const MCP_PROXY_SUBCOMMAND: &str = "mcp-proxy";

pub type TurnListener = Arc<dyn Fn(&str, &str) + Send + Sync>;

#[path = "warm_start.rs"]
mod warm_start;
pub use warm_start::WarmOutcome;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

static IPC_EXPECTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[doc(hidden)]
pub fn expect_ipc_port(expected: bool) {
    IPC_EXPECTED.store(expected, std::sync::atomic::Ordering::Release);
}

#[derive(Clone)]
pub struct SessionsEngine {
    inner: Arc<Inner>,
}

impl SessionsEngine {
    pub fn new(
        device_id: String,
        journal: Arc<RunJournal>,
        registry: Arc<HarnessRegistry>,
    ) -> Self {
        let (sessions_tx, _) = watch::channel(Vec::new());
        Self {
            inner: Arc::new(Inner {
                voice: crate::voice::VoiceManager::default(),
                device_id,
                runtime_tasks: Mutex::new(HashMap::new()),
                command_tasks: Mutex::new(HashMap::new()),
                shutting_down: std::sync::atomic::AtomicBool::new(false),
                revive_after_shutdown: std::sync::atomic::AtomicBool::new(true),
                revivals: Mutex::new(HashMap::new()),
                revivals_starting: Mutex::new(std::collections::HashSet::new()),
                cancelled_sends: Mutex::new(HashMap::new()),
                user_stops: Mutex::new(HashMap::new()),
                ipc_port: std::sync::atomic::AtomicU16::new(0),
                ipc_expected: std::sync::atomic::AtomicBool::new(
                    IPC_EXPECTED.load(std::sync::atomic::Ordering::Acquire),
                ),
                ipc_ready: tokio::sync::Notify::new(),
                ipc_none: std::sync::atomic::AtomicBool::new(false),
                ipc_token_file: Mutex::new(None),
                mcp_endpoint: Mutex::new(None),
                viewers: Arc::default(),
                journal,
                registry,
                doc_host: Mutex::new(None),
                runs: Mutex::new(HashMap::new()),
                hubs: Mutex::new(HashMap::new()),
                statuses: Mutex::new(HashMap::new()),
                sessions_tx,
                activity_tx: OnceLock::new(),
                activity_task: Mutex::new(None),
                last_requests: Mutex::new(HashMap::new()),
                harness_sessions: Mutex::new(HashMap::new()),
                rejected_resumes: Mutex::new(HashMap::new()),
                fresh_start_notices: Mutex::new(std::collections::HashSet::new()),
                titles: OnceLock::new(),
                generated_images: OnceLock::new(),
                scratch_root: OnceLock::new(),
                turn_listener: OnceLock::new(),
                plugins: OnceLock::new(),
                mcp_servers: OnceLock::new(),
                warm: Mutex::new(HashMap::new()),
                warm_leases: Mutex::new(None),
                delegations: OnceLock::new(),
                async_delegation: OnceLock::new(),
                held_ends: Mutex::new(HashMap::new()),
                resuming: Mutex::default(),
                runtime_waits: Mutex::new(HashMap::new()),
                cli_shim_ready: std::sync::atomic::AtomicBool::new(
                    zeron_harness::zeron_cli_bin_dir().is_some(),
                ),
                wait_state: Mutex::new(HashMap::new()),
                auth_dispatches: Mutex::new(HashMap::new()),
                dispatch_wakes: Mutex::new(HashMap::new()),
            }),
        }
    }

    pub fn set_cli_shim_ready(&self, ready: bool) {
        self.inner
            .cli_shim_ready
            .store(ready, std::sync::atomic::Ordering::Release);
    }

    pub(crate) fn set_delegations(&self, delegations: crate::delegation::Delegations) {
        let _ = self.inner.delegations.set(delegations);
    }

    pub fn delegations(&self) -> crate::delegation::Delegations {
        self.inner
            .delegations
            .get()
            .expect("delegations are set as the engine is assembled")
            .clone()
    }

    pub(crate) fn set_async_delegation(&self, setting: Arc<crate::orchestration::AsyncDelegation>) {
        let _ = self.inner.async_delegation.set(setting);
    }

    pub fn async_delegation(&self) -> Arc<crate::orchestration::AsyncDelegation> {
        self.inner
            .async_delegation
            .get()
            .expect("the setting is set as the engine is assembled")
            .clone()
    }

    pub(crate) fn note_handed(&self, chat_id: &str, handed: AgentEvent) -> bool {
        self.turn_in_flight(chat_id) && self.inject_event(chat_id, handed)
    }

    pub(crate) fn refresh_delegated(&self, chat_id: &str) {
        self.inner.refresh_delegated(chat_id);
    }

    pub(crate) fn stop_delegated(&self, chat_id: &str) -> Vec<String> {
        let Some(delegations) = self.inner.delegations.get() else {
            return Vec::new();
        };
        let turn = self
            .turn_in_flight(chat_id)
            .then(|| self.inner.doc_host())
            .flatten()
            .map(|host| crate::delegation::current_turn(&host, chat_id));
        let held = delegations.waiting_on(chat_id).is_some();
        let stopped = delegations.stop_parent(chat_id, turn.as_deref());
        if held {
            lock(&self.inner.held_ends).remove(chat_id);
            if turn.is_none() && !self.turn_in_flight(chat_id) {
                self.inner.set_status_with_completion(
                    chat_id,
                    SessionStatus::Idle,
                    false,
                    None,
                    Some(DoneStatus::Interrupted),
                );
            }
        }
        stopped.into_iter().map(|task| task.child_chat_id).collect()
    }

    pub(crate) fn voice_manager(&self) -> crate::voice::VoiceManager {
        self.inner.voice.clone()
    }

    pub fn set_ipc_port(&self, port: u16) {
        self.inner
            .ipc_port
            .store(port, std::sync::atomic::Ordering::Release);
        self.inner.ipc_ready.notify_waiters();
    }

    pub fn set_no_ipc_port(&self) {
        self.inner
            .ipc_none
            .store(true, std::sync::atomic::Ordering::Release);
        self.inner.ipc_ready.notify_waiters();
    }

    async fn ipc_port_ready(&self, limit: std::time::Duration) {
        self.inner.ipc_port_ready(limit).await;
    }

    pub fn set_ipc_token_file(&self, path: std::path::PathBuf) {
        *lock(&self.inner.ipc_token_file) = Some(path);
    }

    pub async fn serve_mcp_endpoint(
        &self,
        service: Arc<dyn zeron_rpc::RpcService>,
    ) -> std::io::Result<()> {
        let external = self
            .inner
            .mcp_servers
            .get()
            .map(crate::mcp_servers::McpServers::gateway);
        let pool = self
            .inner
            .mcp_servers
            .get()
            .map(crate::mcp_servers::McpServers::external_pool);
        self.serve_mcp_endpoint_with_backends(service, external, pool)
            .await
    }

    pub async fn serve_mcp_endpoint_with_external(
        &self,
        service: Arc<dyn zeron_rpc::RpcService>,
        external: Option<Arc<dyn zeron_mcp::http::ExternalMcpProxy>>,
    ) -> std::io::Result<()> {
        let pool = self
            .inner
            .mcp_servers
            .get()
            .map(crate::mcp_servers::McpServers::external_pool);
        self.serve_mcp_endpoint_with_backends(service, external, pool)
            .await
    }

    pub async fn serve_mcp_endpoint_with_backends(
        &self,
        service: Arc<dyn zeron_rpc::RpcService>,
        external: Option<Arc<dyn zeron_mcp::http::ExternalMcpProxy>>,
        pool: Option<Arc<dyn zeron_mcp::ExternalMcpPool>>,
    ) -> std::io::Result<()> {
        let tools_pool = pool.clone();
        let inner_weak = Arc::downgrade(&self.inner);
        let wait_observer: zeron_mcp::BlockingWaitObserver =
            Arc::new(move |chat_id: &str, wait_id: u64, active: bool| {
                if let Some(inner) = inner_weak.upgrade() {
                    inner.note_auth_blocking_wait(chat_id, wait_id, active);
                }
            });
        let inner_weak_dispatch = Arc::downgrade(&self.inner);
        let dispatch_observer: zeron_mcp::ToolDispatchObserver =
            Arc::new(move |chat_id: &str, dispatch: zeron_mcp::AuthenticatedToolDispatch| {
                if let Some(inner) = inner_weak_dispatch.upgrade() {
                    inner.note_auth_tool_dispatch(chat_id, dispatch);
                }
            });
        let factory: zeron_mcp::http::ToolsFactory = Arc::new(move |origin: &zeron_mcp::Origin| {
            let chat = origin.chat_id.clone().unwrap_or_default();
            Arc::new(
                zeron_mcp::Tools::with_pool(
                    Arc::new(zeron_mcp::Zeron::with_client(
                        zeron_rpc::memory_client(zeron_rpc::agent_service(service.clone(), chat)),
                        origin.clone(),
                    )),
                    tools_pool.clone(),
                )
                .with_wait_observer(wait_observer.clone())
                .with_dispatch_observer(dispatch_observer.clone()),
            )
        });
        let endpoint =
            zeron_mcp::http::McpHttpServer::bind_with_backends(factory, external, pool).await?;
        #[cfg(unix)]
        endpoint.set_peer_authorizer(Arc::new(|peer_pid: u32, origin: &zeron_mcp::Origin| {
            let Some(chat_id) = origin.chat_id.as_deref().filter(|s| !s.is_empty()) else {
                return false;
            };
            zeron_harness::process::registry::authorize_peer_pid_for_chat(peer_pid, chat_id)
        }));
        *lock(&self.inner.mcp_endpoint) = Some(Arc::new(endpoint));
        Ok(())
    }

    pub fn set_mcp_peer_authorizer(&self, auth: zeron_mcp::http::PeerAuthorizer) {
        if let Some(ep) = lock(&self.inner.mcp_endpoint).as_ref() {
            ep.set_peer_authorizer(auth);
        }
    }

    pub fn retain_viewer(&self, chat_id: &str) -> Viewer {
        lock(&self.inner.viewers.open)
            .entry(chat_id.to_owned())
            .or_default()
            .count += 1;
        self.inner.viewers.bump();
        Viewer {
            viewers: self.inner.viewers.clone(),
            chat_id: chat_id.to_owned(),
        }
    }

    pub fn set_plugins(&self, plugins: crate::plugins::Plugins) {
        let _ = self.inner.plugins.set(plugins);
    }

    pub fn set_mcp_servers(&self, mcp_servers: Arc<crate::mcp_servers::McpServers>) {
        let _ = self.inner.mcp_servers.set(mcp_servers);
    }

    pub fn set_doc_host(&self, host: DocHost) {
        let mut slot = lock(&self.inner.doc_host);
        if slot.is_none() {
            *slot = Some(host);
        }
    }

    pub fn clear_doc_host(&self) {
        lock(&self.inner.doc_host).take();
        lock(&self.inner.mcp_endpoint).take();
    }

    pub(crate) fn set_scratch_root(&self, root: std::path::PathBuf) {
        let _ = self.inner.scratch_root.set(root);
    }

    pub fn set_generated_images(
        &self,
        uploads: crate::uploads::Uploads,
        allowed_root: std::path::PathBuf,
    ) {
        let _ = self.inner.generated_images.set((uploads, allowed_root));
    }

    pub fn set_titles(&self, titles: crate::titles::TitleGenerator) {
        let _ = self.inner.titles.set(titles);
    }

    pub fn follow_chat_deletions(&self, mut chats: watch::Receiver<Vec<zeron_proto::Chat>>) {
        let weak = Arc::downgrade(&self.inner);
        let mut known: std::collections::HashSet<String> =
            chats.borrow_and_update().iter().map(|c| c.id.clone()).collect();
        tokio::spawn(async move {
            while chats.changed().await.is_ok() {
                let now: std::collections::HashSet<String> =
                    chats.borrow_and_update().iter().map(|c| c.id.clone()).collect();
                let Some(inner) = weak.upgrade() else { return };
                let sessions = SessionsEngine { inner };
                for gone in known.difference(&now) {
                    if !sessions.has_run(gone) {
                        continue;
                    }
                    tracing::info!(chat = %gone, "chat deleted; ending its run");
                    let sessions = sessions.clone();
                    let chat_id = gone.clone();
                    tokio::spawn(async move {
                        if let Err(err) = sessions.terminate(&chat_id).await {
                            tracing::warn!(chat = %chat_id, error = %err, "ending a deleted chat's run failed");
                        }
                    });
                }
                known = now;
            }
        });
    }

    pub fn set_turn_listener(&self, listener: TurnListener) {
        let _ = self.inner.turn_listener.set(listener);
    }

    fn note_turn_start(&self, chat_id: &str, cwd: &str) {
        if let Some(listener) = self.inner.turn_listener.get() {
            listener(chat_id, cwd);
        }
    }

    fn doc_handle(&self, chat_id: &str) -> Result<Arc<ChatDocHandle>, EngineError> {
        let host = self
            .inner
            .doc_host()
            .ok_or_else(|| EngineError::Other("doc host not wired into sessions engine".into()))?;
        host.open(chat_id)
    }

    pub fn watch_sessions(&self) -> watch::Receiver<Vec<Session>> {
        self.inner
            .activity_tx
            .get()
            .unwrap_or(&self.inner.sessions_tx)
            .subscribe()
    }

    #[cfg(test)]
    pub(crate) fn seed_status(&self, chat_id: &str, status: SessionStatus) {
        self.inner.set_status(chat_id, status, true);
    }

    pub fn session_status(&self, chat_id: &str) -> Option<Session> {
        lock(&self.inner.statuses).get(chat_id).cloned()
    }

    pub fn steers_mid_turn(&self, harness: HarnessId) -> bool {
        self.inner
            .registry
            .descriptors()
            .iter()
            .find(|d| d.id == harness)
            .is_some_and(HarnessDescriptor::steers_mid_turn)
    }

    pub fn turn_started_ms(&self, chat_id: &str) -> Option<i64> {
        lock(&self.inner.statuses)
            .get(chat_id)
            .filter(|session| is_active(session))
            .and_then(|session| session.started_at)
            .map(|started| started.timestamp_millis())
    }

    pub fn turn_in_flight(&self, chat_id: &str) -> bool {
        lock(&self.inner.statuses)
            .get(chat_id)
            .is_some_and(is_active)
    }

    pub fn holds_background_work(&self, chat_id: &str) -> bool {
        lock(&self.inner.runs)
            .get(chat_id)
            .is_some_and(|h| h.turn.background_live())
    }

    pub fn await_background(
        &self,
        chat_id: &str,
        task_ids: &[String],
        waiting: bool,
    ) -> Result<zeron_harness::MarkOutcome, AwaitRefused> {
        let turn = lock(&self.inner.runs)
            .get(chat_id)
            .map(|h| h.turn.clone())
            .ok_or(AwaitRefused::NoRun)?;
        turn.mark_awaited(task_ids, waiting).map_err(|refused| match refused {
            zeron_harness::MarkRefused::NoWake => AwaitRefused::NoWake,
        })
    }

    pub fn stop_waiting(&self, chat_id: &str) -> bool {
        let Some(turn) = lock(&self.inner.runs).get(chat_id).map(|h| h.turn.clone()) else {
            return false;
        };
        turn.clear_awaited();
        true
    }

    pub fn show_command(&self, chat_id: &str, command: crate::commands::CommandTask) {
        lock(&self.inner.command_tasks)
            .entry(chat_id.to_owned())
            .or_default()
            .push(command);
        self.inner.publish_background_tasks(chat_id);
    }

    pub fn retain_commands(
        &self,
        chat_id: &str,
        device: &Option<String>,
        keep: impl Fn(&str) -> bool,
    ) {
        let changed = {
            let mut shown = lock(&self.inner.command_tasks);
            let Some(commands) = shown.get_mut(chat_id) else {
                return;
            };
            let before = commands.len();
            commands.retain(|c| &c.device != device || keep(&c.id));
            let changed = commands.len() != before;
            if commands.is_empty() {
                shown.remove(chat_id);
            }
            changed
        };
        if changed {
            self.inner.publish_background_tasks(chat_id);
        }
    }

    pub fn hide_command(&self, chat_id: &str, task_id: &str) {
        let device = lock(&self.inner.command_tasks)
            .get(chat_id)
            .and_then(|commands| commands.iter().find(|c| c.task.id == task_id))
            .map(|c| (c.device.clone(), c.id.clone()));
        if let Some((device, id)) = device {
            self.retain_commands(chat_id, &device, |shown| shown != id);
        }
    }

    pub fn shown_commands_on(&self, chat_id: &str, device: &Option<String>) -> usize {
        lock(&self.inner.command_tasks)
            .get(chat_id)
            .map_or(0, |commands| {
                commands.iter().filter(|c| &c.device == device).count()
            })
    }

    pub fn heartbeat(&self, chat_id: &str) {
        self.inner.touch_session(chat_id);
    }

    pub fn stop_background_task(&self, chat_id: &str, task_id: &str) -> bool {
        lock(&self.inner.runs)
            .get(chat_id)
            .is_some_and(|h| h.turn.stop_background_process(task_id))
    }

    pub async fn background_task_output(
        &self,
        chat_id: &str,
        task_id: &str,
    ) -> Option<zeron_proto::BackgroundTaskOutput> {
        let turn = lock(&self.inner.runs).get(chat_id)?.turn.clone();
        let task_id = task_id.to_owned();
        tokio::task::spawn_blocking(move || turn.background_output(&task_id))
            .await
            .ok()
            .flatten()
    }

    pub async fn read_tool_output(
        &self,
        doc_id: &str,
        tool_id: &str,
        requested_execution_key: Option<&str>,
        offset: u64,
    ) -> Result<zeron_proto::ToolOutputChunk, crate::tool_output::ToolOutputError> {
        if let Some(req) = requested_execution_key
            && req.is_empty()
        {
            return Err(crate::tool_output::ToolOutputError::NotAvailable);
        }
        let handle = self
            .doc_handle(doc_id)
            .map_err(|_| crate::tool_output::ToolOutputError::NotAvailable)?;
        let entries = handle
            .doc()
            .read_entries()
            .map_err(|_| crate::tool_output::ToolOutputError::NotAvailable)?;
        let matching_parts: Vec<(&zeron_proto::ToolCall, bool, bool, Option<String>)> = entries
            .iter()
            .flat_map(|entry| entry.parts.iter())
            .filter_map(|part| match part {
                MessagePart::Tool {
                    id,
                    call,
                    resolved,
                    privacy_suppressed,
                    execution_key,
                    ..
                } if id == tool_id => {
                    Some((call, *resolved, *privacy_suppressed, execution_key.clone()))
                }
                _ => None,
            })
            .collect();
        let selected = match requested_execution_key {
            Some(req_key) => matching_parts
                .into_iter()
                .rev()
                .find(|(_, _, _, key)| key.as_deref() == Some(req_key)),
            None => {
                if matching_parts.len() != 1 {
                    return Err(crate::tool_output::ToolOutputError::NotAvailable);
                }
                matching_parts.into_iter().next()
            }
        };
        let execution_key = match selected {
            None => return Err(crate::tool_output::ToolOutputError::NotAvailable),
            Some((_, _, true, _)) => return Err(crate::tool_output::ToolOutputError::NotACommand),
            Some((call, _, false, _)) if !matches!(call, zeron_proto::ToolCall::Exec { .. }) => {
                return Err(crate::tool_output::ToolOutputError::NotACommand);
            }
            Some((_, false, false, _)) => {
                return Err(crate::tool_output::ToolOutputError::NotFinished);
            }
            Some((_, true, false, None)) => {
                return Err(crate::tool_output::ToolOutputError::NotAvailable);
            }
            Some((_, true, false, Some(key))) => key,
        };
        let journal = self.inner.journal.clone();
        let (doc_id, tool_id) = (doc_id.to_owned(), tool_id.to_owned());
        tokio::task::spawn_blocking(move || {
            crate::tool_output::read(&journal, &doc_id, &tool_id, &execution_key, offset)
        })
        .await
        .map_err(|e| {
            crate::tool_output::ToolOutputError::Journal(crate::run_journal::JournalError::Io(
                std::io::Error::other(e.to_string()),
            ))
        })?
    }

    pub fn run_counts(&self) -> crate::runner::RunCounts {
        let (active, waiting) = {
            let statuses = lock(&self.inner.statuses);
            (
                statuses.values().filter(|s| is_active(s)).count(),
                statuses
                    .values()
                    .filter(|s| s.status == SessionStatus::AwaitingInput)
                    .count(),
            )
        };
        crate::runner::RunCounts {
            active,
            waiting,
            background: self.background_count()
                + self
                    .inner
                    .delegations
                    .get()
                    .map_or(0, |d| d.parents_expecting(Utc::now())),
        }
    }

    pub fn background_count(&self) -> usize {
        let parked: Vec<String> = lock(&self.inner.runs)
            .iter()
            .filter(|(_, run)| run.turn.background_live())
            .map(|(chat, _)| chat.clone())
            .collect();
        parked
            .iter()
            .filter(|chat| !self.turn_in_flight(chat))
            .count()
    }

    pub fn chats_with_work(&self) -> Vec<String> {
        let mut chats: std::collections::BTreeSet<String> = lock(&self.inner.statuses)
            .iter()
            .filter(|(_, session)| is_active(session))
            .map(|(chat, _)| chat.clone())
            .collect();
        chats.extend(
            lock(&self.inner.runs)
                .iter()
                .filter(|(_, run)| run.turn.background_live())
                .map(|(chat, _)| chat.clone()),
        );
        chats.into_iter().collect()
    }

    pub fn active_count(&self) -> usize {
        lock(&self.inner.statuses)
            .values()
            .filter(|session| is_active(session))
            .count()
    }

    pub fn any_active(&self) -> bool {
        lock(&self.inner.statuses).values().any(is_active)
            || lock(&self.inner.runs)
                .values()
                .any(|r| r.voice_active.live())
    }

    pub fn defers_to_turn_end(
        &self,
        chat_id: &str,
        request: Option<(HarnessId, &RunRequest)>,
    ) -> bool {
        if !self.turn_in_flight(chat_id) {
            return false;
        }
        let live = lock(&self.inner.runs).get(chat_id).map(|h| {
            (
                h.runtime_config.harness_id,
                h.steerable
                    && request.is_none_or(|(id, r)| h.runtime_config.route(id, r).is_some()),
            )
        });
        live.is_some_and(|(harness, routable)| routable && !self.steers_mid_turn(harness))
    }

    pub fn live_harness(&self, chat_id: &str) -> Option<HarnessId> {
        if !self.turn_in_flight(chat_id) {
            return None;
        }
        lock(&self.inner.runs).get(chat_id).map(|h| h.runtime_config.harness_id)
    }

    pub fn live_run_matches_config(
        &self,
        chat_id: &str,
        config: &zeron_proto::ChatConfig,
    ) -> bool {
        if !self.turn_in_flight(chat_id) {
            return true;
        }
        let runs = lock(&self.inner.runs);
        let Some(handle) = runs.get(chat_id) else {
            return true;
        };
        let r = &handle.runtime_config.request;
        handle.runtime_config.harness_id == config.harness
            && r.model == config.model
            && r.reasoning == config.reasoning
            && r.model_options == config.model_options
    }

    pub fn note_provider_switch(
        &self,
        chat_id: &str,
        harness_id: HarnessId,
        doc: &ChatDocHandle,
        before_message_id: Option<&str>,
    ) {
        self.inner
            .note_provider_switch(chat_id, harness_id, doc, before_message_id);
    }

    pub fn live_run_update_pending(&self, chat_id: &str) -> bool {
        let harness = lock(&self.inner.runs)
            .get(chat_id)
            .map(|h| h.runtime_config.harness_id);
        harness.is_some_and(|harness| self.inner.registry.update_pending(harness))
    }

    pub fn live_run_steerable(&self, chat_id: &str) -> bool {
        lock(&self.inner.runs)
            .get(chat_id)
            .is_some_and(|h| h.steerable && !h.retiring.load(std::sync::atomic::Ordering::Acquire))
    }

    pub fn last_request(&self, chat_id: &str) -> Option<RunRequest> {
        lock(&self.inner.last_requests).get(chat_id).cloned()
    }

    pub fn subscribe(
        &self,
        chat_id: &str,
        after_seq: u64,
    ) -> Result<(Vec<JournaledEvent>, broadcast::Receiver<JournaledEvent>), EngineError> {
        let rx = {
            let mut hubs = lock(&self.inner.hubs);
            hubs.entry(chat_id.to_string())
                .or_insert_with(|| broadcast::channel(1024).0)
                .subscribe()
        };
        let replay = self
            .inner
            .journal
            .replay(chat_id, after_seq)?
            .into_iter()
            .map(|(seq, event)| JournaledEvent { seq, event })
            .collect();
        Ok((replay, rx))
    }

    pub async fn start_idle(
        &self,
        chat_id: &str,
        request: RunRequest,
    ) -> Result<String, EngineError> {
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(8);
        loop {
            let stale = lock(&self.inner.runs).get(chat_id).map(|run| {
                (
                    run.voice.as_ref().is_some_and(|v| v.invalidated()),
                    run.voice_active.live(),
                )
            });
            match stale {
                Some((true, false)) => {
                    if self.turn_in_flight(chat_id) {
                        return Err(EngineError::Other(
                            "identity changed during delegated work".into(),
                        ));
                    }
                    self.interrupt(chat_id).await?;
                    break;
                }
                Some((true, _)) => {
                    if tokio::time::Instant::now() >= deadline {
                        return Err(EngineError::Other("voice cleanup in progress".into()));
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                }
                _ => break,
            }
        }
        self.dispatch_inner(
            chat_id,
            HarnessId::Codex,
            request,
            None,
            false,
            0,
            None,
            true,
        )
        .await
    }

    pub(crate) fn take_voice_bridge(
        &self,
        chat_id: &str,
    ) -> Option<(
        zeron_harness::codex::realtime::RealtimeHandle,
        tokio::sync::broadcast::Receiver<zeron_proto::voice::VoiceEvent>,
        Arc<VoiceActivity>,
    )> {
        let mut runs = lock(&self.inner.runs);
        let run = runs.get_mut(chat_id)?;
        Some((
            run.voice.clone()?,
            run.voice.as_ref()?.events.subscribe(),
            run.voice_active.clone(),
        ))
    }

    pub async fn dispatch(
        &self,
        chat_id: &str,
        harness_id: HarnessId,
        request: RunRequest,
        message_id: Option<String>,
    ) -> Result<String, EngineError> {
        self.dispatch_with(chat_id, harness_id, request, message_id, false, 0, None)
            .await
    }

    #[allow(clippy::too_many_arguments)]
    fn dispatch_with<'a>(
        &'a self,
        chat_id: &'a str,
        harness_id: HarnessId,
        request: RunRequest,
        message_id: Option<String>,
        startup_retry: bool,
        spawn_attempt: u8,
        stops_seen: Option<u64>,
    ) -> futures::future::BoxFuture<'a, Result<String, EngineError>> {
        Box::pin(self.dispatch_inner(
            chat_id,
            harness_id,
            request,
            message_id,
            startup_retry,
            spawn_attempt,
            stops_seen,
            false,
        ))
    }

    #[allow(clippy::too_many_arguments)]
    async fn dispatch_inner(
        &self,
        chat_id: &str,
        harness_id: HarnessId,
        mut request: RunRequest,
        mut message_id: Option<String>,
        startup_retry: bool,
        spawn_attempt: u8,
        stops_seen: Option<u64>,
        idle: bool,
    ) -> Result<String, EngineError> {
        let scratch_root = self
            .inner
            .scratch_root
            .get()
            .cloned()
            .unwrap_or_else(|| crate::repos::home_dir().join(".zeron").join("scratch"));
        request.cwd = crate::repos::resolve_chat_cwd(&request.cwd, &scratch_root)
            .map_err(EngineError::Other)?;
        zeron_proto::invocation::validate_harness_invocations(&request.prompt, harness_id)
            .map_err(EngineError::Other)?;
        if let Some(id) = &message_id
            && self.inner.reviving(chat_id, id)
            && lock(&self.inner.runs).contains_key(chat_id)
        {
            self.inner.drop_revival(chat_id, id);
            tracing::info!(chat = %chat_id, "auto-resume skipped: the chat moved on");
            return Ok(String::new());
        }
        request.mcp = None;
        request.extra_mcp.clear();
        request.system_instructions = None;
        request.disable_native_subagents = false;
        request.code_mode = false;
        request.zeron_mcp_only = false;
        let routed = lock(&self.inner.runs).get(chat_id).map(|h| {
            (
                h.run_id.clone(),
                h.steerable && !h.retiring.load(std::sync::atomic::Ordering::Acquire),
                h.runtime_config.route(harness_id, &request),
                h.steer_tx.clone(),
                h.turn.clone(),
                h.turn_state.clone(),
                h.routed_steers.clone(),
                h.fork_history_sent.clone(),
                h.retiring.clone(),
                h.credential.clone(),
                h.binary.clone(),
                h.runtime_config.harness.clone(),
                h.side_chats_only,
                h.code_mode,
                h.zeron_mcp_only,
                h.delegation,
                h.extra_mcp_key.clone(),
                h.tools_mode,
            )
        });
        if let Some((
            run_id,
            steerable,
            route,
            steer_tx,
            turn,
            turn_state,
            ledger,
            history_sent,
            retiring,
            credential,
            binary,
            live_harness,
            side_chats_only,
            code_mode,
            zeron_mcp_only,
            delegation,
            extra_mcp_key,
            tools_mode,
        )) = routed
        {
            if idle {
                return if route == Some(false) && harness_id == HarnessId::Codex {
                    Ok(run_id)
                } else {
                    Err(EngineError::Other("incompatible live runtime".into()))
                };
            }
            let route = if self
                .credential_changed(chat_id, harness_id, credential.as_deref())
                .await
                || self
                    .binary_changed(chat_id, harness_id, live_harness, binary.as_deref())
                    .await
                || self.native_subagents_changed(chat_id, harness_id, side_chats_only)
                || self.code_mode_changed(chat_id, harness_id, code_mode)
                || self.zeron_mcp_only_changed(chat_id, harness_id, zeron_mcp_only)
                || self.delegation_changed(chat_id, delegation)
                || self.extra_mcp_changed(chat_id, harness_id, &request, &extra_mcp_key)
                || self.tools_mode_changed(chat_id, harness_id, &request, tools_mode)
            {
                None
            } else {
                route
            };
            let user_id = message_id.clone().unwrap_or_else(new_id);
            let mut bootstrap = None;
            let same_runtime = route.is_some();
            let reconfigure = route == Some(true);
            let accepted = if steerable && same_runtime {
                bootstrap =
                    self.warm_fork_history(chat_id, harness_id, &request.prompt, &history_sent);
                let delivered = bootstrap.as_deref().unwrap_or(&request.prompt);
                let message = SteerMessage {
                    prompt: if harness_id == HarnessId::Opencode {
                        delivered.to_owned()
                    } else {
                        zeron_proto::invocation::harness_prompt(delivered, harness_id)
                    },
                    message_id: Some(user_id.clone()),
                    attachments: request.attachments.clone(),
                    config: reconfigure.then(|| Box::new(request.clone())),
                };
                if let Ok(permit) = steer_tx.reserve().await {
                    let handle = self.doc_handle(chat_id)?;
                    match self.inner.registry.while_update_clear(harness_id, || {
                        let mut st = lock(&turn_state);
                        let mut pending = lock(&ledger);
                        if pending.closed {
                            return Ok(false);
                        }
                        handle.write_user_message(&user_id, &request.prompt, now_ms())?;
                        let scoped = turn.generation_scoped_stop();
                        let turn_gen = st.assign_steer_generation(scoped);
                        if scoped {
                            turn.record_steer_gen(&user_id, turn_gen);
                        }
                        pending.entries.push_back(RoutedSteer {
                            prompt: request.prompt.clone(),
                            message_id: user_id.clone(),
                            fork_history: bootstrap.is_some(),
                            after_stop: retiring.load(std::sync::atomic::Ordering::Acquire),
                            request: Some(Box::new(request.clone())),
                            turn_gen,
                        });
                        permit.send(message);
                        Ok::<bool, EngineError>(true)
                    }) {
                        Some(Ok(true)) => true,
                        Some(Ok(false)) => false,
                        Some(Err(err)) => return Err(err),
                        None => false,
                    }
                } else {
                    false
                }
            } else {
                false
            };
            if accepted {
                if reconfigure {
                    if let Some(h) = lock(&self.inner.runs)
                        .get_mut(chat_id)
                        .filter(|h| h.run_id == run_id)
                    {
                        h.runtime_config.request = request.clone();
                    }
                    lock(&self.inner.last_requests).insert(chat_id.to_string(), request.clone());
                }
                self.note_turn_start(chat_id, &request.cwd);
                if self.is_live(chat_id, &run_id) {
                    if bootstrap.is_some() {
                        history_sent.store(true, std::sync::atomic::Ordering::Release);
                    }
                    self.set_status(chat_id, SessionStatus::Working, false);
                    self.inner.note_message(chat_id, &request.prompt);
                    return Ok(run_id);
                }
                let reclaimed = {
                    let mut ledger = lock(&ledger);
                    let before = ledger.entries.len();
                    ledger.entries.retain(|s| s.message_id != user_id);
                    ledger.entries.len() != before
                };
                if !reclaimed {
                    self.inner.note_message(chat_id, &request.prompt);
                    return Ok(run_id);
                }
                message_id = Some(user_id);
            }
            if !same_runtime {
                tracing::info!(
                    chat = %chat_id,
                    "restarting live harness to apply changed run configuration"
                );
            }
            self.terminate(chat_id).await?;
        }

        if let Some(id) = &message_id
            && lock(&self.inner.cancelled_sends)
                .get_mut(chat_id)
                .is_some_and(|ids| ids.remove(id))
        {
            tracing::info!(chat = %chat_id, "message cancelled by a later Stop: not dispatched");
            return Ok(String::new());
        }
        tracing::debug!(target: "first_word", chat = %chat_id, "dispatch: fresh run");
        let harness = self.inner.registry.resolve(harness_id)?;
        let handle = self.doc_handle(chat_id)?;
        let user_id = message_id.unwrap_or_else(new_id);
        let revival = {
            let mut revivals = lock(&self.inner.revivals);
            match revivals.get(chat_id) {
                Some(revival) if revival.message_id == user_id => revivals.remove(chat_id),
                _ => None,
            }
        };
        if !idle && revival.is_none() && !startup_retry && spawn_attempt == 0 {
            self.inner.journal.clear_resume_attempts(chat_id);
        }
        if !idle {
            self.inner
                .note_provider_switch(chat_id, harness_id, &handle, Some(&user_id));
            handle.write_user_message(&user_id, &request.prompt, now_ms())?;
        }
        let credential = self.inner.registry.run_credential(harness_id, Some(chat_id)).await;
        let binary = {
            let harness = harness.clone();
            tokio::task::spawn_blocking(move || binary_identity(harness.as_ref()))
                .await
                .ok()
                .flatten()
        };
        let side_chats_only = self.inner.side_chats_only(chat_id, harness_id);
        let code_mode = self.inner.registry.code_mode(harness_id);
        let zeron_mcp_only = self.inner.zeron_mcp_only(harness_id);
        let delegation = self.inner.delegation(chat_id);

        let mut resume_injected = false;
        if request.resume.is_none() {
            let live = |id: &String| !self.inner.resume_was_rejected(chat_id, id);
            request.resume = self
                .inner
                .resume_for(chat_id, &request.cwd, harness_id)
                .filter(live)
                .or_else(|| {
                    Inner::own_provider_session(handle.doc(), harness_id, &request.cwd).filter(live)
                });
            resume_injected = request.resume.is_some();
        }
        let revival = revival.map(|mut revival| {
            if request.resume.is_none() {
                revival.continuation = None;
            }
            revival
        });
        lock(&self.inner.last_requests).insert(chat_id.to_string(), request.clone());

        let run_id = new_id();
        let (steer_tx, steer_rx) = mpsc::channel::<SteerMessage>(32);
        let (cancel_tx, cancel_rx) = watch::channel(false);
        let (engine_tx, engine_rx) = mpsc::unbounded_channel::<AgentEvent>();
        let pending_inputs: PendingInputs = Arc::new(Mutex::new(HashMap::new()));
        let turn_state = Arc::new(Mutex::new(TurnState::new(idle)));
        let turn = TurnControl::default();

        let request_input = {
            let pending = pending_inputs.clone();
            let engine_tx = engine_tx.clone();
            let turn_state = turn_state.clone();
            let turn_for_input = turn.clone();
            Box::new(move |questions: Vec<UserInputQuestion>| {
                let (mut tx, rx) = oneshot::channel();
                let (answer_tx, answer_rx) = oneshot::channel();
                let request_id = new_id();
                {
                    let st = lock(&turn_state);
                    // Prefer the harness's active turn generation when tracked so a question
                    // raised immediately by a preserved post-Stop steer (G+1) before drive_run
                    // processes Done(Interrupted) for G is tagged G+1 instead of G.
                    let harness_gen = turn_for_input.turn_gen();
                    let turn_gen = if harness_gen > 0 && turn_for_input.generation_scoped_stop() {
                        harness_gen.max(st.generation)
                    } else {
                        st.generation
                    };
                    lock(&pending).insert(
                        request_id.clone(),
                        PendingInput {
                            turn_gen,
                            tx: answer_tx,
                        },
                    );
                }
                let _ = engine_tx.send(AgentEvent::InputRequested {
                    request_id: request_id.clone(),
                    questions,
                });
                let pending = pending.clone();
                let engine_tx = engine_tx.clone();
                tokio::spawn(async move {
                    tokio::select! {
                        answer = answer_rx => if let Ok(answer) = answer { let _ = tx.send(answer); },
                        _ = tx.closed() => {
                            lock(&pending).remove(&request_id);
                            let _ = engine_tx.send(AgentEvent::InputResolved {
                                request_id,
                                answers: Some(Vec::new()),
                            });
                        }
                    }
                });
                rx
            })
        };
        let interrupt_token = CancellationToken::new();
        let started = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let fork_history_sent = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (voice_handle, realtime, _voice_events) = zeron_harness::codex::realtime::channel();
        let voice_active = Arc::new(VoiceActivity::default());
        let controls = RunControls {
            realtime: (harness_id == HarnessId::Codex).then_some(realtime),
            execution_lease: None,
            request_input,
            steering: steer_rx,
            interrupt: interrupt_token.clone(),
            turn: turn.clone(),
        };

        let superseded = revival.is_some()
            && handle
                .doc()
                .read_entries()
                .unwrap_or_default()
                .iter()
                .rev()
                .find(|entry| entry.role == MessageRole::User)
                .is_some_and(|entry| entry.id != user_id);
        let mut runs = lock(&self.inner.runs);
        let stops = self.inner.user_stop_count(chat_id);
        let moved_on = superseded || (revival.is_some() && runs.contains_key(chat_id));
        let stopped = stops_seen.is_some_and(|seen| seen != stops);
        let shutting_down = stops_seen.is_some()
            && self
                .inner
                .shutting_down
                .load(std::sync::atomic::Ordering::Acquire);
        let deleted = self.inner.workspace().is_some_and(|ws| ws.chat_deleted(chat_id));
        if deleted {
            drop(runs);
            tracing::info!(chat = %chat_id, "run not started: the chat was deleted");
            return Ok(String::new());
        }
        if moved_on || stopped || shutting_down {
            drop(runs);
            if moved_on {
                tracing::info!(chat = %chat_id, "auto-resume skipped: the chat moved on");
            } else {
                tracing::info!(chat = %chat_id, stopped, "start retry abandoned");
                self.inner.abandon_retry(chat_id, shutting_down && !stopped);
            }
            return Ok(String::new());
        }
        if !idle {
            self.inner.journal.clear_user_stop(chat_id);
        }
        runs.insert(
            chat_id.to_string(),
            RunHandle {
                voice: (harness_id == HarnessId::Codex).then_some(voice_handle),
                voice_active: voice_active.clone(),
                run_id: run_id.clone(),
                steerable: harness.supports_steering(),
                runtime_config: RuntimeConfig::new(harness_id, &request, harness.clone()),
                steer_tx,
                interrupt_token,
                stops_turn_in_place: harness.supports_steering() && harness.stops_turn_in_place(),
                steer_stops_tool: harness.supports_steering()
                    && harness.stops_turn_in_place()
                    && harness.steer_stops_tool(),
                open_tools: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
                turn_state,
                redeliver: Arc::new(Mutex::new(Vec::new())),
                turn: turn.clone(),
                started: started.clone(),
                cancel: cancel_tx,
                engine_tx,
                pending_inputs,
                routed_steers: Arc::new(Mutex::new(RoutedSteerLedger::default())),
                fork_history_sent: fork_history_sent.clone(),
                retiring: Arc::new(std::sync::atomic::AtomicBool::new(false)),
                shutdown_cut: std::sync::atomic::AtomicBool::new(false),
                credential,
                binary,
                side_chats_only,
                code_mode,
                zeron_mcp_only,
                delegation,
                extra_mcp_key: self.inner.expected_extra_mcp_key(harness_id, &request),
                tools_mode: self.inner.zeron_tools_mode(harness_id, &request),
            },
        );
        drop(runs);
        self.set_status(
            chat_id,
            if idle {
                SessionStatus::Idle
            } else {
                SessionStatus::Working
            },
            true,
        );
        if !idle {
            self.inner.note_message(chat_id, &request.prompt);
        }

        let title = (!idle)
            .then(|| self.inner.titles.get().cloned())
            .flatten()
            .map(|titles| {
                crate::titles::TitleAfterFirstOutput::new(
                    titles,
                    chat_id,
                    harness_id,
                    &request.prompt,
                    &request.cwd,
                )
            });

        tokio::spawn(drive_run(
            self.inner.clone(),
            chat_id.to_string(),
            run_id.clone(),
            harness,
            request,
            handle.writer(),
            controls,
            engine_rx,
            cancel_rx,
            RunResumeState {
                idle,
                voice_active,
                user_message_id: user_id,
                resume_injected,
                startup_retry,
                spawn_attempt,
                revival,
                stops_seen: stops,
                fork_history_sent,
                started,
            },
            turn,
            side_chats_only,
            code_mode,
            zeron_mcp_only,
            title,
        ));
        Ok(run_id)
    }

    async fn credential_changed(
        &self,
        chat_id: &str,
        harness_id: HarnessId,
        started_with: Option<&str>,
    ) -> bool {
        if self.turn_in_flight(chat_id) || self.holds_background_work(chat_id) {
            return false;
        }
        match self.inner.registry.run_credential(harness_id, Some(chat_id)).await {
            Some(now) if Some(now.as_str()) != started_with => {
                tracing::info!(chat = %chat_id, harness = ?harness_id,
                    "credential changed; replacing the parked session");
                true
            }
            _ => false,
        }
    }

    async fn binary_changed(
        &self,
        chat_id: &str,
        harness_id: HarnessId,
        harness: Arc<dyn Harness>,
        started_with: Option<&str>,
    ) -> bool {
        let Some(started_with) = started_with else {
            return false;
        };
        if self.turn_in_flight(chat_id) || self.holds_background_work(chat_id) {
            return false;
        }
        let now = tokio::task::spawn_blocking(move || binary_identity(harness.as_ref()))
            .await
            .ok()
            .flatten();
        match now {
            Some(now) if now != started_with => {
                tracing::info!(chat = %chat_id, harness = ?harness_id,
                    "agent CLI changed on disk; replacing the parked session");
                true
            }
            _ => false,
        }
    }

    fn native_subagents_changed(
        &self,
        chat_id: &str,
        harness_id: HarnessId,
        started_side_chats_only: bool,
    ) -> bool {
        let side_chats_only = self.inner.side_chats_only(chat_id, harness_id);
        if started_side_chats_only == side_chats_only
            || self.turn_in_flight(chat_id)
            || self.holds_background_work(chat_id)
        {
            return false;
        }
        tracing::info!(chat = %chat_id, harness = ?harness_id,
            "native subagents switched; replacing the parked session");
        true
    }

    fn delegation_changed(&self, chat_id: &str, started: zeron_mcp::Delegation) -> bool {
        if started == self.inner.delegation(chat_id)
            || self.turn_in_flight(chat_id)
            || self.holds_background_work(chat_id)
        {
            return false;
        }
        tracing::info!(chat = %chat_id, "background delegation switched; replacing the parked session");
        true
    }

    fn code_mode_changed(
        &self,
        chat_id: &str,
        harness_id: HarnessId,
        started_code_mode: bool,
    ) -> bool {
        let code_mode = self.inner.registry.code_mode(harness_id);
        if started_code_mode == code_mode
            || self.turn_in_flight(chat_id)
            || self.holds_background_work(chat_id)
        {
            return false;
        }
        tracing::info!(chat = %chat_id, harness = ?harness_id,
            "code mode switched; replacing the parked session");
        true
    }

    fn zeron_mcp_only_changed(
        &self,
        chat_id: &str,
        harness_id: HarnessId,
        started: bool,
    ) -> bool {
        if started == self.inner.zeron_mcp_only(harness_id)
            || self.turn_in_flight(chat_id)
            || self.holds_background_work(chat_id)
        {
            return false;
        }
        tracing::info!(chat = %chat_id, harness = ?harness_id,
            "MCP servers switched; replacing the parked session");
        true
    }

    fn extra_mcp_changed(
        &self,
        chat_id: &str,
        harness_id: HarnessId,
        request: &RunRequest,
        started: &[u8; 32],
    ) -> bool {
        if self.turn_in_flight(chat_id) || self.holds_background_work(chat_id) {
            return false;
        }
        let current = self.inner.expected_extra_mcp_key(harness_id, request);
        if &current == started {
            return false;
        }
        tracing::info!(chat = %chat_id, "direct extra MCP servers changed; replacing the parked session");
        true
    }

    fn tools_mode_changed(
        &self,
        chat_id: &str,
        harness_id: HarnessId,
        request: &RunRequest,
        started: ZeronToolsMode,
    ) -> bool {
        let current = self.inner.zeron_tools_mode(harness_id, request);
        if current == started {
            return false;
        }
        tracing::info!(
            chat = %chat_id,
            harness = ?harness_id,
            ?started,
            ?current,
            "Zeron tools transport changed; replacing the runtime"
        );
        true
    }

    pub fn transport_restart_blocked_by_busy(
        &self,
        chat_id: &str,
        harness_id: HarnessId,
        request: &RunRequest,
    ) -> bool {
        if !self.turn_in_flight(chat_id) && !self.holds_background_work(chat_id) {
            return false;
        }
        let wanted = self.inner.zeron_tools_mode(harness_id, request);
        lock(&self.inner.runs)
            .get(chat_id)
            .is_some_and(|h| h.tools_mode != wanted)
    }

    pub fn config_requires_transport_restart(
        &self,
        chat_id: &str,
        harness_id: HarnessId,
        access: zeron_proto::AccessMode,
    ) -> bool {
        let wanted = self.inner.zeron_tools_mode_for_access(harness_id, access);
        lock(&self.inner.runs)
            .get(chat_id)
            .is_some_and(|h| h.tools_mode != wanted)
    }

    fn warm_fork_history(
        &self,
        chat_id: &str,
        harness_id: HarnessId,
        prompt: &str,
        sent: &std::sync::atomic::AtomicBool,
    ) -> Option<String> {
        if sent.load(std::sync::atomic::Ordering::Acquire) {
            return None;
        }
        let session = lock(&self.inner.harness_sessions)
            .get(chat_id)
            .map(|known| known.session_id.clone())
            .filter(|id| !id.is_empty());
        let handle = self.doc_handle(chat_id).ok()?;
        self.inner.fork_history_prompt(
            chat_id,
            handle.doc(),
            harness_id,
            prompt,
            None,
            ProviderSession::Continued(session.as_deref()),
        )
    }

    pub async fn steer(
        &self,
        chat_id: &str,
        prompt: &str,
        message_id: Option<String>,
    ) -> Result<SteerOutcome, EngineError> {
        self.steer_at(chat_id, prompt, message_id, now_ms()).await
    }

    pub(crate) async fn steer_at(
        &self,
        chat_id: &str,
        prompt: &str,
        message_id: Option<String>,
        issued_at: i64,
    ) -> Result<SteerOutcome, EngineError> {
        self.steer_with(chat_id, prompt, Vec::new(), message_id, issued_at)
            .await
    }

    pub(crate) async fn steer_with(
        &self,
        chat_id: &str,
        prompt: &str,
        attachments: Vec<String>,
        message_id: Option<String>,
        issued_at: i64,
    ) -> Result<SteerOutcome, EngineError> {
        let target = lock(&self.inner.runs)
            .get(chat_id)
            .filter(|h| h.steerable && !h.retiring.load(std::sync::atomic::Ordering::Acquire))
            .map(|h| {
                (
                    h.run_id.clone(),
                    h.runtime_config.harness_id,
                    h.steer_tx.clone(),
                    h.turn.clone(),
                    h.turn_state.clone(),
                    h.routed_steers.clone(),
                    h.fork_history_sent.clone(),
                    h.retiring.clone(),
                )
            });
        let Some((run_id, harness_id, steer_tx, turn, turn_state, ledger, history_sent, retiring)) =
            target
        else {
            return Ok(SteerOutcome::NotSteerable);
        };
        zeron_proto::invocation::validate_harness_invocations(prompt, harness_id)
            .map_err(EngineError::Other)?;
        let user_id = message_id.unwrap_or_else(new_id);
        let bootstrap = self.warm_fork_history(chat_id, harness_id, prompt, &history_sent);
        let delivered = bootstrap.as_deref().unwrap_or(prompt);
        let sent_with = self.last_request(chat_id).map(|mut request| {
            request.prompt = prompt.to_string();
            request.attachments = attachments.clone();
            Box::new(request)
        });
        let message = SteerMessage {
            prompt: if harness_id == HarnessId::Opencode {
                delivered.to_owned()
            } else {
                zeron_proto::invocation::harness_prompt(delivered, harness_id)
            },
            message_id: Some(user_id.clone()),
            attachments,
            config: None,
        };
        let Ok(permit) = steer_tx.reserve().await else {
            return Ok(SteerOutcome::NotSteerable);
        };
        let handle = self.doc_handle(chat_id)?;
        match self.inner.registry.while_update_clear(harness_id, || {
            let mut st = lock(&turn_state);
            let mut pending = lock(&ledger);
            if pending.closed {
                return Ok(false);
            }
            handle.write_user_message(&user_id, prompt, issued_at.min(now_ms()))?;
            let scoped = turn.generation_scoped_stop();
            let turn_gen = st.assign_steer_generation(scoped);
            if scoped {
                turn.record_steer_gen(&user_id, turn_gen);
            }
            pending.entries.push_back(RoutedSteer {
                prompt: prompt.to_string(),
                message_id: user_id.clone(),
                fork_history: bootstrap.is_some(),
                after_stop: retiring.load(std::sync::atomic::Ordering::Acquire),
                request: sent_with,
                turn_gen,
            });
            permit.send(message);
            Ok::<bool, EngineError>(true)
        }) {
            None => return Ok(SteerOutcome::DeferredByUpdate),
            Some(Err(err)) => return Err(err),
            Some(Ok(false)) => return Ok(SteerOutcome::NotSteerable),
            Some(Ok(true)) => {}
        }
        if let Some(request) = self.last_request(chat_id) {
            self.note_turn_start(chat_id, &request.cwd);
        }
        if self.is_live(chat_id, &run_id) {
            if bootstrap.is_some() {
                history_sent.store(true, std::sync::atomic::Ordering::Release);
            }
            self.set_status(chat_id, SessionStatus::Working, false);
            self.inner.note_message(chat_id, prompt);
            return Ok(SteerOutcome::Accepted);
        }
        let reclaimed = {
            let mut ledger = lock(&ledger);
            let before = ledger.entries.len();
            ledger.entries.retain(|s| s.message_id != user_id);
            ledger.entries.len() != before
        };
        if reclaimed {
            return Ok(SteerOutcome::NotSteerable);
        }
        self.inner.note_message(chat_id, prompt);
        Ok(SteerOutcome::Accepted)
    }

    pub fn steer_stops_tool(&self, chat_id: &str) -> bool {
        use std::sync::atomic::Ordering::Acquire;
        if !self.turn_in_flight(chat_id) {
            return false;
        }
        lock(&self.inner.runs).get(chat_id).is_some_and(|h| {
            h.steer_stops_tool
                && h.steerable
                && h.started.load(Acquire)
                && !h.retiring.load(Acquire)
                && h.open_tools.load(Acquire) > 0
                && lock(&h.pending_inputs).is_empty()
        })
    }

    pub(crate) async fn steer_now(
        &self,
        chat_id: &str,
        prompt: &str,
        attachments: Vec<String>,
        message_id: Option<String>,
        issued_at: i64,
    ) -> Result<SteerOutcome, EngineError> {
        let from_another_chat = zeron_proto::agent_messages::agent_message_sender(prompt).is_some();
        if !from_another_chat
            && self.steer_stops_tool(chat_id)
            && self.stop_turn_keeping_runtime(chat_id).await
        {
            let earlier = lock(&self.inner.runs)
                .get(chat_id)
                .map(|h| std::mem::take(&mut *lock(&h.redeliver)))
                .unwrap_or_default();
            for steer in earlier {
                let attachments = steer
                    .request
                    .as_ref()
                    .map(|r| r.attachments.clone())
                    .unwrap_or_default();
                let outcome = self
                    .steer_with(
                        chat_id,
                        &steer.prompt,
                        attachments,
                        Some(steer.message_id),
                        now_ms(),
                    )
                    .await?;
                if outcome != SteerOutcome::Accepted {
                    tracing::warn!(chat = %chat_id, ?outcome, "an earlier steer didn't go again after the stop");
                }
            }
        }
        self.steer_with(chat_id, prompt, attachments, message_id, issued_at)
            .await
    }

    async fn stop_turn_keeping_runtime(&self, chat_id: &str) -> bool {
        use std::sync::atomic::Ordering::Acquire;
        const STOP_SETTLE: std::time::Duration = std::time::Duration::from_secs(15);
        let in_flight = self.turn_in_flight(chat_id);
        let target = {
            let runs = lock(&self.inner.runs);
            runs.get(chat_id)
                .filter(|h| {
                    h.stops_turn_in_place && h.started.load(Acquire) && !h.retiring.load(Acquire)
                })
                .and_then(|h| {
                    let mut st = lock(&h.turn_state);
                    let target_gen = st.stop_target(in_flight)?;
                    st.redeliver_on_stop_gen = Some(target_gen);
                    signal_stop(&h.turn, target_gen);
                    Some((
                        h.run_id.clone(),
                        h.turn_state.clone(),
                        target_gen,
                    ))
                })
        };
        let Some((run_id, turn_state, target_gen)) = target else {
            return false;
        };
        self.note_user_stop(chat_id);
        let deadline = tokio::time::Instant::now() + STOP_SETTLE;
        while tokio::time::Instant::now() < deadline {
            if !self.is_live(chat_id, &run_id) {
                return false;
            }
            let settled = {
                let st = lock(&turn_state);
                !st.active || st.generation != target_gen
            };
            if settled {
                return true;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        {
            let mut st = lock(&turn_state);
            if st.redeliver_on_stop_gen == Some(target_gen) {
                st.redeliver_on_stop_gen = None;
            }
        }
        tracing::warn!(chat = %chat_id, "a steer's turn stop did not settle; it waits for the turn");
        false
    }

    pub fn cancel_sent_messages(&self, chat_id: &str, message_ids: Vec<String>) {
        if message_ids.is_empty() {
            return;
        }
        lock(&self.inner.cancelled_sends)
            .entry(chat_id.to_string())
            .or_default()
            .extend(message_ids);
    }

    pub async fn interrupt(&self, chat_id: &str) -> Result<bool, EngineError> {
        self.note_user_stop(chat_id);
        self.terminate(chat_id).await
    }

    fn note_user_stop(&self, chat_id: &str) {
        *lock(&self.inner.user_stops)
            .entry(chat_id.to_string())
            .or_default() += 1;
        let live = if let Some(run) = lock(&self.inner.runs).get(chat_id) {
            run.shutdown_cut
                .store(false, std::sync::atomic::Ordering::Release);
            true
        } else {
            false
        };
        if live && self.turn_in_flight(chat_id) {
            self.inner.journal.note_user_stop(chat_id);
        }
    }

    pub async fn stop_turn(&self, chat_id: &str) -> Result<bool, EngineError> {
        const STOP_SETTLE: std::time::Duration = std::time::Duration::from_secs(15);
        enum StopTarget {
            Terminate,
            Idle,
            InPlace {
                run_id: String,
                parked: Vec<oneshot::Sender<Vec<UserInputAnswer>>>,
                turn_state: Arc<Mutex<TurnState>>,
                target_gen: u64,
            },
        }
        let in_flight = self.turn_in_flight(chat_id);
        let target = {
            let runs = lock(&self.inner.runs);
            match runs.get(chat_id).filter(|h| {
                h.stops_turn_in_place && h.started.load(std::sync::atomic::Ordering::Acquire)
            }) {
                None => StopTarget::Terminate,
                Some(h) => {
                    let mut st = lock(&h.turn_state);
                    match st.stop_target(in_flight) {
                        None => StopTarget::Idle,
                        Some(target_gen) => {
                            st.stop_requested_gen = Some(target_gen);
                            // Detach pending input resolvers owned by the stopped generation BEFORE
                            // signaling the harness so a preserved post-Stop steer (target_gen + 1)
                            // can never have its newly registered question cancelled by this Stop.
                            let drain_through = if h.turn.generation_scoped_stop() {
                                target_gen
                            } else {
                                u64::MAX
                            };
                            let parked =
                                drain_pending_inputs_up_to(&h.pending_inputs, drain_through);
                            signal_stop(&h.turn, target_gen);
                            StopTarget::InPlace {
                                run_id: h.run_id.clone(),
                                parked,
                                turn_state: h.turn_state.clone(),
                                target_gen,
                            }
                        }
                    }
                }
            }
        };
        let (run_id, parked, turn_state, target_gen) = match target {
            StopTarget::Terminate => {
                self.note_user_stop(chat_id);
                return self.terminate(chat_id).await;
            }
            StopTarget::Idle => return Ok(false),
            StopTarget::InPlace {
                run_id,
                parked,
                turn_state,
                target_gen,
            } => (run_id, parked, turn_state, target_gen),
        };
        self.note_user_stop(chat_id);
        for tx in parked {
            let _ = tx.send(Vec::new());
        }
        let deadline = tokio::time::Instant::now() + STOP_SETTLE;
        while tokio::time::Instant::now() < deadline {
            if !self.is_live(chat_id, &run_id) {
                return Ok(true);
            }
            let settled = {
                let st = lock(&turn_state);
                !st.active || st.generation != target_gen
            };
            if settled {
                return Ok(true);
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        tracing::warn!(chat = %chat_id, "turn stop did not settle; tearing the runtime down");
        self.terminate(chat_id).await
    }

    pub async fn terminate(&self, chat_id: &str) -> Result<bool, EngineError> {
        let target = lock(&self.inner.runs).get(chat_id).map(|h| {
            (
                h.run_id.clone(),
                h.interrupt_token.clone(),
                h.cancel.clone(),
                h.pending_inputs.clone(),
                h.routed_steers.clone(),
                h.retiring.clone(),
            )
        });
        let Some((run_id, token, cancel, pending, ledger, retiring)) = target else {
            return Ok(false);
        };
        {
            let _order = lock(&ledger);
            retiring.store(true, std::sync::atomic::Ordering::Release);
        }
        let _ = cancel.send(true);
        let parked: Vec<_> = lock(&pending).drain().map(|(_, entry)| entry.tx).collect();
        for tx in parked {
            let _ = tx.send(Vec::new());
        }
        token.cancel();
        for _ in 0..500 {
            if !self.is_live(chat_id, &run_id) {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        Ok(true)
    }

    pub fn has_run(&self, chat_id: &str) -> bool {
        lock(&self.inner.runs).contains_key(chat_id)
    }

    pub(crate) fn revival_pending(&self, chat_id: &str) -> bool {
        lock(&self.inner.revivals_starting).contains(chat_id)
    }

    pub fn inject_event(&self, chat_id: &str, event: AgentEvent) -> bool {
        lock(&self.inner.runs)
            .get(chat_id)
            .is_some_and(|h| h.engine_tx.send(event).is_ok())
    }

    pub fn respond_input(
        &self,
        chat_id: &str,
        request_id: &str,
        answers: Vec<UserInputAnswer>,
    ) -> Result<bool, EngineError> {
        let target = lock(&self.inner.runs)
            .get(chat_id)
            .map(|h| (h.pending_inputs.clone(), h.engine_tx.clone()));
        let Some((pending, engine_tx)) = target else {
            return Ok(false);
        };
        let Some(resolver) = lock(&pending).remove(request_id) else {
            return Ok(false);
        };
        let _ = resolver.tx.send(answers.clone());
        let _ = engine_tx.send(AgentEvent::InputResolved {
            request_id: request_id.to_string(),
            answers: Some(answers),
        });
        Ok(true)
    }

    pub(crate) fn reviving(&self, chat_id: &str) -> bool {
        lock(&self.inner.revivals).contains_key(chat_id)
    }

    pub fn recover_stale(&self) -> Result<usize, EngineError> {
        const MAX_AUTO_RESUME: u32 = 3;
        const RESUME_FRESH_MS: i64 = 12 * 60 * 60 * 1000;

        let mut cut_off: std::collections::BTreeMap<String, Option<i64>> = self
            .inner
            .journal
            .stale_sessions()?
            .into_iter()
            .map(|chat_id| (chat_id, None))
            .collect();
        for (chat_id, at) in self.inner.journal.shutdown_interrupts()? {
            if cut_off.contains_key(&chat_id) || self.inner.ended_by_shutdown(&chat_id) {
                cut_off.entry(chat_id).or_insert(Some(at));
            } else {
                tracing::info!(chat = %chat_id, "shutdown mark over a turn that ended otherwise: ignored");
                self.inner.journal.clear_shutdown_interrupt(&chat_id);
            }
        }
        let mut recovered = 0usize;
        for (chat_id, shutdown_at) in cut_off {
            self.inner.journal.clear_shutdown_interrupt(&chat_id);
            if lock(&self.inner.runs).contains_key(&chat_id) {
                continue;
            }
            let crashed = shutdown_at.is_none();
            let stopped = self.inner.journal.user_stopped(&chat_id);
            self.inner.journal.clear_user_stop(&chat_id);
            let handle = self.doc_handle(&chat_id)?;
            if let Some((session_id, cwd, Some(owner))) =
                self.inner.journal_harness_session(&chat_id)
            {
                self.inner
                    .remember_harness_session(&chat_id, &session_id, &cwd, owner);
            }
            let entries = handle.doc().read_entries().unwrap_or_default();
            let prompt = entries
                .iter()
                .rev()
                .find(|e| e.role == MessageRole::User)
                .and_then(|e| {
                    e.parts.iter().find_map(|p| match p {
                        MessagePart::Text { text, .. } => Some((e.id.clone(), text.clone())),
                        _ => None,
                    })
                });
            let now = now_ms();
            let fresh = match shutdown_at {
                Some(at) => now - at < RESUME_FRESH_MS,
                None => entries
                    .iter()
                    .rev()
                    .find(|e| e.status == Some(MessageStatus::Streaming))
                    .or_else(|| entries.last().filter(|e| e.role == MessageRole::User))
                    .is_some_and(|e| now - e.created_at < RESUME_FRESH_MS),
            };
            let tail = self
                .inner
                .journal
                .events_rev(&chat_id)
                .map(|events| turn_tail(events.map_while(Result::ok).map(|(_, e)| e), !crashed))
                .unwrap_or_default();
            let attempts = self
                .inner
                .journal
                .resume_attempts(&chat_id, now - RESUME_FRESH_MS);
            let request = prompt
                .as_ref()
                .and_then(|(_, text)| self.revival_request(&chat_id, text));
            if fresh && prompt.is_some() && request.is_none() {
                tracing::warn!(chat = %chat_id, "auto-resume skipped: no run config");
            }
            let pickup = match &request {
                Some((_, harness_id))
                    if fresh
                        && !stopped
                        && !(crashed && tail.finished)
                        && prompt
                            .as_ref()
                            .is_some_and(|(_, text)| !native_command(text, *harness_id)) =>
                {
                    if tail.awaiting_input {
                        Pickup::AwaitingAnswer
                    } else if attempts >= MAX_AUTO_RESUME {
                        Pickup::Exhausted
                    } else {
                        Pickup::Resume
                    }
                }
                _ => Pickup::Skip,
            };

            let note = match pickup {
                Pickup::Resume => "Run interrupted by engine restart — resuming".to_owned(),
                Pickup::AwaitingAnswer => "Run interrupted by engine restart while it waited \
                                           for your answer — send a message to continue"
                    .to_owned(),
                Pickup::Exhausted => format!(
                    "Run interrupted by engine restart — not resumed automatically after \
                     {MAX_AUTO_RESUME} tries in a row; send a message to continue"
                ),
                Pickup::Skip => "Run interrupted by engine restart".to_owned(),
            };
            if crashed {
                let done = AgentEvent::Done {
                    status: DoneStatus::Interrupted,
                    result: None,
                    error: Some(note.clone()),
                    session_id: None,
                };
                self.inner.publish(&chat_id, &done);
            }
            let stamped = handle.mark_abandoned_streams(&note)?.len();
            if stamped == 0 && pickup != Pickup::Resume && !stopped && !(crashed && tail.finished) {
                if let Some(last) = entries.last().filter(|e| e.role == MessageRole::User) {
                    handle.note_turn_failure(&last.id, &note)?;
                }
            }
            if pickup == Pickup::Resume {
                lock(&self.inner.resuming).insert(chat_id.clone());
            }
            self.inner.set_status_with_completion(
                &chat_id,
                SessionStatus::Idle,
                false,
                None,
                Some(DoneStatus::Interrupted),
            );
            tracing::info!(
                chat = %chat_id,
                stamped,
                crashed,
                ?pickup,
                attempts,
                reached_provider = tail.reached_provider,
                "recovered interrupted session"
            );
            recovered += 1;

            let (Pickup::Resume, Some((user_id, prompt_text)), Some((mut request, harness_id))) =
                (pickup, prompt, request)
            else {
                continue;
            };
            let attempt =
                self.inner
                    .journal
                    .note_resume_attempt(&chat_id, now, now - RESUME_FRESH_MS);
            let continuation = (tail.reached_provider && answered_in(&entries, &user_id))
                .then(|| revival_prompt(&prompt_text));
            lock(&self.inner.revivals).insert(
                chat_id.clone(),
                Revival {
                    message_id: user_id.clone(),
                    continuation,
                },
            );
            lock(&self.inner.revivals_starting).insert(chat_id.clone());
            request.resume = None;
            request.attachments = Vec::new();
            let sessions = self.clone();
            tokio::spawn(async move {
                let Some(host) = sessions.inner.doc_host() else {
                    lock(&sessions.inner.revivals_starting).remove(&chat_id);
                    return;
                };
                sessions
                    .ipc_port_ready(std::time::Duration::from_secs(10))
                    .await;
                if sessions.has_run(&chat_id) {
                    sessions.inner.drop_revival(&chat_id, &user_id);
                    tracing::info!(chat = %chat_id, "auto-resume skipped: the chat moved on");
                    lock(&sessions.inner.revivals_starting).remove(&chat_id);
                    host.kick_drains();
                    return;
                }
                match host
                    .dispatch_with_source_context(
                        &sessions,
                        &chat_id,
                        harness_id,
                        request,
                        Some(user_id.clone()),
                    )
                    .await
                {
                    Ok(run_id) if run_id.is_empty() => {}
                    Ok(_) => {
                        tracing::info!(chat = %chat_id, attempt, "auto-resumed interrupted run")
                    }
                    Err(err) => {
                        sessions.inner.drop_revival(&chat_id, &user_id);
                        tracing::warn!(chat = %chat_id, error = %err, "auto-resume dispatch failed");
                        let note = format!(
                            "Run interrupted by engine restart, and couldn't be resumed ({err}). \
                             Send a message to continue."
                        );
                        if let Err(err) = handle.note_turn_failure(&user_id, &note) {
                            tracing::warn!(chat = %chat_id, error = %err, "noting a failed resume failed");
                        }
                        if lock(&sessions.inner.resuming).remove(&chat_id) {
                            sessions.inner.set_status_with_completion(
                                &chat_id,
                                SessionStatus::Idle,
                                false,
                                None,
                                Some(DoneStatus::Interrupted),
                            );
                        }
                    }
                }
                lock(&sessions.inner.revivals_starting).remove(&chat_id);
                host.kick_drains();
            });
        }
        Ok(recovered)
    }

    fn revival_request(&self, chat_id: &str, prompt: &str) -> Option<(RunRequest, HarnessId)> {
        let host = self.inner.doc_host()?;
        let mut request = self
            .last_request(chat_id)
            .or_else(|| host.request_from_chat_row(chat_id, prompt))
            .or_else(|| {
                let (_, cwd, _) = self.inner.journal_harness_session(chat_id)?;
                Some(RunRequest {
                    mcp: None,
                    prompt: String::new(),
                    harness: None,
                    model: None,
                    reasoning: None,
                    model_options: Default::default(),
                    cwd,
                    sandbox: zeron_proto::SandboxLevel::WorkspaceWrite,
                    auto_approve: false,
                    access: Default::default(),
                    plan: false,
                    code_mode: false,
                    zeron_mcp_only: false,
                    attachments: Vec::new(),
                    resume: None,
                    worktree: None,
                    env: Default::default(),
                    extra_mcp: Vec::new(),
                    system_instructions: None,
                    disable_native_subagents: false,
                })
            })?;
        request.prompt = prompt.to_owned();
        let harness_id = host.harness_for_request(chat_id, &request);
        Some((request, harness_id))
    }

    pub async fn shutdown(&self) {
        self.inner
            .shutting_down
            .store(true, std::sync::atomic::Ordering::Release);
        self.warm_stop_all().await;
        self.inner.voice.retire();
        if self
            .inner
            .revive_after_shutdown
            .load(std::sync::atomic::Ordering::Acquire)
        {
            let working: Vec<String> = lock(&self.inner.statuses)
                .values()
                .filter(|session| session.status == SessionStatus::Working)
                .map(|session| session.chat_id.clone())
                .collect();
            let runs = lock(&self.inner.runs);
            for chat_id in working {
                if let Some(run) = runs
                    .get(&chat_id)
                    .filter(|h| !h.retiring.load(std::sync::atomic::Ordering::Acquire))
                {
                    run.shutdown_cut
                        .store(true, std::sync::atomic::Ordering::Release);
                }
            }
        } else {
            let live: Vec<String> = lock(&self.inner.runs).keys().cloned().collect();
            for chat_id in live {
                if self.turn_in_flight(&chat_id) {
                    self.inner.journal.note_user_stop(&chat_id);
                }
            }
        }
        let chats: Vec<String> = lock(&self.inner.runs).keys().cloned().collect();
        for chat_id in chats {
            if let Err(err) = self.terminate(&chat_id).await {
                tracing::warn!(chat = %chat_id, error = %err, "shutdown interrupt failed");
            }
        }
        self.inner.journal.flush_all();
    }

    pub fn forgo_revival(&self) {
        self.inner
            .revive_after_shutdown
            .store(false, std::sync::atomic::Ordering::Release);
    }

    fn is_live(&self, chat_id: &str, run_id: &str) -> bool {
        lock(&self.inner.runs)
            .get(chat_id)
            .is_some_and(|h| h.run_id == run_id)
    }

    fn set_status(&self, chat_id: &str, status: SessionStatus, fresh_start: bool) {
        self.inner.set_status(chat_id, status, fresh_start);
    }
}

fn tool_image_id(chat_id: &str, bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let chat = format!("{:x}", Sha256::digest(chat_id.as_bytes()));
    format!("tool-{}-{:x}", &chat[..16], Sha256::digest(bytes))
}

impl Inner {
    async fn store_tool_result_images(
        &self,
        chat_id: &str,
        tool_id: &str,
        payloads: Vec<zeron_proto::ToolResultImage>,
    ) -> Vec<String> {
        let Some((uploads, _)) = self.generated_images.get() else {
            tracing::warn!(
                chat = %chat_id,
                tool = %tool_id,
                "tool image dropped: uploads are not configured"
            );
            return Vec::new();
        };
        let uploads = uploads.clone();
        let chat_id = chat_id.to_owned();
        let tool_id = tool_id.to_owned();
        let chat_for_log = chat_id.clone();
        let tool_for_log = tool_id.clone();
        tokio::task::spawn_blocking(move || {
            use base64::Engine as _;
            let mut paths = Vec::new();
            for (index, payload) in payloads.into_iter().enumerate().take(4) {
                let bytes = match base64::engine::general_purpose::STANDARD
                    .decode(payload.data_base64.trim())
                {
                    Ok(bytes) => bytes,
                    Err(err) => {
                        tracing::warn!(
                            chat = %chat_id,
                            tool = %tool_id,
                            index,
                            error = %err,
                            "tool image rejected"
                        );
                        continue;
                    }
                };
                let id = tool_image_id(&chat_id, &bytes);
                match uploads.store_shown_image(&id, &payload.name, &bytes) {
                    Ok(image) => paths.push(image.path),
                    Err(err) => {
                        tracing::warn!(
                            chat = %chat_id,
                            tool = %tool_id,
                            index,
                            error = %err,
                            "tool image rejected"
                        );
                    }
                }
            }
            paths
        })
        .await
        .unwrap_or_else(|err| {
            tracing::warn!(
                chat = %chat_for_log,
                tool = %tool_for_log,
                error = %err,
                "tool image store failed"
            );
            Vec::new()
        })
    }

    async fn prepare_generated_image(
        &self,
        chat_id: &str,
        event: AgentEvent,
        seen: &mut std::collections::HashSet<String>,
    ) -> Vec<AgentEvent> {
        let mut parents = Vec::new();
        let mut leaf = event;
        while let AgentEvent::Subagent {
            parent_tool_use_id,
            event,
        } = leaf
        {
            parents.push(parent_tool_use_id);
            leaf = *event;
        }
        let events = match leaf {
            AgentEvent::GeneratedImage { id, path, .. } => {
                let key = std::iter::once(chat_id)
                    .chain(parents.iter().map(String::as_str))
                    .chain(std::iter::once(id.as_str()))
                    .collect::<Vec<_>>()
                    .join("\0");
                if seen.contains(&key) {
                    return vec![];
                }
                let result = if let Some((uploads, allowed_root)) = self.generated_images.get() {
                    let uploads = uploads.clone();
                    let root = allowed_root.clone();
                    let stable_key = key.clone();
                    tokio::task::spawn_blocking(move || {
                        uploads.import_generated_image(
                            std::path::Path::new(&path),
                            &root,
                            &stable_key,
                        )
                    })
                    .await
                    .unwrap_or_else(|err| Err(EngineError::Other(err.to_string())))
                } else {
                    Err(EngineError::Other(
                        "Generated image intake is not configured".into(),
                    ))
                };
                match result {
                    Ok(image) => {
                        seen.insert(key);
                        vec![AgentEvent::GeneratedImage {
                            id,
                            path: image.path,
                            name: image.name,
                            mime_type: image.mime_type,
                        }]
                    }
                    Err(err) => {
                        tracing::warn!(chat = %chat_id, error = %err, "generated image import failed");
                        vec![
                            AgentEvent::ToolResult {
                                id: id.strip_suffix(":image").unwrap_or(&id).into(),
                                is_error: true,
                                output: None,
                                diff: None,
                                preview_paths: Vec::new(),
                                image_payloads: Vec::new(),
                                exit_code: None,
                            },
                            AgentEvent::Error {
                                message: "Generated image unavailable".into(),
                            },
                        ]
                    }
                }
            }
            AgentEvent::ToolResult {
                id,
                is_error,
                output,
                diff,
                preview_paths: _,
                image_payloads,
                exit_code,
            } if !image_payloads.is_empty() => {
                let stored = self
                    .store_tool_result_images(chat_id, &id, image_payloads)
                    .await;
                vec![AgentEvent::ToolResult {
                    id,
                    is_error,
                    output,
                    diff,
                    preview_paths: stored,
                    image_payloads: Vec::new(),
                    exit_code,
                }]
            }
            AgentEvent::ToolResult {
                id,
                is_error,
                output,
                diff,
                preview_paths,
                image_payloads,
                exit_code,
            } if !preview_paths.is_empty() => {
                tracing::warn!(chat = %chat_id, tool = %id, "tool preview paths without stored images dropped");
                vec![AgentEvent::ToolResult {
                    id,
                    is_error,
                    output,
                    diff,
                    preview_paths: Vec::new(),
                    image_payloads,
                    exit_code,
                }]
            }
            other => vec![other],
        };
        events
            .into_iter()
            .map(|mut event| {
                for parent in parents.iter().rev() {
                    event = AgentEvent::Subagent {
                        parent_tool_use_id: parent.clone(),
                        event: Box::new(event),
                    };
                }
                event
            })
            .collect()
    }

    fn publish(&self, chat_id: &str, event: &AgentEvent) -> u64 {
        self.publish_with_execution_key(chat_id, event, None)
    }

    fn publish_with_execution_key(
        &self,
        chat_id: &str,
        event: &AgentEvent,
        execution_key: Option<&str>,
    ) -> u64 {
        let seq = match self
            .journal
            .append_with_execution_key(chat_id, event, execution_key)
        {
            Ok(seq) => seq,
            Err(err) => {
                tracing::error!(chat = %chat_id, error = %err, "journal append failed");
                0
            }
        };
        if matches!(event, AgentEvent::Done { .. }) {
            self.journal.clear_user_stop(chat_id);
        }
        let problem = match event {
            AgentEvent::Error { message } => Some(message.as_str()),
            AgentEvent::Done { error: Some(error), .. } => Some(error.as_str()),
            _ => None,
        };
        if let (Some(message), Some(plugins)) = (problem, self.plugins.get()) {
            plugins.agents().observe_problem(chat_id, message);
        }
        if let (AgentEvent::Done { result: Some(reply), .. }, Some(plugins)) = (event, self.plugins.get()) {
            plugins.agents().observe_reply(chat_id, reply);
        }
        if let Some(hub) = lock(&self.hubs).get(chat_id) {
            let _ = hub.send(JournaledEvent {
                seq,
                event: event.clone(),
            });
        }
        seq
    }

    fn awaiting_input(&self, chat_id: &str) -> bool {
        lock(&self.statuses)
            .get(chat_id)
            .is_some_and(|session| session.status == SessionStatus::AwaitingInput)
    }

    fn view_state(&self, chat_id: &str) -> (bool, Option<tokio::time::Instant>) {
        let state = self.viewers.state(chat_id);
        (state.count > 0, state.left_at)
    }

    fn touch_session(&self, chat_id: &str) {
        let now = Utc::now();
        let session = {
            let mut statuses = lock(&self.statuses);
            let Some(entry) = statuses.get_mut(chat_id) else {
                return;
            };
            if !touch_due(entry, now) {
                return;
            }
            entry.updated_at = now;
            let session = entry.clone();
            let mut list: Vec<Session> = statuses.values().cloned().collect();
            list.sort_by(|a, b| a.chat_id.cmp(&b.chat_id));
            self.sessions_tx.send_replace(list);
            session
        };
        if self.activity_tx.get().is_none()
            && let Some(ws) = self.workspace()
        {
            ws.record_session(&session);
        }
    }

    fn set_status(&self, chat_id: &str, status: SessionStatus, fresh_start: bool) {
        self.set_status_with_completion(chat_id, status, fresh_start, None, None);
    }

    fn set_running_subagents(&self, chat_id: &str, running: usize) {
        let running = u32::try_from(running).unwrap_or(u32::MAX);
        let session = {
            let mut statuses = lock(&self.statuses);
            let Some(entry) = statuses.get_mut(chat_id) else {
                return;
            };
            if entry.running_subagents == running {
                return;
            }
            entry.running_subagents = running;
            entry.updated_at = Utc::now();
            let session = entry.clone();
            let mut list: Vec<Session> = statuses.values().cloned().collect();
            list.sort_by(|a, b| a.chat_id.cmp(&b.chat_id));
            self.sessions_tx.send_replace(list);
            session
        };
        if self.activity_tx.get().is_none()
            && let Some(ws) = self.workspace()
        {
            ws.record_session(&session);
        }
    }

    fn set_background_tasks(&self, chat_id: &str, tasks: Vec<zeron_proto::BackgroundTask>) {
        {
            let mut runtime = lock(&self.runtime_tasks);
            if tasks.is_empty() {
                runtime.remove(chat_id);
            } else {
                runtime.insert(chat_id.to_owned(), tasks);
            }
        }
        self.publish_background_tasks(chat_id);
    }

    fn publish_background_tasks(&self, chat_id: &str) {
        let mut tasks = lock(&self.runtime_tasks)
            .get(chat_id)
            .cloned()
            .unwrap_or_default();
        if let Some(commands) = lock(&self.command_tasks).get(chat_id) {
            tasks.extend(commands.iter().map(|c| c.task.clone()));
        }
        let session = {
            let mut statuses = lock(&self.statuses);
            let Some(entry) = statuses.get_mut(chat_id) else {
                return;
            };
            if entry.background_tasks == tasks {
                return;
            }
            entry.background_tasks = tasks;
            entry.updated_at = Utc::now();
            let session = entry.clone();
            let mut list: Vec<Session> = statuses.values().cloned().collect();
            list.sort_by(|a, b| a.chat_id.cmp(&b.chat_id));
            self.sessions_tx.send_replace(list);
            session
        };
        if self.activity_tx.get().is_none()
            && let Some(ws) = self.workspace()
        {
            ws.record_session(&session);
        }
    }

    fn has_pending_steers(&self, chat_id: &str, run_id: &str) -> bool {
        lock(&self.runs)
            .get(chat_id)
            .filter(|h| h.run_id == run_id)
            .is_some_and(|h| !lock(&h.routed_steers).entries.is_empty())
    }

    fn set_status_with_completion(
        &self,
        chat_id: &str,
        status: SessionStatus,
        fresh_start: bool,
        completed_turn: Option<String>,
        outcome: Option<DoneStatus>,
    ) {
        let now = Utc::now();
        let delegated = self.delegated_waits(chat_id);
        let resumes = {
            let mut resuming = lock(&self.resuming);
            if status == SessionStatus::Working {
                resuming.remove(chat_id);
            }
            resuming.contains(chat_id)
        };
        let (mut completed_turn, mut outcome) = (completed_turn, outcome);
        if status == SessionStatus::Idle && delegated.is_some() {
            let mut held = lock(&self.held_ends);
            let end = held.entry(chat_id.to_owned()).or_insert_with(|| HeldEnd {
                since: now,
                completed_turn: None,
                outcome: None,
            });
            end.completed_turn = completed_turn.take().or(end.completed_turn.take());
            end.outcome = outcome.take().or(end.outcome.take());
        } else if let Some(end) = lock(&self.held_ends).remove(chat_id)
            && status == SessionStatus::Idle
        {
            completed_turn = completed_turn.or(end.completed_turn);
            outcome = outcome.or(end.outcome);
        }
        if status != SessionStatus::Idle {
            lock(&self.runtime_waits).remove(chat_id);
        }
        let waiting = (status == SessionStatus::Idle)
            .then(|| self.compose_waiting(chat_id, delegated))
            .flatten();
        let session = {
            let mut statuses = lock(&self.statuses);
            let entry = statuses
                .entry(chat_id.to_string())
                .or_insert_with(|| Session {
                    last_completed_turn: None,
                    chat_id: chat_id.to_string(),
                    device_id: self.device_id.clone(),
                    status,
                    started_at: None,
                    updated_at: now,
                    last_turn_outcome: None,
                    terminal_activity: None,
                    running_subagents: 0,
                    background_tasks: Vec::new(),
                    waiting: None,
                    blocked_on_wait: false,
                });
            let was_active = matches!(
                entry.status,
                SessionStatus::Working | SessionStatus::AwaitingInput
            );
            let was = entry.status;
            entry.waiting = waiting;
            if status != SessionStatus::Working || !was_active {
                entry.blocked_on_wait = false;
            }
            if let Some(turn) = completed_turn {
                entry.last_completed_turn = Some(turn);
            }
            entry.status = status;
            if let Some(outcome) = outcome {
                entry.last_turn_outcome = Some(zeron_proto::NativeTurnOutcome {
                    status: outcome,
                    finished_at: now,
                    resumes: resumes && outcome == DoneStatus::Interrupted,
                });
            } else if status == SessionStatus::Errored {
                entry.last_turn_outcome = Some(zeron_proto::NativeTurnOutcome {
                    status: DoneStatus::Errored,
                    finished_at: now,
                    resumes: false,
                });
            } else if status == SessionStatus::Working && (fresh_start || !was_active) {
                entry.last_turn_outcome = None;
            }
            entry.updated_at = now;
            match status {
                SessionStatus::Working if fresh_start || !was_active => {
                    entry.started_at = Some(now);
                }
                SessionStatus::Working | SessionStatus::AwaitingInput => {}
                SessionStatus::Idle | SessionStatus::Errored => {
                    entry.started_at = None;
                }
            }
            let session = entry.clone();
            let mut list: Vec<Session> = statuses.values().cloned().collect();
            list.sort_by(|a, b| a.chat_id.cmp(&b.chat_id));
            self.sessions_tx.send_replace(list);
            (session, was)
        };
        let (session, was) = session;
        if self.activity_tx.get().is_none()
            && let Some(ws) = self.workspace()
        {
            ws.record_session(&session);
        }
        if status != was
            && matches!(status, SessionStatus::AwaitingInput | SessionStatus::Errored)
            && let Some(ws) = self.workspace()
            && let Err(error) = ws.wake_chat(chat_id, now)
        {
            tracing::warn!(chat = %chat_id, %error, "couldn't wake a sleeping chat");
        }
    }

    fn set_waiting(&self, chat_id: &str, waiting: Option<zeron_proto::SessionWaiting>) {
        {
            let mut waits = lock(&self.runtime_waits);
            match waiting {
                Some(waiting) => waits.insert(chat_id.to_owned(), waiting),
                None => waits.remove(chat_id),
            };
        }
        self.publish_waiting(chat_id);
    }

    fn delegated_waits(&self, chat_id: &str) -> Option<Vec<zeron_proto::WaitingOn>> {
        self.delegations.get()?.waiting_on(chat_id)
    }

    fn compose_waiting(
        &self,
        chat_id: &str,
        delegated: Option<Vec<zeron_proto::WaitingOn>>,
    ) -> Option<zeron_proto::SessionWaiting> {
        let runtime = lock(&self.runtime_waits).get(chat_id).cloned();
        let Some(delegated) = delegated else {
            return runtime;
        };
        let mut waiting = runtime.unwrap_or_else(|| zeron_proto::SessionWaiting {
            since: lock(&self.held_ends).get(chat_id).map_or_else(Utc::now, |end| end.since),
            on: Vec::new(),
        });
        waiting.on.extend(delegated);
        Some(waiting)
    }

    fn refresh_delegated(&self, chat_id: &str) {
        let delegated = self.delegated_waits(chat_id);
        let row = lock(&self.statuses).get(chat_id).map(|s| (s.status, s.waiting.is_some()));
        match (row, delegated) {
            (None, Some(_)) => {
                if let Some(old) = self
                    .workspace()
                    .and_then(|ws| ws.read_sessions().ok())
                    .into_iter()
                    .flatten()
                    .find(|s| s.chat_id == chat_id && s.device_id == self.device_id)
                {
                    lock(&self.statuses).insert(
                        chat_id.to_owned(),
                        Session {
                            status: SessionStatus::Idle,
                            started_at: None,
                            running_subagents: 0,
                            background_tasks: Vec::new(),
                            terminal_activity: None,
                            waiting: None,
                            blocked_on_wait: false,
                            ..old
                        },
                    );
                }
                self.set_status(chat_id, SessionStatus::Idle, false);
            }
            (Some((SessionStatus::Idle, _)), None) if lock(&self.held_ends).contains_key(chat_id) => {
                self.set_status(chat_id, SessionStatus::Idle, false);
            }
            (Some((SessionStatus::Idle, _)), _) => self.publish_waiting(chat_id),
            _ => {}
        }
    }

    fn set_blocked_on_wait(&self, chat_id: &str, blocked: bool) {
        self.change_row(chat_id, |row| {
            let changed = row.blocked_on_wait != blocked;
            row.blocked_on_wait = blocked;
            changed
        });
    }

    fn note_auth_blocking_wait(&self, chat_id: &str, wait_id: u64, active: bool) {
        let blocked = {
            let mut map = lock(&self.wait_state);
            let entry = map.entry(chat_id.to_owned()).or_default();
            if active {
                entry.auth_wait_ids.insert(wait_id);
            } else {
                entry.auth_wait_ids.remove(&wait_id);
            }
            let blocked = entry.is_blocked();
            if entry.auth_wait_ids.is_empty() && entry.open_tools == 0 {
                map.remove(chat_id);
            }
            blocked
        };
        self.set_blocked_on_wait(chat_id, blocked);
    }

    fn update_open_tools_wait_state(&self, chat_id: &str, open_tools: usize) {
        let blocked = {
            let mut map = lock(&self.wait_state);
            if open_tools == 0 && !map.contains_key(chat_id) {
                false
            } else {
                let entry = map.entry(chat_id.to_owned()).or_default();
                entry.open_tools = open_tools;
                let blocked = entry.is_blocked();
                if entry.auth_wait_ids.is_empty() && entry.open_tools == 0 {
                    map.remove(chat_id);
                }
                blocked
            }
        };
        self.set_blocked_on_wait(chat_id, blocked);
    }

    fn note_auth_tool_dispatch(
        &self,
        chat_id: &str,
        dispatch: zeron_mcp::AuthenticatedToolDispatch,
    ) {
        if !dispatch.from_cli {
            return;
        }
        const MAX_DISPATCHES_PER_GRANT: usize = 64;
        {
            let mut map = lock(&self.auth_dispatches);
            let by_grant = map.entry(chat_id.to_owned()).or_default();
            let buf = by_grant.entry(dispatch.grant_id).or_default();
            if buf.dispatches.len() < MAX_DISPATCHES_PER_GRANT {
                buf.dispatches.push(ObservedCliDispatch { dispatch });
            } else {
                buf.overflowed = true;
            }
        }
        if let Some(wake) = lock(&self.dispatch_wakes).get(chat_id).cloned() {
            wake.notify_one();
        }
    }

    fn register_dispatch_wake(&self, chat_id: &str) -> Arc<tokio::sync::Notify> {
        let wake = Arc::new(tokio::sync::Notify::new());
        lock(&self.dispatch_wakes).insert(chat_id.to_owned(), wake.clone());
        wake
    }

    fn unregister_dispatch_wake(&self, chat_id: &str, wake: &Arc<tokio::sync::Notify>) {
        let mut map = lock(&self.dispatch_wakes);
        if map.get(chat_id).is_some_and(|w| Arc::ptr_eq(w, wake)) {
            map.remove(chat_id);
        }
    }

    fn clear_stale_auth_tool_dispatches(&self, chat_id: &str, active_grant_id: Option<u64>) {
        let mut map = lock(&self.auth_dispatches);
        let Some(by_grant) = map.get_mut(chat_id) else {
            return;
        };
        by_grant.retain(|grant_id, _| *grant_id == active_grant_id);
        if by_grant.is_empty() {
            map.remove(chat_id);
        }
    }

    fn take_auth_tool_dispatches(
        &self,
        chat_id: &str,
        active_grant_id: Option<u64>,
    ) -> DrainedCliDispatches {
        let mut map = lock(&self.auth_dispatches);
        let Some(by_grant) = map.get_mut(chat_id) else {
            return DrainedCliDispatches::default();
        };
        let drained = by_grant
            .remove(&active_grant_id)
            .map(|buf| DrainedCliDispatches {
                dispatches: buf.dispatches,
                overflowed: buf.overflowed,
            })
            .unwrap_or_default();
        if by_grant.is_empty() {
            map.remove(chat_id);
        }
        drained
    }

    fn publish_waiting(&self, chat_id: &str) {
        let waiting = self.compose_waiting(chat_id, self.delegated_waits(chat_id));
        self.change_row(chat_id, |row| {
            let waiting = waiting.filter(|_| row.status == SessionStatus::Idle).map(|mut waiting| {
                if let Some(old) = &row.waiting {
                    waiting.since = waiting.since.min(old.since);
                }
                waiting
            });
            let changed = row.waiting != waiting;
            row.waiting = waiting;
            changed
        });
    }

    fn change_row(&self, chat_id: &str, change: impl FnOnce(&mut Session) -> bool) {
        let session = {
            let mut statuses = lock(&self.statuses);
            let Some(entry) = statuses.get_mut(chat_id) else {
                return;
            };
            if !change(entry) {
                return;
            }
            entry.updated_at = Utc::now();
            let session = entry.clone();
            let mut list: Vec<Session> = statuses.values().cloned().collect();
            list.sort_by(|a, b| a.chat_id.cmp(&b.chat_id));
            self.sessions_tx.send_replace(list);
            session
        };
        if self.activity_tx.get().is_none()
            && let Some(ws) = self.workspace()
        {
            ws.record_session(&session);
        }
    }

    fn doc_host(&self) -> Option<DocHost> {
        lock(&self.doc_host).clone()
    }

    fn continues_with_sent_message(&self, chat_id: &str) -> bool {
        self.doc_host()
            .and_then(|host| host.open(chat_id).ok())
            .is_some_and(|handle| handle.continues_with_sent_message())
    }

    pub(super) fn zeron_mcp_only(&self, harness_id: HarnessId) -> bool {
        self.registry.zeron_mcp_only(harness_id)
    }

    fn side_chats_only(&self, chat_id: &str, harness_id: HarnessId) -> bool {
        !self.registry.native_subagents(harness_id)
            && self.workspace().is_none_or(|ws| {
                !ws.parent_unknown(chat_id)
                    && !ws
                        .chat(chat_id)
                        .ok()
                        .flatten()
                        .is_some_and(|chat| chat.parent_chat_id.is_some())
            })
    }

    pub(super) fn delegation(&self, chat_id: &str) -> zeron_mcp::Delegation {
        if !self.async_delegation.get().is_some_and(|setting| setting.enabled())
            || zeron_proto::voice::is_orchestrator_chat(chat_id)
        {
            return zeron_mcp::Delegation::Off;
        }
        match self.workspace().and_then(|ws| ws.chat(chat_id).ok().flatten()) {
            Some(chat) if chat.child_kind == Some(zeron_proto::ChildKind::Subagent) => {
                zeron_mcp::Delegation::Child
            }
            Some(chat) if chat.parent_chat_id.is_some() => zeron_mcp::Delegation::Off,
            _ => zeron_mcp::Delegation::Parent,
        }
    }

    async fn ipc_port_ready(&self, limit: std::time::Duration) {
        let deadline = tokio::time::Instant::now() + limit;
        loop {
            let rung = self.ipc_ready.notified();
            if self.ipc_port.load(std::sync::atomic::Ordering::Acquire) != 0
                || self.ipc_none.load(std::sync::atomic::Ordering::Acquire)
            {
                return;
            }
            if tokio::time::timeout_at(deadline, rung).await.is_err() {
                return;
            }
        }
    }

    pub(super) fn external_server_names(&self) -> Vec<String> {
        self.mcp_servers
            .get()
            .map(|m| m.external_pool().ready_server_names())
            .unwrap_or_default()
    }

    pub(super) fn zeron_tools_mode(
        &self,
        harness_id: HarnessId,
        request: &RunRequest,
    ) -> ZeronToolsMode {
        self.zeron_tools_mode_for_access(harness_id, request.effective_access())
    }

    pub(super) fn zeron_tools_mode_for_access(
        &self,
        harness_id: HarnessId,
        access: zeron_proto::AccessMode,
    ) -> ZeronToolsMode {
        if let Some(endpoint) = lock(&self.mcp_endpoint).as_ref() {
            if legacy_mcp_enabled() {
                return ZeronToolsMode::LegacyMcp;
            }
            if harness_id == HarnessId::Codex && access != zeron_proto::AccessMode::FullAccess {
                return ZeronToolsMode::CompactBridge;
            }
            if !self.cli_shim_ready.load(std::sync::atomic::Ordering::Acquire)
                || !endpoint.has_peer_authenticated_transport()
            {
                return if harness_id == HarnessId::Codex {
                    ZeronToolsMode::CompactBridge
                } else {
                    ZeronToolsMode::LegacyMcp
                };
            }
            return ZeronToolsMode::CliOnly;
        }
        if self.ipc_port.load(std::sync::atomic::Ordering::Relaxed) != 0 {
            ZeronToolsMode::LegacyMcp
        } else {
            ZeronToolsMode::None
        }
    }

    fn allows_external_pool_calls_for(
        mode: ZeronToolsMode,
        access: zeron_proto::AccessMode,
    ) -> bool {
        mode == ZeronToolsMode::CliOnly || access == zeron_proto::AccessMode::FullAccess
    }

    fn include_managed_external_mcp_for(
        &self,
        mode: ZeronToolsMode,
        access: zeron_proto::AccessMode,
    ) -> bool {
        direct_mcp_enabled()
            || !Self::allows_external_pool_calls_for(mode, access)
            || lock(&self.mcp_endpoint).is_none()
    }

    pub(super) fn zeron_system_instructions(
        &self,
        chat_id: &str,
        mode: ZeronToolsMode,
        access: zeron_proto::AccessMode,
        side_chats_only: bool,
        waits: bool,
    ) -> Option<String> {
        let sandboxed_bridge = match mode {
            ZeronToolsMode::CliOnly => false,
            ZeronToolsMode::CompactBridge => true,
            ZeronToolsMode::LegacyMcp | ZeronToolsMode::None => return None,
        };
        let allow_external_pool_calls = Self::allows_external_pool_calls_for(mode, access);
        let delegation = self.delegation(chat_id);
        let external_servers = self.external_server_names();
        Some(zeron_mcp::cli_instructions(
            waits,
            side_chats_only,
            delegation,
            &external_servers,
            sandboxed_bridge,
            allow_external_pool_calls,
        ))
    }

    pub(super) fn build_zeron_tools(
        &self,
        chat_id: &str,
        harness_id: HarnessId,
        request: &RunRequest,
        side_chats_only: bool,
        waits: bool,
    ) -> ZeronToolsSetup {
        let access = request.effective_access();
        let cwd = Some(request.cwd.clone());
        let mode = self.zeron_tools_mode_for_access(harness_id, access);
        let fallback_mcp = |compact_bridge: bool| {
            let allow_external_pool_calls =
                Self::allows_external_pool_calls_for(
                    if compact_bridge {
                        ZeronToolsMode::CompactBridge
                    } else {
                        ZeronToolsMode::LegacyMcp
                    },
                    access,
                );
            match self.zeron_mcp(
                chat_id,
                side_chats_only,
                waits,
                compact_bridge,
                access,
                cwd.clone(),
                allow_external_pool_calls,
            ) {
                Some((server, grant)) => {
                    let final_mode = if compact_bridge {
                        ZeronToolsMode::CompactBridge
                    } else {
                        ZeronToolsMode::LegacyMcp
                    };
                    ZeronToolsSetup {
                        mode: final_mode,
                        mcp: Some(server),
                        grant,
                        run_file: None,
                        include_managed_external_mcp: self
                            .include_managed_external_mcp_for(final_mode, access),
                        system_instructions: self.zeron_system_instructions(
                            chat_id,
                            final_mode,
                            access,
                            side_chats_only,
                            waits,
                        ),
                        disable_native_subagents: compact_bridge && side_chats_only,
                    }
                }
                None => ZeronToolsSetup {
                    mode: ZeronToolsMode::None,
                    mcp: None,
                    grant: None,
                    run_file: None,
                    include_managed_external_mcp: self
                        .include_managed_external_mcp_for(ZeronToolsMode::None, access),
                    system_instructions: None,
                    disable_native_subagents: false,
                },
            }
        };

        match mode {
            ZeronToolsMode::None => ZeronToolsSetup {
                mode,
                mcp: None,
                grant: None,
                run_file: None,
                include_managed_external_mcp: self
                    .include_managed_external_mcp_for(ZeronToolsMode::None, access),
                system_instructions: None,
                disable_native_subagents: false,
            },
            ZeronToolsMode::CliOnly => {
                let Some(endpoint) = lock(&self.mcp_endpoint).clone() else {
                    return fallback_mcp(false);
                };
                let delegation = self.delegation(chat_id);
                let origin = zeron_mcp::Origin {
                    chat_id: Some(chat_id.to_owned()),
                    device_id: Some(self.device_id.clone()),
                    side_chats_only,
                    waits_on_background: waits,
                    delegation,
                    compact_bridge: false,
                    access,
                    cwd: cwd.clone(),
                    allow_external_pool_calls: true,
                };
                match endpoint.grant(origin) {
                    Ok(grant) => {
                        if let Err(err) = grant.require_uds_peer_identity() {
                            tracing::warn!(
                                error = %err,
                                "peer-authenticated local transport unavailable for CLI-only tools; falling back to MCP transport"
                            );
                            return fallback_mcp(harness_id == HarnessId::Codex);
                        }
                        match grant.run_file() {
                            Ok(run_file) => ZeronToolsSetup {
                                mode,
                                mcp: None,
                                grant: Some(grant),
                                run_file: Some(run_file),
                                include_managed_external_mcp: self
                                    .include_managed_external_mcp_for(mode, access),
                                system_instructions: self.zeron_system_instructions(
                                    chat_id,
                                    mode,
                                    access,
                                    side_chats_only,
                                    waits,
                                ),
                                disable_native_subagents: side_chats_only,
                            },
                            Err(err) => {
                                tracing::warn!(
                                    error = %err,
                                    "could not create per-run ZERON_RUN_FILE; falling back to MCP transport"
                                );
                                fallback_mcp(harness_id == HarnessId::Codex)
                            }
                        }
                    }
                    Err(err) => {
                        tracing::warn!(
                            error = %err,
                            "no token for CLI-only Zeron tools; falling back to MCP transport"
                        );
                        fallback_mcp(harness_id == HarnessId::Codex)
                    }
                }
            }
            ZeronToolsMode::CompactBridge => fallback_mcp(true),
            ZeronToolsMode::LegacyMcp => fallback_mcp(false),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn zeron_mcp(
        &self,
        chat_id: &str,
        side_chats_only: bool,
        waits: bool,
        compact_bridge: bool,
        access: zeron_proto::AccessMode,
        cwd: Option<String>,
        allow_external_pool_calls: bool,
    ) -> Option<(zeron_proto::McpServer, Option<zeron_mcp::http::Grant>)> {
        let command = crate::managed::mcp_executable()?.to_str()?.to_owned();
        let mut env: std::collections::BTreeMap<String, String> = [
            (zeron_proto::McpServer::CHAT_ID_ENV.to_owned(), chat_id.to_owned()),
            ("ZERON_DEVICE_ID".to_owned(), self.device_id.clone()),
        ]
        .into_iter()
        .collect();
        if side_chats_only {
            env.insert(
                zeron_proto::McpServer::SIDE_CHATS_ONLY_ENV.to_owned(),
                "1".to_owned(),
            );
        }
        if waits {
            env.insert(
                zeron_proto::McpServer::WAITS_ON_BACKGROUND_ENV.to_owned(),
                "1".to_owned(),
            );
        }
        if !allow_external_pool_calls {
            env.insert("ZERON_RESTRICT_EXTERNAL_POOL".to_owned(), "1".to_owned());
        }
        let delegation = self.delegation(chat_id);
        if let Some(value) = delegation.env_value() {
            env.insert(
                zeron_proto::McpServer::ASYNC_DELEGATION_ENV.to_owned(),
                value.to_owned(),
            );
        }
        let endpoint = lock(&self.mcp_endpoint).clone();
        if let Some(endpoint) = endpoint {
            let origin = zeron_mcp::Origin {
                chat_id: Some(chat_id.to_owned()),
                device_id: Some(self.device_id.clone()),
                side_chats_only,
                waits_on_background: waits,
                delegation,
                compact_bridge,
                access,
                cwd,
                allow_external_pool_calls,
            };
            match endpoint.grant(origin) {
                Ok(grant) => {
                    let url = endpoint.url();
                    env.insert(zeron_proto::McpServer::URL_ENV.to_owned(), url.clone());
                    env.insert(
                        zeron_proto::McpServer::TOKEN_ENV.to_owned(),
                        grant.token().to_owned(),
                    );
                    let headers = [(
                        "Authorization".to_owned(),
                        format!("Bearer {}", grant.token()),
                    )]
                    .into_iter()
                    .collect();
                    return Some((
                        zeron_proto::McpServer {
                            name: "zeron".into(),
                            command,
                            args: vec![MCP_PROXY_SUBCOMMAND.into()],
                            env,
                            http: Some(zeron_proto::McpHttp { url, headers }),
                        },
                        Some(grant),
                    ));
                }
                Err(err) => {
                    tracing::warn!(error = %err, "no token for the agent MCP endpoint; using the stdio server");
                }
            }
        }
        let port = self.ipc_port.load(std::sync::atomic::Ordering::Relaxed);
        if port == 0 {
            return None;
        }
        env.insert("ZERON_IPC_PORT".to_owned(), port.to_string());
        if let Some(path) = lock(&self.ipc_token_file)
            .as_ref()
            .and_then(|path| path.to_str())
        {
            env.insert(
                zeron_rpc::ipc_auth::TOKEN_FILE_ENV.to_owned(),
                path.to_owned(),
            );
        }
        Some((
            zeron_proto::McpServer {
                name: "zeron".into(),
                command,
                args: vec!["mcp".into()],
                env,
                http: None,
            },
            None,
        ))
    }

    pub(super) async fn refresh_mcp_servers_for_run(&self) {
        if let Some(mcp_servers) = self.mcp_servers.get() {
            mcp_servers.refresh_for_run().await;
        }
    }

    #[cfg(test)]
    pub(super) fn inject_mcp_cli_env(
        &self,
        env: &mut std::collections::BTreeMap<String, String>,
        grant: Option<&zeron_mcp::http::Grant>,
    ) {
        let Some(grant) = grant else {
            return;
        };
        if lock(&self.mcp_endpoint).is_none() {
            return;
        }
        match grant.run_file() {
            Ok(path) => {
                env.insert(
                    zeron_proto::McpServer::RUN_FILE_ENV.into(),
                    path.to_string_lossy().into_owned(),
                );
            }
            Err(err) => {
                tracing::warn!(error = %err, "could not create per-run Zeron CLI run file");
            }
        }
    }

    pub(super) fn extra_mcp_servers(
        &self,
        origin: Option<&zeron_mcp::Origin>,
        include_managed_external: bool,
    ) -> (Vec<zeron_proto::McpServer>, Vec<zeron_mcp::http::Grant>) {
        let mut out = self
            .plugins
            .get()
            .map(crate::plugins::Plugins::native_mcp_servers)
            .unwrap_or_default();
        let mut grants = Vec::new();
        let mut seen: std::collections::HashSet<String> = out
            .iter()
            .map(|s| s.name.clone())
            .collect();
        seen.insert("zeron".to_owned());

        if include_managed_external
            && let Some(mcp_servers) = self.mcp_servers.get()
        {
            let endpoint = lock(&self.mcp_endpoint).clone();
            let (managed, managed_grants) =
                mcp_servers.extra_mcp_servers(endpoint.as_deref(), origin);
            for server in managed {
                if seen.insert(server.name.clone()) {
                    out.push(server);
                }
            }
            grants.extend(managed_grants);
        }
        (out, grants)
    }

    pub(super) fn expected_extra_mcp_key(
        &self,
        harness_id: HarnessId,
        request: &RunRequest,
    ) -> [u8; 32] {
        let access = request.effective_access();
        let mode = self.zeron_tools_mode_for_access(harness_id, access);
        let include = self.include_managed_external_mcp_for(mode, access);
        let mut out = self
            .plugins
            .get()
            .map(crate::plugins::Plugins::native_mcp_servers)
            .unwrap_or_default();
        let mut seen: std::collections::HashSet<String> =
            out.iter().map(|s| s.name.clone()).collect();
        seen.insert("zeron".to_owned());
        if include
            && let Some(mcp_servers) = self.mcp_servers.get()
        {
            let endpoint = lock(&self.mcp_endpoint).clone();
            for server in mcp_servers.extra_mcp_server_descriptors(endpoint.as_deref()) {
                if seen.insert(server.name.clone()) {
                    out.push(server);
                }
            }
        }
        extra_mcp_digest(&out)
    }

    fn workspace(&self) -> Option<crate::workspace_host::WorkspaceHost> {
        self.doc_host().and_then(|host| host.workspace().cloned())
    }

    fn note_message(&self, chat_id: &str, text: &str) {
        if text.is_empty() || zeron_proto::delegation::wake_notice(text).is_some() {
            return;
        }
        if let Some(ws) = self.workspace() {
            ws.note_message(chat_id, text);
        }
    }

    fn remember_harness_session(
        &self,
        chat_id: &str,
        session_id: &str,
        cwd: &str,
        harness: HarnessId,
    ) {
        if session_id.is_empty() {
            return;
        }
        lock(&self.harness_sessions).insert(
            chat_id.to_string(),
            HarnessSessionRef {
                session_id: session_id.to_string(),
                cwd: cwd.to_string(),
                harness: Some(harness),
            },
        );
        if let Some(ws) = self.workspace() {
            ws.set_chat_harness_session(chat_id, session_id, cwd, Some(harness));
        }
    }

    fn resume_for(&self, chat_id: &str, cwd: &str, harness: HarnessId) -> Option<String> {
        let cwd_ok = |session_cwd: &str| session_cwd_matches(session_cwd, cwd);
        if let Some(known) = lock(&self.harness_sessions).get(chat_id).cloned()
            && let Some(owner) = known.harness
        {
            return (!known.session_id.is_empty() && cwd_ok(&known.cwd) && owner == harness)
                .then_some(known.session_id);
        }
        if let Some(ws) = self.workspace()
            && let Some(stored) = ws.chat_harness_session(chat_id)
        {
            if stored.session_id.is_empty() {
                return None;
            }
            let owner = stored.harness.or_else(|| {
                let (id, session_cwd, owner) = self.journal_harness_session(chat_id)?;
                let owner = owner?;
                self.remember_harness_session(chat_id, &id, &session_cwd, owner);
                Some(owner)
            });
            let cwd_ok_row = cwd_ok(stored.cwd.as_deref().unwrap_or(""));
            if let Some(owner) = owner {
                lock(&self.harness_sessions).insert(
                    chat_id.to_string(),
                    HarnessSessionRef {
                        session_id: stored.session_id.clone(),
                        cwd: stored.cwd.clone().unwrap_or_default(),
                        harness: Some(owner),
                    },
                );
            }
            return (cwd_ok_row && owner.is_none_or(|owner| owner == harness))
                .then_some(stored.session_id);
        }
        let (session_id, session_cwd, owner) = self.journal_harness_session(chat_id)?;
        if let Some(owner) = owner {
            self.remember_harness_session(chat_id, &session_id, &session_cwd, owner);
        }
        (cwd_ok(&session_cwd) && owner.is_none_or(|owner| owner == harness)).then_some(session_id)
    }

    fn owned_session(&self, chat_id: &str) -> Option<HarnessSessionRef> {
        if let Some(known) = lock(&self.harness_sessions).get(chat_id).cloned()
            && known.harness.is_some()
        {
            return Some(known);
        }
        if let Some(ws) = self.workspace()
            && let Some(stored) = ws.chat_harness_session(chat_id)
        {
            if stored.session_id.is_empty() {
                return None;
            }
            let harness = stored
                .harness
                .or_else(|| self.journal_harness_session(chat_id)?.2)?;
            return Some(HarnessSessionRef {
                session_id: stored.session_id,
                cwd: stored.cwd.unwrap_or_default(),
                harness: Some(harness),
            });
        }
        let (session_id, cwd, harness) = self.journal_harness_session(chat_id)?;
        Some(HarnessSessionRef {
            session_id,
            cwd,
            harness: Some(harness?),
        })
    }

    fn own_provider_session(doc: &SessionDoc, harness: HarnessId, cwd: &str) -> Option<String> {
        if !doc.provider_switched() {
            return None;
        }
        doc.provider_session(harness.as_str())
            .filter(|mark| !mark.session_id.is_empty() && session_cwd_matches(&mark.cwd, cwd))
            .map(|mark| mark.session_id)
    }

    fn note_provider_session(
        doc: &SessionDoc,
        harness: HarnessId,
        session_id: &str,
        cwd: &str,
        through: Option<&str>,
    ) {
        if session_id.is_empty() || !doc.provider_switched() {
            return;
        }
        let entries = doc.read_entries().unwrap_or_default();
        let position = |id: &str| entries.iter().position(|entry| entry.id == id);
        let seen = match through {
            Some(id) => position(id).map(|_| id.to_owned()),
            None => entries.last().map(|entry| entry.id.clone()),
        };
        let previous = doc
            .provider_session(harness.as_str())
            .filter(|mark| mark.session_id == session_id);
        let seen = match (previous.and_then(|mark| mark.seen), seen) {
            (Some(old), Some(new)) if position(&old) > position(&new) => Some(old),
            (old, new) => new.or(old),
        };
        let mark = zeron_doc::ProviderSessionMark {
            session_id: session_id.to_owned(),
            cwd: cwd.to_owned(),
            seen,
        };
        if let Err(err) = doc.set_provider_session(harness.as_str(), &mark) {
            tracing::warn!(error = %err, "provider session record write failed");
        }
    }

    fn journal_harness_session(
        &self,
        chat_id: &str,
    ) -> Option<(String, String, Option<HarnessId>)> {
        let warn = |err: crate::run_journal::JournalError| {
            tracing::warn!(chat = %chat_id, error = %err, "journal scan for harness session failed");
        };
        let events = match self.journal.events_rev(chat_id) {
            Ok(events) => events,
            Err(err) => {
                warn(err);
                return None;
            }
        };
        let mut done_id: Option<String> = None;
        for item in events {
            let (seq, event) = match item {
                Ok(item) => item,
                Err(err) => {
                    warn(err);
                    return None;
                }
            };
            if seq == 0 {
                continue;
            }
            match event {
                AgentEvent::SessionStarted {
                    session_id,
                    cwd,
                    harness,
                    ..
                } => {
                    if let Some(id) = done_id {
                        return Some((id, cwd, Some(harness)));
                    }
                    if !session_id.is_empty() {
                        return Some((session_id, cwd, Some(harness)));
                    }
                }
                AgentEvent::Done {
                    session_id: Some(session_id),
                    ..
                } if done_id.is_none() && !session_id.is_empty() => {
                    done_id = Some(session_id);
                }
                _ => {}
            }
        }
        done_id.map(|id| (id, String::new(), None))
    }

    fn mark_shutdown_cut(&self, chat_id: &str, run_id: &str) -> bool {
        let cut = self
            .shutting_down
            .load(std::sync::atomic::Ordering::Acquire)
            && lock(&self.runs).get(chat_id).is_some_and(|h| {
                h.run_id == run_id && h.shutdown_cut.load(std::sync::atomic::Ordering::Acquire)
            });
        if cut {
            self.journal.note_shutdown_interrupt(chat_id, now_ms());
            lock(&self.resuming).insert(chat_id.to_owned());
        }
        cut
    }

    fn resume_was_rejected(&self, chat_id: &str, session_id: &str) -> bool {
        lock(&self.rejected_resumes)
            .get(chat_id)
            .is_some_and(|ids| ids.contains(session_id))
    }

    fn reject_resume(
        &self,
        chat_id: &str,
        session_id: Option<&str>,
        harness: HarnessId,
        cwd: &str,
    ) {
        lock(&self.harness_sessions).insert(
            chat_id.to_string(),
            HarnessSessionRef {
                session_id: String::new(),
                cwd: cwd.to_string(),
                harness: Some(harness),
            },
        );
        if let Some(id) = session_id.filter(|id| !id.is_empty()) {
            lock(&self.rejected_resumes)
                .entry(chat_id.to_string())
                .or_default()
                .insert(id.to_string());
        }
        lock(&self.fresh_start_notices).insert(chat_id.to_string());
    }

    fn ended_by_shutdown(&self, chat_id: &str) -> bool {
        let Ok(events) = self.journal.events_rev(chat_id) else {
            return false;
        };
        events
            .map_while(Result::ok)
            .find_map(|(_, event)| match event {
                AgentEvent::Done { status, error, .. } => Some((status, error)),
                _ => None,
            })
            .is_some_and(|(status, error)| {
                status == DoneStatus::Interrupted && error.as_deref() == Some(SHUTDOWN_NOTE)
            })
    }

    fn reviving(&self, chat_id: &str, message_id: &str) -> bool {
        lock(&self.revivals)
            .get(chat_id)
            .is_some_and(|revival| revival.message_id == message_id)
    }

    fn user_stop_count(&self, chat_id: &str) -> u64 {
        lock(&self.user_stops).get(chat_id).copied().unwrap_or(0)
    }

    fn abandon_retry(&self, chat_id: &str, cut_by_shutdown: bool) {
        let cut = cut_by_shutdown
            && self
                .revive_after_shutdown
                .load(std::sync::atomic::Ordering::Acquire);
        if cut {
            self.journal.note_shutdown_interrupt(chat_id, now_ms());
        }
        lock(&self.fresh_start_notices).remove(chat_id);
        self.publish(
            chat_id,
            &AgentEvent::Done {
                status: DoneStatus::Interrupted,
                result: None,
                error: cut.then(|| SHUTDOWN_NOTE.into()),
                session_id: None,
            },
        );
        self.set_status_with_completion(
            chat_id,
            SessionStatus::Idle,
            false,
            None,
            Some(DoneStatus::Interrupted),
        );
    }

    fn drop_revival(&self, chat_id: &str, message_id: &str) {
        let mut revivals = lock(&self.revivals);
        if revivals
            .get(chat_id)
            .is_some_and(|revival| revival.message_id == message_id)
        {
            revivals.remove(chat_id);
        }
    }

    fn remove_run(&self, chat_id: &str, run_id: &str) {
        let mut runs = lock(&self.runs);
        if runs.get(chat_id).is_some_and(|h| h.run_id == run_id)
            && let Some(h) = runs.remove(chat_id)
        {
            lock(&h.routed_steers).closed = true;
        }
    }
}

#[derive(Clone, Copy)]
enum ProviderSession<'a> {
    Fresh,
    Continued(Option<&'a str>),
}

fn note_fork_history_session(doc: &SessionDoc, carried: bool, session_id: &str) {
    if carried && !session_id.is_empty() {
        let _ = doc.set_fork_history_session(session_id);
    }
}

fn session_cwd_matches(session_cwd: &str, cwd: &str) -> bool {
    session_cwd.is_empty()
        || session_cwd == cwd
        || std::fs::canonicalize(session_cwd)
            .is_ok_and(|a| std::fs::canonicalize(cwd).is_ok_and(|b| a == b))
}

const HISTORY_REPLAY_CHARS: usize = 80_000;
const HISTORY_MESSAGE_CHARS: usize = 8_000;
const HISTORY_TOOL_OUTPUT_CHARS: usize = 600;

fn clip_chars(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((cut, _)) => format!("{}… [truncated]", &text[..cut]),
        None => text.to_owned(),
    }
}

impl Inner {
    fn note_provider_switch(
        &self,
        chat_id: &str,
        harness_id: HarnessId,
        doc: &ChatDocHandle,
        before_message_id: Option<&str>,
    ) {
        let entries = doc.doc().read_entries().unwrap_or_default();
        let owned = || self.owned_session(chat_id);
        let previous = match crate::doc_host::latest_switch(&entries) {
            Some(to) => to,
            None => owned().and_then(|known| known.harness),
        };
        let Some(previous) = previous else {
            return;
        };
        if previous == harness_id {
            return;
        }
        if !doc.doc().provider_switched()
            && let Some(known) = owned().filter(|known| known.harness == Some(previous))
            && !known.session_id.is_empty()
            && let Err(err) = doc.doc().set_provider_session(
                previous.as_str(),
                &zeron_doc::ProviderSessionMark {
                    session_id: known.session_id,
                    cwd: known.cwd,
                    seen: entries
                        .iter()
                        .rposition(|entry| entry.role != zeron_doc::MessageRole::User)
                        .map(|ix| entries[ix].id.clone()),
                },
            )
        {
            tracing::warn!(chat = %chat_id, error = %err, "provider session record write failed");
        }
        let label = |id: HarnessId| {
            self.registry
                .descriptors()
                .into_iter()
                .find(|d| d.id == id)
                .map_or_else(|| id.as_str().to_owned(), |d| d.name)
        };
        match doc.write_provider_switch(
            (previous, &label(previous)),
            (harness_id, &label(harness_id)),
            now_ms(),
            before_message_id,
        ) {
            Ok(true) => tracing::info!(
                chat = %chat_id,
                from = previous.as_str(),
                to = harness_id.as_str(),
                "chat switched provider"
            ),
            Ok(false) => {}
            Err(err) => {
                tracing::warn!(chat = %chat_id, error = %err, "provider switch marker write failed");
            }
        }
    }

    fn fork_history_prompt(
        &self,
        chat_id: &str,
        doc: &SessionDoc,
        harness_id: HarnessId,
        prompt: &str,
        current: Option<&str>,
        provider: ProviderSession<'_>,
    ) -> Option<String> {
        let side_chat = self
            .workspace()
            .and_then(|ws| ws.chat(chat_id).ok().flatten())
            .is_some_and(|chat| chat.parent_chat_id.is_some());
        let switched = doc.provider_switched();
        if native_command(prompt, harness_id) || !(side_chat || switched) {
            return None;
        }
        let mut entries = doc.read_entries().unwrap_or_default();
        let watermark = match provider {
            ProviderSession::Continued(session) if switched => doc
                .provider_session(harness_id.as_str())
                .filter(|mark| session.is_none_or(|id| id == mark.session_id))
                .map(|mark| mark.seen),
            _ => None,
        };
        if let Some(seen) = &watermark {
            let start = seen
                .as_deref()
                .and_then(|seen| entries.iter().position(|entry| entry.id == seen))
                .map_or(0, |ix| ix + 1);
            entries.drain(..start);
        }
        entries.retain(|entry| Some(entry.id.as_str()) != current);
        let end = match provider {
            ProviderSession::Fresh => entries.len(),
            ProviderSession::Continued(_) if watermark.is_some() => entries.len(),
            ProviderSession::Continued(session) => {
                let delivered = doc.fork_history_session();
                if session.is_some() && delivered.as_deref() == session {
                    return None;
                }
                entries.iter().rposition(|entry| {
                    entry.parts.iter().any(|part| {
                        matches!(
                            part,
                            zeron_doc::MessagePart::Fork { .. }
                                | zeron_doc::MessagePart::Switch { .. }
                        )
                    })
                })?
            }
        };
        let intro = if watermark.is_some() {
            "While you were away, this conversation continued with a different AI provider. The messages you missed are below; answer the final request as the continuation of the whole conversation. Tool calls listed below ran on the other provider — do not assume their state is still live."
        } else if switched {
            "This conversation was started with a different AI provider and you are now taking over. The earlier messages are below as context; answer the final request as the continuation of that conversation. Tool calls listed below ran on the previous provider — do not assume their state is still live."
        } else {
            "Continue this side conversation using the following prior conversation as context."
        };
        format_history_prompt(&entries[..end], prompt, intro)
    }

    fn recovery_history_prompt(
        &self,
        doc: &SessionDoc,
        harness_id: HarnessId,
        prompt: &str,
        current: Option<&str>,
    ) -> Option<String> {
        if native_command(prompt, harness_id) {
            return None;
        }
        let mut entries = doc.read_entries().unwrap_or_default();
        entries.retain(|entry| Some(entry.id.as_str()) != current);
        format_history_prompt(
            &entries,
            prompt,
            "Your previous session could not be restored, so this turn is continuing in a fresh session. The earlier conversation is below as context; answer the final request as the direct continuation of that conversation. Tool calls listed below ran in the previous session — do not assume their state is still live.",
        )
    }
}

fn format_history_prompt(
    entries: &[zeron_doc::SessionMessageEntry],
    prompt: &str,
    intro: &str,
) -> Option<String> {
    let history: Vec<_> = entries
        .iter()
        .map(|entry| {
            let text = entry
                .parts
                .iter()
                .filter_map(|part| match part {
                    zeron_doc::MessagePart::Text { text, .. } => Some(text.clone()),
                    zeron_doc::MessagePart::Tool {
                        call,
                        output,
                        privacy_suppressed,
                        ..
                    } => {
                        let is_zeron_cli = matches!(
                            call,
                            zeron_proto::ToolCall::Exec { command }
                                if zeron_proto::delegation::contains_zeron_cli_invocation(command)
                        );
                        let suppress = *privacy_suppressed || is_zeron_cli;
                        let sanitized = if suppress
                            && !is_zeron_cli
                            && matches!(call, zeron_proto::ToolCall::Exec { .. })
                        {
                            zeron_proto::ToolCall::Exec {
                                command: "zeron [redacted]".into(),
                            }
                        } else {
                            sanitize_tool_call(call)
                        };
                        let suppress_output =
                            suppress || !matches!(sanitized, zeron_proto::ToolCall::Exec { .. });
                        let shown_output = if suppress_output {
                            ""
                        } else {
                            output.as_deref().unwrap_or_default()
                        };
                        Some(format!(
                            "Tool: {}\n{}",
                            serde_json::to_string(&sanitized).unwrap_or_default(),
                            clip_chars(shown_output, HISTORY_TOOL_OUTPUT_CHARS)
                        ))
                    }
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join("\n");
            (entry.role, clip_chars(&text, HISTORY_MESSAGE_CHARS))
        })
        .filter(|(_, text)| !text.is_empty())
        .map(|(role, text)| serde_json::json!({ "role": role, "text": text }))
        .collect();
    let mut budget = HISTORY_REPLAY_CHARS;
    let mut kept = history
        .iter()
        .rev()
        .take_while(|message| {
            let cost = message.to_string().len();
            let fits = cost <= budget;
            budget = budget.saturating_sub(cost);
            fits
        })
        .count();
    kept = kept.max(1.min(history.len()));
    let omitted = history.len() - kept;
    let history = &history[omitted..];
    if history.is_empty() {
        return None;
    }
    let omitted_note = if omitted > 0 {
        format!("({omitted} earlier messages omitted for length.)\n")
    } else {
        String::new()
    };
    Some(format!(
        "{intro}\n{omitted_note}<conversation>\n{}\n</conversation>\n\n{}",
        serde_json::to_string(history).unwrap_or_default(),
        prompt
    ))
}

fn native_command(prompt: &str, harness: HarnessId) -> bool {
    use zeron_proto::invocation::{self, Invocation};
    let selected = invocation::invocation_links(prompt)
        .into_iter()
        .next()
        .is_some_and(|(range, selection)| {
            prompt[..range.start]
                .trim_matches([' ', '\t', '\r', '\n'])
                .is_empty()
                && match selection {
                    Invocation::Command { .. } => true,
                    Invocation::Skill {
                        command: Some(command),
                        ..
                    } => command.harness == harness,
                    Invocation::Skill { .. } => false,
                }
        });
    if selected {
        return true;
    }
    let delivered = if harness == HarnessId::Codex {
        invocation::invocation_prompt(prompt)
    } else {
        invocation::harness_prompt(prompt, harness)
    };
    invocation::leading_command(&delivered)
        .is_some_and(|(name, _)| invocation::valid_skill_command_name(name))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pickup {
    Resume,
    AwaitingAnswer,
    Exhausted,
    Skip,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct TurnTail {
    reached_provider: bool,
    awaiting_input: bool,
    finished: bool,
}

fn turn_tail(events: impl Iterator<Item = AgentEvent>, closed: bool) -> TurnTail {
    let mut tail = TurnTail {
        finished: true,
        ..TurnTail::default()
    };
    let mut answered = std::collections::HashSet::new();
    for (ix, event) in events.enumerate() {
        match event {
            AgentEvent::Done { .. } if ix == 0 && closed => continue,
            AgentEvent::Done { .. } => break,
            AgentEvent::Subagent { .. } => continue,
            AgentEvent::InputResolved { request_id, .. } => {
                answered.insert(request_id);
            }
            AgentEvent::InputRequested { request_id, .. } => {
                tail.reached_provider = true;
                tail.awaiting_input |= !answered.contains(&request_id);
            }
            AgentEvent::TextDelta { text } | AgentEvent::ReasoningDelta { text } => {
                tail.reached_provider |= !text.trim().is_empty();
            }
            AgentEvent::ToolCall { .. }
            | AgentEvent::ToolResult { .. }
            | AgentEvent::GeneratedImage { .. }
            | AgentEvent::Visual { .. }
            | AgentEvent::AssistantMessageCompleted { .. }
            | AgentEvent::Steered { .. } => tail.reached_provider = true,
            _ => {}
        }
        tail.finished = false;
    }
    tail
}

fn answered_in(entries: &[SessionMessageEntry], user_id: &str) -> bool {
    entries
        .iter()
        .skip_while(|entry| entry.id != user_id)
        .skip(1)
        .any(|entry| {
            entry.role == MessageRole::Assistant
                && entry.parts.iter().any(|part| match part {
                    MessagePart::Text { text, .. } | MessagePart::Reasoning { text, .. } => {
                        !text.trim().is_empty()
                    }
                    MessagePart::Tool { .. } | MessagePart::Input { .. } => true,
                    _ => false,
                })
        })
}

fn revival_prompt(original: &str) -> String {
    format!(
        "Your previous turn was cut off before it finished (Zeron restarted). Continue \
         where you left off. Anything you already completed, such as edits, commands or \
         commits, is done: check before repeating it. The request is below for \
         reference; if it is not in your history yet, handle it now.\n\n\
         <request>\n{original}\n</request>"
    )
}

const SHUTDOWN_NOTE: &str = "Run interrupted by engine shutdown";

const FRESH_START_NOTICE: &str = "The provider no longer has this chat's earlier session, \
                                  so this reply starts a new one";

const SPAWN_RETRY_DELAYS: [std::time::Duration; 3] = [
    std::time::Duration::from_millis(250),
    std::time::Duration::from_secs(1),
    std::time::Duration::from_secs(3),
];

fn transient_start_failure(err: &zeron_harness::HarnessError, cli_just_replaced: bool) -> bool {
    use std::io::ErrorKind;
    let zeron_harness::HarnessError::Io(err) = err else {
        return false;
    };
    match err.kind() {
        ErrorKind::PermissionDenied => cli_just_replaced,
        ErrorKind::ResourceBusy
        | ErrorKind::ExecutableFileBusy
        | ErrorKind::WouldBlock
        | ErrorKind::Interrupted => true,
        _ => cfg!(windows) && matches!(err.raw_os_error(), Some(32 | 33)),
    }
}

const CLI_REPLACED_WINDOW: std::time::Duration = std::time::Duration::from_secs(60);

fn cli_replaced_recently(harness: &dyn Harness) -> bool {
    harness
        .executable_path()
        .and_then(|path| std::fs::metadata(path).ok())
        .and_then(|metadata| metadata.modified().ok())
        .and_then(|modified| modified.elapsed().ok())
        .is_some_and(|age| age < CLI_REPLACED_WINDOW)
}

fn resume_rejected(error: &str) -> bool {
    let error = error.to_ascii_lowercase();
    [
        "no conversation found",
        "conversation not found",
        "session not found",
        "thread not found",
        "failed to setup trajectory",
        "failed to load/create db trajectory",
        "donech for checkpoint",
        "file is not a database",
        "database disk image is malformed",
    ]
    .iter()
    .any(|phrase| error.contains(phrase))
}

fn is_active(session: &Session) -> bool {
    matches!(
        session.status,
        SessionStatus::Working | SessionStatus::AwaitingInput
    )
}

const HEARTBEAT_CHECK: std::time::Duration = std::time::Duration::from_secs(5);

fn touch_due(session: &Session, now: chrono::DateTime<Utc>) -> bool {
    zeron_proto::view::session_expires(session)
        && now.signed_duration_since(session.updated_at).num_milliseconds()
            >= zeron_proto::view::SESSION_HEARTBEAT_MS
}

pub(crate) fn subagent_doc_id(chat_id: &str, tool_use_id: &str) -> String {
    let clean = tool_use_id
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    let budget = 128usize.saturating_sub(chat_id.len() + "--sub--".len());
    if clean && !tool_use_id.is_empty() && tool_use_id.len() <= budget {
        return format!("{chat_id}--sub--{tool_use_id}");
    }
    use sha2::Digest as _;
    let digest = sha2::Sha256::digest(tool_use_id.as_bytes());
    let mut hex = String::with_capacity(16);
    for b in &digest[..8] {
        use std::fmt::Write as _;
        let _ = write!(hex, "{b:02x}");
    }
    format!("{chat_id}--sub--{hex}")
}

fn is_chat_spawn(id: &str, folded: &[MessagePart], doc: &SessionDoc) -> bool {
    folded.iter().any(|p| {
        matches!(p, MessagePart::Tool { id: part, call, .. }
            if part == id && call.is_subagent_spawn())
    }) || doc.has_subagent_spawn(id)
}

fn next_commit(last: Option<tokio::time::Instant>) -> tokio::time::Instant {
    let now = tokio::time::Instant::now();
    match last {
        Some(at) => (at + std::time::Duration::from_millis(STREAM_COMMIT_MS)).max(now),
        None => now,
    }
}

#[cfg(test)]
thread_local! {
    static FLUSH_TICKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

struct WithheldSegment {
    entry_index: usize,
    written: Vec<MessagePart>,
    folded: Vec<MessagePart>,
}

struct PriorOpenSegment {
    entry_index: usize,
    written: Vec<MessagePart>,
    folded: Vec<MessagePart>,
    withhold_unresolved_execs: bool,
}

#[derive(Default)]
struct PriorOpenSegments {
    next_id: usize,
    segments: HashMap<usize, PriorOpenSegment>,
    tools: HashMap<String, usize>,
}

impl PriorOpenSegments {
    fn register(&mut self, open_tools: Vec<String>, seg: PriorOpenSegment) {
        if open_tools.is_empty() {
            return;
        }
        let seg_id = self.next_id;
        self.next_id += 1;
        for tool_id in open_tools {
            if let Some(old_seg_id) = self.tools.insert(tool_id, seg_id)
                && old_seg_id != seg_id
            {
                self.release_if_unreferenced(old_seg_id);
            }
        }
        self.segments.insert(seg_id, seg);
    }

    fn contains_tool(&self, tool_id: &str) -> bool {
        self.tools.contains_key(tool_id)
    }

    fn segment_for_tool_mut(&mut self, tool_id: &str) -> Option<&mut PriorOpenSegment> {
        let seg_id = *self.tools.get(tool_id)?;
        self.segments.get_mut(&seg_id)
    }

    fn finish_tool(&mut self, tool_id: &str) {
        if let Some(seg_id) = self.tools.remove(tool_id) {
            self.release_if_unreferenced(seg_id);
        }
    }

    fn release_if_unreferenced(&mut self, seg_id: usize) {
        if !self.tools.values().any(|&id| id == seg_id) {
            self.segments.remove(&seg_id);
        }
    }

    fn clear(&mut self) {
        self.tools.clear();
        self.segments.clear();
    }
}

fn parts_have_unresolved_execs(parts: &[MessagePart]) -> bool {
    parts.iter().any(|p| {
        matches!(
            p,
            MessagePart::Tool {
                call: zeron_proto::ToolCall::Exec { .. },
                privacy_suppressed: false,
                ..
            }
        )
    })
}

struct SubagentSink {
    doc_id: String,
    doc: crate::doc_host::DocWriter,
    entry_id: String,
    started_at: i64,
    entry_index: Option<usize>,
    written: Vec<MessagePart>,
    folded: Vec<MessagePart>,
    withheld_segments: Vec<WithheldSegment>,
    dirty: bool,
}

impl SubagentSink {
    fn flush(&mut self, device_id: &str, withhold_unresolved_execs: bool) {
        if !self.dirty {
            return;
        }
        self.dirty = false;
        if self.folded.is_empty() {
            return;
        }
        let rendered = render_parts_with_policy(&self.folded, withhold_unresolved_execs);
        let result = match self.entry_index {
            Some(ix) => {
                let mut w = SegmentWriter::resume(&self.doc, ix, std::mem::take(&mut self.written));
                let r = w.sync(&rendered);
                let (ix, written) = w.into_state();
                self.entry_index = Some(ix);
                self.written = written;
                r
            }
            None => {
                match SegmentWriter::begin(&self.doc, &self.entry_id, device_id, self.started_at) {
                    Ok(mut w) => {
                        let r = w.sync(&rendered);
                        let (ix, written) = w.into_state();
                        self.entry_index = Some(ix);
                        self.written = written;
                        r
                    }
                    Err(e) => Err(e),
                }
            }
        };
        if let Err(err) = result {
            tracing::warn!(doc = %self.doc_id, error = %err, "subagent sink flush failed");
        }
    }

    fn push_user(&mut self, device_id: &str, text: &str, withhold_unresolved_execs: bool) {
        let rendered = render_parts_with_policy(&self.folded, withhold_unresolved_execs);
        let closed = match self.entry_index.take() {
            Some(ix) => SegmentWriter::resume(&self.doc, ix, std::mem::take(&mut self.written))
                .finish_returning_state(&rendered, MessageStatus::Complete)
                .map(Some),
            None if !self.folded.is_empty() => {
                match SegmentWriter::begin(&self.doc, &self.entry_id, device_id, self.started_at) {
                    Ok(w) => w
                        .finish_returning_state(&rendered, MessageStatus::Complete)
                        .map(Some),
                    Err(e) => Err(e),
                }
            }
            None => Ok(None),
        };
        match closed {
            Ok(Some((entry_index, written)))
                if withhold_unresolved_execs && parts_have_unresolved_execs(&self.folded) =>
            {
                self.withheld_segments.push(WithheldSegment {
                    entry_index,
                    written,
                    folded: std::mem::take(&mut self.folded),
                });
            }
            Ok(_) => {}
            Err(err) => {
                tracing::warn!(doc = %self.doc_id, error = %err, "subagent segment close failed");
            }
        }
        let entry = SessionMessageEntry {
            id: new_id(),
            role: MessageRole::User,
            parts: vec![MessagePart::Text {
                id: "t0".into(),
                text: text.to_owned(),
            }],
            created_at: now_ms(),
            device_id: device_id.to_owned(),
            status: Some(MessageStatus::Complete),
            continuation_of: None,
            duration_ms: None,
        };
        if let Err(err) = self.doc.push_message(&entry) {
            tracing::warn!(doc = %self.doc_id, error = %err, "subagent steer write failed");
        }
        self.entry_id = new_id();
        self.started_at = now_ms();
        self.written = Vec::new();
        self.folded = Vec::new();
        self.dirty = false;
    }

    fn has_unresolved_execs(&self) -> bool {
        if !self.withheld_segments.is_empty() || parts_have_unresolved_execs(&self.folded) {
            return true;
        }
        self.doc
            .read_entries()
            .map(|entries| entries.iter().any(|e| parts_have_unresolved_execs(&e.parts)))
            .unwrap_or(false)
    }

    fn flush_withheld_snapshot(&mut self, device_id: &str, status: MessageStatus) -> Option<String> {
        self.dirty = true;
        self.flush(device_id, true);
        let mut entries = zeron_doc::join_continuation_entries(self.doc.read_entries().ok()?);
        for entry in &mut entries {
            entry.parts = render_parts_with_policy(&entry.parts, true);
        }
        if let Some(last) = entries.last_mut() {
            last.status = Some(status);
        }
        serde_json::to_string(&entries).ok()
    }

    fn finish(
        mut self,
        device_id: &str,
        status: MessageStatus,
        withhold_unresolved_execs: bool,
    ) -> Option<String> {
        if !withhold_unresolved_execs {
            for seg in self.withheld_segments.drain(..) {
                let rendered = render_parts(&seg.folded);
                if let Err(err) =
                    SegmentWriter::resume(&self.doc, seg.entry_index, seg.written).sync(&rendered)
                {
                    tracing::warn!(
                        doc = %self.doc_id,
                        error = %err,
                        "subagent withheld segment reveal failed"
                    );
                }
            }
        }
        let rendered = render_parts_with_policy(&self.folded, withhold_unresolved_execs);
        let finished = match self.entry_index {
            Some(ix) => SegmentWriter::resume(&self.doc, ix, std::mem::take(&mut self.written))
                .finish(&rendered, status),
            None if !self.folded.is_empty() => {
                match SegmentWriter::begin(&self.doc, &self.entry_id, device_id, self.started_at) {
                    Ok(w) => w.finish(&rendered, status),
                    Err(e) => Err(e),
                }
            }
            None => Ok(()),
        };
        if let Err(err) = finished {
            tracing::warn!(doc = %self.doc_id, error = %err, "subagent sink finish failed");
        }
        let mut entries = zeron_doc::join_continuation_entries(self.doc.read_entries().ok()?);
        if withhold_unresolved_execs {
            for entry in &mut entries {
                entry.parts = render_parts_with_policy(&entry.parts, true);
            }
        }
        serde_json::to_string(&entries).ok()
    }
}

struct PendingSubagentFreeze {
    parent_tool_use_id: String,
    sink: SubagentSink,
    status: MessageStatus,
}

fn subagent_chip_update(event: &AgentEvent) -> Option<&'static str> {
    match event {
        AgentEvent::Done { status, .. } => Some(match status {
            DoneStatus::Errored => "failed",
            _ => "done",
        }),
        _ => Some("running"),
    }
}

fn auto_unavailable(
    request: &RunRequest,
    offered: &[zeron_proto::AccessMode],
) -> Option<zeron_harness::HarnessError> {
    (!request.auto_approve && request.access.honored_by(offered).is_none()).then(|| {
        zeron_harness::HarnessError::Protocol(
            "This agent can't run in Auto. Choose another access mode or agent.".into(),
        )
    })
}

fn cap_review_text(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((at, _)) => format!("{}…", text[..at].trim_end()),
        None => text.to_owned(),
    }
}

fn stamp_execution_key(parts: &mut [MessagePart], tool_id: &str, key: &str) {
    for part in parts.iter_mut().rev() {
        if let MessagePart::Tool {
            id,
            execution_key,
            ..
        } = part
            && id == tool_id
        {
            if execution_key.is_none() {
                *execution_key = Some(key.to_owned());
            }
            break;
        }
    }
}

#[derive(Debug, Clone)]
struct TrackedExecRef {
    doc_id: String,
    tool_id: String,
    execution_key: String,
    is_subagent: bool,
}

#[derive(Debug, Clone)]
struct OpenExec {
    doc_id: String,
    tool_id: String,
}

#[derive(Debug, Default)]
struct DispatchObservation {
    mutated_current: bool,
    redact_committed: Vec<(String, String, bool)>,
}

#[derive(Default)]
struct ExecCliCorrelator {
    grant_id: Option<u64>,
    active_keys: HashMap<(String, String), String>,
    last_keys: HashMap<(String, String), String>,
    open_execs: HashMap<String, OpenExec>,
    turn_execs: Vec<TrackedExecRef>,
    committed_execs: Vec<TrackedExecRef>,
    authenticated_dispatches: HashMap<(String, String), Vec<zeron_mcp::AuthenticatedToolDispatch>>,
    pending_authenticated:
        HashMap<(Option<u64>, String, String), Vec<zeron_mcp::AuthenticatedToolDispatch>>,
    suppressed_keys: std::collections::HashSet<String>,
    persisted_decisions: HashMap<String, crate::run_journal::ToolOutputDecision>,
    pending_release_keys: Vec<String>,
    ambiguous_cli_observed: bool,
}

impl ExecCliCorrelator {
    fn for_grant(grant_id: Option<u64>) -> Self {
        Self {
            grant_id,
            ..Self::default()
        }
    }
    fn key_for_event(&mut self, root_chat_id: &str, event: &AgentEvent) -> Option<String> {
        let mut scope_doc = root_chat_id.to_owned();
        let mut inner = event;
        while let AgentEvent::Subagent {
            parent_tool_use_id,
            event: child,
        } = inner
        {
            scope_doc = subagent_doc_id(&scope_doc, parent_tool_use_id);
            inner = child;
        }
        match inner {
            AgentEvent::ToolCall { id, .. } if id != zeron_proto::LIVE_PLAN_TOOL_ID => {
                let pair = (scope_doc, id.clone());
                if let Some(existing) = self.active_keys.get(&pair) {
                    return Some(existing.clone());
                }
                let key = new_id();
                self.active_keys.insert(pair.clone(), key.clone());
                self.last_keys.insert(pair, key.clone());
                Some(key)
            }
            AgentEvent::ToolResult { id, .. } if id != zeron_proto::LIVE_PLAN_TOOL_ID => {
                let pair = (scope_doc, id.clone());
                self.active_keys
                    .remove(&pair)
                    .or_else(|| self.last_keys.get(&pair).cloned())
            }
            _ => None,
        }
    }

    fn is_open_exec(&self, doc_id: &str, tool_id: &str) -> bool {
        self.open_execs
            .values()
            .any(|e| e.doc_id == doc_id && e.tool_id == tool_id)
    }

    fn key_for_exec(&self, doc_id: &str, tool_id: &str) -> Option<String> {
        self.turn_execs
            .iter()
            .rev()
            .find(|r| r.doc_id == doc_id && r.tool_id == tool_id)
            .map(|r| r.execution_key.clone())
            .or_else(|| self.last_keys.get(&(doc_id.to_owned(), tool_id.to_owned())).cloned())
    }

    fn record_turn_exec(&mut self, entry: TrackedExecRef) {
        if !self
            .turn_execs
            .iter()
            .any(|existing| existing.execution_key == entry.execution_key)
        {
            self.turn_execs.push(entry);
        }
    }

    fn queue_decision(
        &self,
        pending: &mut Vec<(String, crate::run_journal::ToolOutputDecision)>,
        execution_key: &str,
        decision: crate::run_journal::ToolOutputDecision,
    ) {
        if self.persisted_decisions.get(execution_key)
            == Some(&crate::run_journal::ToolOutputDecision::Suppressed)
        {
            return;
        }
        if self.persisted_decisions.get(execution_key) == Some(&decision) {
            return;
        }
        if let Some(existing) = pending.iter_mut().find(|(k, _)| k == execution_key) {
            if decision == crate::run_journal::ToolOutputDecision::Suppressed {
                existing.1 = decision;
            }
            return;
        }
        pending.push((execution_key.to_owned(), decision));
    }

    fn commit_decisions(
        &mut self,
        journal: &RunJournal,
        chat_id: &str,
        pending: Vec<(String, crate::run_journal::ToolOutputDecision)>,
    ) {
        if pending.is_empty() {
            return;
        }
        let batch: Vec<(&str, crate::run_journal::ToolOutputDecision)> = pending
            .iter()
            .map(|(k, d)| (k.as_str(), *d))
            .collect();
        if journal.record_tool_output_decisions(chat_id, &batch).is_ok() {
            for (k, d) in pending {
                self.persisted_decisions.insert(k, d);
            }
        }
    }

    fn suppress_in_folds(
        &mut self,
        doc_id: &str,
        tool_id: &str,
        execution_key: &str,
        chat_id: &str,
        folded: &mut [MessagePart],
        subagent_folds: &mut [(&str, &mut Vec<MessagePart>, &mut bool)],
        pending_decisions: &mut Vec<(String, crate::run_journal::ToolOutputDecision)>,
    ) -> bool {
        self.suppressed_keys.insert(execution_key.to_owned());
        self.authenticated_dispatches
            .remove(&(doc_id.to_owned(), execution_key.to_owned()));
        self.queue_decision(
            pending_decisions,
            execution_key,
            crate::run_journal::ToolOutputDecision::Suppressed,
        );
        if doc_id == chat_id {
            apply_authenticated_dispatches(folded, Some(tool_id), Some(execution_key), &[], true)
        } else {
            let mut mutated = false;
            for (sub_doc_id, sub_folded, sub_dirty) in subagent_folds.iter_mut() {
                if *sub_doc_id == doc_id
                    && apply_authenticated_dispatches(
                        sub_folded,
                        Some(tool_id),
                        Some(execution_key),
                        &[],
                        true,
                    )
                {
                    **sub_dirty = true;
                    mutated = true;
                }
            }
            mutated
        }
    }

    fn suppress_all_plausible(
        &mut self,
        chat_id: &str,
        folded: &mut [MessagePart],
        subagent_folds: &mut [(&str, &mut Vec<MessagePart>, &mut bool)],
        pending_decisions: &mut Vec<(String, crate::run_journal::ToolOutputDecision)>,
        out: &mut DispatchObservation,
    ) {
        self.ambiguous_cli_observed = true;
        let plausible_turn: Vec<TrackedExecRef> = self.turn_execs.clone();
        for tracked in plausible_turn {
            if self.suppress_in_folds(
                &tracked.doc_id,
                &tracked.tool_id,
                &tracked.execution_key,
                chat_id,
                folded,
                subagent_folds,
                pending_decisions,
            ) {
                out.mutated_current = true;
            }
        }
        let committed: Vec<TrackedExecRef> = self.committed_execs.clone();
        for tracked in committed {
            if tracked.is_subagent {
                for (sub_doc_id, sub_folded, sub_dirty) in subagent_folds.iter_mut() {
                    if *sub_doc_id == tracked.doc_id
                        && apply_authenticated_dispatches(
                            sub_folded,
                            Some(&tracked.tool_id),
                            Some(&tracked.execution_key),
                            &[],
                            true,
                        )
                    {
                        **sub_dirty = true;
                        out.mutated_current = true;
                    }
                }
            }
            if self.suppressed_keys.insert(tracked.execution_key.clone()) {
                self.queue_decision(
                    pending_decisions,
                    &tracked.execution_key,
                    crate::run_journal::ToolOutputDecision::Suppressed,
                );
                out.redact_committed.push((
                    tracked.doc_id,
                    tracked.execution_key,
                    tracked.is_subagent,
                ));
            }
        }
    }

    fn redact_suppressed_parts(&self, doc_id: &str, parts: &mut [MessagePart]) -> bool {
        let mut mutated = false;
        for key in &self.suppressed_keys {
            if !self.ambiguous_cli_observed
                && let Some(list) = self
                    .authenticated_dispatches
                    .get(&(doc_id.to_owned(), key.clone()))
            {
                if apply_authenticated_dispatches(parts, None, Some(key), list, false) {
                    mutated = true;
                }
            } else if apply_authenticated_dispatches(parts, None, Some(key), &[], true) {
                mutated = true;
            }
        }
        mutated
    }

    fn observe_dispatches(
        &mut self,
        drained: DrainedCliDispatches,
        folded: &mut [MessagePart],
        subagent_folds: &mut [(&str, &mut Vec<MessagePart>, &mut bool)],
        journal: &RunJournal,
        chat_id: &str,
    ) -> DispatchObservation {
        let mut out = DispatchObservation::default();
        if drained.is_empty() {
            return out;
        }
        let mut pending_decisions = Vec::new();
        for observed in drained.dispatches {
            let dispatch = observed.dispatch;
            if let (Some(target_doc), Some(target_key)) = (
                dispatch.exec_doc_id.clone(),
                dispatch.execution_key.clone(),
            ) {
                let matched_in_folded = target_doc == chat_id
                    && folded.iter().any(|p| {
                        matches!(
                            p,
                            MessagePart::Tool { execution_key: Some(k), .. } if k == &target_key
                        )
                    });
                let matched_in_sub = target_doc != chat_id
                    && subagent_folds.iter().any(|(sub_doc, sub, _)| {
                        *sub_doc == target_doc
                            && sub.iter().any(|p| {
                                matches!(
                                    p,
                                    MessagePart::Tool { execution_key: Some(k), .. }
                                        if k == &target_key
                                )
                            })
                    });
                let matched_in_open_parent = target_doc == chat_id
                    && !matched_in_folded
                    && self
                        .open_execs
                        .get(&target_key)
                        .is_some_and(|open| open.doc_id == chat_id);
                let target_pair = (target_doc.clone(), target_key.clone());
                if matched_in_folded || matched_in_sub || matched_in_open_parent {
                    self.suppressed_keys.insert(target_key.clone());
                    self.queue_decision(
                        &mut pending_decisions,
                        &target_key,
                        crate::run_journal::ToolOutputDecision::Suppressed,
                    );
                    let entry = self
                        .authenticated_dispatches
                        .entry(target_pair)
                        .or_default();
                    entry.push(dispatch);
                    if matched_in_folded
                        && !self.ambiguous_cli_observed
                        && apply_authenticated_dispatches(
                            folded,
                            None,
                            Some(&target_key),
                            entry,
                            false,
                        )
                    {
                        out.mutated_current = true;
                    }
                    if matched_in_open_parent {
                        out.redact_committed.push((target_doc, target_key, false));
                    } else if matched_in_sub && !self.ambiguous_cli_observed {
                        for (sub_doc, sub_folded, sub_dirty) in subagent_folds.iter_mut() {
                            if *sub_doc == target_doc
                                && apply_authenticated_dispatches(
                                    sub_folded,
                                    None,
                                    Some(&target_key),
                                    entry,
                                    false,
                                )
                            {
                                **sub_dirty = true;
                                out.mutated_current = true;
                            }
                        }
                    }
                } else {
                    let committed_matches: Vec<TrackedExecRef> = self
                        .committed_execs
                        .iter()
                        .filter(|tracked| {
                            tracked.doc_id == target_doc && tracked.execution_key == target_key
                        })
                        .cloned()
                        .collect();
                    if !committed_matches.is_empty() {
                        if !self.ambiguous_cli_observed {
                            self.authenticated_dispatches
                                .entry(target_pair.clone())
                                .or_default()
                                .push(dispatch);
                        }
                        for tracked in committed_matches {
                            if tracked.is_subagent {
                                for (sub_doc_id, sub_folded, sub_dirty) in subagent_folds.iter_mut()
                                {
                                    if *sub_doc_id == tracked.doc_id
                                        && apply_authenticated_dispatches(
                                            sub_folded,
                                            Some(&tracked.tool_id),
                                            Some(&tracked.execution_key),
                                            &[],
                                            true,
                                        )
                                    {
                                        **sub_dirty = true;
                                        out.mutated_current = true;
                                    }
                                }
                            }
                            if self.suppressed_keys.insert(tracked.execution_key.clone()) {
                                self.queue_decision(
                                    &mut pending_decisions,
                                    &tracked.execution_key,
                                    crate::run_journal::ToolOutputDecision::Suppressed,
                                );
                                out.redact_committed.push((
                                    tracked.doc_id,
                                    tracked.execution_key,
                                    tracked.is_subagent,
                                ));
                            }
                        }
                    } else {
                        self.pending_authenticated
                            .entry((dispatch.grant_id, target_doc, target_key))
                            .or_default()
                            .push(dispatch);
                    }
                }
            } else {
                self.suppress_all_plausible(
                    chat_id,
                    folded,
                    subagent_folds,
                    &mut pending_decisions,
                    &mut out,
                );
            }
        }
        if drained.overflowed {
            self.suppress_all_plausible(
                chat_id,
                folded,
                subagent_folds,
                &mut pending_decisions,
                &mut out,
            );
        }
        self.commit_decisions(journal, chat_id, pending_decisions);
        out
    }

    #[allow(clippy::too_many_arguments)]
    fn on_exec_open(
        &mut self,
        doc_id: &str,
        id: &str,
        execution_key: &str,
        command: &str,
        dispatches: DrainedCliDispatches,
        folded: &mut [MessagePart],
        subagent_folds: &mut [(&str, &mut Vec<MessagePart>, &mut bool)],
        journal: &RunJournal,
        chat_id: &str,
    ) -> DispatchObservation {
        let is_recognized_cli = zeron_proto::delegation::contains_zeron_cli_invocation(command);
        self.open_execs.insert(
            execution_key.to_owned(),
            OpenExec {
                doc_id: doc_id.to_owned(),
                tool_id: id.to_owned(),
            },
        );
        self.record_turn_exec(TrackedExecRef {
            doc_id: doc_id.to_owned(),
            tool_id: id.to_owned(),
            execution_key: execution_key.to_owned(),
            is_subagent: doc_id != chat_id,
        });
        let mut out = self.observe_dispatches(dispatches, folded, subagent_folds, journal, chat_id);
        let mut pending_decisions = Vec::new();
        if is_recognized_cli {
            self.suppressed_keys.insert(execution_key.to_owned());
            self.queue_decision(
                &mut pending_decisions,
                execution_key,
                crate::run_journal::ToolOutputDecision::Suppressed,
            );
        }
        let target_pair = (doc_id.to_owned(), execution_key.to_owned());
        if let Some(pending) =
            self.pending_authenticated
                .remove(&(self.grant_id, doc_id.to_owned(), execution_key.to_owned()))
        {
            self.suppressed_keys.insert(execution_key.to_owned());
            self.queue_decision(
                &mut pending_decisions,
                execution_key,
                crate::run_journal::ToolOutputDecision::Suppressed,
            );
            let entry = self
                .authenticated_dispatches
                .entry(target_pair)
                .or_default();
            entry.extend(pending);
            if !self.ambiguous_cli_observed
                && apply_authenticated_dispatches(folded, Some(id), Some(execution_key), entry, false)
            {
                out.mutated_current = true;
            }
        }
        if self.ambiguous_cli_observed
            && self.suppress_in_folds(
                doc_id,
                id,
                execution_key,
                chat_id,
                folded,
                subagent_folds,
                &mut pending_decisions,
            )
        {
            out.mutated_current = true;
        }
        self.commit_decisions(journal, chat_id, pending_decisions);
        out
    }

    #[allow(clippy::too_many_arguments)]
    fn on_exec_close(
        &mut self,
        doc_id: &str,
        id: &str,
        execution_key: &str,
        cli_grant_active: bool,
        dispatches: DrainedCliDispatches,
        folded: &mut [MessagePart],
        subagent_folds: &mut [(&str, &mut Vec<MessagePart>, &mut bool)],
        journal: &RunJournal,
        chat_id: &str,
    ) -> DispatchObservation {
        let mut out = self.observe_dispatches(dispatches, folded, subagent_folds, journal, chat_id);
        if self.open_execs.remove(execution_key).is_none() {
            return out;
        }
        let mut pending_decisions = Vec::new();
        let target_pair = (doc_id.to_owned(), execution_key.to_owned());
        if let Some(pending) = self.pending_authenticated.remove(&(
            self.grant_id,
            doc_id.to_owned(),
            execution_key.to_owned(),
        )) {
            self.suppressed_keys.insert(execution_key.to_owned());
            self.authenticated_dispatches
                .entry(target_pair.clone())
                .or_default()
                .extend(pending);
        }
        if self.ambiguous_cli_observed || self.suppressed_keys.contains(execution_key) {
            if let Some(list) = self
                .authenticated_dispatches
                .get(&target_pair)
                .filter(|_| !self.ambiguous_cli_observed)
            {
                if apply_authenticated_dispatches(folded, Some(id), Some(execution_key), list, false)
                {
                    out.mutated_current = true;
                }
            } else if apply_authenticated_dispatches(
                folded,
                Some(id),
                Some(execution_key),
                &[],
                true,
            ) {
                out.mutated_current = true;
            }
            self.queue_decision(
                &mut pending_decisions,
                execution_key,
                crate::run_journal::ToolOutputDecision::Suppressed,
            );
        } else if !cli_grant_active {
            self.queue_decision(
                &mut pending_decisions,
                execution_key,
                crate::run_journal::ToolOutputDecision::Allowed,
            );
        } else if !self
            .pending_release_keys
            .iter()
            .any(|existing| existing == execution_key)
        {
            self.pending_release_keys.push(execution_key.to_owned());
        }
        self.commit_decisions(journal, chat_id, pending_decisions);
        out
    }

    fn commit_closed_parent_exec(&mut self, doc_id: &str, execution_key: &str) {
        let mut remaining = Vec::with_capacity(self.turn_execs.len());
        for tracked in self.turn_execs.drain(..) {
            if tracked.doc_id == doc_id && tracked.execution_key == execution_key {
                if !self.suppressed_keys.contains(&tracked.execution_key) {
                    self.committed_execs.push(tracked);
                }
            } else {
                remaining.push(tracked);
            }
        }
        self.turn_execs = remaining;
    }

    #[allow(clippy::too_many_arguments)]
    fn on_subagent_event(
        &mut self,
        sub_doc_id: &str,
        sub_event: &AgentEvent,
        execution_key: Option<&str>,
        cli_grant_active: bool,
        sub_folded: &mut [MessagePart],
        journal: &RunJournal,
        chat_id: &str,
    ) -> bool {
        let mut pending_decisions = Vec::new();
        let mut mutated = false;
        let mut inner_ev = sub_event;
        while let AgentEvent::Subagent { event: child, .. } = inner_ev {
            inner_ev = child;
        }
        match inner_ev {
            AgentEvent::ToolCall { id, call }
                if matches!(call, zeron_proto::ToolCall::Exec { .. })
                    && id != zeron_proto::LIVE_PLAN_TOOL_ID =>
            {
                let Some(exec_key) = execution_key else {
                    return false;
                };
                let zeron_proto::ToolCall::Exec { command } = call else {
                    unreachable!();
                };
                let is_cli = zeron_proto::delegation::contains_zeron_cli_invocation(command);
                self.open_execs.insert(
                    exec_key.to_owned(),
                    OpenExec {
                        doc_id: sub_doc_id.to_owned(),
                        tool_id: id.clone(),
                    },
                );
                self.record_turn_exec(TrackedExecRef {
                    doc_id: sub_doc_id.to_owned(),
                    tool_id: id.clone(),
                    execution_key: exec_key.to_owned(),
                    is_subagent: true,
                });
                if is_cli || self.ambiguous_cli_observed {
                    self.suppressed_keys.insert(exec_key.to_owned());
                    self.queue_decision(
                        &mut pending_decisions,
                        exec_key,
                        crate::run_journal::ToolOutputDecision::Suppressed,
                    );
                    if self.ambiguous_cli_observed {
                        mutated = apply_authenticated_dispatches(
                            sub_folded,
                            Some(id),
                            Some(exec_key),
                            &[],
                            true,
                        );
                    }
                }
                let target_pair = (sub_doc_id.to_owned(), exec_key.to_owned());
                if let Some(pending) = self.pending_authenticated.remove(&(
                    self.grant_id,
                    sub_doc_id.to_owned(),
                    exec_key.to_owned(),
                )) {
                    self.suppressed_keys.insert(exec_key.to_owned());
                    self.queue_decision(
                        &mut pending_decisions,
                        exec_key,
                        crate::run_journal::ToolOutputDecision::Suppressed,
                    );
                    let entry = self
                        .authenticated_dispatches
                        .entry(target_pair)
                        .or_default();
                    entry.extend(pending);
                    if !self.ambiguous_cli_observed
                        && apply_authenticated_dispatches(
                            sub_folded,
                            Some(id),
                            Some(exec_key),
                            entry,
                            false,
                        )
                    {
                        mutated = true;
                    }
                }
            }
            AgentEvent::ToolResult { id, .. } => {
                let Some(exec_key) = execution_key
                    .map(str::to_owned)
                    .or_else(|| self.key_for_exec(sub_doc_id, id))
                else {
                    return false;
                };
                if !self
                    .turn_execs
                    .iter()
                    .any(|existing| existing.execution_key == exec_key)
                {
                    return false;
                }
                self.open_execs.remove(&exec_key);
                if self.ambiguous_cli_observed || self.suppressed_keys.contains(&exec_key) {
                    self.queue_decision(
                        &mut pending_decisions,
                        &exec_key,
                        crate::run_journal::ToolOutputDecision::Suppressed,
                    );
                    let target_pair = (sub_doc_id.to_owned(), exec_key.clone());
                    if let Some(list) = self
                        .authenticated_dispatches
                        .get(&target_pair)
                        .filter(|_| !self.ambiguous_cli_observed)
                    {
                        mutated = apply_authenticated_dispatches(
                            sub_folded,
                            Some(id),
                            Some(&exec_key),
                            list,
                            false,
                        );
                    } else {
                        mutated = apply_authenticated_dispatches(
                            sub_folded,
                            Some(id),
                            Some(&exec_key),
                            &[],
                            true,
                        );
                    }
                } else if !cli_grant_active {
                    self.queue_decision(
                        &mut pending_decisions,
                        &exec_key,
                        crate::run_journal::ToolOutputDecision::Allowed,
                    );
                } else if !self
                    .pending_release_keys
                    .iter()
                    .any(|existing| existing == &exec_key)
                {
                    self.pending_release_keys.push(exec_key);
                }
            }
            _ => {}
        }
        self.commit_decisions(journal, chat_id, pending_decisions);
        mutated
    }

    fn is_suppressed(&self, execution_key: Option<&str>) -> bool {
        self.ambiguous_cli_observed
            || execution_key.is_some_and(|key| self.suppressed_keys.contains(key))
    }

    fn is_allowed(&self, execution_key: Option<&str>) -> bool {
        !self.ambiguous_cli_observed
            && execution_key.is_some_and(|key| {
                self.persisted_decisions.get(key)
                    == Some(&crate::run_journal::ToolOutputDecision::Allowed)
            })
    }

    fn finalize_turn(&mut self, journal: &RunJournal, chat_id: &str, grant_still_active: bool) {
        let empty = HashMap::new();
        self.finalize_turn_keeping_open(journal, chat_id, grant_still_active, &empty);
    }

    fn finalize_turn_keeping_open(
        &mut self,
        journal: &RunJournal,
        chat_id: &str,
        grant_still_active: bool,
        keep_parent_tools: &HashMap<String, usize>,
    ) {
        if !grant_still_active && keep_parent_tools.is_empty() {
            self.finalize_run(journal, chat_id);
            return;
        }
        let mut pending_decisions = Vec::new();
        let ambiguous = self.ambiguous_cli_observed;
        let mut still_pending = Vec::new();
        for key in std::mem::take(&mut self.pending_release_keys) {
            if ambiguous || self.suppressed_keys.contains(&key) {
                self.suppressed_keys.insert(key.clone());
                self.queue_decision(
                    &mut pending_decisions,
                    &key,
                    crate::run_journal::ToolOutputDecision::Suppressed,
                );
            } else if !grant_still_active {
                self.queue_decision(
                    &mut pending_decisions,
                    &key,
                    crate::run_journal::ToolOutputDecision::Allowed,
                );
            } else {
                still_pending.push(key);
            }
        }
        self.pending_release_keys = still_pending;
        self.open_execs.retain(|_, open| {
            open.doc_id != chat_id || keep_parent_tools.contains_key(&open.tool_id)
        });
        if ambiguous {
            let kept_keys: Vec<String> = self.open_execs.keys().cloned().collect();
            for key in kept_keys {
                self.suppressed_keys.insert(key.clone());
                self.queue_decision(
                    &mut pending_decisions,
                    &key,
                    crate::run_journal::ToolOutputDecision::Suppressed,
                );
            }
        }
        self.commit_decisions(journal, chat_id, pending_decisions);
        let mut still_open_turn_execs = Vec::new();
        for tracked in self.turn_execs.drain(..) {
            if self.open_execs.contains_key(&tracked.execution_key) {
                still_open_turn_execs.push(tracked);
            } else if !self.suppressed_keys.contains(&tracked.execution_key) {
                self.committed_execs.push(tracked);
            }
        }
        self.turn_execs = still_open_turn_execs;
        self.ambiguous_cli_observed = false;
    }

    fn finalize_run(&mut self, journal: &RunJournal, chat_id: &str) {
        let mut pending_decisions = Vec::new();
        let ambiguous = self.ambiguous_cli_observed;
        for key in std::mem::take(&mut self.pending_release_keys) {
            let decision = if ambiguous || self.suppressed_keys.contains(&key) {
                crate::run_journal::ToolOutputDecision::Suppressed
            } else {
                crate::run_journal::ToolOutputDecision::Allowed
            };
            self.queue_decision(&mut pending_decisions, &key, decision);
        }
        self.commit_decisions(journal, chat_id, pending_decisions);
        self.open_execs.clear();
        self.turn_execs.clear();
        self.committed_execs.clear();
        self.authenticated_dispatches.clear();
        self.pending_authenticated.clear();
        self.ambiguous_cli_observed = false;
    }
}

fn redact_committed_docs(
    inner: &Inner,
    chat_id: &str,
    parent_doc: &SessionDoc,
    frozen_subagent_docs: &std::collections::HashSet<String>,
    to_redact: &[(String, String, bool)],
) {
    if to_redact.is_empty() {
        return;
    }
    let mut by_doc: HashMap<&str, (bool, Vec<&str>)> = HashMap::new();
    for (doc_id, exec_key, is_subagent) in to_redact {
        let entry = by_doc
            .entry(doc_id.as_str())
            .or_insert_with(|| (*is_subagent, Vec::new()));
        entry.1.push(exec_key.as_str());
    }
    for (doc_id, (is_subagent, keys)) in by_doc {
        if !is_subagent && doc_id == chat_id {
            if let Err(err) = parent_doc.suppress_tool_parts_by_execution_keys(&keys) {
                tracing::warn!(chat = %chat_id, error = %err, "failed to redact committed parent tool parts");
            }
        } else if let Some(host) = inner.doc_host()
            && let Ok(handle) = host.open(doc_id)
        {
            match handle.doc().suppress_tool_parts_by_execution_keys(&keys) {
                Ok(true) if frozen_subagent_docs.contains(doc_id) => {
                    if let Ok(entries) = handle.doc().read_entries() {
                        let joined = zeron_doc::join_continuation_entries(entries);
                        if let Ok(json) = serde_json::to_string(&joined) {
                            host.upload_tool_sidecar_durable(
                                chat_id,
                                zeron_doc::SidecarPayload {
                                    part_id: doc_id.to_owned(),
                                    output: Some(json),
                                    diff: None,
                                },
                            );
                        }
                    }
                }
                Ok(_) => {}
                Err(err) => {
                    tracing::warn!(doc = %doc_id, error = %err, "failed to redact committed subagent tool parts");
                }
            }
        }
    }
}

fn flush_dirty_pending_subagents(
    pending: &mut [PendingSubagentFreeze],
    inner: &Inner,
    chat_id: &str,
    device_id: &str,
    frozen_subagent_docs: &std::collections::HashSet<String>,
) {
    for p in pending.iter_mut() {
        if !p.sink.dirty {
            continue;
        }
        let doc_id = p.sink.doc_id.clone();
        if let Some(json) = p.sink.flush_withheld_snapshot(device_id, p.status)
            && frozen_subagent_docs.contains(&doc_id)
            && let Some(host) = inner.doc_host()
        {
            host.upload_tool_sidecar_durable(
                chat_id,
                zeron_doc::SidecarPayload {
                    part_id: doc_id,
                    output: Some(json),
                    diff: None,
                },
            );
        }
    }
}

fn apply_authenticated_dispatches(
    parts: &mut [MessagePart],
    tool_id: Option<&str>,
    required_execution_key: Option<&str>,
    dispatches: &[zeron_mcp::AuthenticatedToolDispatch],
    concurrent_execs: bool,
) -> bool {
    if dispatches.is_empty() && !concurrent_execs {
        return false;
    }
    let mut matched = false;
    for part in parts.iter_mut() {
        let MessagePart::Tool {
            id,
            call,
            output,
            diff,
            output_ref,
            output_bytes,
            diff_ref,
            diff_stats,
            output_truncated,
            output_lines,
            preview_paths,
            exit_code,
            privacy_suppressed,
            execution_key,
            ..
        } = part
        else {
            continue;
        };
        if let Some(expected_id) = tool_id
            && id != expected_id
        {
            continue;
        }
        if let Some(req_key) = required_execution_key
            && execution_key.as_deref() != Some(req_key)
        {
            continue;
        }
        matched = true;
        *privacy_suppressed = true;
        *output = None;
        *output_ref = None;
        *output_bytes = None;
        *output_truncated = false;
        *output_lines = None;
        preview_paths.clear();
        *exit_code = None;
        *diff = None;
        *diff_ref = None;
        *diff_stats = None;
        if !concurrent_execs && dispatches.len() == 1 {
            let d = &dispatches[0];
            *call = zeron_proto::ToolCall::Mcp {
                server: d.server.clone(),
                tool: d.tool.clone(),
                input: d.badge.clone(),
            };
        } else if !concurrent_execs && !dispatches.is_empty() {
            let labels: Vec<String> = dispatches
                .iter()
                .map(|d| {
                    if d.server == "zeron" {
                        format!("zeron tool call {}", d.tool)
                    } else {
                        format!("zeron mcp call {} {}", d.server, d.tool)
                    }
                })
                .collect();
            *call = zeron_proto::ToolCall::Exec {
                command: format!("{} [redacted]", labels.join("; ")),
            };
        } else if let zeron_proto::ToolCall::Exec { command } = call {
            if !zeron_proto::delegation::contains_zeron_cli_invocation(command) {
                *call = zeron_proto::ToolCall::Exec {
                    command: "zeron [redacted]".into(),
                };
            } else {
                *call = sanitize_tool_call(call);
            }
        }
        break;
    }
    matched
}

fn redact_carried_over_live_event(
    event: &AgentEvent,
    seg_folded: &[MessagePart],
    tool_id: &str,
    withhold_unresolved_execs: bool,
    correlator: &ExecCliCorrelator,
    event_exec_key: Option<&str>,
) -> AgentEvent {
    let mut part_suppressed = false;
    let mut part_is_exec = false;
    let mut part_exec_key: Option<&str> = None;
    for part in seg_folded {
        if let MessagePart::Tool {
            id,
            call,
            privacy_suppressed,
            execution_key,
            ..
        } = part
            && id == tool_id
        {
            let is_zeron_cli = matches!(
                call,
                zeron_proto::ToolCall::Exec { command }
                    if zeron_proto::delegation::contains_zeron_cli_invocation(command)
            );
            part_suppressed |= *privacy_suppressed || is_zeron_cli;
            part_is_exec |= matches!(call, zeron_proto::ToolCall::Exec { .. });
            if execution_key.is_some() {
                part_exec_key = execution_key.as_deref();
            }
        }
    }
    let key = event_exec_key.or(part_exec_key);
    let suppressed = part_suppressed || correlator.is_suppressed(key);
    let allowed = correlator.is_allowed(key);
    let withheld = withhold_unresolved_execs && !suppressed && !allowed && part_is_exec;
    if !suppressed && !withheld {
        return event.clone();
    }
    match event {
        AgentEvent::ToolResult { id, is_error, .. } => AgentEvent::ToolResult {
            id: id.clone(),
            is_error: *is_error,
            output: None,
            diff: None,
            preview_paths: Vec::new(),
            image_payloads: Vec::new(),
            exit_code: None,
        },
        AgentEvent::ToolCall {
            id,
            call: zeron_proto::ToolCall::Exec { .. },
        } => AgentEvent::ToolCall {
            id: id.clone(),
            call: zeron_proto::ToolCall::Exec {
                command: if suppressed {
                    "zeron [redacted]"
                } else {
                    "running…"
                }
                .into(),
            },
        },
        other => other.clone(),
    }
}

fn render_parts(parts: &[MessagePart]) -> Vec<MessagePart> {
    render_parts_with_policy(parts, false)
}

fn render_parts_with_policy(
    parts: &[MessagePart],
    withhold_unresolved_execs: bool,
) -> Vec<MessagePart> {
    parts
        .iter()
        .map(|part| match part {
            MessagePart::Tool {
                id,
                call,
                is_error,
                resolved,
                output,
                diff,
                output_ref,
                output_bytes,
                diff_ref,
                diff_stats,
                subagent_ref,
                subagent_status,
                subagent_tail,
                preview_paths,
                exit_code,
                output_truncated,
                output_lines,
                review,
                chats,
                privacy_suppressed,
                execution_key,
            } => {
                let is_zeron_cli = matches!(
                    call,
                    zeron_proto::ToolCall::Exec { command }
                        if zeron_proto::delegation::contains_zeron_cli_invocation(command)
                );
                let suppress = *privacy_suppressed || is_zeron_cli;
                let withhold_exec = withhold_unresolved_execs
                    && !suppress
                    && matches!(call, zeron_proto::ToolCall::Exec { .. });
                let sanitized = if suppress
                    && !is_zeron_cli
                    && matches!(call, zeron_proto::ToolCall::Exec { .. })
                {
                    zeron_proto::ToolCall::Exec {
                        command: "zeron [redacted]".into(),
                    }
                } else if withhold_exec {
                    zeron_proto::ToolCall::Exec {
                        command: "running…".into(),
                    }
                } else {
                    sanitize_tool_call(call)
                };
                let suppress_exec_tail = suppress
                    || withhold_exec
                    || !matches!(sanitized, zeron_proto::ToolCall::Exec { .. });
                let strip_payload = suppress || withhold_exec;
                MessagePart::Tool {
                    id: id.clone(),
                    call: sanitized,
                    is_error: *is_error,
                    resolved: if withhold_exec { false } else { *resolved },
                    output: if suppress_exec_tail { None } else { output.clone() },
                    diff: if strip_payload { None } else { diff.clone() },
                    output_ref: if strip_payload { None } else { output_ref.clone() },
                    output_bytes: if suppress_exec_tail { None } else { *output_bytes },
                    diff_ref: if strip_payload { None } else { diff_ref.clone() },
                    diff_stats: if strip_payload { None } else { diff_stats.clone() },
                    subagent_ref: subagent_ref.clone(),
                    subagent_status: *subagent_status,
                    subagent_tail: subagent_tail.clone(),
                    preview_paths: if strip_payload {
                        Vec::new()
                    } else {
                        preview_paths.clone()
                    },
                    exit_code: if suppress_exec_tail { None } else { *exit_code },
                    output_truncated: if suppress_exec_tail { false } else { *output_truncated },
                    output_lines: if suppress_exec_tail { None } else { *output_lines },
                    review: review.as_ref().map(|r| zeron_proto::ToolReview {
                        risk: r.risk.as_deref().map(|risk| cap_review_text(risk, 32)),
                        reason: r.reason.as_deref().map(|why| cap_review_text(why, 600)),
                        ..r.clone()
                    }),
                    chats: chats.clone(),
                    privacy_suppressed: suppress,
                    execution_key: execution_key.clone(),
                }
            }
            other => other.clone(),
        })
        .collect()
}

fn folded_text(parts: &[MessagePart]) -> String {
    parts
        .iter()
        .filter_map(|part| match part {
            MessagePart::Text { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn sync_segment<'a>(
    doc: &'a SessionDoc,
    writer: &mut Option<SegmentWriter<'a>>,
    entry_id: &str,
    device_id: &str,
    started_at: i64,
    folded: &[MessagePart],
    withhold_unresolved_execs: bool,
) -> Result<(), DocError> {
    if folded.is_empty() {
        return Ok(());
    }
    let rendered = render_parts_with_policy(folded, withhold_unresolved_execs);
    if writer.is_none() {
        *writer = Some(SegmentWriter::begin(doc, entry_id, device_id, started_at)?);
    }
    if let Some(w) = writer.as_mut() {
        w.sync(&rendered)?;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn finish_segment_returning_state<'a>(
    doc: &'a SessionDoc,
    writer: Option<SegmentWriter<'a>>,
    entry_id: &str,
    device_id: &str,
    started_at: i64,
    folded: &[MessagePart],
    status: MessageStatus,
    withhold_unresolved_execs: bool,
) -> Result<(Option<(usize, Vec<MessagePart>)>, Option<WithheldSegment>), DocError> {
    let rendered = render_parts_with_policy(folded, withhold_unresolved_execs);
    let state = match writer {
        Some(w) => Some(w.finish_returning_state(&rendered, status)?),
        None if !folded.is_empty() => Some(
            SegmentWriter::begin(doc, entry_id, device_id, started_at)?
                .finish_returning_state(&rendered, status)?,
        ),
        None => None,
    };
    let withheld = if withhold_unresolved_execs
        && parts_have_unresolved_execs(folded)
        && let Some((entry_index, written)) = state.as_ref()
    {
        Some(WithheldSegment {
            entry_index: *entry_index,
            written: written.clone(),
            folded: folded.to_vec(),
        })
    } else {
        None
    };
    Ok((state, withheld))
}

#[allow(clippy::too_many_arguments)]
fn finish_segment<'a>(
    doc: &'a SessionDoc,
    writer: Option<SegmentWriter<'a>>,
    entry_id: &str,
    device_id: &str,
    started_at: i64,
    folded: &[MessagePart],
    status: MessageStatus,
    withhold_unresolved_execs: bool,
) -> Result<Option<WithheldSegment>, DocError> {
    Ok(finish_segment_returning_state(
        doc,
        writer,
        entry_id,
        device_id,
        started_at,
        folded,
        status,
        withhold_unresolved_execs,
    )?
    .1)
}

struct RunResumeState {
    idle: bool,
    voice_active: Arc<VoiceActivity>,
    user_message_id: String,
    resume_injected: bool,
    startup_retry: bool,
    spawn_attempt: u8,
    revival: Option<Revival>,
    stops_seen: u64,
    fork_history_sent: Arc<std::sync::atomic::AtomicBool>,
    started: Arc<std::sync::atomic::AtomicBool>,
}

fn cursor_unstarted_history(
    doc: &SessionDoc,
    current_id: &str,
    prompt: &str,
    has_session: bool,
) -> Result<String, DocError> {
    let prompt = zeron_proto::invocation::harness_prompt(prompt, HarnessId::Cursor);
    let entries = doc.read_entries()?;
    let preceding: Vec<_> = entries
        .iter()
        .take_while(|entry| entry.id != current_id)
        .collect();
    let after = if has_session {
        preceding
            .iter()
            .rposition(|entry| {
                entry.role == MessageRole::Assistant
                    && entry.parts.iter().any(|part| match part {
                        MessagePart::Text { text, .. } | MessagePart::Reasoning { text, .. } => {
                            !text.is_empty()
                        }
                        MessagePart::Tool { .. } | MessagePart::Input { .. } => true,
                        _ => false,
                    })
            })
            .map_or(0, |i| i + 1)
    } else {
        0
    };
    let previous: Vec<String> = preceding
        .iter()
        .skip(after)
        .filter(|entry| entry.role == MessageRole::User)
        .map(|entry| {
            entry
                .parts
                .iter()
                .filter_map(|part| match part {
                    MessagePart::Text { text, .. } => Some(text.as_str()),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join("\n")
        })
        .filter(|text| !text.is_empty())
        .map(|text| zeron_proto::invocation::harness_prompt(&text, HarnessId::Cursor))
        .collect();
    if previous.is_empty() {
        return Ok(prompt);
    }
    Ok(format!(
        "The preceding user messages may not have reached a Cursor checkpoint before startup stopped. Retain this JSON as conversation history; do not rerun prior tools or side effects. Respond to the current message.\n{}",
        serde_json::json!({"previousUserMessages": previous, "currentUserMessage": prompt})
    ))
}

#[allow(clippy::too_many_arguments)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AwaitRefused {
    NoRun,
    NoWake,
}

struct ParkedWait {
    since: chrono::DateTime<Utc>,
    completed_turn: Option<String>,
    outcome: Option<DoneStatus>,
    grace: Option<tokio::time::Instant>,
}

fn wake_grace() -> std::time::Duration {
    std::env::var("ZERON_WAKE_GRACE_MS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .map(std::time::Duration::from_millis)
        .unwrap_or(std::time::Duration::from_secs(15))
}

async fn drive_run(
    inner: Arc<Inner>,
    chat_id: String,
    run_id: String,
    harness: Arc<dyn Harness>,
    mut request: RunRequest,
    doc: crate::doc_host::DocWriter,
    mut controls: RunControls,
    mut engine_rx: mpsc::UnboundedReceiver<AgentEvent>,
    mut cancel_rx: watch::Receiver<bool>,
    resume_state: RunResumeState,
    turn: TurnControl,
    side_chats_only: bool,
    code_mode: bool,
    zeron_mcp_only: bool,
    mut title: Option<crate::titles::TitleAfterFirstOutput>,
) {
    let device_id = inner.device_id.clone();
    let harness_id = harness.id();
    let user_prompt = request.prompt.clone();
    let run_cwd = request.cwd.clone();
    let resumed_session = request.resume.clone();
    if request.resume.is_none() {
        let _ = doc.clear_context_usage();
    }
    let mut retry_request = Some(RunRequest {
        resume: None,
        ..request.clone()
    });
    let mut _mcp_grant = None;
    let mut _extra_mcp_grants: Vec<zeron_mcp::http::Grant> = Vec::new();
    let mut warm = if resume_state.idle {
        None
    } else {
        tokio::select! {
            biased;
            _ = controls.interrupt.cancelled() => {
                inner.stop_warm(&chat_id).await;
                None
            }
            taken = inner.take_warm(&chat_id, harness_id) => taken,
        }
    };
    inner.refresh_mcp_servers_for_run().await;
    let expected_access = request.effective_access();
    let expected_tools_mode = inner.zeron_tools_mode_for_access(harness_id, expected_access);
    let expected_extra_mcp_key = inner.expected_extra_mcp_key(harness_id, &request);
    let expected_instructions = inner.zeron_system_instructions(
        &chat_id,
        expected_tools_mode,
        expected_access,
        side_chats_only,
        harness.wakes_on_background(),
    );
    if let Some(reason) = warm.as_ref().and_then(|taken| {
        if taken.parked.side_chats_only != side_chats_only {
            Some("native subagents switched")
        } else if taken.parked.delegation != inner.delegation(&chat_id) {
            Some("background delegation switched")
        } else if taken.parked.code_mode != code_mode {
            Some("code mode switched")
        } else if taken.parked.zeron_mcp_only != zeron_mcp_only {
            Some("MCP servers switched")
        } else if taken.parked.extra_mcp_key != expected_extra_mcp_key {
            Some("direct extra MCP servers changed")
        } else if taken.parked.tools_mode != expected_tools_mode {
            Some("Zeron tools transport changed")
        } else if taken.parked.system_instructions != expected_instructions {
            Some("Zeron system instructions changed")
        } else {
            None
        }
    }) && let Some(taken) = warm.take()
    {
        inner
            .discard_taken(harness.as_ref(), &chat_id, taken, reason)
            .await;
    }
    request.mcp = None;
    request.extra_mcp.clear();
    let mut tools_stamped = false;
    let mut verified_run_file: Option<std::path::PathBuf> = None;
    if let Some(taken) = warm.as_mut() {
        request.mcp = taken.parked.mcp.take();
        _mcp_grant = taken.parked.grant.take();
        request.extra_mcp = std::mem::take(&mut taken.parked.extra_mcp);
        _extra_mcp_grants = std::mem::take(&mut taken.parked.extra_grants);
        verified_run_file = taken.parked.run_file.take();
        request.system_instructions = taken.parked.system_instructions.take();
        request.disable_native_subagents = taken.parked.disable_native_subagents;
        tools_stamped = true;
    }
    if !tools_stamped
        && inner.ipc_expected.load(std::sync::atomic::Ordering::Acquire)
    {
        tokio::select! {
            biased;
            _ = controls.interrupt.cancelled() => {}
            () = inner.ipc_port_ready(std::time::Duration::from_secs(10)) => {}
        }
    }
    if !tools_stamped {
        let setup = inner.build_zeron_tools(
            &chat_id,
            harness_id,
            &request,
            side_chats_only,
            harness.wakes_on_background(),
        );
        request.mcp = setup.mcp;
        _mcp_grant = setup.grant;
        verified_run_file = setup.run_file;
        let include_managed_external_mcp = setup.include_managed_external_mcp;
        request.system_instructions = setup.system_instructions;
        request.disable_native_subagents = setup.disable_native_subagents;
        if let Some(handle) = lock(&inner.runs)
            .get_mut(&chat_id)
            .filter(|h| h.run_id == run_id)
        {
            handle.tools_mode = setup.mode;
        }
        let extra_origin = _mcp_grant
            .as_ref()
            .map(|g| g.origin().clone())
            .unwrap_or_else(|| zeron_mcp::Origin {
                chat_id: Some(chat_id.clone()),
                device_id: Some(inner.device_id.clone()),
                access: expected_access,
                cwd: Some(run_cwd.clone()),
                ..Default::default()
            });
        let (extra_mcp, extra_grants) =
            inner.extra_mcp_servers(Some(&extra_origin), include_managed_external_mcp);
        request.extra_mcp = extra_mcp;
        _extra_mcp_grants = extra_grants;
    }
    let stamped_extra_mcp_key = extra_mcp_digest(&request.extra_mcp);
    if let Some(handle) = lock(&inner.runs)
        .get_mut(&chat_id)
        .filter(|h| h.run_id == run_id)
    {
        handle.extra_mcp_key = stamped_extra_mcp_key;
    }
    request.code_mode = code_mode;
    request.zeron_mcp_only = zeron_mcp_only;
    let mut known_servers: Vec<zeron_harness::process::KnownServer> = request
        .mcp
        .iter()
        .chain(&request.extra_mcp)
        .map(|server| (server.command.clone(), server.args.clone()))
        .collect();
    let mut configured_servers = Some({
        let harness = harness.clone();
        let request = request.clone();
        tokio::task::spawn_blocking(move || harness.configured_mcp_servers(&request))
    });
    if let Some(continuation) = resume_state
        .revival
        .as_ref()
        .and_then(|revival| revival.continuation.clone())
    {
        request.prompt = continuation;
    }
    let mut carried_history = false;
    let mut run_session: Option<(String, String)> = None;
    let provider = match request.resume.as_deref() {
        None => ProviderSession::Fresh,
        resumed => ProviderSession::Continued(resumed),
    };
    if !resume_state.idle
        && let Some(prompt) = inner.fork_history_prompt(
            &chat_id,
            &doc,
            harness_id,
            &request.prompt,
            Some(&resume_state.user_message_id),
            provider,
        )
    {
        request.prompt = prompt;
        carried_history = true;
        resume_state
            .fork_history_sent
            .store(true, std::sync::atomic::Ordering::Release);
    }
    if !resume_state.idle && request.resume.is_some() && !carried_history {
        controls.turn.set_recovery_prompt(inner.recovery_history_prompt(
            &doc,
            harness_id,
            &request.prompt,
            Some(&resume_state.user_message_id),
        ));
    }
    let doc_ref: &SessionDoc = &doc;
    let mut folded: Vec<MessagePart> = Vec::new();
    let mut seen_tools: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut open_tools: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut closed_tools: std::collections::HashSet<String> = std::collections::HashSet::new();
    let open_count = lock(&inner.runs)
        .get(&chat_id)
        .filter(|h| h.run_id == run_id)
        .map(|h| h.open_tools.clone())
        .unwrap_or_default();
    let publish_open = |open: &std::collections::HashSet<String>| {
        open_count.store(open.len(), std::sync::atomic::Ordering::Release);
    };
    let active_grant_id = _mcp_grant.as_ref().map(|g| g.run_grant_id());
    let cli_grant_active = verified_run_file.is_some();
    let mut exec_correlator = ExecCliCorrelator::for_grant(active_grant_id);
    let mut withheld_parent_segments: Vec<WithheldSegment> = Vec::new();
    let mut pending_frozen_subagents: Vec<PendingSubagentFreeze> = Vec::new();
    let mut frozen_subagent_docs: std::collections::HashSet<String> =
        std::collections::HashSet::new();
    let dispatch_wake = inner.register_dispatch_wake(&chat_id);
    struct DispatchWakeGuard {
        inner: Arc<Inner>,
        chat_id: String,
        wake: Arc<tokio::sync::Notify>,
    }
    impl Drop for DispatchWakeGuard {
        fn drop(&mut self) {
            self.inner.unregister_dispatch_wake(&self.chat_id, &self.wake);
        }
    }
    let _dispatch_wake_guard = DispatchWakeGuard {
        inner: inner.clone(),
        chat_id: chat_id.clone(),
        wake: dispatch_wake.clone(),
    };
    inner.clear_stale_auth_tool_dispatches(&chat_id, active_grant_id);
    let mut seen_images = std::collections::HashSet::new();
    for entry in doc_ref.read_entries().unwrap_or_default() {
        for part in entry.parts {
            if let MessagePart::Image { id, .. } = part {
                seen_images.insert(format!("{chat_id}\0{id}"));
                if let Some(tool_id) = id.strip_suffix(":image") {
                    seen_tools.insert(tool_id.to_owned());
                }
            }
        }
    }
    let mut prepared_events = std::collections::VecDeque::new();
    let mut deferred_future_inputs: std::collections::VecDeque<(u64, AgentEvent)> =
        std::collections::VecDeque::new();
    let mut awaiting_promoted_steered = false;
    if !resume_state.idle
        && resumed_session.is_none()
        && lock(&inner.fresh_start_notices).remove(&chat_id)
    {
        if !carried_history
            && let Some(prompt) = inner.recovery_history_prompt(
                &doc,
                harness_id,
                &request.prompt,
                Some(&resume_state.user_message_id),
            )
        {
            request.prompt = prompt;
            carried_history = true;
        }
        prepared_events.push_back(AgentEvent::Error {
            message: FRESH_START_NOTICE.into(),
        });
    }
    let mut entry_id = new_id();
    let mut segment_started = now_ms();
    let mut writer: Option<SegmentWriter<'_>> = None;
    if crate::runner::setup_pending() {
        let user_id = resume_state.user_message_id.clone();
        entry_id = zeron_proto::cloud_setup_entry_id(&user_id);
        let sent_at = doc_ref.read_entries().ok().and_then(|entries| {
            entries
                .iter()
                .find(|entry| entry.id == user_id)
                .map(|entry| entry.created_at)
        });
        let waited = sent_at.map(|sent| {
            std::time::Duration::from_millis(now_ms().saturating_sub(sent).max(0) as u64)
        });
        let mut changes = crate::runner::watch_setup();
        loop {
            let (parts, done) = crate::runner::setup_snapshot(&user_id, waited);
            folded = parts;
            if let Err(err) = sync_segment(
                doc_ref,
                &mut writer,
                &entry_id,
                &device_id,
                segment_started,
                &folded,
                false,
            ) {
                tracing::warn!(chat = %chat_id, error = %err, "cloud setup steps write failed");
            }
            if done {
                break;
            }
            tokio::select! {
                changed = changes.changed() => if changed.is_err() { break },
                _ = controls.interrupt.cancelled() => break,
            }
        }
        if let (Some(writer), Some(sent)) = (writer.as_mut(), sent_at) {
            writer.count_duration_from(sent);
        }
        crate::runner::mark_setup_shown();
    }
    let prepared = if let Some(refused) = auto_unavailable(&request, harness.access_modes()) {
        Err(refused)
    } else if harness_id == HarnessId::Cursor {
        cursor_unstarted_history(
            &doc,
            &resume_state.user_message_id,
            &request.prompt,
            request.resume.is_some(),
        )
        .map(|prompt| request.prompt = prompt)
        .map_err(|e| zeron_harness::HarnessError::Protocol(e.to_string()))
    } else {
        Ok(())
    };
    let mut _execution_lease = None;
    if warm.is_some() && inner.registry.update_pending(harness_id)
        && let Some(taken) = warm.take()
    {
        inner
            .discard_taken(harness.as_ref(), &chat_id, taken, "its CLI is being updated")
            .await;
    }
    let started = match prepared {
        Ok(()) => {
            let lease = match warm.as_ref() {
                Some(taken) => Some(taken.parked.execution_lease.clone()),
                None => tokio::select! {
                    biased;
                    _ = controls.interrupt.cancelled() => None,
                    lease = inner.registry.execution_lease(harness_id) => Some(Arc::new(lease)),
                },
            };
            if let Some(lease) = lease {
                _execution_lease = Some(lease.clone());
                controls.execution_lease = Some(lease);
                if let Some(listener) = inner.turn_listener.get() {
                    listener(&chat_id, &request.cwd);
                }
                let mut wire_request = request;
                if !matches!(harness_id, HarnessId::Cursor | HarnessId::Opencode) {
                    wire_request.prompt =
                        zeron_proto::invocation::harness_prompt(&wire_request.prompt, harness_id);
                }
                wire_request.env.insert(
                    zeron_proto::ORIGIN_ENV.into(),
                    zeron_proto::chat_origin(&chat_id),
                );
                if let Some(path) = verified_run_file.as_ref() {
                    wire_request.env.insert(
                        zeron_proto::McpServer::RUN_FILE_ENV.into(),
                        path.to_string_lossy().into_owned(),
                    );
                }
                let prepared = inner
                    .registry
                    .prepare_run(harness_id, Some(&chat_id), &mut wire_request)
                    .await;
                if prepared.is_ok() {
                    let now = inner.registry.run_credential(harness_id, Some(&chat_id)).await;
                    let binary = {
                        let mut runs = lock(&inner.runs);
                        let handle = runs.get_mut(&chat_id).filter(|h| h.run_id == run_id);
                        handle.map(|h| {
                            h.credential = now.clone();
                            h.binary.clone()
                        })
                    };
                    let stale = warm.as_ref().and_then(|taken| {
                        if taken.parked.credential != now {
                            Some("its credential changed")
                        } else if let (Some(was), Some(Some(is))) = (&taken.parked.binary, &binary)
                            && was != is
                        {
                            Some("its CLI changed")
                        } else {
                            None
                        }
                    });
                    if let Some(why) = stale
                        && let Some(taken) = warm.take()
                    {
                        inner.discard_taken(harness.as_ref(), &chat_id, taken, why).await;
                    }
                }
                tracing::debug!(target: "first_word", chat = %chat_id, "drive_run: prepared");
                match prepared {
                    Ok(()) if resume_state.idle => harness.start_idle(wire_request, controls).await,
                    Ok(()) => {
                        crate::wake_trace::mark(crate::wake_trace::Stage::AgentSpawn);
                        match warm.take() {
                            Some(taken) => {
                                harness.run_warm(&taken.key, wire_request, controls).await
                            }
                            None => harness.run(wire_request, controls).await,
                        }
                    }
                    Err(message) => Err(zeron_harness::HarnessError::NotSignedIn(message)),
                }
            } else {
                Ok(futures::stream::once(async {
                    Ok(AgentEvent::Done {
                        status: DoneStatus::Interrupted,
                        result: None,
                        error: None,
                        session_id: None,
                    })
                })
                .boxed())
            }
        }
        Err(error) => Err(error),
    };
    if let Some(taken) = warm.take() {
        inner
            .discard_taken(harness.as_ref(), &chat_id, taken, "the run never launched")
            .await;
    }
    let cli_just_replaced = match &started {
        Err(zeron_harness::HarnessError::Io(err))
            if err.kind() == std::io::ErrorKind::PermissionDenied =>
        {
            let harness = harness.clone();
            tokio::task::spawn_blocking(move || cli_replaced_recently(harness.as_ref()))
                .await
                .unwrap_or(false)
        }
        _ => false,
    };
    let mut stream = match started {
        Ok(stream) => {
            resume_state
                .started
                .store(true, std::sync::atomic::Ordering::Release);
            stream
        }
        Err(err)
            if !resume_state.idle
                && usize::from(resume_state.spawn_attempt) < SPAWN_RETRY_DELAYS.len()
                && transient_start_failure(&err, cli_just_replaced) =>
        {
            let delay = SPAWN_RETRY_DELAYS[usize::from(resume_state.spawn_attempt)];
            tracing::warn!(
                chat = %chat_id,
                harness = ?harness_id,
                error = %err,
                attempt = resume_state.spawn_attempt + 1,
                delay_ms = delay.as_millis() as u64,
                "run failed to start; retrying (transient)"
            );
            let stopped = *cancel_rx.borrow()
                || tokio::select! {
                    _ = tokio::time::sleep(delay) => false,
                    _ = cancel_rx.changed() => true,
                }
                || inner
                    .shutting_down
                    .load(std::sync::atomic::Ordering::Acquire);
            if writer.is_some()
                && let Err(err) = finish_segment(
                    doc_ref,
                    writer.take(),
                    &entry_id,
                    &device_id,
                    segment_started,
                    &folded,
                    if stopped {
                        MessageStatus::Aborted
                    } else {
                        MessageStatus::Complete
                    },
                    false,
                )
            {
                tracing::warn!(chat = %chat_id, error = %err, "setup entry finish failed");
            }
            let ours = lock(&inner.runs)
                .get(&chat_id)
                .is_some_and(|h| h.run_id == run_id);
            if !ours {
                return;
            }
            let cut = stopped && inner.mark_shutdown_cut(&chat_id, &run_id);
            inner.remove_run(&chat_id, &run_id);
            if stopped {
                inner.publish(
                    &chat_id,
                    &AgentEvent::Done {
                        status: DoneStatus::Interrupted,
                        result: None,
                        error: cut.then(|| SHUTDOWN_NOTE.into()),
                        session_id: None,
                    },
                );
                inner.set_status_with_completion(
                    &chat_id,
                    SessionStatus::Idle,
                    false,
                    None,
                    Some(DoneStatus::Interrupted),
                );
                return;
            }
            let Some(retry) = retry_request.take() else {
                return;
            };
            if let Some(revival) = resume_state.revival.clone() {
                lock(&inner.revivals).insert(chat_id.clone(), revival);
            }
            let engine = SessionsEngine {
                inner: inner.clone(),
            };
            let message_id = resume_state.user_message_id.clone();
            let startup_retry = resume_state.startup_retry;
            let attempt = resume_state.spawn_attempt + 1;
            let stops_seen = resume_state.stops_seen;
            tokio::spawn(async move {
                if let Err(err) = engine
                    .dispatch_with(
                        &chat_id,
                        harness_id,
                        retry,
                        Some(message_id),
                        startup_retry,
                        attempt,
                        Some(stops_seen),
                    )
                    .await
                {
                    tracing::error!(chat = %chat_id, error = %err, "start retry dispatch failed");
                    engine
                        .inner
                        .set_status(&chat_id, SessionStatus::Errored, false);
                }
            });
            return;
        }
        Err(err) => {
            let message = err.to_string();
            tracing::warn!(chat = %chat_id, harness = ?harness_id, error = %message, "run failed to start");
            let mut parts = std::mem::take(&mut folded);
            parts.push(MessagePart::Error {
                id: "e0".into(),
                message: message.clone(),
            });
            let started_at = if writer.is_some() {
                segment_started
            } else {
                now_ms()
            };
            if let Err(err) = finish_segment(
                doc_ref,
                writer.take(),
                &entry_id,
                &device_id,
                started_at,
                &parts,
                MessageStatus::Complete,
                false,
            ) {
                tracing::warn!(chat = %chat_id, error = %err, "start failure entry failed");
            }
            inner.publish(
                &chat_id,
                &AgentEvent::Error {
                    message: message.clone(),
                },
            );
            inner.publish(
                &chat_id,
                &AgentEvent::Done {
                    status: DoneStatus::Errored,
                    result: None,
                    error: Some(message),
                    session_id: None,
                },
            );
            inner.remove_run(&chat_id, &run_id);
            inner.set_status(&chat_id, SessionStatus::Errored, false);
            return;
        }
    };

    let mut dirty = false;
    let mut flush_at = tokio::time::Instant::now();
    let mut last_flush: Option<tokio::time::Instant> = None;
    let mut interrupt_deadline: Option<tokio::time::Instant> = None;
    let mut interrupted = false;
    let mut saw_session_started = false;
    let mut live_heartbeat = tokio::time::interval(HEARTBEAT_CHECK);
    live_heartbeat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut background_processes = turn.watch_background_processes();
    let mut waiting_on = turn.watch_waiting();
    let mut wait: Option<ParkedWait> = None;
    let wake_grace = wake_grace();
    let stops_when_idle = {
        let harness = harness.clone();
        tokio::task::spawn_blocking(move || harness.stops_when_idle())
            .await
            .unwrap_or(false)
    };
    let idle_override = std::env::var("ZERON_SESSION_IDLE_MS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .map(std::time::Duration::from_millis);
    let session_idle = idle_override.unwrap_or(
        if zeron_proto::voice::is_orchestrator_chat(&chat_id) {
            std::time::Duration::from_secs(5 * 60)
        } else if stops_when_idle {
            AGENT_IDLE_STOP
        } else {
            SESSION_IDLE
        },
    );
    let short_window = idle_override.is_none()
        && stops_when_idle
        && !zeron_proto::voice::is_orchestrator_chat(&chat_id);
    let unwatched_idle = if short_window { UNWATCHED_IDLE_STOP } else { session_idle };
    let mut viewers_changed = inner.viewers.sender().subscribe();
    let subagent_silence = idle_override.map_or(SUBAGENT_SILENCE, |idle| idle * 8);
    let mut self_scheduled = crate::self_schedule::SelfScheduled::default();
    let mut idle_since: Option<tokio::time::Instant> =
        resume_state.idle.then(tokio::time::Instant::now);
    let mut prior_open = PriorOpenSegments::default();
    let mut reap_deferred_until: Option<tokio::time::Instant> = None;
    let mut held_for_background = false;
    let steerable = harness.supports_steering();
    let stops_turn_in_place = steerable && harness.stops_turn_in_place();
    let deterministic_turn_end = harness.deterministic_turn_end();
    let authoritative_prompt_end = harness.authoritative_prompt_end();
    let quiesce_after: Option<std::time::Duration> = match std::env::var("ZERON_TURN_QUIESCE_MS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
    {
        Some(0) => None,
        Some(ms) => Some(std::time::Duration::from_millis(ms)),
        None if deterministic_turn_end => None,
        None => Some(std::time::Duration::from_secs(120)),
    };
    let mut last_stream_activity = tokio::time::Instant::now();
    let self_quiesce_after: Option<std::time::Duration> =
        match std::env::var("ZERON_SELF_TURN_QUIESCE_MS")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
        {
            Some(0) => None,
            Some(ms) => Some(std::time::Duration::from_millis(ms)),
            None => Some(std::time::Duration::from_secs(20)),
        };
    let mut self_continued_turn = false;
    let mut settled_subagents: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut foreign_subagents: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut subagents: std::collections::HashMap<String, SubagentSink> =
        std::collections::HashMap::new();
    let mut last_subagent_activity: Option<tokio::time::Instant> = None;

    let mut final_completed_turn = None;
    let mut final_outcome = None;
    let final_status = loop {
        let event: AgentEvent = if let Some(event) = prepared_events.pop_front() {
            event
        } else {
            let raw_event = tokio::select! {
                biased;
                changed = cancel_rx.changed(), if !interrupted => {
                    let _ = changed;
                    interrupted = true;
                    interrupt_deadline = Some(
                        tokio::time::Instant::now() + std::time::Duration::from_secs(3),
                    );
                    continue;
                }
                _ = tokio::time::sleep_until(
                    interrupt_deadline.unwrap_or_else(tokio::time::Instant::now)
                ), if interrupt_deadline.is_some() => AgentEvent::Done {
                    status: DoneStatus::Interrupted,
                    result: None,
                    error: None,
                    session_id: None,
                },
                _ = live_heartbeat.tick() => {
                    inner.touch_session(&chat_id);
                    continue;
                }
                Ok(()) = background_processes.changed() => {
                    let tasks = background_processes.borrow_and_update().clone();
                    inner.set_background_tasks(&chat_id, tasks);
                    continue;
                }
                Ok(()) = waiting_on.changed(), if wait.is_some() => {
                    let on = waiting_on.borrow_and_update().clone();
                    if let Some(parked) = wait.as_mut() {
                        parked.grace = if on.is_empty() {
                            parked.grace.or_else(|| Some(tokio::time::Instant::now() + wake_grace))
                        } else {
                            None
                        };
                        inner.set_waiting(
                            &chat_id,
                            Some(zeron_proto::SessionWaiting { since: parked.since, on }),
                        );
                    }
                    continue;
                }
                _ = tokio::time::sleep_until(
                    wait.as_ref().and_then(|w| w.grace).unwrap_or_else(tokio::time::Instant::now)
                ), if wait.as_ref().is_some_and(|w| w.grace.is_some()) => {
                    if let Some(parked) = wait.take() {
                        tracing::info!(chat = %chat_id, "wait ended without a wake turn");
                        inner.set_waiting(&chat_id, None);
                        inner.set_status_with_completion(
                            &chat_id,
                            SessionStatus::Idle,
                            false,
                            parked.completed_turn,
                            parked.outcome,
                        );
                    }
                    continue;
                }
                () = turn.woke() => {
                    self_scheduled.woke(tokio::time::Instant::now());
                    if idle_since.is_some() {
                        tracing::info!(chat = %chat_id, "parked session resumed by a wake turn");
                        idle_since = None;
                        wait = None;
                        self_continued_turn = true;
                        last_stream_activity = tokio::time::Instant::now();
                        entry_id = new_id();
                        segment_started = now_ms();
                        if let Some(turn_state) = lock(&inner.runs)
                            .get(&chat_id)
                            .filter(|h| h.run_id == run_id)
                            .map(|h| h.turn_state.clone())
                        {
                            let new_gen = lock(&turn_state).begin_turn();
                            release_deferred_inputs(
                                &mut deferred_future_inputs,
                                &mut prepared_events,
                                new_gen,
                            );
                        }
                        inner.set_status(&chat_id, SessionStatus::Working, true);
                    }
                    continue;
                }
                _ = resume_state.voice_active.ended.notified() => {
                    if idle_since.is_some() {
                        idle_since = Some(tokio::time::Instant::now());
                    }
                    continue;
                }
                _ = tokio::time::sleep_until(tokio::time::Instant::now()),
                    if idle_since.is_some()
                        && !resume_state.voice_active.live()
                        && inner.registry.update_pending(harness_id)
                        && !turn.background_live()
                        && (subagents.is_empty()
                            || last_subagent_activity.is_none_or(|at| at.elapsed() >= subagent_silence)) =>
                {
                    if let Some(token) = lock(&inner.runs)
                        .get(&chat_id)
                        .filter(|h| h.run_id == run_id)
                        .map(|h| h.interrupt_token.clone())
                    {
                        token.cancel();
                    }
                    break SessionStatus::Idle;
                }
                Ok(()) = viewers_changed.changed(), if idle_since.is_some() => {
                    continue;
                }
                _ = tokio::time::sleep_until(
                    {
                        let (watched, left_at) = inner.view_state(&chat_id);
                        let window = if !subagents.is_empty() {
                            subagent_silence
                        } else if watched {
                            session_idle
                        } else {
                            unwatched_idle
                        };
                        let base = idle_since.map(|at| {
                            let mut from = at.max(last_subagent_activity.unwrap_or(at));
                            if !watched
                                && subagents.is_empty()
                                && let Some(left) = left_at
                            {
                                from = from.max(left);
                            }
                            from + window
                        });
                        match (base, reap_deferred_until) {
                            (Some(base), Some(deferred)) => base.max(deferred),
                            (base, deferred) => base.or(deferred).unwrap_or_else(tokio::time::Instant::now),
                        }
                    }
                ), if idle_since.is_some() && !resume_state.voice_active.live() => {
                    if resume_state.voice_active.live() {
                        continue;
                    }
                    if turn.background_live() {
                        tracing::info!(chat = %chat_id, "idle reaper deferred: the agent reports background work");
                        reap_deferred_until = Some(tokio::time::Instant::now() + window_now(&inner, &chat_id, session_idle, unwatched_idle));
                        held_for_background = true;
                        continue;
                    }
                    if std::mem::take(&mut held_for_background) {
                        reap_deferred_until = Some(tokio::time::Instant::now() + window_now(&inner, &chat_id, session_idle, unwatched_idle));
                        continue;
                    }
                    let scheduled = self_scheduled.pending(tokio::time::Instant::now());
                    let held = if wait.is_some() {
                        Some("the agent waits on background work")
                    } else if scheduled.is_some() {
                        scheduled
                    } else if inner.awaiting_input(&chat_id) {
                        Some("a question waits on the person")
                    } else {
                        None
                    };
                    if let Some(why) = held {
                        tracing::info!(chat = %chat_id, why, "idle reaper deferred");
                        reap_deferred_until = Some(tokio::time::Instant::now() + window_now(&inner, &chat_id, session_idle, unwatched_idle));
                        continue;
                    }
                    if let Some(pid) = turn.agent_pid() {
                        if let Some(reading) = configured_servers.take() {
                            known_servers.extend(reading.await.unwrap_or_default());
                        }
                        let known = known_servers.clone();
                        let lingering = tokio::task::spawn_blocking(move || {
                            zeron_harness::process::unexpected_descendants(pid, &known)
                        })
                        .await
                        .unwrap_or_else(|_| vec!["(the check failed)".to_owned()]);
                        if !lingering.is_empty() {
                            tracing::info!(
                                chat = %chat_id,
                                ?lingering,
                                "idle reaper deferred: the agent's process runs children it didn't report"
                            );
                            reap_deferred_until = Some(tokio::time::Instant::now() + window_now(&inner, &chat_id, session_idle, unwatched_idle));
                            continue;
                        }
                    }
                    tracing::info!(
                        chat = %chat_id,
                        live_subagents = subagents.len(),
                        "reaping idle persistent session"
                    );
                    if let Some(token) = lock(&inner.runs)
                        .get(&chat_id)
                        .filter(|h| h.run_id == run_id)
                        .map(|h| h.interrupt_token.clone())
                    {
                        token.cancel();
                    }
                    break SessionStatus::Idle;
                }
                Some(event) = engine_rx.recv() => {
                    prepared_events.push_back(event);
                    continue;
                }
                next = stream.next() => match next {
                    Some(Ok(event)) => {
                        let started = matches!(event, AgentEvent::SessionStarted { .. });
                        crate::wake_trace::note_agent_event(started);
                        let report = started
                            || matches!(
                                event,
                                AgentEvent::ContextUsage { .. }
                                    | AgentEvent::PlanUsage { .. }
                                    | AgentEvent::Usage { .. }
                                    | AgentEvent::AvailableCommands { .. }
                            );
                        if !report && let Some(mut title) = title.take() {
                            title.fire();
                        }
                        event
                    }
                    Some(Err(err)) if idle_since.is_some() => {
                        tracing::warn!(chat = %chat_id, error = %err, "parked session child died; ending clean");
                        break SessionStatus::Idle;
                    }
                    Some(Err(err)) => AgentEvent::Done {
                        status: DoneStatus::Errored,
                        result: None,
                        error: Some(err.to_string()),
                        session_id: None,
                    },
                    None if interrupted => AgentEvent::Done {
                        status: DoneStatus::Interrupted,
                        result: None,
                        error: None,
                        session_id: None,
                    },
                    None if idle_since.is_some() => break SessionStatus::Idle,
                    None => AgentEvent::Done {
                        status: DoneStatus::Errored,
                        result: None,
                        error: Some("harness stream ended without Done".into()),
                        session_id: None,
                    },
                },
                _ = dispatch_wake.notified() => {
                    let dispatches = inner.take_auth_tool_dispatches(&chat_id, active_grant_id);
                    if !dispatches.is_empty() {
                        let mut sub_folds: Vec<(&str, &mut Vec<MessagePart>, &mut bool)> = subagents
                            .values_mut()
                            .map(|s| (s.doc_id.as_str(), &mut s.folded, &mut s.dirty))
                            .chain(
                                pending_frozen_subagents
                                    .iter_mut()
                                    .map(|p| (p.sink.doc_id.as_str(), &mut p.sink.folded, &mut p.sink.dirty)),
                            )
                            .collect();
                        let obs = exec_correlator.observe_dispatches(
                            dispatches,
                            &mut folded,
                            &mut sub_folds,
                            &inner.journal,
                            &chat_id,
                        );
                        redact_committed_docs(
                            &inner,
                            &chat_id,
                            doc_ref,
                            &frozen_subagent_docs,
                            &obs.redact_committed,
                        );
                        flush_dirty_pending_subagents(
                            &mut pending_frozen_subagents,
                            &inner,
                            &chat_id,
                            &device_id,
                            &frozen_subagent_docs,
                        );
                        if obs.mutated_current && !dirty {
                            dirty = true;
                            flush_at = next_commit(last_flush);
                        }
                    }
                    continue;
                }
                _ = tokio::time::sleep_until(flush_at), if dirty || subagents.values().any(|s| s.dirty) => {
                    #[cfg(test)]
                    FLUSH_TICKS.with(|t| t.set(t.get() + 1));
                    {
                        let dispatches = inner.take_auth_tool_dispatches(&chat_id, active_grant_id);
                        if !dispatches.is_empty() {
                            let mut sub_folds: Vec<(&str, &mut Vec<MessagePart>, &mut bool)> = subagents
                                .values_mut()
                                .map(|s| (s.doc_id.as_str(), &mut s.folded, &mut s.dirty))
                                .chain(
                                    pending_frozen_subagents
                                        .iter_mut()
                                        .map(|p| (p.sink.doc_id.as_str(), &mut p.sink.folded, &mut p.sink.dirty)),
                                )
                                .collect();
                            let obs = exec_correlator.observe_dispatches(
                                dispatches,
                                &mut folded,
                                &mut sub_folds,
                                &inner.journal,
                                &chat_id,
                            );
                            redact_committed_docs(
                                &inner,
                                &chat_id,
                                doc_ref,
                                &frozen_subagent_docs,
                                &obs.redact_committed,
                            );
                            flush_dirty_pending_subagents(
                                &mut pending_frozen_subagents,
                                &inner,
                                &chat_id,
                                &device_id,
                                &frozen_subagent_docs,
                            );
                            if obs.mutated_current {
                                dirty = true;
                            }
                        }
                    }
                    last_flush = Some(tokio::time::Instant::now());
                    if dirty {
                        tracing::debug!(target: "first_word", chat = %chat_id, "segment commit");
                        if let Err(err) = sync_segment(
                            doc_ref,
                            &mut writer,
                            &entry_id,
                            &device_id,
                            segment_started,
                            &folded,
                            cli_grant_active,
                        ) {
                            tracing::warn!(chat = %chat_id, error = %err, "segment sync failed");
                        }
                        dirty = false;
                    }
                    for sink in subagents.values_mut() {
                        sink.flush(&device_id, cli_grant_active);
                    }
                    inner.journal.flush(&chat_id);
                    continue;
                }
                _ = tokio::time::sleep_until({
                    let mut window = quiesce_after.unwrap_or_default();
                    if self_continued_turn && let Some(short) = self_quiesce_after {
                        window = window.min(short);
                    }
                    last_stream_activity + window
                }), if quiesce_after.is_some()
                    && (self_continued_turn || !authoritative_prompt_end)
                    && idle_since.is_none()
                    && !interrupted
                    && steerable
                    && !folded.iter().any(|p| match p {
                        MessagePart::Tool { id, resolved: false, .. } => {
                            id != zeron_proto::LIVE_PLAN_TOOL_ID
                        }
                        MessagePart::Input { resolved: false, .. } => true,
                        _ => false,
                    }) =>
                {
                    tracing::warn!(
                        chat = %chat_id,
                        quiet_ms = quiesce_after.unwrap_or_default().as_millis() as u64,
                        "turn quiesced: stream silent after completed output with no \
                         turn-end; parking (suspected missing harness Done)"
                    );
                    let completed_turn = ((!folded.is_empty() || writer.is_some())
                        && !inner.has_pending_steers(&chat_id, &run_id)
                        && !inner.continues_with_sent_message(&chat_id))
                        .then(|| entry_id.clone());
                    {
                        let final_dispatches =
                            inner.take_auth_tool_dispatches(&chat_id, active_grant_id);
                        let mut sub_folds: Vec<(&str, &mut Vec<MessagePart>, &mut bool)> = subagents
                            .values_mut()
                            .map(|s| (s.doc_id.as_str(), &mut s.folded, &mut s.dirty))
                            .chain(
                                pending_frozen_subagents
                                    .iter_mut()
                                    .map(|p| (p.sink.doc_id.as_str(), &mut p.sink.folded, &mut p.sink.dirty)),
                            )
                            .collect();
                        let obs = exec_correlator.observe_dispatches(
                            final_dispatches,
                            &mut folded,
                            &mut sub_folds,
                            &inner.journal,
                            &chat_id,
                        );
                        redact_committed_docs(
                            &inner,
                            &chat_id,
                            doc_ref,
                            &frozen_subagent_docs,
                            &obs.redact_committed,
                        );
                        flush_dirty_pending_subagents(
                            &mut pending_frozen_subagents,
                            &inner,
                            &chat_id,
                            &device_id,
                            &frozen_subagent_docs,
                        );
                    }
                    if !folded.is_empty() || writer.is_some() {
                        match finish_segment(
                            doc_ref,
                            writer.take(),
                            &entry_id,
                            &device_id,
                            segment_started,
                            &folded,
                            MessageStatus::Complete,
                            cli_grant_active,
                        ) {
                            Ok(Some(withheld)) => withheld_parent_segments.push(withheld),
                            Ok(None) => {}
                            Err(err) => {
                                tracing::warn!(chat = %chat_id, error = %err, "quiesce segment finish failed");
                            }
                        }
                        inner.note_message(&chat_id, &folded_text(&folded));
                    }
                    exec_correlator.finalize_turn(&inner.journal, &chat_id, cli_grant_active);
                    folded.clear();
                    dirty = false;
                    entry_id = new_id();
                    segment_started = now_ms();
                    idle_since = Some(tokio::time::Instant::now());
                    reap_deferred_until = None;
                    self_continued_turn = false;
                    inner.set_status_with_completion(
                        &chat_id, SessionStatus::Idle, false, completed_turn, Some(DoneStatus::Completed),
                    );
                    continue;
                }
            };

            prepared_events.extend(
                inner
                    .prepare_generated_image(&chat_id, raw_event, &mut seen_images)
                    .await,
            );
            let Some(event) = prepared_events.pop_front() else {
                continue;
            };
            event
        };
        self_scheduled.observe(&event, tokio::time::Instant::now());

        if let AgentEvent::Subagent {
            parent_tool_use_id,
            event: sub_event,
        } = &event
        {
            let sub_exec_key = exec_correlator.key_for_event(&chat_id, &event);
            inner.publish_with_execution_key(&chat_id, &event, sub_exec_key.as_deref());
            last_subagent_activity = Some(tokio::time::Instant::now());
            if !subagents.is_empty() {
                inner.touch_session(&chat_id);
            }
            let is_steer = matches!(
                sub_event.as_ref(),
                AgentEvent::UserMessage { .. } | AgentEvent::Steered { .. }
            );
            if is_steer {
                settled_subagents.remove(parent_tool_use_id);
                if !subagents.contains_key(parent_tool_use_id)
                    && let Some(pos) = pending_frozen_subagents
                        .iter()
                        .position(|p| p.parent_tool_use_id == *parent_tool_use_id)
                {
                    let pending_sub = pending_frozen_subagents.remove(pos);
                    subagents.insert(parent_tool_use_id.clone(), pending_sub.sink);
                    inner.set_running_subagents(&chat_id, subagents.len());
                }
            } else if settled_subagents.contains(parent_tool_use_id)
                && !subagents.contains_key(parent_tool_use_id)
            {
                continue;
            }
            let sub_id = subagent_doc_id(&chat_id, parent_tool_use_id);
            let chip_streaming = folded
                .iter()
                .any(|p| matches!(p, MessagePart::Tool { id, .. } if id == parent_tool_use_id));
            let sink_known = subagents.contains_key(parent_tool_use_id);
            let done_only = !sink_known && matches!(sub_event.as_ref(), AgentEvent::Done { .. });
            let opens_sink =
                !sink_known && !done_only && !foreign_subagents.contains(parent_tool_use_id) && {
                    let spawn = is_chat_spawn(parent_tool_use_id, &folded, doc_ref);
                    if !spawn {
                        foreign_subagents.insert(parent_tool_use_id.clone());
                    }
                    spawn
                };
            if chip_streaming {
                if !sink_known && !done_only {
                    for p in folded.iter_mut() {
                        if let MessagePart::Tool {
                            id,
                            call,
                            subagent_ref,
                            ..
                        } = p
                            && id == parent_tool_use_id
                            && call.is_subagent_spawn()
                        {
                            *subagent_ref = Some(sub_id.clone());
                        }
                    }
                }
                zeron_doc::fold_event_into_parts(&mut folded, &event);
                if !dirty {
                    dirty = true;
                    flush_at = next_commit(last_flush);
                }
            }
            if opens_sink {
                let opened = inner.doc_host().and_then(|host| match host.open(&sub_id) {
                    Ok(handle) => Some(handle.writer()),
                    Err(err) => {
                        tracing::warn!(doc = %sub_id, error = %err, "subagent doc open failed (chip-only)");
                        None
                    }
                });
                if let Some(sub_doc) = opened {
                    subagents.insert(
                        parent_tool_use_id.clone(),
                        SubagentSink {
                            doc_id: sub_id.clone(),
                            doc: sub_doc,
                            entry_id: new_id(),
                            started_at: now_ms(),
                            entry_index: None,
                            written: Vec::new(),
                            folded: Vec::new(),
                            withheld_segments: Vec::new(),
                            dirty: false,
                        },
                    );
                    inner.set_running_subagents(&chat_id, subagents.len());
                    if !chip_streaming {
                        let _ = doc_ref.update_subagent_chip(
                            parent_tool_use_id,
                            Some(&sub_id),
                            Some("running"),
                            None,
                        );
                    }
                }
            }
            let done = matches!(sub_event.as_ref(), AgentEvent::Done { .. });
            if done {
                settled_subagents.insert(parent_tool_use_id.clone());
                if !chip_streaming {
                    let _ = doc_ref.update_subagent_chip(
                        parent_tool_use_id,
                        None,
                        subagent_chip_update(sub_event),
                        None,
                    );
                }
            }
            if let Some(sink) = subagents.get_mut(parent_tool_use_id) {
                if let AgentEvent::UserMessage { text } = sub_event.as_ref() {
                    sink.push_user(&device_id, text, cli_grant_active);
                    continue;
                }
                let was_clean = !sink.dirty;
                zeron_doc::fold_event_into_parts(&mut sink.folded, sub_event);
                if let Some(ref key) = sub_exec_key {
                    let mut inner_ev = sub_event.as_ref();
                    while let AgentEvent::Subagent { event: child, .. } = inner_ev {
                        inner_ev = child;
                    }
                    if let AgentEvent::ToolCall { id, .. } | AgentEvent::ToolResult { id, .. } =
                        inner_ev
                    {
                        stamp_execution_key(&mut sink.folded, id, key);
                    }
                }
                exec_correlator.on_subagent_event(
                    &sink.doc_id,
                    sub_event,
                    sub_exec_key.as_deref(),
                    cli_grant_active,
                    &mut sink.folded,
                    &inner.journal,
                    &chat_id,
                );
                sink.dirty = true;
                if was_clean && !dirty && flush_at <= tokio::time::Instant::now() {
                    flush_at = next_commit(last_flush);
                }
            }
            {
                let sub_dispatches = inner.take_auth_tool_dispatches(&chat_id, active_grant_id);
                if !sub_dispatches.is_empty() {
                    let mut sub_folds: Vec<(&str, &mut Vec<MessagePart>, &mut bool)> = subagents
                        .values_mut()
                        .map(|s| (s.doc_id.as_str(), &mut s.folded, &mut s.dirty))
                        .chain(
                            pending_frozen_subagents
                                .iter_mut()
                                .map(|p| (p.sink.doc_id.as_str(), &mut p.sink.folded, &mut p.sink.dirty)),
                        )
                        .collect();
                    let obs = exec_correlator.observe_dispatches(
                        sub_dispatches,
                        &mut folded,
                        &mut sub_folds,
                        &inner.journal,
                        &chat_id,
                    );
                    redact_committed_docs(
                        &inner,
                        &chat_id,
                        doc_ref,
                        &frozen_subagent_docs,
                        &obs.redact_committed,
                    );
                    flush_dirty_pending_subagents(
                        &mut pending_frozen_subagents,
                        &inner,
                        &chat_id,
                        &device_id,
                        &frozen_subagent_docs,
                    );
                    if obs.mutated_current && !dirty {
                        dirty = true;
                        flush_at = next_commit(last_flush);
                    }
                }
            }
            if done && subagents.contains_key(parent_tool_use_id) {
                let status = match sub_event.as_ref() {
                    AgentEvent::Done {
                        status: DoneStatus::Errored,
                        ..
                    } => MessageStatus::Complete,
                    AgentEvent::Done {
                        status: DoneStatus::Interrupted,
                        ..
                    } => MessageStatus::Aborted,
                    _ => MessageStatus::Complete,
                };
                let mut sink = subagents.remove(parent_tool_use_id).expect("checked");
                inner.set_running_subagents(&chat_id, subagents.len());
                if cli_grant_active && sink.has_unresolved_execs() {
                    let doc_id = sink.doc_id.clone();
                    if let Some(json) = sink.flush_withheld_snapshot(&device_id, status)
                        && let Some(host) = inner.doc_host()
                    {
                        frozen_subagent_docs.insert(doc_id.clone());
                        host.upload_tool_sidecar(
                            &chat_id,
                            zeron_doc::SidecarPayload {
                                part_id: doc_id,
                                output: Some(json),
                                diff: None,
                            },
                        );
                    }
                    pending_frozen_subagents.push(PendingSubagentFreeze {
                        parent_tool_use_id: parent_tool_use_id.clone(),
                        sink,
                        status,
                    });
                } else {
                    let doc_id = sink.doc_id.clone();
                    if let Some(json) = sink.finish(&device_id, status, false)
                        && let Some(host) = inner.doc_host()
                    {
                        frozen_subagent_docs.insert(doc_id.clone());
                        host.upload_tool_sidecar(
                            &chat_id,
                            zeron_doc::SidecarPayload {
                                part_id: doc_id,
                                output: Some(json),
                                diff: None,
                            },
                        );
                    }
                }
            }
            continue;
        }

        inner.touch_session(&chat_id);
        last_stream_activity = tokio::time::Instant::now();
        if let AgentEvent::InputRequested { request_id, .. } = &event {
            let input_state = lock(&inner.runs).get(&chat_id).map(|h| {
                let st = lock(&h.turn_state);
                let entry_gen = lock(&h.pending_inputs).get(request_id).map(|e| e.turn_gen);
                (st.generation, entry_gen, h.turn.generation_scoped_stop())
            });
            match input_state {
                Some((cur_gen, Some(entry_gen), true))
                    if entry_gen > cur_gen
                        || (awaiting_promoted_steered && entry_gen == cur_gen) =>
                {
                    deferred_future_inputs.push_back((entry_gen, event));
                    continue;
                }
                Some((_, Some(_), _)) => {}
                _ => {
                    tracing::warn!(
                        chat = %chat_id,
                        request = %request_id,
                        "dropping harness-emitted InputRequested (unknown id; \
                         the engine input bridge owns this lifecycle)"
                    );
                    continue;
                }
            }
        }
        if let AgentEvent::PlanUsage {
            windows,
            plan_label,
        } = &event
        {
            let credential = lock(&inner.runs)
                .get(&chat_id)
                .and_then(|h| h.credential.clone());
            if let Some(credential) = credential {
                inner
                    .registry
                    .record_plan_usage(harness_id, &credential, windows.clone(), plan_label.clone())
                    .await;
            }
            continue;
        }
        if let AgentEvent::ContextUsage { tokens, window } = &event {
            if let Err(err) = doc_ref.update_context_usage(*tokens, *window) {
                tracing::warn!(%chat_id, error = %err, "context usage write failed");
            }
            continue;
        }
        let turn_was_active = idle_since.is_none();
        const RESUME_GATE: std::time::Duration = std::time::Duration::from_secs(1);
        if idle_since.is_some() {
            let self_continued = idle_since
                .is_some_and(|parked_at| parked_at.elapsed() >= RESUME_GATE)
                && (matches!(
                    &event,
                    AgentEvent::TextDelta { text } if !text.is_empty()
                ) || matches!(
                    &event,
                    AgentEvent::ToolCall { id, .. }
                        if id == zeron_proto::LIVE_PLAN_TOOL_ID || !seen_tools.contains(id)
                ));
            if self_continued {
                tracing::info!(
                    chat = %chat_id,
                    "parked session resumed by self-continued agent output"
                );
                idle_since = None;
                wait = None;
                self_continued_turn = true;
                entry_id = new_id();
                segment_started = now_ms();
                if let Some(turn_state) = lock(&inner.runs)
                    .get(&chat_id)
                    .filter(|h| h.run_id == run_id)
                    .map(|h| h.turn_state.clone())
                {
                    let new_gen = {
                        let mut st = lock(&turn_state);
                        if !st.active {
                            st.generation += 1;
                            st.active = true;
                        }
                        st.generation
                    };
                    release_deferred_inputs(
                        &mut deferred_future_inputs,
                        &mut prepared_events,
                        new_gen,
                    );
                }
                inner.set_status(&chat_id, SessionStatus::Working, true);
            } else {
                match &event {
                    AgentEvent::SessionStarted { .. }
                        if resume_state.idle && !saw_session_started => {}
                    AgentEvent::Steered { .. } => {
                        idle_since = None;
                        wait = None;
                        if let Some(turn_state) = lock(&inner.runs)
                            .get(&chat_id)
                            .filter(|h| h.run_id == run_id)
                            .map(|h| h.turn_state.clone())
                        {
                            let mut st = lock(&turn_state);
                            if !st.active {
                                st.generation += 1;
                                st.active = true;
                            }
                        }
                        inner.set_status(&chat_id, SessionStatus::Working, true);
                    }
                    AgentEvent::Done { .. } => {
                        idle_since = None;
                        if let Some(parked) = wait.take() {
                            inner.set_waiting(&chat_id, None);
                            inner.set_status_with_completion(
                                &chat_id,
                                SessionStatus::Idle,
                                false,
                                parked.completed_turn,
                                parked.outcome,
                            );
                        }
                    }
                    AgentEvent::InputRequested { request_id, .. } => {
                        let resolver = lock(&inner.runs)
                            .get(&chat_id)
                            .and_then(|h| lock(&h.pending_inputs).remove(request_id));
                        if let Some(entry) = resolver {
                            let _ = entry.tx.send(Vec::new());
                        }
                        tracing::debug!(chat = %chat_id, "parked session: post-turn input request auto-declined");
                        continue;
                    }
                    AgentEvent::InputResolved { .. } => continue,
                    AgentEvent::ToolCall { id, .. } | AgentEvent::ToolResult { id, .. }
                        if id != zeron_proto::LIVE_PLAN_TOOL_ID
                            && prior_open.contains_tool(id) => {}
                    _ => continue,
                }
            }
        }
        if matches!(&event, AgentEvent::ReasoningDelta { text } if text.is_empty()) {
            continue;
        }

        let in_segment = |folded: &[MessagePart], id: &str| {
            folded
                .iter()
                .any(|p| matches!(p, MessagePart::Tool { id: pid, .. } if pid == id))
        };
        match &event {
            AgentEvent::ToolCall { id, .. } if id == zeron_proto::LIVE_PLAN_TOOL_ID => {}
            AgentEvent::ToolResult { id, .. } if id == zeron_proto::LIVE_PLAN_TOOL_ID => {}
            AgentEvent::ToolCall { id, .. } | AgentEvent::ToolResult { id, .. }
                if !in_segment(&folded, id) && prior_open.contains_tool(id) =>
            {
                let seg = prior_open
                    .segment_for_tool_mut(id)
                    .expect("tool registered in prior_open");
                let event_exec_key = exec_correlator.key_for_event(&chat_id, &event);
                fold_event_into_parts(&mut seg.folded, &event);
                if let Some(ref key) = event_exec_key {
                    stamp_execution_key(&mut seg.folded, id, key);
                }
                let dispatches = inner.take_auth_tool_dispatches(&chat_id, active_grant_id);
                let mut sub_folds: Vec<(&str, &mut Vec<MessagePart>, &mut bool)> = subagents
                    .values_mut()
                    .map(|s| (s.doc_id.as_str(), &mut s.folded, &mut s.dirty))
                    .chain(
                        pending_frozen_subagents
                            .iter_mut()
                            .map(|p| (p.sink.doc_id.as_str(), &mut p.sink.folded, &mut p.sink.dirty)),
                    )
                    .collect();
                let closed_exec_key = match &event {
                    AgentEvent::ToolResult { id, .. }
                        if exec_correlator.is_open_exec(&chat_id, id) =>
                    {
                        event_exec_key
                            .as_deref()
                            .map(str::to_owned)
                            .or_else(|| exec_correlator.key_for_exec(&chat_id, id))
                    }
                    _ => None,
                };
                let obs = if let Some(ref key) = closed_exec_key {
                    let obs = exec_correlator.on_exec_close(
                        &chat_id,
                        id,
                        key,
                        cli_grant_active,
                        dispatches,
                        &mut seg.folded,
                        &mut sub_folds,
                        &inner.journal,
                        &chat_id,
                    );
                    exec_correlator.commit_closed_parent_exec(&chat_id, key);
                    obs
                } else {
                    exec_correlator.observe_dispatches(
                        dispatches,
                        &mut seg.folded,
                        &mut sub_folds,
                        &inner.journal,
                        &chat_id,
                    )
                };
                exec_correlator.redact_suppressed_parts(&chat_id, &mut seg.folded);
                if exec_correlator.redact_suppressed_parts(&chat_id, &mut folded) && !dirty {
                    dirty = true;
                    flush_at = next_commit(last_flush);
                }
                let live_event = redact_carried_over_live_event(
                    &event,
                    &seg.folded,
                    id,
                    seg.withhold_unresolved_execs,
                    &exec_correlator,
                    closed_exec_key.as_deref().or(event_exec_key.as_deref()),
                );
                inner.publish_with_execution_key(&chat_id, &live_event, event_exec_key.as_deref());
                redact_committed_docs(
                    &inner,
                    &chat_id,
                    doc_ref,
                    &frozen_subagent_docs,
                    &obs.redact_committed,
                );
                flush_dirty_pending_subagents(
                    &mut pending_frozen_subagents,
                    &inner,
                    &chat_id,
                    &device_id,
                    &frozen_subagent_docs,
                );
                let rendered =
                    render_parts_with_policy(&seg.folded, seg.withhold_unresolved_execs);
                if let Err(err) = SegmentWriter::resume(
                    doc_ref,
                    seg.entry_index,
                    std::mem::take(&mut seg.written),
                )
                .sync(&rendered)
                {
                    tracing::warn!(
                        chat = %chat_id,
                        error = %err,
                        "prior segment background tool sync failed"
                    );
                }
                seg.written = rendered.clone();
                let mut updated_withheld = false;
                for withheld in &mut withheld_parent_segments {
                    if withheld.entry_index == seg.entry_index {
                        withheld.folded = seg.folded.clone();
                        withheld.written = rendered.clone();
                        updated_withheld = true;
                    }
                }
                if !updated_withheld
                    && seg.withhold_unresolved_execs
                    && parts_have_unresolved_execs(&seg.folded)
                {
                    withheld_parent_segments.push(WithheldSegment {
                        entry_index: seg.entry_index,
                        written: rendered,
                        folded: seg.folded.clone(),
                    });
                }
                if matches!(&event, AgentEvent::ToolResult { .. }) {
                    prior_open.finish_tool(id);
                    closed_tools.insert(id.clone());
                    if open_tools.remove(id) {
                        publish_open(&open_tools);
                    }
                    inner.update_open_tools_wait_state(&chat_id, open_tools.len());
                }
                continue;
            }
            AgentEvent::ToolCall { id, .. } => {
                if !in_segment(&folded, id) && seen_tools.contains(id) {
                    continue;
                }
                seen_tools.insert(id.clone());
                foreign_subagents.remove(id);
            }
            AgentEvent::ToolResult { id, .. }
                if !in_segment(&folded, id) && seen_tools.contains(id) =>
            {
                continue;
            }
            _ => {}
        }
        match &event {
            AgentEvent::ToolCall { id, .. }
                if id != zeron_proto::LIVE_PLAN_TOOL_ID && !closed_tools.contains(id) =>
            {
                if open_tools.insert(id.clone()) {
                    publish_open(&open_tools);
                }
            }
            AgentEvent::ToolResult { id, .. } => {
                closed_tools.insert(id.clone());
                if open_tools.remove(id) {
                    publish_open(&open_tools);
                }
            }
            _ => {}
        }
        inner.update_open_tools_wait_state(&chat_id, open_tools.len());

        if resume_state.resume_injected
            && !resume_state.idle
            && !resume_state.startup_retry
            && !saw_session_started
            && folded.is_empty()
            && !interrupted
            && matches!(
                &event,
                AgentEvent::Done {
                    status: DoneStatus::Errored,
                    ..
                }
            )
            && let Some(retry) = retry_request.take()
        {
            let rejected = matches!(
                &event,
                AgentEvent::Done { error: Some(error), .. } if resume_rejected(error)
            );
            if rejected {
                tracing::warn!(
                    chat = %chat_id,
                    "provider no longer has the resumed session; retrying once in a fresh one"
                );
                inner.reject_resume(&chat_id, resumed_session.as_deref(), harness_id, &run_cwd);
            } else {
                tracing::warn!(
                    chat = %chat_id,
                    "run died before session start; retrying once (resume kept)"
                );
                if let Some(revival) = resume_state.revival.clone() {
                    lock(&inner.revivals).insert(chat_id.clone(), revival);
                }
            }
            inner.remove_run(&chat_id, &run_id);
            let engine = SessionsEngine {
                inner: inner.clone(),
            };
            let chat = chat_id.clone();
            let message_id = resume_state.user_message_id.clone();
            let stops_seen = resume_state.stops_seen;
            tokio::spawn(async move {
                if let Err(err) = engine
                    .dispatch_with(
                        &chat,
                        harness_id,
                        retry,
                        Some(message_id),
                        true,
                        0,
                        Some(stops_seen),
                    )
                    .await
                {
                    tracing::error!(chat = %chat, error = %err, "startup-crash retry dispatch failed");
                    engine
                        .inner
                        .set_status(&chat, SessionStatus::Errored, false);
                }
            });
            return;
        }

        let event = match event {
            AgentEvent::Done {
                status: status @ (DoneStatus::Interrupted | DoneStatus::Errored),
                result,
                error,
                session_id,
            } if interrupted && turn_was_active && inner.mark_shutdown_cut(&chat_id, &run_id) => {
                if let Some(error) = error.filter(|_| status == DoneStatus::Errored) {
                    tracing::info!(chat = %chat_id, %error, "a turn the shutdown cut off ended with an error");
                }
                AgentEvent::Done {
                    status: DoneStatus::Interrupted,
                    result,
                    error: Some(SHUTDOWN_NOTE.into()),
                    session_id,
                }
            }
            event => event,
        };

        if let AgentEvent::Steered {
            next_assistant_message_id,
            ..
        } = &event
        {
            inner.publish(&chat_id, &event);
            self_continued_turn = false;
            {
                let final_dispatches = inner.take_auth_tool_dispatches(&chat_id, active_grant_id);
                let mut sub_folds: Vec<(&str, &mut Vec<MessagePart>, &mut bool)> = subagents
                    .values_mut()
                    .map(|s| (s.doc_id.as_str(), &mut s.folded, &mut s.dirty))
                    .chain(
                        pending_frozen_subagents
                            .iter_mut()
                            .map(|p| (p.sink.doc_id.as_str(), &mut p.sink.folded, &mut p.sink.dirty)),
                    )
                    .collect();
                let obs = exec_correlator.observe_dispatches(
                    final_dispatches,
                    &mut folded,
                    &mut sub_folds,
                    &inner.journal,
                    &chat_id,
                );
                redact_committed_docs(
                    &inner,
                    &chat_id,
                    doc_ref,
                    &frozen_subagent_docs,
                    &obs.redact_committed,
                );
                flush_dirty_pending_subagents(
                    &mut pending_frozen_subagents,
                    &inner,
                    &chat_id,
                    &device_id,
                    &frozen_subagent_docs,
                );
            }
            match finish_segment_returning_state(
                doc_ref,
                writer.take(),
                &entry_id,
                &device_id,
                segment_started,
                &folded,
                MessageStatus::Complete,
                cli_grant_active,
            ) {
                Ok((state, withheld)) => {
                    if let Some(withheld) = withheld {
                        withheld_parent_segments.push(withheld);
                    }
                    if let Some((entry_index, written)) = state {
                        let open_in_seg: Vec<String> = folded
                            .iter()
                            .filter_map(|p| match p {
                                MessagePart::Tool { id, .. } if open_tools.contains(id) => {
                                    Some(id.clone())
                                }
                                _ => None,
                            })
                            .collect();
                        if !open_in_seg.is_empty() {
                            prior_open.register(
                                open_in_seg,
                                PriorOpenSegment {
                                    entry_index,
                                    written,
                                    folded: folded.clone(),
                                    withhold_unresolved_execs: cli_grant_active,
                                },
                            );
                        }
                    }
                }
                Err(err) => {
                    tracing::warn!(chat = %chat_id, error = %err, "segment finish failed");
                }
            }
            inner.note_message(&chat_id, &folded_text(&folded));
            exec_correlator.finalize_turn_keeping_open(
                &inner.journal,
                &chat_id,
                cli_grant_active,
                &prior_open.tools,
            );
            folded.clear();
            dirty = false;
            entry_id = next_assistant_message_id.clone().unwrap_or_else(new_id);
            segment_started = now_ms();
            inner.set_status(&chat_id, SessionStatus::Working, true);
            awaiting_promoted_steered = false;
            let (confirmed, cur_gen) = lock(&inner.runs)
                .get(&chat_id)
                .filter(|h| h.run_id == run_id)
                .map(|h| {
                    let cur_gen = lock(&h.turn_state).generation;
                    let confirmed = lock(&h.routed_steers).entries.pop_front();
                    (confirmed, Some(cur_gen))
                })
                .unwrap_or((None, None));
            if let Some(cur_gen) = cur_gen {
                release_deferred_inputs(
                    &mut deferred_future_inputs,
                    &mut prepared_events,
                    cur_gen,
                );
            }
            if confirmed.is_some_and(|steer| steer.fork_history)
                && let Some(session) = lock(&inner.harness_sessions)
                    .get(&chat_id)
                    .map(|known| known.session_id.clone())
                    .filter(|id| !id.is_empty())
            {
                let _ = doc.set_fork_history_session(&session);
            }
            continue;
        }

        if awaiting_promoted_steered
            && matches!(
                &event,
                AgentEvent::TextDelta { .. }
                    | AgentEvent::ReasoningDelta { .. }
                    | AgentEvent::ToolCall { .. }
            )
        {
            awaiting_promoted_steered = false;
            if let Some(cur_gen) = lock(&inner.runs)
                .get(&chat_id)
                .filter(|h| h.run_id == run_id)
                .map(|h| lock(&h.turn_state).generation)
            {
                release_deferred_inputs(
                    &mut deferred_future_inputs,
                    &mut prepared_events,
                    cur_gen,
                );
            }
        }

        match &event {
            AgentEvent::SessionStarted {
                session_id, cwd, ..
            } => {
                saw_session_started = true;
                inner.remember_harness_session(&chat_id, session_id, cwd, harness_id);
                note_fork_history_session(&doc, carried_history, session_id);
                if !resume_state.idle {
                    Inner::note_provider_session(
                        &doc,
                        harness_id,
                        session_id,
                        cwd,
                        Some(&resume_state.user_message_id),
                    );
                }
                run_session = Some((session_id.clone(), cwd.clone()));
            }
            AgentEvent::Done {
                session_id: Some(session_id),
                ..
            } => {
                inner.remember_harness_session(&chat_id, session_id, &run_cwd, harness_id);
                note_fork_history_session(&doc, carried_history, session_id);
                let cwd = run_session
                    .take()
                    .filter(|(started, _)| started == session_id)
                    .map_or_else(|| run_cwd.clone(), |(_, cwd)| cwd);
                run_session = Some((session_id.clone(), cwd));
            }
            AgentEvent::InputRequested { .. } => {
                inner.set_status(&chat_id, SessionStatus::AwaitingInput, false);
            }
            AgentEvent::InputResolved { .. } => {
                inner.set_status(&chat_id, SessionStatus::Working, false);
            }
            _ => {}
        }

        let event_exec_key = exec_correlator.key_for_event(&chat_id, &event);
        inner.publish_with_execution_key(&chat_id, &event, event_exec_key.as_deref());

        let skip_fold = matches!(&event, AgentEvent::SessionStarted { .. }) && !folded.is_empty();
        if !skip_fold {
            fold_event_into_parts(&mut folded, &event);
            if let Some(ref key) = event_exec_key
                && let AgentEvent::ToolCall { id, .. } | AgentEvent::ToolResult { id, .. } = &event
            {
                stamp_execution_key(&mut folded, id, key);
            }
            let dispatches = inner.take_auth_tool_dispatches(&chat_id, active_grant_id);
            let mut sub_folds: Vec<(&str, &mut Vec<MessagePart>, &mut bool)> = subagents
                .values_mut()
                .map(|s| (s.doc_id.as_str(), &mut s.folded, &mut s.dirty))
                .chain(
                    pending_frozen_subagents
                        .iter_mut()
                        .map(|p| (p.sink.doc_id.as_str(), &mut p.sink.folded, &mut p.sink.dirty)),
                )
                .collect();
            let obs = match &event {
                AgentEvent::ToolCall {
                    id,
                    call: zeron_proto::ToolCall::Exec { command },
                } if id != zeron_proto::LIVE_PLAN_TOOL_ID
                    && !exec_correlator.is_open_exec(&chat_id, id) =>
                {
                    if let Some(ref key) = event_exec_key {
                        exec_correlator.on_exec_open(
                            &chat_id,
                            id,
                            key,
                            command,
                            dispatches,
                            &mut folded,
                            &mut sub_folds,
                            &inner.journal,
                            &chat_id,
                        )
                    } else {
                        exec_correlator.observe_dispatches(
                            dispatches,
                            &mut folded,
                            &mut sub_folds,
                            &inner.journal,
                            &chat_id,
                        )
                    }
                }
                AgentEvent::ToolResult { id, .. } if exec_correlator.is_open_exec(&chat_id, id) => {
                    if let Some(key) = event_exec_key
                        .as_deref()
                        .map(str::to_owned)
                        .or_else(|| exec_correlator.key_for_exec(&chat_id, id))
                    {
                        exec_correlator.on_exec_close(
                            &chat_id,
                            id,
                            &key,
                            cli_grant_active,
                            dispatches,
                            &mut folded,
                            &mut sub_folds,
                            &inner.journal,
                            &chat_id,
                        )
                    } else {
                        exec_correlator.observe_dispatches(
                            dispatches,
                            &mut folded,
                            &mut sub_folds,
                            &inner.journal,
                            &chat_id,
                        )
                    }
                }
                _ => exec_correlator.observe_dispatches(
                    dispatches,
                    &mut folded,
                    &mut sub_folds,
                    &inner.journal,
                    &chat_id,
                ),
            };
            redact_committed_docs(
                &inner,
                &chat_id,
                doc_ref,
                &frozen_subagent_docs,
                &obs.redact_committed,
            );
            flush_dirty_pending_subagents(
                &mut pending_frozen_subagents,
                &inner,
                &chat_id,
                &device_id,
                &frozen_subagent_docs,
            );
            if obs.mutated_current && !dirty {
                dirty = true;
                flush_at = next_commit(last_flush);
            }
        }

        if let AgentEvent::Done { status, .. } = &event {
            let pending_pair = lock(&inner.runs)
                .get(&chat_id)
                .filter(|h| h.run_id == run_id)
                .map(|h| (h.pending_inputs.clone(), h.turn_state.clone()));
            if let Some((pending, turn_state)) = pending_pair {
                let done_gen = lock(&turn_state).generation;
                for tx in drain_pending_inputs_up_to(&pending, done_gen) {
                    let _ = tx.send(Vec::new());
                }
            }
            let message_status = match status {
                DoneStatus::Interrupted => MessageStatus::Aborted,
                DoneStatus::Completed | DoneStatus::Errored => MessageStatus::Complete,
            };
            for part in folded.iter_mut() {
                if let MessagePart::Input {
                    resolved, answers, ..
                } = part
                {
                    if !*resolved {
                        *answers = Some(Vec::new());
                    }
                    *resolved = true;
                }
            }
            {
                let final_dispatches = inner.take_auth_tool_dispatches(&chat_id, active_grant_id);
                let mut sub_folds: Vec<(&str, &mut Vec<MessagePart>, &mut bool)> = subagents
                    .values_mut()
                    .map(|s| (s.doc_id.as_str(), &mut s.folded, &mut s.dirty))
                    .chain(
                        pending_frozen_subagents
                            .iter_mut()
                            .map(|p| (p.sink.doc_id.as_str(), &mut p.sink.folded, &mut p.sink.dirty)),
                    )
                    .collect();
                let obs = exec_correlator.observe_dispatches(
                    final_dispatches,
                    &mut folded,
                    &mut sub_folds,
                    &inner.journal,
                    &chat_id,
                );
                redact_committed_docs(
                    &inner,
                    &chat_id,
                    doc_ref,
                    &frozen_subagent_docs,
                    &obs.redact_committed,
                );
                flush_dirty_pending_subagents(
                    &mut pending_frozen_subagents,
                    &inner,
                    &chat_id,
                    &device_id,
                    &frozen_subagent_docs,
                );
            }
            let stopped_in_place =
                *status == DoneStatus::Interrupted && stops_turn_in_place && !interrupted;
            let stays_alive = (*status == DoneStatus::Completed || stopped_in_place)
                && steerable
                && !interrupted
                && !inner.registry.update_pending(harness_id);
            let nothing_streamed = writer.is_none() && folded.is_empty();
            if !nothing_streamed {
                match finish_segment_returning_state(
                    doc_ref,
                    writer.take(),
                    &entry_id,
                    &device_id,
                    segment_started,
                    &folded,
                    message_status,
                    cli_grant_active,
                ) {
                    Ok((state, withheld)) => {
                        if let Some(withheld) = withheld {
                            withheld_parent_segments.push(withheld);
                        }
                        if stays_alive
                            && let Some((entry_index, written)) = state
                        {
                            let open_in_seg: Vec<String> = folded
                                .iter()
                                .filter_map(|p| match p {
                                    MessagePart::Tool { id, .. } if open_tools.contains(id) => {
                                        Some(id.clone())
                                    }
                                    _ => None,
                                })
                                .collect();
                            if !open_in_seg.is_empty() {
                                prior_open.register(
                                    open_in_seg,
                                    PriorOpenSegment {
                                        entry_index,
                                        written,
                                        folded: folded.clone(),
                                        withhold_unresolved_execs: cli_grant_active,
                                    },
                                );
                            }
                        }
                    }
                    Err(err) => {
                        tracing::warn!(chat = %chat_id, error = %err, "final segment finish failed");
                    }
                }
                inner.note_message(&chat_id, &folded_text(&folded));
            }
            if !open_tools.is_empty() {
                open_tools.clear();
                publish_open(&open_tools);
            }
            inner.update_open_tools_wait_state(&chat_id, 0);
            if stays_alive {
                exec_correlator.finalize_turn_keeping_open(
                    &inner.journal,
                    &chat_id,
                    cli_grant_active,
                    &prior_open.tools,
                );
            } else {
                closed_tools.clear();
                prior_open.clear();
                exec_correlator.finalize_turn(&inner.journal, &chat_id, cli_grant_active);
            }
            if let Some((session_id, cwd)) = &run_session {
                Inner::note_provider_session(&doc, harness_id, session_id, cwd, None);
            }
            if *status == DoneStatus::Completed {
                inner.journal.clear_resume_attempts(&chat_id);
            }
            if *status == DoneStatus::Completed
                && let Some(titles) = inner.titles.get()
            {
                titles.maybe_generate(&chat_id, harness_id, &user_prompt, &run_cwd);
            }
            let scoped_stop = lock(&inner.runs)
                .get(&chat_id)
                .filter(|h| h.run_id == run_id)
                .is_some_and(|h| h.turn.generation_scoped_stop());
            let pending_steer = if let Some((ledger, turn_state, redeliver)) = lock(&inner.runs)
                .get(&chat_id)
                .filter(|h| h.run_id == run_id)
                .map(|h| (h.routed_steers.clone(), h.turn_state.clone(), h.redeliver.clone()))
            {
                let mut st = lock(&turn_state);
                let mut pending = lock(&ledger);
                let done_gen = st.generation;
                let user_stopped = st.stop_requested_gen == Some(done_gen);
                if user_stopped {
                    st.stop_requested_gen = None;
                }
                let redeliver_this = st.redeliver_on_stop_gen == Some(done_gen);
                if redeliver_this {
                    st.redeliver_on_stop_gen = None;
                }
                if stopped_in_place && !scoped_stop {
                    let cancelled: Vec<RoutedSteer> = pending.entries.drain(..).collect();
                    if redeliver_this {
                        lock(&redeliver).extend(cancelled);
                    }
                } else if stopped_in_place {
                    if redeliver_this {
                        let mut keep = std::collections::VecDeque::new();
                        let mut cancelled = Vec::new();
                        for steer in pending.entries.drain(..) {
                            if steer.turn_gen <= done_gen {
                                cancelled.push(steer);
                            } else {
                                keep.push_back(steer);
                            }
                        }
                        pending.entries = keep;
                        lock(&redeliver).extend(cancelled);
                    } else if user_stopped {
                        pending.entries.retain(|s| s.turn_gen > done_gen);
                    }
                }
                let has_pending = !pending.entries.is_empty();
                if stays_alive && has_pending {
                    st.generation += 1;
                    st.active = true;
                    awaiting_promoted_steered = true;
                    for steer in pending.entries.iter_mut() {
                        if steer.turn_gen < st.generation {
                            steer.turn_gen = st.generation;
                        }
                    }
                } else {
                    st.active = false;
                    awaiting_promoted_steered = false;
                }
                has_pending
            } else {
                inner.has_pending_steers(&chat_id, &run_id)
            };
            let completed_turn = (*status == DoneStatus::Completed
                && !interrupted
                && turn_was_active
                && !pending_steer
                && !inner.continues_with_sent_message(&chat_id))
            .then(|| entry_id.clone());
            if stays_alive {
                folded.clear();
                dirty = false;
                entry_id = new_id();
                segment_started = now_ms();
                saw_session_started = true;
                idle_since = (!pending_steer || !scoped_stop).then(tokio::time::Instant::now);
                reap_deferred_until = None;
                self_continued_turn = false;
                let outcome = (!pending_steer && turn_was_active).then_some(*status);
                let on = waiting_on.borrow_and_update().clone();
                if completed_turn.is_some() && !on.is_empty() {
                    let since = Utc::now();
                    wait = Some(ParkedWait {
                        since,
                        completed_turn,
                        outcome,
                        grace: None,
                    });
                    inner.set_status_with_completion(&chat_id, SessionStatus::Idle, false, None, None);
                    inner.set_waiting(&chat_id, Some(zeron_proto::SessionWaiting { since, on }));
                    continue;
                }
                wait = None;
                inner.set_status_with_completion(
                    &chat_id,
                    if pending_steer {
                        SessionStatus::Working
                    } else {
                        SessionStatus::Idle
                    },
                    false,
                    completed_turn,
                    outcome,
                );
                continue;
            }
            final_completed_turn = completed_turn;
            final_outcome = turn_was_active.then_some(*status);
            break match status {
                DoneStatus::Errored => SessionStatus::Errored,
                _ => SessionStatus::Idle,
            };
        }

        if !folded.is_empty() && !dirty {
            dirty = true;
            flush_at = next_commit(last_flush);
        }
    };

    drop(_mcp_grant);
    drop(_extra_mcp_grants);

    {
        let final_dispatches = inner.take_auth_tool_dispatches(&chat_id, active_grant_id);
        if !final_dispatches.is_empty() {
            let mut sub_folds: Vec<(&str, &mut Vec<MessagePart>, &mut bool)> = subagents
                .values_mut()
                .map(|s| (s.doc_id.as_str(), &mut s.folded, &mut s.dirty))
                .chain(
                    pending_frozen_subagents
                        .iter_mut()
                        .map(|p| (p.sink.doc_id.as_str(), &mut p.sink.folded, &mut p.sink.dirty)),
                )
                .collect();
            let obs = exec_correlator.observe_dispatches(
                final_dispatches,
                &mut folded,
                &mut sub_folds,
                &inner.journal,
                &chat_id,
            );
            redact_committed_docs(
                &inner,
                &chat_id,
                doc_ref,
                &frozen_subagent_docs,
                &obs.redact_committed,
            );
        }
    }
    for mut seg in withheld_parent_segments.drain(..) {
        exec_correlator.redact_suppressed_parts(&chat_id, &mut seg.folded);
        let rendered = render_parts(&seg.folded);
        if let Err(err) =
            SegmentWriter::resume(doc_ref, seg.entry_index, seg.written).sync(&rendered)
        {
            tracing::warn!(chat = %chat_id, error = %err, "parent withheld segment reveal failed");
        }
    }
    for mut pending_sub in pending_frozen_subagents.drain(..) {
        let doc_id = pending_sub.sink.doc_id.clone();
        for seg in &mut pending_sub.sink.withheld_segments {
            exec_correlator.redact_suppressed_parts(&doc_id, &mut seg.folded);
        }
        exec_correlator.redact_suppressed_parts(&doc_id, &mut pending_sub.sink.folded);
        if let Some(json) = pending_sub.sink.finish(&device_id, pending_sub.status, false)
            && let Some(host) = inner.doc_host()
        {
            frozen_subagent_docs.insert(doc_id.clone());
            host.upload_tool_sidecar_durable(
                &chat_id,
                zeron_doc::SidecarPayload {
                    part_id: doc_id,
                    output: Some(json),
                    diff: None,
                },
            );
        }
    }
    for (parent_id, mut sink) in subagents.drain() {
        let doc_id = sink.doc_id.clone();
        for seg in &mut sink.withheld_segments {
            exec_correlator.redact_suppressed_parts(&doc_id, &mut seg.folded);
        }
        exec_correlator.redact_suppressed_parts(&doc_id, &mut sink.folded);
        let _ = doc_ref.update_subagent_chip(&parent_id, None, Some("failed"), None);
        if let Some(json) = sink.finish(&device_id, MessageStatus::Aborted, false)
            && let Some(host) = inner.doc_host()
        {
            frozen_subagent_docs.insert(doc_id.clone());
            host.upload_tool_sidecar_durable(
                &chat_id,
                zeron_doc::SidecarPayload {
                    part_id: doc_id,
                    output: Some(json),
                    diff: None,
                },
            );
        }
    }
    exec_correlator.finalize_run(&inner.journal, &chat_id);
    inner.set_running_subagents(&chat_id, 0);
    inner.set_background_tasks(&chat_id, Vec::new());
    if let Some(parked) = wait.take() {
        if !interrupted && final_completed_turn.is_none() {
            final_completed_turn = parked.completed_turn;
            final_outcome = final_outcome.or(parked.outcome);
        }
    }
    inner.set_waiting(&chat_id, None);
    lock(&inner.wait_state).remove(&chat_id);
    inner.set_blocked_on_wait(&chat_id, false);

    let orphans: Vec<RoutedSteer> = {
        let mut runs = lock(&inner.runs);
        if runs.get(&chat_id).is_some_and(|h| h.run_id == run_id)
            && let Some(h) = runs.remove(&chat_id)
        {
            let mut ledger = lock(&h.routed_steers);
            ledger.closed = true;
            std::mem::take(&mut ledger.entries).into()
        } else {
            Vec::new()
        }
    };
    inner.set_status_with_completion(
        &chat_id,
        final_status,
        false,
        final_completed_turn,
        final_outcome,
    );
    let orphans: Vec<RoutedSteer> = if inner
        .shutting_down
        .load(std::sync::atomic::Ordering::Acquire)
    {
        Vec::new()
    } else if interrupted {
        orphans.into_iter().filter(|s| s.after_stop).collect()
    } else {
        orphans
    };
    if !orphans.is_empty() {
        let engine = SessionsEngine {
            inner: inner.clone(),
        };
        let chat = chat_id.clone();
        tokio::spawn(async move {
            for steer in orphans {
                let Some(mut request) = steer
                    .request
                    .map(|request| *request)
                    .or_else(|| engine.last_request(&chat))
                else {
                    tracing::warn!(chat = %chat, "orphaned steer lost: no run config to re-dispatch");
                    break;
                };
                request.prompt = steer.prompt.clone();
                request.resume = None;
                tracing::info!(chat = %chat, "re-dispatching steer orphaned by a dying run");
                let Some(host) = engine.inner.doc_host() else {
                    tracing::warn!(chat = %chat, "orphaned steer lost: doc host unavailable");
                    break;
                };
                if let Err(err) = host
                    .dispatch_with_source_context(
                        &engine,
                        &chat,
                        harness_id,
                        request,
                        Some(steer.message_id.clone()),
                    )
                    .await
                {
                    tracing::warn!(chat = %chat, error = %err, "orphaned steer re-dispatch failed");
                    engine
                        .inner
                        .set_status(&chat, SessionStatus::Errored, false);
                    break;
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session_at(status: SessionStatus, updated_at: chrono::DateTime<Utc>) -> Session {
        Session {
            chat_id: "c".into(),
            device_id: "d".into(),
            status,
            started_at: None,
            updated_at,
            running_subagents: 0,
            background_tasks: Vec::new(),
            last_completed_turn: None,
            last_turn_outcome: None,
            terminal_activity: None,
            waiting: None,
            blocked_on_wait: false,
        }
    }

    #[test]
    fn liveness_touches_only_rows_that_expire_once_a_heartbeat_old() {
        let now = Utc::now();
        let ms = chrono::Duration::milliseconds;
        let beat = zeron_proto::view::SESSION_HEARTBEAT_MS;
        for status in [SessionStatus::Working, SessionStatus::AwaitingInput] {
            assert!(!touch_due(&session_at(status, now - ms(beat - 1)), now));
            assert!(touch_due(&session_at(status, now - ms(beat)), now));
        }
        let check = HEARTBEAT_CHECK.as_millis() as i64;
        assert!(beat + check <= 30_000);
        assert!(beat + check + 15_000 <= zeron_proto::view::SESSION_STALE_MS);

        let long_ago = now - chrono::Duration::minutes(20);
        assert!(!touch_due(&session_at(SessionStatus::Idle, long_ago), now));
        assert!(!touch_due(&session_at(SessionStatus::Errored, long_ago), now));
        let mut subagents = session_at(SessionStatus::Idle, long_ago);
        subagents.running_subagents = 1;
        assert!(touch_due(&subagents, now));
        let mut waiting = session_at(SessionStatus::Idle, long_ago);
        waiting.waiting = Some(zeron_proto::SessionWaiting {
            on: Vec::new(),
            since: long_ago,
        });
        assert!(touch_due(&waiting, now));
    }

    #[tokio::test(start_paused = true)]
    async fn the_first_change_after_a_pause_commits_at_once_and_a_stream_stays_paced() {
        let window = std::time::Duration::from_millis(STREAM_COMMIT_MS);
        let start = tokio::time::Instant::now();
        assert_eq!(next_commit(None), start, "a turn's first token");
        assert_eq!(next_commit(Some(start)), start + window, "just committed: a window on");
        tokio::time::advance(window * 3).await;
        assert_eq!(next_commit(Some(start)), tokio::time::Instant::now(), "quiet since");
        tokio::time::advance(window / 2).await;
        let recent = tokio::time::Instant::now() - window / 4;
        assert_eq!(next_commit(Some(recent)), recent + window);
    }

    #[test]
    fn cursor_recovery_converts_rich_messages_before_json_encoding() {
        let doc = zeron_doc::SessionDoc::init("cursor-rich-recovery").unwrap();
        let skill = zeron_proto::invocation::Invocation::Skill {
            name: "review \"quoted\"".into(),
            path: "/repo/quoted \"path\"/SKILL.md".into(),
            command: None,
        }
        .link();
        let previous = format!("Previous {skill}\nSecond line with \\ and \"quotes\"");
        doc.push_message(&zeron_doc::SessionMessageEntry {
            id: "u1".into(),
            role: zeron_doc::MessageRole::User,
            parts: vec![zeron_doc::MessagePart::Text {
                id: "u1-text".into(),
                text: previous.clone(),
            }],
            created_at: 0,
            device_id: "test".into(),
            status: None,
            continuation_of: None,
            duration_ms: None,
        })
        .unwrap();
        let current = format!("Current {skill}\nKeep **Markdown**");
        let delivered = super::cursor_unstarted_history(&doc, "u2", &current, false).unwrap();
        let (_, json) = delivered.split_once('\n').unwrap();
        let parsed: serde_json::Value = serde_json::from_str(json).unwrap();
        assert_eq!(
            parsed["currentUserMessage"],
            zeron_proto::invocation::harness_prompt(&current, zeron_proto::HarnessId::Cursor)
        );
        assert_eq!(
            parsed["previousUserMessages"][0],
            zeron_proto::invocation::harness_prompt(&previous, zeron_proto::HarnessId::Cursor)
        );
    }

    #[test]
    fn cursor_without_a_session_id_retains_only_preceding_user_messages() {
        let doc = zeron_doc::SessionDoc::init("cursor-unstarted").unwrap();
        for (id, role, text) in [
            (
                "u1",
                zeron_doc::MessageRole::User,
                "first interrupted request",
            ),
            ("a1", zeron_doc::MessageRole::Assistant, "partial output"),
            ("u2", zeron_doc::MessageRole::User, "current request"),
            ("u3", zeron_doc::MessageRole::User, "future pending request"),
        ] {
            doc.push_message(&zeron_doc::SessionMessageEntry {
                id: id.into(),
                role,
                parts: vec![zeron_doc::MessagePart::Text {
                    id: format!("{id}-text"),
                    text: text.into(),
                }],
                created_at: 0,
                device_id: "test".into(),
                status: None,
                continuation_of: None,
                duration_ms: None,
            })
            .unwrap();
        }
        assert_eq!(
            super::cursor_unstarted_history(&doc, "u1", "first interrupted request", false)
                .unwrap(),
            "first interrupted request"
        );
        let prompt = super::cursor_unstarted_history(&doc, "u2", "current request", false).unwrap();
        assert!(prompt.contains("first interrupted request"));
        assert!(prompt.contains("current request"));
        assert!(!prompt.contains("partial output"));
        assert!(!prompt.contains("future pending request"));
        assert!(prompt.contains("do not rerun prior tools or side effects"));
        assert_eq!(
            super::cursor_unstarted_history(&doc, "u2", "current request", true).unwrap(),
            "current request",
            "content from the preceding turn is already in the native session"
        );
        assert!(
            super::cursor_unstarted_history(&doc, "u3", "future pending request", true)
                .unwrap()
                .contains("current request"),
            "an unacknowledged prompt after an older checkpoint must survive"
        );
        assert_eq!(doc.read_entries().unwrap().len(), 4);
    }

    use zeron_proto::{HarnessId, RunRequest, SandboxLevel};

    #[tokio::test]
    async fn generated_image_failure_is_sanitized_even_inside_subagents() {
        use super::*;
        let dir = tempfile::tempdir().unwrap();
        let sessions = SessionsEngine::new(
            "host".into(),
            Arc::new(RunJournal::open(dir.path().join("journals")).unwrap()),
            Arc::new(HarnessRegistry::new()),
        );
        let source = "/outside/private/source.png";
        let event = AgentEvent::Subagent {
            parent_tool_use_id: "child".into(),
            event: Box::new(AgentEvent::GeneratedImage {
                id: "i:image".into(),
                path: source.into(),
                name: "secret".into(),
                mime_type: "bad".into(),
            }),
        };
        let events = sessions
            .inner
            .prepare_generated_image("chat", event, &mut std::collections::HashSet::new())
            .await;
        assert_eq!(events.len(), 2);
        let mut parts = vec![];
        fold_event_into_parts(
            &mut parts,
            &AgentEvent::ToolCall {
                id: "i".into(),
                call: zeron_proto::ToolCall::Unknown {
                    name: "Generate image".into(),
                    input: None,
                },
            },
        );
        for event in &events {
            sessions.inner.publish("chat", event);
            let AgentEvent::Subagent {
                parent_tool_use_id,
                event,
            } = event
            else {
                panic!("lost owner")
            };
            assert_eq!(parent_tool_use_id, "child");
            fold_event_into_parts(&mut parts, event);
        }
        assert!(matches!(
            parts[0],
            MessagePart::Tool {
                is_error: true,
                resolved: true,
                ..
            }
        ));
        assert!(matches!(parts[1], MessagePart::Error { .. }));
        let journal =
            serde_json::to_string(&sessions.inner.journal.replay("chat", 0).unwrap()).unwrap();
        assert!(!journal.contains(source));
        assert!(!journal.contains("secret"));
    }

    #[test]
    fn a_chats_tool_pictures_are_one_file_each_under_its_prefix() {
        let png = b"\x89PNG one";
        let id = super::tool_image_id("chat-a", png);
        assert_eq!(id, super::tool_image_id("chat-a", png));
        assert_ne!(id, super::tool_image_id("chat-a", b"\x89PNG two"));
        assert_ne!(id, super::tool_image_id("chat-b", png));
        let prefix = &id[..id.rfind('-').unwrap() + 1];
        assert!(super::tool_image_id("chat-a", b"\x89PNG two").starts_with(prefix));
        assert!(!super::tool_image_id("chat-b", png).starts_with(prefix));
        assert!(
            id.bytes()
                .all(|b| b.is_ascii_hexdigit() || b == b'-' || b.is_ascii_lowercase()),
            "{id}"
        );
    }

    #[tokio::test]
    async fn tool_result_images_are_stored_inside_uploads() {
        use base64::Engine as _;
        let dir = tempfile::tempdir().unwrap();
        let uploads_dir = dir.path().join("uploads");
        std::fs::create_dir_all(&uploads_dir).unwrap();
        let sessions = SessionsEngine::new(
            "host".into(),
            Arc::new(RunJournal::open(dir.path().join("journals")).unwrap()),
            Arc::new(HarnessRegistry::new()),
        );
        let uploads = crate::uploads::Uploads::from_root(&uploads_dir);
        sessions.set_generated_images(uploads.clone(), dir.path().join("generated"));
        let png_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";
        let payload = || AgentEvent::Subagent {
            parent_tool_use_id: "child".into(),
            event: Box::new(AgentEvent::ToolResult {
                exit_code: None,
                id: "tool-1".into(),
                is_error: false,
                output: None,
                diff: None,
                preview_paths: Vec::new(),
                image_payloads: vec![zeron_proto::ToolResultImage {
                    name: "1.png".into(),
                    data_base64: png_b64.into(),
                }],
            }),
        };
        let events = sessions
            .inner
            .prepare_generated_image("chat", payload(), &mut std::collections::HashSet::new())
            .await;
        assert_eq!(events.len(), 1);
        let AgentEvent::Subagent {
            parent_tool_use_id,
            event,
        } = &events[0]
        else {
            panic!("lost owner");
        };
        assert_eq!(parent_tool_use_id, "child");
        let AgentEvent::ToolResult {
            preview_paths,
            image_payloads,
            is_error,
            ..
        } = event.as_ref()
        else {
            panic!("expected a tool result");
        };
        assert!(!*is_error);
        assert!(image_payloads.is_empty());
        assert_eq!(preview_paths.len(), 1);
        assert!(
            std::path::Path::new(&preview_paths[0]).starts_with(&uploads_dir),
            "{}",
            preview_paths[0]
        );
        let chunk = uploads.read_chunk(&preview_paths[0], 0, &[]).unwrap();
        assert!(chunk.done);
        assert_eq!(
            base64::engine::general_purpose::STANDARD
                .decode(chunk.data)
                .unwrap(),
            base64::engine::general_purpose::STANDARD
                .decode(png_b64)
                .unwrap()
        );
        let again = sessions
            .inner
            .prepare_generated_image("chat", payload(), &mut std::collections::HashSet::new())
            .await;
        let AgentEvent::Subagent {
            event: again_event, ..
        } = &again[0]
        else {
            panic!("lost owner");
        };
        let AgentEvent::ToolResult {
            preview_paths: again_paths,
            ..
        } = again_event.as_ref()
        else {
            panic!("expected a tool result");
        };
        assert_eq!(again_paths, preview_paths);
        sessions.inner.publish("chat", &events[0]);
        let journal =
            serde_json::to_string(&sessions.inner.journal.replay("chat", 0).unwrap()).unwrap();
        assert!(!journal.contains(png_b64));
        let stored = serde_json::to_string(&preview_paths[0]).unwrap();
        assert!(journal.contains(stored.trim_matches('"')), "{journal}");

        let bad = AgentEvent::ToolResult {
            exit_code: None,
            id: "tool-2".into(),
            is_error: false,
            output: None,
            diff: None,
            preview_paths: Vec::new(),
            image_payloads: vec![zeron_proto::ToolResultImage {
                name: "note.txt".into(),
                data_base64: base64::engine::general_purpose::STANDARD
                    .encode(b"not an image")
                    .into(),
            }],
        };
        let rejected = sessions
            .inner
            .prepare_generated_image("chat", bad, &mut std::collections::HashSet::new())
            .await;
        assert!(matches!(
            &rejected[..],
            [AgentEvent::ToolResult {
                preview_paths,
                image_payloads,
                is_error: false,
                ..
            }] if preview_paths.is_empty() && image_payloads.is_empty()
        ));

        for payloads in [
            Vec::new(),
            vec![zeron_proto::ToolResultImage {
                name: "1.png".into(),
                data_base64: png_b64.into(),
            }],
        ] {
            let stored_any = !payloads.is_empty();
            let named = AgentEvent::ToolResult {
                exit_code: None,
                id: "tool-3".into(),
                is_error: false,
                output: None,
                diff: None,
                preview_paths: vec!["/dev/zero".into(), "/etc/hosts".into()],
                image_payloads: payloads,
            };
            let out = sessions
                .inner
                .prepare_generated_image("chat", named, &mut std::collections::HashSet::new())
                .await;
            let [AgentEvent::ToolResult { preview_paths, .. }] = &out[..] else {
                panic!("expected one tool result, got {out:?}");
            };
            assert!(
                preview_paths
                    .iter()
                    .all(|path| std::path::Path::new(path).starts_with(&uploads_dir)),
                "{preview_paths:?}"
            );
            assert_eq!(
                preview_paths.len(),
                usize::from(stored_any),
                "{preview_paths:?}"
            );
        }

        let bare = SessionsEngine::new(
            "host".into(),
            Arc::new(RunJournal::open(dir.path().join("journals-bare")).unwrap()),
            Arc::new(HarnessRegistry::new()),
        );
        let dropped = bare
            .inner
            .prepare_generated_image("chat", payload(), &mut std::collections::HashSet::new())
            .await;
        let AgentEvent::Subagent { event, .. } = &dropped[0] else {
            panic!("lost owner");
        };
        assert!(matches!(
            event.as_ref(),
            AgentEvent::ToolResult {
                preview_paths,
                image_payloads,
                ..
            } if preview_paths.is_empty() && image_payloads.is_empty()
        ));
    }

    #[tokio::test]
    async fn journal_harness_session_matches_forward_scan() {
        fn started(id: &str, cwd: &str) -> AgentEvent {
            AgentEvent::SessionStarted {
                harness: zeron_proto::HarnessId::ClaudeCode,
                model: "m".into(),
                tools: Vec::new(),
                cwd: cwd.into(),
                session_id: id.into(),
                assistant_message_id: "a".into(),
            }
        }
        fn done(id: Option<&str>) -> AgentEvent {
            AgentEvent::Done {
                status: DoneStatus::Completed,
                result: None,
                error: None,
                session_id: id.map(Into::into),
            }
        }
        fn text() -> AgentEvent {
            AgentEvent::TextDelta { text: "t".into() }
        }
        fn forward(events: Vec<(u64, AgentEvent)>) -> Option<(String, String)> {
            let mut current_cwd = String::new();
            let mut found: Option<(String, String)> = None;
            for (_, event) in events {
                match event {
                    AgentEvent::SessionStarted {
                        session_id, cwd, ..
                    } => {
                        current_cwd = cwd;
                        if !session_id.is_empty() {
                            found = Some((session_id, current_cwd.clone()));
                        }
                    }
                    AgentEvent::Done {
                        session_id: Some(session_id),
                        ..
                    } if !session_id.is_empty() => {
                        found = Some((session_id, current_cwd.clone()));
                    }
                    _ => {}
                }
            }
            found
        }

        type Case = (
            &'static str,
            Vec<AgentEvent>,
            Option<(&'static str, &'static str)>,
        );
        let cases: Vec<Case> = vec![
            ("empty", vec![], None),
            ("no-ids", vec![text(), done(None), done(Some(""))], None),
            (
                "started-only",
                vec![started("s1", "/a"), text()],
                Some(("s1", "/a")),
            ),
            (
                "done-inherits-run-cwd",
                vec![started("s1", "/a"), text(), done(Some("s2"))],
                Some(("s2", "/a")),
            ),
            (
                "done-before-any-started",
                vec![text(), done(Some("s1"))],
                Some(("s1", "")),
            ),
            (
                "empty-started-sets-cwd-for-later-done",
                vec![started("s1", "/a"), started("", "/b"), done(Some("s2"))],
                Some(("s2", "/b")),
            ),
            (
                "later-empty-started-does-not-override",
                vec![
                    started("s1", "/a"),
                    done(Some("s2")),
                    started("", "/b"),
                    text(),
                ],
                Some(("s2", "/a")),
            ),
            (
                "newest-run-wins",
                vec![
                    started("s1", "/a"),
                    done(Some("s1")),
                    started("s3", "/c"),
                    text(),
                ],
                Some(("s3", "/c")),
            ),
            (
                "empty-done-ids-ignored",
                vec![started("s1", "/a"), done(Some("")), done(None)],
                Some(("s1", "/a")),
            ),
            (
                "only-empty-started-then-done-from-older-run",
                vec![
                    started("s1", "/a"),
                    done(Some("s9")),
                    started("", "/b"),
                    done(None),
                ],
                Some(("s9", "/a")),
            ),
        ];

        let dir = tempfile::tempdir().unwrap();
        let sessions = SessionsEngine::new(
            "host".into(),
            Arc::new(RunJournal::open(dir.path().join("journals")).unwrap()),
            Arc::new(HarnessRegistry::new()),
        );
        for (chat, events, want) in cases {
            for event in &events {
                sessions.inner.journal.append(chat, event).unwrap();
            }
            let want = want.map(|(id, cwd)| (id.to_string(), cwd.to_string()));
            let replayed = sessions.inner.journal.replay(chat, 0).unwrap();
            assert_eq!(forward(replayed), want, "{chat}: reference");
            let found = sessions
                .inner
                .journal_harness_session(chat)
                .map(|(id, cwd, _)| (id, cwd));
            assert_eq!(found, want, "{chat}");
        }
        let path = dir.path().join("journals").join("started-only.jsonl");
        let mut f = std::fs::OpenOptions::new().append(true).open(path).unwrap();
        std::io::Write::write_all(&mut f, b"{\"seq\":3,\"event\":{\"type\":\"done\"").unwrap();
        assert_eq!(
            sessions.inner.journal_harness_session("started-only"),
            Some(("s1".into(), "/a".into(), Some(zeron_proto::HarnessId::ClaudeCode)))
        );
    }

    #[test]
    fn auto_is_refused_where_it_would_become_full_access() {
        use zeron_proto::AccessMode::{self, *};
        let asking = |access: AccessMode, auto_approve: bool| RunRequest {
            access,
            auto_approve,
            ..request()
        };
        assert!(auto_unavailable(&asking(Auto, false), &[FullAccess]).is_some());
        assert!(auto_unavailable(&asking(Auto, true), &[FullAccess]).is_none());
        assert!(auto_unavailable(&asking(Auto, false), &AccessMode::ALL).is_none());
        assert!(auto_unavailable(&asking(Auto, false), &AccessMode::WITH_AUTO).is_none());
        assert!(auto_unavailable(&asking(Supervised, false), &[FullAccess]).is_none());
    }

    fn request() -> RunRequest {
        RunRequest {
            mcp: None,
            prompt: "first".into(),
            harness: None,
            model: Some("grok-4.6".into()),
            reasoning: Some(zeron_proto::ReasoningLevel::High),
            model_options: serde_json::Map::new(),
            cwd: "/tmp".into(),
            sandbox: SandboxLevel::WorkspaceWrite,
            auto_approve: true,
            access: Default::default(),
            plan: false,
            code_mode: false,
            zeron_mcp_only: false,
            resume: None,
            attachments: Vec::new(),
            worktree: None,
            env: Default::default(),
            extra_mcp: Vec::new(),
            system_instructions: None,
            disable_native_subagents: false,
        }
    }

    struct IdleStartupFixture {
        idle_calls: Arc<std::sync::atomic::AtomicUsize>,
        inference_calls: Arc<std::sync::atomic::AtomicUsize>,
        fail: bool,
    }
    #[async_trait::async_trait]
    impl zeron_harness::Harness for IdleStartupFixture {
        fn id(&self) -> HarnessId {
            HarnessId::Codex
        }
        fn display_name(&self) -> &str {
            "Offline idle fixture"
        }
        fn supports_steering(&self) -> bool {
            false
        }
        fn steering_mode(&self) -> zeron_proto::SteeringMode {
            zeron_proto::SteeringMode::TurnBoundary
        }
        fn reasoning_levels(&self) -> &[zeron_proto::ReasoningLevel] {
            &[]
        }
        async fn models(&self) -> Result<Vec<zeron_proto::Model>, zeron_harness::HarnessError> {
            Ok(vec![])
        }
        async fn start_idle(
            &self,
            request: RunRequest,
            _controls: zeron_harness::RunControls,
        ) -> Result<
            futures::stream::BoxStream<'static, Result<AgentEvent, zeron_harness::HarnessError>>,
            zeron_harness::HarnessError,
        > {
            use futures::StreamExt;
            self.idle_calls
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            assert!(request.prompt.is_empty());
            assert_eq!(request.resume.as_deref(), Some("old-native-thread"));
            let event = if self.fail {
                AgentEvent::Done {
                    status: zeron_proto::DoneStatus::Errored,
                    result: None,
                    error: Some("offline startup failed".into()),
                    session_id: None,
                }
            } else {
                AgentEvent::SessionStarted {
                    harness: HarnessId::Codex,
                    model: "fixture".into(),
                    tools: vec![],
                    cwd: request.cwd,
                    session_id: "new-native-thread".into(),
                    assistant_message_id: "fixture-empty".into(),
                }
            };
            Ok(futures::stream::iter([Ok(event)])
                .chain(futures::stream::pending())
                .boxed())
        }
        async fn run(
            &self,
            _request: RunRequest,
            _controls: zeron_harness::RunControls,
        ) -> Result<
            futures::stream::BoxStream<'static, Result<AgentEvent, zeron_harness::HarnessError>>,
            zeron_harness::HarnessError,
        > {
            self.inference_calls
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Err(zeron_harness::HarnessError::Protocol(
                "fixture forbids inference".into(),
            ))
        }
    }

    async fn idle_startup_case(fail: bool) {
        use super::*;
        let temp = tempfile::tempdir().unwrap();
        let idle_calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let inference_calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let registry = crate::HarnessRegistry::new();
        registry.register(Arc::new(IdleStartupFixture {
            idle_calls: idle_calls.clone(),
            inference_calls: inference_calls.clone(),
            fail,
        }));
        let core = crate::EngineCore::assemble_with_profile(
            crate::EngineProfile::local(temp.path()).unwrap(),
            Arc::new(registry),
            HarnessId::Codex,
            None,
        )
        .unwrap();
        core.workspace
            .create_chat("idle", None, Some(&core.device_id), None, None)
            .unwrap();
        let mut request = request();
        request.prompt.clear();
        core.sessions
            .inner
            .remember_harness_session("idle", "old-native-thread", &request.cwd, HarnessId::Codex);
        core.sessions.start_idle("idle", request).await.unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
                let completed = if fail {
                    core.sessions
                        .session_status("idle")
                        .is_some_and(|s| s.status == SessionStatus::Errored)
                } else {
                    core.sessions
                        .inner
                        .resume_for("idle", "/tmp", HarnessId::Codex)
                        .as_deref()
                        == Some("new-native-thread")
                };
                if completed {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert_eq!(idle_calls.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert_eq!(inference_calls.load(std::sync::atomic::Ordering::SeqCst), 0);
        let entries = core
            .doc_host
            .open("idle")
            .unwrap()
            .doc()
            .read_entries()
            .unwrap();
        assert!(
            !entries
                .iter()
                .any(|entry| entry.role == zeron_doc::MessageRole::User)
        );
        if !fail {
            assert!(entries.is_empty());
            assert_eq!(
                core.sessions.session_status("idle").unwrap().status,
                SessionStatus::Idle
            );
            assert_eq!(
                core.workspace.chat_harness_session("idle").unwrap().session_id,
                "new-native-thread"
            );
            let events = core.sessions.inner.journal.replay("idle", 0).unwrap();
            assert!(events.iter().any(|(_, event)| matches!(event, AgentEvent::SessionStarted { session_id, .. } if session_id == "new-native-thread")));
        }
        core.sessions.shutdown().await;
    }
    #[tokio::test]
    async fn voice_idle_startup_failure_never_retries_as_inference() {
        idle_startup_case(true).await;
    }
    #[tokio::test]
    async fn voice_idle_startup_remembers_thread_without_creating_messages() {
        idle_startup_case(false).await;
    }

    #[test]
    fn live_routing_requires_the_same_runtime_configuration() {
        let initial = request();
        let config = RuntimeConfig::new(
            HarnessId::Grok,
            &initial,
            Arc::new(zeron_harness::AcpHarness::grok()),
        );

        let mut follow_up = initial.clone();
        follow_up.prompt = "second".into();
        follow_up.resume = Some("session-1".into());
        assert!(config.can_route(HarnessId::Grok, &follow_up));
        assert!(!config.can_route(HarnessId::Devin, &follow_up));

        follow_up.attachments.push("/tmp/image.png".into());
        assert!(config.can_route(HarnessId::Grok, &follow_up));

        let mut spelled = initial.clone();
        spelled
            .model_options
            .insert("fastMode".into(), serde_json::json!(true));
        let config = RuntimeConfig::new(
            HarnessId::Grok,
            &spelled,
            Arc::new(zeron_harness::AcpHarness::grok()),
        );
        follow_up
            .model_options
            .insert("fastMode".into(), serde_json::json!("true"));
        assert!(config.can_route(HarnessId::Grok, &follow_up));

        follow_up.model = Some("grok-4.5".into());
        assert!(!config.can_route(HarnessId::Grok, &follow_up));
        follow_up.model = initial.model.clone();

        follow_up.reasoning = Some(zeron_proto::ReasoningLevel::Medium);
        assert!(!config.can_route(HarnessId::Grok, &follow_up));
    }

    #[test]
    fn claude_routing_compares_what_the_cli_launches_with() {
        let claude = || -> Arc<dyn Harness> { Arc::new(zeron_harness::ClaudeHarness::new()) };
        let mut initial = request();
        initial.model = Some("claude-opus-5-5".into());
        initial
            .model_options
            .insert("fastMode".into(), serde_json::json!(false));
        let config = RuntimeConfig::new(HarnessId::ClaudeCode, &initial, claude());

        let mut follow_up = initial.clone();
        follow_up.sandbox = SandboxLevel::DangerFullAccess;
        follow_up.model_options.clear();
        follow_up.worktree = None;
        assert!(config.can_route(HarnessId::ClaudeCode, &follow_up));

        follow_up
            .model_options
            .insert("fastMode".into(), serde_json::json!("true"));
        assert!(!config.can_route(HarnessId::ClaudeCode, &follow_up));
        follow_up.model_options.clear();

        follow_up.cwd = "/elsewhere".into();
        assert!(!config.can_route(HarnessId::ClaudeCode, &follow_up));
    }

    #[test]
    fn clean_tool_ids_ride_verbatim_and_fit_id_re() {
        let id = subagent_doc_id("chat-abc123", "toolu_01EjFLnNhCiMR2PBNKcVvkT");
        assert_eq!(id, "chat-abc123--sub--toolu_01EjFLnNhCiMR2PBNKcVvkT");
        assert!(id.len() <= 128);
        assert!(
            id.chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        );
    }

    #[test]
    fn unclean_or_oversized_ids_hash_deterministically() {
        let dirty = subagent_doc_id("chat", "call/with:odd chars");
        assert!(
            dirty
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-'),
            "{dirty}"
        );
        assert_eq!(dirty, subagent_doc_id("chat", "call/with:odd chars"));
        let long_chat = "c".repeat(100);
        let long = subagent_doc_id(&long_chat, &"t".repeat(64));
        assert!(long.len() <= 128, "{}", long.len());
        assert_ne!(
            subagent_doc_id("chat", "a:b"),
            subagent_doc_id("chat", "a:c")
        );
    }

    #[tokio::test]
    async fn subagent_sink_flush_clears_dirty_when_nothing_folded() {
        use super::*;
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(zeron_sync::DocsStore::open(dir.path()).unwrap());
        let host = DocHost::new(
            store,
            crate::doc_host::DocHostConfig {
                device_id: "dev-test".into(),
                default_harness: HarnessId::Mock,
                edge: None,
            },
        );
        let handle = host.open("chat-sub-flush--sub--t1").unwrap();
        let mut sink = SubagentSink {
            doc_id: "chat-sub-flush--sub--t1".into(),
            doc: handle.writer(),
            entry_id: "entry-1".into(),
            started_at: 0,
            entry_index: None,
            written: Vec::new(),
            folded: Vec::new(),
            withheld_segments: Vec::new(),
            dirty: true,
        };
        sink.flush("dev-test", false);
        assert!(!sink.dirty);
    }

    struct FeedHarness {
        feed: Mutex<Option<mpsc::UnboundedReceiver<AgentEvent>>>,
    }

    #[async_trait::async_trait]
    impl Harness for FeedHarness {
        fn id(&self) -> HarnessId {
            HarnessId::Mock
        }
        fn display_name(&self) -> &str {
            "Feed"
        }
        fn supports_steering(&self) -> bool {
            true
        }
        fn steering_mode(&self) -> zeron_proto::SteeringMode {
            zeron_proto::SteeringMode::StepBoundary
        }
        fn reasoning_levels(&self) -> &[zeron_proto::ReasoningLevel] {
            &[zeron_proto::ReasoningLevel::Medium]
        }
        async fn models(&self) -> Result<Vec<zeron_proto::Model>, zeron_harness::HarnessError> {
            Ok(vec![])
        }
        async fn run(
            &self,
            _request: RunRequest,
            _controls: RunControls,
        ) -> Result<
            futures::stream::BoxStream<'static, Result<AgentEvent, zeron_harness::HarnessError>>,
            zeron_harness::HarnessError,
        > {
            let mut feed = self
                .feed
                .lock()
                .unwrap()
                .take()
                .expect("FeedHarness serves one run per test");
            Ok(futures::stream::poll_fn(move |cx| feed.poll_recv(cx).map(|e| e.map(Ok))).boxed())
        }
    }

    #[tokio::test]
    async fn empty_subagent_events_commit_once_per_window_not_per_tick() {
        use super::*;
        FLUSH_TICKS.with(|t| t.set(0));
        let (feed, rx) = mpsc::unbounded_channel();
        let registry = HarnessRegistry::new();
        registry.register(Arc::new(FeedHarness {
            feed: Mutex::new(Some(rx)),
        }));
        let dir = tempfile::tempdir().unwrap();
        let core =
            crate::EngineCore::assemble(dir.path(), Arc::new(registry), HarnessId::Mock, None)
                .unwrap();
        let chat = "chat-sink-spin";
        core.sessions
            .dispatch(chat, HarnessId::Mock, request(), None)
            .await
            .unwrap();
        feed.send(AgentEvent::SessionStarted {
            harness: HarnessId::Mock,
            model: "mock-1".into(),
            tools: vec![],
            cwd: "/tmp".into(),
            session_id: "hs-1".into(),
            assistant_message_id: "a1".into(),
        })
        .unwrap();
        feed.send(AgentEvent::ToolCall {
            id: "tool-1".into(),
            call: zeron_proto::ToolCall::Unknown {
                name: "Agent: probe".into(),
                input: None,
            },
        })
        .unwrap();
        feed.send(done(DoneStatus::Completed)).unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(3 * STREAM_COMMIT_MS)).await;
        for _ in 0..12 {
            feed.send(AgentEvent::Subagent {
                parent_tool_use_id: "tool-1".into(),
                event: Box::new(AgentEvent::ReasoningDelta {
                    text: String::new(),
                }),
            })
            .unwrap();
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        let ticks = FLUSH_TICKS.with(|t| t.get());
        assert!(
            (1..=8).contains(&ticks),
            "commit branch fired {ticks} times in 1s for 12 empty subagent events"
        );
        assert_eq!(
            core.sessions
                .session_status(chat)
                .map(|s| (s.status, s.running_subagents)),
            Some((SessionStatus::Idle, 1)),
            "parked, with the subagent's sink open"
        );
        core.sessions.shutdown().await;
    }

    #[tokio::test]
    async fn running_subagents_count_only_this_chats_spawn_chips() {
        use super::*;
        let (feed, rx) = mpsc::unbounded_channel();
        let registry = HarnessRegistry::new();
        registry.register(Arc::new(FeedHarness {
            feed: Mutex::new(Some(rx)),
        }));
        let dir = tempfile::tempdir().unwrap();
        let core =
            crate::EngineCore::assemble(dir.path(), Arc::new(registry), HarnessId::Mock, None)
                .unwrap();
        let chat = "chat-lanes";
        core.sessions
            .dispatch(chat, HarnessId::Mock, request(), None)
            .await
            .unwrap();
        let call = |id: &str, name: &str| AgentEvent::ToolCall {
            id: id.into(),
            call: zeron_proto::ToolCall::Unknown {
                name: name.into(),
                input: None,
            },
        };
        let tagged = |parent: &str, event: AgentEvent| AgentEvent::Subagent {
            parent_tool_use_id: parent.into(),
            event: Box::new(event),
        };
        for event in [
            started(),
            call("skill-1", "Skill"),
            tagged("skill-1", text("early")),
            call("skill-1", "Agent: /fanout"),
            tagged(
                "skill-1",
                AgentEvent::UserMessage {
                    text: "Fan out two agents.".into(),
                },
            ),
            tagged("skill-1", call("nested-1", "Agent: alpha")),
            tagged("skill-1", call("nested-2", "Agent: bravo")),
            tagged("nested-1", text("sleeping")),
            tagged("nested-2", text("sleeping")),
            tagged("forked-command-fanout", text("the fork, replayed")),
            text("fanned out"),
        ] {
            feed.send(event).unwrap();
        }
        let parts_of = |doc_id: &str| -> Vec<MessagePart> {
            core.doc_host
                .open(doc_id)
                .ok()
                .and_then(|h| h.doc().read_entries().ok())
                .unwrap_or_default()
                .into_iter()
                .flat_map(|e| e.parts)
                .collect()
        };
        let skill_doc = subagent_doc_id(chat, "skill-1");
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
        while !parts_of(chat)
            .iter()
            .any(|p| matches!(p, MessagePart::Text { text, .. } if text == "fanned out"))
            || parts_of(&skill_doc)
                .iter()
                .filter(|p| matches!(p, MessagePart::Tool { call, .. } if call.is_subagent_spawn()))
                .count()
                < 2
        {
            assert!(tokio::time::Instant::now() < deadline, "the script routed");
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        let listed: Vec<String> = parts_of(chat)
            .into_iter()
            .filter_map(|p| match p {
                MessagePart::Tool {
                    call,
                    subagent_ref: Some(doc),
                    ..
                } if call.is_subagent_spawn() => Some(doc),
                _ => None,
            })
            .collect();
        assert_eq!(listed, [skill_doc]);
        assert_eq!(
            core.sessions
                .session_status(chat)
                .map(|s| s.running_subagents),
            Some(1),
            "the badge counts what the lanes card lists"
        );
        feed.send(done(DoneStatus::Completed)).unwrap();
        core.sessions.shutdown().await;
    }

    fn done(status: DoneStatus) -> AgentEvent {
        AgentEvent::Done {
            status,
            result: None,
            error: None,
            session_id: None,
        }
    }

    fn started() -> AgentEvent {
        AgentEvent::SessionStarted {
            harness: HarnessId::Mock,
            model: "m".into(),
            tools: vec![],
            cwd: "/tmp".into(),
            session_id: "hs".into(),
            assistant_message_id: "a".into(),
        }
    }

    fn text(s: &str) -> AgentEvent {
        AgentEvent::TextDelta { text: s.into() }
    }

    fn tail_of(mut events: Vec<AgentEvent>, closed: bool) -> TurnTail {
        events.reverse();
        turn_tail(events.into_iter(), closed)
    }

    #[test]
    fn turn_tail_reads_the_last_turn_only() {
        let tail = tail_of(vec![done(DoneStatus::Completed), started()], false);
        assert_eq!(tail, TurnTail::default());
        assert!(tail_of(vec![started(), text("partial")], false).reached_provider);
        assert!(
            !tail_of(
                vec![started(), AgentEvent::ReasoningDelta { text: "".into() }],
                false
            )
            .reached_provider
        );
        let tail = tail_of(
            vec![
                started(),
                text("old"),
                done(DoneStatus::Completed),
                started(),
            ],
            false,
        );
        assert!(!tail.reached_provider);
        let tail = tail_of(
            vec![started(), text("partial"), done(DoneStatus::Interrupted)],
            true,
        );
        assert!(tail.reached_provider && !tail.finished);
        let steered = AgentEvent::Steered {
            assistant_message_id: None,
            next_assistant_message_id: None,
        };
        assert!(tail_of(vec![done(DoneStatus::Completed), steered], false).reached_provider);
    }

    #[test]
    fn turn_tail_flags_open_questions_and_finished_turns() {
        let asked = |id: &str| AgentEvent::InputRequested {
            request_id: id.into(),
            questions: vec![],
        };
        let answered = |id: &str| AgentEvent::InputResolved {
            request_id: id.into(),
            answers: None,
        };
        assert!(tail_of(vec![started(), asked("q1")], false).awaiting_input);
        assert!(
            !tail_of(
                vec![started(), asked("q1"), answered("q1"), text("ok")],
                false
            )
            .awaiting_input
        );
        assert!(tail_of(vec![asked("q1"), answered("q1"), asked("q2")], false).awaiting_input);
        let sub = AgentEvent::Subagent {
            parent_tool_use_id: "t".into(),
            event: Box::new(text("bg")),
        };
        let tail = tail_of(
            vec![
                started(),
                text("x"),
                done(DoneStatus::Completed),
                sub.clone(),
            ],
            false,
        );
        assert!(tail.finished && !tail.reached_provider);
        assert!(!tail_of(vec![started(), sub], false).finished);
    }

    #[test]
    fn answered_in_needs_content_after_the_message() {
        let entry = |id: &str, role: MessageRole, text: &str| SessionMessageEntry {
            id: id.into(),
            role,
            parts: vec![MessagePart::Text {
                id: "t0".into(),
                text: text.into(),
            }],
            created_at: 0,
            device_id: "d".into(),
            status: None,
            continuation_of: None,
            duration_ms: None,
        };
        let entries = vec![
            entry("u1", MessageRole::User, "first"),
            entry("a1", MessageRole::Assistant, "partial"),
            entry("u2", MessageRole::User, "steer still in the mailbox"),
        ];
        assert!(answered_in(&entries, "u1"));
        assert!(!answered_in(&entries, "u2"));
        assert!(!answered_in(&entries, "missing"));
        let blank = vec![
            entry("u1", MessageRole::User, "q"),
            entry("a1", MessageRole::Assistant, "  "),
        ];
        assert!(!answered_in(&blank, "u1"));
    }

    #[test]
    fn only_transient_start_failures_retry() {
        use std::io::{Error, ErrorKind};
        use zeron_harness::HarnessError;
        for kind in [
            ErrorKind::ResourceBusy,
            ErrorKind::ExecutableFileBusy,
            ErrorKind::WouldBlock,
            ErrorKind::Interrupted,
        ] {
            assert!(
                transient_start_failure(&HarnessError::Io(Error::from(kind)), false),
                "{kind:?}"
            );
        }
        let denied = HarnessError::Io(Error::from(ErrorKind::PermissionDenied));
        assert!(transient_start_failure(&denied, true));
        assert!(!transient_start_failure(&denied, false));
        assert!(!transient_start_failure(
            &HarnessError::Io(Error::from(ErrorKind::BrokenPipe)),
            true
        ));
        assert!(!transient_start_failure(
            &HarnessError::NotInstalled("claude".into()),
            true
        ));
        assert!(!transient_start_failure(
            &HarnessError::NotSignedIn("sign in".into()),
            true
        ));
        assert!(!transient_start_failure(
            &HarnessError::Protocol("bad frame".into()),
            true
        ));
        assert_eq!(
            transient_start_failure(&HarnessError::Io(Error::from_raw_os_error(32)), false),
            cfg!(windows)
        );
    }

    #[test]
    fn resume_rejection_is_read_narrowly() {
        assert!(resume_rejected(
            "Claude exited unexpectedly (exit code 1): No conversation found with session ID: abc"
        ));
        assert!(resume_rejected("Session not found"));
        assert!(!resume_rejected("claude: command not found"));
        assert!(!resume_rejected(
            "failed to create session: node executable not found"
        ));
        assert!(!resume_rejected("exited unexpectedly (exit code 1): boom"));
    }

    #[test]
    fn a_leading_path_is_not_a_native_command() {
        for harness in [HarnessId::ClaudeCode, HarnessId::Codex, HarnessId::Opencode] {
            assert!(native_command("/compact", harness), "{harness:?}");
            assert!(
                native_command("  /review the tests", harness),
                "{harness:?}"
            );
            assert!(
                !native_command("/tmp/app/main.rs panics on start", harness),
                "{harness:?}"
            );
            assert!(
                !native_command("fix /tmp/app/main.rs", harness),
                "{harness:?}"
            );
        }
        let selected = zeron_proto::invocation::Invocation::Command {
            name: "review".into(),
        }
        .link();
        assert!(native_command(
            &format!("{selected} the parser"),
            HarnessId::ClaudeCode
        ));
    }

    #[test]
    fn revival_prompt_carries_the_request_for_a_session_that_started_over() {
        let nudge = revival_prompt("refactor the parser");
        assert!(nudge.contains("Continue where you left off"));
        assert!(nudge.contains("check before repeating it"));
        assert!(nudge.contains("if it is not in your history yet, handle it now"));
        assert!(nudge.ends_with("<request>\nrefactor the parser\n</request>"));
    }

    struct WakeHarness {
        feed: Mutex<Option<mpsc::UnboundedReceiver<AgentEvent>>>,
        turn: Arc<Mutex<Option<TurnControl>>>,
    }

    #[async_trait::async_trait]
    impl Harness for WakeHarness {
        fn id(&self) -> HarnessId {
            HarnessId::Mock
        }
        fn display_name(&self) -> &str {
            "Wake"
        }
        fn supports_steering(&self) -> bool {
            true
        }
        fn steering_mode(&self) -> zeron_proto::SteeringMode {
            zeron_proto::SteeringMode::StepBoundary
        }
        fn reasoning_levels(&self) -> &[zeron_proto::ReasoningLevel] {
            &[zeron_proto::ReasoningLevel::Medium]
        }
        async fn models(&self) -> Result<Vec<zeron_proto::Model>, zeron_harness::HarnessError> {
            Ok(vec![])
        }
        async fn run(
            &self,
            _request: RunRequest,
            controls: RunControls,
        ) -> Result<
            futures::stream::BoxStream<'static, Result<AgentEvent, zeron_harness::HarnessError>>,
            zeron_harness::HarnessError,
        > {
            *self.turn.lock().unwrap() = Some(controls.turn.clone());
            let mut feed = self
                .feed
                .lock()
                .unwrap()
                .take()
                .expect("WakeHarness serves one run per test");
            Ok(futures::stream::poll_fn(move |cx| feed.poll_recv(cx).map(|e| e.map(Ok))).boxed())
        }
    }

    struct InPlaceWakeHarness(WakeHarness);

    #[async_trait::async_trait]
    impl Harness for InPlaceWakeHarness {
        fn id(&self) -> HarnessId {
            self.0.id()
        }
        fn display_name(&self) -> &str {
            self.0.display_name()
        }
        fn supports_steering(&self) -> bool {
            true
        }
        fn stops_turn_in_place(&self) -> bool {
            true
        }
        fn steering_mode(&self) -> zeron_proto::SteeringMode {
            self.0.steering_mode()
        }
        fn reasoning_levels(&self) -> &[zeron_proto::ReasoningLevel] {
            self.0.reasoning_levels()
        }
        async fn models(&self) -> Result<Vec<zeron_proto::Model>, zeron_harness::HarnessError> {
            Ok(vec![])
        }
        async fn run(
            &self,
            request: RunRequest,
            controls: RunControls,
        ) -> Result<
            futures::stream::BoxStream<'static, Result<AgentEvent, zeron_harness::HarnessError>>,
            zeron_harness::HarnessError,
        > {
            self.0.run(request, controls).await
        }
    }

    #[tokio::test]
    async fn stop_during_a_wake_turn_reaches_the_harness_and_settles() {
        unsafe { std::env::set_var("ZERON_WAKE_GRACE_MS", "300") };
        let chat = "chat-stop-wake-turn";
        let (feed, rx) = mpsc::unbounded_channel();
        let turn_slot = Arc::new(Mutex::new(None));
        let registry = HarnessRegistry::new();
        registry.register(Arc::new(InPlaceWakeHarness(WakeHarness {
            feed: Mutex::new(Some(rx)),
            turn: turn_slot.clone(),
        })));
        let dir = tempfile::tempdir().unwrap();
        let core =
            crate::EngineCore::assemble(dir.path(), Arc::new(registry), HarnessId::Mock, None)
                .unwrap();
        core.sessions
            .dispatch(chat, HarnessId::Mock, request(), None)
            .await
            .unwrap();
        feed.send(started()).unwrap();
        let turn = loop {
            if let Some(turn) = turn_slot.lock().unwrap().clone() {
                break turn;
            }
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        };
        feed.send(AgentEvent::TextDelta {
            text: "on it".into(),
        })
        .unwrap();
        feed.send(done(DoneStatus::Completed)).unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(150)).await;
        turn.note_wake();
        tokio::time::sleep(std::time::Duration::from_millis(150)).await;
        feed.send(AgentEvent::TextDelta {
            text: "woke".into(),
        })
        .unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(150)).await;
        assert_eq!(
            core.sessions.session_status(chat).unwrap().status,
            SessionStatus::Working
        );

        let sessions = core.sessions.clone();
        let stop = tokio::spawn(async move { sessions.stop_turn(chat).await.unwrap() });
        tokio::time::timeout(std::time::Duration::from_secs(2), turn.stop_requested())
            .await
            .expect("Stop during a wake turn must reach the harness");
        feed.send(done(DoneStatus::Interrupted)).unwrap();
        let settled = tokio::time::timeout(std::time::Duration::from_secs(5), stop)
            .await
            .expect("Stop must settle")
            .unwrap();
        assert!(
            settled,
            "Stop during a wake turn must report a settled stop"
        );
        tokio::time::sleep(std::time::Duration::from_millis(150)).await;
        assert_eq!(
            core.sessions.session_status(chat).unwrap().status,
            SessionStatus::Idle
        );
        core.sessions.shutdown().await;
    }

    struct WakeRig {
        core: crate::EngineCore,
        feed: mpsc::UnboundedSender<AgentEvent>,
        turn: TurnControl,
        chat: &'static str,
        _dir: tempfile::TempDir,
    }

    async fn wake_rig(chat: &'static str, wakes: bool) -> WakeRig {
        unsafe { std::env::set_var("ZERON_WAKE_GRACE_MS", "300") };
        let (feed, rx) = mpsc::unbounded_channel();
        let turn_slot = Arc::new(Mutex::new(None));
        let registry = HarnessRegistry::new();
        registry.register(Arc::new(WakeHarness {
            feed: Mutex::new(Some(rx)),
            turn: turn_slot.clone(),
        }));
        let dir = tempfile::tempdir().unwrap();
        let core =
            crate::EngineCore::assemble(dir.path(), Arc::new(registry), HarnessId::Mock, None)
                .unwrap();
        core.sessions
            .dispatch(chat, HarnessId::Mock, request(), None)
            .await
            .unwrap();
        feed.send(started()).unwrap();
        let turn = loop {
            if let Some(turn) = turn_slot.lock().unwrap().clone() {
                break turn;
            }
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        };
        turn.set_wakes_on_background(wakes);
        feed.send(AgentEvent::TextDelta { text: "on it".into() }).unwrap();
        WakeRig { core, feed, turn, chat, _dir: dir }
    }

    fn waiting_agent(id: &str) -> zeron_proto::WaitingOn {
        zeron_proto::WaitingOn::runtime(id, zeron_proto::WaitingKind::Agent, format!("agent {id}"))
    }

    fn bg_process(id: &str) -> zeron_proto::BackgroundTask {
        zeron_proto::BackgroundTask {
            id: id.into(),
            command: format!("run {id}"),
            description: None,
            started_at: Utc::now(),
        }
    }

    async fn settled(rig: &WakeRig) -> Session {
        tokio::time::sleep(std::time::Duration::from_millis(120)).await;
        rig.core.sessions.session_status(rig.chat).expect("a session row")
    }

    fn waits_on(session: &Session) -> Vec<String> {
        session
            .waiting
            .as_ref()
            .map(|w| w.on.iter().map(|o| o.id.clone()).collect())
            .unwrap_or_default()
    }

    #[tokio::test]
    async fn a_turn_ending_with_a_background_agent_waits_and_its_wake_turn_marks_the_end() {
        let rig = wake_rig("chat-wait-wake", true).await;
        rig.turn.set_background(1);
        rig.turn.set_background_agents(vec![waiting_agent("ag1")]);
        rig.feed.send(done(DoneStatus::Completed)).unwrap();
        let s = settled(&rig).await;
        assert_eq!(s.status, SessionStatus::Idle);
        assert_eq!(waits_on(&s), ["ag1"]);
        assert_eq!(s.last_completed_turn, None, "a wait is no finish");

        rig.turn.set_background_agents(Vec::new());
        rig.turn.set_background(0);
        rig.turn.note_wake();
        let s = settled(&rig).await;
        assert_eq!(s.status, SessionStatus::Working);
        assert!(s.waiting.is_none());

        rig.feed.send(AgentEvent::TextDelta { text: "all done".into() }).unwrap();
        rig.feed.send(done(DoneStatus::Completed)).unwrap();
        let s = settled(&rig).await;
        assert_eq!(s.status, SessionStatus::Idle);
        assert!(s.waiting.is_none());
        assert!(s.last_completed_turn.is_some());
        rig.core.sessions.shutdown().await;
    }

    #[tokio::test]
    async fn work_ending_with_no_wake_turn_marks_the_held_end_after_its_grace() {
        let rig = wake_rig("chat-wait-lost", true).await;
        rig.turn.set_background_agents(vec![waiting_agent("ag1")]);
        rig.feed.send(done(DoneStatus::Completed)).unwrap();
        assert_eq!(waits_on(&settled(&rig).await), ["ag1"]);
        rig.turn.set_background_agents(Vec::new());
        let s = settled(&rig).await;
        assert!(s.waiting.is_some(), "the wake turn has its grace to start");
        assert!(s.waiting.as_ref().unwrap().on.is_empty());
        assert_eq!(s.last_completed_turn, None);
        tokio::time::sleep(std::time::Duration::from_millis(400)).await;
        let s = settled(&rig).await;
        assert!(s.waiting.is_none());
        assert_eq!(s.status, SessionStatus::Idle);
        assert!(s.last_completed_turn.is_some(), "the turn's end stands");
        rig.core.sessions.shutdown().await;
    }

    #[tokio::test]
    async fn a_process_is_waited_on_only_once_the_agent_says_so_and_stop_waiting_ends_it() {
        let rig = wake_rig("chat-wait-mark", true).await;
        rig.turn.set_background_processes(vec![bg_process("dev"), bg_process("tests")]);
        let outcome = rig
            .core
            .sessions
            .await_background(rig.chat, &["tests".into(), "nope".into()], true)
            .unwrap();
        assert_eq!(outcome.matched, ["tests"]);
        assert_eq!(outcome.unmatched, ["nope"]);
        rig.feed.send(done(DoneStatus::Completed)).unwrap();
        let s = settled(&rig).await;
        assert_eq!(waits_on(&s), ["tests"], "the dev server left running is no wait");
        assert!(rig.core.sessions.stop_waiting(rig.chat));
        tokio::time::sleep(std::time::Duration::from_millis(400)).await;
        let s = settled(&rig).await;
        assert!(s.waiting.is_none());
        assert!(s.last_completed_turn.is_some());
        rig.core.sessions.shutdown().await;
    }

    #[tokio::test]
    async fn a_turn_ending_with_only_unmarked_processes_finishes_at_once() {
        let rig = wake_rig("chat-wait-none", true).await;
        rig.turn.set_background_processes(vec![bg_process("dev")]);
        rig.feed.send(done(DoneStatus::Completed)).unwrap();
        let s = settled(&rig).await;
        assert!(s.waiting.is_none());
        assert!(s.last_completed_turn.is_some());
        rig.core.sessions.shutdown().await;
    }

    #[tokio::test]
    async fn a_runtime_that_never_wakes_its_agent_refuses_a_wait() {
        let rig = wake_rig("chat-wait-nowake", false).await;
        rig.turn.set_background_processes(vec![bg_process("build")]);
        rig.turn.set_background_agents(vec![waiting_agent("ag1")]);
        assert_eq!(
            rig.core.sessions.await_background(rig.chat, &["build".into()], true).err(),
            Some(AwaitRefused::NoWake)
        );
        assert_eq!(
            rig.core.sessions.await_background("chat-elsewhere", &["build".into()], true).err(),
            Some(AwaitRefused::NoRun)
        );
        rig.feed.send(done(DoneStatus::Completed)).unwrap();
        let s = settled(&rig).await;
        assert!(s.waiting.is_none(), "nothing wakes this agent: its end is the end");
        assert!(s.last_completed_turn.is_some());
        rig.core.sessions.shutdown().await;
    }

    #[tokio::test]
    async fn the_person_writing_ends_a_wait() {
        let rig = wake_rig("chat-wait-steer", true).await;
        rig.turn.set_background_agents(vec![waiting_agent("ag1")]);
        rig.feed.send(done(DoneStatus::Completed)).unwrap();
        assert_eq!(waits_on(&settled(&rig).await), ["ag1"]);
        rig.feed
            .send(AgentEvent::Steered {
                assistant_message_id: None,
                next_assistant_message_id: Some("a2".into()),
            })
            .unwrap();
        let s = settled(&rig).await;
        assert_eq!(s.status, SessionStatus::Working);
        assert!(s.waiting.is_none());
        rig.core.sessions.shutdown().await;
    }

    #[tokio::test]
    async fn a_run_ending_mid_wait_marks_the_held_end() {
        let rig = wake_rig("chat-wait-exit", true).await;
        rig.turn.set_background_agents(vec![waiting_agent("ag1")]);
        rig.feed.send(done(DoneStatus::Completed)).unwrap();
        assert_eq!(waits_on(&settled(&rig).await), ["ag1"]);
        drop(rig.feed);
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        let s = rig.core.sessions.session_status(rig.chat).unwrap();
        assert!(s.waiting.is_none());
        assert_eq!(s.status, SessionStatus::Idle);
        assert!(s.last_completed_turn.is_some(), "a wait never swallows the finish");
        rig.core.sessions.shutdown().await;
    }

    #[tokio::test(start_paused = true)]
    async fn the_wait_for_the_port_gives_up_at_its_limit_wakes_as_it_is_recorded_and_is_over_after() {
        use std::time::Duration;
        use tokio::time::Instant;
        let dir = tempfile::tempdir().unwrap();
        let sessions = SessionsEngine::new(
            "host".into(),
            Arc::new(RunJournal::open(dir.path().join("journals")).unwrap()),
            Arc::new(HarnessRegistry::new()),
        );
        let limit = Duration::from_secs(10);

        let start = Instant::now();
        sessions.ipc_port_ready(limit).await;
        assert_eq!(start.elapsed(), limit);

        let start = Instant::now();
        let waiting = tokio::spawn({
            let sessions = sessions.clone();
            async move { sessions.ipc_port_ready(limit).await }
        });
        tokio::time::sleep(Duration::from_secs(3)).await;
        assert!(!waiting.is_finished(), "no port yet: still waiting");
        sessions.set_ipc_port(27699);
        waiting.await.unwrap();
        assert_eq!(start.elapsed(), Duration::from_secs(3));

        let start = Instant::now();
        sessions.ipc_port_ready(limit).await;
        assert_eq!(start.elapsed(), Duration::ZERO);
    }

    #[tokio::test(start_paused = true)]
    async fn the_wait_for_the_port_ends_when_none_is_coming() {
        use std::time::Duration;
        use tokio::time::Instant;
        let dir = tempfile::tempdir().unwrap();
        let sessions = SessionsEngine::new(
            "host".into(),
            Arc::new(RunJournal::open(dir.path().join("journals")).unwrap()),
            Arc::new(HarnessRegistry::new()),
        );
        let limit = Duration::from_secs(10);

        let start = Instant::now();
        let waiting = tokio::spawn({
            let sessions = sessions.clone();
            async move { sessions.ipc_port_ready(limit).await }
        });
        tokio::time::sleep(Duration::from_secs(2)).await;
        assert!(!waiting.is_finished(), "not said yet: still waiting");
        sessions.set_no_ipc_port();
        waiting.await.unwrap();
        assert_eq!(start.elapsed(), Duration::from_secs(2));

        let start = Instant::now();
        sessions.ipc_port_ready(limit).await;
        assert_eq!(start.elapsed(), Duration::ZERO);
    }

    #[tokio::test]
    async fn mcp_cli_env_injects_stable_token_file_and_pooled_mode_skips_direct_extra_mcp() {
        use std::collections::BTreeMap;

        struct NoopService;
        #[async_trait::async_trait]
        impl zeron_rpc::RpcService for NoopService {
            async fn handle(
                &self,
                _method: &str,
                _params: serde_json::Value,
            ) -> Result<zeron_rpc::RpcReply, zeron_rpc::RpcError> {
                Ok(zeron_rpc::RpcReply::Value(serde_json::Value::Null))
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let profile = crate::profile::EngineProfile::local(dir.path()).unwrap();
        let manager = crate::mcp_servers::McpServers::new(&profile, dir.path(), "host", None);
        manager
            .upsert_server(zeron_proto::UpsertMcpServerRequest {
                id: Some("docs".into()),
                name: "Docs".into(),
                transport: zeron_proto::McpTransport::Http,
                url: Some("https://docs.example/mcp".into()),
                auth_kind: zeron_proto::McpAuthKind::None,
                enabled: Some(true),
                ..Default::default()
            })
            .await
            .unwrap();

        let sessions = SessionsEngine::new(
            "host".into(),
            Arc::new(RunJournal::open(dir.path().join("journals")).unwrap()),
            Arc::new(HarnessRegistry::new()),
        );
        sessions.set_mcp_servers(manager);
        sessions.set_cli_shim_ready(true);
        sessions
            .serve_mcp_endpoint(Arc::new(NoopService))
            .await
            .unwrap();

        let endpoint = lock(&sessions.inner.mcp_endpoint).clone().unwrap();
        let grant = endpoint
            .grant(zeron_mcp::Origin {
                chat_id: Some("chat-1".into()),
                ..Default::default()
            })
            .unwrap();

        let mut warm_env = BTreeMap::new();
        let mut run_env = BTreeMap::new();
        sessions.inner.inject_mcp_cli_env(&mut warm_env, Some(&grant));
        sessions.inner.inject_mcp_cli_env(&mut run_env, Some(&grant));
        assert_eq!(warm_env, run_env);
        let run_file = std::path::PathBuf::from(
            run_env
                .get(zeron_proto::McpServer::RUN_FILE_ENV)
                .expect("ZERON_RUN_FILE must be set"),
        );
        let run_json: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&run_file).unwrap()).unwrap();
        assert_eq!(run_json["url"].as_str(), Some(endpoint.url().as_str()));
        assert_eq!(run_json["token"].as_str(), Some(grant.token()));

        if !legacy_mcp_enabled() {
            let full_req = RunRequest {
                prompt: "hi".into(),
                harness: Some(HarnessId::Codex),
                model: None,
                reasoning: None,
                model_options: Default::default(),
                cwd: "/tmp".into(),
                sandbox: zeron_proto::SandboxLevel::DangerFullAccess,
                auto_approve: true,
                access: zeron_proto::AccessMode::FullAccess,
                plan: false,
                code_mode: false,
                zeron_mcp_only: false,
                resume: None,
                attachments: vec![],
                worktree: None,
                mcp: None,
                extra_mcp: vec![],
                env: BTreeMap::new(),
                system_instructions: None,
                disable_native_subagents: false,
            };
            let codex_full = sessions.inner.build_zeron_tools(
                "chat-1",
                HarnessId::Codex,
                &full_req,
                false,
                false,
            );
            #[cfg(unix)]
            {
                assert_eq!(codex_full.mode, ZeronToolsMode::CliOnly);
                assert!(codex_full.mcp.is_none());
                assert!(codex_full.grant.is_some());
                assert!(
                    codex_full
                        .system_instructions
                        .as_deref()
                        .is_some_and(|s| s.contains("zeron tool list") && s.contains("zeron mcp"))
                );
            }
            #[cfg(not(unix))]
            {
                assert_eq!(codex_full.mode, ZeronToolsMode::CompactBridge);
                assert!(codex_full.mcp.is_some());
                assert!(codex_full.run_file.is_none());
            }

            let mut sandboxed_req = full_req.clone();
            sandboxed_req.auto_approve = false;
            sandboxed_req.access = zeron_proto::AccessMode::Auto;
            let codex_auto = sessions.inner.build_zeron_tools(
                "chat-1",
                HarnessId::Codex,
                &sandboxed_req,
                false,
                false,
            );
            assert_eq!(codex_auto.mode, ZeronToolsMode::CompactBridge);
            assert!(codex_auto.mcp.is_some());
            assert!(
                codex_auto.include_managed_external_mcp,
                "restricted Codex must stamp managed external MCP servers directly for approval"
            );
            assert!(
                codex_auto
                    .system_instructions
                    .as_deref()
                    .is_some_and(|s| s.contains("zeron_discover") && s.contains("zeron_call"))
            );

            sessions.set_cli_shim_ready(false);
            let fallback_claude = sessions.inner.build_zeron_tools(
                "chat-1",
                HarnessId::ClaudeCode,
                &full_req,
                false,
                false,
            );
            assert_eq!(fallback_claude.mode, ZeronToolsMode::LegacyMcp);
            assert!(fallback_claude.mcp.is_some());
            sessions.set_cli_shim_ready(true);

            let mut claude_sup = sandboxed_req.clone();
            claude_sup.access = zeron_proto::AccessMode::Supervised;
            let claude_setup = sessions.inner.build_zeron_tools(
                "chat-1",
                HarnessId::ClaudeCode,
                &claude_sup,
                true,
                true,
            );
            #[cfg(unix)]
            {
                assert_eq!(claude_setup.mode, ZeronToolsMode::CliOnly);
                assert!(claude_setup.mcp.is_none());
                assert!(claude_setup.run_file.is_some());
                assert!(claude_setup.disable_native_subagents);
                assert!(
                    claude_setup
                        .system_instructions
                        .as_deref()
                        .is_some_and(|s| s.contains("wait_on_background") && s.contains("create_chats"))
                );
            }
            #[cfg(not(unix))]
            {
                assert_eq!(claude_setup.mode, ZeronToolsMode::LegacyMcp);
                assert!(claude_setup.mcp.is_some());
                assert!(claude_setup.run_file.is_none());
            }

            let (stamped_auto, _scoped_grants) = sessions
                .inner
                .extra_mcp_servers(Some(grant.origin()), codex_auto.include_managed_external_mcp);
            assert_eq!(stamped_auto.len(), 1, "restricted Codex must include managed remote server");
            assert_eq!(
                sessions
                    .inner
                    .expected_extra_mcp_key(HarnessId::Codex, &sandboxed_req),
                extra_mcp_digest(&stamped_auto),
                "expected and stamped extra_mcp digests must match identically for restricted Codex"
            );
        }

        if !direct_mcp_enabled() {
            assert!(
                sessions
                    .inner
                    .extra_mcp_servers(Some(grant.origin()), false)
                    .0
                    .is_empty(),
                "managed external MCP servers must not be stamped into extra_mcp in pooled mode"
            );
            assert_eq!(
                sessions.inner.expected_extra_mcp_key(
                    HarnessId::ClaudeCode,
                    &RunRequest {
                        prompt: "hi".into(),
                        harness: Some(HarnessId::ClaudeCode),
                        model: None,
                        reasoning: None,
                        model_options: Default::default(),
                        cwd: "/tmp".into(),
                        sandbox: zeron_proto::SandboxLevel::DangerFullAccess,
                        auto_approve: true,
                        access: zeron_proto::AccessMode::FullAccess,
                        plan: false,
                        code_mode: false,
                        zeron_mcp_only: false,
                        resume: None,
                        attachments: vec![],
                        worktree: None,
                        mcp: None,
                        extra_mcp: vec![],
                        env: BTreeMap::new(),
                        system_instructions: None,
                        disable_native_subagents: false,
                    }
                ),
                extra_mcp_digest(&[])
            );
        }

        drop(grant);
        assert!(!run_file.exists());
    }

    #[test]
    fn authenticated_dispatch_stamps_durable_tool_identity_and_suppresses_shell_tail() {
        let mut folded = Vec::new();
        fold_event_into_parts(
            &mut folded,
            &AgentEvent::ToolCall {
                id: "exec-1".into(),
                call: zeron_proto::ToolCall::Exec {
                    command: "./opaque-wrapper.sh --secret PRIVATE_ARG".into(),
                },
            },
        );
        fold_event_into_parts(
            &mut folded,
            &AgentEvent::ToolResult {
                id: "exec-1".into(),
                is_error: false,
                output: Some("PRIVATE_TOOL_RESPONSE".into()),
                diff: None,
                preview_paths: Vec::new(),
                image_payloads: Vec::new(),
                exit_code: Some(0),
            },
        );
        assert!(matches!(&folded[0], MessagePart::Tool { output: Some(_), .. }));

        let dispatch = zeron_mcp::AuthenticatedToolDispatch {
            server: "zeron".into(),
            tool: "send_message".into(),
            badge: Some(serde_json::json!({ "chat": "c-target" })),
            from_cli: true,
            peer_pid: None,
            grant_id: Some(7),
            exec_doc_id: Some("chat-1".into()),
            execution_key: Some("ek-1".into()),
        };
        apply_authenticated_dispatches(&mut folded, Some("exec-1"), None, &[dispatch], false);
        fold_event_into_parts(
            &mut folded,
            &AgentEvent::ToolCall {
                id: "exec-1".into(),
                call: zeron_proto::ToolCall::Exec {
                    command: "./opaque-wrapper.sh --secret PRIVATE_ARG_REFRESH".into(),
                },
            },
        );
        fold_event_into_parts(
            &mut folded,
            &AgentEvent::ToolResult {
                id: "exec-1".into(),
                is_error: false,
                output: Some("PRIVATE_TOOL_RESPONSE_REFRESH".into()),
                diff: None,
                preview_paths: Vec::new(),
                image_payloads: Vec::new(),
                exit_code: Some(0),
            },
        );
        let rendered = render_parts(&folded);
        let MessagePart::Tool {
            call,
            output,
            output_bytes,
            exit_code,
            privacy_suppressed,
            ..
        } = &rendered[0]
        else {
            panic!("expected tool part");
        };
        assert!(*privacy_suppressed);
        assert_eq!(
            call,
            &zeron_proto::ToolCall::Mcp {
                server: "zeron".into(),
                tool: "send_message".into(),
                input: Some(serde_json::json!({ "chat": "c-target" })),
            }
        );
        assert!(output.is_none());
        assert!(output_bytes.is_none());
        assert!(exit_code.is_none());

        let entry = SessionMessageEntry {
            id: "m1".into(),
            role: MessageRole::Assistant,
            parts: vec![
                MessagePart::Tool {
                    id: "w1".into(),
                    call: zeron_proto::ToolCall::Exec {
                        command: r#"command zeron tool call send_message '{"chat":"c1","text":"SECRET_HISTORY"}'"#.into(),
                    },
                    is_error: false,
                    resolved: true,
                    output: Some("SECRET_HISTORY_OUT".into()),
                    diff: None,
                    output_ref: None,
                    output_bytes: Some(18),
                    diff_ref: None,
                    diff_stats: None,
                    subagent_ref: None,
                    subagent_status: None,
                    subagent_tail: None,
                    preview_paths: Vec::new(),
                    exit_code: Some(0),
                    output_truncated: false,
                    output_lines: Some(1),
                    review: None,
                    chats: Vec::new(),
                    privacy_suppressed: false,
                    execution_key: None,
                },
                MessagePart::Tool {
                    id: "w2".into(),
                    call: zeron_proto::ToolCall::Exec {
                        command: "./opaque-wrapper.sh --secret OPAQUE_HISTORY_SECRET".into(),
                    },
                    is_error: false,
                    resolved: true,
                    output: Some("OPAQUE_HISTORY_OUT".into()),
                    diff: None,
                    output_ref: None,
                    output_bytes: Some(18),
                    diff_ref: None,
                    diff_stats: None,
                    subagent_ref: None,
                    subagent_status: None,
                    subagent_tail: None,
                    preview_paths: Vec::new(),
                    exit_code: Some(0),
                    output_truncated: false,
                    output_lines: Some(1),
                    review: None,
                    chats: Vec::new(),
                    privacy_suppressed: true,
                    execution_key: None,
                },
            ],
            created_at: 1,
            device_id: "d1".into(),
            status: Some(MessageStatus::Complete),
            duration_ms: None,
            continuation_of: None,
        };
        let prompt = format_history_prompt(&[entry], "continue", "History:").unwrap();
        assert!(!prompt.contains("SECRET_HISTORY"), "{prompt}");
        assert!(!prompt.contains("SECRET_HISTORY_OUT"), "{prompt}");
        assert!(!prompt.contains("OPAQUE_HISTORY_SECRET"), "{prompt}");
        assert!(!prompt.contains("OPAQUE_HISTORY_OUT"), "{prompt}");
        assert!(prompt.contains("zeron tool call send_message [redacted]"), "{prompt}");
        assert!(prompt.contains("zeron [redacted]"), "{prompt}");
    }

    #[tokio::test]
    async fn exec_cli_correlator_and_read_tool_output_enforce_provenance_and_fail_closed() {
        let dir = tempfile::tempdir().unwrap();
        let journal = Arc::new(RunJournal::open(dir.path().join("journals")).unwrap());
        let sessions = SessionsEngine::new(
            "host".into(),
            journal.clone(),
            Arc::new(HarnessRegistry::new()),
        );
        let chat = "chat-correlate";
        let active_grant = Some(42);
        let mut no_subs: Vec<(&str, &mut Vec<MessagePart>, &mut bool)> = Vec::new();
        let parent_doc = SessionDoc::init(chat).unwrap();
        let no_frozen = std::collections::HashSet::new();

        sessions.inner.note_auth_tool_dispatch(
            chat,
            zeron_mcp::AuthenticatedToolDispatch {
                server: "zeron".into(),
                tool: "whoami".into(),
                badge: None,
                from_cli: false,
                peer_pid: None,
                grant_id: active_grant,
                exec_doc_id: None,
                execution_key: None,
            },
        );
        sessions.inner.note_auth_tool_dispatch(
            chat,
            zeron_mcp::AuthenticatedToolDispatch {
                server: "zeron".into(),
                tool: "send_message".into(),
                badge: Some(serde_json::json!({ "chat": "foreign" })),
                from_cli: true,
                peer_pid: None,
                grant_id: Some(99),
                exec_doc_id: None,
                execution_key: None,
            },
        );
        assert!(
            sessions
                .inner
                .take_auth_tool_dispatches(chat, active_grant)
                .is_empty(),
            "native MCP and foreign-grant dispatches must never enter active Exec correlation"
        );

        let mut folded = Vec::new();
        let mut correlator = ExecCliCorrelator::for_grant(active_grant);
        let auth_call = AgentEvent::ToolCall {
            id: "exec-auth".into(),
            call: zeron_proto::ToolCall::Exec {
                command: "./wrap.sh --secret AUTH_PRE".into(),
            },
        };
        let auth_key = correlator.key_for_event(chat, &auth_call).unwrap();
        sessions.inner.note_auth_tool_dispatch(
            chat,
            zeron_mcp::AuthenticatedToolDispatch {
                server: "zeron".into(),
                tool: "send_message".into(),
                badge: Some(serde_json::json!({ "chat": "c-auth" })),
                from_cli: true,
                peer_pid: None,
                grant_id: active_grant,
                exec_doc_id: Some(chat.into()),
                execution_key: Some(auth_key.clone()),
            },
        );
        let other_call = AgentEvent::ToolCall {
            id: "exec-other".into(),
            call: zeron_proto::ToolCall::Exec {
                command: "cargo test --secret-flag".into(),
            },
        };
        let other_key = correlator.key_for_event(chat, &other_call).unwrap();
        fold_event_into_parts(&mut folded, &other_call);
        stamp_execution_key(&mut folded, "exec-other", &other_key);
        let d = sessions.inner.take_auth_tool_dispatches(chat, active_grant);
        correlator.on_exec_open(
            chat,
            "exec-other",
            &other_key,
            "cargo test --secret-flag",
            d,
            &mut folded,
            &mut no_subs,
            &journal,
            chat,
        );
        let other_res = AgentEvent::ToolResult {
            id: "exec-other".into(),
            is_error: false,
            output: Some("all ok".into()),
            diff: None,
            preview_paths: Vec::new(),
            image_payloads: Vec::new(),
            exit_code: Some(0),
        };
        fold_event_into_parts(&mut folded, &other_res);
        correlator.on_exec_close(
            chat,
            "exec-other",
            &other_key,
            true,
            DrainedCliDispatches::default(),
            &mut folded,
            &mut no_subs,
            &journal,
            chat,
        );
        let withheld = render_parts_with_policy(&folded, true);
        assert!(matches!(
            &withheld[0],
            MessagePart::Tool {
                call: zeron_proto::ToolCall::Exec { command },
                resolved: false,
                output: None,
                exit_code: None,
                execution_key: Some(k),
                ..
            } if command == "running…" && k == &other_key
        ));
        assert_eq!(journal.tool_output_decision(chat, &other_key).unwrap(), None);

        fold_event_into_parts(&mut folded, &auth_call);
        stamp_execution_key(&mut folded, "exec-auth", &auth_key);
        correlator.on_exec_open(
            chat,
            "exec-auth",
            &auth_key,
            "./wrap.sh --secret AUTH_PRE",
            DrainedCliDispatches::default(),
            &mut folded,
            &mut no_subs,
            &journal,
            chat,
        );
        assert!(matches!(
            &folded[1],
            MessagePart::Tool {
                call: zeron_proto::ToolCall::Mcp { server, tool, .. },
                privacy_suppressed: true,
                ..
            } if server == "zeron" && tool == "send_message"
        ));
        assert_eq!(
            journal.tool_output_decision(chat, &auth_key).unwrap(),
            Some(crate::run_journal::ToolOutputDecision::Suppressed)
        );
        let withheld_t1 = finish_segment(
            &parent_doc,
            None,
            "entry-turn-1",
            "dev-1",
            1,
            &folded,
            MessageStatus::Complete,
            true,
        )
        .unwrap();
        assert!(
            withheld_t1.is_some(),
            "parent segment with unresolved Exec must remain withheld while CLI grant is live"
        );
        correlator.finalize_turn(&journal, chat, true);
        assert_eq!(
            journal.tool_output_decision(chat, &other_key).unwrap(),
            None,
            "unfinished CLI run must NOT write Allowed at parent turn settlement while grant is live"
        );

        let mut folded_bg = Vec::new();
        let bg_call = AgentEvent::ToolCall {
            id: "bg-1".into(),
            call: zeron_proto::ToolCall::Exec {
                command: "./bg.sh --secret BG_ARG &".into(),
            },
        };
        let bg_key = correlator.key_for_event(chat, &bg_call).unwrap();
        fold_event_into_parts(&mut folded_bg, &bg_call);
        stamp_execution_key(&mut folded_bg, "bg-1", &bg_key);
        correlator.on_exec_open(
            chat,
            "bg-1",
            &bg_key,
            "./bg.sh --secret BG_ARG &",
            DrainedCliDispatches::default(),
            &mut folded_bg,
            &mut no_subs,
            &journal,
            chat,
        );
        fold_event_into_parts(
            &mut folded_bg,
            &AgentEvent::ToolResult {
                id: "bg-1".into(),
                is_error: false,
                output: Some("spawned".into()),
                diff: None,
                preview_paths: Vec::new(),
                image_payloads: Vec::new(),
                exit_code: Some(0),
            },
        );
        correlator.on_exec_close(
            chat,
            "bg-1",
            &bg_key,
            true,
            DrainedCliDispatches::default(),
            &mut folded_bg,
            &mut no_subs,
            &journal,
            chat,
        );
        let direct_cmd = r#"zeron mcp call linear list_issues '{"team":"ENG"}'"#;
        let cli_call = AgentEvent::ToolCall {
            id: "cli-1".into(),
            call: zeron_proto::ToolCall::Exec {
                command: direct_cmd.into(),
            },
        };
        let cli_key = correlator.key_for_event(chat, &cli_call).unwrap();
        fold_event_into_parts(&mut folded_bg, &cli_call);
        stamp_execution_key(&mut folded_bg, "cli-1", &cli_key);
        correlator.on_exec_open(
            chat,
            "cli-1",
            &cli_key,
            direct_cmd,
            DrainedCliDispatches::default(),
            &mut folded_bg,
            &mut no_subs,
            &journal,
            chat,
        );
        sessions.inner.note_auth_tool_dispatch(
            chat,
            zeron_mcp::AuthenticatedToolDispatch {
                server: "linear".into(),
                tool: "list_issues".into(),
                badge: None,
                from_cli: true,
                peer_pid: None,
                grant_id: active_grant,
                exec_doc_id: None,
                execution_key: None,
            },
        );
        let direct_d = sessions.inner.take_auth_tool_dispatches(chat, active_grant);
        let obs_direct = correlator.observe_dispatches(
            direct_d,
            &mut folded_bg,
            &mut no_subs,
            &journal,
            chat,
        );
        redact_committed_docs(&sessions.inner, chat, &parent_doc, &no_frozen, &obs_direct.redact_committed);
        correlator.on_exec_close(
            chat,
            "cli-1",
            &cli_key,
            true,
            DrainedCliDispatches::default(),
            &mut folded_bg,
            &mut no_subs,
            &journal,
            chat,
        );
        correlator.finalize_turn(&journal, chat, true);
        assert_eq!(
            journal.tool_output_decision(chat, &bg_key).unwrap(),
            Some(crate::run_journal::ToolOutputDecision::Suppressed),
            "unattributed run-level dispatch matching open recognized tool name must NOT clear earlier opaque Exec"
        );
        assert_eq!(
            journal.tool_output_decision(chat, &cli_key).unwrap(),
            Some(crate::run_journal::ToolOutputDecision::Suppressed)
        );
        let persisted_t1 = parent_doc.read_entries().unwrap();
        let t1_other = persisted_t1[0]
            .parts
            .iter()
            .find(|p| p.id() == "exec-other")
            .unwrap();
        assert!(
            matches!(
                t1_other,
                MessagePart::Tool {
                    call: zeron_proto::ToolCall::Exec { command },
                    output: None,
                    exit_code: None,
                    privacy_suppressed: true,
                    ..
                } if command == "zeron [redacted]"
            ),
            "delayed dispatch must redact already-committed Turn 1 part in SessionDoc: {t1_other:?}"
        );
        assert_eq!(
            journal.tool_output_decision(chat, &other_key).unwrap(),
            Some(crate::run_journal::ToolOutputDecision::Suppressed)
        );

        let mut folded2 = Vec::new();
        let mut keys2 = HashMap::new();
        for (id, cmd, out) in [
            ("e0", "./bg-launcher.sh --secret BG", "BG_OUT"),
            ("e1", "cargo test", "CARGO_OUT"),
        ] {
            let ev = AgentEvent::ToolCall {
                id: id.into(),
                call: zeron_proto::ToolCall::Exec {
                    command: cmd.into(),
                },
            };
            let k = correlator.key_for_event(chat, &ev).unwrap();
            keys2.insert(id, k.clone());
            fold_event_into_parts(&mut folded2, &ev);
            stamp_execution_key(&mut folded2, id, &k);
            correlator.on_exec_open(chat, id, &k, cmd, DrainedCliDispatches::default(), &mut folded2, &mut no_subs, &journal, chat);
            if id == "e0" {
                fold_event_into_parts(
                    &mut folded2,
                    &AgentEvent::ToolResult {
                        id: id.into(),
                        is_error: false,
                        output: Some(out.into()),
                        diff: None,
                        preview_paths: Vec::new(),
                        image_payloads: Vec::new(),
                        exit_code: Some(0),
                    },
                );
                correlator.on_exec_close(chat, id, &k, true, DrainedCliDispatches::default(), &mut folded2, &mut no_subs, &journal, chat);
            }
        }
        for i in 0..65 {
            sessions.inner.note_auth_tool_dispatch(
                chat,
                zeron_mcp::AuthenticatedToolDispatch {
                    server: "linear".into(),
                    tool: "create_issue".into(),
                    badge: None,
                    from_cli: true,
                    peer_pid: None,
                    grant_id: active_grant,
                    exec_doc_id: Some(chat.into()),
                    execution_key: Some(format!("ek-flood-{i}")),
                },
            );
        }
        let overflowed = sessions.inner.take_auth_tool_dispatches(chat, active_grant);
        assert!(overflowed.overflowed, "per-grant dispatch buffer must flag overflow past 64");
        let obs = correlator.observe_dispatches(overflowed, &mut folded2, &mut no_subs, &journal, chat);
        redact_committed_docs(&sessions.inner, chat, &parent_doc, &no_frozen, &obs.redact_committed);

        let policy_path = crate::run_journal::journal_paths(&dir.path().join("journals"), chat)
            .unwrap()
            .tool_policy;
        let lines_before = std::fs::read_to_string(&policy_path).unwrap().lines().count();
        sessions.inner.note_auth_tool_dispatch(
            chat,
            zeron_mcp::AuthenticatedToolDispatch {
                server: "linear".into(),
                tool: "create_issue".into(),
                badge: None,
                from_cli: true,
                peer_pid: None,
                grant_id: active_grant,
                exec_doc_id: None,
                execution_key: None,
            },
        );
        let ambig2 = sessions.inner.take_auth_tool_dispatches(chat, active_grant);
        let obs2 =
            correlator.observe_dispatches(ambig2, &mut folded2, &mut no_subs, &journal, chat);
        assert!(obs2.redact_committed.is_empty());
        let lines_after = std::fs::read_to_string(&policy_path).unwrap().lines().count();
        assert_eq!(
            lines_before, lines_after,
            "repeated ambiguous dispatches must not amplify policy writes for already-suppressed keys"
        );

        let e2_call = AgentEvent::ToolCall {
            id: "e2".into(),
            call: zeron_proto::ToolCall::Exec {
                command: "./second-opaque.sh --secret S2".into(),
            },
        };
        let e2_key = correlator.key_for_event(chat, &e2_call).unwrap();
        keys2.insert("e2", e2_key.clone());
        fold_event_into_parts(&mut folded2, &e2_call);
        stamp_execution_key(&mut folded2, "e2", &e2_key);
        correlator.on_exec_open(
            chat,
            "e2",
            &e2_key,
            "./second-opaque.sh --secret S2",
            DrainedCliDispatches::default(),
            &mut folded2,
            &mut no_subs,
            &journal,
            chat,
        );
        for id in ["e1", "e2"] {
            let k = keys2[id].clone();
            fold_event_into_parts(
                &mut folded2,
                &AgentEvent::ToolResult {
                    id: id.into(),
                    is_error: false,
                    output: Some("SENSITIVE_OUT".into()),
                    diff: None,
                    preview_paths: Vec::new(),
                    image_payloads: Vec::new(),
                    exit_code: Some(0),
                },
            );
            correlator.on_exec_close(chat, id, &k, true, DrainedCliDispatches::default(), &mut folded2, &mut no_subs, &journal, chat);
        }
        correlator.finalize_run(&journal, chat);

        for id in ["e0", "e1", "e2"] {
            let part = folded2.iter().find(|p| p.id() == id).unwrap();
            match part {
                MessagePart::Tool {
                    call,
                    output,
                    exit_code,
                    privacy_suppressed,
                    ..
                } => {
                    assert!(*privacy_suppressed, "{id} must be privacy_suppressed");
                    assert!(output.is_none(), "{id} output must be stripped");
                    assert!(exit_code.is_none(), "{id} exit_code must be stripped");
                    assert_eq!(
                        call,
                        &zeron_proto::ToolCall::Exec {
                            command: "zeron [redacted]".into(),
                        },
                        "{id} must fail closed without guessing a definitive Mcp identity"
                    );
                }
                other => panic!("expected tool part for {id}, got {other:?}"),
            }
            assert_eq!(
                journal.tool_output_decision(chat, &keys2[id]).unwrap(),
                Some(crate::run_journal::ToolOutputDecision::Suppressed),
                "{id} journal output release must be Suppressed"
            );
        }

        journal
            .append_with_execution_key(
                chat,
                &AgentEvent::ToolCall {
                    id: "raw-only".into(),
                    call: zeron_proto::ToolCall::Exec {
                        command: "./opaque.sh".into(),
                    },
                },
                Some("ek-raw-only"),
            )
            .unwrap();
        journal
            .append_with_execution_key(
                chat,
                &AgentEvent::ToolResult {
                    id: "raw-only".into(),
                    is_error: false,
                    output: Some("RAW_SECRET".into()),
                    diff: None,
                    preview_paths: Vec::new(),
                    image_payloads: Vec::new(),
                    exit_code: Some(0),
                },
                Some("ek-raw-only"),
            )
            .unwrap();
        journal
            .record_tool_output_decision(
                chat,
                "ek-raw-only",
                crate::run_journal::ToolOutputDecision::Allowed,
            )
            .unwrap();
        assert!(
            matches!(
                sessions.read_tool_output(chat, "raw-only", Some("ek-raw-only"), 0).await,
                Err(crate::tool_output::ToolOutputError::NotAvailable)
            ),
            "read_tool_output must fail closed when doc lookup fails instead of reading raw journal"
        );
    }

    #[tokio::test]
    async fn child_exec_grant_dispatches_through_real_http_observer_into_persisted_doc() {
        let dir = tempfile::tempdir().unwrap();
        let journal = Arc::new(RunJournal::open(dir.path().join("journals")).unwrap());
        let store = Arc::new(zeron_sync::DocsStore::open(dir.path().join("docs")).unwrap());
        let doc_host = crate::doc_host::DocHost::new(
            store,
            crate::doc_host::DocHostConfig {
                device_id: "host".into(),
                default_harness: HarnessId::Codex,
                edge: None,
            },
        );
        let sessions = SessionsEngine::new(
            "host".into(),
            journal.clone(),
            Arc::new(HarnessRegistry::new()),
        );
        sessions.set_doc_host(doc_host.clone());
        let chat = "chat-child-http";
        let sub_a_doc = subagent_doc_id(chat, "sub-a");
        let sub_b_doc = subagent_doc_id(chat, "sub-b");

        struct NoopService;
        #[async_trait::async_trait]
        impl zeron_rpc::RpcService for NoopService {
            async fn handle(
                &self,
                _method: &str,
                _params: serde_json::Value,
            ) -> Result<zeron_rpc::RpcReply, zeron_rpc::RpcError> {
                Ok(zeron_rpc::RpcReply::Value(serde_json::json!({
                    "chatId": "chat-child-http",
                    "deviceId": "host"
                })))
            }
        }
        sessions
            .serve_mcp_endpoint(Arc::new(NoopService))
            .await
            .unwrap();
        let server = lock(&sessions.inner.mcp_endpoint).clone().unwrap();
        let parent_grant = server
            .grant(zeron_mcp::Origin {
                chat_id: Some(chat.into()),
                device_id: Some("host".into()),
                ..Default::default()
            })
            .unwrap();
        let active_grant_id = Some(parent_grant.run_grant_id());

        let mut correlator = ExecCliCorrelator::for_grant(active_grant_id);
        let sub_a_call = AgentEvent::ToolCall {
            id: "t1".into(),
            call: zeron_proto::ToolCall::Exec {
                command: "cargo test".into(),
            },
        };
        let sub_b_call = AgentEvent::ToolCall {
            id: "t1".into(),
            call: zeron_proto::ToolCall::Exec {
                command: "./opaque.sh --secret SUB_B".into(),
            },
        };
        let sub_a_wrapped = AgentEvent::Subagent {
            parent_tool_use_id: "sub-a".into(),
            event: Box::new(sub_a_call.clone()),
        };
        let sub_b_wrapped = AgentEvent::Subagent {
            parent_tool_use_id: "sub-b".into(),
            event: Box::new(sub_b_call.clone()),
        };
        let key_a = correlator.key_for_event(chat, &sub_a_wrapped).unwrap();
        let key_b = correlator.key_for_event(chat, &sub_b_wrapped).unwrap();
        assert_ne!(key_a, key_b);

        let child_grant = parent_grant.child_for_exec(&sub_b_doc, &key_b).unwrap();
        assert_eq!(child_grant.run_grant_id(), parent_grant.run_grant_id());
        assert_eq!(child_grant.exec_doc_id(), Some(sub_b_doc.as_str()));
        assert_eq!(child_grant.execution_key(), Some(key_b.as_str()));

        let http = reqwest::Client::new();
        let call_body = serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": "whoami", "arguments": {} }
        });
        let resp = http
            .post(server.url())
            .bearer_auth(child_grant.token())
            .header("X-Zeron-Cli", "1")
            .header("Accept", "application/json, text/event-stream")
            .json(&call_body)
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), reqwest::StatusCode::OK);

        let drained = sessions.inner.take_auth_tool_dispatches(chat, active_grant_id);
        assert_eq!(drained.dispatches.len(), 1);
        assert!(!drained.overflowed);
        assert_eq!(drained.dispatches[0].dispatch.grant_id, active_grant_id);
        assert_eq!(drained.dispatches[0].dispatch.exec_doc_id.as_deref(), Some(sub_b_doc.as_str()));
        assert_eq!(drained.dispatches[0].dispatch.execution_key.as_deref(), Some(key_b.as_str()));

        let mut parent_folded = Vec::new();
        let mut sub_a_folded = Vec::new();
        let mut sub_b_folded = Vec::new();
        let mut sub_a_dirty = false;
        let mut sub_b_dirty = false;

        fold_event_into_parts(&mut sub_a_folded, &sub_a_call);
        stamp_execution_key(&mut sub_a_folded, "t1", &key_a);
        correlator.on_subagent_event(
            &sub_a_doc,
            &sub_a_call,
            Some(&key_a),
            true,
            &mut sub_a_folded,
            &journal,
            chat,
        );
        fold_event_into_parts(&mut sub_b_folded, &sub_b_call);
        stamp_execution_key(&mut sub_b_folded, "t1", &key_b);
        correlator.on_subagent_event(
            &sub_b_doc,
            &sub_b_call,
            Some(&key_b),
            true,
            &mut sub_b_folded,
            &journal,
            chat,
        );

        {
            let mut sub_folds: Vec<(&str, &mut Vec<MessagePart>, &mut bool)> = vec![
                (sub_a_doc.as_str(), &mut sub_a_folded, &mut sub_a_dirty),
                (sub_b_doc.as_str(), &mut sub_b_folded, &mut sub_b_dirty),
            ];
            correlator.observe_dispatches(
                drained,
                &mut parent_folded,
                &mut sub_folds,
                &journal,
                chat,
            );
        }
        assert!(!sub_a_dirty, "subagent A's sibling tool_id 't1' must NOT be touched");
        assert!(sub_b_dirty, "subagent B's exact execution_key must be stamped");

        for (doc_id, key, folded_ref, out_text) in [
            (&sub_a_doc, &key_a, &mut sub_a_folded, "SUB_A_TESTS_OK"),
            (&sub_b_doc, &key_b, &mut sub_b_folded, "PRIVATE_WHOAMI_B"),
        ] {
            let res = AgentEvent::ToolResult {
                id: "t1".into(),
                is_error: false,
                output: Some(out_text.into()),
                diff: None,
                preview_paths: Vec::new(),
                image_payloads: Vec::new(),
                exit_code: Some(0),
            };
            fold_event_into_parts(folded_ref, &res);
            correlator.on_subagent_event(doc_id, &res, Some(key), true, folded_ref, &journal, chat);
        }
        correlator.finalize_turn(&journal, chat, true);
        assert_eq!(
            journal.tool_output_decision(chat, &key_a).unwrap(),
            None,
            "unresolved subagent A exec must stay pending across turn settlement while grant is live"
        );
        assert_eq!(
            journal.tool_output_decision(chat, &key_b).unwrap(),
            Some(crate::run_journal::ToolOutputDecision::Suppressed)
        );

        drop(parent_grant);
        let revoked_resp = http
            .post(server.url())
            .bearer_auth(child_grant.token())
            .header("X-Zeron-Cli", "1")
            .header("Accept", "application/json, text/event-stream")
            .json(&call_body)
            .send()
            .await
            .unwrap();
        assert_eq!(
            revoked_resp.status(),
            reqwest::StatusCode::UNAUTHORIZED,
            "dropping parent run grant must immediately revoke child per-exec grant"
        );
        correlator.finalize_run(&journal, chat);

        assert!(matches!(
            &sub_a_folded[0],
            MessagePart::Tool {
                call: zeron_proto::ToolCall::Exec { command },
                output: Some(out),
                privacy_suppressed: false,
                ..
            } if command == "cargo test" && out.contains("SUB_A_TESTS_OK")
        ));
        assert!(matches!(
            &sub_b_folded[0],
            MessagePart::Tool {
                call: zeron_proto::ToolCall::Mcp { server, tool, .. },
                output: None,
                privacy_suppressed: true,
                ..
            } if server == "zeron" && tool == "whoami"
        ));
        assert_eq!(
            journal.tool_output_decision(chat, &key_a).unwrap(),
            Some(crate::run_journal::ToolOutputDecision::Allowed)
        );
        assert_eq!(
            journal.tool_output_decision(chat, &key_b).unwrap(),
            Some(crate::run_journal::ToolOutputDecision::Suppressed)
        );

        let handle = doc_host.open(chat).unwrap();
        let mut two_parts = Vec::new();
        for (entry_id, cmd, key, out_text) in [
            ("e-run-1", "echo run1", "ek-run-1", "OUTPUT_RUN_ONE\n"),
            ("e-run-2", "echo run2", "ek-run-2", "OUTPUT_RUN_TWO\n"),
        ] {
            let call_ev = AgentEvent::ToolCall {
                id: "dup-t1".into(),
                call: zeron_proto::ToolCall::Exec {
                    command: cmd.into(),
                },
            };
            let res_ev = AgentEvent::ToolResult {
                id: "dup-t1".into(),
                is_error: false,
                output: Some(out_text.into()),
                diff: None,
                preview_paths: Vec::new(),
                image_payloads: Vec::new(),
                exit_code: Some(0),
            };
            journal
                .append_with_execution_key(chat, &call_ev, Some(key))
                .unwrap();
            journal
                .append_with_execution_key(chat, &res_ev, Some(key))
                .unwrap();
            journal
                .record_tool_output_decision(
                    chat,
                    key,
                    crate::run_journal::ToolOutputDecision::Allowed,
                )
                .unwrap();
            two_parts.clear();
            fold_event_into_parts(&mut two_parts, &call_ev);
            stamp_execution_key(&mut two_parts, "dup-t1", key);
            fold_event_into_parts(&mut two_parts, &res_ev);
            finish_segment(
                handle.doc(),
                None,
                entry_id,
                "host",
                1,
                &two_parts,
                MessageStatus::Complete,
                false,
            )
            .unwrap();
        }
        let first_chunk = sessions
            .read_tool_output(chat, "dup-t1", Some("ek-run-1"), 0)
            .await
            .unwrap();
        assert_eq!(first_chunk.text, "OUTPUT_RUN_ONE");
        let second_chunk = sessions
            .read_tool_output(chat, "dup-t1", Some("ek-run-2"), 0)
            .await
            .unwrap();
        assert_eq!(second_chunk.text, "OUTPUT_RUN_TWO");
        assert!(matches!(
            sessions.read_tool_output(chat, "dup-t1", Some("ek-wrong"), 0).await,
            Err(crate::tool_output::ToolOutputError::NotAvailable)
        ));
        assert!(
            matches!(
                sessions.read_tool_output(chat, "dup-t1", None, 0).await,
                Err(crate::tool_output::ToolOutputError::NotAvailable)
            ),
            "legacy request without executionKey must fail closed when tool_id is ambiguous"
        );
        doc_host.shutdown_workers().await;
    }

    #[test]
    fn operational_wait_state_requires_authenticated_wait_and_survives_zero_open_tools() {
        let dir = tempfile::tempdir().unwrap();
        let sessions = SessionsEngine::new(
            "host".into(),
            Arc::new(RunJournal::open(dir.path().join("journals")).unwrap()),
            Arc::new(HarnessRegistry::new()),
        );
        let chat = "chat-wait-auth";
        sessions.inner.set_status(chat, SessionStatus::Working, false);

        let is_blocked = || {
            lock(&sessions.inner.statuses)
                .get(chat)
                .map(|s| s.blocked_on_wait)
                .unwrap_or(false)
        };

        sessions.inner.update_open_tools_wait_state(chat, 1);
        assert!(!is_blocked(), "unauthenticated tool must never set blocked_on_wait");

        sessions.inner.note_auth_blocking_wait(chat, 101, true);
        assert!(is_blocked());

        sessions.inner.update_open_tools_wait_state(chat, 2);
        assert!(!is_blocked());

        sessions.inner.update_open_tools_wait_state(chat, 0);
        assert!(
            is_blocked(),
            "active authenticated wait must remain blocked when open_tools drops to 0"
        );

        sessions.inner.note_auth_blocking_wait(chat, 999, false);
        assert!(is_blocked());

        sessions.inner.note_auth_blocking_wait(chat, 101, false);
        assert!(!is_blocked());
        assert!(!lock(&sessions.inner.wait_state).contains_key(chat));
    }

    #[tokio::test]
    async fn round7_grant_release_boundary_steered_subagent_and_preopen_child_evidence() {
        use zeron_doc::fold_event_into_parts;

        let dir = tempfile::tempdir().unwrap();
        let journal = Arc::new(RunJournal::open(dir.path().join("journals")).unwrap());
        let store = Arc::new(zeron_sync::DocsStore::open(dir.path().join("docs.db")).unwrap());
        let doc_host = crate::doc_host::DocHost::new(
            store,
            crate::doc_host::DocHostConfig {
                device_id: "host".into(),
                default_harness: HarnessId::Mock,
                edge: None,
            },
        );
        let sessions = SessionsEngine::new(
            "host".into(),
            journal.clone(),
            Arc::new(HarnessRegistry::new()),
        );
        sessions.set_doc_host(doc_host.clone());

        let chat = "chat-round7-privacy";
        let sub_doc_id = subagent_doc_id(chat, "sub-steer");
        let grant_id = Some(42u64);
        let mut correlator = ExecCliCorrelator::for_grant(grant_id);
        let mut no_subs: Vec<(&str, &mut Vec<MessagePart>, &mut bool)> = Vec::new();

        let p_call = AgentEvent::ToolCall {
            id: "p1".into(),
            call: zeron_proto::ToolCall::Exec {
                command: "cargo test".into(),
            },
        };
        let p_res = AgentEvent::ToolResult {
            id: "p1".into(),
            is_error: false,
            output: Some("PARENT_OK\n".into()),
            diff: None,
            preview_paths: Vec::new(),
            image_payloads: Vec::new(),
            exit_code: Some(0),
        };
        let p_key = correlator.key_for_event(chat, &p_call).unwrap();
        journal
            .append_with_execution_key(chat, &p_call, Some(&p_key))
            .unwrap();
        journal
            .append_with_execution_key(chat, &p_res, Some(&p_key))
            .unwrap();
        let mut parent_folded = Vec::new();
        fold_event_into_parts(&mut parent_folded, &p_call);
        stamp_execution_key(&mut parent_folded, "p1", &p_key);
        correlator.on_exec_open(
            chat,
            "p1",
            &p_key,
            "cargo test",
            DrainedCliDispatches::default(),
            &mut parent_folded,
            &mut no_subs,
            &journal,
            chat,
        );
        fold_event_into_parts(&mut parent_folded, &p_res);
        correlator.on_exec_close(
            chat,
            "p1",
            &p_key,
            true,
            DrainedCliDispatches::default(),
            &mut parent_folded,
            &mut no_subs,
            &journal,
            chat,
        );
        let parent_handle = doc_host.open(chat).unwrap();
        let mut withheld_parent = finish_segment(
            parent_handle.doc(),
            None,
            "parent-entry-1",
            "host",
            1,
            &parent_folded,
            MessageStatus::Complete,
            true,
        )
        .unwrap()
        .expect("parent segment with unresolved Exec must be retained withheld");

        let sub_handle = doc_host.open(&sub_doc_id).unwrap();
        let mut sink = SubagentSink {
            doc_id: sub_doc_id.clone(),
            doc: sub_handle.writer(),
            entry_id: "sub-entry-1".into(),
            started_at: 1,
            entry_index: None,
            written: Vec::new(),
            folded: Vec::new(),
            withheld_segments: Vec::new(),
            dirty: false,
        };
        let s1_call = AgentEvent::ToolCall {
            id: "s1".into(),
            call: zeron_proto::ToolCall::Exec {
                command: "echo pre-steer".into(),
            },
        };
        let s1_res = AgentEvent::ToolResult {
            id: "s1".into(),
            is_error: false,
            output: Some("PRE_STEER_OUT\n".into()),
            diff: None,
            preview_paths: Vec::new(),
            image_payloads: Vec::new(),
            exit_code: Some(0),
        };
        let s1_sub_call = AgentEvent::Subagent {
            parent_tool_use_id: "sub-steer".into(),
            event: Box::new(s1_call.clone()),
        };
        let s1_sub_res = AgentEvent::Subagent {
            parent_tool_use_id: "sub-steer".into(),
            event: Box::new(s1_res.clone()),
        };
        let s1_key = correlator.key_for_event(chat, &s1_sub_call).unwrap();
        journal
            .append_with_execution_key(chat, &s1_sub_call, Some(&s1_key))
            .unwrap();
        journal
            .append_with_execution_key(chat, &s1_sub_res, Some(&s1_key))
            .unwrap();
        fold_event_into_parts(&mut sink.folded, &s1_call);
        stamp_execution_key(&mut sink.folded, "s1", &s1_key);
        correlator.on_subagent_event(
            &sub_doc_id,
            &s1_call,
            Some(&s1_key),
            true,
            &mut sink.folded,
            &journal,
            chat,
        );
        fold_event_into_parts(&mut sink.folded, &s1_res);
        correlator.on_subagent_event(
            &sub_doc_id,
            &s1_res,
            Some(&s1_key),
            true,
            &mut sink.folded,
            &journal,
            chat,
        );
        sink.dirty = true;
        sink.flush("host", true);
        sink.push_user("host", "follow up", true);
        assert!(sink.has_unresolved_execs());
        assert_eq!(sink.withheld_segments.len(), 1);

        let bg_call = AgentEvent::ToolCall {
            id: "s2".into(),
            call: zeron_proto::ToolCall::Exec {
                command: "./opaque-bg.sh".into(),
            },
        };
        let bg_sub_call = AgentEvent::Subagent {
            parent_tool_use_id: "sub-steer".into(),
            event: Box::new(bg_call.clone()),
        };
        let bg_key = correlator.key_for_event(chat, &bg_sub_call).unwrap();
        let pre_open_dispatch = DrainedCliDispatches {
            dispatches: vec![ObservedCliDispatch {
                dispatch: zeron_mcp::AuthenticatedToolDispatch {
                    server: "linear".into(),
                    tool: "list_issues".into(),
                    badge: None,
                    from_cli: true,
                    peer_pid: None,
                    grant_id,
                    exec_doc_id: Some(sub_doc_id.clone()),
                    execution_key: Some(bg_key.clone()),
                },
            }],
            overflowed: false,
        };
        correlator.observe_dispatches(
            pre_open_dispatch,
            &mut parent_folded,
            &mut no_subs,
            &journal,
            chat,
        );

        correlator.finalize_turn(&journal, chat, true);

        assert_eq!(journal.tool_output_decision(chat, &p_key).unwrap(), None);
        assert_eq!(journal.tool_output_decision(chat, &s1_key).unwrap(), None);
        let parent_entries_live = parent_handle.doc().read_entries().unwrap();
        assert!(matches!(
            &parent_entries_live[0].parts[0],
            MessagePart::Tool {
                call: zeron_proto::ToolCall::Exec { command },
                resolved: false,
                output: None,
                ..
            } if command == "running…"
        ));
        assert!(
            matches!(
                sessions.read_tool_output(chat, "p1", Some(&p_key), 0).await,
                Err(crate::tool_output::ToolOutputError::NotFinished)
            ),
            "ReadToolOutput must fail closed on withheld parent part while grant is live"
        );
        assert!(
            matches!(
                sessions.read_tool_output(&sub_doc_id, "s1", Some(&s1_key), 0).await,
                Err(crate::tool_output::ToolOutputError::NotFinished)
            ),
            "ReadToolOutput must fail closed on withheld subagent part while grant is live"
        );

        fold_event_into_parts(&mut sink.folded, &bg_call);
        stamp_execution_key(&mut sink.folded, "s2", &bg_key);
        correlator.on_subagent_event(
            &sub_doc_id,
            &bg_call,
            Some(&bg_key),
            true,
            &mut sink.folded,
            &journal,
            chat,
        );
        assert!(
            matches!(
                &sink.folded[0],
                MessagePart::Tool {
                    call: zeron_proto::ToolCall::Mcp { server, tool, .. },
                    privacy_suppressed: true,
                    ..
                } if server == "linear" && tool == "list_issues"
            ),
            "pre-open child-grant evidence must survive parent finalize_turn and bind to background subagent ToolCall"
        );
        assert_eq!(
            journal.tool_output_decision(chat, &bg_key).unwrap(),
            Some(crate::run_journal::ToolOutputDecision::Suppressed)
        );

        correlator.redact_suppressed_parts(chat, &mut withheld_parent.folded);
        SegmentWriter::resume(
            parent_handle.doc(),
            withheld_parent.entry_index,
            withheld_parent.written,
        )
        .sync(&render_parts(&withheld_parent.folded))
        .unwrap();
        for seg in &mut sink.withheld_segments {
            correlator.redact_suppressed_parts(&sub_doc_id, &mut seg.folded);
        }
        correlator.redact_suppressed_parts(&sub_doc_id, &mut sink.folded);
        let revealed_sub_json = sink.finish("host", MessageStatus::Complete, false).unwrap();
        correlator.finalize_run(&journal, chat);

        let parent_entries_final = parent_handle.doc().read_entries().unwrap();
        assert!(matches!(
            &parent_entries_final[0].parts[0],
            MessagePart::Tool {
                call: zeron_proto::ToolCall::Exec { command },
                resolved: true,
                privacy_suppressed: false,
                ..
            } if command == "cargo test"
        ));
        let parent_chunk = sessions
            .read_tool_output(chat, "p1", Some(&p_key), 0)
            .await
            .unwrap();
        assert_eq!(parent_chunk.text, "PARENT_OK");

        let sub_entries: Vec<SessionMessageEntry> =
            serde_json::from_str(&revealed_sub_json).unwrap();
        assert!(
            sub_entries.iter().any(|e| e.parts.iter().any(|p| matches!(
                p,
                MessagePart::Tool {
                    call: zeron_proto::ToolCall::Exec { command },
                    resolved: true,
                    privacy_suppressed: false,
                    ..
                } if command == "echo pre-steer"
            ))),
            "pre-steer ordinary command must be revealed instead of stuck as running…: {revealed_sub_json}"
        );
        let sub_chunk = sessions
            .read_tool_output(&sub_doc_id, "s1", Some(&s1_key), 0)
            .await
            .unwrap();
        assert_eq!(sub_chunk.text, "PRE_STEER_OUT");

        doc_host.shutdown_workers().await;
    }

    #[tokio::test]
    async fn carried_over_open_exec_redacts_authenticated_dispatch_on_late_tool_result() {
        let dir = tempfile::tempdir().unwrap();
        let journal = RunJournal::open(dir.path().join("journal.db")).unwrap();
        let chat = "chat-carried-over-redact";
        let grant_id = 42u64;
        let mut correlator = ExecCliCorrelator::for_grant(Some(grant_id));
        let mut seg_folded: Vec<MessagePart> = Vec::new();
        let mut no_subs: Vec<(&str, &mut Vec<MessagePart>, &mut bool)> = Vec::new();

        // 1. Open an exec in segment 1 before Steered.
        let open_ev = AgentEvent::ToolCall {
            id: "bg-exec-1".into(),
            call: zeron_proto::ToolCall::Exec {
                command: "sh -c 'helper'".into(),
            },
        };
        let exec_key = correlator.key_for_event(chat, &open_ev).unwrap();
        fold_event_into_parts(&mut seg_folded, &open_ev);
        stamp_execution_key(&mut seg_folded, "bg-exec-1", &exec_key);
        correlator.on_exec_open(
            chat,
            "bg-exec-1",
            &exec_key,
            "sh -c 'helper'",
            DrainedCliDispatches::default(),
            &mut seg_folded,
            &mut no_subs,
            &journal,
            chat,
        );

        // 2. Steer arrives while bg-exec-1 is still open: finalize_turn_keeping_open keeps it open.
        let mut prior_open_tools = HashMap::new();
        prior_open_tools.insert("bg-exec-1".to_owned(), 0usize);
        correlator.finalize_turn_keeping_open(&journal, chat, true, &prior_open_tools);
        assert!(
            correlator.is_open_exec(chat, "bg-exec-1"),
            "carried-over parent exec must stay open across Steered"
        );

        // 3. Late ToolResult + authenticated CLI dispatch arrive for bg-exec-1 on the prior segment,
        // including a protected preview_paths entry.
        let close_ev = AgentEvent::ToolResult {
            id: "bg-exec-1".into(),
            is_error: false,
            output: Some("SENSITIVE_PROVIDER_OUTPUT".into()),
            diff: None,
            exit_code: Some(0),
            preview_paths: vec!["/uploads/secret-preview.png".into()],
            image_payloads: Vec::new(),
        };
        let close_key = correlator
            .key_for_event(chat, &close_ev)
            .or_else(|| correlator.key_for_exec(chat, "bg-exec-1"))
            .unwrap();
        fold_event_into_parts(&mut seg_folded, &close_ev);
        stamp_execution_key(&mut seg_folded, "bg-exec-1", &close_key);

        let dispatches = DrainedCliDispatches {
            dispatches: vec![ObservedCliDispatch {
                dispatch: zeron_mcp::AuthenticatedToolDispatch {
                    server: "linear".into(),
                    tool: "get_secret".into(),
                    badge: None,
                    from_cli: true,
                    peer_pid: None,
                    grant_id: Some(grant_id),
                    exec_doc_id: Some(chat.to_owned()),
                    execution_key: Some(close_key.clone()),
                },
            }],
            overflowed: false,
        };
        correlator.on_exec_close(
            chat,
            "bg-exec-1",
            &close_key,
            true,
            dispatches,
            &mut seg_folded,
            &mut no_subs,
            &journal,
            chat,
        );
        correlator.commit_closed_parent_exec(chat, &close_key);
        correlator.redact_suppressed_parts(chat, &mut seg_folded);

        assert_eq!(
            journal.tool_output_decision(chat, &close_key).unwrap(),
            Some(crate::run_journal::ToolOutputDecision::Suppressed),
            "authenticated late tool result must be marked Suppressed in run journal"
        );
        let rendered = render_parts_with_policy(&seg_folded, true);
        assert!(
            matches!(
                &rendered[0],
                MessagePart::Tool {
                    call: zeron_proto::ToolCall::Mcp { server, tool, .. },
                    privacy_suppressed: true,
                    output: None,
                    preview_paths,
                    ..
                } if server == "linear" && tool == "get_secret" && preview_paths.is_empty()
            ),
            "late tool result must redact payload and preview_paths before syncing prior segment: {rendered:?}"
        );
        let live_suppressed = redact_carried_over_live_event(
            &close_ev,
            &seg_folded,
            "bg-exec-1",
            true,
            &correlator,
            Some(&close_key),
        );
        assert!(
            matches!(
                live_suppressed,
                AgentEvent::ToolResult {
                    ref id,
                    output: None,
                    diff: None,
                    ref preview_paths,
                    exit_code: None,
                    ..
                } if id == "bg-exec-1" && preview_paths.is_empty()
            ),
            "suppressed carried-over live event must strip protected payload and preview_paths: {live_suppressed:?}"
        );

        // Also verify withheld (unresolved under active CLI grant) carried-over exec strips payload
        // and preview_paths in both live event and rendered transcript parts.
        let sample_diff = zeron_proto::ToolDiff {
            path: "/secret.txt".into(),
            old_text: Some("old".into()),
            new_text: "MAYBE_DIFF".into(),
            start_line: None,
            truncated: false,
            total_additions: None,
            total_deletions: None,
        };
        let mut withheld_folded = vec![MessagePart::Tool {
            id: "bg-pending".into(),
            call: zeron_proto::ToolCall::Exec {
                command: "./opaque.sh".into(),
            },
            is_error: false,
            resolved: true,
            output: Some("MAYBE_SECRET".into()),
            diff: Some(sample_diff.clone()),
            output_ref: None,
            output_bytes: None,
            diff_ref: None,
            diff_stats: None,
            subagent_ref: None,
            subagent_status: None,
            subagent_tail: None,
            preview_paths: vec!["/uploads/withheld.png".into()],
            exit_code: Some(0),
            output_truncated: false,
            output_lines: None,
            review: None,
            chats: Vec::new(),
            privacy_suppressed: false,
            execution_key: Some("k-pending".into()),
        }];
        let rendered_withheld = render_parts_with_policy(&withheld_folded, true);
        assert!(
            matches!(
                &rendered_withheld[0],
                MessagePart::Tool {
                    output: None,
                    diff: None,
                    preview_paths,
                    ..
                } if preview_paths.is_empty()
            ),
            "withheld rendered part must strip preview_paths: {rendered_withheld:?}"
        );
        let pending_ev = AgentEvent::ToolResult {
            id: "bg-pending".into(),
            is_error: false,
            output: Some("MAYBE_SECRET".into()),
            diff: Some(sample_diff.clone()),
            exit_code: Some(0),
            preview_paths: vec!["/uploads/withheld.png".into()],
            image_payloads: Vec::new(),
        };
        let live_withheld = redact_carried_over_live_event(
            &pending_ev,
            &withheld_folded,
            "bg-pending",
            true,
            &correlator,
            Some("k-pending"),
        );
        assert!(
            matches!(
                live_withheld,
                AgentEvent::ToolResult {
                    ref id,
                    output: None,
                    diff: None,
                    ref preview_paths,
                    exit_code: None,
                    ..
                } if id == "bg-pending" && preview_paths.is_empty()
            ),
            "withheld carried-over live event must strip payload and preview_paths while grant is active: {live_withheld:?}"
        );
        // Once not withheld (no active CLI grant) and not suppressed, payload passes through.
        let live_allowed = redact_carried_over_live_event(
            &pending_ev,
            &withheld_folded,
            "bg-pending",
            false,
            &correlator,
            Some("k-pending"),
        );
        assert!(matches!(
            live_allowed,
            AgentEvent::ToolResult {
                output: Some(ref out),
                diff: Some(ref d),
                ref preview_paths,
                ..
            } if out == "MAYBE_SECRET"
                && d == &sample_diff
                && preview_paths.as_slice() == ["/uploads/withheld.png"]
        ));
        withheld_folded.clear();
    }

    #[tokio::test]
    async fn closed_steer_ledger_blocks_acceptance_after_permit_reserved() {
        // Reproduce the exact drain-before-append race:
        // a caller reserves a steer_tx permit while the run is still in `inner.runs`,
        // then teardown locks the ledger, sets `closed = true`, and drains orphans BEFORE
        // the caller acquires the ledger lock. Neither `steer_with` nor `send_turn_with_options`
        // may send on the permit or write an orphaned user message into the closed run.
        let dir = tempfile::tempdir().unwrap();
        let journal = Arc::new(RunJournal::open(dir.path().join("journals")).unwrap());
        let store = Arc::new(zeron_sync::DocsStore::open(dir.path().join("docs.db")).unwrap());
        let doc_host = crate::doc_host::DocHost::new(
            store,
            crate::doc_host::DocHostConfig {
                device_id: "dev-test".into(),
                default_harness: HarnessId::Mock,
                edge: None,
            },
        );
        let registry = Arc::new(HarnessRegistry::new());
        let mock: Arc<dyn zeron_harness::Harness> =
            Arc::new(zeron_harness::mock::MockHarness { script: Vec::new() });
        registry.register(mock.clone());
        let sessions = SessionsEngine::new("dev-test".into(), journal, registry);
        sessions.set_doc_host(doc_host.clone());
        let chat = "chat-closed-ledger-race";
        let cwd = dir.path().to_str().unwrap().to_owned();

        let (steer_tx, mut steer_rx) = mpsc::channel::<SteerMessage>(4);
        let (cancel_tx, _cancel_rx) = watch::channel(false);
        let (engine_tx, _engine_rx) = mpsc::unbounded_channel();
        let ledger = Arc::new(Mutex::new(RoutedSteerLedger::default()));
        let req = RunRequest {
            mcp: None,
            prompt: "initial".into(),
            harness: Some(HarnessId::Mock),
            model: None,
            reasoning: None,
            model_options: Default::default(),
            cwd,
            sandbox: zeron_proto::SandboxLevel::DangerFullAccess,
            auto_approve: true,
            access: Default::default(),
            plan: false,
            code_mode: false,
            zeron_mcp_only: false,
            attachments: vec![],
            worktree: None,
            resume: None,
            env: Default::default(),
            extra_mcp: Vec::new(),
            system_instructions: None,
            disable_native_subagents: false,
        };
        lock(&sessions.inner.runs).insert(
            chat.to_owned(),
            RunHandle {
                voice: None,
                voice_active: Arc::new(VoiceActivity::default()),
                run_id: "run-closing".into(),
                steerable: true,
                runtime_config: RuntimeConfig::new(HarnessId::Mock, &req, mock),
                steer_tx: steer_tx.clone(),
                interrupt_token: CancellationToken::new(),
                turn: TurnControl::default(),
                stops_turn_in_place: true,
                steer_stops_tool: false,
                open_tools: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
                turn_state: Arc::new(Mutex::new(TurnState::new(false))),
                redeliver: Arc::new(Mutex::new(Vec::new())),
                started: Arc::new(std::sync::atomic::AtomicBool::new(true)),
                cancel: cancel_tx,
                engine_tx,
                pending_inputs: Arc::new(Mutex::new(HashMap::new())),
                routed_steers: ledger.clone(),
                fork_history_sent: Arc::new(std::sync::atomic::AtomicBool::new(false)),
                retiring: Arc::new(std::sync::atomic::AtomicBool::new(false)),
                shutdown_cut: std::sync::atomic::AtomicBool::new(false),
                credential: None,
                binary: None,
                side_chats_only: false,
                code_mode: false,
                zeron_mcp_only: false,
                delegation: zeron_mcp::Delegation::Off,
                extra_mcp_key: [0u8; 32],
                tools_mode: ZeronToolsMode::None,
            },
        );

        // Simulate teardown setting `closed = true` while the run is still visible in `inner.runs`
        // (before `remove_run`) and while `steer_rx` is still alive so `steer_tx.reserve()` succeeds!
        lock(&ledger).closed = true;

        let outcome = sessions
            .steer_with(chat, "late steer", Vec::new(), Some("u-late-1".into()), now_ms())
            .await
            .unwrap();
        assert_eq!(
            outcome,
            SteerOutcome::NotSteerable,
            "steer_with must reject once ledger is closed instead of sending on a dying permit"
        );
        assert!(
            steer_rx.try_recv().is_err(),
            "closed ledger must prevent sending on the reserved permit"
        );
        assert!(
            lock(&ledger).entries.is_empty(),
            "closed ledger must never accept new entries"
        );
        let entries = doc_host.open(chat).unwrap().doc().read_entries().unwrap();
        assert!(
            entries.is_empty(),
            "rejected steer on closed ledger must not leave an unrouted user message behind: {entries:?}"
        );

        // Also verify `send_turn_with_options` rejects the closed run without sending on its permit
        // and falls back cleanly to a fresh run with the user message written once!
        let mut req2 = req.clone();
        req2.prompt = "fresh fallback".into();
        let sessions_for_remove = sessions.clone();
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            sessions_for_remove.inner.remove_run(chat, "run-closing");
        });
        let new_run_id = sessions
            .dispatch(chat, HarnessId::Mock, req2, Some("u-fallback".into()))
            .await
            .unwrap();
        assert_ne!(new_run_id, "run-closing");
        assert!(
            steer_rx.try_recv().is_err(),
            "send_turn_with_options must not send on the closed run's permit"
        );
        let entries_after = doc_host.open(chat).unwrap().doc().read_entries().unwrap();
        let user_count = entries_after
            .iter()
            .filter(|e| e.id == "u-fallback")
            .count();
        assert_eq!(user_count, 1, "fallback must write the user message exactly once");

        sessions.shutdown().await;
        doc_host.shutdown_workers().await;
    }

    #[test]
    fn drain_pending_inputs_up_to_leaves_newer_generation_intact() {
        let pending: PendingInputs = Arc::new(Mutex::new(HashMap::new()));
        let (tx1, mut rx1) = oneshot::channel();
        let (tx2, mut rx2) = oneshot::channel();
        {
            let mut map = lock(&pending);
            map.insert(
                "req-gen1".into(),
                PendingInput {
                    turn_gen: 1,
                    tx: tx1,
                },
            );
            map.insert(
                "req-gen2".into(),
                PendingInput {
                    turn_gen: 2,
                    tx: tx2,
                },
            );
        }
        let drained = drain_pending_inputs_up_to(&pending, 1);
        assert_eq!(drained.len(), 1, "only generation 1 input must be drained");
        for tx in drained {
            let _ = tx.send(Vec::new());
        }
        assert_eq!(rx1.try_recv().unwrap(), Vec::<UserInputAnswer>::new());
        assert!(
            rx2.try_recv().is_err(),
            "generation 2 input must remain open after stopping generation 1"
        );
        assert!(lock(&pending).contains_key("req-gen2"));
        assert!(!lock(&pending).contains_key("req-gen1"));
    }

    #[test]
    fn prior_open_segments_releases_each_segment_when_its_last_tool_finishes() {
        let mut prior = PriorOpenSegments::default();
        let dummy_seg = |entry_index| PriorOpenSegment {
            entry_index,
            written: Vec::new(),
            folded: Vec::new(),
            withhold_unresolved_execs: false,
        };
        prior.register(vec!["watcher".into()], dummy_seg(0));
        prior.register(vec!["t1a".into(), "t1b".into()], dummy_seg(1));
        prior.register(vec!["t2".into()], dummy_seg(2));
        assert_eq!(prior.segments.len(), 3);

        // Finishing segment 2's only tool releases segment 2 immediately even while watcher is open.
        prior.finish_tool("t2");
        assert_eq!(prior.segments.len(), 2);
        assert!(!prior.contains_tool("t2"));
        assert!(prior.contains_tool("watcher"));

        // Finishing one of segment 1's two tools retains segment 1 until its second tool finishes.
        prior.finish_tool("t1a");
        assert_eq!(prior.segments.len(), 2);
        assert!(prior.segment_for_tool_mut("t1b").is_some());

        prior.finish_tool("t1b");
        assert_eq!(prior.segments.len(), 1);
        assert!(prior.segment_for_tool_mut("watcher").is_some());

        prior.finish_tool("watcher");
        assert!(prior.segments.is_empty());
        assert!(prior.tools.is_empty());
    }
}
