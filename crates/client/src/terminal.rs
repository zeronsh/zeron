use std::sync::{Arc, Weak};
use std::time::Duration;

use futures::StreamExt;
use futures::stream::BoxStream;
use serde_json::json;
use tokio_util::sync::CancellationToken;
use zeron_proto::TerminalEvent;
use zeron_rpc::{RpcError, methods};
use zeron_term_link::remote::{Direct, Relay, TerminalPath, Write};

use crate::client::{Client, ClientInner};
use crate::error::{ClientError, Result};
use crate::live::b64;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalInfo {
    pub id: String,
    pub device_id: String,
    pub cwd: String,
    pub shell: String,
    pub host_replies: bool,
}

const MAX_WRITE: usize = 64 * 1024;

#[derive(Debug, Clone, PartialEq)]
pub enum TerminalUpdate {
    Connected,
    Path(TerminalPath),
    Output(Vec<u8>),
    Exited { code: i32, signal: Option<String> },
    Reconnecting { retry_in_ms: u64 },
    Gone,
}

pub trait TerminalSink: Send + Sync {
    fn update(&self, update: TerminalUpdate);
}

struct ClientRelay(Weak<ClientInner>);

fn rpc_error(error: ClientError) -> RpcError {
    match error {
        ClientError::HostError(message) => RpcError::Failed(message),
        ClientError::Unsupported(message) => RpcError::UnknownMethod(message),
        other => RpcError::Transport(other.to_string()),
    }
}

#[async_trait::async_trait]
impl Relay for ClientRelay {
    async fn call(
        &self,
        target: &str,
        method: &str,
        params: serde_json::Value,
    ) -> std::result::Result<serde_json::Value, RpcError> {
        let inner = self.0.upgrade().ok_or(RpcError::Closed)?;
        inner
            .host_rpc(target, method, params)
            .await
            .map_err(rpc_error)
    }

    async fn subscribe(
        &self,
        target: &str,
        method: &str,
        params: serde_json::Value,
    ) -> std::result::Result<BoxStream<'static, serde_json::Value>, RpcError> {
        let inner = self.0.upgrade().ok_or(RpcError::Closed)?;
        let stream = inner
            .host_subscribe(target, method, params)
            .await
            .map_err(rpc_error)?;
        Ok(futures::stream::unfold(stream, |mut stream| async move {
            stream.recv().await.map(|item| (item, stream))
        })
        .boxed())
    }
}

fn paths(inner: &Arc<ClientInner>) -> (Arc<dyn Relay>, Option<Arc<dyn Direct>>) {
    let relay: Arc<dyn Relay> = Arc::new(ClientRelay(Arc::downgrade(inner)));
    let direct = inner
        .live()
        .and_then(|live| live.direct())
        .map(|peers| Arc::new(peers.clone()) as Arc<dyn Direct>);
    (relay, direct)
}

pub struct TerminalLink {
    info: TerminalInfo,
    inner: Weak<ClientInner>,
    relay: Arc<dyn Relay>,
    stream: CancellationToken,
}

#[derive(Clone)]
pub struct TerminalReplies {
    info: TerminalInfo,
    inner: Weak<ClientInner>,
    relay: Arc<dyn Relay>,
}

impl TerminalReplies {
    pub fn write(&self, bytes: Vec<u8>) {
        if let Some(inner) = self.inner.upgrade() {
            write(&inner, &self.relay, &self.info, bytes);
        }
    }
}

fn write(inner: &Arc<ClientInner>, relay: &Arc<dyn Relay>, info: &TerminalInfo, bytes: Vec<u8>) {
    let _runtime = crate::runtime::handle().enter();
    for chunk in bytes.chunks(MAX_WRITE).filter(|c| !c.is_empty()) {
        let _ = inner.remote_terminals.send(
            relay,
            &info.device_id,
            &info.id,
            Write::Input(chunk.to_vec()),
        );
    }
}

impl TerminalLink {
    pub fn info(&self) -> &TerminalInfo {
        &self.info
    }

    pub fn write(&self, bytes: Vec<u8>) {
        if let Some(inner) = self.inner.upgrade() {
            write(&inner, &self.relay, &self.info, bytes);
        }
    }

    pub fn resize(&self, cols: u16, rows: u16) {
        let Some(inner) = self.inner.upgrade() else {
            return;
        };
        let _runtime = crate::runtime::handle().enter();
        let _ = inner.remote_terminals.send(
            &self.relay,
            &self.info.device_id,
            &self.info.id,
            Write::Resize {
                cols: cols.max(2),
                rows: rows.max(1),
            },
        );
    }

    pub fn close(&self) {
        let (relay, info, weak) = (self.relay.clone(), self.info.clone(), self.inner.clone());
        crate::runtime::shared().spawn(async move {
            let params = json!({ "terminalId": info.id });
            for attempt in 0..5u64 {
                if attempt > 0 {
                    tokio::time::sleep(Duration::from_millis(300 * attempt)).await;
                }
                match relay
                    .call(&info.device_id, methods::CLOSE_TERMINAL, params.clone())
                    .await
                {
                    Ok(_) | Err(RpcError::Failed(_) | RpcError::UnknownMethod(_)) => break,
                    Err(_) => {}
                }
            }
            if let Some(inner) = weak.upgrade() {
                inner.remote_terminals.ended(&info.device_id, &info.id);
            }
        });
    }

