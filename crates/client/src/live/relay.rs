use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use futures::{StreamExt, TryStreamExt};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;
use zeron_proto::CheckoutChangeRequestStatus;
use zeron_rpc::{LinkCache, LinkCacheConfig, PeerLiveness, RpcError, methods};

use super::{Bearer, b64};
use crate::attachments::gif_first_frame;
use crate::client::ClientInner;
use crate::error::{ClientError, Result};
use crate::rpc::ProgressFn;
use crate::{lock, now_ms};

const CALL_TIMEOUT: Duration = Duration::from_secs(30);
const UPLOAD_SLICE_BYTES: usize = 510_000;
const UPLOAD_PARALLEL: usize = 3;
const READ_PARALLEL: usize = 8;
const READ_FILES: usize = 2;
const GIF_STILL_CHUNKS: u64 = 8;
const PAST_END: u64 = u32::MAX as u64;
const MAX_READ_BYTES: u64 = 32 * 1024 * 1024;
const DARK_AFTER_MS: i64 = 5 * 60_000;
const LIVENESS_WARMUP_MS: i64 = 60_000;
const WATCH_RETRY_MIN: Duration = Duration::from_millis(500);

pub(crate) fn deadline(method: &str) -> Duration {
    match method {
        methods::CREATE_WORKTREE => Duration::from_secs(120),
        methods::LIST_MODELS => Duration::from_secs(100),
        methods::UPLOAD_COMMIT => Duration::from_secs(150),
        _ => CALL_TIMEOUT,
    }
}

fn map_rpc(device_id: &str, method: &str, err: RpcError) -> ClientError {
    match err {
        RpcError::UnknownMethod(m) => ClientError::Unsupported(format!("{m} on {device_id}")),
        RpcError::BadParams(m) | RpcError::Failed(m) | RpcError::Capability(m) => {
            ClientError::HostError(format!("{method}: {m}"))
        }
        RpcError::Transport(m) => ClientError::HostUnavailable(format!("{device_id}: {m}")),
        RpcError::Closed => ClientError::HostUnavailable(format!("{device_id}: connection closed")),
    }
}

pub(crate) struct Relay {
    links: Arc<LinkCache>,
    watches: Mutex<HashMap<WatchKey, CancellationToken>>,
    alive: tokio::sync::watch::Sender<u64>,
    unsupported: Mutex<HashSet<String>>,
    no_previews: Mutex<HashSet<String>>,
    reads: tokio::sync::Semaphore,
    files: tokio::sync::Semaphore,
}

struct AttachmentChunk {
    data: Vec<u8>,
    next_offset: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct WatchKey {
    pub device_id: String,
    pub cwd: String,
    pub branch: String,
}

impl Relay {
    pub(crate) async fn voice_transport(
        &self,
        device_id: &str,
    ) -> Result<Arc<zeron_voice_session::RpcTransport>> {
        let client = self
            .links
            .client(device_id)
            .await
            .map_err(|e| map_rpc(device_id, methods::VOICE_CAPABILITIES_V2, e))?;
        Ok(Arc::new(zeron_voice_session::RpcTransport {
            client,
            host: device_id.into(),
        }))
    }

    pub(crate) fn new(inner: &Arc<ClientInner>, edge: &str, bearer: Bearer) -> Self {
        let weak = Arc::downgrade(inner);
        let started = now_ms();
        let mut config = LinkCacheConfig::new(edge, Arc::new(bearer));
        config.liveness = Some(Arc::new(move |device_id: &str| {
            let Some(inner) = weak.upgrade() else {
                return PeerLiveness::Unknown;
            };
            let now = now_ms();
            match inner.workspace.presence().get(device_id) {
                Some(at) if now - at < crate::connectivity::PRESENCE_FRESH_MS => PeerLiveness::Live,
                seen => {
                    let registry_live = inner.live().is_some_and(|l| {
                        let posture = l.registry_posture();
                        posture.connected && posture.synced
                    });
                    let stale = seen.is_none_or(|at| now - at >= DARK_AFTER_MS);
                    if registry_live && stale && now - started >= LIVENESS_WARMUP_MS {
                        PeerLiveness::Dark
                    } else {
                        PeerLiveness::Unknown
                    }
                }
            }
        }));
        let links = {
            let _runtime = crate::runtime::handle().enter();
            LinkCache::new(config)
        };
        Self {
            links,
            watches: Mutex::new(HashMap::new()),
            alive: tokio::sync::watch::Sender::new(0),
            unsupported: Mutex::new(HashSet::new()),
            no_previews: Mutex::new(HashSet::new()),
            reads: tokio::sync::Semaphore::new(READ_PARALLEL),
            files: tokio::sync::Semaphore::new(READ_FILES),
        }
    }

