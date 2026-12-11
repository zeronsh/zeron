use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::{broadcast, mpsc};
use tokio::time::Instant;

use crate::chat_client::{ChatDocSink, MAX_PUSH_BYTES};
use crate::chat_frames::{self as wire, WireFrame, frame_type};

const SYNC_FRAGMENT: usize = 64 * 1024;
const SYNC_WINDOW: usize = 512 * 1024;
const SYNC_STALL: Duration = Duration::from_secs(60);
const EXPORT_TTL: Duration = Duration::from_secs(60);
const EXPORT_CAP: usize = 4;
const GAP_GRACE: Duration = Duration::from_millis(750);
const ANNOUNCE_SOON: Duration = Duration::from_secs(2);
const ANNOUNCE_SETTLE: Duration = Duration::from_secs(30);
const DELIVERED_POLL: Duration = Duration::from_millis(500);
const MAX_FRUITLESS_ROUNDS: u32 = 3;
const MAX_STALLS: u32 = 3;
const MAX_DELIVERED_IDS: usize = 100;
pub const PATH_QUEUE: usize = 256;
const HELD_MAX: usize = 1024;
const HELD_RETRY: Duration = Duration::from_millis(100);
const QUEUE_REQ_RETRY: Duration = Duration::from_millis(200);

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RelayPolicy {
    pub confirm_queue: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RelayImport {
    Applied,
    Parked,
    Unreadable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RelayEvent {
    LegacyPeer,
    Applied,
}

enum Input {
    Local { bytes: Vec<u8>, to_room: bool },
    RoomUp(mpsc::Sender<Vec<u8>>),
    RoomFrame(WireFrame),
    Exported { to: String, bytes: Option<Vec<u8>> },
    Policy(RelayPolicy),
    Host { device: Option<String>, catch_up: bool },
    ReadQueue,
    AskPeers,
    AskHost,
}

#[derive(Default)]
struct Counters {
    room_frames_sent: AtomicU64,
    room_frames_received: AtomicU64,
    room_frames_dropped: AtomicU64,
    sync_rounds: AtomicU64,
    queue_reads_asked: AtomicU64,
    queue_reads_done: AtomicU64,
    host_asks: AtomicU64,
    host_answered: AtomicU64,
    last_inbound_ms: AtomicU64,
    last_room_up_ms: AtomicU64,
    knows_relay_gen: AtomicBool,
    relaying: AtomicBool,
    queue_pushes: AtomicBool,
    serve_host_only: AtomicBool,
    started: Option<std::time::Instant>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RelayStats {
    pub room_frames_sent: u64,
    pub room_frames_received: u64,
    pub room_frames_dropped: u64,
    pub sync_rounds: u64,
}

#[derive(Clone)]
pub struct RelayHandle {
    tx: mpsc::UnboundedSender<Input>,
    events: broadcast::Sender<RelayEvent>,
    counters: Arc<Counters>,
    device: Arc<str>,
}

impl RelayHandle {
    pub fn spawn(device: &str, sink: Arc<dyn ChatDocSink>, policy: RelayPolicy) -> Self {
        let (tx, rx) = mpsc::unbounded_channel();
        let (events, _) = broadcast::channel(64);
        let counters = Arc::new(Counters {
            started: Some(std::time::Instant::now()),
            ..Counters::default()
        });
        let driver = Driver {
            sink,
            policy,
            host: None,
            catch_up: false,
            pulled_hosts: HashSet::new(),
            room: None,
            held: std::collections::VecDeque::new(),
            peers: HashMap::new(),
            want: None,
            round: None,
            fruitless: 0,
            stalls: 0,
            exporting: HashSet::new(),
            announce_soon: None,
            announce_settle: None,
            exports: HashMap::new(),
            unconfirmed: Vec::new(),
            parked_queue: false,
            queue_req_owed: false,
            events: events.clone(),
            counters: counters.clone(),
            input: tx.downgrade(),
        };
        tokio::spawn(driver.run(rx));
        Self {
            tx,
            events,
            counters,
            device: device.into(),
        }
    }

    pub fn device(&self) -> &str {
        &self.device
    }

    pub fn local_update(&self, bytes: Vec<u8>, to_room: bool) {
        let _ = self.tx.send(Input::Local { bytes, to_room });
    }

    pub fn set_policy(&self, policy: RelayPolicy) {
        let _ = self.tx.send(Input::Policy(policy));
    }

    pub fn set_hello(&self, knows_relay_gen: bool, relaying: bool) {
        self.counters.knows_relay_gen.store(knows_relay_gen, Relaxed);
        self.counters.relaying.store(relaying, Relaxed);
    }

    pub(crate) fn hello(&self) -> (Option<u8>, Option<u8>) {
        (
            self.counters.knows_relay_gen.load(Relaxed).then_some(3),
            self.counters.relaying.load(Relaxed).then_some(1),
        )
    }

    pub fn set_queue_pushes(&self, queue: bool) {
        self.counters.queue_pushes.store(queue, Relaxed);
    }

    pub fn queue_pushes(&self) -> bool {
        self.counters.queue_pushes.load(Relaxed)
    }

    pub fn set_serve_host_only(&self, host_only: bool) {
        self.counters.serve_host_only.store(host_only, Relaxed);
    }

    pub fn set_host(&self, host: Option<String>) {
        self.set_host_mode(host, false);
    }

    /// A relay-capable remote host can supply history beyond the last stored row.
    pub fn set_host_mode(&self, device: Option<String>, catch_up: bool) {
        let _ = self.tx.send(Input::Host { device, catch_up });
    }

    pub fn room_up(&self, tx: mpsc::Sender<Vec<u8>>) {
        let done = self.counters.queue_reads_done.load(Relaxed);
        self.counters.queue_reads_asked.store(done + 1, Relaxed);
        let since_start = self.counters.started.map_or(0, |at| at.elapsed().as_millis() as u64);
        self.counters.last_room_up_ms.store(since_start.max(1), Relaxed);
        let _ = self.tx.send(Input::RoomUp(tx));
    }

    pub fn queue_settled(&self) -> bool {
        self.counters.queue_reads_done.load(Relaxed) >= self.counters.queue_reads_asked.load(Relaxed)
    }

    pub fn recently_active(&self, window: Duration) -> bool {
        let last = self
            .counters
            .last_inbound_ms
            .load(Relaxed)
            .max(self.counters.last_room_up_ms.load(Relaxed));
        let now = self.counters.started.map_or(0, |at| at.elapsed().as_millis() as u64);
        last > 0 && now.saturating_sub(last) < window.as_millis() as u64
    }

    pub(crate) fn ask_peers(&self) {
        let _ = self.tx.send(Input::AskPeers);
    }

    pub fn ask_host(&self) -> u64 {
        let ticket = self.counters.host_asks.fetch_add(1, Relaxed) + 1;
        let _ = self.tx.send(Input::AskHost);
        ticket
    }

    pub fn host_answered(&self, ticket: u64) -> bool {
        self.counters.host_answered.load(Relaxed) >= ticket
    }

    pub fn room_frame(&self, frame: WireFrame) {
        let _ = self.tx.send(Input::RoomFrame(frame));
    }

    pub(crate) fn read_queue(&self) {
        self.counters.queue_reads_asked.fetch_add(1, Relaxed);
        let _ = self.tx.send(Input::ReadQueue);
    }

    pub(crate) fn legacy_peer(&self) {
        let _ = self.events.send(RelayEvent::LegacyPeer);
    }

    pub fn events(&self) -> broadcast::Receiver<RelayEvent> {
        self.events.subscribe()
    }

    pub fn stats(&self) -> RelayStats {
        RelayStats {
            room_frames_sent: self.counters.room_frames_sent.load(Relaxed),
            room_frames_received: self.counters.room_frames_received.load(Relaxed),
            room_frames_dropped: self.counters.room_frames_dropped.load(Relaxed),
            sync_rounds: self.counters.sync_rounds.load(Relaxed),
        }
    }
}

struct Round {
    peer: String,
    last_progress: Instant,
    xfer: String,
    buf: Vec<u8>,
    version: Vec<u8>,
    host_ask: u64,
    host_probe: bool,
}

struct Driver {
    sink: Arc<dyn ChatDocSink>,
    policy: RelayPolicy,
    host: Option<String>,
    catch_up: bool,
    pulled_hosts: HashSet<String>,
    room: Option<mpsc::Sender<Vec<u8>>>,
    held: std::collections::VecDeque<Vec<u8>>,
    peers: HashMap<String, Vec<u8>>,
    want: Option<(String, Instant)>,
    round: Option<Round>,
    fruitless: u32,
    stalls: u32,
    exporting: HashSet<String>,
    announce_soon: Option<Instant>,
    announce_settle: Option<Instant>,
    exports: HashMap<String, (Vec<u8>, Instant)>,
    unconfirmed: Vec<String>,
    parked_queue: bool,
    queue_req_owed: bool,
    events: broadcast::Sender<RelayEvent>,
    counters: Arc<Counters>,
    input: mpsc::WeakUnboundedSender<Input>,
}

impl Driver {
    async fn run(mut self, mut rx: mpsc::UnboundedReceiver<Input>) {
        loop {
            let deadline = self.next_deadline();
            let input = tokio::select! {
                input = rx.recv() => match input {
                    Some(input) => Some(input),
                    None => return,
                },
                _ = sleep_until_opt(deadline) => None,
            };
            let now = Instant::now();
            if let Some(input) = input {
                self.handle(input, now);
            }
            self.tick(Instant::now());
        }
    }

    fn next_deadline(&self) -> Option<Instant> {
        [
            self.want.as_ref().filter(|_| self.round.is_none()).map(|(_, at)| *at),
            self.round.as_ref().map(|r| r.last_progress + SYNC_STALL),
            (!self.held.is_empty()).then(|| Instant::now() + HELD_RETRY),
            self.announce_soon,
            self.announce_settle,
            (!self.unconfirmed.is_empty() && self.room_open())
                .then(|| Instant::now() + DELIVERED_POLL),
            (self.queue_req_owed && self.room_open()).then(|| Instant::now() + QUEUE_REQ_RETRY),
            self.exports.values().map(|(_, at)| *at + EXPORT_TTL).min(),
        ]
        .into_iter()
        .flatten()
        .min()
    }

    fn room_open(&self) -> bool {
        self.room.as_ref().is_some_and(|room| !room.is_closed())
    }

    fn handle(&mut self, input: Input, now: Instant) {
        match input {
            Input::Local { bytes, to_room } => self.local(bytes, to_room, now),
            Input::RoomUp(tx) => {
                tracing::debug!(round = ?self.round.as_ref().map(|r| &r.peer), want = ?self.want.as_ref().map(|w| &w.0), "chat relay: room up");
                self.room = Some(tx);
                self.held.clear();
                self.pulled_hosts.clear();
                self.round = None;
                self.queue_req_owed = false;
                self.send_queue_req();
                self.announce(true);
                self.want_host_answer(now);
            }
            Input::RoomFrame(frame) => {
                self.counters.room_frames_received.fetch_add(1, Relaxed);
                if frame.kind == frame_type::QUEUE_DONE {
                    self.counters.queue_reads_done.fetch_add(1, Relaxed);
                } else if frame.kind == frame_type::LEGACY_PEER {
                    let _ = self.events.send(RelayEvent::LegacyPeer);
                } else if let Some(from) = frame.header["device"].as_str().map(str::to_string) {
                    self.frame(from, frame, now);
                }
            }
            Input::Exported { to, bytes } => {
                self.exporting.remove(&to);
                self.exported(to, bytes);
            }
            Input::Policy(policy) => {
                let became_host = policy.confirm_queue && !self.policy.confirm_queue;
                self.policy = policy;
                if became_host && self.room_open() {
                    self.read_queue_again();
                }
            }
            Input::Host { device, catch_up } => {
                self.host = device;
                self.catch_up = catch_up;
            }
            Input::ReadQueue => self.send_queue_req(),
            Input::AskPeers => {
                self.fruitless = 0;
                self.announce(true);
            }
            Input::AskHost => {
                self.fruitless = 0;
                if self.host.is_none() {
                    self.announce(true);
                }
                self.want_host_answer(now);
            }
        }
    }

    fn want_host_answer(&mut self, now: Instant) {
        let Some(host) = self.host.clone() else {
            return;
        };
        let asked = self.counters.host_asks.load(Relaxed);
        if asked <= self.counters.host_answered.load(Relaxed) {
            return;
        }
        let covered = self
            .round
            .as_ref()
            .is_some_and(|round| round.peer == host && round.host_ask >= asked);
        if !covered {
            self.want = Some((host, now));
        }
    }

    fn tick(&mut self, now: Instant) {
        self.flush_held(now);
        // A silent host gets one probe per connection. Partial transfers still use normal repair.
        if self.round.as_ref().is_some_and(|round| {
            round.host_probe
                && (!self.catch_up
                    || self.host.as_ref() != Some(&round.peer)
                    || (round.xfer.is_empty() && now >= round.last_progress + SYNC_STALL))
        }) {
            self.round = None;
        }
        if self.round.as_ref().is_some_and(|r| now >= r.last_progress + SYNC_STALL) {
            let round = self.round.take().expect("just checked");
            self.stalls += 1;
            tracing::info!(peer = %round.peer, stalls = self.stalls, "chat relay: sync stalled");
            let other = self
                .peers
                .iter()
                .find(|(peer, vv)| **peer != round.peer && self.sink.relay_lacks(vv))
                .map(|(peer, _)| peer.clone());
            if let Some(other) = other {
                self.want = Some((other, now));
            } else if self.stalls < MAX_STALLS {
                self.want = Some((round.peer, now));
            } else {
                self.peers.remove(&round.peer);
            }
        }
        if self.round.is_none()
            && let Some((peer, at)) = self.want.clone()
            && now >= at
        {
            self.want = None;
            self.start_round(peer, now, false);
        }
        self.catch_up_with_host(now);
        if self.announce_soon.is_some_and(|at| now >= at) {
            self.announce_soon = None;
            self.announce(false);
        }
        if self.announce_settle.is_some_and(|at| now >= at) {
            self.announce_settle = None;
            self.announce(false);
        }
        self.exports.retain(|_, (_, at)| now < *at + EXPORT_TTL);
        if self.queue_req_owed && self.room_open() {
            self.queue_req_owed = false;
            self.send_queue_req();
        }
        self.confirm_saved();
    }

    fn local(&mut self, bytes: Vec<u8>, to_room: bool, now: Instant) {
        if to_room && bytes.len() <= MAX_PUSH_BYTES {
            self.to_room(wire::encode(frame_type::RELAY, &json!({}), &bytes));
        }
        self.announce_soon.get_or_insert(now + ANNOUNCE_SOON);
        self.announce_settle = Some(now + ANNOUNCE_SETTLE);
    }

    fn frame(&mut self, from: String, frame: WireFrame, now: Instant) {
        if frame.kind != frame_type::RELAY {
            tracing::debug!(kind = frame.kind, from = %from, round = ?self.round.as_ref().map(|r| &r.peer), "chat relay: frame in");
        }
        let since_start = self.counters.started.map_or(0, |at| at.elapsed().as_millis() as u64);
        self.counters.last_inbound_ms.store(since_start.max(1), Relaxed);
        match frame.kind {
            frame_type::RELAY => self.relayed(from, frame, now),
            frame_type::ANNOUNCE => self.announced(from, frame, now),
            frame_type::SYNC_REQ => self.sync_requested(from, frame),
            frame_type::SYNC_DATA => self.sync_data(from, frame, now),
            other => tracing::debug!(kind = other, "chat relay: ignoring frame"),
        }
    }

    fn relayed(&mut self, from: String, frame: WireFrame, now: Instant) {
        let outcome = self.sink.relay_import(&frame.payload, false);
        let queued = frame.header["queued"].as_bool() == Some(true);
        let batch_id = frame.header["batchId"].as_str().unwrap_or("").to_string();
        match outcome {
            RelayImport::Applied => {
                if queued && self.policy.confirm_queue && !batch_id.is_empty() {
                    self.unconfirmed.push(batch_id);
                }
                let _ = self.events.send(RelayEvent::Applied);
            }
            RelayImport::Parked => {
                self.parked_queue |= queued;
                self.want_soon(from, now + GAP_GRACE);
            }
            RelayImport::Unreadable => {
                tracing::warn!(queued, "chat relay: couldn't read an update");
            }
        }
    }

    fn announced(&mut self, from: String, frame: WireFrame, now: Instant) {
        let hello = frame.header["hello"].as_bool() == Some(true);
        if hello && let Some(round) = self.round.as_mut().filter(|round| round.peer == from) {
            if round.xfer.is_empty() && round.buf.is_empty() {
                self.round = None;
                self.want = Some((from.clone(), now));
            } else {
                round.last_progress = now;
                let (xfer, offset) = (round.xfer.clone(), round.buf.len());
                self.direct(&from, frame_type::SYNC_REQ, json!({ "xfer": xfer, "offset": offset }), &[]);
            }
        }
        if self.sink.relay_lacks(&frame.payload) {
            self.fruitless = 0;
            if let Some(round) = self.round.as_mut().filter(|round| round.peer == from) {
                // round_finished checks the announced version after importing the answer.
                round.host_probe = false;
            } else {
                let at = if hello { now } else { now + GAP_GRACE };
                self.want_soon(from.clone(), at);
            }
        }
        if hello && self.sink.relay_behind(&frame.payload) {
            self.announce(false);
        }
        self.peers.insert(from, frame.payload);
    }

    fn want_soon(&mut self, peer: String, at: Instant) {
        let replace = match &self.want {
            None => true,
            Some((current, when)) => {
                at < *when || (self.host.as_deref() == Some(&peer) && self.host.as_deref() != Some(current))
            }
        };
        if replace {
            self.want = Some((peer, at));
        }
    }

    fn catch_up_with_host(&mut self, now: Instant) {
        if !self.catch_up || !self.room_open() {
            return;
        }
        let Some(host) = self.host.as_ref() else { return };
        if self.pulled_hosts.contains(host) {
            return;
        }
        if self.round.is_none() {
            let requested = self.want.take_if(|(peer, _)| peer == host).is_some();
            self.start_round(host.clone(), now, !requested);
        }
        if let Some(round) = &self.round
            && self.host.as_ref() == Some(&round.peer)
        {
            self.pulled_hosts.insert(round.peer.clone());
        }
    }

    fn start_round(&mut self, peer: String, now: Instant, host_probe: bool) {
        let Some(version) = self.sink.relay_version() else {
            return;
        };
        self.counters.sync_rounds.fetch_add(1, Relaxed);
        tracing::debug!(peer = %peer, room_open = self.room_open(), "chat relay: sync round");
        // Include tickets already issued even if their wakeup is still in the input queue.
        let host_ask = if self.host.as_ref() == Some(&peer) {
            self.counters.host_asks.load(Relaxed)
        } else {
            0
        };
        self.round = Some(Round {
            peer: peer.clone(),
            last_progress: now,
            xfer: String::new(),
            buf: Vec::new(),
            version: version.clone(),
            host_ask,
            host_probe: host_probe && host_ask <= self.counters.host_answered.load(Relaxed),
        });
        self.direct(&peer, frame_type::SYNC_REQ, json!({}), &version);
    }

    fn sync_requested(&mut self, from: String, frame: WireFrame) {
        if self.counters.serve_host_only.load(Relaxed) && self.host.as_deref() != Some(from.as_str()) {
            self.direct(&from, frame_type::SYNC_DATA, json!({ "xfer": "", "offset": 0, "total": 0, "gone": true, "noDoc": true }), &[]);
            return;
        }
        if let Some(xfer) = frame.header["xfer"].as_str().filter(|x| !x.is_empty()) {
            let offset = frame.header["offset"].as_u64().unwrap_or(0) as usize;
            if self.exports.contains_key(xfer) {
                self.send_window(&from, xfer, offset);
            } else {
                self.direct(&from, frame_type::SYNC_DATA, json!({ "xfer": "", "offset": 0, "total": 0, "gone": true }), &[]);
            }
            return;
        }
        if !self.exporting.insert(from.clone()) {
            return;
        }
        let sink = self.sink.clone();
        let input = self.input.clone();
        tokio::task::spawn_blocking(move || {
            let bytes = sink.relay_export(&frame.payload);
            if let Some(input) = input.upgrade() {
                let _ = input.send(Input::Exported { to: from, bytes });
            }
        });
    }

    fn exported(&mut self, to: String, bytes: Option<Vec<u8>>) {
        let Some(bytes) = bytes else {
            self.direct(&to, frame_type::SYNC_DATA, json!({ "xfer": "", "offset": 0, "total": 0, "gone": true, "noDoc": true }), &[]);
            return;
        };
        if bytes.len() <= SYNC_FRAGMENT {
            let total = bytes.len();
            self.direct(&to, frame_type::SYNC_DATA, json!({ "xfer": "", "offset": 0, "total": total }), &bytes);
            return;
        }
        let xfer = uuid::Uuid::new_v4().to_string();
        if self.exports.len() >= EXPORT_CAP
            && let Some(oldest) = self.exports.iter().min_by_key(|(_, (_, at))| *at).map(|(id, _)| id.clone())
        {
            self.exports.remove(&oldest);
        }
        self.exports.insert(xfer.clone(), (bytes, Instant::now()));
        self.send_window(&to, &xfer, 0);
    }

    fn send_window(&mut self, to: &str, xfer: &str, offset: usize) {
        let Some((bytes, kept)) = self.exports.get_mut(xfer) else {
            return;
        };
        *kept = Instant::now();
        let total = bytes.len();
        let end = (offset + SYNC_WINDOW).min(total);
        let chunks: Vec<(usize, Vec<u8>)> = (offset..end)
            .step_by(SYNC_FRAGMENT)
            .map(|at| (at, bytes[at..(at + SYNC_FRAGMENT).min(end)].to_vec()))
            .collect();
        for (at, chunk) in chunks {
            self.direct(to, frame_type::SYNC_DATA, json!({ "xfer": xfer, "offset": at, "total": total }), &chunk);
        }
    }

    fn sync_data(&mut self, from: String, frame: WireFrame, now: Instant) {
        let xfer = frame.header["xfer"].as_str().unwrap_or("").to_string();
        let offset = frame.header["offset"].as_u64().unwrap_or(0) as usize;
        let total = frame.header["total"].as_u64().unwrap_or(0) as usize;
        let gone = frame.header["gone"].as_bool() == Some(true);
        let in_round = self.round.as_ref().is_some_and(|r| r.peer == from);
        if gone {
            let no_doc = frame.header["noDoc"].as_bool() == Some(true);
            if in_round {
                self.round = None;
                if no_doc {
                    self.stalls += 1;
                }
                if self.stalls < MAX_STALLS {
                    self.want = Some((from, now + if no_doc { GAP_GRACE } else { Duration::ZERO }));
                }
            }
            return;
        }
        if xfer.is_empty() {
            if total > 0 {
                self.sink.relay_import(&frame.payload, true);
                let _ = self.events.send(RelayEvent::Applied);
            }
            if in_round {
                self.round_finished(now);
            }
            return;
        }
        if !in_round {
            return;
        }
        let round = self.round.as_mut().expect("just checked");
        if offset == 0 && round.xfer.is_empty() {
            round.xfer = xfer.clone();
            round.buf.reserve_exact(total.min(64 * 1024 * 1024));
        }
        if round.xfer != xfer || offset != round.buf.len() {
            self.round = None;
            self.want = Some((from, now + GAP_GRACE));
            return;
        }
        round.buf.extend_from_slice(&frame.payload);
        round.last_progress = now;
        self.stalls = 0;
        let received = round.buf.len();
        if received >= total {
            let blob = std::mem::take(&mut round.buf);
            self.sink.relay_import(&blob, true);
            let _ = self.events.send(RelayEvent::Applied);
            self.round_finished(now);
        } else if received % SYNC_WINDOW == 0 {
            self.direct(&from, frame_type::SYNC_REQ, json!({ "xfer": xfer, "offset": received }), &[]);
        }
    }

    fn round_finished(&mut self, now: Instant) {
        let Some(round) = self.round.take() else {
            return;
        };
        if round.host_ask > 0 {
            self.counters.host_answered.fetch_max(round.host_ask, Relaxed);
        }
        self.want_host_answer(now);
        let version = self.sink.relay_version().unwrap_or_default();
        self.fruitless = if version == round.version { self.fruitless + 1 } else { 0 };
        if std::mem::take(&mut self.parked_queue) {
            self.read_queue_again();
        }
        if self.fruitless >= MAX_FRUITLESS_ROUNDS {
            return;
        }
        let behind: Vec<String> = self
            .peers
            .iter()
            .filter(|(_, vv)| self.sink.relay_lacks(vv))
            .map(|(peer, _)| peer.clone())
            .collect();
        let pick = behind
            .iter()
            .find(|peer| self.host.as_deref() == Some(peer.as_str()))
            .or_else(|| behind.first())
            .cloned();
        if let Some(peer) = pick {
            self.want_soon(peer, now);
        }
    }

    fn read_queue_again(&mut self) {
        self.counters.queue_reads_asked.fetch_add(1, Relaxed);
        self.send_queue_req();
    }

    fn send_queue_req(&mut self) {
        if !self.to_room(wire::encode(frame_type::QUEUE_REQ, &json!({}), &[])) {
            self.queue_req_owed = true;
        }
    }

    fn confirm_saved(&mut self) {
        if self.unconfirmed.is_empty() || !self.room_open() || !self.sink.relay_durable() {
            return;
        }
        for ids in std::mem::take(&mut self.unconfirmed).chunks(MAX_DELIVERED_IDS) {
            self.to_room(wire::encode(frame_type::DELIVERED, &json!({ "batchIds": ids }), &[]));
        }
    }

    fn announce(&mut self, hello: bool) {
        if self.room.is_none() {
            return;
        }
        let Some(version) = self.sink.relay_version() else {
            tracing::debug!(hello, "chat relay: no version to announce");
            return;
        };
        let header = if hello { json!({ "hello": true }) } else { json!({}) };
        self.to_room(wire::encode(frame_type::ANNOUNCE, &header, &version));
    }

    fn direct(&mut self, to: &str, kind: u8, mut header: Value, payload: &[u8]) {
        header["to"] = json!(to);
        let sent = self.to_room(wire::encode(kind, &header, payload));
        tracing::debug!(kind, to, sent, "chat relay: direct");
    }

    fn to_room(&mut self, frame: Vec<u8>) -> bool {
        if !self.room_open() {
            if self.room.is_some() {
                self.dropped(&frame, "the room has gone");
            }
            return false;
        }
        if self.held.is_empty() {
            match self.room.as_ref().expect("open").try_send(frame) {
                Ok(()) => {
                    self.counters.room_frames_sent.fetch_add(1, Relaxed);
                    return true;
                }
                Err(mpsc::error::TrySendError::Full(frame)) => self.held.push_back(frame),
                Err(mpsc::error::TrySendError::Closed(frame)) => {
                    self.dropped(&frame, "the room has gone");
                    return false;
                }
            }
        } else if self.held.len() >= HELD_MAX {
            self.dropped(&frame, "too many frames waiting");
            return false;
        } else {
            self.held.push_back(frame);
        }
        true
    }

    fn flush_held(&mut self, now: Instant) {
        while let Some(frame) = self.held.pop_front() {
            let Some(room) = self.room.as_ref() else {
                self.held.clear();
                return;
            };
            match room.try_send(frame) {
                Ok(()) => {
                    self.counters.room_frames_sent.fetch_add(1, Relaxed);
                }
                Err(mpsc::error::TrySendError::Full(frame)) => {
                    self.held.push_front(frame);
                    return;
                }
                Err(mpsc::error::TrySendError::Closed(frame)) => {
                    self.dropped(&frame, "the room has gone");
                    let lost = self.held.len();
                    self.held.clear();
                    self.counters.room_frames_dropped.fetch_add(lost as u64, Relaxed);
                    self.restart_lost_round(now);
                    return;
                }
            }
        }
    }

    fn dropped(&mut self, frame: &[u8], why: &str) {
        self.counters.room_frames_dropped.fetch_add(1, Relaxed);
        let kind = frame.first().copied().unwrap_or_default();
        tracing::info!(kind, why, "chat relay: a frame didn't reach the room");
        if kind == frame_type::SYNC_REQ {
            self.restart_lost_round(Instant::now());
        }
    }

    fn restart_lost_round(&mut self, now: Instant) {
        if let Some(round) = self.round.take() {
            self.want_soon(round.peer, now + GAP_GRACE);
        }
    }
}

async fn sleep_until_opt(deadline: Option<Instant>) {
    match deadline {
        Some(at) => tokio::time::sleep_until(at).await,
        None => std::future::pending().await,
    }
}

#[cfg(test)]
mod tests;
