use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use futures::StreamExt;
use futures::stream::BoxStream;
use tokio::sync::{mpsc, watch};
use zeron_preview::mux::BoxIo;
use zeron_proto::TerminalEvent;
use zeron_rpc::{RpcError, methods};

use crate::link::{self, Link, Outgoing};

const DIRECT_ATTACH_BUDGET: Duration = Duration::from_secs(3);
const UPGRADE_RETRY_MIN: Duration = Duration::from_secs(15);
const UPGRADE_RETRY_MAX: Duration = Duration::from_secs(300);
const RELAY_QUEUE_IDLE: Duration = Duration::from_secs(60);
const ENDED_MEMORY: usize = 256;
const RELAY_WRITE_ATTEMPTS: u32 = 6;

#[async_trait]
pub trait Relay: Send + Sync + 'static {
    async fn call(
        &self,
        target: &str,
        method: &str,
        params: serde_json::Value,
    ) -> Result<serde_json::Value, RpcError>;
    async fn subscribe(
        &self,
        target: &str,
        method: &str,
        params: serde_json::Value,
    ) -> Result<BoxStream<'static, serde_json::Value>, RpcError>;
}

#[async_trait]
pub trait Direct: Send + Sync + 'static {
    async fn ready(&self, device: &str) -> bool;
    async fn open(&self, device: &str, service: &str) -> anyhow::Result<BoxIo>;
    async fn changed(&self) {
        futures::future::pending::<()>().await
    }
}

