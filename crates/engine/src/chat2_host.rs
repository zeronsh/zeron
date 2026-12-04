use std::sync::Arc;

use futures::future::BoxFuture;
use zeron_doc::SessionDoc;
use zeron_sync::chat_client::{ChatDocSink, CheckpointFetcher, RowImportOutcome};
use zeron_sync::{DocsStore, SyncError};

use crate::doc_host::EdgeConfig;
use crate::http_error::describe_http_error;

pub const CHAT2_DOC_EPOCH: u32 = 2;

pub(crate) fn parked_inbox(chat_id: &str) -> String {
    format!("{chat_id}#parked")
}

pub struct EngineChatSink {
    doc: std::sync::Weak<SessionDoc>,
    store: Arc<DocsStore>,
    chat_id: String,
    handle: std::sync::Weak<crate::doc_host::ChatDocHandle>,
    persistence: Arc<crate::chat_persistence::ChatPersistence>,
}

impl EngineChatSink {
    pub fn new(doc: &Arc<SessionDoc>, store: Arc<DocsStore>, chat_id: impl Into<String>) -> Self {
        let chat_id = chat_id.into();
        let cursor = store.snapshot_cursor(&chat_id).unwrap_or(0);
        let persistence = crate::chat_persistence::ChatPersistence::new(
            doc,
            store.clone(),
            chat_id.clone(),
            cursor,
        );
        Self {
            doc: Arc::downgrade(doc),
            store,
            chat_id,
            persistence,
            handle: std::sync::Weak::new(),
        }
    }

    pub(crate) fn for_handle(
        doc: &Arc<SessionDoc>,
        store: Arc<DocsStore>,
        chat_id: impl Into<String>,
        handle: std::sync::Weak<crate::doc_host::ChatDocHandle>,
    ) -> Self {
        let chat_id = chat_id.into();
        let persistence = handle.upgrade().and_then(|owner| owner.persistence.clone());
        match persistence {
            Some(persistence) => Self {
                doc: Arc::downgrade(doc),
                store,
                chat_id,
                persistence,
                handle,
            },
            None => Self::new(doc, store, chat_id).with_handle(handle),
        }
    }

    pub(crate) fn with_handle(
        mut self,
        handle: std::sync::Weak<crate::doc_host::ChatDocHandle>,
    ) -> Self {
        if let Some(owner) = handle.upgrade()
            && let Some(persistence) = &owner.persistence
        {
            self.persistence = persistence.clone();
        }
        self.handle = handle;
        self
    }

    fn import_row(&self, bytes: &[u8], cursor: u64, replay: bool) -> RowImportOutcome {
        let Some(doc) = self.doc.upgrade() else {
            return RowImportOutcome::Applied;
        };
        let origin = if replay {
            crate::transcript_history::REPLAY_ORIGIN
        } else {
            ""
        };
        match doc.import_with(bytes, origin) {
            Ok(status) => {
                if status.pending.is_some() {
                    tracing::warn!(chat = %self.chat_id, cursor,
                        "chat2 sink: row parked on missing deps; requesting repair");
                    return RowImportOutcome::PendingDependencies;
                }
            }
            Err(err) => {
                tracing::warn!(chat = %self.chat_id, error = %err,
                    "chat2 sink: row import failed; skipping row");
            }
        }
        self.persistence.applied(cursor, false);
        if let Some(handle) = self.handle.upgrade() {
            handle.wake_checkpoint_if_parked_for_size();
        }
        RowImportOutcome::Applied
    }

    fn persist_with_cursor(&self, cursor: u64) {
        self.persistence.applied(cursor, true);
    }
}

impl ChatDocSink for EngineChatSink {
    fn cursor_is_verified(&self) -> bool {
        self.persistence.cursor_verified()
    }
    fn reset_cursor(&self, cursor: u64) {
        self.persistence.reset_cursor(cursor);
    }

    fn pending_updates(&self) -> Result<Vec<(String, Vec<u8>)>, String> {
        match self.handle.upgrade() {
            Some(handle) => {
                let (updates, _) = handle.select_uploadable_prefix(&self.store)?;
                Ok(handle.uploadable_updates(updates))
            }
            None => Ok(select_uploadable_prefix_in_store(&self.store, &self.chat_id)?.0),
        }
    }
    fn reject_update(&self, batch_id: &str) -> Result<(), String> {
        match self.handle.upgrade() {
            Some(handle) => handle.record_durable_rejection(&self.store, batch_id),
            None => self
                .store
                .reject_chat_update(&self.chat_id, batch_id)
                .map_err(|e| e.to_string()),
        }
    }
    fn park_undurable_updates(&self, updates: Vec<(String, Vec<u8>)>) {
        if let Some(handle) = self.handle.upgrade() {
            handle.park_undurable_updates(updates);
        }
    }
    fn resume_after_rejection(&self) {
        if let Some(handle) = self.handle.upgrade() {
            handle.release_checkpoint_barrier(&self.store);
        }
    }
    fn persist_update(&self, batch_id: &str, bytes: &[u8]) -> Result<(), String> {
        self.store
            .enqueue_chat_update(&self.chat_id, batch_id, bytes)
            .map_err(|e| e.to_string())
    }
    fn acknowledge_update(&self, batch_id: &str) -> Result<(), String> {
        self.store
            .acknowledge_chat_update(&self.chat_id, batch_id)
            .map_err(|e| e.to_string())
    }

    fn apply_row(&self, bytes: &[u8], cursor: u64) -> RowImportOutcome {
        match self.handle.upgrade() {
            Some(handle) => handle.import_transcript(|| self.import_row(bytes, cursor, false)),
            None => self.import_row(bytes, cursor, false),
        }
    }

