
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use futures::future::BoxFuture;
use serde::{Deserialize, Serialize};
use tokio::sync::{broadcast, mpsc, oneshot, watch};
use tokio_tungstenite::tungstenite::Message as WsMessage;

use zeron_doc::{PendingBatch, RegistryDoc, RegistryRow, StateOutcome};

use crate::types::{RoomStatsSnapshot, StaticUrl, SyncError, UrlProvider};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
const HELLO_DEADLINE: Duration = Duration::from_secs(15);
const PROBE_DEADLINE: Duration = Duration::from_secs(10);
const PRESENCE_TTL: Duration = Duration::from_secs(30);
const BACKOFF_BASE: Duration = Duration::from_millis(250);
const BACKOFF_CAP: Duration = Duration::from_secs(16);
const STABLE_RESET: Duration = Duration::from_secs(30);
const OFFLINE_PARK_RECHECK: Duration = Duration::from_secs(30);

const PROBE_QUIET_DEFAULT: Duration = Duration::from_secs(900);

#[derive(Clone, Copy, Debug)]
pub struct RegistryTuning {
    pub probe_quiet: Duration,
    pub rejoin_beat_window: Duration,
}

impl Default for RegistryTuning {
    fn default() -> Self {
        Self {
            probe_quiet: PROBE_QUIET_DEFAULT,
            rejoin_beat_window: Duration::from_secs(35),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RegistryEvent {
    Connected,
    Disconnected,
    Applied,
    Presence,
}

#[derive(Serialize)]
#[serde(tag = "t", rename_all = "lowercase")]
enum ClientFrame<'a> {
    Hello {
        cursor: Option<u64>,
        device: &'a str,
    },
    Push {
        batch: &'a str,
        ops: &'a [zeron_doc::RowOp],
    },
    Presence {
        at: i64,
    },
    Probe,
}

#[derive(Deserialize)]
#[serde(tag = "t", rename_all = "lowercase")]
enum ServerFrame {
    State {
        seq: u64,
        full: bool,
        #[serde(rename = "gcFloor", default)]
        gc_floor: u64,
        rows: Vec<RegistryRow>,
        #[serde(default)]
        presence: HashMap<String, i64>,
    },
    Rows {
        seq: u64,
        rows: Vec<RegistryRow>,
    },
    Ack {
        batch: String,
        seq: u64,
        #[allow(dead_code)]
        applied: u64,
    },
    Presence {
        device: String,
        at: i64,
    },
    #[serde(rename = "probe-ok")]
    ProbeOk {
        #[allow(dead_code)]
        seq: u64,
    },
    Error {
        code: String,
        message: String,
        /// The refused push's batch id (servers from 2026-11 on; older ones
        /// never name it).
        #[serde(default)]
        batch: Option<String>,
        /// No replay of that batch can succeed.
        #[serde(default)]
        permanent: bool,
    },
}

pub(crate) struct TextPipe {
    pub(crate) tx: mpsc::Sender<String>,
    pub(crate) rx: mpsc::Receiver<String>,
}

pub(crate) trait TextConnector: Send + Sync + 'static {
    fn connect(&self) -> BoxFuture<'static, Result<TextPipe, SyncError>>;
}

pub trait RegistryTransport: Send + Sync + 'static {
    fn fetch(&self, since: u64) -> BoxFuture<'static, Result<String, SyncError>>;
    fn push(&self, body: String) -> BoxFuture<'static, Result<String, SyncError>>;
}

struct WsTextConnector {
    url: Arc<dyn UrlProvider>,
}

impl TextConnector for WsTextConnector {
    fn connect(&self) -> BoxFuture<'static, Result<TextPipe, SyncError>> {
        let provider = self.url.clone();
        Box::pin(async move {
            let url = provider.url().await?;
            let ws = crate::dial::connect_ws(&url)
                .await
                .map_err(|e| SyncError::WebSocket(e.to_string()))?;
            let (out_tx, out_rx) = mpsc::channel(64);
            let (in_tx, in_rx) = mpsc::channel(64);
            tokio::spawn(crate::socket::pump(
                ws,
                out_rx,
                in_tx,
                WsMessage::Text,
                |frame| match frame {
                    WsMessage::Text(text) if text != "pong" => Some(text),
                    _ => None,
                },
            ));
            Ok(TextPipe {
                tx: out_tx,
                rx: in_rx,
            })
        })
    }
}

