use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use tokio::sync::{mpsc, watch};
use tokio_tungstenite::tungstenite::Message as WsMessage;

use crate::{RpcClient, RpcError, RpcService, serve_connection};

pub const RELAY_KIND: &str = " relay";
pub const NUDGE_KIND: &str = "nudge";
pub const RPC_KIND: &str = "rpc";

const RPC_CHUNKS_STREAM: &str = "rpc.chunks";
const RPC_CHUNK_KIND: &str = "rpc-chunk";
const CHUNK_MORE: &str = "more";
const CHUNK_LAST: &str = "last";
const RPC_CHUNK_BYTES: usize = 512 << 10;
const MAX_UNCHUNKED_REPLY_BYTES: usize = (16 << 20) - 4096;
const MAX_REASSEMBLED_BYTES: usize = 512 << 20;

pub const HOST_OFFLINE: &str = "host_offline";
pub const HOST_CLOSED: &str = "host_closed";
pub const CLIENT_GONE: &str = "client_gone";
pub const CLIENT_CLOSED: &str = "client_closed";

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

const PING_INTERVAL: Duration = Duration::from_secs(10);
const SILENCE_LEASE: Duration = Duration::from_secs(25);
const ECHO_KIND: &str = "echo";
const ECHO_DEADLINE: Duration = Duration::from_secs(20);

static CLIENT_PING_MS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static CLIENT_ECHO_DEADLINE_MS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

pub const READINESS_PROBE_PARAM: &str = "readinessProbe";

pub fn is_liveness_probe(method: &str, params: &serde_json::Value) -> bool {
    method == crate::methods::ENGINE_READY
        || (method == crate::methods::LIST_HARNESSES
            && params.get(READINESS_PROBE_PARAM) == Some(&serde_json::Value::Bool(true)))
}

#[doc(hidden)]
pub fn set_client_liveness_for_tests(ping: Duration, echo_deadline: Duration) {
    CLIENT_PING_MS.store(ping.as_millis() as u64, Ordering::Relaxed);
    CLIENT_ECHO_DEADLINE_MS.store(echo_deadline.as_millis() as u64, Ordering::Relaxed);
}

fn client_ping_interval() -> Duration {
    match CLIENT_PING_MS.load(Ordering::Relaxed) {
        0 => PING_INTERVAL,
        ms => Duration::from_millis(ms),
    }
}