    fn apply_replay_row(&self, bytes: &[u8], cursor: u64) -> RowImportOutcome {
        match self.handle.upgrade() {
            Some(handle) => handle.import_transcript(|| self.import_row(bytes, cursor, true)),
            None => self.apply_row(bytes, cursor),
        }
    }

    fn apply_checkpoint(&self, bytes: &[u8], cursor: u64) -> Result<(), String> {
        let import = || {
            let doc = self.doc.upgrade().ok_or("doc evicted")?;
            let status = doc
                .import_with(bytes, crate::transcript_history::REPLAY_ORIGIN)
                .map_err(|e| format!("checkpoint import: {e}"))?;
            if status.pending.is_some() {
                return Err("checkpoint is missing causal dependencies".into());
            }
            self.persist_with_cursor(cursor);
            Ok(())
        };
        let result = match self.handle.upgrade() {
            Some(handle) => handle.import_transcript(import),
            None => import(),
        };
        if result.is_ok()
            && let Some(handle) = self.handle.upgrade()
            && handle.has_checkpoint_barrier()
        {
            handle.wake_checkpoint_if_parked_for_size();
            if let Ok(meta) = loro::LoroDoc::decode_import_blob_meta(bytes, true) {
                handle.retire_covered_rejections(&self.store, &meta.partial_end_vv);
            }
        }
        result
    }

    fn contains_frontier(&self, frontier: &[u8]) -> bool {
        let Some(doc) = self.doc.upgrade() else {
            return true;
        };
        let Ok(vv) = loro::VersionVector::decode(frontier) else {
            tracing::info!(chat = %self.chat_id, bytes = frontier.len(),
                "chat2 frontier unreadable; fetching checkpoint");
            return false;
        };
        if vv.is_empty() {
            tracing::info!(chat = %self.chat_id,
                "chat2 frontier decodes empty (vacuous); fetching checkpoint");
            return false;
        }
        doc.doc().oplog_vv().includes_vv(&vv)
    }

    fn observe_checkpoint_frontier(&self, frontier: &[u8]) {
        let Some(handle) = self.handle.upgrade() else {
            return;
        };
        if !handle.has_checkpoint_barrier() || frontier.is_empty() {
            return;
        }
        let Ok(vv) = loro::VersionVector::decode(frontier) else {
            return;
        };
        if vv.is_empty() {
            return;
        }
        handle.retire_covered_rejections(&self.store, &vv);
    }

    fn advance_cursor(&self, cursor: u64) {
        self.persist_with_cursor(cursor);
    }

    fn relay_version(&self) -> Option<Vec<u8>> {
        Some(self.doc.upgrade()?.doc().oplog_vv().encode())
    }

    fn relay_lacks(&self, version: &[u8]) -> bool {
        let (Some(doc), Ok(vv)) = (self.doc.upgrade(), loro::VersionVector::decode(version)) else {
            return false;
        };
        !doc.doc().oplog_vv().includes_vv(&vv)
    }

    fn relay_behind(&self, version: &[u8]) -> bool {
        let (Some(doc), Ok(vv)) = (self.doc.upgrade(), loro::VersionVector::decode(version)) else {
            return false;
        };
        !vv.includes_vv(&doc.doc().oplog_vv())
    }

    fn relay_export(&self, since: &[u8]) -> Option<Vec<u8>> {
        let doc = self.doc.upgrade()?;
        let vv = loro::VersionVector::decode(since).ok()?;
        if vv.includes_vv(&doc.doc().oplog_vv()) {
            return Some(Vec::new());
        }
        if vv.is_empty() {
            return doc.export_snapshot().ok();
        }
        doc.export(loro::ExportMode::updates(&vv)).ok()
    }

    fn relay_import(&self, bytes: &[u8], history: bool) -> zeron_sync::chat_relay::RelayImport {
        use zeron_sync::chat_relay::RelayImport;
        let import = || {
            let Some(doc) = self.doc.upgrade() else {
                return RelayImport::Unreadable;
            };
            let origin = if history {
                crate::transcript_history::REPLAY_ORIGIN
            } else {
                ""
            };
            let before = doc.doc().oplog_vv();
            match doc.import_with(bytes, origin) {
                Ok(status) if status.pending.is_some() => {
                    if let Err(err) = self.store.journal_chat_inbox(&parked_inbox(&self.chat_id), bytes) {
                        tracing::warn!(chat = %self.chat_id, %err, "chat relay: parked journal write failed");
                    }
                    return RelayImport::Parked;
                }
                Ok(_) => {}
                Err(err) => {
                    tracing::warn!(chat = %self.chat_id, error = %err, "chat relay: import failed");
                    return RelayImport::Unreadable;
                }
            }
            if doc.doc().oplog_vv() != before {
                match self.store.journal_chat_inbox(&self.chat_id, bytes) {
                    Ok(ordinal) => {
                        if let Some(handle) = self.handle.upgrade() {
                            handle.note_journaled(ordinal);
                        }
                    }
                    Err(err) => tracing::warn!(chat = %self.chat_id, %err, "chat relay: journal write failed"),
                }
            }
            self.persistence.dirty(false);
            if let Some(handle) = self.handle.upgrade()
                && doc.doc().oplog_vv() != before
            {
                handle.wake_checkpoint_if_parked_for_size();
                if handle.republishes_imports() {
                    if let Ok(exported) = export_updates_capped(doc.doc(), &before) {
                        match exported {
                            CappedExport::Chunks(chunks) => {
                                handle.republish_chunks(&self.store, chunks);
                            }
                            CappedExport::NeedsCheckpoint { blob } => {
                                tracing::warn!(
                                    chat = %self.chat_id,
                                    bytes = blob.len(),
                                    "chat2: indivisible relay import exceeds row cap; routing to checkpoint recovery"
                                );
                                handle.enqueue_checkpoint_obligation(&self.store, blob);
                            }
                        }
                    }
                } else if handle.is_relay_host()
                    && bytes.len() > zeron_sync::chat_client::MAX_PUSH_BYTES / 2
                    && let Ok(CappedExport::NeedsCheckpoint { blob }) =
                        export_updates_capped(doc.doc(), &before)
                {
                    tracing::warn!(
                        chat = %self.chat_id,
                        bytes = blob.len(),
                        "chat2: indivisible relay import exceeds row cap on relay host; routing to checkpoint recovery"
                    );
                    handle.enqueue_checkpoint_obligation(&self.store, blob);
                }
            }
            RelayImport::Applied
        };
        match self.handle.upgrade() {
            Some(handle) => handle.import_transcript(import),
            None => import(),
        }
    }

