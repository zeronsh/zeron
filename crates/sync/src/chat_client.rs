use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use futures::future::BoxFuture;
use tokio::sync::{broadcast, mpsc, oneshot, watch};
use tokio_tungstenite::tungstenite::Message as WsMessage;

use crate::chat_frames::{self as wire, frame_type};
use crate::types::{StaticUrl, SyncError, UrlProvider};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
const HELLO_DEADLINE: Duration = Duration::from_secs(15);
const BACKFILL_DEADLINE: Duration = Duration::from_secs(120);
const PROBE_DEADLINE: Duration = Duration::from_secs(10);
const BACKOFF_BASE: Duration = Duration::from_millis(250);
const BACKOFF_CAP: Duration = Duration::from_secs(16);
const STABLE_RESET: Duration = Duration::from_secs(30);
const OFFLINE_PARK_RECHECK: Duration = Duration::from_secs(30);
const PROBE_QUIET_DEFAULT: Duration = Duration::from_secs(900);
const CHECKPOINT_FETCH_DEADLINE: Duration = Duration::from_secs(300);
const QUOTA_RETRY: Duration = Duration::from_secs(5);
const HTTP_THROTTLE_BASE: Duration = Duration::from_secs(5);
const HTTP_THROTTLE_MIN: Duration = Duration::from_secs(1);
const HTTP_THROTTLE_CAP: Duration = Duration::from_secs(60);
pub const MAX_PUSH_BYTES: usize = 1024 * 1024 - 4096;

#[derive(Clone, Copy, Debug)]
pub struct ChatTuning {
    pub probe_quiet: Duration,
}

impl Default for ChatTuning {
    fn default() -> Self {
        Self {
            probe_quiet: PROBE_QUIET_DEFAULT,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChatEvent {
    Connected,
    CaughtUp { head_seq: u64 },
    Applied,
    Disconnected,
    Presence,
    ServerReset,
    PushRejected,
    CommentEvent {
        op: String,
        comment: zeron_proto::SessionComment,
    },
    CommentsSync {
        head_seq: u64,
        comments: Vec<zeron_proto::SessionComment>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowImportOutcome {
    Applied,
    PendingDependencies,
}

pub trait ChatDocSink: Send + Sync + 'static {
    fn cursor_is_verified(&self) -> bool {
        false
    }
    fn reset_cursor(&self, _cursor: u64) {}

    fn pending_updates(&self) -> Result<Vec<(String, Vec<u8>)>, String> {
        Ok(Vec::new())
    }
    fn persist_update(&self, _batch_id: &str, _bytes: &[u8]) -> Result<(), String> {
        Ok(())
    }
    fn on_update_persisted(&self) {}
    fn acknowledge_update(&self, _batch_id: &str) -> Result<(), String> {
        Ok(())
    }
    fn reject_update(&self, _batch_id: &str) -> Result<(), String> {
        Ok(())
    }
    fn park_undurable_updates(&self, _updates: Vec<(String, Vec<u8>)>) {}
    fn resume_after_rejection(&self) {}

    fn apply_row(&self, bytes: &[u8], cursor: u64) -> RowImportOutcome;
    fn apply_replay_row(&self, bytes: &[u8], cursor: u64) -> RowImportOutcome {
        self.apply_row(bytes, cursor)
    }
    fn apply_checkpoint(&self, bytes: &[u8], cursor: u64) -> Result<(), String>;
    fn contains_frontier(&self, frontier: &[u8]) -> bool;
    fn observe_checkpoint_frontier(&self, _frontier: &[u8]) {}
    fn advance_cursor(&self, cursor: u64);

    fn relay_version(&self) -> Option<Vec<u8>> {
        None
    }
    fn relay_lacks(&self, _version: &[u8]) -> bool {
        false
    }
    fn relay_behind(&self, _version: &[u8]) -> bool {
        false
    }
    fn relay_export(&self, _since: &[u8]) -> Option<Vec<u8>> {
        None
    }
    fn relay_import(&self, _bytes: &[u8], _history: bool) -> crate::chat_relay::RelayImport {
        crate::chat_relay::RelayImport::Applied
    }
    fn relay_durable(&self) -> bool {
        true
    }
    fn relay_defer_checkpoint(&self) -> bool {
        false
    }
}

pub trait CheckpointFetcher: Send + Sync + 'static {
    fn fetch(&self) -> BoxFuture<'static, Result<Vec<u8>, SyncError>>;
}

pub trait ChatTransport: Send + Sync + 'static {
    fn fetch_rows(&self, after: u64) -> BoxFuture<'static, Result<Vec<u8>, SyncError>>;
    fn fetch_rows_fallback(&self, after: u64) -> BoxFuture<'static, Result<Vec<u8>, SyncError>> {
        self.fetch_rows(after)
    }
    fn push(
        &self,
        batch_id: String,
        bytes: Vec<u8>,
    ) -> BoxFuture<'static, Result<String, SyncError>>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CatchUpPlan {
    RowsOnly { after: u64 },
    CheckpointThenRows { after: u64 },
}

pub fn plan_catch_up(
    cursor: u64,
    state: &wire::StateHeader,
    frontier_contained: bool,
) -> CatchUpPlan {
    let cursor = if cursor > state.head_seq { 0 } else { cursor };
    if state.checkpoint_size == 0 {
        return CatchUpPlan::RowsOnly { after: cursor };
    }
    if frontier_contained {
        CatchUpPlan::RowsOnly {
            after: cursor.max(state.checkpoint_seq),
        }
    } else {
        CatchUpPlan::CheckpointThenRows {
            after: state.checkpoint_seq,
        }
    }
}

pub(crate) struct BinPipe {
    pub(crate) tx: mpsc::Sender<Vec<u8>>,
    pub(crate) rx: mpsc::Receiver<Vec<u8>>,
}

pub(crate) trait BinConnector: Send + Sync + 'static {
    fn connect(&self) -> BoxFuture<'static, Result<BinPipe, SyncError>>;
}

struct WsBinConnector {
    url: Arc<dyn UrlProvider>,
}

impl BinConnector for WsBinConnector {
    fn connect(&self) -> BoxFuture<'static, Result<BinPipe, SyncError>> {
        let provider = self.url.clone();
        Box::pin(async move {
            let budget = crate::budget::shared().stats();
            tracing::debug!(sockets = budget.sockets, socket_limit = budget.socket_limit, socket_waiting = budget.socket_waiting, "chat2 dial: waiting for a socket slot");
            let socket_permit = crate::budget::shared().socket().await?;
            let dial_permit = crate::budget::shared().dial().await?;
            tracing::debug!("chat2 dial: slots held; getting the token");
            let url = provider.url().await?;
            tracing::debug!("chat2 dial: connecting");
            let ws = crate::dial::connect_ws(&url).await.map_err(|e| {
                crate::budget::shared().observe_error(&e);
                if let tokio_tungstenite::tungstenite::Error::Http(resp) = &e {
                    let code = resp.status().as_u16();
                    if code == 429 || code == 503 {
                        let retry_after = resp
                            .headers()
                            .get("retry-after")
                            .and_then(|v| v.to_str().ok())
                            .and_then(crate::types::parse_retry_after);
                        return SyncError::Throttled {
                            message: format!("ws http {code}"),
                            retry_after,
                        };
                    }
                }
                SyncError::WebSocket(e.to_string())
            })?;
            drop(dial_permit);
            tracing::debug!("chat2 dial: connected");
            let (out_tx, out_rx) = mpsc::channel(64);
            let (in_tx, in_rx) = mpsc::channel(64);
            tokio::spawn(async move {
                let _socket_permit = socket_permit;
                crate::socket::pump(ws, out_rx, in_tx, WsMessage::Binary, |frame| match frame {
                    WsMessage::Binary(bytes) => Some(bytes),
                    _ => None,
                })
                .await;
                tracing::debug!("chat2 socket closed; its slot is free");
            });
            Ok(BinPipe {
                tx: out_tx,
                rx: in_rx,
            })
        })
    }
}

#[derive(Clone)]
struct PendingPush {
    batch_id: String,
    bytes: Vec<u8>,
    durable: bool,
}

#[derive(Default)]
struct Shared {
    cursor: u64,
    caught_up: bool,
    refresh_requested: u64,
    refresh_completed: u64,
    pending: VecDeque<PendingPush>,
    server: Option<wire::StateHeader>,
    retry_at: Option<tokio::time::Instant>,
    quota_blocked: bool,
    gap_repair: bool,
    rows_req_outstanding: bool,
    replaying_gap: bool,
    row_gap_generation: u64,
    http_replay_epoch: u64,
    http_live_epoch: Option<u64>,
    needs_checkpoint: bool,
    causal_gap_generation: u64,
    relay_session: bool,
    relay_parked: bool,
    parked_checkpoint_tried: bool,
    room_frontier: Vec<u8>,
    park_wait: Option<Duration>,
    checkpoint_deferred: bool,
    rejection_epoch: u64,
    rejecting: usize,
    replay_requested: bool,
    closed: bool,
    presence: HashMap<(String, String), zeron_proto::PresenceMember>,
    comments: HashMap<String, zeron_proto::SessionComment>,
    comments_head_seq: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EnqueueReplayResult {
    Enqueued,
    Deferred,
    StaleEpoch,
}

enum DurablePush {
    Ready,
    Skip,
    Failed,
}

struct RejectionScope<'a> {
    shared: &'a Mutex<Shared>,
    done: &'a Condvar,
    sink: &'a dyn ChatDocSink,
    active: bool,
}

impl<'a> RejectionScope<'a> {
    fn enter(
        shared: &'a Mutex<Shared>,
        done: &'a Condvar,
        sink: &'a dyn ChatDocSink,
    ) -> Option<Self> {
        let mut sh = lock(shared);
        if sh.closed {
            return None;
        }
        sh.rejecting += 1;
        sh.rejection_epoch = sh.rejection_epoch.wrapping_add(1);
        drop(sh);
        Some(Self {
            shared,
            done,
            sink,
            active: true,
        })
    }

    fn finish(mut self, check_frontier: bool) {
        self.active = false;
        let (replay, frontier) = {
            let mut sh = lock(self.shared);
            sh.rejecting = sh.rejecting.saturating_sub(1);
            if sh.rejecting == 0 {
                self.done.notify_all();
                if sh.closed {
                    sh.replay_requested = false;
                    (false, None)
                } else {
                    let replay = std::mem::take(&mut sh.replay_requested);
                    let frontier = (check_frontier && !sh.room_frontier.is_empty())
                        .then(|| sh.room_frontier.clone());
                    (replay, frontier)
                }
            } else {
                (false, None)
            }
        };
        if let Some(frontier) = frontier {
            self.sink.observe_checkpoint_frontier(&frontier);
        }
        if replay {
            self.sink.resume_after_rejection();
        }
    }
}

impl Drop for RejectionScope<'_> {
    fn drop(&mut self) {
        if !self.active {
            return;
        }
        self.active = false;
        let replay = {
            let mut sh = lock(self.shared);
            sh.rejecting = sh.rejecting.saturating_sub(1);
            if sh.rejecting == 0 {
                self.done.notify_all();
            }
            !sh.closed && sh.rejecting == 0 && std::mem::take(&mut sh.replay_requested)
        };
        if replay {
            self.sink.resume_after_rejection();
        }
    }
}

fn ensure_durable(
    shared: &Mutex<Shared>,
    sink: &dyn ChatDocSink,
    push: &PendingPush,
) -> DurablePush {
    let mut shared = lock(shared);
    if shared.rejecting > 0 || shared.closed {
        return DurablePush::Skip;
    }
    let Some(pending) = shared
        .pending
        .iter_mut()
        .find(|p| p.batch_id == push.batch_id)
    else {
        return DurablePush::Skip;
    };
    if pending.durable {
        return DurablePush::Ready;
    }
    match sink.persist_update(&pending.batch_id, &pending.bytes) {
        Ok(()) => {
            pending.durable = true;
            drop(shared);
            sink.on_update_persisted();
            DurablePush::Ready
        }
        Err(err) => {
            tracing::error!(%err, "chat2: outbox retry failed");
            DurablePush::Failed
        }
    }
}