fn client_echo_deadline() -> Duration {
    match CLIENT_ECHO_DEADLINE_MS.load(Ordering::Relaxed) {
        0 => ECHO_DEADLINE,
        ms => Duration::from_millis(ms),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceFrameHeader {
    pub s: String,
    pub k: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    #[serde(default, rename = "fromDevice", skip_serializing_if = "Option::is_none")]
    pub from_device: Option<String>,
}

impl DeviceFrameHeader {
    pub fn new(s: impl Into<String>, k: impl Into<String>) -> Self {
        Self {
            s: s.into(),
            k: k.into(),
            to: None,
            from: None,
            from_device: None,
        }
    }

    pub fn with_to(mut self, conn_id: impl Into<String>) -> Self {
        self.to = Some(conn_id.into());
        self
    }
}

pub fn encode_device_frame(
    header: &DeviceFrameHeader,
    payload: &[u8],
) -> Result<Vec<u8>, RpcError> {
    let json = serde_json::to_vec(header)
        .map_err(|e| RpcError::Transport(format!("encode frame header: {e}")))?;
    let mut out = Vec::with_capacity(json.len() + payload.len() + 5);
    let mut n = json.len();
    loop {
        let mut byte = (n & 0x7f) as u8;
        n >>= 7;
        if n != 0 {
            byte |= 0x80;
        }
        out.push(byte);
        if n == 0 {
            break;
        }
    }
    out.extend_from_slice(&json);
    out.extend_from_slice(payload);
    Ok(out)
}

pub fn decode_device_frame(bytes: &[u8]) -> Result<(DeviceFrameHeader, Vec<u8>), RpcError> {
    let bad = |m: &str| RpcError::Transport(format!("device frame: {m}"));
    let mut offset = 0usize;
    let mut len: usize = 0;
    let mut shift = 0u32;
    loop {
        let byte = *bytes.get(offset).ok_or_else(|| bad("truncated uleb128"))?;
        offset += 1;
        if shift >= 32 {
            return Err(bad("uleb128 overflow"));
        }
        len |= ((byte & 0x7f) as usize) << shift;
        if byte & 0x80 == 0 {
            break;
        }
        shift += 7;
    }
    let header_end = offset
        .checked_add(len)
        .ok_or_else(|| bad("header length overflow"))?;
    let header_bytes = bytes
        .get(offset..header_end)
        .ok_or_else(|| bad("truncated header"))?;
    let header: DeviceFrameHeader =
        serde_json::from_slice(header_bytes).map_err(|e| bad(&format!("bad header JSON: {e}")))?;
    Ok((header, bytes[header_end..].to_vec()))
}

pub fn relay_error_code(payload: &[u8]) -> Option<String> {
    #[derive(Deserialize)]
    struct RelayError {
        error: String,
    }
    serde_json::from_slice::<RelayError>(payload)
        .ok()
        .map(|e| e.error)
}

pub fn device_room_ws_url(
    edge_url: &str,
    device_id: &str,
    role: &str,
    conn_id: Option<&str>,
    token: &str,
) -> String {
    let ws_base = edge_url.replacen("http", "ws", 1);
    let ws_base = ws_base.trim_end_matches('/');
    let conn = conn_id.map(|c| format!("&connId={c}")).unwrap_or_default();
    format!("{ws_base}/device/{device_id}/ws?role={role}{conn}&token={token}")
}

pub fn device_room_ws_url_for_org(
    edge_url: &str,
    device_id: &str,
    role: &str,
    conn_id: Option<&str>,
    token: &str,
    org_id: Option<&str>,
) -> String {
    let mut url = device_room_ws_url(edge_url, device_id, role, conn_id, token);
    if org_id.map(str::trim).is_some_and(|org| !org.is_empty()) {
        url.push_str("&scope=org");
    }
    url
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TokenError {
    #[error("signed out")]
    SignedOut,
    #[error("access token temporarily unavailable: {0}")]
    TemporarilyUnavailable(String),
}

impl From<TokenError> for zeron_sync::SyncError {
    fn from(error: TokenError) -> Self {
        match error {
            TokenError::SignedOut => Self::Auth("signed out".into()),
            TokenError::TemporarilyUnavailable(reason) => Self::TemporarilyUnavailable(reason),
        }
    }
}

#[async_trait]
pub trait TokenSource: Send + Sync + 'static {
    async fn token(&self) -> Result<String, TokenError>;

    fn subscribe(&self) -> Option<tokio::sync::watch::Receiver<u64>> {
        None
    }
}

async fn token_changed(changes: &mut Option<tokio::sync::watch::Receiver<u64>>) {
    match changes {
        Some(changes) => {
            let _ = changes.changed().await;
        }
        None => std::future::pending::<()>().await,
    }
}

pub struct StaticToken(pub String);

#[async_trait]
impl TokenSource for StaticToken {
    async fn token(&self) -> Result<String, TokenError> {
        Ok(self.0.clone())
    }
}

pub type NudgeHandler = Arc<dyn Fn(String) -> bool + Send + Sync>;

pub struct HostRelayConfig {
    pub edge_url: String,
    pub device_id: String,
    pub org_id: Option<String>,
    pub token: Arc<dyn TokenSource>,
    pub retry: Duration,
    pub max_jitter: Duration,
    pub on_connected: Option<Arc<dyn Fn() + Send + Sync>>,
}

impl HostRelayConfig {
    pub fn new(
        edge_url: impl Into<String>,
        device_id: impl Into<String>,
        token: Arc<dyn TokenSource>,
    ) -> Self {
        Self {
            edge_url: edge_url.into(),
            device_id: device_id.into(),
            org_id: None,
            token,
            retry: Duration::from_secs(5),
            max_jitter: Duration::from_secs(2),
            on_connected: None,
        }
    }
}

struct RelayGuard {
    inner: Arc<dyn RpcService>,
    device: Option<String>,
}

#[async_trait::async_trait]
impl RpcService for RelayGuard {
    async fn handle(
        &self,
        method: &str,
        params: serde_json::Value,
    ) -> Result<crate::RpcReply, RpcError> {
        if crate::peer_refused(method, &params) {
            return Err(RpcError::Failed(if crate::local_only(method) {
                format!("{method} is only answered over this device's local IPC")
            } else {
                format!("{method}: only this device's own window can do that")
            }));
        }
        let caller = crate::Caller::Peer { device: self.device.clone() };
        crate::with_caller(caller, self.inner.handle(method, params)).await
    }
}

pub struct HostRelay {
    task: tokio::task::JoinHandle<()>,
}

impl HostRelay {
    pub fn spawn(
        config: HostRelayConfig,
        service: Arc<dyn RpcService>,
        on_nudge: NudgeHandler,
    ) -> Self {
        let task = tokio::spawn(async move {
            let mut wake = zeron_sync::wake::subscribe();
            let mut online = zeron_sync::wake::subscribe_online();
            let mut token_changes = config.token.subscribe();
            let mut delay = HOST_REJOIN_MIN;
            loop {
                match config.token.token().await {
                    Ok(token) => {
                        let url = device_room_ws_url_for_org(
                            &config.edge_url,
                            &config.device_id,
                            "host",
                            None,
                            &token,
                            config.org_id.as_deref(),
                        );
                        let url = format!("{url}&nudgeAck=1");
                        let started = tokio::time::Instant::now();
                        let outcome = {
                            let session =
                                host_session(&url, &service, &on_nudge, config.on_connected.as_ref());
                            tokio::pin!(session);
                            loop {
                                tokio::select! {
                                    outcome = &mut session => break outcome,
                                    _ = token_changed(&mut token_changes) => {
                                        if matches!(config.token.token().await, Err(TokenError::SignedOut)) {
                                            tracing::info!(
                                                "device-room: credentials removed; closing host session"
                                            );
                                            break Ok(());
                                        }
                                    }
                                }
                            }
                        };
                        let healthy = started.elapsed() >= HOST_HEALTHY_SESSION;
                        match outcome {
                            Ok(()) => {
                                tracing::info!("device-room: host session ended; reconnecting");
                                delay = HOST_REJOIN_MIN;
                            }
                            Err(err) => {
                                tracing::warn!(error = %err, "device-room: host session failed");
                                delay = if healthy {
                                    HOST_REJOIN_MIN
                                } else {
                                    (delay * 2).min(config.retry)
                                };
                            }
                        }
                    }
                    Err(TokenError::SignedOut) => {
                        delay = config.retry;
                    }
                    Err(err) => {
                        tracing::warn!(error = %err, "device-room: token unavailable; retrying");
                        delay = (delay * 2).min(config.retry);
                    }
                }
                while online.try_recv().is_ok() {}
                tokio::select! {
                    _ = tokio::time::sleep(delay + jitter(config.max_jitter)) => {}
                    _ = wake.recv() => { delay = HOST_REJOIN_MIN; }
                    _ = online.recv() => { delay = HOST_REJOIN_MIN; }
                    _ = token_changed(&mut token_changes) => { delay = HOST_REJOIN_MIN; }
                }
            }
        });
        Self { task }
    }
}

impl Drop for HostRelay {
    fn drop(&mut self) {
        self.task.abort();
    }
}

const HOST_REJOIN_MIN: Duration = Duration::from_millis(250);
const DIAL_ATTEMPTS: u32 = 3;
const DIAL_RETRY_SPACING: Duration = Duration::from_millis(1500);
const HOST_HEALTHY_SESSION: Duration = Duration::from_secs(30);

fn jitter(max: Duration) -> Duration {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    Duration::from_millis(u64::from(nanos) % (max.as_millis() as u64).max(1))
}

struct VirtualConn {
    in_tx: mpsc::Sender<String>,
    device: Option<String>,
}

fn reply_frames(conn_id: &str, chunks: bool, text: String) -> Result<Vec<Vec<u8>>, RpcError> {
    let frame = |s: &str, k: &str, payload: &[u8]| {
        encode_device_frame(&DeviceFrameHeader::new(s, k).with_to(conn_id), payload)
    };
    if text.len() > RPC_CHUNK_BYTES && chunks {
        let count = text.len().div_ceil(RPC_CHUNK_BYTES);
        return text
            .as_bytes()
            .chunks(RPC_CHUNK_BYTES)
            .enumerate()
            .map(|(index, piece)| {
                let s = if index + 1 == count {
                    CHUNK_LAST
                } else {
                    CHUNK_MORE
                };
                frame(s, RPC_CHUNK_KIND, piece)
            })
            .collect();
    }
    if text.len() > MAX_UNCHUNKED_REPLY_BYTES {
        #[derive(Deserialize)]
        struct Id {
            id: u64,
        }
        let id = serde_json::from_str::<Id>(&text)
            .map_err(|e| RpcError::Transport(format!("oversized reply without an id: {e}")))?
            .id;
        let refusal = serde_json::to_string(&crate::ServerFrame {
            id,
            err: Some(format!(
                "reply of {} MiB is too large for this device's Zeron over the relay; update it",
                text.len() >> 20
            )),
            ..Default::default()
        })
        .map_err(|e| RpcError::Transport(format!("encode refusal: {e}")))?;
        return Ok(vec![frame(RPC_KIND, RPC_KIND, refusal.as_bytes())?]);
    }
    Ok(vec![frame(RPC_KIND, RPC_KIND, text.as_bytes())?])
}

fn make_virtual_conn(
    service: Arc<dyn RpcService>,
    conn_id: String,
    device: Option<String>,
    chunks: bool,
    host_out: mpsc::Sender<Vec<u8>>,
) -> VirtualConn {
    let service: Arc<dyn RpcService> = Arc::new(RelayGuard { inner: service, device: device.clone() });
    let (in_tx, in_rx) = mpsc::channel::<String>(256);
    let (srv_out_tx, mut srv_out_rx) = mpsc::channel::<String>(256);
    tokio::spawn(serve_connection(service, srv_out_tx, in_rx));
    tokio::spawn(async move {
        while let Some(text) = srv_out_rx.recv().await {
            match reply_frames(&conn_id, chunks, text) {
                Ok(frames) => {
                    for frame in frames {
                        if host_out.send(frame).await.is_err() {
                            return;
                        }
                    }
                }
                Err(err) => tracing::error!(error = %err, "device-room: frame encode failed"),
            }
        }
    });
    VirtualConn { in_tx, device }
}

async fn host_session(
    url: &str,
    service: &Arc<dyn RpcService>,
    on_nudge: &NudgeHandler,
    on_connected: Option<&Arc<dyn Fn() + Send + Sync>>,
) -> Result<(), RpcError> {
    let ws = zeron_sync::dial::connect_ws(url)
        .await
        .map_err(|e| RpcError::Transport(format!("device room unreachable: {e}")))?;
    tracing::info!("device-room: host connected");
    if let Some(on_connected) = on_connected {
        on_connected();
    }
    let (out_tx, out_rx) = mpsc::channel::<Vec<u8>>(256);
    let (in_tx, mut in_rx) = mpsc::channel::<Vec<u8>>(1);
    let transport = zeron_sync::socket::pump_with_timing(
        ws,
        out_rx,
        in_tx,
        WsMessage::Binary,
        binary_frame,
        PING_INTERVAL,
        SILENCE_LEASE,
    );
    let mut conns: HashMap<String, VirtualConn> = HashMap::new();
    let dispatch = async {
        while let Some(bytes) = in_rx.recv().await {
            handle_host_frame(&bytes, &mut conns, service, &out_tx, on_nudge).await;
        }
    };
    tokio::select! {
        _ = transport => {},
        _ = dispatch => {},
    }
    Ok(())
}

fn binary_frame(frame: WsMessage) -> Option<Vec<u8>> {
    match frame {
        WsMessage::Binary(bytes) => Some(bytes),
        _ => None,
    }
}

async fn handle_host_frame(
    bytes: &[u8],
    conns: &mut HashMap<String, VirtualConn>,
    service: &Arc<dyn RpcService>,
    out_tx: &mpsc::Sender<Vec<u8>>,
    on_nudge: &NudgeHandler,
) {
    let (header, payload) = match decode_device_frame(bytes) {
        Ok(frame) => frame,
        Err(err) => {
            tracing::warn!(error = %err, "device-room: malformed frame — skipping");
            return;
        }
    };
    if header.k == RELAY_KIND {
        let code = relay_error_code(&payload).unwrap_or_default();
        if let Some(conn_id) = header.from.as_deref().or(header.to.as_deref()) {
            tracing::debug!(conn = %conn_id, %code, "device-room: client conn torn down");
            conns.remove(conn_id);
        }
        return;
    }
    if header.k == ECHO_KIND {
        if let Some(from) = header.from {
            let reply = DeviceFrameHeader::new(ECHO_KIND, ECHO_KIND).with_to(from);
            match encode_device_frame(&reply, &payload) {
                Ok(frame) => {
                    let _ = out_tx.send(frame).await;
                }
                Err(err) => tracing::error!(error = %err, "device-room: echo encode failed"),
            }
        }
        return;
    }
    if header.k == NUDGE_KIND && header.from.is_none() {
        #[derive(Deserialize, Serialize)]
        #[serde(rename_all = "camelCase")]
        struct Nudge {
            chat_id: String,
            #[serde(default)]
            token: Option<String>,
        }
        match serde_json::from_slice::<Nudge>(&payload) {
            Ok(nudge) => {
                if on_nudge(nudge.chat_id.clone()) && nudge.token.is_some() {
                    if let Ok(frame) = encode_device_frame(
                        &DeviceFrameHeader::new(&nudge.chat_id, "nudgeAck"),
                        &payload,
                    ) {
                        let _ = out_tx.send(frame).await;
                    }
                }
            }
            Err(_) => tracing::warn!("device-room: malformed nudge — ignoring"),
        }
        return;
    }
    if header.k != RPC_KIND {
        return;
    }
    let Some(from) = header.from else {
        return;
    };
    let device = header.from_device;
    let chunks = header.s == RPC_CHUNKS_STREAM;
    let conn = conns.entry(from.clone()).or_insert_with(|| {
        make_virtual_conn(
            service.clone(),
            from,
            device.clone(),
            chunks,
            out_tx.clone(),
        )
    });
    if conn.device != device {
        tracing::warn!("device-room: a conn's verified device changed; dropping the frame");
        return;
    }
    let text = String::from_utf8_lossy(&payload).into_owned();
    if conn.in_tx.send(text).await.is_err() {
        tracing::warn!("device-room: virtual conn dispatch loop gone");
    }
}

pub struct DeviceLink {
    client: Arc<RpcClient>,
    closed_rx: watch::Receiver<Option<String>>,
    pump: tokio::task::JoinHandle<()>,
    last_used: Arc<Mutex<tokio::time::Instant>>,
}

impl DeviceLink {
    pub async fn connect(url: &str) -> Result<Self, RpcError> {
        Self::connect_seen(url).await.map(|(link, _)| link)
    }

    async fn connect_seen(url: &str) -> Result<(Self, Option<String>), RpcError> {
        let (ws, headers) = zeron_sync::dial::connect_ws_with_headers(url)
            .await
            .map_err(|e| RpcError::Transport(format!("device room unreachable: {e}")))?;
        let stamped = headers
            .get("x-zeron-caller-device")
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        Ok((Self::from_socket(ws), stamped))
    }

    fn from_socket<S>(ws: zeron_sync::socket::Connection<S>) -> Self
    where
        S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
    {
        let (wire_tx, wire_rx) = mpsc::channel::<Vec<u8>>(1);
        let (wire_in, mut wire_out) = mpsc::channel::<Vec<u8>>(1);
        let (out_tx, mut out_rx) = mpsc::channel::<String>(256);
        let (in_tx, in_rx) = mpsc::channel::<String>(256);
        let (closed_tx, closed_rx) = watch::channel::<Option<String>>(None);
        let last_used = Arc::new(Mutex::new(tokio::time::Instant::now()));
        let used = last_used.clone();

        let pump = tokio::spawn(async move {
            let transport = zeron_sync::socket::pump_with_timing(
                ws,
                wire_rx,
                wire_in,
                WsMessage::Binary,
                binary_frame,
                client_ping_interval(),
                SILENCE_LEASE,
            );
            let protocol = async {
                let mut ping = zeron_sync::wake::beat_interval(client_ping_interval());
                let mut last_echo = tokio::time::Instant::now();
                let mut echo_seen = false;
                let mut reassembling: Vec<u8> = Vec::new();
                let echo_frame =
                    encode_device_frame(&DeviceFrameHeader::new(ECHO_KIND, ECHO_KIND), &[])
                        .unwrap_or_default();
                if !echo_frame.is_empty() {
                    let _ = wire_tx.send(echo_frame.clone()).await;
                }
                loop {
                    tokio::select! {
                        frame = out_rx.recv() => match frame {
                            Some(text) => {
                                *lock(&used) = tokio::time::Instant::now();
                                let header = DeviceFrameHeader::new(RPC_CHUNKS_STREAM, RPC_KIND);
                                let encoded = match encode_device_frame(&header, text.as_bytes()) {
                                    Ok(bytes) => bytes,
                                    Err(err) => {
                                        tracing::error!(error = %err, "device-room: frame encode failed");
                                        continue;
                                    }
                                };
                                if wire_tx.send(encoded).await.is_err() {
                                    break "connection lost".to_string();
                                }
                            }
                            None => {
                                break "closed".to_string();
                            }
                        },
                        message = wire_out.recv() => match message {
                            Some(bytes) => {
                                match decode_device_frame(&bytes) {
                                    Ok((header, payload)) if header.k == RELAY_KIND => {
                                        let code = relay_error_code(&payload)
                                            .unwrap_or_else(|| "relay error".into());
                                        tracing::info!(%code, "device-room: link down");
                                        break code;
                                    }
                                    Ok((header, payload)) if header.k == RPC_KIND => {
                                        last_echo = tokio::time::Instant::now();
                                        *lock(&used) = last_echo;
                                        let text = String::from_utf8_lossy(&payload).into_owned();
                                        if in_tx.send(text).await.is_err() {
                                            break "client dropped".to_string();
                                        }
                                    }
                                    Ok((header, payload)) if header.k == RPC_CHUNK_KIND => {
                                        last_echo = tokio::time::Instant::now();
                                        if reassembling.len() + payload.len() > MAX_REASSEMBLED_BYTES {
                                            break "reply too large".to_string();
                                        }
                                        reassembling.extend_from_slice(&payload);
                                        if header.s == CHUNK_LAST {
                                            let whole = std::mem::take(&mut reassembling);
                                            let text = String::from_utf8_lossy(&whole).into_owned();
                                            if in_tx.send(text).await.is_err() {
                                                break "client dropped".to_string();
                                            }
                                        }
                                    }
                                    Ok((header, _)) if header.k == ECHO_KIND => {
                                        last_echo = tokio::time::Instant::now();
                                        echo_seen = true;
                                    }
                                    Ok(_) => {}
                                    Err(err) => {
                                        tracing::warn!(error = %err, "device-room: malformed frame");
                                    }
                                }
                            }
                            None => {
                                break "connection lost".to_string();
                            }
                        },
                        _ = ping.tick() => {
                            if !echo_frame.is_empty()
                                && wire_tx.send(echo_frame.clone()).await.is_err()
                            {
                                break "connection lost".to_string();
                            }
                        }
                        _ = tokio::time::sleep_until(last_echo + client_echo_deadline()), if echo_seen => {
                            tracing::warn!("device-room: host echo silent past deadline; link suspect");
                            break "host echo silent".to_string();
                        }
                    }
                }
            };
            let reason = tokio::select! {
                _ = transport => "connection lost".to_string(),
                reason = protocol => reason,
            };
            let _ = closed_tx.send(Some(reason));
        });

        Self {
            client: Arc::new(RpcClient::new(out_tx, in_rx)),
            closed_rx,
            pump,
            last_used,
        }
    }

    fn idle_for(&self, quiet: Duration) -> bool {
        self.client.outstanding() == 0 && lock(&self.last_used).elapsed() >= quiet
    }

    pub fn client(&self) -> Arc<RpcClient> {
        self.client.clone()
    }

    pub fn is_closed(&self) -> bool {
        self.closed_rx.borrow().is_some()
    }

    pub fn closed(&self) -> watch::Receiver<Option<String>> {
        self.closed_rx.clone()
    }
}

impl Drop for DeviceLink {
    fn drop(&mut self) {
        self.pump.abort();
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PeerLiveness {
    Live,
    Dark,
    Unknown,
}

pub type PeerLivenessProbe = Arc<dyn Fn(&str) -> PeerLiveness + Send + Sync>;

pub struct LinkCacheConfig {
    pub edge_url: String,
    pub org_id: Option<String>,
    pub token: Arc<dyn TokenSource>,
    pub cooldown_base: Duration,
    pub cooldown_max: Duration,
    pub probe_timeout: Duration,
    pub liveness: Option<PeerLivenessProbe>,
    pub caller_proof: Option<CallerProofFn>,
}

#[derive(Clone, Debug)]
pub struct CallerProof {
    pub device: String,
    pub key: String,
    pub signature: String,
}

pub type CallerProofFn = Arc<dyn Fn(&str, &str, i64) -> Option<CallerProof> + Send + Sync>;

pub fn caller_proof_message(target: &str, conn_id: &str, ts: i64) -> String {
    format!("zeron-device-link:v1:{target}:{conn_id}:{ts}")
}

fn caller_query(proof: &CallerProof, ts: i64) -> String {
    let safe = |v: &str| !v.is_empty() && v.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    if !(safe(&proof.device) && safe(&proof.key) && safe(&proof.signature)) {
        return String::new();
    }
    format!(
        "&callerDevice={}&callerKey={}&callerTs={ts}&callerProof={}",
        proof.device, proof.key, proof.signature
    )
}

impl LinkCacheConfig {
    pub fn new(edge_url: impl Into<String>, token: Arc<dyn TokenSource>) -> Self {
        Self {
            edge_url: edge_url.into(),
            org_id: None,
            token,
            cooldown_base: Duration::from_secs(5),
            cooldown_max: Duration::from_secs(60),
            probe_timeout: Duration::from_secs(10),
            liveness: None,
            caller_proof: None,
        }
    }
}

const LINK_IDLE_CLOSE: Duration = Duration::from_secs(300);
const LINK_IDLE_SWEEP: Duration = Duration::from_secs(60);

const FAILURE_DECAY: Duration = Duration::from_secs(600);

#[derive(Default)]
struct DialState {
    failures: u32,
    last_failure: Option<Instant>,
    cooldown_until: Option<Instant>,
}

pub struct LinkCache {
    config: LinkCacheConfig,
    revoked: AtomicBool,
    links: Mutex<HashMap<String, Arc<DeviceLink>>>,
    linked: Arc<tokio::sync::Notify>,
    dial_state: Mutex<HashMap<String, DialState>>,
    dial_locks: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
}

impl Drop for LinkCache {
    fn drop(&mut self) {
        self.linked.notify_one();
    }
}

impl LinkCache {
    pub fn new(config: LinkCacheConfig) -> Arc<Self> {
        let cache = Arc::new(Self {
            config,
            revoked: AtomicBool::new(false),
            links: Mutex::new(HashMap::new()),
            linked: Arc::new(tokio::sync::Notify::new()),
            dial_state: Mutex::new(HashMap::new()),
            dial_locks: Mutex::new(HashMap::new()),
        });
        if tokio::runtime::Handle::try_current().is_ok() {
            tokio::spawn(Self::close_idle_links(
                Arc::downgrade(&cache),
                cache.linked.clone(),
            ));
        }
        if tokio::runtime::Handle::try_current().is_ok() {
            let weak = Arc::downgrade(&cache);
            tokio::spawn(async move {
                let mut wake = zeron_sync::wake::subscribe();
                let mut online = zeron_sync::wake::subscribe_online();
                let mut token_changes = weak
                    .upgrade()
                    .and_then(|cache| cache.config.token.subscribe());
                loop {
                    tokio::select! {
                        result = wake.recv() => {
                            if result.is_err() { return; }
                            let Some(cache) = weak.upgrade() else { return };
                            lock(&cache.links).clear();
                            lock(&cache.dial_state).clear();
                            tracing::info!("peer: links + cooldowns cleared after wake");
                        }
                        result = online.recv() => {
                            if result.is_err() { return; }
                            let Some(cache) = weak.upgrade() else { return };
                            lock(&cache.dial_state).clear();
                        }
                        _ = token_changed(&mut token_changes) => {
                            let Some(cache) = weak.upgrade() else { return };
                            let signed_out = match cache.config.token.token().await {
                                Ok(_) => false,
                                Err(TokenError::SignedOut) => true,
                                Err(TokenError::TemporarilyUnavailable(_)) => continue,
                            };
                            if signed_out {
                                cache.revoked.store(true, Ordering::Release);
                                lock(&cache.links).clear();
                            } else {
                                cache.revoked.store(false, Ordering::Release);
                            }
                            lock(&cache.dial_state).clear();
                            if signed_out {
                                tracing::info!("peer: credentials removed; links closed");
                            } else {
                                tracing::info!("peer: dial cooldowns cleared after token refresh");
                            }
                        }
                    }
                }
            });
        }
        cache
    }

    pub async fn client(self: &Arc<Self>, device_id: &str) -> Result<Arc<RpcClient>, RpcError> {
        if self.revoked.load(Ordering::Acquire) {
            return Err(RpcError::Transport("not signed in".into()));
        }
        if let Some(link) = self.cached(device_id) {
            return Ok(link.client());
        }
        if let Some(probe) = &self.config.liveness
            && probe(device_id) == PeerLiveness::Dark
        {
            return Err(RpcError::Transport(format!(
                "peer {device_id}: device is offline (no recent presence)"
            )));
        }
        let dial_lock = {
            let mut locks = lock(&self.dial_locks);
            if locks.len() > 64 {
                locks.retain(|_, l| Arc::strong_count(l) > 1);
            }
            locks.entry(device_id.to_string()).or_default().clone()
        };
        let _guard = dial_lock.lock().await;
        if let Some(link) = self.cached(device_id) {
            return Ok(link.client());
        }
        if let Some(message) = self.cooling(device_id) {
            return Err(RpcError::Transport(message));
        }
        let mut last_err = None;
        for attempt in 0..DIAL_ATTEMPTS {
            if attempt > 0 {
                tokio::time::sleep(DIAL_RETRY_SPACING * attempt).await;
            }
            match self.dial(device_id).await {
                Ok(link) => {
                    lock(&self.dial_state).remove(device_id);
                    let mut links = lock(&self.links);
                    if self.revoked.load(Ordering::Acquire) {
                        return Err(RpcError::Transport("not signed in".into()));
                    }
                    links.insert(device_id.to_string(), link.clone());
                    drop(links);
                    self.linked.notify_one();
                    self.spawn_evictor(device_id.to_string(), &link);
                    tracing::info!(device = %device_id, "peer: connected via device room");
                    return Ok(link.client());
                }
                Err(err) => {
                    tracing::debug!(device = %device_id, attempt, error = %err, "peer: dial attempt failed");
                    last_err = Some(err);
                }
            }
        }
        self.note_failure(device_id);
        Err(last_err.unwrap_or(RpcError::Closed))
    }

    async fn close_idle_links(weak: std::sync::Weak<Self>, linked: Arc<tokio::sync::Notify>) {
        loop {
            let Some(cache) = weak.upgrade() else { return };
            let open = !lock(&cache.links).is_empty();
            drop(cache);
            if !open {
                linked.notified().await;
                continue;
            }
            tokio::time::sleep(LINK_IDLE_SWEEP).await;
            let Some(cache) = weak.upgrade() else { return };
            let mut links = lock(&cache.links);
            links.retain(|device, link| {
                let idle = link.idle_for(LINK_IDLE_CLOSE);
                if idle {
                    tracing::info!(device = %device, "peer: idle link closed");
                }
                !idle
            });
        }
    }

    pub fn invalidate(&self, device_id: &str) {
        lock(&self.links).remove(device_id);
    }

    pub fn disconnect_all(&self) {
        self.revoked.store(true, Ordering::Release);
        lock(&self.links).clear();
        lock(&self.dial_state).clear();
    }

    pub fn close_all(&self) {
        lock(&self.links).clear();
        lock(&self.dial_state).clear();
    }

    pub fn reset_cooldown(&self, device_id: &str) {
        if lock(&self.dial_state).remove(device_id).is_some() {
            tracing::info!(device = %device_id, "peer: cooldown cleared (peer is alive)");
        }
    }

    fn cached(&self, device_id: &str) -> Option<Arc<DeviceLink>> {
        let mut links = lock(&self.links);
        match links.get(device_id) {
            Some(link) if !link.is_closed() => Some(link.clone()),
            Some(_) => {
                links.remove(device_id);
                None
            }
            None => None,
        }
    }

    fn cooling(&self, device_id: &str) -> Option<String> {
        let state = lock(&self.dial_state);
        let entry = state.get(device_id)?;
        let until = entry.cooldown_until?;
        let now = Instant::now();
        if now >= until {
            return None;
        }
        Some(format!(
            "peer {device_id}: unreachable (backing off after {} failed dials; retrying in ~{}s)",
            entry.failures,
            (until - now).as_secs().max(1)
        ))
    }

    fn note_failure(&self, device_id: &str) {
        let mut state = lock(&self.dial_state);
        let entry = state.entry(device_id.to_string()).or_default();
        if entry
            .last_failure
            .is_some_and(|at| at.elapsed() > FAILURE_DECAY)
        {
            entry.failures = 0;
        }
        entry.last_failure = Some(Instant::now());
        entry.failures += 1;
        let backoff = self
            .config
            .cooldown_base
            .saturating_mul(1u32 << (entry.failures - 1).min(16))
            .min(self.config.cooldown_max);
        entry.cooldown_until = Some(Instant::now() + backoff);
    }

    async fn dial(&self, device_id: &str) -> Result<Arc<DeviceLink>, RpcError> {
        let token = self
            .config
            .token
            .token()
            .await
            .map_err(|e| RpcError::Transport(e.to_string()))?;
        let conn_id = uuid::Uuid::new_v4().to_string();
        let mut url = device_room_ws_url_for_org(
            &self.config.edge_url,
            device_id,
            "client",
            Some(&conn_id),
            &token,
            self.config.org_id.as_deref(),
        );
        let mut proved = false;
        if let Some(prove) = &self.config.caller_proof {
            let ts = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis() as i64)
                .unwrap_or_default();
            if let Some(proof) = prove(device_id, &conn_id, ts) {
                let query = caller_query(&proof, ts);
                proved = !query.is_empty();
                url.push_str(&query);
            }
        }
        tracing::info!(device = %device_id, "peer: dialing via device room");
        const DIAL_CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
        let link = tokio::time::timeout(DIAL_CONNECT_TIMEOUT, DeviceLink::connect_seen(&url))
            .await
            .map_err(|_| RpcError::Transport(format!("peer {device_id}: connect timed out")))?;
        let (link, stamped) = link?;
        match &stamped {
            Some(id) => tracing::debug!(device = %device_id, "relay dial stamped as {id}"),
            None => tracing::debug!(device = %device_id, proof_sent = proved, "relay dial unstamped"),
        }
        let link = Arc::new(link);
        let client = link.client();
        let probe = client.call(
            crate::methods::LIST_HARNESSES,
            serde_json::json!({ READINESS_PROBE_PARAM: true }),
        );
        tokio::time::timeout(self.config.probe_timeout, probe)
            .await
            .map_err(|_| {
                RpcError::Transport(format!("peer {device_id}: readiness check timed out"))
            })?
            .map_err(|e| {
                RpcError::Transport(format!("peer {device_id}: readiness check failed: {e}"))
            })?;
        Ok(link)
    }

    fn spawn_evictor(self: &Arc<Self>, device_id: String, link: &Arc<DeviceLink>) {
        let mut closed = link.closed();
        let cache = Arc::downgrade(self);
        let link_ptr = Arc::as_ptr(link) as usize;
        tokio::spawn(async move {
            loop {
                if closed.borrow().is_some() {
                    break;
                }
                if closed.changed().await.is_err() {
                    break;
                }
            }
            let Some(cache) = cache.upgrade() else { return };
            let mut links = lock(&cache.links);
            if links
                .get(&device_id)
                .is_some_and(|l| Arc::as_ptr(l) as usize == link_ptr)
            {
                tracing::info!(device = %device_id, "peer: link dropped — evicting");
                links.remove(&device_id);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_rejoin_jitters_within_what_its_relay_allows() {
        for _ in 0..200 {
            assert!(super::jitter(std::time::Duration::from_millis(100)).as_millis() < 100);
        }
        assert_eq!(super::jitter(std::time::Duration::ZERO), std::time::Duration::ZERO);
    }

    #[tokio::test]
    async fn relay_refuses_local_only_methods_and_serves_the_rest() {
        use crate::{RpcReply, RpcService, methods};
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};

        struct Echo(Arc<AtomicUsize>);
        #[async_trait::async_trait]
        impl RpcService for Echo {
            async fn handle(
                &self,
                method: &str,
                _params: serde_json::Value,
            ) -> Result<RpcReply, crate::RpcError> {
                self.0.fetch_add(1, Ordering::SeqCst);
                Ok(RpcReply::Value(serde_json::json!(method)))
            }
        }

        let reached = Arc::new(AtomicUsize::new(0));
        let guard = super::RelayGuard { inner: Arc::new(Echo(reached.clone())), device: None };
        assert!(crate::local_only(methods::ACCESS_TOKEN));
        match guard
            .handle(methods::ACCESS_TOKEN, serde_json::json!({}))
            .await
        {
            Err(crate::RpcError::Failed(message)) => assert!(message.contains("local IPC")),
            _ => panic!("a peer must never get the device's bearer"),
        }
        assert_eq!(
            reached.load(Ordering::SeqCst),
            0,
            "refused before the service"
        );

        for method in [
            methods::LIST_HARNESSES,
            methods::AUTH_STATUS,
            methods::SIGN_IN,
        ] {
            assert!(!crate::local_only(method));
            match guard.handle(method, serde_json::json!({})).await {
                Ok(RpcReply::Value(value)) => assert_eq!(value, serde_json::json!(method)),
                _ => panic!("{method} passes through the relay unchanged"),
            }
        }
        assert_eq!(reached.load(Ordering::SeqCst), 3);
    }

    #[tokio::test]
    async fn relay_carries_peers_approvals_but_not_paths_signing_or_templates() {
        use crate::{RpcReply, RpcService, methods};
        use std::sync::{Arc, Mutex};

        struct Seen(Arc<Mutex<Vec<(String, crate::Caller)>>>);
        #[async_trait::async_trait]
        impl RpcService for Seen {
            async fn handle(
                &self,
                method: &str,
                _params: serde_json::Value,
            ) -> Result<RpcReply, crate::RpcError> {
                self.0.lock().unwrap().push((method.to_owned(), crate::caller()));
                Ok(RpcReply::Value(serde_json::json!({})))
            }
        }

        let seen = Arc::new(Mutex::new(Vec::new()));
        let guard = super::RelayGuard { inner: Arc::new(Seen(seen.clone())), device: None };
        let hash = "ab".repeat(32);
        for (method, params) in [
            (methods::REVIEW_TEMPLATE, serde_json::json!({"pending": "x", "hash": hash})),
            (methods::SIGN_PLUGIN, serde_json::json!({"id": "x"})),
            (methods::DECIDE_TEMPLATE, serde_json::json!({"pending": "x", "allow": true, "hash": hash})),
            (methods::INSTALL_PLUGIN, serde_json::json!({"path": "/tmp/x.zeron-plugin"})),
        ] {
            assert!(
                guard.handle(method, params.clone()).await.is_err(),
                "a peer must not reach {method} {params}"
            );
        }
        assert!(seen.lock().unwrap().is_empty(), "refused before the service");

        let reached = [
            (methods::DECIDE_PLUGIN, serde_json::json!({"id": "x", "allow": false, "hash": hash})),
            (methods::DECIDE_PLUGIN, serde_json::json!({"id": "x", "allow": true, "hash": hash, "review": "r"})),
            (methods::REVIEW_PLUGIN, serde_json::json!({"id": "x", "hash": hash})),
            (methods::SET_PLUGIN_OFF, serde_json::json!({"id": "x", "off": true})),
            (methods::INSTALL_PLUGIN, serde_json::json!({"url": "https://example.com/x.zeron-plugin"})),
            (methods::STAGE_PLUGIN_PACKAGE, serde_json::json!({"data": ""})),
            (methods::INSTALL_PLUGIN, serde_json::json!({"upload": "u", "name": "x.zeron-plugin"})),
        ];
        let count = reached.len();
        for (method, params) in reached {
            guard.handle(method, params).await.expect(method);
        }
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), count);
        assert!(
            seen.iter().all(|(_, caller)| matches!(caller, crate::Caller::Peer { .. })),
            "served as a peer: {seen:?}"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn blocked_relay_upload_closes_link_and_fails_pending_rpc() {
        use tokio_tungstenite::{WebSocketStream, tungstenite::protocol::Role};
        let (client, _peer) = tokio::io::duplex(64);
        let (client, progress) = zeron_sync::socket::ProgressIo::new(client);
        let socket = zeron_sync::socket::Connection {
            socket: WebSocketStream::from_raw_socket(client, Role::Client, None).await,
            progress,
        };
        let link = DeviceLink::from_socket(socket);
        let client = link.client();
        let request = client.call(
            "test.upload",
            serde_json::json!({"bytes": "x".repeat(4096)}),
        );
        let result = tokio::time::timeout(SILENCE_LEASE + Duration::from_secs(1), request)
            .await
            .expect("blocked upload stranded the RPC");
        assert!(matches!(result, Err(RpcError::Closed)));
        assert!(link.is_closed());
    }

    #[tokio::test(start_paused = true)]
    async fn dropping_link_releases_a_blocked_transport() {
        use tokio::io::AsyncReadExt;
        use tokio_tungstenite::{WebSocketStream, tungstenite::protocol::Role};
        let (client, mut peer) = tokio::io::duplex(8);
        let (client, progress) = zeron_sync::socket::ProgressIo::new(client);
        let socket = zeron_sync::socket::Connection {
            socket: WebSocketStream::from_raw_socket(client, Role::Client, None).await,
            progress,
        };
        let link = DeviceLink::from_socket(socket);
        tokio::task::yield_now().await;
        drop(link);
        let mut received = Vec::new();
        tokio::time::timeout(Duration::from_secs(1), peer.read_to_end(&mut received))
            .await
            .expect("dropping the link leaked the socket")
            .unwrap();
        assert!(!received.is_empty());
    }

    use super::*;

    fn header(s: &str, k: &str) -> DeviceFrameHeader {
        DeviceFrameHeader::new(s, k)
    }

    #[test]
    fn round_trips_header_and_payload() {
        let payload = [1u8, 2, 3, 250, 255];
        let h = header("term-42", "term").with_to("conn-9");
        let frame = encode_device_frame(&h, &payload).expect("encode");
        let (decoded, out) = decode_device_frame(&frame).expect("decode");
        assert_eq!(decoded, h);
        assert_eq!(out, payload);
    }

    #[test]
    fn handles_empty_payloads_and_long_headers() {
        let mut h = header(&"x".repeat(200), "rpc");
        h.from = Some("conn-1".into());
        let frame = encode_device_frame(&h, &[]).expect("encode");
        let json_len = serde_json::to_vec(&h).expect("json").len();
        assert!(json_len > 0x7f, "vector must exercise multi-byte uleb128");
        assert_eq!(frame[0], (json_len & 0x7f) as u8 | 0x80);
        assert_eq!(frame[1], (json_len >> 7) as u8);
        let (decoded, out) = decode_device_frame(&frame).expect("decode");
        assert_eq!(decoded, h);
        assert!(out.is_empty());
    }

    #[test]
    fn byte_parity_with_ts_encoder() {
        let frame = encode_device_frame(&header("a", "rpc"), &[1, 2]).expect("encode");
        let expected_json = br#"{"s":"a","k":"rpc"}"#;
        assert_eq!(frame[0] as usize, expected_json.len());
        assert_eq!(&frame[1..1 + expected_json.len()], expected_json);
        assert_eq!(&frame[1 + expected_json.len()..], &[1, 2]);

        let routed =
            encode_device_frame(&header("s1", "term").with_to("c9"), b"x").expect("encode");
        let expected = br#"{"s":"s1","k":"term","to":"c9"}"#;
        assert_eq!(routed[0] as usize, expected.len());
        assert_eq!(&routed[1..1 + expected.len()], expected);
    }

    #[test]
    fn decodes_relay_control_payloads() {
        let payload = br#"{"error":"host_offline"}"#;
        assert_eq!(relay_error_code(payload).as_deref(), Some(HOST_OFFLINE));
        assert_eq!(relay_error_code(b"not json"), None);
    }

    #[test]
    fn rejects_malformed_frames() {
        assert!(decode_device_frame(&[]).is_err());
        assert!(decode_device_frame(&[0x85]).is_err());
        assert!(decode_device_frame(&[10, b'{']).is_err());
        let mut minimal = vec![15u8];
        minimal.extend_from_slice(br#"{"s":"a","k":"b"}"#[..15].as_ref());
        assert!(decode_device_frame(&minimal).is_err());
        let mut valid = vec![17u8];
        valid.extend_from_slice(br#"{"s":"a","k":"b"}"#);
        valid.push(9);
        let (h, p) = decode_device_frame(&valid).expect("valid minimal frame");
        assert_eq!((h.s.as_str(), h.k.as_str()), ("a", "b"));
        assert_eq!(p, vec![9]);
        assert!(decode_device_frame(&[0xff, 0xff, 0xff, 0xff, 0xff, 0x01]).is_err());
    }

    #[tokio::test]
    async fn the_edge_verified_device_reaches_the_service() {
        use crate::{RpcReply, RpcService};
        use std::sync::Mutex;

        struct Seen(Arc<Mutex<Vec<crate::Caller>>>);
        #[async_trait::async_trait]
        impl RpcService for Seen {
            async fn handle(&self, _method: &str, _params: serde_json::Value) -> Result<RpcReply, crate::RpcError> {
                self.0.lock().unwrap().push(crate::caller());
                Ok(RpcReply::Value(serde_json::json!({})))
            }
        }

        let wire = br#"{"s":"rpc","k":"rpc","from":"c1","fromDevice":"device-a"}"#;
        let header: DeviceFrameHeader = serde_json::from_slice(wire).unwrap();
        assert_eq!(header.from_device.as_deref(), Some("device-a"));
        let encoded = encode_device_frame(&header, b"").unwrap();
        assert_eq!(decode_device_frame(&encoded).unwrap().0, header);

        let seen = Arc::new(Mutex::new(Vec::new()));
        let service: Arc<dyn RpcService> = Arc::new(Seen(seen.clone()));
        let (out_tx, _out_rx) = mpsc::channel::<Vec<u8>>(16);
        let on_nudge: NudgeHandler = Arc::new(|_| true);
        let mut conns = HashMap::new();
        let frame = |from: &str, device: Option<&str>, id: u64| {
            let mut header = DeviceFrameHeader::new(RPC_KIND, RPC_KIND);
            header.from = Some(from.into());
            header.from_device = device.map(str::to_owned);
            let call = serde_json::json!({"id": id, "method": "ListPlugins", "params": {}}).to_string();
            encode_device_frame(&header, call.as_bytes()).unwrap()
        };
        handle_host_frame(&frame("c1", Some("device-a"), 1), &mut conns, &service, &out_tx, &on_nudge).await;
        handle_host_frame(&frame("c2", None, 1), &mut conns, &service, &out_tx, &on_nudge).await;
        handle_host_frame(&frame("c1", Some("device-b"), 2), &mut conns, &service, &out_tx, &on_nudge).await;
        for _ in 0..50 {
            if seen.lock().unwrap().len() >= 2 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
        let seen = seen.lock().unwrap().clone();
        assert_eq!(seen.len(), 2, "{seen:?}");
        assert!(seen.contains(&crate::Caller::Peer { device: Some("device-a".into()) }), "{seen:?}");
        assert!(seen.contains(&crate::Caller::Peer { device: None }), "{seen:?}");
    }

    #[test]
    fn a_dial_carries_its_proof() {
        let proof = CallerProof { device: "dev-a".into(), key: "K_ey-1".into(), signature: "s1g_-".into() };
        assert_eq!(
            caller_query(&proof, 1700000000000),
            "&callerDevice=dev-a&callerKey=K_ey-1&callerTs=1700000000000&callerProof=s1g_-"
        );
        let odd = CallerProof { device: "dev a&x=1".into(), ..proof };
        assert_eq!(caller_query(&odd, 1), "");
        assert_eq!(caller_proof_message("dev-b", "c1", 5), "zeron-device-link:v1:dev-b:c1:5");
    }

    #[test]
    fn ws_url_shapes() {
        let url = device_room_ws_url(
            "https://edge.example/",
            "dev-1",
            "client",
            Some("c1"),
            "tok",
        );
        assert_eq!(
            url,
            "wss://edge.example/device/dev-1/ws?role=client&connId=c1&token=tok"
        );
        let host = device_room_ws_url("http://localhost:26640", "d", "host", None, "t");
        assert_eq!(host, "ws://localhost:26640/device/d/ws?role=host&token=t");
        assert_eq!(
            device_room_ws_url_for_org("https://edge.example", "dev-1", "host", None, "tok", Some("org_1")),
            "wss://edge.example/device/dev-1/ws?role=host&token=tok&scope=org"
        );
        assert_eq!(
            device_room_ws_url_for_org("https://edge.example", "dev-1", "host", None, "tok", None),
            "wss://edge.example/device/dev-1/ws?role=host&token=tok"
        );
        assert_eq!(
            device_room_ws_url_for_org("https://edge.example", "dev-1", "host", None, "tok", Some("  ")),
            "wss://edge.example/device/dev-1/ws?role=host&token=tok"
        );
    }
}