    fn relay_durable(&self) -> bool {
        self.persistence.is_clean()
    }
}

pub struct EdgeCheckpointFetcher {
    priority: zeron_sync::budget::Priority,
    http: reqwest::Client,
    edge: EdgeConfig,
    chat_id: String,
}

impl EdgeCheckpointFetcher {
    pub fn with_priority(mut self, priority: zeron_sync::budget::Priority) -> Self {
        self.priority = priority;
        self
    }

    pub fn new(http: reqwest::Client, edge: EdgeConfig, chat_id: impl Into<String>) -> Self {
        Self {
            priority: zeron_sync::budget::Priority::Interactive,
            http,
            edge,
            chat_id: chat_id.into(),
        }
    }
}

impl CheckpointFetcher for EdgeCheckpointFetcher {
    fn fetch(&self) -> BoxFuture<'static, Result<Vec<u8>, SyncError>> {
        let priority = self.priority;
        let http = self.http.clone();
        let edge = self.edge.clone();
        let url = format!(
            "{}/chat2/{}/checkpoint",
            edge.url.trim_end_matches('/'),
            self.chat_id
        );
        Box::pin(async move {
            let mut got: Vec<u8> = Vec::new();
            let mut seen_seq: Option<String> = None;
            let mut last_failure = None;
            for _attempt in 0..4 {
                let _permit = zeron_sync::budget::shared().http(priority).await?;
                let bearer = edge.bearer().await.map_err(SyncError::from)?;
                let mut req = http
                    .get(&url)
                    .bearer_auth(&bearer)
                    .timeout(std::time::Duration::from_secs(300));
                if !got.is_empty() {
                    req = req.header("range", format!("bytes={}-", got.len()));
                }
                let res = match req.send().await {
                    Ok(res) => res,
                    Err(err) => {
                        let err = describe_http_error(err);
                        tracing::warn!(error = %err, "chat2 checkpoint fetch attempt failed");
                        last_failure = Some(err);
                        continue;
                    }
                };
                let seq = res
                    .headers()
                    .get("x-chat2-checkpoint-seq")
                    .and_then(|v| v.to_str().ok())
                    .map(str::to_string);
                if seq.is_some() && seen_seq.is_some() && seq != seen_seq {
                    tracing::info!(
                        resumed_at = got.len(),
                        "chat2 checkpoint replaced mid-download; restarting from 0"
                    );
                    got.clear();
                    seen_seq = seq;
                    continue;
                }
                if seq.is_some() {
                    seen_seq = seq;
                }
                match res.status().as_u16() {
                    200 => got.clear(),
                    206 => {}
                    416 => return Err(SyncError::Protocol("checkpoint range beyond end".into())),
                    404 => return Err(SyncError::Protocol("no checkpoint".into())),
                    code => return Err(SyncError::Protocol(format!("checkpoint HTTP {code}"))),
                }
                let mut stream = res;
                loop {
                    match stream.chunk().await {
                        Ok(Some(chunk)) => got.extend_from_slice(&chunk),
                        Ok(None) => return Ok(got),
                        Err(err) => {
                            let err = describe_http_error(err);
                            tracing::warn!(error = %err, resumed_at = got.len(),
                                "chat2 checkpoint stream dropped; resuming");
                            last_failure = Some(err);
                            break;
                        }
                    }
                }
            }
            let mut message = "checkpoint fetch exhausted resume attempts".to_string();
            if let Some(failure) = last_failure {
                message.push_str(": ");
                message.push_str(&failure);
            }
            Err(SyncError::Protocol(message))
        })
    }
}

pub struct EdgeChatTransport {
    priority: zeron_sync::budget::Priority,
    http: reqwest::Client,
    edge: EdgeConfig,
    chat_id: String,
    device_id: String,
    host_device: Option<String>,
    relay: bool,
}

impl EdgeChatTransport {
    pub fn with_host_device(mut self, host: Option<String>) -> Self {
        self.host_device = host;
        self
    }

    pub fn with_relay(mut self, relay: bool) -> Self {
        self.relay = relay;
        self
    }

    pub fn with_priority(mut self, priority: zeron_sync::budget::Priority) -> Self {
        self.priority = priority;
        self
    }

    pub fn new(
        http: reqwest::Client,
        edge: EdgeConfig,
        chat_id: impl Into<String>,
        device_id: impl Into<String>,
    ) -> Self {
        Self {
            priority: zeron_sync::budget::Priority::Interactive,
            http,
            edge,
            chat_id: chat_id.into(),
            device_id: device_id.into(),
            host_device: None,
            relay: false,
        }
    }

    fn rows_url(&self) -> String {
        format!(
            "{}/chat2/{}/rows",
            self.edge.url.trim_end_matches('/'),
            self.chat_id
        )
    }