#[derive(Default)]
struct Stats {
    connected: std::sync::atomic::AtomicBool,
    synced: std::sync::atomic::AtomicBool,
    last_pushed_ms: std::sync::atomic::AtomicI64,
    last_ack_ms: std::sync::atomic::AtomicI64,
    rejoins: std::sync::atomic::AtomicU64,
    probes: std::sync::atomic::AtomicU64,
    full_resyncs: std::sync::atomic::AtomicU64,
    disconnects: std::sync::atomic::AtomicU64,
    rejected: std::sync::atomic::AtomicU64,
    retry_at_ms: std::sync::atomic::AtomicI64,
    dial_seq: std::sync::atomic::AtomicU64,
    last_failure: Mutex<Option<String>>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReconnectState {
    pub retry_at_ms: i64,
    pub last_failure: Option<String>,
}

impl Stats {
    fn snapshot(&self) -> RoomStatsSnapshot {
        use std::sync::atomic::Ordering::Relaxed;
        RoomStatsSnapshot {
            connected: self.connected.load(Relaxed),
            synced: self.synced.load(Relaxed),
            last_pushed_ms: self.last_pushed_ms.load(Relaxed),
            last_ack_ms: self.last_ack_ms.load(Relaxed),
            rejoins: self.rejoins.load(Relaxed),
            probes: self.probes.load(Relaxed),
            full_resyncs: self.full_resyncs.load(Relaxed),
            disconnects: self.disconnects.load(Relaxed),
            rejected: self.rejected.load(Relaxed),
        }
    }
}

fn epoch_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

pub struct RegistryClient {
    doc: Arc<Mutex<RegistryDoc>>,
    events: broadcast::Sender<RegistryEvent>,
    shutdown: watch::Sender<bool>,
    nudge: mpsc::Sender<()>,
    probe: mpsc::Sender<()>,
    redial: mpsc::Sender<()>,
    presence_out: mpsc::Sender<i64>,
    presence: Arc<Mutex<HashMap<String, (i64, tokio::time::Instant)>>>,
    own_beat: Arc<std::sync::atomic::AtomicI64>,
    last_asked: Arc<Mutex<Option<tokio::time::Instant>>>,
    stats: Arc<Stats>,
    task: Option<tokio::task::JoinHandle<()>>,
}

impl RegistryClient {
    pub async fn connect(
        url: &str,
        doc: Arc<Mutex<RegistryDoc>>,
        device_id: &str,
    ) -> Result<Self, SyncError> {
        Self::connect_via(Arc::new(StaticUrl(url.to_string())), doc, device_id).await
    }

    pub async fn connect_via(
        provider: Arc<dyn UrlProvider>,
        doc: Arc<Mutex<RegistryDoc>>,
        device_id: &str,
    ) -> Result<Self, SyncError> {
        Self::connect_via_tuned(provider, doc, device_id, RegistryTuning::default()).await
    }

    pub async fn connect_via_tuned(
        provider: Arc<dyn UrlProvider>,
        doc: Arc<Mutex<RegistryDoc>>,
        device_id: &str,
        tuning: RegistryTuning,
    ) -> Result<Self, SyncError> {
        let connector = Arc::new(WsTextConnector { url: provider });
        Self::connect_with_transport(connector, doc, device_id, tuning, None).await
    }

    pub async fn connect_via_transport(
        provider: Arc<dyn UrlProvider>,
        doc: Arc<Mutex<RegistryDoc>>,
        device_id: &str,
        tuning: RegistryTuning,
        transport: Arc<dyn RegistryTransport>,
    ) -> Result<Self, SyncError> {
        let connector = Arc::new(WsTextConnector { url: provider });
        Self::connect_with_transport(connector, doc, device_id, tuning, Some(transport)).await
    }