    pub(crate) fn release(&self) {
        self.stop_watches();
        self.links.close_all();
    }

    pub(crate) fn shutdown(&self) {
        self.links.disconnect_all();
        for (_, token) in lock(&self.watches).drain() {
            token.cancel();
        }
    }

    pub(crate) fn peer_alive(&self, device_id: &str) {
        self.links.reset_cooldown(device_id);
        self.alive.send_modify(|beats| *beats = beats.wrapping_add(1));
    }

    pub(crate) async fn call(&self, device_id: &str, method: &str, params: Value) -> Result<Value> {
        let timeout = deadline(method);
        for attempt in 0..2 {
            let client = self
                .links
                .client(device_id)
                .await
                .map_err(|e| map_rpc(device_id, method, e))?;
            match tokio::time::timeout(timeout, client.call(method, params.clone())).await {
                Ok(Ok(value)) => return Ok(value),
                Ok(Err(err @ (RpcError::Closed | RpcError::Transport(_)))) => {
                    self.links.invalidate(device_id);
                    if attempt == 1 {
                        return Err(map_rpc(device_id, method, err));
                    }
                }
                Ok(Err(err)) => return Err(map_rpc(device_id, method, err)),
                Err(_) => {
                    self.links.invalidate(device_id);
                    return Err(ClientError::HostUnavailable(format!(
                        "{method} on {device_id} timed out"
                    )));
                }
            }
        }
        unreachable!("the second attempt always returns")
    }

    pub(crate) async fn subscribe(
        &self,
        device_id: &str,
        method: &str,
        params: Value,
    ) -> Result<zeron_rpc::RpcSubscription> {
        let client = self
            .links
            .client(device_id)
            .await
            .map_err(|e| map_rpc(device_id, method, e))?;
        match tokio::time::timeout(CALL_TIMEOUT, client.subscribe_checked(method, params)).await {
            Ok(Ok(subscription)) => Ok(subscription),
            Ok(Err(err)) => {
                if matches!(err, RpcError::Closed | RpcError::Transport(_)) {
                    self.links.invalidate(device_id);
                }
                Err(map_rpc(device_id, method, err))
            }
            Err(_) => {
                self.links.invalidate(device_id);
                Err(ClientError::HostUnavailable(format!(
                    "{method} on {device_id} timed out"
                )))
            }
        }
    }

    pub(crate) async fn upload(
        &self,
        device_id: &str,
        upload_id: &str,
        file_name: &str,
        data: &[u8],
        progress: Option<ProgressFn>,
    ) -> Result<String> {
        let slices: Vec<&[u8]> = if data.is_empty() {
            vec![&[][..]]
        } else {
            data.chunks(UPLOAD_SLICE_BYTES).collect()
        };
        let total = slices.len();
        let done = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let report = |done: usize| {
            if let Some(progress) = &progress {
                progress((done as f64 / total as f64).min(0.99));
            }
        };
        report(0);
        let mut next = 0usize;
        while next < total {
            let batch: Vec<(usize, &[u8])> = slices
                .iter()
                .enumerate()
                .skip(next)
                .take(UPLOAD_PARALLEL)
                .map(|(i, s)| (i, *s))
                .collect();
            next += batch.len();
            let calls = batch.into_iter().map(|(seq, slice)| {
                let done = done.clone();
                let report = &report;
                async move {
                    let params =
                        json!({ "uploadId": upload_id, "seq": seq, "data": b64::encode(slice) });
                    let mut last = None;
                    for attempt in 0..3u64 {
                        if attempt > 0 {
                            tokio::time::sleep(Duration::from_millis(
                                50 * attempt * (seq as u64 + 1),
                            ))
                            .await;
                        }
                        match self
                            .call(device_id, methods::UPLOAD_CHUNK, params.clone())
                            .await
                        {
                            Ok(_) => {
                                let now =
                                    done.fetch_add(1, std::sync::atomic::Ordering::AcqRel) + 1;
                                report(now);
                                return Ok(());
                            }
                            Err(
                                err @ (ClientError::Unsupported(_) | ClientError::HostError(_)),
                            ) => return Err(err),
                            Err(err) => last = Some(err),
                        }
                    }
                    Err(last.unwrap_or(ClientError::HostUnavailable(device_id.to_owned())))
                }
            });
            for result in futures::future::join_all(calls).await {
                result?;
            }
        }
        let reply = self
            .call(
                device_id,
                methods::UPLOAD_COMMIT,
                json!({ "uploadId": upload_id, "fileName": file_name }),
            )
            .await?;
        if let Some(progress) = &progress {
            progress(1.0);
        }
        reply
            .get("path")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| ClientError::HostError("UploadCommit returned no path".into()))
    }