#[async_trait]
impl Direct for zeron_preview::viewer::ViewerPeers {
    async fn ready(&self, device: &str) -> bool {
        zeron_preview::viewer::ViewerPeers::ready(self, device).await
    }
    async fn open(&self, device: &str, service: &str) -> anyhow::Result<BoxIo> {
        Ok(Box::new(
            zeron_preview::viewer::ViewerPeers::open(self, device, service).await?,
        ))
    }
    async fn changed(&self) {
        zeron_preview::viewer::ViewerPeers::changed(self).await
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerminalPath {
    Relay,
    Direct,
}

#[async_trait]
impl Direct for zeron_preview::PreviewService {
    async fn ready(&self, device: &str) -> bool {
        self.peer_ready(device).await
    }
    async fn open(&self, device: &str, service: &str) -> anyhow::Result<BoxIo> {
        Ok(Box::new(self.open_peer_stream(device, service).await?))
    }
}

type Key = (String, String);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Write {
    Input(Vec<u8>),
    Resize { cols: u16, rows: u16 },
}

const MAX_UNACKED_BYTES: usize = 256 * 1024;

#[derive(Default)]
struct Entry {
    direct: Vec<(u64, mpsc::UnboundedSender<Outgoing>)>,
    relay: Option<mpsc::UnboundedSender<Outgoing>>,
    relay_pending: Arc<AtomicUsize>,
    next_input: u64,
    unacked: std::collections::VecDeque<(u64, Vec<u8>)>,
    unacked_bytes: usize,
}

impl Entry {
    fn live_direct(&mut self) -> Option<&mpsc::UnboundedSender<Outgoing>> {
        self.direct.retain(|(_, tx)| !tx.is_closed());
        self.direct.first().map(|(_, tx)| tx)
    }

    fn ack(&mut self, seq: u64) {
        while self.unacked.front().is_some_and(|(s, _)| *s <= seq) {
            if let Some((_, bytes)) = self.unacked.pop_front() {
                self.unacked_bytes -= bytes.len();
            }
        }
    }

    fn replay(&self) -> Vec<Outgoing> {
        self.unacked
            .iter()
            .map(|(seq, bytes)| Outgoing::Input {
                seq: *seq,
                bytes: bytes.clone(),
            })
            .collect()
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Clone)]
pub struct RemoteTerminals {
    client: Arc<str>,
    entries: Arc<Mutex<HashMap<Key, Entry>>>,
    ended: Arc<Mutex<std::collections::VecDeque<Key>>>,
    pumps: Arc<std::sync::atomic::AtomicU64>,
}

impl Default for RemoteTerminals {
    fn default() -> Self {
        Self {
            client: uuid::Uuid::new_v4().to_string().into(),
            entries: Default::default(),
            ended: Default::default(),
            pumps: Default::default(),
        }
    }
}

impl RemoteTerminals {
    pub fn send(
        &self,
        relay: &Arc<dyn Relay>,
        target: &str,
        terminal_id: &str,
        write: Write,
    ) -> Result<(), RpcError> {
        let key = (target.to_owned(), terminal_id.to_owned());
        if lock(&self.ended).contains(&key) {
            return Err(RpcError::Failed("Terminal has exited".into()));
        }
        let mut entries = lock(&self.entries);
        let entry = entries.entry(key.clone()).or_default();
        let out = match write {
            Write::Input(bytes) => {
                entry.next_input += 1;
                let seq = entry.next_input;
                entry.unacked_bytes += bytes.len();
                entry.unacked.push_back((seq, bytes.clone()));
                while entry.unacked_bytes > MAX_UNACKED_BYTES && entry.unacked.len() > 1 {
                    if let Some((_, dropped)) = entry.unacked.pop_front() {
                        entry.unacked_bytes -= dropped.len();
                    }
                }
                Outgoing::Input { seq, bytes }
            }
            Write::Resize { cols, rows } => Outgoing::Resize { cols, rows },
        };
        self.route(entry, relay, &key, vec![out]);
        Ok(())
    }

    fn route(&self, entry: &mut Entry, relay: &Arc<dyn Relay>, key: &Key, outs: Vec<Outgoing>) {
        if entry.relay_pending.load(Ordering::Acquire) == 0
            && let Some(direct) = entry.live_direct()
            && outs.iter().all(|out| direct.send(out.clone()).is_ok())
        {
            return;
        }
        let pending = entry.relay_pending.clone();
        let queue = entry.relay.get_or_insert_with(|| {
            let (tx, rx) = mpsc::unbounded_channel();
            tokio::spawn(relay_writer(
                self.clone(),
                key.clone(),
                relay.clone(),
                pending.clone(),
                rx,
            ));
            tx
        });
        for out in outs {
            pending.fetch_add(1, Ordering::AcqRel);
            if queue.send(out).is_err() {
                pending.fetch_sub(1, Ordering::AcqRel);
            }
        }
    }

    fn ack(&self, key: &Key, seq: u64) {
        if let Some(entry) = lock(&self.entries).get_mut(key) {
            entry.ack(seq);
        }
    }

    fn replay(&self, key: &Key, relay: &Arc<dyn Relay>) {
        let mut entries = lock(&self.entries);
        if let Some(entry) = entries.get_mut(key) {
            let outs = entry.replay();
            if !outs.is_empty() {
                self.route(entry, relay, key, outs);
            }
        }
    }

    pub fn ended(&self, target: &str, terminal_id: &str) {
        let key = (target.to_owned(), terminal_id.to_owned());
        lock(&self.entries).remove(&key);
        let mut ended = lock(&self.ended);
        if !ended.contains(&key) {
            if ended.len() == ENDED_MEMORY {
                ended.pop_front();
            }
            ended.push_back(key);
        }
    }

    fn attach_writer(&self, key: &Key, pump: u64, writer: mpsc::UnboundedSender<Outgoing>) {
        let mut entries = lock(&self.entries);
        if lock(&self.ended).contains(key) {
            return;
        }
        let entry = entries.entry(key.clone()).or_default();
        if entry
            .direct
            .iter()
            .any(|(owner, tx)| *owner == pump && tx.same_channel(&writer))
        {
            return;
        }
        for out in entry.replay() {
            let _ = writer.send(out);
        }
        entry.direct.push((pump, writer));
    }

    fn detach_writer(&self, key: &Key, pump: u64) {
        if let Some(entry) = lock(&self.entries).get_mut(key) {
            entry.direct.retain(|(owner, _)| *owner != pump);
        }
    }

    #[doc(hidden)]
    pub fn direct_attached(&self, target: &str, terminal_id: &str) -> bool {
        lock(&self.entries)
            .get_mut(&(target.to_owned(), terminal_id.to_owned()))
            .is_some_and(|entry| entry.live_direct().is_some())
    }

    pub async fn subscribe(
        &self,
        relay: Arc<dyn Relay>,
        direct: Option<Arc<dyn Direct>>,
        target: &str,
        terminal_id: &str,
        after_seq: u64,
        host_replies: bool,
    ) -> Result<BoxStream<'static, serde_json::Value>, RpcError> {
        self.subscribe_tracked(relay, direct, target, terminal_id, after_seq, host_replies)
            .await
            .map(|(events, _)| events)
    }

    pub async fn subscribe_tracked(
        &self,
        relay: Arc<dyn Relay>,
        direct: Option<Arc<dyn Direct>>,
        target: &str,
        terminal_id: &str,
        after_seq: u64,
        host_replies: bool,
    ) -> Result<
        (
            BoxStream<'static, serde_json::Value>,
            watch::Receiver<TerminalPath>,
        ),
        RpcError,
    > {
        let key = (target.to_owned(), terminal_id.to_owned());
        let mut first = None;
        if let Some(direct) = &direct
            && direct.ready(target).await
        {
            match tokio::time::timeout(
                DIRECT_ATTACH_BUDGET,
                attach_direct(
                    direct.as_ref(),
                    target,
                    terminal_id,
                    after_seq,
                    &self.client,
                ),
            )
            .await
            {
                Ok(Ok(link)) => first = Some(Source::Direct(link)),
                Ok(Err(error)) => tracing::debug!(%error, "direct terminal attach failed"),
                Err(_) => tracing::debug!("direct terminal attach timed out"),
            }
        }
        let first = match first {
            Some(source) => source,
            None => Source::Relay(
                relay_subscribe(relay.as_ref(), target, terminal_id, after_seq, host_replies)
                    .await?,
            ),
        };
        let (out, events) = mpsc::unbounded_channel();
        let (path, path_rx) = watch::channel(match first {
            Source::Direct(_) => TerminalPath::Direct,
            Source::Relay(_) => TerminalPath::Relay,
        });
        let id = self.pumps.fetch_add(1, Ordering::Relaxed);
        if let Source::Direct(link) = &first {
            self.attach_writer(&key, id, link.outgoing.clone());
        }
        tokio::spawn(
            Pump {
                id,
                hub: self.clone(),
                key,
                relay,
                direct,
                out,
                last_seq: after_seq,
                host_replies,
                path,
            }
            .run(first),
        );
        let events = futures::stream::unfold(events, |mut events| async move {
            events.recv().await.map(|event| (event, events))
        })
        .boxed();
        Ok((events, path_rx))
    }
}

async fn attach_direct(
    direct: &dyn Direct,
    target: &str,
    terminal_id: &str,
    after_seq: u64,
    client: &str,
) -> anyhow::Result<Link> {
    let io = direct.open(target, &link::service_id(terminal_id)).await?;
    link::attach(io, after_seq, client).await
}

async fn relay_subscribe(
    relay: &dyn Relay,
    target: &str,
    terminal_id: &str,
    after_seq: u64,
    host_replies: bool,
) -> Result<BoxStream<'static, serde_json::Value>, RpcError> {
    relay
        .subscribe(
            target,
            methods::SUBSCRIBE_TERMINAL,
            serde_json::json!({
                "terminalId": terminal_id,
                "afterSeq": after_seq,
                "targetDeviceId": target,
                "hostReplies": host_replies,
            }),
        )
        .await
}