    pub(crate) async fn connect_with_tuned(
        connector: Arc<dyn TextConnector>,
        doc: Arc<Mutex<RegistryDoc>>,
        device_id: &str,
        tuning: RegistryTuning,
    ) -> Result<Self, SyncError> {
        Self::connect_with_transport(connector, doc, device_id, tuning, None).await
    }

    pub(crate) async fn connect_with_transport(
        connector: Arc<dyn TextConnector>,
        doc: Arc<Mutex<RegistryDoc>>,
        device_id: &str,
        tuning: RegistryTuning,
        transport: Option<Arc<dyn RegistryTransport>>,
    ) -> Result<Self, SyncError> {
        let (events, _) = broadcast::channel(256);
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let (ready_tx, ready_rx) = oneshot::channel();
        let (nudge_tx, nudge_rx) = mpsc::channel(1);
        let (probe_tx, probe_rx) = mpsc::channel(1);
        let (redial_tx, redial_rx) = mpsc::channel(1);
        let (presence_tx, presence_rx) = mpsc::channel(4);
        let presence = Arc::new(Mutex::new(HashMap::new()));
        let own_beat = Arc::new(std::sync::atomic::AtomicI64::new(0));
        let last_asked = Arc::new(Mutex::new(None));
        let stats = Arc::new(Stats::default());

        let actor = Actor {
            doc: doc.clone(),
            device_id: device_id.to_string(),
            connector,
            tuning,
            events: events.clone(),
            shutdown: shutdown_rx,
            nudge_rx,
            nudge_tx: nudge_tx.clone(),
            probe_rx,
            redial_rx,
            presence_rx,
            presence: presence.clone(),
            own_beat: own_beat.clone(),
            last_asked: last_asked.clone(),
            stats: stats.clone(),
            transport,
            sync_busy: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        };
        let task = tokio::spawn(actor.run(ready_tx));

        match ready_rx.await {
            Ok(Ok(())) => Ok(Self {
                doc,
                events,
                shutdown: shutdown_tx,
                nudge: nudge_tx,
                probe: probe_tx,
                redial: redial_tx,
                presence_out: presence_tx,
                presence,
                own_beat,
                last_asked,
                stats,
                task: Some(task),
            }),
            Ok(Err(err)) => {
                task.abort();
                Err(err)
            }
            Err(_) => {
                task.abort();
                Err(SyncError::Closed)
            }
        }
    }

    pub fn doc(&self) -> &Arc<Mutex<RegistryDoc>> {
        &self.doc
    }

    pub fn events(&self) -> broadcast::Receiver<RegistryEvent> {
        self.events.subscribe()
    }

    pub fn nudge(&self) {
        let _ = self.nudge.try_send(());
    }

    pub fn set_presence(&self, at: i64) {
        *lock(&self.last_asked) = Some(tokio::time::Instant::now());
        let _ = self.presence_out.try_send(at);
    }

    pub fn presence(&self) -> HashMap<String, i64> {
        let now = tokio::time::Instant::now();
        lock(&self.presence)
            .iter()
            .filter(|(_, (_, seen))| now.duration_since(*seen) < PRESENCE_TTL)
            .map(|(device, (at, _))| (device.clone(), *at))
            .collect()
    }

    pub fn own_presence(&self) -> Option<i64> {
        match self.own_beat.load(std::sync::atomic::Ordering::Relaxed) {
            0 => None,
            at => Some(at),
        }
    }

    pub fn probe(&self) {
        let _ = self.probe.try_send(());
    }

    pub fn redial(&self) {
        let _ = self.redial.try_send(());
    }

    pub fn stats(&self) -> RoomStatsSnapshot {
        self.stats.snapshot()
    }

    pub fn reconnect_state(&self) -> ReconnectState {
        ReconnectState {
            retry_at_ms: self
                .stats
                .retry_at_ms
                .load(std::sync::atomic::Ordering::Relaxed),
            last_failure: lock(&self.stats.last_failure).clone(),
        }
    }