    async fn read_attachment_chunk(
        &self,
        device_id: &str,
        path: &str,
        offset: u64,
    ) -> Result<AttachmentChunk> {
        let _permit = self
            .reads
            .acquire()
            .await
            .map_err(|_| ClientError::Closed)?;
        let reply = self
            .call(
                device_id,
                methods::READ_ATTACHMENT_CHUNK,
                json!({ "path": path, "offset": offset }),
            )
            .await?;
        let data = reply.get("data").and_then(Value::as_str);
        let next_offset = reply.get("nextOffset").and_then(Value::as_u64);
        match (data.and_then(b64::decode), next_offset) {
            (Some(data), Some(next_offset)) => Ok(AttachmentChunk { data, next_offset }),
            _ => Err(ClientError::HostError("bad attachment chunk".into())),
        }
    }

    pub(crate) async fn read_attachment(&self, device_id: &str, path: &str) -> Result<Vec<u8>> {
        let _permit = self
            .files
            .acquire()
            .await
            .map_err(|_| ClientError::Closed)?;
        let (first, end) = futures::try_join!(
            self.read_attachment_chunk(device_id, path, 0),
            self.read_attachment_chunk(device_id, path, PAST_END),
        )?;
        let (step, size) = (first.next_offset, end.next_offset);
        if size > MAX_READ_BYTES {
            return Err(ClientError::HostError("attachment too large".into()));
        }
        let mut out = first.data;
        if step > 0 {
            let mut rest = futures::stream::iter((step..size).step_by(step as usize))
                .map(|offset| self.read_attachment_chunk(device_id, path, offset))
                .buffered(READ_PARALLEL);
            while let Some(chunk) = rest.try_next().await? {
                out.extend(chunk.data);
            }
        }
        if out.len() as u64 != size {
            return Err(ClientError::HostError(
                "attachment changed while it was read".into(),
            ));
        }
        Ok(out)
    }

    pub(crate) async fn read_gif_still(
        &self,
        device_id: &str,
        path: &str,
    ) -> Result<Option<Vec<u8>>> {
        let first = self.read_attachment_chunk(device_id, path, 0).await?;
        let (step, mut head) = (first.next_offset, first.data);
        let mut more = futures::stream::iter(1..GIF_STILL_CHUNKS)
            .map(|chunk| self.read_attachment_chunk(device_id, path, chunk * step))
            .buffered(READ_PARALLEL);
        loop {
            if let Some(still) = gif_first_frame(&head) {
                return Ok(Some(still));
            }
            match more.try_next().await? {
                Some(chunk) if !chunk.data.is_empty() => head.extend(chunk.data),
                _ => return Ok(None),
            }
        }
    }

    pub(crate) async fn read_preview(
        &self,
        device_id: &str,
        path: &str,
        side: u32,
    ) -> Result<Option<Vec<u8>>> {
        if lock(&self.no_previews).contains(device_id) {
            return Ok(None);
        }
        let params = json!({ "path": path, "side": side });
        match self
            .call(device_id, methods::READ_ATTACHMENT_PREVIEW, params)
            .await
        {
            Ok(reply) => Ok(reply
                .get("data")
                .and_then(Value::as_str)
                .and_then(b64::decode)),
            Err(ClientError::Unsupported(_)) => {
                lock(&self.no_previews).insert(device_id.to_owned());
                Ok(None)
            }
            Err(ClientError::HostError(_)) => Ok(None),
            Err(err) => Err(err),
        }
    }