async fn relay_writer(
    hub: RemoteTerminals,
    key: Key,
    relay: Arc<dyn Relay>,
    pending: Arc<AtomicUsize>,
    mut rx: mpsc::UnboundedReceiver<Outgoing>,
) {
    loop {
        let out = match tokio::time::timeout(RELAY_QUEUE_IDLE, rx.recv()).await {
            Ok(Some(out)) => out,
            Ok(None) => return,
            Err(_) => {
                let mut entries = lock(&hub.entries);
                if let Ok(out) = rx.try_recv() {
                    drop(entries);
                    forward_one(&hub, &key, relay.as_ref(), out).await;
                    pending.fetch_sub(1, Ordering::AcqRel);
                    continue;
                }
                if let Some(entry) = entries.get_mut(&key) {
                    entry.relay = None;
                }
                return;
            }
        };
        forward_one(&hub, &key, relay.as_ref(), out).await;
        pending.fetch_sub(1, Ordering::AcqRel);
    }
}

async fn forward_one(hub: &RemoteTerminals, key: &Key, relay: &dyn Relay, out: Outgoing) {
    let mut delay = Duration::from_millis(200);
    for attempt in 1..=RELAY_WRITE_ATTEMPTS {
        if forward_once(hub, key, relay, out.clone()).await {
            return;
        }
        let live = lock(&hub.entries).contains_key(key);
        if !live || attempt == RELAY_WRITE_ATTEMPTS {
            return;
        }
        tokio::time::sleep(delay).await;
        delay = (delay * 2).min(Duration::from_secs(2));
    }
}

async fn forward_once(hub: &RemoteTerminals, key: &Key, relay: &dyn Relay, out: Outgoing) -> bool {
    use base64::Engine as _;
    let (target, terminal_id) = key;
    let (method, params, seq) = match out {
        Outgoing::Input { seq, bytes } => (
            methods::WRITE_TERMINAL,
            serde_json::json!({
                "terminalId": terminal_id,
                "data": base64::engine::general_purpose::STANDARD.encode(bytes),
                "targetDeviceId": target,
                "clientId": &*hub.client,
                "inputSeq": seq,
            }),
            Some(seq),
        ),
        Outgoing::Resize { cols, rows } => (
            methods::RESIZE_TERMINAL,
            serde_json::json!({
                "terminalId": terminal_id,
                "cols": cols,
                "rows": rows,
                "targetDeviceId": target,
            }),
            None,
        ),
    };
    match relay.call(target, method, params).await {
        Ok(_) => {
            if let Some(seq) = seq {
                hub.ack(key, seq);
            }
            true
        }
        Err(RpcError::Failed(error) | RpcError::BadParams(error)) => {
            tracing::debug!(%error, method, "relayed terminal write refused");
            true
        }
        Err(error) => {
            tracing::debug!(%error, method, "relayed terminal write failed");
            false
        }
    }
}