    pub async fn shutdown(mut self) {
        let _ = self.shutdown.send(true);
        if let Some(task) = self.task.take() {
            let _ = task.await;
        }
    }
}

impl Drop for RegistryClient {
    fn drop(&mut self) {
        if let Some(task) = &self.task {
            task.abort();
        }
    }
}

struct Actor {
    doc: Arc<Mutex<RegistryDoc>>,
    device_id: String,
    connector: Arc<dyn TextConnector>,
    tuning: RegistryTuning,
    events: broadcast::Sender<RegistryEvent>,
    shutdown: watch::Receiver<bool>,
    nudge_rx: mpsc::Receiver<()>,
    /// Wakes the socket's push: the HTTPS fallback, done, hands back what it
    /// held (and what waited behind it) to a socket that joined meanwhile.
    nudge_tx: mpsc::Sender<()>,
    probe_rx: mpsc::Receiver<()>,
    redial_rx: mpsc::Receiver<()>,
    presence_rx: mpsc::Receiver<i64>,
    presence: Arc<Mutex<HashMap<String, (i64, tokio::time::Instant)>>>,
    own_beat: Arc<std::sync::atomic::AtomicI64>,
    last_asked: Arc<Mutex<Option<tokio::time::Instant>>>,
    stats: Arc<Stats>,
    transport: Option<Arc<dyn RegistryTransport>>,
    sync_busy: Arc<std::sync::atomic::AtomicBool>,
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
                .stats
                .dial_seq
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
                + 1;
            let dial = tokio::time::timeout(CONNECT_TIMEOUT, self.connector.connect()).await;
            let pipe = match dial {
                Ok(Ok(pipe)) => pipe,
                Ok(Err(err)) => {
                    if let Some(ready) = ready.take() {
                        let _ = ready.send(Err(err));
                        return;
                    }
                    tracing::warn!(error = %err, attempt, "registry dial failed; backing off");
                    self.note_failure(format!("dial failed: {err}"));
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
                    tracing::warn!(attempt, "registry dial timed out; backing off");
                    self.note_failure("dial timed out".into());
                    self.spawn_offline_sync();
                    match self.wait_backoff(&mut wake, &mut online, backoff).await {
                        Waited::Shutdown => return,
                        Waited::Woke => backoff = BACKOFF_BASE,
                        Waited::Elapsed => backoff = (backoff * 2).min(BACKOFF_CAP),
                    }
                    continue;
                }
            };