    fn pull_rows(&self, after: u64, fallback: bool) -> BoxFuture<'static, Result<Vec<u8>, SyncError>> {
        let priority = self.priority;
        let http = self.http.clone();
        let edge = self.edge.clone();
        let url = self.rows_url();
        let device = self.device_id.clone();
        let relay = self.relay;
        Box::pin(async move {
            let _permit = zeron_sync::budget::shared().http(priority).await?;
            let bearer = edge.bearer().await.map_err(SyncError::from)?;
            let mut request = http
                .get(&url)
                .query(&[("after", after.to_string()), ("device", device)])
                .bearer_auth(&bearer);
            if relay {
                request = request.query(&[("relay", "1")]);
                if fallback {
                    request = request.query(&[("fallback", "1")]);
                }
            }
            let res = request
                .send()
                .await
                .map_err(|e| SyncError::WebSocket(describe_http_error(e)))?;
            if !res.status().is_success() {
                return Err(SyncError::Protocol(format!(
                    "chat pull http {}",
                    res.status()
                )));
            }
            let bytes = res
                .bytes()
                .await
                .map_err(|e| SyncError::WebSocket(describe_http_error(e)))?;
            Ok(bytes.to_vec())
        })
    }
}

impl zeron_sync::chat_client::ChatTransport for EdgeChatTransport {
    fn fetch_rows(&self, after: u64) -> BoxFuture<'static, Result<Vec<u8>, SyncError>> {
        self.pull_rows(after, false)
    }

    fn fetch_rows_fallback(&self, after: u64) -> BoxFuture<'static, Result<Vec<u8>, SyncError>> {
        self.pull_rows(after, true)
    }

    fn push(
        &self,
        batch_id: String,
        bytes: Vec<u8>,
    ) -> BoxFuture<'static, Result<String, SyncError>> {
        let priority = self.priority;
        let http = self.http.clone();
        let edge = self.edge.clone();
        let url = self.rows_url();
        let device = self.device_id.clone();
        let host = self.host_device.clone();
        Box::pin(async move {
            let _permit = zeron_sync::budget::shared().http(priority).await?;
            let bearer = edge.bearer().await.map_err(SyncError::from)?;
            let mut request = http
                .post(&url)
                .query(&[("batchId", batch_id), ("device", device)])
                .bearer_auth(&bearer)
                .body(bytes);
            if let Some(host) = host {
                request = request.query(&[("hostDevice", host)]);
            }
            let res = request
                .send()
                .await
                .map_err(|e| SyncError::WebSocket(describe_http_error(e)))?;
            if !res.status().is_success() {
                return Err(SyncError::Protocol(format!(
                    "chat push http {}",
                    res.status()
                )));
            }
            res.text()
                .await
                .map_err(|e| SyncError::WebSocket(describe_http_error(e)))
        })
    }
}

#[cfg(test)]
mod relay_sink_tests {
    use super::*;
    use std::sync::Arc;
    use zeron_sync::chat_client::ChatDocSink as _;
    use zeron_sync::chat_relay::RelayImport;

    fn sink() -> (EngineChatSink, Arc<SessionDoc>, Arc<DocsStore>, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(DocsStore::open(dir.path()).unwrap());
        let doc = Arc::new(SessionDoc::init("chat").unwrap());
        (EngineChatSink::new(&doc, store.clone(), "chat"), doc, store, dir)
    }

    #[tokio::test]
    async fn a_relayed_update_for_an_evicted_doc_is_not_taken_as_read() {
        let (sink, doc, _store, _dir) = sink();
        drop(doc);
        let other = loro::LoroDoc::new();
        other.get_text("t").insert(0, "x").unwrap();
        other.commit();
        let bytes = other.export(loro::ExportMode::all_updates()).unwrap();
        assert_eq!(sink.relay_import(&bytes, false), RelayImport::Unreadable);
    }

    #[tokio::test]
    async fn a_relayed_update_that_arrives_ahead_of_its_history_is_kept() {
        let (sink, _doc, store, _dir) = sink();
        let author = loro::LoroDoc::new();
        author.get_text("t").insert(0, "first").unwrap();
        author.commit();
        let before = author.oplog_vv();
        author.get_text("t").insert(5, " second").unwrap();
        author.commit();
        let later = author.export(loro::ExportMode::updates(&before)).unwrap();
        assert_eq!(sink.relay_import(&later, false), RelayImport::Parked);
        let (kept, _) = store.pending_chat_inbox(&parked_inbox("chat")).unwrap();
        assert_eq!(kept, vec![later], "lost with this process otherwise");
    }
}

#[cfg(test)]
mod frontier_tests {
    use super::*;
    use std::sync::Arc;