fn apply_cursor_amnesty(
    shared: &Mutex<Shared>,
    sink: &dyn ChatDocSink,
    state: &wire::StateHeader,
    done: &std::sync::atomic::AtomicBool,
) {
    use std::sync::atomic::Ordering::Relaxed;
    if done.swap(true, Relaxed) || sink.cursor_is_verified() {
        return;
    }
    let clamp_to = if state.checkpoint_size > 0 {
        state.checkpoint_seq
    } else {
        0
    };
    let mut shared = lock(shared);
    if shared.cursor > clamp_to {
        tracing::info!(
            from = shared.cursor,
            to = clamp_to,
            "chat2: one-time legacy cursor repair"
        );
        sink.reset_cursor(0);
        shared.cursor = clamp_to;
    }
}

fn apply_remote_row(
    shared: &Mutex<Shared>,
    sink: &dyn ChatDocSink,
    bytes: &[u8],
    seq: u64,
    replay: bool,
) {
    let cursor = {
        let mut shared = lock(shared);
        if seq > shared.cursor.saturating_add(1) {
            if !shared.relay_parked {
                shared.gap_repair = true;
                shared.row_gap_generation = shared.row_gap_generation.wrapping_add(1);
            }
            shared.cursor
        } else {
            shared.cursor.max(seq)
        }
    };
    let outcome = if replay {
        sink.apply_replay_row(bytes, cursor)
    } else {
        sink.apply_row(bytes, cursor)
    };
    let mut shared = lock(shared);
    match outcome {
        RowImportOutcome::Applied => {
            shared.cursor = shared.cursor.max(cursor);
            if !shared.relay_parked {
                shared.park_wait = None;
            }
        }
        RowImportOutcome::PendingDependencies
            if shared.parked_checkpoint_tried
                || (shared.relay_session
                    && shared.server.as_ref().is_none_or(|server| server.checkpoint_size == 0)) =>
        {
            shared.relay_parked = true;
            tracing::info!(seq, cursor = shared.cursor, "chat2: row waits on history no checkpoint holds");
        }
        RowImportOutcome::PendingDependencies => {
            shared.parked_checkpoint_tried = true;
            shared.needs_checkpoint = true;
            shared.causal_gap_generation = shared.causal_gap_generation.wrapping_add(1);
            tracing::warn!(
                seq,
                cursor = shared.cursor,
                "chat2: missing causal history; holding cursor and refreshing checkpoint"
            );
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ChatStatsSnapshot {
    pub connected: bool,
    pub server_known: bool,
    pub cursor: u64,
    pub head_seq: u64,
    pub seq_floor: u64,
    pub checkpoint_seq: u64,
    pub checkpoint_size: u64,
    pub row_count: u64,
    pub row_bytes: u64,
    pub pending_pushes: u64,
    pub rejoins: u64,
    pub disconnects: u64,
    pub rejected: u64,
    pub server_resets: u64,
}

fn retry_jitter(max: Duration) -> Duration {
    let random = u64::from_le_bytes(uuid::Uuid::new_v4().as_bytes()[..8].try_into().unwrap());
    Duration::from_millis(random % (max.as_millis() as u64 + 1))
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

pub struct ChatClient {
    sink: Arc<dyn ChatDocSink>,
    shared: Arc<Mutex<Shared>>,
    rejection_done: Arc<Condvar>,
    events: broadcast::Sender<ChatEvent>,
    shutdown: watch::Sender<bool>,
    nudge: mpsc::Sender<()>,
    probe: mpsc::Sender<()>,
    redial: mpsc::Sender<()>,
    presence_out: mpsc::Sender<(wire::PresenceOutHeader, Vec<u8>)>,
    ctrl_out: mpsc::Sender<Vec<u8>>,
    flags: Arc<Flags>,
    task: Option<tokio::task::JoinHandle<()>>,
    offline_task: Arc<Mutex<Option<tokio::task::JoinHandle<()>>>>,
    relay: Option<crate::chat_relay::RelayHandle>,
}

#[derive(Default)]
struct ThrottleBackoff {
    until: Option<tokio::time::Instant>,
    streak: u32,
}

struct SyncBusyGuard(Arc<std::sync::atomic::AtomicBool>);

impl Drop for SyncBusyGuard {
    fn drop(&mut self) {
        self.0.store(false, std::sync::atomic::Ordering::Release);
    }
}

#[derive(Default)]
struct Flags {
    connected: std::sync::atomic::AtomicBool,
    rejoins: std::sync::atomic::AtomicU64,
    disconnects: std::sync::atomic::AtomicU64,
    rejected: std::sync::atomic::AtomicU64,
    server_resets: std::sync::atomic::AtomicU64,
    dial_seq: std::sync::atomic::AtomicU64,
    failed_dials: std::sync::atomic::AtomicU64,
    failing_since: Mutex<Option<tokio::time::Instant>>,
    ws_backoff: Mutex<ThrottleBackoff>,
    http_backoff: Mutex<ThrottleBackoff>,
    room_answer: std::sync::atomic::AtomicU8,
    socketless: std::sync::atomic::AtomicBool,
    room_relay_dirty: std::sync::atomic::AtomicBool,
    explicit_read_only: std::sync::atomic::AtomicBool,
    server_read_only: std::sync::atomic::AtomicBool,
}

fn state_is_read_only(state: &wire::StateHeader) -> bool {
    state.frozen == Some(true) || state.role.as_deref() == Some("viewer")
}

fn flags_read_only(flags: &Flags) -> bool {
    use std::sync::atomic::Ordering::Acquire;
    flags.explicit_read_only.load(Acquire) || flags.server_read_only.load(Acquire)
}

fn note_throttle(backoff: &Mutex<ThrottleBackoff>, retry_after: Option<Duration>) -> Duration {
    let mut state = lock(backoff);
    let base = retry_after
        .map(|d| d.clamp(HTTP_THROTTLE_MIN, HTTP_THROTTLE_CAP))
        .unwrap_or(HTTP_THROTTLE_BASE);
    let factor = 1u32.checked_shl(state.streak.min(4)).unwrap_or(u32::MAX);
    let wait = base
        .checked_mul(factor)
        .unwrap_or(HTTP_THROTTLE_CAP)
        .min(HTTP_THROTTLE_CAP);
    state.streak = state.streak.saturating_add(1);
    state.until = Some(tokio::time::Instant::now() + wait);
    wait
}

fn clear_throttle(backoff: &Mutex<ThrottleBackoff>) {
    let mut state = lock(backoff);
    state.streak = 0;
    state.until = None;
}

fn throttle_remaining(backoff: &Mutex<ThrottleBackoff>) -> Duration {
    lock(backoff)
        .until
        .map(|until| until.saturating_duration_since(tokio::time::Instant::now()))
        .unwrap_or(Duration::ZERO)
}

fn try_claim_offline_sync(
    sync_busy: &Arc<std::sync::atomic::AtomicBool>,
    flags: &Flags,
) -> Option<SyncBusyGuard> {
    use std::sync::atomic::Ordering::AcqRel;
    if sync_busy.swap(true, AcqRel) {
        return None;
    }
    let guard = SyncBusyGuard(sync_busy.clone());
    if throttle_remaining(&flags.http_backoff) > Duration::ZERO {
        return None;
    }
    Some(guard)
}

const FALLBACK_AFTER_FAILED_DIALS: u64 = 3;
const FALLBACK_AFTER_FAILING_FOR: Duration = Duration::from_secs(30);
const QUEUE_HOLD_WHILE_DIALING: Duration = Duration::from_secs(5);

const ROOM_NO_ANSWER: u8 = 0;
const ROOM_NO_LAYER: u8 = 1;
const ROOM_HAS_LAYER: u8 = 2;

const RELAY_PARK_RECHECK: Duration = Duration::from_secs(5);
const RELAY_PARK_RECHECK_MAX: Duration = Duration::from_secs(300);
const PARKED_REHELLO: Duration = Duration::from_secs(20);

impl ChatClient {
    pub async fn connect(
        url: &str,
        sink: Arc<dyn ChatDocSink>,
        fetcher: Arc<dyn CheckpointFetcher>,
        device_id: &str,
        initial_cursor: u64,
    ) -> Result<Self, SyncError> {
        Self::connect_via(
            Arc::new(StaticUrl(url.to_string())),
            sink,
            fetcher,
            device_id,
            initial_cursor,
        )
        .await
    }

    pub async fn connect_via(
        provider: Arc<dyn UrlProvider>,
        sink: Arc<dyn ChatDocSink>,
        fetcher: Arc<dyn CheckpointFetcher>,
        device_id: &str,
        initial_cursor: u64,
    ) -> Result<Self, SyncError> {
        let connector = Arc::new(WsBinConnector { url: provider });
        Self::connect_with_tuned(
            connector,
            sink,
            fetcher,
            device_id,
            initial_cursor,
            ChatTuning::default(),
        )
        .await
    }

    pub async fn connect_via_transport(
        provider: Arc<dyn UrlProvider>,
        sink: Arc<dyn ChatDocSink>,
        fetcher: Arc<dyn CheckpointFetcher>,
        device_id: &str,
        initial_cursor: u64,
        transport: Arc<dyn ChatTransport>,
    ) -> Result<Self, SyncError> {
        Self::connect_via_relay(provider, sink, fetcher, device_id, initial_cursor, transport, None).await
    }

    pub async fn connect_via_relay(
        provider: Arc<dyn UrlProvider>,
        sink: Arc<dyn ChatDocSink>,
        fetcher: Arc<dyn CheckpointFetcher>,
        device_id: &str,
        initial_cursor: u64,
        transport: Arc<dyn ChatTransport>,
        relay: Option<crate::chat_relay::RelayHandle>,
    ) -> Result<Self, SyncError> {
        Self::connect_via_relay_with_options(
            provider,
            sink,
            fetcher,
            device_id,
            initial_cursor,
            transport,
            relay,
            false,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn connect_via_relay_with_options(
        provider: Arc<dyn UrlProvider>,
        sink: Arc<dyn ChatDocSink>,
        fetcher: Arc<dyn CheckpointFetcher>,
        device_id: &str,
        initial_cursor: u64,
        transport: Arc<dyn ChatTransport>,
        relay: Option<crate::chat_relay::RelayHandle>,
        read_only: bool,
    ) -> Result<Self, SyncError> {
        let connector = Arc::new(WsBinConnector { url: provider });
        Self::connect_full_with_read_only(
            connector,
            sink,
            fetcher,
            device_id,
            initial_cursor,
            ChatTuning::default(),
            Some(transport),
            relay,
            read_only,
        )
        .await
    }

    pub(crate) async fn connect_with_tuned(
        connector: Arc<dyn BinConnector>,
        sink: Arc<dyn ChatDocSink>,
        fetcher: Arc<dyn CheckpointFetcher>,
        device_id: &str,
        initial_cursor: u64,
        tuning: ChatTuning,
    ) -> Result<Self, SyncError> {
        Self::connect_with_transport(
            connector,
            sink,
            fetcher,
            device_id,
            initial_cursor,
            tuning,
            None,
        )
        .await
    }

    pub(crate) async fn connect_with_transport(
        connector: Arc<dyn BinConnector>,
        sink: Arc<dyn ChatDocSink>,
        fetcher: Arc<dyn CheckpointFetcher>,
        device_id: &str,
        initial_cursor: u64,
        tuning: ChatTuning,
        transport: Option<Arc<dyn ChatTransport>>,
    ) -> Result<Self, SyncError> {
        Self::connect_full(connector, sink, fetcher, device_id, initial_cursor, tuning, transport, None).await
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn connect_full(
        connector: Arc<dyn BinConnector>,
        sink: Arc<dyn ChatDocSink>,
        fetcher: Arc<dyn CheckpointFetcher>,
        device_id: &str,
        initial_cursor: u64,
        tuning: ChatTuning,
        transport: Option<Arc<dyn ChatTransport>>,
        relay: Option<crate::chat_relay::RelayHandle>,
    ) -> Result<Self, SyncError> {
        Self::connect_full_with_read_only(
            connector,
            sink,
            fetcher,
            device_id,
            initial_cursor,
            tuning,
            transport,
            relay,
            false,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn connect_full_with_read_only(
        connector: Arc<dyn BinConnector>,
        sink: Arc<dyn ChatDocSink>,
        fetcher: Arc<dyn CheckpointFetcher>,
        device_id: &str,
        initial_cursor: u64,
        tuning: ChatTuning,
        transport: Option<Arc<dyn ChatTransport>>,
        relay: Option<crate::chat_relay::RelayHandle>,
        initial_read_only: bool,
    ) -> Result<Self, SyncError> {
        let (events, _) = broadcast::channel(256);
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let (ready_tx, ready_rx) = oneshot::channel();
        let (nudge_tx, nudge_rx) = mpsc::channel(1);
        let (probe_tx, probe_rx) = mpsc::channel(1);
        let (redial_tx, redial_rx) = mpsc::channel(1);
        let (presence_tx, presence_rx) = mpsc::channel(4);
        let (ctrl_tx, ctrl_rx) = mpsc::channel(128);
        let shared = Arc::new(Mutex::new(Shared {
            cursor: initial_cursor,
            pending: sink
                .pending_updates()
                .map_err(SyncError::Protocol)?
                .into_iter()
                .map(|(batch_id, bytes)| PendingPush {
                    batch_id,
                    bytes,
                    durable: true,
                })
                .collect(),
            ..Shared::default()
        }));
        let flags = Arc::new(Flags::default());
        flags
            .explicit_read_only
            .store(initial_read_only, std::sync::atomic::Ordering::Release);
        let offline_task = Arc::new(Mutex::new(None));
        let rejection_done = Arc::new(Condvar::new());

        let actor = Actor {
            shared: shared.clone(),
            rejection_done: rejection_done.clone(),
            sink: sink.clone(),
            fetcher,
            device_id: device_id.to_string(),
            connector,
            tuning,
            events: events.clone(),
            shutdown: shutdown_rx,
            nudge: nudge_tx.clone(),
            nudge_rx,
            probe_rx,
            redial_rx,
            presence_rx,
            ctrl_rx,
            flags: flags.clone(),
            resumed: false,
            cursor_amnesty_done: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            transport,
            offline_task: offline_task.clone(),
            sync_busy: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            checkpoint_gate: Arc::new(tokio::sync::Mutex::new(())),
            relay: relay.clone(),
        };
        let task = tokio::spawn(actor.run(ready_tx));

        let client = Self {
            sink,
            shared,
            rejection_done,
            events,
            shutdown: shutdown_tx,
            nudge: nudge_tx,
            probe: probe_tx,
            redial: redial_tx,
            presence_out: presence_tx,
            ctrl_out: ctrl_tx,
            flags,
            task: Some(task),
            offline_task,
            relay,
        };
        match ready_rx.await {
            Ok(Ok(())) => Ok(client),
            Ok(Err(err)) => Err(err),
            Err(_) => Err(SyncError::Closed),
        }
    }

    pub fn events(&self) -> broadcast::Receiver<ChatEvent> {
        self.events.subscribe()
    }

    pub fn relay_room(&self) -> bool {
        self.relay_answer() == Some(true)
    }

    pub fn relay_answer(&self) -> Option<bool> {
        match self.flags.room_answer.load(std::sync::atomic::Ordering::Acquire) {
            ROOM_HAS_LAYER => Some(true),
            ROOM_NO_LAYER => Some(false),
            _ => None,
        }
    }

    pub fn room_relay_dirty(&self) -> bool {
        self.flags.room_relay_dirty.load(std::sync::atomic::Ordering::Acquire)
    }

    pub fn checkpoint_deferred(&self) -> bool {
        lock(&self.shared).checkpoint_deferred
    }

    pub fn read_deferred_checkpoint(&self) {
        let mut shared = lock(&self.shared);
        if !std::mem::take(&mut shared.checkpoint_deferred)
            || self.sink.contains_frontier(&shared.room_frontier)
        {
            return;
        }
        shared.needs_checkpoint = true;
        shared.causal_gap_generation = shared.causal_gap_generation.wrapping_add(1);
        drop(shared);
        self.redial();
    }

    pub fn socketless(&self) -> bool {
        self.flags.socketless.load(std::sync::atomic::Ordering::Acquire)
    }

    fn queue_read_settled(&self) -> bool {
        let Some(relay) = &self.relay else {
            return true;
        };
        match self.relay_answer() {
            Some(true) => relay.queue_settled(),
            Some(false) => true,
            None => self.socketless(),
        }
    }

    pub fn set_queue_pushes(&self, queue: bool) {
        if let Some(relay) = &self.relay {
            relay.set_queue_pushes(queue);
        }
    }

    pub fn enqueue_update(&self, bytes: Vec<u8>) {
        self.enqueue_batch(uuid::Uuid::new_v4().to_string(), bytes);
    }

    pub fn enqueue_batch(&self, batch_id: String, bytes: Vec<u8>) {
        let durable = match self.sink.persist_update(&batch_id, &bytes) {
            Ok(()) => true,
            Err(err) => {
                tracing::error!(%err, "chat2: outbox write failed; retaining batch for retry");
                false
            }
        };
        self.enqueue_batch_with_durability(batch_id, bytes, durable);
    }

    pub fn enqueue_batch_with_durability(&self, batch_id: String, bytes: Vec<u8>, durable: bool) {
        if bytes.len() > MAX_PUSH_BYTES {
            use std::sync::atomic::Ordering::Relaxed;
            tracing::error!(
                bytes = bytes.len(),
                "chat2: update exceeds the row cap; not queued (post-strip \
                 updates are KB-scale — this is an upstream bug)"
            );
            self.flags.rejected.fetch_add(1, Relaxed);
            let Some(scope) = RejectionScope::enter(
                &self.shared,
                &self.rejection_done,
                self.sink.as_ref(),
            ) else {
                return;
            };
            let _ = self.sink.reject_update(&batch_id);
            {
                let mut shared = lock(&self.shared);
                shared.rejection_epoch = shared.rejection_epoch.wrapping_add(1);
            }
            scope.finish(true);
            let _ = self.events.send(ChatEvent::PushRejected);
            return;
        }
        {
            let mut shared = lock(&self.shared);
            if !shared.pending.iter().any(|p| p.batch_id == batch_id) {
                shared.pending.push_back(PendingPush {
                    batch_id,
                    bytes,
                    durable,
                });
            }
        }
        let _ = self.nudge.try_send(());
    }

    pub fn rejection_epoch(&self) -> u64 {
        lock(&self.shared).rejection_epoch
    }

    pub fn flush_undurable(&self) -> bool {
        let mut shared = lock(&self.shared);
        if shared.closed {
            return false;
        }
        if shared.rejecting > 0 {
            shared.replay_requested = true;
            return false;
        }
        for pending in &mut shared.pending {
            if pending.durable {
                continue;
            }
            match self.sink.persist_update(&pending.batch_id, &pending.bytes) {
                Ok(()) => pending.durable = true,
                Err(err) => {
                    tracing::error!(%err, "chat2: outbox retry failed");
                    return false;
                }
            }
        }
        true
    }

    pub fn take_undurable_on_teardown(&self) -> Vec<(String, Vec<u8>)> {
        let _ = self.shutdown.send(true);
        let mut shared = lock(&self.shared);
        shared.closed = true;
        while shared.rejecting > 0 {
            shared = self
                .rejection_done
                .wait(shared)
                .unwrap_or_else(PoisonError::into_inner);
        }
        let mut undurable = Vec::new();
        let mut idx = 0;
        while idx < shared.pending.len() {
            if !shared.pending[idx].durable {
                if let Some(item) = shared.pending.remove(idx) {
                    undurable.push((item.batch_id, item.bytes));
                }
            } else {
                idx += 1;
            }
        }
        undurable
    }

    pub fn enqueue_replay_prefix(
        &self,
        expected_epoch: u64,
        updates: Vec<(String, Vec<u8>)>,
    ) -> EnqueueReplayResult {
        self.enqueue_replay_with_undurable(expected_epoch, updates, Vec::new())
    }

    pub fn enqueue_live_undurable(
        &self,
        expected_epoch: u64,
        batch_id: String,
        bytes: Vec<u8>,
    ) -> EnqueueReplayResult {
        self.enqueue_replay_with_undurable(expected_epoch, Vec::new(), vec![(batch_id, bytes)])
    }

    pub fn enqueue_replay_with_undurable(
        &self,
        expected_epoch: u64,
        durable_updates: Vec<(String, Vec<u8>)>,
        undurable_updates: Vec<(String, Vec<u8>)>,
    ) -> EnqueueReplayResult {
        let mut shared = lock(&self.shared);
        if shared.closed {
            return EnqueueReplayResult::Deferred;
        }
        if shared.rejecting > 0 {
            shared.replay_requested = true;
            return EnqueueReplayResult::Deferred;
        }
        if shared.rejection_epoch != expected_epoch {
            return EnqueueReplayResult::StaleEpoch;
        }
        if durable_updates.iter().any(|(_, b)| b.len() > MAX_PUSH_BYTES)
            || undurable_updates
                .iter()
                .any(|(_, b)| b.len() > MAX_PUSH_BYTES)
        {
            return EnqueueReplayResult::StaleEpoch;
        }
        let mut added = false;
        for (batch_id, bytes) in durable_updates {
            if !shared.pending.iter().any(|p| p.batch_id == batch_id) {
                shared.pending.push_back(PendingPush {
                    batch_id,
                    bytes,
                    durable: true,
                });
                added = true;
            }
        }
        for (batch_id, bytes) in undurable_updates {
            if !shared.pending.iter().any(|p| p.batch_id == batch_id) {
                shared.pending.push_back(PendingPush {
                    batch_id,
                    bytes,
                    durable: false,
                });
                added = true;
            }
        }
        drop(shared);
        if added {
            let _ = self.nudge.try_send(());
        }
        EnqueueReplayResult::Enqueued
    }

    pub fn notify_checkpoint_needed(&self) {
        let _ = self.events.send(ChatEvent::PushRejected);
    }

    pub fn set_read_only(&self, read_only: bool) {
        self.flags
            .explicit_read_only
            .store(read_only, std::sync::atomic::Ordering::Release);
        if !read_only
            && !self
                .flags
                .server_read_only
                .load(std::sync::atomic::Ordering::Acquire)
            && !lock(&self.shared).pending.is_empty()
        {
            let _ = self.nudge.try_send(());
        }
    }

    pub fn is_read_only(&self) -> bool {
        flags_read_only(&self.flags)
    }

    pub fn send_presence(&self, at: i64, payload: Vec<u8>) {
        let _ = self
            .presence_out
            .try_send((wire::PresenceOutHeader { at, state: None }, payload));
    }

    pub fn send_presence_state(&self, state: zeron_proto::PresenceState) {
        let at = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        let _ = self.presence_out.try_send((
            wire::PresenceOutHeader {
                at,
                state: Some(state.as_str().to_string()),
            },
            Vec::new(),
        ));
    }

    pub fn presence_snapshot(&self) -> Vec<zeron_proto::PresenceMember> {
        let shared = lock(&self.shared);
        let mut members: Vec<_> = shared.presence.values().cloned().collect();
        members.sort_by(|a, b| {
            a.user_id
                .cmp(&b.user_id)
                .then_with(|| a.device_id.cmp(&b.device_id))
        });
        members
    }

    pub fn post_comment(
        &self,
        body: impl Into<String>,
        reply_to_message_id: Option<String>,
        mentions: Vec<String>,
    ) -> Result<(), SyncError> {
        let client_id = uuid::Uuid::new_v4().to_string();
        let payload = serde_json::to_vec(&wire::CommentPostPayload {
            body: body.into(),
            reply_to_message_id,
            mentions,
        })
        .map_err(|err| SyncError::Protocol(err.to_string()))?;
        let frame = wire::encode(
            frame_type::COMMENT_POST,
            &wire::CommentPostHeader {
                client_id: Some(client_id),
                op: Some("add".to_string()),
            },
            &payload,
        );
        self.ctrl_out.try_send(frame).map_err(|err| match err {
            mpsc::error::TrySendError::Full(_) => {
                SyncError::Protocol("outbound comment queue full".into())
            }
            mpsc::error::TrySendError::Closed(_) => SyncError::Closed,
        })
    }

    pub fn request_comments(&self, after_seq: u64) -> Result<(), SyncError> {
        let frame = wire::encode(
            frame_type::COMMENTS_SYNC,
            &wire::CommentsSyncReqHeader { after_seq },
            &[],
        );
        self.ctrl_out.try_send(frame).map_err(|err| match err {
            mpsc::error::TrySendError::Full(_) => {
                SyncError::Protocol("outbound comment queue full".into())
            }
            mpsc::error::TrySendError::Closed(_) => SyncError::Closed,
        })
    }

    pub fn comments_snapshot(&self) -> (u64, Vec<zeron_proto::SessionComment>) {
        let shared = lock(&self.shared);
        let mut comments: Vec<_> = shared.comments.values().cloned().collect();
        comments.sort_by(|a, b| a.seq.cmp(&b.seq).then_with(|| a.id.cmp(&b.id)));
        (shared.comments_head_seq, comments)
    }

    pub fn merge_comments(&self, head_seq: u64, comments: Vec<zeron_proto::SessionComment>) {
        if comments.is_empty() && head_seq == 0 {
            return;
        }
        let mut changed = false;
        let mut shared = lock(&self.shared);
        if head_seq > shared.comments_head_seq {
            shared.comments_head_seq = head_seq;
        }
        for comment in &comments {
            shared.comments_head_seq = shared.comments_head_seq.max(comment.seq);
            let same = shared.comments.get(&comment.id) == Some(comment);
            if !same {
                shared.comments.insert(comment.id.clone(), comment.clone());
                changed = true;
            }
        }
        let merged_head = shared.comments_head_seq;
        drop(shared);
        if changed {
            let _ = self.events.send(ChatEvent::CommentsSync {
                head_seq: merged_head,
                comments,
            });
        }
    }

    pub fn probe(&self) {
        let mut shared = lock(&self.shared);
        shared.http_replay_epoch = shared.http_replay_epoch.wrapping_add(1);
        drop(shared);
        let _ = self.probe.try_send(());
    }

    pub fn request_catch_up(&self) -> u64 {
        let mut shared = lock(&self.shared);
        shared.refresh_requested += 1;
        let ticket = shared.refresh_requested;
        drop(shared);
        let _ = self.probe.try_send(());
        if let Some(relay) = &self.relay {
            relay.read_queue();
        }
        ticket
    }

    pub fn catch_up_completed(&self, ticket: u64) -> bool {
        let shared = lock(&self.shared);
        shared.refresh_completed >= ticket
            && shared.caught_up
            && !shared.needs_checkpoint
            && !shared.gap_repair
            && self.queue_read_settled()
    }

    pub fn redial(&self) {
        let _ = self.redial.try_send(());
    }

    pub fn refresh_checkpoint(&self) {
        let mut shared = lock(&self.shared);
        shared.needs_checkpoint = true;
        shared.causal_gap_generation = shared.causal_gap_generation.wrapping_add(1);
        drop(shared);
        self.redial();
    }

    pub fn note_checkpoint(&self, seq_covered: u64, size: u64) {
        let mut shared = lock(&self.shared);
        if let Some(server) = &mut shared.server {
            server.checkpoint_seq = seq_covered;
            server.checkpoint_size = size;
            server.seq_floor = seq_covered;
            server.row_count = 0;
            server.row_bytes = 0;
        }
    }

    pub fn delivery_live(&self) -> bool {
        let shared = lock(&self.shared);
        shared.caught_up
            && !shared.needs_checkpoint
            && !shared.gap_repair
            && (self
                .flags
                .connected
                .load(std::sync::atomic::Ordering::Relaxed)
                || shared.http_live_epoch == Some(shared.http_replay_epoch))
    }

    pub fn caught_up(&self) -> bool {
        let shared = lock(&self.shared);
        shared.caught_up
            && !shared.needs_checkpoint
            && !shared.gap_repair
            && shared.refresh_completed >= shared.refresh_requested
            && self.queue_read_settled()
    }

    pub fn stats(&self) -> ChatStatsSnapshot {
        use std::sync::atomic::Ordering::Relaxed;
        let shared = lock(&self.shared);
        let server = shared.server.clone().unwrap_or_default();
        ChatStatsSnapshot {
            connected: self.flags.connected.load(Relaxed),
            server_known: shared.server.is_some(),
            cursor: shared.cursor,
            head_seq: server.head_seq,
            seq_floor: server.seq_floor,
            checkpoint_seq: server.checkpoint_seq,
            checkpoint_size: server.checkpoint_size,
            row_count: server.row_count,
            row_bytes: server.row_bytes,
            pending_pushes: shared.pending.len() as u64,
            rejoins: self.flags.rejoins.load(Relaxed),
            disconnects: self.flags.disconnects.load(Relaxed),
            rejected: self.flags.rejected.load(Relaxed),
            server_resets: self.flags.server_resets.load(Relaxed),
        }
    }

    pub async fn shutdown(mut self) {
        let _ = self.shutdown.send(true);
        if let Some(task) = self.task.as_mut() {
            let _ = task.await;
        }
        self.task.take();
        let offline = lock(&self.offline_task).take();
        if let Some(task) = offline {
            task.abort();
            let _ = task.await;
        }
    }
}

impl Drop for ChatClient {
    fn drop(&mut self) {
        if let Some(task) = lock(&self.offline_task).take() {
            task.abort();
        }
        if let Some(task) = &self.task {
            task.abort();
        }
    }
}

struct Actor {
    shared: Arc<Mutex<Shared>>,
    rejection_done: Arc<Condvar>,
    sink: Arc<dyn ChatDocSink>,
    fetcher: Arc<dyn CheckpointFetcher>,
    device_id: String,
    connector: Arc<dyn BinConnector>,
    tuning: ChatTuning,
    events: broadcast::Sender<ChatEvent>,
    shutdown: watch::Receiver<bool>,
    nudge: mpsc::Sender<()>,
    nudge_rx: mpsc::Receiver<()>,
    probe_rx: mpsc::Receiver<()>,
    redial_rx: mpsc::Receiver<()>,
    presence_rx: mpsc::Receiver<(wire::PresenceOutHeader, Vec<u8>)>,
    ctrl_rx: mpsc::Receiver<Vec<u8>>,
    flags: Arc<Flags>,
    cursor_amnesty_done: Arc<std::sync::atomic::AtomicBool>,
    transport: Option<Arc<dyn ChatTransport>>,
    offline_task: Arc<Mutex<Option<tokio::task::JoinHandle<()>>>>,
    sync_busy: Arc<std::sync::atomic::AtomicBool>,
    checkpoint_gate: Arc<tokio::sync::Mutex<()>>,
    relay: Option<crate::chat_relay::RelayHandle>,
    resumed: bool,
}

enum SessionEnd {
    Reconnect,
    Stop,
}

enum Waited {
    Elapsed,
    Woke,
    Shutdown,
}

impl Actor {
    async fn run(mut self, ready: oneshot::Sender<Result<(), SyncError>>) {
        let mut ready = Some(ready);
        let mut backoff = BACKOFF_BASE;
        if self.transport.is_some() {
            if let Some(ready) = ready.take() {
                let _ = ready.send(Ok(()));
            }
            self.spawn_offline_sync();
        }
        let mut wake = crate::wake::subscribe();
        let mut online = crate::wake::subscribe_online();
        loop {
            if *self.shutdown.borrow() {
                return;
            }
            if crate::wake::is_resting() {
                tokio::select! {
                    _ = crate::wake::until_awake() => {}
                    _ = self.shutdown.changed() => {}
                }
                continue;
            }
            let attempt = self
                .flags
                .dial_seq
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
                + 1;
            while self.redial_rx.try_recv().is_ok() {}
            tracing::info!(attempt, "chat2 dialing");
            let dial = tokio::select! {
                result = tokio::time::timeout(CONNECT_TIMEOUT, self.connector.connect()) => result,
                _ = self.shutdown.changed() => {
                    tracing::info!(attempt, "chat2 stopped while dialing");
                    return;
                }
            };
            let pipe = match dial {
                Ok(Ok(pipe)) => pipe,
                Ok(Err(err)) => {
                    if let Some(ready) = ready.take() {
                        let _ = ready.send(Err(err));
                        return;
                    }
                    if let SyncError::Throttled { retry_after, .. } = &err {
                        let wait = note_throttle(&self.flags.ws_backoff, *retry_after);
                        tracing::warn!(
                            error = %err,
                            wait_ms = wait.as_millis() as u64,
                            attempt,
                            "chat2 dial throttled; backing off"
                        );
                    } else {
                        tracing::warn!(error = %err, attempt, "chat2 dial failed; backing off");
                    }
                    self.flags.failed_dials.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    self.spawn_offline_sync();
                    match self.wait_backoff(&mut wake, &mut online, backoff).await {
                        Waited::Shutdown => return,
                        Waited::Woke => backoff = BACKOFF_BASE,
                        Waited::Elapsed => backoff = (backoff * 2).min(BACKOFF_CAP),
                    }
                    continue;
                }
                Err(_) => {
                    if let Some(ready) = ready.take() {
                        let _ = ready.send(Err(SyncError::WebSocket("connect timeout".into())));
                        return;
                    }
                    tracing::warn!(attempt, "chat2 dial timed out; backing off");
                    self.flags.failed_dials.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    self.spawn_offline_sync();
                    match self.wait_backoff(&mut wake, &mut online, backoff).await {
                        Waited::Shutdown => return,
                        Waited::Woke => backoff = BACKOFF_BASE,
                        Waited::Elapsed => backoff = (backoff * 2).min(BACKOFF_CAP),
                    }
                    continue;
                }
            };

            tracing::info!(attempt, "chat2 dialed; joining");
            let session_started = tokio::time::Instant::now();
            let mut shutdown = self.shutdown.clone();
            let end = tokio::select! {
                biased;
                _ = shutdown.wait_for(|stop| *stop) => SessionEnd::Stop,
                _ = crate::wake::until_resting() => SessionEnd::Reconnect,
                end = self.run_session(pipe, &mut ready) => end,
            };
            match end {
                SessionEnd::Stop => {
                    tracing::info!("chat2 stopped");
                    return;
                }
                SessionEnd::Reconnect => {
                    use std::sync::atomic::Ordering::Relaxed;
                    let joined = self.flags.connected.swap(false, Relaxed);
                    self.flags.room_answer.store(ROOM_NO_ANSWER, std::sync::atomic::Ordering::Release);
                    if !joined {
                        self.flags.failed_dials.fetch_add(1, Relaxed);
                    }
                    if joined {
                        let mut shared = lock(&self.shared);
                        shared.http_replay_epoch = shared.http_replay_epoch.wrapping_add(1);
                    }
                    self.flags.disconnects.fetch_add(1, Relaxed);
                    let _ = self.events.send(ChatEvent::Disconnected);
                    if ready.is_some() {
                        if let Some(ready) = ready.take() {
                            let _ = ready
                                .send(Err(SyncError::Protocol("chat2 handshake failed".into())));
                        }
                        return;
                    }
                    if joined && session_started.elapsed() >= STABLE_RESET {
                        backoff = BACKOFF_BASE;
                    }
                    tracing::info!(joined, backoff_ms = backoff.as_millis() as u64, "chat2 session ended; reconnecting");
                    self.spawn_offline_sync();
                    match self.wait_backoff(&mut wake, &mut online, backoff).await {
                        Waited::Shutdown => return,
                        Waited::Woke => backoff = BACKOFF_BASE,
                        Waited::Elapsed => backoff = (backoff * 2).min(BACKOFF_CAP),
                    }
                }
            }
        }
    }

    async fn wait_after_wake(&mut self) -> Waited {
        let remaining = throttle_remaining(&self.flags.ws_backoff);
        let delay = remaining.max(retry_jitter(BACKOFF_BASE));
        tokio::select! {
            biased;
            _ = self.shutdown.wait_for(|stop| *stop) => Waited::Shutdown,
            _ = tokio::time::sleep(delay) => Waited::Woke,
        }
    }

    async fn wait_backoff(
        &mut self,
        wake: &mut tokio::sync::broadcast::Receiver<()>,
        online: &mut tokio::sync::broadcast::Receiver<()>,
        wait: Duration,
    ) -> Waited {
        while wake.try_recv().is_ok() {}
        while online.try_recv().is_ok() {}
        let wait = wait.max(throttle_remaining(&self.flags.ws_backoff));
        let offline = crate::wake::path_is_offline();
        let wait = if offline {
            wait.max(OFFLINE_PARK_RECHECK)
        } else {
            wait
        };
        tracing::debug!(wait_ms = wait.as_millis() as u64, offline, "chat2 backing off");
        let waited = tokio::select! {
            _ = tokio::time::sleep(wait + retry_jitter(wait / 4)) => Waited::Elapsed,
            _ = wake.recv() => Waited::Woke,
            _ = online.recv() => Waited::Woke,
            _ = self.shutdown.wait_for(|stop| *stop) => Waited::Shutdown,
        };
        let waited = match waited {
            Waited::Woke => self.wait_after_wake().await,
            other => other,
        };
        tracing::debug!(woke = matches!(waited, Waited::Woke), stopped = matches!(waited, Waited::Shutdown), "chat2 backoff over");
        waited
    }

    async fn run_session(
        &mut self,
        mut pipe: BinPipe,
        ready: &mut Option<oneshot::Sender<Result<(), SyncError>>>,
    ) -> SessionEnd {
        use std::sync::atomic::Ordering::Relaxed;

        {
            let mut shared = lock(&self.shared);
            shared.replaying_gap = false;
            shared.rows_req_outstanding = false;
        }
        let cursor = lock(&self.shared).cursor;
        let (gen_hint, relaying_hint) = self.relay.as_ref().map_or((None, None), |relay| relay.hello());
        let hello = wire::encode(
            frame_type::HELLO,
            &wire::HelloHeader {
                cursor,
                device: &self.device_id,
                relay: self.relay.is_some().then_some(1),
                room_gen: gen_hint,
                relaying: relaying_hint,
            },
            &[],
        );
        if pipe.tx.send(hello).await.is_err() {
            return SessionEnd::Reconnect;
        }
        let state = tokio::time::timeout(HELLO_DEADLINE, async {
            loop {
                let bytes = pipe.rx.recv().await?;
                let Some(frame) = wire::decode(&bytes) else {
                    tracing::warn!("chat2: bad frame during handshake");
                    return None;
                };
                if frame.kind == frame_type::STATE {
                    return Some(frame);
                }
            }
        })
        .await;
        let Ok(Some(state_frame)) = state else {
            tracing::warn!("chat2: no state frame within deadline");
            return SessionEnd::Reconnect;
        };
        let Ok(state) = serde_json::from_value::<wire::StateHeader>(state_frame.header.clone())
        else {
            tracing::warn!("chat2: malformed state header");
            return SessionEnd::Reconnect;
        };
        self.flags.server_read_only.store(
            state_is_read_only(&state),
            std::sync::atomic::Ordering::Release,
        );
        {
            let mut shared = lock(&self.shared);
            shared.server = Some(state.clone());
            shared.replaying_gap = false;
            shared.rows_req_outstanding = false;
            shared.presence.clear();
        }
        self.flags.failed_dials.store(0, Relaxed);
        self.flags.socketless.store(false, Relaxed);
        clear_throttle(&self.flags.ws_backoff);
        {
            let mut shared = lock(&self.shared);
            if shared.room_frontier != state_frame.payload {
                shared.room_frontier = state_frame.payload.to_vec();
                shared.parked_checkpoint_tried = false;
            }
        }
        if !state_frame.payload.is_empty() {
            self.sink.observe_checkpoint_frontier(&state_frame.payload);
        }
        self.flags.room_relay_dirty.store(
            state_frame.header["relayDirty"].as_u64() == Some(1),
            std::sync::atomic::Ordering::Release,
        );
        let mut relay_out: Option<mpsc::Receiver<Vec<u8>>> = None;
        let mut relay_events = None;
        if let Some(relay) = &self.relay {
            let offered = state_frame.header["relay"].as_u64() == Some(1);
            self.flags.room_answer.store(
                if offered { ROOM_HAS_LAYER } else { ROOM_NO_LAYER },
                std::sync::atomic::Ordering::Release,
            );
            {
                let mut shared = lock(&self.shared);
                shared.relay_session = offered;
                if !offered {
                    shared.relay_parked = false;
                }
            }
            if offered {
                if state_frame.header["legacyPeers"].as_u64().unwrap_or(0) > 0 {
                    relay.legacy_peer();
                }
                let (tx, rx) = mpsc::channel(crate::chat_relay::PATH_QUEUE);
                relay.room_up(tx);
                relay_out = Some(rx);
                relay_events = Some(relay.events());
            }
        }
        if lock(&self.shared).cursor > state.head_seq {
            self.sink.reset_cursor(0);
            self.flags.server_resets.fetch_add(1, Relaxed);
            tracing::warn!(
                cursor = lock(&self.shared).cursor,
                head_seq = state.head_seq,
                "chat2: server lost state (headSeq < cursor) — treating as \
                 fresh; host should re-seed via checkpoint"
            );
            let _ = self.events.send(ChatEvent::ServerReset);
        }
        apply_cursor_amnesty(
            &self.shared,
            self.sink.as_ref(),
            &state,
            &self.cursor_amnesty_done,
        );
        let cursor = lock(&self.shared).cursor;
        tracing::info!(
            relay = self.relay.is_some() && lock(&self.shared).relay_session,
            head_seq = state.head_seq,
            "chat2 joined"
        );
        self.flags.connected.store(true, Relaxed);
        if ready.is_none() {
            self.flags.rejoins.fetch_add(1, Relaxed);
        }
        let _ = self.events.send(ChatEvent::Connected);

        let (repair_causal_history, repair_generation) = {
            let shared = lock(&self.shared);
            (shared.needs_checkpoint, shared.causal_gap_generation)
        };
        let contained = state.checkpoint_size == 0
            || (!repair_causal_history && self.sink.contains_frontier(&state_frame.payload));
        let deferred = !contained && !repair_causal_history && self.sink.relay_defer_checkpoint();
        {
            let mut shared = lock(&self.shared);
            shared.checkpoint_deferred = deferred;
            if self.relay.is_some() && contained && state.checkpoint_size > 0 {
                shared.parked_checkpoint_tried = true;
            }
        }
        let plan = plan_catch_up(cursor, &state, contained || deferred);
        let after = match plan {
            CatchUpPlan::RowsOnly { after } => after,
            CatchUpPlan::CheckpointThenRows { after } => after,
        };
        lock(&self.shared).cursor = after;
        let refresh_ticket = lock(&self.shared).refresh_requested;
        let rows_req = wire::encode(
            frame_type::ROWS_REQ,
            &wire::RowsReqHeader {
                after,
                exclude_own: self.resumed && !repair_causal_history,
            },
            &[],
        );
        if pipe.tx.send(rows_req).await.is_err() {
            return SessionEnd::Reconnect;
        }
        let mut in_flight = HashSet::new();
        if !self.push_pending(&mut pipe, &mut in_flight).await {
            return SessionEnd::Reconnect;
        }
        let mut buffered: Vec<wire::WireFrame> = Vec::new();
        if let CatchUpPlan::CheckpointThenRows { .. } = plan {
            tracing::info!(
                checkpoint_seq = state.checkpoint_seq,
                checkpoint_size = state.checkpoint_size,
                "chat2: fetching checkpoint (rows streaming in parallel)"
            );
            let fetch = fetch_once(
                self.checkpoint_gate.clone(),
                self.fetcher.clone(),
                self.sink.clone(),
                state_frame.payload.to_vec(),
                repair_causal_history,
            );
            tokio::pin!(fetch);
            let deadline = tokio::time::sleep(CHECKPOINT_FETCH_DEADLINE);
            tokio::pin!(deadline);
            let (gate, bytes) = loop {
                tokio::select! {
                    fetched = &mut fetch => match fetched {
                        Ok(fetched) => break fetched,
                        Err(err) => {
                            tracing::warn!(error = %err, "chat2: checkpoint fetch failed");
                            return SessionEnd::Reconnect;
                        }
                    },
                    _ = &mut deadline => {
                        tracing::warn!("chat2: checkpoint fetch timed out; redialing");
                        return SessionEnd::Reconnect;
                    }
                    _ = self.shutdown.changed() => return SessionEnd::Stop,
                    out = recv_relay(&mut relay_out) => match out {
                        Some(frame) => {
                            log_relay_out(&frame, "checkpoint");
                            if pipe.tx.send(frame).await.is_err() {
                                return SessionEnd::Reconnect;
                            }
                        }
                        None => relay_out = None,
                    },
                    inbound = pipe.rx.recv() => match inbound {
                        Some(raw) => match wire::decode(&raw) {
                            Some(frame) => buffered.push(frame),
                            None => {
                                tracing::warn!("chat2: unparseable frame during checkpoint fetch");
                                return SessionEnd::Reconnect;
                            }
                        },
                        None => return SessionEnd::Reconnect,
                    }
                }
            };
            if let Some(bytes) = bytes
                && let Err(err) = self.sink.apply_checkpoint(&bytes, state.checkpoint_seq)
            {
                tracing::warn!(error = %err, "chat2: checkpoint import failed");
                return SessionEnd::Reconnect;
            }
            drop(gate);
            let mut shared = lock(&self.shared);
            shared.cursor = shared.cursor.max(state.checkpoint_seq);
            if self.relay.is_some() {
                shared.parked_checkpoint_tried = true;
            }
            drop(shared);
            let _ = self.events.send(ChatEvent::Applied);
        }
        {
            let mut shared = lock(&self.shared);
            if shared.causal_gap_generation == repair_generation {
                shared.needs_checkpoint = false;
            }
        }
        let mut head_seq: Option<u64> = None;
        for frame in buffered.drain(..) {
            if head_seq.is_none() && frame.kind == frame_type::ROWS_DONE {
                let Ok(done) = serde_json::from_value::<wire::RowsDoneHeader>(frame.header) else {
                    return SessionEnd::Reconnect;
                };
                head_seq = Some(done.head_seq);
                continue;
            }
            if !self.handle_frame_with_replay(frame, head_seq.is_none()) {
                return SessionEnd::Reconnect;
            }
        }
        let head_seq = match head_seq {
            Some(seq) => seq,
            None => {
                let backfill = tokio::time::timeout(BACKFILL_DEADLINE, async {
                    loop {
                        let bytes = tokio::select! {
                            inbound = pipe.rx.recv() => inbound?,
                            out = recv_relay(&mut relay_out) => {
                                match out {
                                    Some(frame) => {
                                        log_relay_out(&frame, "backfill");
                                        pipe.tx.send(frame).await.ok()?
                                    }
                                    None => relay_out = None,
                                }
                                continue;
                            }
                        };
                        let Some(frame) = wire::decode(&bytes) else {
                            return None;
                        };
                        match frame.kind {
                            frame_type::ROWS_DONE => {
                                let done: wire::RowsDoneHeader =
                                    serde_json::from_value(frame.header).ok()?;
                                return Some(done.head_seq);
                            }
                            _ => {
                                if !self.handle_frame_with_replay(frame, true) {
                                    return None;
                                }
                            }
                        }
                    }
                })
                .await;
                let Ok(Some(seq)) = backfill else {
                    tracing::warn!("chat2: backfill did not complete");
                    return SessionEnd::Reconnect;
                };
                seq
            }
        };
        self.resumed = true;
        if let Some(ready) = ready.take() {
            let _ = ready.send(Ok(()));
        }
        if !lock(&self.shared).needs_checkpoint {
            let mut shared = lock(&self.shared);
            shared.caught_up = true;
            if !shared.gap_repair && (shared.cursor >= head_seq || shared.relay_parked) {
                shared.refresh_completed = shared.refresh_completed.max(refresh_ticket);
            }
            drop(shared);
            let _ = self.events.send(ChatEvent::CaughtUp { head_seq });
        }

        let mut last_frame = tokio::time::Instant::now();
        let mut probe_deadline: Option<tokio::time::Instant> = None;
        let mut gap_repairs = 0u32;
        let mut refresh_in_flight: Option<(u64, tokio::time::Instant)> = None;
        let mut refresh_gap_deadline = None;
        let mut park_wait = lock(&self.shared).park_wait.unwrap_or(RELAY_PARK_RECHECK);
        let mut park_recheck = tokio::time::Instant::now();
        if !self.maybe_repair_gap(&mut pipe, &mut gap_repairs).await {
            return SessionEnd::Reconnect;
        }
        loop {
            let (refresh, waiting_on_gap) = {
                let shared = lock(&self.shared);
                let pending = refresh_in_flight.is_none()
                    && shared.refresh_requested > shared.refresh_completed;
                (
                    (pending && !shared.rows_req_outstanding)
                        .then_some((shared.refresh_requested, shared.cursor)),
                    pending && shared.rows_req_outstanding,
                )
            };
            if waiting_on_gap {
                refresh_gap_deadline
                    .get_or_insert_with(|| tokio::time::Instant::now() + BACKFILL_DEADLINE);
            } else {
                refresh_gap_deadline = None;
            }
            if let Some((ticket, after)) = refresh {
                lock(&self.shared).rows_req_outstanding = true;
                let request = wire::encode(
                    frame_type::ROWS_REQ,
                    &wire::RowsReqHeader {
                        after,
                        exclude_own: false,
                    },
                    &[],
                );
                if pipe.tx.send(request).await.is_err() {
                    return SessionEnd::Reconnect;
                }
                refresh_in_flight = Some((ticket, tokio::time::Instant::now() + BACKFILL_DEADLINE));
            }
            let refresh_deadline = refresh_in_flight
                .map(|(_, at)| at)
                .or(refresh_gap_deadline)
                .unwrap_or_else(|| tokio::time::Instant::now() + Duration::from_secs(86_400));
            let quiet_probe_at = last_frame + self.tuning.probe_quiet;
            let deadline_at = probe_deadline
                .unwrap_or_else(|| tokio::time::Instant::now() + Duration::from_secs(86_400));
            let retry_at = lock(&self.shared)
                .retry_at
                .unwrap_or_else(|| tokio::time::Instant::now() + Duration::from_secs(86_400));
            tokio::select! {
                frame = pipe.rx.recv() => {
                    let Some(bytes) = frame else {
                        return SessionEnd::Reconnect;
                    };
                    last_frame = tokio::time::Instant::now();
                    probe_deadline = None;
                    let Some(frame) = wire::decode(&bytes) else {
                        tracing::warn!("chat2: unparseable frame");
                        return SessionEnd::Reconnect;
                    };
                    let refreshed_head = if frame.kind == frame_type::ROWS_DONE {
                        serde_json::from_value::<wire::RowsDoneHeader>(frame.header.clone()).ok()
                    } else {
                        None
                    };
                    if !self.handle_frame(frame) {
                        return SessionEnd::Reconnect;
                    }
                    if let Some(done) = refreshed_head
                        && let Some((ticket, _)) = refresh_in_flight.take()
                    {
                        let mut shared = lock(&self.shared);
                        if (shared.cursor >= done.head_seq || shared.relay_parked)
                            && !shared.needs_checkpoint
                            && !shared.gap_repair
                        {
                            shared.refresh_completed = shared.refresh_completed.max(ticket);
                        } else if shared.cursor < done.head_seq {
                            shared.gap_repair = true;
                            shared.row_gap_generation = shared.row_gap_generation.wrapping_add(1);
                        }
                    }
                    if !self.maybe_repair_gap(&mut pipe, &mut gap_repairs).await {
                        return SessionEnd::Reconnect;
                    }
                }
                _ = self.nudge_rx.recv() => {
                    if !self.push_pending(&mut pipe, &mut in_flight).await {
                        return SessionEnd::Reconnect;
                    }
                }
                frame = recv_relay(&mut relay_out) => {
                    if let Some(frame) = frame
                        && log_relay_out(&frame, "live")
                        && pipe.tx.send(frame).await.is_err()
                    {
                        return SessionEnd::Reconnect;
                    }
                }
                event = recv_relay_event(&mut relay_events) => {
                    let applied = matches!(event, Ok(crate::chat_relay::RelayEvent::Applied));
                    if applied && lock(&self.shared).relay_parked {
                        park_recheck = park_recheck.min(tokio::time::Instant::now() + RELAY_PARK_RECHECK);
                        park_wait = RELAY_PARK_RECHECK;
                    }
                }
                _ = tokio::time::sleep_until(park_recheck), if lock(&self.shared).relay_parked => {
                    if park_wait >= PARKED_REHELLO {
                        lock(&self.shared).park_wait = Some((park_wait * 2).min(RELAY_PARK_RECHECK_MAX));
                        return SessionEnd::Reconnect;
                    }
                    if let Some(relay) = &self.relay {
                        relay.ask_peers();
                    }
                    let after = {
                        let mut shared = lock(&self.shared);
                        shared.relay_parked = false;
                        shared.replaying_gap = true;
                        shared.rows_req_outstanding = true;
                        shared.cursor
                    };
                    let request = wire::encode(
                        frame_type::ROWS_REQ,
                        &wire::RowsReqHeader { after, exclude_own: false },
                        &[],
                    );
                    if pipe.tx.send(request).await.is_err() {
                        return SessionEnd::Reconnect;
                    }
                    park_recheck = tokio::time::Instant::now() + park_wait;
                    park_wait = (park_wait * 2).min(RELAY_PARK_RECHECK_MAX);
                    lock(&self.shared).park_wait = Some(park_wait);
                }
                beat = self.presence_rx.recv() => {
                    if let Some((header, payload)) = beat {
                        let frame = wire::encode(
                            frame_type::PRESENCE,
                            &header,
                            &payload,
                        );
                        if pipe.tx.send(frame).await.is_err() {
                            return SessionEnd::Reconnect;
                        }
                    }
                }
                ctrl = self.ctrl_rx.recv() => {
                    if let Some(frame) = ctrl
                        && pipe.tx.send(frame).await.is_err()
                    {
                        return SessionEnd::Reconnect;
                    }
                }
                _ = self.probe_rx.recv() => {
                    if !self.send_probe(&mut pipe, &mut probe_deadline).await {
                        return SessionEnd::Reconnect;
                    }
                }
                _ = tokio::time::sleep_until(refresh_deadline), if refresh_in_flight.is_some() || refresh_gap_deadline.is_some() => {
                    tracing::warn!("chat2: wake catch-up timed out; redialing");
                    return SessionEnd::Reconnect;
                }
                _ = self.redial_rx.recv() => {
                    tracing::info!("chat2: redial requested");
                    return SessionEnd::Reconnect;
                }
                _ = tokio::time::sleep_until(retry_at) => {
                    lock(&self.shared).retry_at = None;
                    if !self.push_head(&mut pipe).await {
                        return SessionEnd::Reconnect;
                    }
                }
                _ = tokio::time::sleep_until(quiet_probe_at) => {
                    if !self.send_probe(&mut pipe, &mut probe_deadline).await {
                        return SessionEnd::Reconnect;
                    }
                    last_frame = tokio::time::Instant::now();
                }
                _ = tokio::time::sleep_until(deadline_at) => {
                    tracing::warn!("chat2: probe unanswered past deadline; redialing");
                    return SessionEnd::Reconnect;
                }
                _ = self.shutdown.changed() => {
                    if *self.shutdown.borrow() {
                        return SessionEnd::Stop;
                    }
                }
            }
        }
    }

    async fn send_probe(
        &self,
        pipe: &mut BinPipe,
        probe_deadline: &mut Option<tokio::time::Instant>,
    ) -> bool {
        let frame = wire::encode(frame_type::PROBE, &serde_json::json!({}), &[]);
        if pipe.tx.send(frame).await.is_err() {
            return false;
        }
        if probe_deadline.is_none() {
            *probe_deadline = Some(tokio::time::Instant::now() + PROBE_DEADLINE);
        }
        true
    }

    async fn push_head(&self, pipe: &mut BinPipe) -> bool {
        if flags_read_only(&self.flags) {
            return true;
        }
        let push = {
            let shared = lock(&self.shared);
            if shared.rejecting > 0 || shared.closed {
                return true;
            }
            shared.pending.front().cloned()
        };
        let Some(push) = push else { return true };
        match ensure_durable(&self.shared, self.sink.as_ref(), &push) {
            DurablePush::Ready => {}
            DurablePush::Skip => return true,
            DurablePush::Failed => return false,
        }
        let frame = wire::encode(
            self.push_kind(),
            &wire::PushHeader {
                batch_id: &push.batch_id,
            },
            &push.bytes,
        );
        pipe.tx.send(frame).await.is_ok()
    }

    fn push_kind(&self) -> u8 {
        use std::sync::atomic::Ordering::Relaxed;
        let queue = self.relay.as_ref().is_some_and(|relay| relay.queue_pushes());
        if queue && self.flags.room_answer.load(Relaxed) == ROOM_HAS_LAYER {
            frame_type::ENQUEUE
        } else {
            frame_type::PUSH
        }
    }

    fn spawn_offline_sync(&self) {
        use std::sync::atomic::Ordering::Relaxed;
        if crate::wake::is_resting() {
            return;
        }
        let Some(transport) = self.transport.clone() else {
            return;
        };
        let Some(busy_guard) = try_claim_offline_sync(&self.sync_busy, &self.flags) else {
            return;
        };
        let shared = self.shared.clone();
        let sink = self.sink.clone();
        let fetcher = self.fetcher.clone();
        let checkpoint_gate = self.checkpoint_gate.clone();
        let relay_client = self.relay.is_some();
        let events = self.events.clone();
        let amnesty = self.cursor_amnesty_done.clone();
        let failed_dials = self.flags.failed_dials.load(Relaxed);
        let failing_for = {
            let mut since = lock(&self.flags.failing_since);
            if failed_dials == 0 {
                *since = None;
            } else {
                since.get_or_insert_with(tokio::time::Instant::now);
            }
            since.map_or(Duration::ZERO, |at| at.elapsed())
        };
        let dials_failing = self.relay.is_some()
            && failed_dials >= FALLBACK_AFTER_FAILED_DIALS
            && failing_for >= FALLBACK_AFTER_FAILING_FOR;
        let socketless = self.flags.socketless.load(Relaxed);
        let hold_for_queue = !socketless
            && failing_for < QUEUE_HOLD_WHILE_DIALING
            && self.relay.as_ref().is_some_and(|relay| relay.queue_pushes());
        let flags = self.flags.clone();
        let task = tokio::spawn(async move {
            let _busy_guard = busy_guard;
            let read_only = flags_read_only(&flags);
            let batches: Vec<PendingPush> = if hold_for_queue || read_only {
                Vec::new()
            } else {
                let sh = lock(&shared);
                if sh.rejecting > 0 || sh.closed {
                    Vec::new()
                } else {
                    sh.pending.iter().cloned().collect()
                }
            };
            for push in batches {
                match ensure_durable(&shared, sink.as_ref(), &push) {
                    DurablePush::Ready => {}
                    DurablePush::Skip | DurablePush::Failed => break,
                }
                match transport.push(push.batch_id, push.bytes).await {
                    Ok(ack) => {
                        clear_throttle(&flags.http_backoff);
                        if let Ok(v) = serde_json::from_str::<serde_json::Value>(&ack) {
                            if let (Some(b), Some(seq)) = (v["batchId"].as_str(), v["seq"].as_u64())
                            {
                                let mut sh = lock(&shared);
                                if sink.acknowledge_update(b).is_ok() {
                                    sh.pending.retain(|p| p.batch_id != b);
                                }
                                if seq <= sh.cursor + 1 {
                                    sh.cursor = sh.cursor.max(seq);
                                }
                                let cursor = sh.cursor;
                                drop(sh);
                                sink.advance_cursor(cursor);
                                let _ = events.send(ChatEvent::Applied);
                            }
                        }
                    }
                    Err(SyncError::Throttled {
                        message,
                        retry_after,
                    }) => {
                        let wait = note_throttle(&flags.http_backoff, retry_after);
                        tracing::warn!(
                            error = %message,
                            wait_ms = wait.as_millis() as u64,
                            "chat2: http push throttled; backing off"
                        );
                        return;
                    }
                    Err(err) => {
                        tracing::warn!(error = %err, "chat2: http push failed; will retry");
                        break;
                    }
                }
            }
            let (cursor, replay_epoch, mut was_live, refresh_ticket, gap_generation) = {
                let mut sh = lock(&shared);
                let was_live = sh.http_live_epoch.take() == Some(sh.http_replay_epoch);
                (
                    sh.cursor,
                    sh.http_replay_epoch,
                    was_live,
                    sh.refresh_requested,
                    sh.row_gap_generation,
                )
            };
            let pull = if socketless {
                transport.fetch_rows_fallback(cursor)
            } else {
                transport.fetch_rows(cursor)
            };
            let body = match pull.await {
                Ok(body) => {
                    clear_throttle(&flags.http_backoff);
                    if dials_failing && !flags.connected.load(Relaxed) {
                        flags.socketless.store(true, Relaxed);
                    }
                    body
                }
                Err(SyncError::Throttled {
                    message,
                    retry_after,
                }) => {
                    let wait = note_throttle(&flags.http_backoff, retry_after);
                    tracing::warn!(
                        error = %message,
                        wait_ms = wait.as_millis() as u64,
                        "chat2: http pull throttled; backing off"
                    );
                    let mut sh = lock(&shared);
                    sh.http_replay_epoch = sh.http_replay_epoch.wrapping_add(1);
                    return;
                }
                Err(err) => {
                    tracing::warn!(error = %err, "chat2: http pull failed; will retry");
                    let mut sh = lock(&shared);
                    sh.http_replay_epoch = sh.http_replay_epoch.wrapping_add(1);
                    return;
                }
            };
            let mut frames: Vec<wire::WireFrame> = Vec::new();
            let mut off = 0usize;
            while off + 4 <= body.len() {
                let len =
                    u32::from_le_bytes([body[off], body[off + 1], body[off + 2], body[off + 3]])
                        as usize;
                off += 4;
                if off + len > body.len() {
                    break;
                }
                if let Some(frame) = wire::decode(&body[off..off + len]) {
                    frames.push(frame);
                }
                off += len;
            }
            let mut iter = frames.into_iter();
            let Some(state_frame) = iter.next() else {
                return;
            };
            if state_frame.kind == frame_type::STATE {
                if let Ok(state) =
                    serde_json::from_value::<wire::StateHeader>(state_frame.header.clone())
                {
                    flags.server_read_only.store(
                        state_is_read_only(&state),
                        std::sync::atomic::Ordering::Release,
                    );
                    {
                        let mut sh = lock(&shared);
                        sh.server = Some(state.clone());
                        if !state_frame.payload.is_empty()
                            && sh.room_frontier != state_frame.payload
                        {
                            sh.room_frontier = state_frame.payload.to_vec();
                            sh.parked_checkpoint_tried = false;
                        }
                    }
                    if !state_frame.payload.is_empty() {
                        sink.observe_checkpoint_frontier(&state_frame.payload);
                    }
                    apply_cursor_amnesty(&shared, sink.as_ref(), &state, &amnesty);
                    let repaired_cursor = lock(&shared).cursor;
                    if repaired_cursor < cursor && cursor <= state.head_seq {
                        return;
                    }
                    let (repair_causal_history, repair_generation) = {
                        let shared = lock(&shared);
                        (shared.needs_checkpoint, shared.causal_gap_generation)
                    };
                    let contained = state.checkpoint_size == 0
                        || (!repair_causal_history && sink.contains_frontier(&state_frame.payload));
                    let deferred = !contained && !repair_causal_history && sink.relay_defer_checkpoint();
                    {
                        let mut sh = lock(&shared);
                        sh.checkpoint_deferred = deferred;
                        if deferred {
                            sh.room_frontier = state_frame.payload.to_vec();
                        }
                        if relay_client && contained && state.checkpoint_size > 0 {
                            sh.parked_checkpoint_tried = true;
                        }
                    }
                    let plan = plan_catch_up(cursor, &state, contained || deferred);
                    if repair_causal_history || cursor > state.head_seq {
                        was_live = false;
                    }
                    if cursor > state.head_seq {
                        sink.reset_cursor(0);
                    }
                    if let CatchUpPlan::CheckpointThenRows { .. } = plan {
                        was_live = false;
                        let fetched = tokio::time::timeout(
                            CHECKPOINT_FETCH_DEADLINE,
                            fetch_once(
                                checkpoint_gate,
                                fetcher.clone(),
                                sink.clone(),
                                state_frame.payload.to_vec(),
                                repair_causal_history,
                            ),
                        )
                        .await;
                        match fetched {
                            Ok(Ok((_gate, bytes))) => {
                                if let Some(bytes) = bytes
                                    && sink.apply_checkpoint(&bytes, state.checkpoint_seq).is_err()
                                {
                                    return;
                                }
                                if relay_client {
                                    let mut sh = lock(&shared);
                                    sh.room_frontier = state_frame.payload.to_vec();
                                    sh.parked_checkpoint_tried = true;
                                }
                                let _ = events.send(ChatEvent::Applied);
                            }
                            _ => {
                                return;
                            }
                        }
                    }
                    let after = match plan {
                        CatchUpPlan::RowsOnly { after }
                        | CatchUpPlan::CheckpointThenRows { after } => after,
                    };
                    let mut sh = lock(&shared);
                    sh.cursor = if sh.cursor > state.head_seq {
                        after
                    } else {
                        sh.cursor.max(after)
                    };
                    if sh.causal_gap_generation == repair_generation {
                        sh.needs_checkpoint = false;
                    }
                }
            }
            let mut applied = false;
            for frame in iter {
                match frame.kind {
                    frame_type::ROW => {
                        let Ok(row) = serde_json::from_value::<wire::RowHeader>(frame.header)
                        else {
                            continue;
                        };
                        let replay = {
                            let sh = lock(&shared);
                            !was_live || sh.http_replay_epoch != replay_epoch || sh.needs_checkpoint
                        };
                        apply_remote_row(&shared, sink.as_ref(), &frame.payload, row.seq, replay);
                        applied = true;
                    }
                    frame_type::ROWS_DONE => {
                        if let Ok(done) =
                            serde_json::from_value::<wire::RowsDoneHeader>(frame.header)
                        {
                            let mut caught_up_head = None;
                            let mut sh = lock(&shared);
                            if sh.http_replay_epoch == replay_epoch
                                && (sh.cursor >= done.head_seq || sh.relay_parked)
                                && !sh.needs_checkpoint
                            {
                                sh.http_live_epoch = Some(replay_epoch);
                                sh.caught_up = true;
                                if sh.row_gap_generation == gap_generation {
                                    sh.gap_repair = false;
                                }
                                if !sh.gap_repair {
                                    sh.refresh_completed = sh.refresh_completed.max(refresh_ticket);
                                    caught_up_head = Some(done.head_seq);
                                }
                            }
                            drop(sh);
                            if let Some(head_seq) = caught_up_head {
                                let _ = events.send(ChatEvent::CaughtUp { head_seq });
                            }
                        }
                    }
                    _ => {}
                }
            }
            if applied {
                let _ = events.send(ChatEvent::Applied);
            }
        });
        *lock(&self.offline_task) = Some(task);
    }

    async fn maybe_repair_gap(&self, pipe: &mut BinPipe, repairs: &mut u32) -> bool {
        const MAX_GAP_REPAIRS_PER_SESSION: u32 = 3;
        let (repair, after) = {
            let mut shared = lock(&self.shared);
            if shared.needs_checkpoint {
                return false;
            }
            if shared.rows_req_outstanding {
                return true;
            }
            (std::mem::take(&mut shared.gap_repair), shared.cursor)
        };
        if !repair {
            return true;
        }
        {
            let mut shared = lock(&self.shared);
            shared.replaying_gap = true;
            shared.rows_req_outstanding = true;
        }
        *repairs += 1;
        if *repairs > MAX_GAP_REPAIRS_PER_SESSION {
            tracing::warn!("chat2: gap repairs exhausted; redialing for a full catch-up");
            return false;
        }
        tracing::info!(
            after,
            attempt = *repairs,
            "chat2: backfilling over a row gap"
        );
        let req = wire::encode(
            frame_type::ROWS_REQ,
            &wire::RowsReqHeader {
                after,
                exclude_own: false,
            },
            &[],
        );
        pipe.tx.send(req).await.is_ok()
    }

    async fn push_pending(&self, pipe: &mut BinPipe, in_flight: &mut HashSet<String>) -> bool {
        if flags_read_only(&self.flags) {
            return true;
        }
        let batches: Vec<PendingPush> = {
            let shared = lock(&self.shared);
            in_flight.retain(|id| shared.pending.iter().any(|p| &p.batch_id == id));
            if shared.quota_blocked || shared.rejecting > 0 || shared.closed {
                return true;
            }
            shared
                .pending
                .iter()
                .filter(|p| !in_flight.contains(&p.batch_id))
                .cloned()
                .collect()
        };
        for push in batches {
            match ensure_durable(&self.shared, self.sink.as_ref(), &push) {
                DurablePush::Ready => {}
                DurablePush::Skip => break,
                DurablePush::Failed => return false,
            }
            let frame = wire::encode(
                self.push_kind(),
                &wire::PushHeader {
                    batch_id: &push.batch_id,
                },
                &push.bytes,
            );
            if pipe.tx.send(frame).await.is_err() {
                return false;
            }
            in_flight.insert(push.batch_id);
        }
        true
    }

    fn handle_frame(&self, frame: wire::WireFrame) -> bool {
        self.handle_frame_with_replay(frame, false)
    }

    fn handle_frame_with_replay(&self, frame: wire::WireFrame, replay: bool) -> bool {
        use std::sync::atomic::Ordering::Relaxed;
        if frame.kind == frame_type::RELAY {
            tracing::trace!(replay, "chat2 frame in: relay");
        } else {
            tracing::debug!(kind = frame.kind, replay, "chat2 frame in");
        }
        match frame.kind {
            frame_type::ROW => {
                let Ok(row) = serde_json::from_value::<wire::RowHeader>(frame.header) else {
                    return false;
                };
                let replay = replay || lock(&self.shared).replaying_gap;
                apply_remote_row(
                    &self.shared,
                    self.sink.as_ref(),
                    &frame.payload,
                    row.seq,
                    replay,
                );
                let _ = self.events.send(ChatEvent::Applied);
            }
            frame_type::ACK => {
                let Ok(ack) = serde_json::from_value::<wire::AckHeader>(frame.header) else {
                    return false;
                };
                let mut shared = lock(&self.shared);
                if self.sink.acknowledge_update(&ack.batch_id).is_ok() {
                    shared.pending.retain(|p| p.batch_id != ack.batch_id);
                } else {
                    shared.retry_at = Some(tokio::time::Instant::now() + QUOTA_RETRY);
                }
                if ack.seq > shared.cursor + 1 && shared.relay_parked {
                } else if ack.seq > shared.cursor + 1 {
                    shared.gap_repair = true;
                    shared.row_gap_generation = shared.row_gap_generation.wrapping_add(1);
                    tracing::warn!(
                        seq = ack.seq,
                        cursor = shared.cursor,
                        "chat2: ack gap detected; holding cursor and requesting backfill"
                    );
                } else {
                    shared.cursor = shared.cursor.max(ack.seq);
                }
                let cursor = shared.cursor;
                if shared.quota_blocked {
                    if shared.pending.is_empty() {
                        shared.quota_blocked = false;
                    } else {
                        shared.retry_at = Some(tokio::time::Instant::now());
                    }
                }
                drop(shared);
                self.sink.advance_cursor(cursor);
                let _ = self.events.send(ChatEvent::Applied);
            }
            frame_type::QUEUED if self.relay.is_some() => {
                let Some(batch_id) = frame.header["batchId"].as_str() else {
                    return false;
                };
                let mut shared = lock(&self.shared);
                if self.sink.acknowledge_update(batch_id).is_ok() {
                    shared.pending.retain(|p| p.batch_id != batch_id);
                } else {
                    shared.retry_at = Some(tokio::time::Instant::now() + QUOTA_RETRY);
                }
                if shared.quota_blocked {
                    if shared.pending.is_empty() {
                        shared.quota_blocked = false;
                    } else {
                        shared.retry_at = Some(tokio::time::Instant::now());
                    }
                }
                drop(shared);
                let _ = self.events.send(ChatEvent::Applied);
            }
            kind if self.relay.is_some() && wire::is_relay_frame(kind) => {
                if let Some(relay) = &self.relay {
                    relay.room_frame(frame);
                }
            }
            frame_type::PRESENCE => {
                if let Ok(header) =
                    serde_json::from_value::<wire::PresenceInHeader>(frame.header.clone())
                {
                    let payload_json = serde_json::from_slice::<serde_json::Value>(&frame.payload)
                        .ok();
                    let payload_str = |key: &str| {
                        payload_json
                            .as_ref()
                            .and_then(|v| v.get(key))
                            .and_then(|v| v.as_str())
                            .map(ToOwned::to_owned)
                    };
                    let user_id = header
                        .user_id
                        .clone()
                        .or_else(|| payload_str("userId"))
                        .unwrap_or_default();
                    let device_id = if header.device.is_empty() {
                        payload_str("deviceId").unwrap_or_default()
                    } else {
                        header.device
                    };
                    let state_raw = header.state.clone().or_else(|| payload_str("state"));
                    let state = match state_raw {
                        Some(raw) => serde_json::from_value::<zeron_proto::PresenceState>(
                            serde_json::Value::String(raw),
                        )
                        .unwrap_or(zeron_proto::PresenceState::Unknown),
                        None => zeron_proto::PresenceState::Viewing,
                    };
                    let role = header
                        .role
                        .clone()
                        .or_else(|| payload_str("role"))
                        .map(|raw| {
                            serde_json::from_value::<zeron_proto::ShareRole>(
                                serde_json::Value::String(raw),
                            )
                            .unwrap_or(zeron_proto::ShareRole::Unknown)
                        });
                    let key_user = if user_id.is_empty() {
                        device_id.clone()
                    } else {
                        user_id.clone()
                    };
                    let mut shared = lock(&self.shared);
                    if state == zeron_proto::PresenceState::Left {
                        shared.presence.remove(&(key_user, device_id));
                    } else {
                        shared.presence.insert(
                            (key_user, device_id.clone()),
                            zeron_proto::PresenceMember {
                                user_id,
                                device_id,
                                state,
                                role,
                                updated_at: header.at,
                            },
                        );
                    }
                }
                let _ = self.events.send(ChatEvent::Presence);
            }
            frame_type::COMMENT_EVENT => {
                if let Some(ev) = wire::parse_comment_event(&frame) {
                    let mut shared = lock(&self.shared);
                    shared.comments_head_seq = shared.comments_head_seq.max(ev.comment.seq);
                    shared
                        .comments
                        .insert(ev.comment.id.clone(), ev.comment.clone());
                    drop(shared);
                    let _ = self.events.send(ChatEvent::CommentEvent {
                        op: ev.op,
                        comment: ev.comment,
                    });
                }
            }
            frame_type::COMMENTS_SYNC => {
                if let Some(sync) = wire::parse_comments_sync(&frame) {
                    let mut shared = lock(&self.shared);
                    shared.comments_head_seq = shared.comments_head_seq.max(sync.head_seq);
                    for comment in &sync.comments {
                        shared.comments_head_seq = shared.comments_head_seq.max(comment.seq);
                        shared.comments.insert(comment.id.clone(), comment.clone());
                    }
                    drop(shared);
                    let _ = self.events.send(ChatEvent::CommentsSync {
                        head_seq: sync.head_seq,
                        comments: sync.comments,
                    });
                }
            }
            frame_type::ROWS_DONE => {
                let mut shared = lock(&self.shared);
                shared.replaying_gap = false;
                shared.rows_req_outstanding = false;
            }
            frame_type::PROBE_OK => {
                if let Ok(probe) = serde_json::from_value::<wire::ProbeOkHeader>(frame.header) {
                    if let Some(server) = &mut lock(&self.shared).server {
                        server.head_seq = server.head_seq.max(probe.head_seq);
                    }
                }
            }
            frame_type::STATE => {
                if let Ok(state) = serde_json::from_value::<wire::StateHeader>(frame.header) {
                    let ro = state_is_read_only(&state);
                    let was_ro = self
                        .flags
                        .server_read_only
                        .swap(ro, std::sync::atomic::Ordering::Release);
                    let mut shared = lock(&self.shared);
                    shared.server = Some(state);
                    if !frame.payload.is_empty() && shared.room_frontier != frame.payload {
                        shared.room_frontier = frame.payload.to_vec();
                        shared.parked_checkpoint_tried = false;
                    }
                    let should_nudge = was_ro
                        && !ro
                        && !self
                            .flags
                            .explicit_read_only
                            .load(std::sync::atomic::Ordering::Acquire)
                        && !shared.pending.is_empty();
                    drop(shared);
                    if should_nudge {
                        let _ = self.nudge.try_send(());
                    }
                }
                if !frame.payload.is_empty() {
                    self.sink.observe_checkpoint_frontier(&frame.payload);
                }
            }
            frame_type::ERROR => {
                self.flags.rejected.fetch_add(1, Relaxed);
                let code = frame.header["code"].as_str().unwrap_or("?").to_string();
                let message = frame.header["message"].as_str().unwrap_or("").to_string();
                let batch_id = frame.header["batchId"].as_str().unwrap_or("");
                match code.as_str() {
                    "too_large" | "empty" | "bad_push" if !batch_id.is_empty() => {
                        let Some(scope) = RejectionScope::enter(
                            &self.shared,
                            &self.rejection_done,
                            self.sink.as_ref(),
                        ) else {
                            return false;
                        };
                        if let Err(err) = self.sink.reject_update(batch_id) {
                            tracing::error!(%err, "chat2: cannot persist checkpoint obligation");
                            return false;
                        }
                        let (dropped, parked_undurable) = {
                            let mut shared = lock(&self.shared);
                            shared.rejection_epoch = shared.rejection_epoch.wrapping_add(1);
                            let result = if let Some(pos) = shared
                                .pending
                                .iter()
                                .position(|p| p.batch_id == batch_id)
                            {
                                shared.pending.remove(pos);
                                let mut parked = Vec::new();
                                while pos < shared.pending.len() {
                                    if let Some(item) = shared.pending.remove(pos)
                                        && !item.durable
                                    {
                                        parked.push((item.batch_id, item.bytes));
                                    }
                                }
                                (true, parked)
                            } else {
                                (false, Vec::new())
                            };
                            if shared.quota_blocked {
                                if shared.pending.is_empty() {
                                    shared.quota_blocked = false;
                                } else {
                                    shared.retry_at = Some(tokio::time::Instant::now());
                                }
                            }
                            result
                        };
                        if !parked_undurable.is_empty() {
                            self.sink.park_undurable_updates(parked_undurable);
                        }
                        scope.finish(true);
                        if dropped {
                            tracing::error!(
                                code,
                                batch_id,
                                "chat2: batch permanently rejected — retired \
                                 from the replay queue"
                            );
                            let _ = self.events.send(ChatEvent::PushRejected);
                        }
                    }
                    "quota" => {
                        let mut shared = lock(&self.shared);
                        shared.quota_blocked = true;
                        shared.retry_at = Some(tokio::time::Instant::now() + QUOTA_RETRY);
                    }
                    "read_only" | "frozen" => {
                        self.flags
                            .server_read_only
                            .store(true, std::sync::atomic::Ordering::Release);
                    }
                    _ => {}
                }
                tracing::warn!(code, message, "chat2: server rejected a frame");
            }
            other => {
                tracing::debug!(kind = other, "chat2: ignoring unknown frame type");
            }
        }
        true
    }
}

async fn fetch_once(
    gate: Arc<tokio::sync::Mutex<()>>,
    fetcher: Arc<dyn CheckpointFetcher>,
    sink: Arc<dyn ChatDocSink>,
    frontier: Vec<u8>,
    repair: bool,
) -> Result<(tokio::sync::OwnedMutexGuard<()>, Option<Vec<u8>>), SyncError> {
    let held = gate.lock_owned().await;
    if !repair && sink.contains_frontier(&frontier) {
        return Ok((held, None));
    }
    let bytes = fetcher.fetch().await?;
    Ok((held, Some(bytes)))
}

fn log_relay_out(frame: &[u8], stage: &str) -> bool {
    let kind = frame.first().copied().unwrap_or(0);
    if kind == frame_type::RELAY {
        tracing::trace!(stage, "chat2 frame out: relay");
    } else {
        tracing::debug!(kind, stage, "chat2 frame out");
    }
    true
}

async fn recv_relay(rx: &mut Option<mpsc::Receiver<Vec<u8>>>) -> Option<Vec<u8>> {
    match rx {
        Some(rx) => rx.recv().await,
        None => std::future::pending().await,
    }
}

async fn recv_relay_event(
    rx: &mut Option<broadcast::Receiver<crate::chat_relay::RelayEvent>>,
) -> Result<crate::chat_relay::RelayEvent, broadcast::error::RecvError> {
    match rx {
        Some(rx) => rx.recv().await,
        None => std::future::pending().await,
    }
}

#[cfg(test)]
mod tests;