            let session_started = tokio::time::Instant::now();
            let end = tokio::select! {
                _ = crate::wake::until_resting() => SessionEnd::Reconnect,
                end = self.run_session(pipe, &mut ready) => end,
            };
            match end {
                SessionEnd::Stop => return,
                SessionEnd::Reconnect => {
                    lock(&self.doc).mark_disconnected();
                    let joined = self
                        .stats
                        .connected
                        .swap(false, std::sync::atomic::Ordering::Relaxed);
                    self.stats
                        .disconnects
                        .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    self.note_failure("connection dropped".into());
                    let _ = self.events.send(RegistryEvent::Disconnected);
                    if ready.is_some() {
                        if let Some(ready) = ready.take() {
                            let _ = ready
                                .send(Err(SyncError::Protocol("registry handshake failed".into())));
                        }
                        return;
                    }
                    if joined && session_started.elapsed() >= STABLE_RESET {
                        backoff = BACKOFF_BASE;
                    }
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

    fn note_failure(&self, msg: String) {
        *lock(&self.stats.last_failure) = Some(msg);
    }

    async fn wait_backoff(
        &mut self,
        wake: &mut tokio::sync::broadcast::Receiver<()>,
        online: &mut tokio::sync::broadcast::Receiver<()>,
        wait: Duration,
    ) -> Waited {
        while wake.try_recv().is_ok() {}
        while online.try_recv().is_ok() {}
        use std::sync::atomic::Ordering::Relaxed;
        let wait = if crate::wake::path_is_offline() {
            wait.max(OFFLINE_PARK_RECHECK)
        } else {
            wait
        };
        self.stats
            .retry_at_ms
            .store(epoch_ms() + wait.as_millis() as i64, Relaxed);
        let waited = tokio::select! {
            _ = tokio::time::sleep(wait) => Waited::Elapsed,
            _ = wake.recv() => Waited::Woke,
            _ = online.recv() => Waited::Woke,
            _ = self.shutdown.changed() => {
                if *self.shutdown.borrow() {
                    Waited::Shutdown
                } else {
                    Waited::Elapsed
                }
            }
        };
        self.stats.retry_at_ms.store(0, Relaxed);
        waited
    }

    async fn run_session(
        &mut self,
        mut pipe: TextPipe,
        ready: &mut Option<oneshot::Sender<Result<(), SyncError>>>,
    ) -> SessionEnd {
        use std::sync::atomic::Ordering::Relaxed;

        let cursor = {
            let doc = lock(&self.doc);
            let cursor = doc.cursor();
            if cursor == 0 && doc.pending_len() == 0 && doc.generation() == 0 {
                None
            } else {
                Some(cursor)
            }
        };
        let hello = serde_json::to_string(&ClientFrame::Hello {
            cursor,
            device: &self.device_id,
        })
        .expect("hello serializes");
        if pipe.tx.send(hello).await.is_err() {
            return SessionEnd::Reconnect;
        }
        let state = tokio::time::timeout(HELLO_DEADLINE, async {
            loop {
                match pipe.rx.recv().await {
                    Some(text) => match serde_json::from_str::<ServerFrame>(&text) {
                        Ok(frame @ ServerFrame::State { .. }) => return Some(frame),
                        Ok(_) => continue,
                        Err(err) => {
                            tracing::warn!(error = %err, "registry: bad frame during handshake");
                            return None;
                        }
                    },
                    None => None?,
                }
            }
        })
        .await;
        let Ok(Some(ServerFrame::State {
            seq,
            full,
            gc_floor,
            rows,
            presence,
        })) = state
        else {
            tracing::warn!("registry: no state frame within deadline");
            return SessionEnd::Reconnect;
        };
        {
            // An HTTPS pull may have moved the cursor past this answer while
            // it was on its way: then it is older than the doc, and dropped.
            let mut doc = lock(&self.doc);
            match doc.apply_state_since(cursor.unwrap_or(0), seq, full, gc_floor, rows) {
                Some(outcome) => {
                    if full {
                        self.stats.full_resyncs.fetch_add(1, Relaxed);
                    }
                    if outcome == StateOutcome::Reseeded {
                        tracing::info!("registry: server behind local state; re-seeding");
                    }
                }
                None => tracing::debug!(seq, "registry: state older than the cursor now; dropped"),
            }
        }
        {
            let now = tokio::time::Instant::now();
            let mut map = lock(&self.presence);
            for (device, at) in presence {
                map.insert(device, (at, now));
            }
        }
        self.stats.connected.store(true, Relaxed);
        self.stats.synced.store(true, Relaxed);
        self.stats.last_pushed_ms.store(epoch_ms(), Relaxed);
        self.stats.retry_at_ms.store(0, Relaxed);
        *lock(&self.stats.last_failure) = None;
        if ready.is_none() {
            self.stats.rejoins.fetch_add(1, Relaxed);
        }
        if let Some(ready) = ready.take() {
            let _ = ready.send(Ok(()));
        }
        let _ = self.events.send(RegistryEvent::Connected);
        let _ = self.events.send(RegistryEvent::Applied);

        if !self.push_pending(&mut pipe).await {
            return SessionEnd::Reconnect;
        }
        while self.presence_rx.try_recv().is_ok() {}
        let beating = lock(&self.last_asked)
            .is_some_and(|at| at.elapsed() < self.tuning.rejoin_beat_window);
        if beating {
            if !self.send_beat(&mut pipe, epoch_ms()).await {
                return SessionEnd::Reconnect;
            }
            let _ = self.events.send(RegistryEvent::Presence);
        }

        let mut last_frame = tokio::time::Instant::now();
        let mut probe_deadline: Option<tokio::time::Instant> = None;
        loop {
            let quiet_probe_at = last_frame + self.tuning.probe_quiet;
            let deadline_at = probe_deadline
                .unwrap_or_else(|| tokio::time::Instant::now() + Duration::from_secs(86_400));
            tokio::select! {
                frame = pipe.rx.recv() => {
                    let Some(text) = frame else {
                        return SessionEnd::Reconnect;
                    };
                    last_frame = tokio::time::Instant::now();
                    probe_deadline = None;
                    if !self.handle_frame(&text) {
                        return SessionEnd::Reconnect;
                    }
                }
                _ = self.nudge_rx.recv() => {
                    if !self.push_pending(&mut pipe).await {
                        return SessionEnd::Reconnect;
                    }
                }
                at = self.presence_rx.recv() => {
                    if let Some(at) = at {
                        if !self.send_beat(&mut pipe, at).await {
                            return SessionEnd::Reconnect;
                        }
                    }
                }
                _ = self.probe_rx.recv() => {
                    if !self.send_probe(&mut pipe, &mut probe_deadline).await {
                        return SessionEnd::Reconnect;
                    }
                }
                _ = self.redial_rx.recv() => {
                    tracing::info!("registry: redial requested");
                    return SessionEnd::Reconnect;
                }
                _ = tokio::time::sleep_until(quiet_probe_at) => {
                    if !self.send_probe(&mut pipe, &mut probe_deadline).await {
                        return SessionEnd::Reconnect;
                    }
                    last_frame = tokio::time::Instant::now();
                }
                _ = tokio::time::sleep_until(deadline_at) => {
                    tracing::warn!("registry: probe unanswered past deadline; redialing");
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

    async fn send_beat(&mut self, pipe: &mut TextPipe, at: i64) -> bool {
        let frame =
            serde_json::to_string(&ClientFrame::Presence { at }).expect("presence serializes");
        if pipe.tx.send(frame).await.is_err() {
            return false;
        }
        self.own_beat
            .fetch_max(at, std::sync::atomic::Ordering::Relaxed);
        true
    }

    async fn send_probe(
        &self,
        pipe: &mut TextPipe,
        probe_deadline: &mut Option<tokio::time::Instant>,
    ) -> bool {
        use std::sync::atomic::Ordering::Relaxed;
        self.stats.probes.fetch_add(1, Relaxed);
        let frame = serde_json::to_string(&ClientFrame::Probe).expect("probe serializes");
        if pipe.tx.send(frame).await.is_err() {
            return false;
        }
        if probe_deadline.is_none() {
            *probe_deadline = Some(tokio::time::Instant::now() + PROBE_DEADLINE);
        }
        true
    }

    fn spawn_offline_sync(&self) {
        use std::sync::atomic::Ordering::Relaxed;
        if crate::wake::is_resting() {
            return;
        }
        let Some(transport) = self.transport.clone() else {
            return;
        };
        if self.sync_busy.swap(true, Relaxed) {
            return;
        }
        let doc = self.doc.clone();
        let events = self.events.clone();
        let presence = self.presence.clone();
        let stats = self.stats.clone();
        let busy = self.sync_busy.clone();
        let nudge = self.nudge_tx.clone();
        tokio::spawn(async move {
            let mut push_failed = false;
            // The rows of batches kept for a retry in this cycle: a later
            // batch it took writing one waits with them (the update to a row
            // a kept upsert creates is a no-op in the room, and acked, so it
            // would be lost), and its own rows then wait too. Batches
            // touching none of them go on. Kept batches are also held in the
            // doc, so neither transport sends what waits on them, in later
            // cycles or after the handover to the socket, until one is acked.
            let mut kept: HashSet<(String, String)> = HashSet::new();
            let rows = |batch: &PendingBatch| {
                batch
                    .ops
                    .iter()
                    .map(|op| (op.kind.clone(), op.id.clone()))
                    .collect::<Vec<_>>()
            };
            'cycle: loop {
                let batches: Vec<PendingBatch> = lock(&doc).take_pushable_over_https();
                // A held batch acked: what waited on it is pushable now.
                let mut freed = false;
                for batch in &batches {
                    if batch
                        .ops
                        .iter()
                        .any(|op| kept.contains(&(op.kind.clone(), op.id.clone())))
                    {
                        kept.extend(rows(batch));
                        push_failed = true;
                        continue;
                    }
                    let body =
                        serde_json::json!({ "batch": batch.batch, "ops": batch.ops }).to_string();
                    match transport.push(body).await {
                        Ok(ack) => {
                            let parsed = serde_json::from_str::<serde_json::Value>(&ack)
                                .ok()
                                .and_then(|v| {
                                    Some((v["batch"].as_str()?.to_owned(), v["seq"].as_u64()?))
                                });
                            match parsed {
                                Some((b, seq)) => {
                                    let mut d = lock(&doc);
                                    freed |= d.is_held(&b);
                                    d.ack_batch(&b, seq);
                                    drop(d);
                                    stats.last_ack_ms.store(epoch_ms(), Relaxed);
                                    let _ = events.send(RegistryEvent::Applied);
                                }
                                None => {
                                    // An unreadable ack must count as a FAILED
                                    // push: swallowing it left the batch marked
                                    // in-flight, and on a pure-HTTPS device no
                                    // socket disconnect ever comes along to
                                    // un-mark it — the write was stranded until
                                    // process restart.
                                    tracing::warn!("registry: http push ack unreadable; will retry");
                                    push_failed = true;
                                    break 'cycle;
                                }
                            }
                        }
                        Err(SyncError::Refused(body)) => {
                            stats.rejected.fetch_add(1, Relaxed);
                            let refusal = serde_json::from_str::<serde_json::Value>(&body).ok();
                            let named = refusal.as_ref().is_some_and(|r| {
                                r["permanent"].as_bool() == Some(true)
                                    && r["batch"].as_str() == Some(batch.batch.as_str())
                            });
                            let reason = refusal
                                .as_ref()
                                .and_then(|r| r["message"].as_str().or(r["error"].as_str()))
                                .unwrap_or(body.as_str())
                                .to_owned();
                            if named {
                                if lock(&doc).reject_batch(&batch.batch, &reason) {
                                    let _ = events.send(RegistryEvent::Applied);
                                }
                            } else {
                                tracing::warn!(batch = %batch.batch, reason = %reason, "registry: http push refused; keeping it, and what writes its rows, for a retry");
                                lock(&doc).hold_batch(&batch.batch);
                                kept.extend(rows(batch));
                                push_failed = true;
                            }
                        }
                        Err(err) => {
                            tracing::warn!(error = %err, "registry: http push failed; will retry");
                            push_failed = true;
                            break 'cycle;
                        }
                    }
                }
                if !freed {
                    break;
                }
            }
            // What it took and didn't retire is pushable again (it was
            // marked in flight as the fallback's: a socket that joined
            // meanwhile stopped at it, so as not to overtake it), and the
            // socket, if up, pushes it now, in order.
            lock(&doc).release_https();
            if push_failed {
                tracing::debug!("registry: http push left batches for the next cycle");
            }
            let _ = nudge.try_send(());
            let since = lock(&doc).cursor();
            match transport.fetch(since).await {
                Ok(body) => {
                    #[derive(serde::Deserialize)]
                    #[serde(rename_all = "camelCase")]
                    struct PullBody {
                        seq: u64,
                        full: bool,
                        gc_floor: u64,
                        rows: Vec<RegistryRow>,
                        #[serde(default)]
                        presence: HashMap<String, i64>,
                    }
                    match serde_json::from_str::<PullBody>(&body) {
                        Ok(pull) => {
                            // The socket may have joined and applied newer
                            // rows while this was on its way (it was nudged
                            // just above): an answer older than the cursor
                            // now is dropped, not let to put back old values.
                            let mut d = lock(&doc);
                            let applied = d
                                .apply_state_since(since, pull.seq, pull.full, pull.gc_floor, pull.rows)
                                .is_some();
                            drop(d);
                            if !applied {
                                tracing::debug!(seq = pull.seq, since, "registry: http pull older than the cursor now; dropped");
                            }
                            let now = tokio::time::Instant::now();
                            let mut map = lock(&presence);
                            for (device, at) in pull.presence {
                                map.insert(device, (at, now));
                            }
                            drop(map);
                            stats.synced.store(true, Relaxed);
                            stats.last_pushed_ms.store(epoch_ms(), Relaxed);
                            let _ = events.send(RegistryEvent::Applied);
                        }
                        Err(err) => {
                            tracing::warn!(error = %err, "registry: http pull body unparseable");
                        }
                    }
                }
                Err(err) => {
                    tracing::warn!(error = %err, "registry: http pull failed; will retry");
                }
            }
            busy.store(false, Relaxed);
        });
    }

    async fn push_pending(&self, pipe: &mut TextPipe) -> bool {
        let batches: Vec<PendingBatch> = lock(&self.doc).take_pushable();
        for batch in batches {
            let frame = serde_json::to_string(&ClientFrame::Push {
                batch: &batch.batch,
                ops: &batch.ops,
            })
            .expect("push serializes");
            if pipe.tx.send(frame).await.is_err() {
                return false;
            }
        }
        true
    }

    fn handle_frame(&self, text: &str) -> bool {
        use std::sync::atomic::Ordering::Relaxed;
        let frame = match serde_json::from_str::<ServerFrame>(text) {
            Ok(frame) => frame,
            Err(err) => {
                tracing::warn!(error = %err, "registry: unparseable frame");
                return false;
            }
        };
        match frame {
            ServerFrame::Rows { seq, rows } => {
                let contiguous = lock(&self.doc).apply_rows(seq, rows);
                self.stats.last_pushed_ms.store(epoch_ms(), Relaxed);
                let _ = self.events.send(RegistryEvent::Applied);
                if !contiguous {
                    tracing::warn!(seq, "registry: broadcast seq gap; resyncing");
                    return false;
                }
            }
            ServerFrame::Ack { batch, seq, .. } => {
                let mut doc = lock(&self.doc);
                let freed = doc.is_held(&batch);
                doc.ack_batch(&batch, seq);
                drop(doc);
                if freed {
                    // What waited on that batch is pushable now.
                    let _ = self.nudge_tx.try_send(());
                }
                self.stats.last_ack_ms.store(epoch_ms(), Relaxed);
                let _ = self.events.send(RegistryEvent::Applied);
            }
            ServerFrame::Presence { device, at } => {
                lock(&self.presence).insert(device, (at, tokio::time::Instant::now()));
                let _ = self.events.send(RegistryEvent::Presence);
            }
            ServerFrame::ProbeOk { .. } => {
                self.stats.last_pushed_ms.store(epoch_ms(), Relaxed);
            }
            ServerFrame::State {
                seq,
                full,
                gc_floor,
                rows,
                presence,
                ..
            } => {
                let mut doc = lock(&self.doc);
                doc.apply_state(seq, full, gc_floor, rows);
                drop(doc);
                let now = tokio::time::Instant::now();
                let mut map = lock(&self.presence);
                for (device, at) in presence {
                    map.insert(device, (at, now));
                }
                let _ = self.events.send(RegistryEvent::Applied);
            }
            ServerFrame::Error {
                code,
                message,
                batch,
                permanent,
            } => {
                self.stats.rejected.fetch_add(1, Relaxed);
                tracing::warn!(code, message, batch = ?batch, permanent, "registry: server rejected a frame");
                // A batch the server can never accept would otherwise stay
                // queued for good and be re-sent on every reconnect.
                if let Some(batch) = batch.filter(|_| permanent) {
                    if lock(&self.doc).reject_batch(&batch, &message) {
                        let _ = self.events.send(RegistryEvent::Applied);
                    }
                }
            }
        }
        true
    }
}

#[cfg(any(test, feature = "mock-server"))]
pub mod mock_server;