    #[tokio::test]
    async fn http_sync_and_exhausted_checkpoint_retries_retain_dns_cause() {
        use crate::http_error::test_support::FailingDns;
        use zeron_sync::chat_client::ChatTransport;

        let dns = Arc::new(FailingDns::default());
        let edge = EdgeConfig::with_static_token("https://edge.invalid", "token-secret");
        let transport = EdgeChatTransport::new(dns.client(), edge.clone(), "chat", "device");
        let pull = transport.fetch_rows(0).await.unwrap_err();
        let push = transport.push("batch".into(), vec![]).await.unwrap_err();
        let checkpoint = EdgeCheckpointFetcher::new(dns.client(), edge, "chat")
            .fetch()
            .await
            .unwrap_err();
        for error in [pull, push, checkpoint] {
            let message = error.to_string();
            assert!(message.contains("injected DNS lookup failure"), "{message}");
            assert!(!message.contains("token-secret"), "{message}");
        }
    }
    #[test]
    fn encoded_empty_frontier_is_not_contained() {
        let dir = std::env::temp_dir().join(format!("zeron-frontier2-{}", std::process::id()));
        let store = Arc::new(DocsStore::open(&dir).expect("store opens"));
        let doc = Arc::new(SessionDoc::from_doc(loro::LoroDoc::new()));
        let sink = EngineChatSink::new(&doc, store, "frontier-test-2");
        let encoded_empty = loro::VersionVector::default().encode();
        assert!(
            !sink.contains_frontier(&encoded_empty),
            "an encoded-empty frontier must trigger the fetch, not vacuous containment"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn empty_frontier_is_not_contained() {
        let dir = std::env::temp_dir().join(format!("zeron-frontier-test-{}", std::process::id()));
        let store = Arc::new(DocsStore::open(&dir).expect("store opens"));
        let doc = Arc::new(SessionDoc::from_doc(loro::LoroDoc::new()));
        let sink = EngineChatSink::new(&doc, store, "frontier-test");
        assert!(
            !sink.contains_frontier(&[]),
            "empty frontier on a present checkpoint must trigger the fetch"
        );
        doc.doc().get_map("meta").insert("k", "v").expect("insert");
        doc.doc().commit();
        let vv = doc.doc().oplog_vv().encode();
        assert!(sink.contains_frontier(&vv));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parked_rows_do_not_persist_a_cursor_until_their_history_arrives() {
        let source = SessionDoc::init("chat").unwrap();
        let text = source.doc().get_text("body");
        text.insert(0, "parent").unwrap();
        source.doc().commit();
        let checkpoint = source.export_snapshot().unwrap();
        let frontier = source.doc().oplog_vv();
        text.insert(6, " child").unwrap();
        source.doc().commit();
        let row = source
            .doc()
            .export(loro::ExportMode::updates(&frontier))
            .unwrap();

        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(DocsStore::open(dir.path()).unwrap());
        let target = Arc::new(SessionDoc::from_doc(loro::LoroDoc::new()));
        let sink = EngineChatSink::new(&target, store.clone(), "chat");
        sink.persist_with_cursor(0);
        assert_eq!(
            sink.apply_row(&row, 1),
            RowImportOutcome::PendingDependencies
        );
        let (_, cursor, _) = store.load_snapshot_with_cursor("chat").unwrap().unwrap();
        assert_eq!(cursor, 0, "a restart must retry the invisible update");

        sink.apply_checkpoint(&checkpoint, 0).unwrap();
        assert_eq!(sink.apply_row(&row, 1), RowImportOutcome::Applied);
        let (snapshot, cursor, _) = store.load_snapshot_with_cursor("chat").unwrap().unwrap();
        assert_eq!(cursor, 1);
        let restored = loro::LoroDoc::new();
        restored.import(&snapshot).unwrap();
        assert_eq!(restored.get_text("body").to_string(), "parent child");

        let incomplete = Arc::new(SessionDoc::from_doc(loro::LoroDoc::new()));
        let incomplete_sink = EngineChatSink::new(&incomplete, store.clone(), "incomplete");
        assert!(incomplete_sink.apply_checkpoint(&row, 1).is_err());
        assert!(
            store
                .load_snapshot_with_cursor("incomplete")
                .unwrap()
                .is_none()
        );
    }
}

pub(crate) fn select_uploadable_prefix_in_store(
    store: &DocsStore,
    chat_id: &str,
) -> Result<(Vec<(String, Vec<u8>)>, bool), String> {
    let pending = store
        .pending_uploadable_chat_updates(chat_id)
        .map_err(|e| e.to_string())?;
    let mut updates = Vec::new();
    let mut promoted_oversized = false;
    for (id, bytes) in pending {
        if bytes.len() > zeron_sync::chat_client::MAX_PUSH_BYTES {
            store
                .reject_chat_update(chat_id, &id)
                .map_err(|e| e.to_string())?;
            promoted_oversized = true;
            break;
        }
        updates.push((id, bytes));
    }
    Ok((updates, promoted_oversized))
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum CappedExport {
    Chunks(Vec<Vec<u8>>),
    NeedsCheckpoint { blob: Vec<u8> },
}

fn split_peer_span(
    doc: &loro::LoroDoc,
    peer: u64,
    start: i32,
    end: i32,
    out: &mut Vec<Vec<u8>>,
) -> Result<bool, String> {
    let bytes = doc
        .export(loro::ExportMode::updates_in_range(vec![loro::IdSpan::new(
            peer, start, end,
        )]))
        .map_err(|e| e.to_string())?;
    if bytes.len() <= zeron_sync::chat_client::MAX_PUSH_BYTES {
        out.push(bytes);
        return Ok(true);
    }
    if end - start <= 1 {
        return Ok(false);
    }
    let middle = start + (end - start) / 2;
    if !split_peer_span(doc, peer, start, middle, out)? {
        return Ok(false);
    }
    split_peer_span(doc, peer, middle, end, out)
}

fn split_causal_spans(
    doc: &loro::LoroDoc,
    spans: &[loro::IdSpan],
    out: &mut Vec<Vec<u8>>,
) -> Result<bool, String> {
    if spans.is_empty() {
        return Ok(true);
    }
    let bytes = doc
        .export(loro::ExportMode::updates_in_range(spans.to_vec()))
        .map_err(|e| e.to_string())?;
    if bytes.len() <= zeron_sync::chat_client::MAX_PUSH_BYTES {
        out.push(bytes);
        return Ok(true);
    }
    if spans.len() == 1 {
        let span = spans[0];
        return split_peer_span(doc, span.peer, span.counter.start, span.counter.end, out);
    }
    let middle = spans.len() / 2;
    if !split_causal_spans(doc, &spans[..middle], out)? {
        return Ok(false);
    }
    split_causal_spans(doc, &spans[middle..], out)
}

pub(crate) fn export_updates_capped(
    doc: &loro::LoroDoc,
    since: &loro::VersionVector,
) -> Result<CappedExport, String> {
    let vv = doc.oplog_vv();
    if since.includes_vv(&vv) {
        return Ok(CappedExport::Chunks(Vec::new()));
    }
    let whole = doc
        .export(loro::ExportMode::updates(since))
        .map_err(|e| e.to_string())?;
    if whole.len() <= zeron_sync::chat_client::MAX_PUSH_BYTES {
        return Ok(CappedExport::Chunks(vec![whole]));
    }
    let mut causal = Vec::new();
    let frontiers: Vec<loro::ID> = doc.oplog_frontiers().iter().collect();
    let travelled = doc.travel_change_ancestors(&frontiers, &mut |change| {
        let peer = change.id.peer;
        let floor = since.get(&peer).copied().unwrap_or(0);
        let change_start = change.id.counter;
        let change_end = change_start.saturating_add(change.len as i32);
        if change_end > floor {
            causal.push(loro::IdSpan::new(peer, change_start.max(floor), change_end));
        }
        std::ops::ControlFlow::Continue(())
    });
    if travelled.is_ok() && !causal.is_empty() {
        causal.reverse();
        let mut out = Vec::new();
        if split_causal_spans(doc, &causal, &mut out)? {
            return Ok(CappedExport::Chunks(out));
        }
        return Ok(CappedExport::NeedsCheckpoint { blob: whole });
    }
    let mut out = Vec::new();
    let mut peers: Vec<_> = vv.iter().collect();
    peers.sort_by_key(|(peer, _)| **peer);
    for (&peer, &end) in peers {
        let start = since.get(&peer).copied().unwrap_or(0);
        if end > start && !split_peer_span(doc, peer, start, end, &mut out)? {
            return Ok(CappedExport::NeedsCheckpoint { blob: whole });
        }
    }
    Ok(CappedExport::Chunks(out))
}

pub(crate) fn publication_updates(doc: &loro::LoroDoc) -> Result<CappedExport, String> {
    export_updates_capped(doc, &loro::VersionVector::default())
}

pub(crate) struct OwnOpsOrder {
    peer: loro::PeerID,
    next: loro::Counter,
}

impl OwnOpsOrder {
    pub(crate) fn new(doc: &loro::LoroDoc) -> Self {
        let peer = doc.peer_id();
        Self {
            peer,
            next: doc.oplog_vv().get(&peer).copied().unwrap_or(0),
        }
    }

    pub(crate) fn order(&mut self, doc: &loro::LoroDoc, bytes: &[u8]) -> CappedExport {
        let fallback = || {
            if bytes.len() > zeron_sync::chat_client::MAX_PUSH_BYTES {
                CappedExport::NeedsCheckpoint {
                    blob: bytes.to_vec(),
                }
            } else {
                CappedExport::Chunks(vec![bytes.to_vec()])
            }
        };
        let Ok(meta) = loro::LoroDoc::decode_import_blob_meta(bytes, false) else {
            return fallback();
        };
        let mut own = meta.partial_end_vv.iter();
        let (Some((&peer, &end)), None) = (own.next(), own.next()) else {
            return fallback();
        };
        let start = meta.partial_start_vv.get(&peer).copied().unwrap_or(0);
        if peer != self.peer {
            self.peer = peer;
            self.next = start;
        }
        if end <= self.next {
            return CappedExport::Chunks(Vec::new());
        }
        let from = self.next;
        self.next = end;
        if start != from || bytes.len() > zeron_sync::chat_client::MAX_PUSH_BYTES {
            let mut out = Vec::new();
            match split_peer_span(doc, peer, from, end, &mut out) {
                Ok(true) => CappedExport::Chunks(out),
                Ok(false) => {
                    let blob = doc
                        .export(loro::ExportMode::updates_in_range(vec![loro::IdSpan::new(
                            peer, from, end,
                        )]))
                        .unwrap_or_else(|_| bytes.to_vec());
                    CappedExport::NeedsCheckpoint { blob }
                }
                Err(err) => {
                    tracing::warn!(%err, "chat2: couldn't reorder or split a local update; routing as fallback");
                    fallback()
                }
            }
        } else {
            CappedExport::Chunks(vec![bytes.to_vec()])
        }
    }
}

#[cfg(test)]
mod own_ops_order_tests {
    use super::{CappedExport, OwnOpsOrder};
    use std::sync::{Arc, Mutex};

    fn expect_chunks(exported: CappedExport) -> Vec<Vec<u8>> {
        match exported {
            CappedExport::Chunks(chunks) => chunks,
            CappedExport::NeedsCheckpoint { blob } => {
                panic!("expected chunks, got NeedsCheckpoint ({} bytes)", blob.len())
            }
        }
    }

    fn three_commits() -> (loro::LoroDoc, OwnOpsOrder, Vec<Vec<u8>>) {
        let doc = loro::LoroDoc::new();
        let hooks: Arc<Mutex<Vec<Vec<u8>>>> = Arc::default();
        let log = hooks.clone();
        let sub = doc.subscribe_local_update(Box::new(move |bytes| {
            log.lock().unwrap().push(bytes.clone());
            true
        }));
        let order = OwnOpsOrder::new(&doc);
        for text in ["first entry", "a steered message", "its reply"] {
            doc.get_list("messages").push(text).unwrap();
            doc.commit();
        }
        drop(sub);
        let hooks = hooks.lock().unwrap().clone();
        assert_eq!(hooks.len(), 3);
        (doc, order, hooks)
    }

    #[test]
    fn hooks_that_ran_out_of_commit_order_still_publish_in_it() {
        let (doc, mut order, hooks) = three_commits();
        let published: Vec<Vec<u8>> = [2, 0, 1]
            .into_iter()
            .flat_map(|i| expect_chunks(order.order(&doc, &hooks[i])))
            .collect();
        assert_eq!(
            published.len(),
            1,
            "the early hook carries the missing range"
        );
        let reader = loro::LoroDoc::new();
        for batch in &published {
            assert!(
                reader.import(batch).unwrap().pending.is_none(),
                "a reader parked a batch"
            );
        }
        assert_eq!(reader.oplog_vv(), doc.oplog_vv());
    }

    #[test]
    fn hooks_in_commit_order_publish_their_own_bytes() {
        let (doc, mut order, hooks) = three_commits();
        let published: Vec<Vec<u8>> = hooks
            .iter()
            .flat_map(|h| expect_chunks(order.order(&doc, h)))
            .collect();
        assert_eq!(published, hooks);
    }

    fn incompressible_text(len: usize) -> String {
        let alphabet = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789-_";
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let mut out = String::with_capacity(len);
        for _ in 0..len {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            out.push(alphabet[(seed as usize) % alphabet.len()] as char);
        }
        out
    }

    #[test]
    fn oversized_local_commit_is_split_under_push_cap_and_replays_cleanly() {
        let doc = loro::LoroDoc::new();
        let hooks: Arc<Mutex<Vec<Vec<u8>>>> = Arc::default();
        let log = hooks.clone();
        let sub = doc.subscribe_local_update(Box::new(move |bytes| {
            log.lock().unwrap().push(bytes.clone());
            true
        }));
        let mut order = OwnOpsOrder::new(&doc);
        let payload = incompressible_text(2 * 1024 * 1024);
        doc.get_text("body").insert(0, &payload).unwrap();
        doc.commit();
        drop(sub);
        let raw = hooks.lock().unwrap();
        assert_eq!(raw.len(), 1);
        assert!(raw[0].len() > zeron_sync::chat_client::MAX_PUSH_BYTES);

        let chunks = expect_chunks(order.order(&doc, &raw[0]));
        assert!(chunks.len() >= 2, "oversized commit must split into multiple rows");
        let reader = loro::LoroDoc::new();
        for chunk in &chunks {
            assert!(
                chunk.len() <= zeron_sync::chat_client::MAX_PUSH_BYTES,
                "chunk {} exceeded row cap",
                chunk.len()
            );
            assert!(reader.import(chunk).unwrap().pending.is_none());
        }
        assert_eq!(reader.get_text("body").to_string(), payload);
    }

    #[test]
    fn export_updates_capped_splits_interleaved_peers_in_causal_order() {
        let peer_a = loro::LoroDoc::new();
        peer_a.set_peer_id(1).unwrap();
        let peer_b = loro::LoroDoc::new();
        peer_b.set_peer_id(2).unwrap();

        let part1 = incompressible_text(700 * 1024);
        peer_a.get_text("t").insert(0, &part1).unwrap();
        peer_a.commit();
        peer_b
            .import(&peer_a.export(loro::ExportMode::all_updates()).unwrap())
            .unwrap();

        let part2 = incompressible_text(700 * 1024);
        peer_b.get_text("t").insert(part1.len(), &part2).unwrap();
        peer_b.commit();
        peer_a
            .import(&peer_b.export(loro::ExportMode::all_updates()).unwrap())
            .unwrap();

        let part3 = incompressible_text(700 * 1024);
        peer_a
            .get_text("t")
            .insert(part1.len() + part2.len(), &part3)
            .unwrap();
        peer_a.commit();

        let chunks = expect_chunks(
            super::export_updates_capped(&peer_a, &loro::VersionVector::default()).unwrap(),
        );
        assert!(chunks.len() >= 2);
        let reader = loro::LoroDoc::new();
        for chunk in &chunks {
            assert!(chunk.len() <= zeron_sync::chat_client::MAX_PUSH_BYTES);
            assert!(
                reader.import(chunk).unwrap().pending.is_none(),
                "causal split must never park on a missing dependency"
            );
        }
        assert_eq!(
            reader.get_text("t").to_string(),
            format!("{part1}{part2}{part3}")
        );
    }

    #[test]
    fn indivisible_oversized_scalar_routes_to_checkpoint_recovery() {
        let doc = loro::LoroDoc::new();
        let hooks: Arc<Mutex<Vec<Vec<u8>>>> = Arc::default();
        let log = hooks.clone();
        let sub = doc.subscribe_local_update(Box::new(move |bytes| {
            log.lock().unwrap().push(bytes.clone());
            true
        }));
        let mut order = OwnOpsOrder::new(&doc);
        let payload = incompressible_text(2 * 1024 * 1024);
        doc.get_map("large").insert("value", payload).unwrap();
        doc.commit();
        drop(sub);

        let raw = hooks.lock().unwrap();
        assert_eq!(raw.len(), 1);
        assert!(raw[0].len() > zeron_sync::chat_client::MAX_PUSH_BYTES);

        let ordered = order.order(&doc, &raw[0]);
        let CappedExport::NeedsCheckpoint { blob } = ordered else {
            panic!("indivisible oversized scalar must request checkpoint recovery");
        };
        let meta = loro::LoroDoc::decode_import_blob_meta(&blob, true).unwrap();
        assert_eq!(meta.partial_end_vv, doc.oplog_vv());

        doc.get_text("after").insert(0, "dependent follow-up").unwrap();
        doc.commit();
        let exported =
            super::export_updates_capped(&doc, &loro::VersionVector::default()).unwrap();
        let CappedExport::NeedsCheckpoint { blob } = exported else {
            panic!("export containing indivisible oversized op must not emit partial chunks");
        };
        let meta = loro::LoroDoc::decode_import_blob_meta(&blob, true).unwrap();
        assert_eq!(meta.partial_end_vv, doc.oplog_vv());
    }
}

#[cfg(test)]
mod open_with_deltas_tests {
    use super::*;
    use crate::doc_host::{DocHost, DocHostConfig};
    use zeron_proto::HarnessId;

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn opening_a_chat_after_a_lost_delta_row() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(DocsStore::open(dir.path()).unwrap());
        let doc = SessionDoc::init("lost").unwrap();
        let raw = doc.doc();
        raw.set_peer_id(1).unwrap();
        raw.get_text("t").insert(0, "base").unwrap();
        raw.commit();
        let base = store
            .save_base_snapshot("lost", &doc.export_snapshot().unwrap(), 10, CHAT2_DOC_EPOCH)
            .unwrap();
        let vv = raw.oplog_vv();
        raw.get_text("t").insert(4, " one").unwrap();
        raw.commit();
        let one = raw.export(loro::ExportMode::updates(&vv)).unwrap();
        let after_one = raw.oplog_vv();
        let concurrent = |peer: u64, key: &str| {
            let fork = loro::LoroDoc::new();
            fork.import(&raw.export(loro::ExportMode::Snapshot).unwrap()).unwrap();
            fork.set_peer_id(peer).unwrap();
            fork.get_map("peers").insert(key, "op").unwrap();
            fork.commit();
            fork.export(loro::ExportMode::updates(&after_one)).unwrap()
        };
        let (p, q) = (concurrent(2, "p"), concurrent(3, "q"));
        assert!(store.append_snapshot_delta("lost", base, &one, 11).unwrap());
        assert!(store.append_snapshot_delta("lost", base, &p, 12).unwrap());
        assert!(store.append_snapshot_delta("lost", base, &q, 13).unwrap());
        drop(store);
        {
            let db = rusqlite::Connection::open(dir.path().join("docs.sqlite3")).unwrap();
            db.execute("DELETE FROM snapshot_deltas WHERE cursor = 12", []).unwrap();
        }

        let store = Arc::new(DocsStore::open(dir.path()).unwrap());
        let host = DocHost::new(
            store.clone(),
            DocHostConfig { device_id: "host".into(), default_harness: HarnessId::Mock, edge: None },
        );
        let handle = host.open_local("lost").unwrap();
        let persistence = handle.persistence.clone().expect("chat2 persister");
        assert_eq!(persistence.cursor(), 11, "the cursor passed the lost row");
        let peers = handle.doc().doc().get_map("peers");
        assert!(peers.get("q").is_some(), "Q's ops didn't come back from the parked inbox");
        assert!(peers.get("p").is_none());
        assert!(store.pending_chat_inbox(&parked_inbox("lost")).unwrap().0.is_empty(), "nothing waits, so it retires");
        {
            let on_disk = DocsStore::open(dir.path()).unwrap();
            let (bytes, _, _) = on_disk.load_snapshot_with_cursor("lost").unwrap().unwrap();
            let reloaded = loro::LoroDoc::new();
            reloaded.import(&bytes).unwrap();
            assert!(
                reloaded.get_map("peers").get("q").is_some(),
                "the parked ops were retired before any save held them"
            );
        }

        let merges = store.delta_merges();
        let sink = EngineChatSink::for_handle(&handle.doc_arc(), store.clone(), "lost", Arc::downgrade(&handle));
        assert_eq!(store.delta_merges(), merges, "the sink merged the doc again");
        assert!(Arc::ptr_eq(&sink.persistence, &persistence));
        drop(sink);
        drop(persistence);
        drop(handle);
        host.shutdown_workers().await;
    }

    #[test]
    fn pending_updates_skips_already_rejected_oversized_rows_without_rewriting() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(DocsStore::open(dir.path()).unwrap());
        let doc = Arc::new(SessionDoc::init("chat").unwrap());
        let sink = EngineChatSink::new(&doc, store.clone(), "chat");
        let oversized = vec![0xAB; zeron_sync::chat_client::MAX_PUSH_BYTES + 128];

        store
            .enqueue_chat_update("chat", "ordinary-before", b"before")
            .unwrap();
        store
            .enqueue_rejected_chat_update("chat", "already-rejected", &oversized)
            .unwrap();
        store
            .enqueue_chat_update("chat", "ordinary-after", b"after")
            .unwrap();

        let db = rusqlite::Connection::open(dir.path().join("docs.sqlite3")).unwrap();
        db.execute_batch(
            "CREATE TRIGGER forbid_outbox_update BEFORE UPDATE ON chat_outbox \
             BEGIN SELECT RAISE(FAIL,'must not rewrite already rejected row'); END;",
        )
        .unwrap();

        let updates = sink.pending_updates().unwrap();
        assert_eq!(
            updates,
            vec![("ordinary-before".to_string(), b"before".to_vec())]
        );

        store
            .acknowledge_chat_update("chat", "already-rejected")
            .unwrap();
        let unblocked = sink.pending_updates().unwrap();
        assert_eq!(
            unblocked,
            vec![
                ("ordinary-before".to_string(), b"before".to_vec()),
                ("ordinary-after".to_string(), b"after".to_vec()),
            ]
        );

        db.execute_batch("DROP TRIGGER forbid_outbox_update;").unwrap();
        store
            .enqueue_chat_update("chat", "legacy-oversized", &oversized)
            .unwrap();
        store
            .enqueue_chat_update("chat", "after-legacy", b"dependent")
            .unwrap();

        let updates = sink.pending_updates().unwrap();
        assert_eq!(
            updates,
            vec![
                ("ordinary-before".to_string(), b"before".to_vec()),
                ("ordinary-after".to_string(), b"after".to_vec()),
            ]
        );
        let rejected: Vec<String> = store
            .rejected_chat_updates("chat")
            .unwrap()
            .into_iter()
            .map(|(id, _)| id)
            .collect();
        assert_eq!(rejected, vec!["legacy-oversized"]);
    }
}