enum Source {
    Direct(Link),
    Relay(BoxStream<'static, serde_json::Value>),
}

enum Ended {
    Done,
    Lost,
    Upgrade(Link),
}

struct Pump {
    id: u64,
    hub: RemoteTerminals,
    key: Key,
    relay: Arc<dyn Relay>,
    direct: Option<Arc<dyn Direct>>,
    out: mpsc::UnboundedSender<serde_json::Value>,
    last_seq: u64,
    host_replies: bool,
    path: watch::Sender<TerminalPath>,
}

impl Pump {
    async fn run(mut self, mut source: Source) {
        loop {
            let ended = match source {
                Source::Direct(link) => self.pump_direct(link).await,
                Source::Relay(stream) => {
                    self.path.send_replace(TerminalPath::Relay);
                    self.pump_relay(stream).await
                }
            };
            source = match ended {
                Ended::Done => break,
                Ended::Upgrade(link) => Source::Direct(link),
                Ended::Lost => {
                    let (target, terminal_id) = &self.key;
                    match relay_subscribe(
                        self.relay.as_ref(),
                        target,
                        terminal_id,
                        self.last_seq,
                        self.host_replies,
                    )
                    .await
                    {
                        Ok(stream) => {
                            self.hub.replay(&self.key, &self.relay);
                            Source::Relay(stream)
                        }
                        Err(error) => {
                            tracing::debug!(%error, "terminal relay resume failed");
                            break;
                        }
                    }
                }
            };
        }
        self.hub.detach_writer(&self.key, self.id);
    }

    fn deliver(&mut self, event: &TerminalEvent, value: serde_json::Value) -> bool {
        let (seq, exit) = match event {
            TerminalEvent::Data { seq, .. } => (*seq, false),
            TerminalEvent::Exit { seq, .. } => (*seq, true),
        };
        if seq <= self.last_seq {
            return true;
        }
        self.last_seq = seq;
        if exit {
            self.hub.ended(&self.key.0, &self.key.1);
        }
        self.out.send(value).is_ok() && !exit
    }

    async fn pump_direct(&mut self, link: Link) -> Ended {
        let Link {
            outgoing,
            mut events,
            mut acks,
        } = link;
        self.hub.attach_writer(&self.key, self.id, outgoing);
        self.path.send_replace(TerminalPath::Direct);
        let ended = loop {
            tokio::select! {
                event = events.recv() => {
                    let Some(event) = event else { break Ended::Lost };
                    let Ok(value) = serde_json::to_value(&event) else { continue };
                    if !self.deliver(&event, value) {
                        break Ended::Done;
                    }
                }
                Some(seq) = acks.recv() => self.hub.ack(&self.key, seq),
                _ = self.out.closed() => break Ended::Done,
            }
        };
        self.hub.detach_writer(&self.key, self.id);
        ended
    }

    async fn pump_relay(&mut self, mut stream: BoxStream<'static, serde_json::Value>) -> Ended {
        let (target, terminal_id) = (self.key.0.clone(), self.key.1.clone());
        let direct = self.direct.clone();
        let mut upgrade: futures::future::BoxFuture<'static, BoxIo> = Box::pin(async move {
            let Some(direct) = direct else {
                return futures::future::pending::<BoxIo>().await;
            };
            let mut retry = UPGRADE_RETRY_MIN;
            loop {
                match direct.open(&target, &link::service_id(&terminal_id)).await {
                    Ok(io) => return io,
                    Err(error) => {
                        tracing::debug!(%error, "direct terminal link unavailable; staying on the relay")
                    }
                }
                tokio::select! {
                    _ = tokio::time::sleep(retry) => retry = (retry * 2).min(UPGRADE_RETRY_MAX),
                    _ = direct.changed() => retry = UPGRADE_RETRY_MIN,
                }
            }
        });
        loop {
            tokio::select! {
                item = stream.next() => {
                    let Some(value) = item else { return Ended::Done };
                    let Ok(event) = serde_json::from_value::<TerminalEvent>(value.clone()) else {
                        continue;
                    };
                    if !self.deliver(&event, value) {
                        return Ended::Done;
                    }
                }
                io = &mut upgrade => {
                    match link::attach(io, self.last_seq, &self.hub.client).await {
                        Ok(link) => return Ended::Upgrade(link),
                        Err(error) => {
                            tracing::debug!(%error, "direct terminal attach failed; staying on the relay");
                            upgrade = Box::pin(futures::future::pending());
                        }
                    }
                }
                _ = self.out.closed() => return Ended::Done,
            }
        }
    }
}