    pub fn replies(&self) -> TerminalReplies {
        TerminalReplies {
            info: self.info.clone(),
            inner: self.inner.clone(),
            relay: self.relay.clone(),
        }
    }
}

impl Drop for TerminalLink {
    fn drop(&mut self) {
        self.stream.cancel();
    }
}

impl Client {
    pub async fn open_terminal(&self, chat_id: &str, cols: u16, rows: u16) -> Result<TerminalInfo> {
        let device_id = self.chat_host(chat_id)?;
        if let Some(direct) = self.inner.live().and_then(|live| live.direct()) {
            direct.warm(&device_id);
        }
        let reply = self
            .inner
            .host_rpc(
                &device_id,
                methods::OPEN_TERMINAL,
                json!({ "chatId": chat_id, "cols": cols.max(2), "rows": rows.max(1) }),
            )
            .await?;
        let session: zeron_proto::TerminalSession = serde_json::from_value(reply)
            .map_err(|e| ClientError::HostError(format!("OpenTerminal: {e}")))?;
        Ok(TerminalInfo {
            id: session.id,
            device_id,
            cwd: session.cwd,
            shell: session.shell,
            host_replies: session.host_replies,
        })
    }

    pub fn attach_terminal(
        &self,
        info: TerminalInfo,
        after_seq: u64,
        sink: Arc<dyn TerminalSink>,
    ) -> TerminalLink {
        let stream = CancellationToken::new();
        let (relay, direct) = paths(&self.inner);
        if let Some(direct) = self.inner.live().and_then(|live| live.direct()) {
            direct.warm(&info.device_id);
        }
        crate::runtime::shared().spawn(follow(
            Arc::downgrade(&self.inner),
            relay.clone(),
            direct,
            info.clone(),
            after_seq,
            sink,
            stream.clone(),
        ));
        TerminalLink {
            info,
            inner: Arc::downgrade(&self.inner),
            relay,
            stream,
        }
    }

    pub(crate) fn chat_host(&self, chat_id: &str) -> Result<String> {
        self.inner
            .workspace
            .chat(chat_id)
            .map(|c| c.device_id)
            .ok_or_else(|| ClientError::NotFound(chat_id.to_owned()))
    }
}

async fn follow(
    weak: Weak<ClientInner>,
    relay: Arc<dyn Relay>,
    direct: Option<Arc<dyn Direct>>,
    info: TerminalInfo,
    mut last_seq: u64,
    sink: Arc<dyn TerminalSink>,
    cancel: CancellationToken,
) {
    let mut backoff = Duration::from_millis(400);
    loop {
        tokio::select! {
            _ = cancel.cancelled() => return,
            _ = zeron_sync::wake::until_awake() => {}
        }
        let Some(inner) = weak.upgrade() else { return };
        let hub = inner.remote_terminals.clone();
        let wake = inner.terminals_wake.clone();
        drop(inner);
        let subscribe = hub.subscribe_tracked(
            relay.clone(),
            direct.clone(),
            &info.device_id,
            &info.id,
            last_seq,
            info.host_replies,
        );
        let subscribed = tokio::select! {
            _ = cancel.cancelled() => return,
            subscribed = subscribe => subscribed,
        };
        match subscribed {
            Ok((mut events, mut path)) => {
                sink.update(TerminalUpdate::Connected);
                sink.update(TerminalUpdate::Path(*path.borrow_and_update()));
                loop {
                    tokio::select! {
                        _ = cancel.cancelled() => return,
                        changed = path.changed() => {
                            if changed.is_ok() {
                                sink.update(TerminalUpdate::Path(*path.borrow_and_update()));
                            }
                        }
                        item = events.next() => {
                            let Some(item) = item else { break };
                            backoff = Duration::from_millis(400);
                            match serde_json::from_value::<TerminalEvent>(item) {
                                Ok(TerminalEvent::Data { seq, data }) => {
                                    if seq <= last_seq {
                                        continue;
                                    }
                                    last_seq = seq;
                                    if let Some(bytes) = b64::decode(&data) {
                                        sink.update(TerminalUpdate::Output(bytes));
                                    }
                                }
                                Ok(TerminalEvent::Exit { exit_code, signal, .. }) => {
                                    sink.update(TerminalUpdate::Exited {
                                        code: exit_code,
                                        signal,
                                    });
                                    return;
                                }
                                Err(_) => {}
                            }
                        }
                    }
                }
            }
            Err(RpcError::Failed(message)) if message.contains("Terminal not found") => {
                sink.update(TerminalUpdate::Gone);
                return;
            }
            Err(RpcError::UnknownMethod(_)) => {
                sink.update(TerminalUpdate::Gone);
                return;
            }
            Err(_) => {}
        }
        sink.update(TerminalUpdate::Reconnecting {
            retry_in_ms: backoff.as_millis() as u64,
        });
        tokio::select! {
            _ = cancel.cancelled() => return,
            _ = tokio::time::sleep(backoff) => backoff = (backoff * 2).min(Duration::from_secs(5)),
            _ = wake.notified() => backoff = Duration::from_millis(400),
        }
    }
}