    pub(crate) fn clear_unsupported(&self) {
        lock(&self.unsupported).clear();
        lock(&self.no_previews).clear();
    }

    pub(crate) fn reconcile_watches(&self, inner: &Arc<ClientInner>, targets: HashSet<WatchKey>) {
        let unsupported = lock(&self.unsupported).clone();
        let mut watches = lock(&self.watches);
        watches.retain(|key, token| {
            let keep = targets.contains(key) && !unsupported.contains(&key.device_id);
            if !keep {
                token.cancel();
            }
            keep
        });
        for key in targets {
            if watches.contains_key(&key) || unsupported.contains(&key.device_id) {
                continue;
            }
            let token = CancellationToken::new();
            watches.insert(key.clone(), token.clone());
            spawn_watch(Arc::downgrade(inner), key, token);
        }
    }

    pub(crate) fn stop_watches(&self) {
        for (_, token) in lock(&self.watches).drain() {
            token.cancel();
        }
    }
}

const WATCH_RETRY_MAX: Duration = Duration::from_secs(120);

fn next_watch_retry(wait: Duration) -> Duration {
    (wait * 2).min(WATCH_RETRY_MAX)
}

fn spawn_watch(weak: Weak<ClientInner>, key: WatchKey, cancel: CancellationToken) {
    crate::runtime::shared().spawn(async move {
        let mut backoff = WATCH_RETRY_MIN;
        loop {
            if cancel.is_cancelled() {
                return;
            }
            let Some(inner) = weak.upgrade() else { return };
            let Some(live) = inner.live() else { return };
            let links = live.relay.links.clone();
            let mut alive = live.relay.alive.subscribe();
            let fresh = inner.presence_fresh(&key.device_id);
            drop(inner);
            if !fresh {
                tokio::select! {
                    _ = cancel.cancelled() => return,
                    _ = alive.changed() => backoff = WATCH_RETRY_MIN,
                }
                continue;
            }
            let result = async {
                let client = links.client(&key.device_id).await?;
                client
                    .subscribe_checked(
                        methods::WATCH_CHECKOUT_CHANGE_REQUEST,
                        json!({ "cwd": key.cwd, "branch": key.branch }),
                    )
                    .await
            };
            let subscription = tokio::select! {
                _ = cancel.cancelled() => return,
                result = result => result,
            };
            match subscription {
                Ok(mut stream) => loop {
                    let item = tokio::select! {
                        _ = cancel.cancelled() => return,
                        item = stream.recv() => item,
                    };
                    let Some(item) = item else { break };
                    let Ok(status) = serde_json::from_value::<CheckoutChangeRequestStatus>(item)
                    else {
                        continue;
                    };
                    if status.device_id != key.device_id || status.cwd != key.cwd {
                        continue;
                    }
                    backoff = WATCH_RETRY_MIN;
                    let Some(inner) = weak.upgrade() else { return };
                    inner.workspace.put_change_request(status);
                    inner.recompute_workspace();
                },
                Err(RpcError::UnknownMethod(_)) => {
                    if let Some(inner) = weak.upgrade()
                        && let Some(live) = inner.live()
                    {
                        lock(&live.relay.unsupported).insert(key.device_id.clone());
                    }
                    return;
                }
                Err(RpcError::Closed | RpcError::Transport(_)) => links.invalidate(&key.device_id),
                Err(_) => {}
            }
            tokio::select! {
                _ = cancel.cancelled() => return,
                _ = tokio::time::sleep(backoff) => {}
                _ = alive.changed() => backoff = WATCH_RETRY_MIN / 2,
            }
            backoff = next_watch_retry(backoff);
        }
    });
}

#[cfg(test)]
mod watch_retry_tests {
    use super::*;

    #[test]
    fn a_host_thats_away_is_retried_ever_more_slowly() {
        let mut wait = Duration::from_millis(500);
        let mut waits = Vec::new();
        for _ in 0..10 {
            wait = next_watch_retry(wait);
            waits.push(wait);
        }
        assert_eq!(waits[0], Duration::from_secs(1));
        assert_eq!(*waits.last().unwrap(), WATCH_RETRY_MAX);
        assert!(waits.windows(2).all(|pair| pair[0] <= pair[1]));
    }
}
