use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use futures::future::BoxFuture;
use loro::VersionVector;
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;
use zeron_doc::SessionDoc;
use zeron_proto::relay_gen::RELAY_ROOM_GEN;
use zeron_sync::chat_client::{ChatTransport, EnqueueReplayResult, RowImportOutcome};
use zeron_sync::chat_relay::{RelayHandle, RelayImport, RelayPolicy};
use zeron_sync::{
    ChatClient, ChatDocSink, ChatEvent, CheckpointFetcher, DocsStore, SyncError, UrlProvider,
};

use super::urls::PullReader;
use super::{Bearer, JOIN_RETRY_BASE, JOIN_RETRY_CAP, urls};
use crate::lock;

pub(crate) const CHAT2_DOC_EPOCH: u32 = 2;
const SAVE_INTERVAL: Duration = Duration::from_secs(1);

pub(crate) struct LocalDoc {
    pub doc: SessionDoc,
    pub cursor: u64,
    pub had_content: bool,
    pub journaled: i64,
}

pub(crate) fn parked_inbox(chat_id: &str) -> String {
    format!("{chat_id}#parked")
}

pub(crate) fn load_local(store: &DocsStore, chat_id: &str) -> LocalDoc {
    let raw = loro::LoroDoc::new();
    let mut cursor = 0;
    let mut had_content = false;
    match store.load_snapshot_with_cursor(chat_id) {
        Ok(Some((bytes, stored_cursor, epoch))) if epoch >= CHAT2_DOC_EPOCH => {
            match raw.import(&bytes) {
                Ok(_) => {
                    had_content = true;
                    if store.snapshot_cursor_verified(chat_id).unwrap_or(false) {
                        cursor = stored_cursor;
                    }
                }
                Err(err) => {
                    tracing::warn!(chat = %chat_id, error = %err, "chat snapshot unreadable; starting fresh")
                }
            }
        }
        Ok(_) => {}
        Err(err) => tracing::warn!(chat = %chat_id, error = %err, "chat snapshot load failed"),
    }
    if let Ok(pending) = store.pending_chat_updates(chat_id) {
        for (_, bytes) in pending {
            if raw.import(&bytes).is_ok() {
                had_content = true;
            }
        }
    }
    let mut journaled = 0;
    match store.pending_chat_inbox(chat_id) {
        Ok((received, newest)) => {
            journaled = newest;
            for bytes in received {
                match raw.import(&bytes) {
                    Ok(_) => had_content = true,
                    Err(err) => {
                        tracing::warn!(chat = %chat_id, error = %err, "couldn't replay a kept relay update")
                    }
                }
            }
        }
        Err(err) => tracing::warn!(chat = %chat_id, error = %err, "relay journal load failed"),
    }
    let parked_key = parked_inbox(chat_id);
    if let Ok((parked, newest)) = store.pending_chat_inbox(&parked_key)
        && !parked.is_empty()
    {
        let mut waiting = false;
        for bytes in &parked {
            match raw.import(bytes) {
                Ok(status) => waiting |= status.pending.is_some(),
                Err(err) => tracing::warn!(chat = %chat_id, error = %err, "couldn't replay a parked relay update"),
            }
        }
        if !waiting {
            let _ = store.retire_chat_inbox(&parked_key, newest);
        }
    }
    LocalDoc {
        doc: SessionDoc::from_doc(raw),
        cursor,
        had_content,
        journaled,
    }
}

pub(crate) struct Persister {
    doc: Weak<SessionDoc>,
    store: Arc<DocsStore>,
    chat_id: String,
    cursor: AtomicU64,
    generation: AtomicU64,
    saved: AtomicU64,
    urgent: AtomicBool,
    write: Mutex<()>,
    wake: Arc<Notify>,
    journaled: AtomicI64,
    retired: AtomicI64,
}

impl Persister {
    pub(crate) fn new(
        doc: &Arc<SessionDoc>,
        store: Arc<DocsStore>,
        chat_id: &str,
        cursor: u64,
    ) -> Arc<Self> {
        Arc::new(Self {
            doc: Arc::downgrade(doc),
            store,
            chat_id: chat_id.to_owned(),
            cursor: AtomicU64::new(cursor),
            generation: AtomicU64::new(0),
            saved: AtomicU64::new(0),
            urgent: AtomicBool::new(false),
            write: Mutex::new(()),
            wake: Arc::new(Notify::new()),
            journaled: AtomicI64::new(0),
            retired: AtomicI64::new(0),
        })
    }

    pub(crate) fn note_journaled(&self, ordinal: i64) {
        self.journaled.fetch_max(ordinal, Ordering::AcqRel);
    }

    pub(crate) fn start(self: &Arc<Self>, cancel: CancellationToken) {
        let weak = Arc::downgrade(self);
        let wake = self.wake.clone();
        crate::runtime::shared().spawn(async move {
            loop {
                let notified = wake.notified();
                tokio::select! {
                    _ = cancel.cancelled() => {
                        if let Some(this) = weak.upgrade() {
                            let _ = tokio::task::spawn_blocking(move || this.flush()).await;
                        }
                        return;
                    }
                    _ = notified => {}
                }
                let Some(this) = weak.upgrade() else { return };
                if !this.urgent.swap(false, Ordering::AcqRel) {
                    drop(this);
                    tokio::time::sleep(SAVE_INTERVAL).await;
                    let Some(again) = weak.upgrade() else { return };
                    let _ = tokio::task::spawn_blocking(move || again.flush()).await;
                } else {
                    let _ = tokio::task::spawn_blocking(move || this.flush()).await;
                }
            }
        });
    }

    pub(crate) fn cursor(&self) -> u64 {
        self.cursor.load(Ordering::Acquire)
    }

    pub(crate) fn applied(&self, cursor: u64, urgent: bool) {
        self.cursor.fetch_max(cursor, Ordering::AcqRel);
        self.dirty(urgent);
    }

    pub(crate) fn reset_cursor(&self, cursor: u64) {
        self.cursor.store(cursor, Ordering::Release);
        self.dirty(true);
    }

    pub(crate) fn dirty(&self, urgent: bool) {
        self.generation.fetch_add(1, Ordering::AcqRel);
        if urgent {
            self.urgent.store(true, Ordering::Release);
        }
        self.wake.notify_one();
    }

    pub(crate) fn flush(&self) {
        let _serial = lock(&self.write);
        let generation = self.generation.load(Ordering::Acquire);
        if generation == self.saved.load(Ordering::Acquire) {
            return;
        }
        let Some(doc) = self.doc.upgrade() else {
            return;
        };
        let cursor = self.cursor();
        let journaled = self.journaled.load(Ordering::Acquire);
        let bytes = match doc.export_snapshot() {
            Ok(bytes) => bytes,
            Err(err) => {
                tracing::warn!(chat = %self.chat_id, error = %err, "chat snapshot export failed");
                return;
            }
        };
        match self.store.save_verified_snapshot_with_cursor(
            &self.chat_id,
            &bytes,
            cursor,
            CHAT2_DOC_EPOCH,
        ) {
            Ok(()) => {
                self.saved.store(generation, Ordering::Release);
                if journaled > self.retired.load(Ordering::Acquire) {
                    match self.store.retire_chat_inbox(&self.chat_id, journaled) {
                        Ok(()) => self.retired.store(journaled, Ordering::Release),
                        Err(err) => {
                            tracing::warn!(chat = %self.chat_id, error = %err, "relay journal retirement failed")
                        }
                    }
                }
            }
            Err(err) => {
                tracing::warn!(chat = %self.chat_id, error = %err, "chat snapshot save failed")
            }
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct RelayRoute {
    pub generation: u32,
    pub host: String,
    pub host_reads_queue: bool,
    pub on_screen: bool,
    pub host_online: bool,
}

const DEFER_PATIENCE: Duration = Duration::from_secs(8);

struct ViewerPending {
    batch_id: String,
    bytes: Vec<u8>,
    needs_checkpoint: bool,
}

struct BarrierState {
    blocked: AtomicBool,
    pending: Mutex<Vec<ViewerPending>>,
}

impl BarrierState {
    fn new(blocked: bool) -> Self {
        Self {
            blocked: AtomicBool::new(blocked),
            pending: Mutex::new(Vec::new()),
        }
    }
}

fn flush_pending_to_store_locked(
    store: &DocsStore,
    chat_id: &str,
    barrier: &BarrierState,
    pending: &mut Vec<ViewerPending>,
) -> Result<bool, ()> {
    if pending.is_empty() {
        return Ok(false);
    }
    let entries: Vec<(&str, &[u8], bool)> = pending
        .iter()
        .map(|entry| {
            (
                entry.batch_id.as_str(),
                entry.bytes.as_slice(),
                entry.needs_checkpoint,
            )
        })
        .collect();
    if store.enqueue_chat_outbox_entries(chat_id, &entries).is_err() {
        return Err(());
    }
    if pending.iter().any(|entry| entry.needs_checkpoint) {
        barrier.blocked.store(true, Ordering::Release);
    }
    pending.clear();
    Ok(true)
}

pub(crate) struct ViewerSink {
    pub(crate) doc: Weak<SessionDoc>,
    pub(crate) store: Arc<DocsStore>,
    pub(crate) chat_id: String,
    pub(crate) persister: Arc<Persister>,
    pub(crate) on_applied: Arc<dyn Fn() + Send + Sync>,
    pub(crate) relay: bool,
    pub(crate) defer_checkpoint: Arc<AtomicBool>,
    slot: Arc<Mutex<Slot>>,
    barrier: Arc<BarrierState>,
}

impl ViewerSink {
    fn select_uploadable_prefix_locked(
        &self,
        pending_guard: &mut Vec<ViewerPending>,
        flush_allowed: bool,
    ) -> Result<(Vec<(String, Vec<u8>)>, bool), String> {
        if flush_allowed {
            let _ = flush_pending_to_store_locked(
                &self.store,
                &self.chat_id,
                &self.barrier,
                pending_guard,
            );
        }
        let pending = self
            .store
            .pending_uploadable_chat_updates(&self.chat_id)
            .map_err(|e| e.to_string())?;
        let mut updates = Vec::new();
        let mut promoted = false;
        for (id, bytes) in pending {
            if bytes.len() > zeron_sync::chat_client::MAX_PUSH_BYTES {
                self.store
                    .reject_chat_update(&self.chat_id, &id)
                    .map_err(|e| e.to_string())?;
                promoted = true;
                break;
            }
            updates.push((id, bytes));
        }
        let has_durable_rejected = promoted
            || self
                .store
                .has_rejected_chat_updates(&self.chat_id)
                .unwrap_or(true);
        let has_in_memory_checkpoint = pending_guard.iter().any(|entry| entry.needs_checkpoint);
        self.barrier
            .blocked
            .store(has_durable_rejected || has_in_memory_checkpoint, Ordering::Release);
        Ok((updates, has_durable_rejected))
    }

    fn select_uploadable_prefix(&self) -> Result<Vec<(String, Vec<u8>)>, String> {
        let mut pending = lock(&self.barrier.pending);
        Ok(self.select_uploadable_prefix_locked(&mut pending, true)?.0)
    }

    fn release_checkpoint_barrier(&self) {
        let slot = lock(&self.slot);
        self.release_checkpoint_barrier_locked(&slot);
    }

    fn release_checkpoint_barrier_locked(&self, slot: &Slot) {
        if slot.tearing_down {
            return;
        }
        loop {
            let epoch_before = slot.client.as_ref().map(ChatClient::rejection_epoch);
            let mut pending = lock(&self.barrier.pending);
            let client_flushed = slot
                .client
                .as_ref()
                .is_none_or(ChatClient::flush_undurable);
            let (durable_updates, has_durable_rejected) =
                match self.select_uploadable_prefix_locked(&mut pending, client_flushed) {
                    Ok(result) => result,
                    Err(_) => return,
                };
            let Some(client) = &slot.client else {
                return;
            };
            let undurable_prefix_len = if has_durable_rejected {
                0
            } else {
                pending
                    .iter()
                    .take_while(|entry| !entry.needs_checkpoint)
                    .count()
            };
            let undurable_updates: Vec<(String, Vec<u8>)> = pending[..undurable_prefix_len]
                .iter()
                .map(|entry| (entry.batch_id.clone(), entry.bytes.clone()))
                .collect();
            let has_durable = !durable_updates.is_empty();
            match client.enqueue_replay_with_undurable(
                epoch_before.unwrap_or(0),
                durable_updates,
                undurable_updates,
            ) {
                EnqueueReplayResult::Enqueued => {
                    pending.drain(..undurable_prefix_len);
                    return;
                }
                EnqueueReplayResult::Deferred => {
                    if has_durable {
                        self.barrier.blocked.store(true, Ordering::Release);
                    }
                    return;
                }
                EnqueueReplayResult::StaleEpoch => {
                    drop(pending);
                    continue;
                }
            }
        }
    }

    fn retire_covered_rejections(&self, vv: &VersionVector) {
        let slot = lock(&self.slot);
        if slot.tearing_down {
            return;
        }
        let (retired, flushed_any) = {
            let mut pending = lock(&self.barrier.pending);
            let client_flushed = slot
                .client
                .as_ref()
                .is_none_or(ChatClient::flush_undurable);
            let flushed_any = if client_flushed {
                flush_pending_to_store_locked(
                    &self.store,
                    &self.chat_id,
                    &self.barrier,
                    &mut pending,
                )
                .unwrap_or(false)
            } else {
                false
            };
            let mut retired = false;
            let mut idx = 0;
            while idx < pending.len() {
                let covered = pending[idx].needs_checkpoint
                    && loro::LoroDoc::decode_import_blob_meta(&pending[idx].bytes, true)
                        .ok()
                        .is_some_and(|meta| vv.includes_vv(&meta.partial_end_vv));
                if covered {
                    pending.remove(idx);
                    retired = true;
                } else {
                    idx += 1;
                }
            }
            if let Ok(rejected) = self.store.rejected_chat_updates(&self.chat_id) {
                for (batch_id, bytes) in rejected {
                    let covered = loro::LoroDoc::decode_import_blob_meta(&bytes, true)
                        .ok()
                        .is_some_and(|meta| vv.includes_vv(&meta.partial_end_vv));
                    if covered
                        && self
                            .store
                            .acknowledge_chat_update(&self.chat_id, &batch_id)
                            .is_ok()
                    {
                        retired = true;
                    }
                }
            }
            (retired, flushed_any)
        };
        if retired || flushed_any {
            self.release_checkpoint_barrier_locked(&slot);
        }
    }

    fn handle_local_update(
        &self,
        batch_id: String,
        bytes: &[u8],
        shortcut: Option<&(RelayHandle, Arc<AtomicBool>)>,
    ) {
        let mut slot = lock(&self.slot);
        if bytes.len() > zeron_sync::chat_client::MAX_PUSH_BYTES {
            let mut flushed_any = false;
            {
                let mut pending = lock(&self.barrier.pending);
                self.barrier.blocked.store(true, Ordering::Release);
                let client_flushed = !slot.tearing_down
                    && slot
                        .client
                        .as_ref()
                        .is_none_or(ChatClient::flush_undurable);
                let flush_result = if client_flushed {
                    flush_pending_to_store_locked(
                        &self.store,
                        &self.chat_id,
                        &self.barrier,
                        &mut pending,
                    )
                } else {
                    Err(())
                };
                match flush_result {
                    Ok(flushed) => {
                        flushed_any = flushed;
                        if let Err(err) = self
                            .store
                            .enqueue_rejected_chat_update(&self.chat_id, &batch_id, bytes)
                        {
                            tracing::warn!(
                                chat = %self.chat_id,
                                error = %err,
                                "outbox rejection write failed; retaining checkpoint obligation"
                            );
                            pending.push(ViewerPending {
                                batch_id,
                                bytes: bytes.to_vec(),
                                needs_checkpoint: true,
                            });
                        }
                    }
                    Err(()) => {
                        tracing::warn!(
                            chat = %self.chat_id,
                            "outbox rejection write deferred behind pending retry queue"
                        );
                        pending.push(ViewerPending {
                            batch_id,
                            bytes: bytes.to_vec(),
                            needs_checkpoint: true,
                        });
                    }
                }
            }
            if flushed_any && slot.client.is_none() {
                slot.has_unsent_durable = true;
            }
            if flushed_any && slot.client.is_some() {
                self.release_checkpoint_barrier_locked(&slot);
            }
            if let Some((relay, _)) = shortcut {
                relay.local_update(bytes.to_vec(), false);
            }
            self.persister.dirty(false);
            return;
        }

        let mut persisted = false;
        let mut flushed_any = false;
        loop {
            let mut pending = lock(&self.barrier.pending);
            if !persisted {
                let client_flushed = !slot.tearing_down
                    && slot
                        .client
                        .as_ref()
                        .is_none_or(ChatClient::flush_undurable);
                let flush_result = if client_flushed {
                    flush_pending_to_store_locked(
                        &self.store,
                        &self.chat_id,
                        &self.barrier,
                        &mut pending,
                    )
                } else {
                    Err(())
                };
                if let Ok(flushed) = flush_result {
                    flushed_any |= flushed;
                    match self
                        .store
                        .enqueue_chat_update(&self.chat_id, &batch_id, bytes)
                    {
                        Ok(()) => persisted = true,
                        Err(err) => {
                            tracing::warn!(chat = %self.chat_id, error = %err, "outbox enqueue failed");
                        }
                    }
                }
            }
            if flushed_any && slot.client.is_none() {
                slot.has_unsent_durable = true;
            }
            if flushed_any && slot.client.is_some() {
                if !persisted {
                    pending.push(ViewerPending {
                        batch_id,
                        bytes: bytes.to_vec(),
                        needs_checkpoint: false,
                    });
                }
                drop(pending);
                self.release_checkpoint_barrier_locked(&slot);
                break;
            }
            let blocked = self.barrier.blocked.load(Ordering::Acquire);
            if !blocked && !slot.tearing_down && pending.is_empty() {
                match &slot.client {
                    Some(client) if persisted => {
                        let epoch_before = client.rejection_epoch();
                        match client.enqueue_replay_prefix(
                            epoch_before,
                            vec![(batch_id.clone(), bytes.to_vec())],
                        ) {
                            EnqueueReplayResult::Enqueued | EnqueueReplayResult::Deferred => break,
                            EnqueueReplayResult::StaleEpoch => {
                                drop(pending);
                                continue;
                            }
                        }
                    }
                    Some(client) => {
                        let epoch_before = client.rejection_epoch();
                        match client.enqueue_live_undurable(
                            epoch_before,
                            batch_id.clone(),
                            bytes.to_vec(),
                        ) {
                            EnqueueReplayResult::Enqueued => break,
                            EnqueueReplayResult::Deferred => {
                                pending.push(ViewerPending {
                                    batch_id,
                                    bytes: bytes.to_vec(),
                                    needs_checkpoint: false,
                                });
                                break;
                            }
                            EnqueueReplayResult::StaleEpoch => {
                                drop(pending);
                                continue;
                            }
                        }
                    }
                    None => {
                        if persisted {
                            slot.has_unsent_durable = true;
                        } else {
                            pending.push(ViewerPending {
                                batch_id,
                                bytes: bytes.to_vec(),
                                needs_checkpoint: false,
                            });
                        }
                        break;
                    }
                }
            } else {
                if !persisted {
                    pending.push(ViewerPending {
                        batch_id,
                        bytes: bytes.to_vec(),
                        needs_checkpoint: false,
                    });
                } else if slot.client.is_none() {
                    slot.has_unsent_durable = true;
                }
                break;
            }
        }
        if let Some((relay, relayed)) = shortcut
            && relayed.load(Ordering::Acquire)
        {
            relay.local_update(bytes.to_vec(), false);
        }
        self.persister.dirty(false);
    }

    fn has_pending_pushes(&self) -> bool {
        let slot = lock(&self.slot);
        slot.has_unsent_durable
            || self.barrier.blocked.load(Ordering::Acquire)
            || !lock(&self.barrier.pending).is_empty()
            || slot
                .client
                .as_ref()
                .is_some_and(|c| c.stats().pending_pushes > 0)
    }

    fn teardown_flush(&self) {
        let client = {
            let mut slot = lock(&self.slot);
            slot.tearing_down = true;
            slot.client.take()
        };
        let undurable = client
            .as_ref()
            .map(ChatClient::take_undurable_on_teardown)
            .unwrap_or_default();
        let _slot = lock(&self.slot);
        let mut pending = lock(&self.barrier.pending);
        if !undurable.is_empty() {
            let mut combined: Vec<ViewerPending> = undurable
                .into_iter()
                .map(|(batch_id, bytes)| ViewerPending {
                    batch_id,
                    bytes,
                    needs_checkpoint: false,
                })
                .collect();
            combined.append(&mut *pending);
            *pending = combined;
        }
        if let Some(client) = client {
            crate::runtime::shared().spawn(client.shutdown());
        }
        let _ = flush_pending_to_store_locked(
            &self.store,
            &self.chat_id,
            &self.barrier,
            &mut pending,
        );
    }

    fn import(&self, bytes: &[u8], cursor: u64, urgent: bool) -> RowImportOutcome {
        let Some(doc) = self.doc.upgrade() else {
            return RowImportOutcome::Applied;
        };
        match doc.import(bytes) {
            Ok(status) if status.pending.is_some() => RowImportOutcome::PendingDependencies,
            Ok(_) => {
                self.persister.applied(cursor, urgent);
                (self.on_applied)();
                RowImportOutcome::Applied
            }
            Err(err) => {
                tracing::warn!(chat = %self.chat_id, error = %err, "chat row import failed; skipping");
                self.persister.applied(cursor, urgent);
                RowImportOutcome::Applied
            }
        }
    }
}

impl ChatDocSink for ViewerSink {
    fn cursor_is_verified(&self) -> bool {
        self.store
            .snapshot_cursor_verified(&self.chat_id)
            .unwrap_or(false)
    }

    fn reset_cursor(&self, cursor: u64) {
        self.persister.reset_cursor(cursor);
    }

    fn pending_updates(&self) -> Result<Vec<(String, Vec<u8>)>, String> {
        self.select_uploadable_prefix()
    }

    fn persist_update(&self, batch_id: &str, bytes: &[u8]) -> Result<(), String> {
        self.store
            .enqueue_chat_update(&self.chat_id, batch_id, bytes)
            .map_err(|e| e.to_string())
    }

    fn acknowledge_update(&self, batch_id: &str) -> Result<(), String> {
        let persister = self.persister.clone();
        let store = self.store.clone();
        let chat_id = self.chat_id.clone();
        let batch_id = batch_id.to_owned();
        crate::runtime::shared().spawn_blocking(move || {
            persister.flush();
            if let Err(err) = store.acknowledge_chat_update(&chat_id, &batch_id) {
                tracing::warn!(chat = %chat_id, error = %err, "outbox retirement failed");
            }
        });
        Ok(())
    }

    fn reject_update(&self, batch_id: &str) -> Result<(), String> {
        let _pending = lock(&self.barrier.pending);
        self.store
            .reject_chat_update(&self.chat_id, batch_id)
            .map_err(|e| e.to_string())?;
        self.barrier.blocked.store(true, Ordering::Release);
        Ok(())
    }

    fn park_undurable_updates(&self, updates: Vec<(String, Vec<u8>)>) {
        if updates.is_empty() {
            return;
        }
        let mut pending = lock(&self.barrier.pending);
        let mut parked: Vec<ViewerPending> = updates
            .into_iter()
            .map(|(batch_id, bytes)| ViewerPending {
                batch_id,
                bytes,
                needs_checkpoint: false,
            })
            .collect();
        parked.append(&mut *pending);
        *pending = parked;
        self.barrier.blocked.store(true, Ordering::Release);
    }

    fn resume_after_rejection(&self) {
        self.release_checkpoint_barrier();
    }

    fn apply_row(&self, bytes: &[u8], cursor: u64) -> RowImportOutcome {
        self.import(bytes, cursor, false)
    }

    fn apply_checkpoint(&self, bytes: &[u8], cursor: u64) -> Result<(), String> {
        match self.import(bytes, cursor, true) {
            RowImportOutcome::Applied => {
                if self.barrier.blocked.load(Ordering::Acquire)
                    && let Ok(meta) = loro::LoroDoc::decode_import_blob_meta(bytes, true)
                {
                    self.retire_covered_rejections(&meta.partial_end_vv);
                }
                Ok(())
            }
            RowImportOutcome::PendingDependencies => {
                Err("checkpoint is missing causal dependencies".into())
            }
        }
    }

    fn contains_frontier(&self, frontier: &[u8]) -> bool {
        let Some(doc) = self.doc.upgrade() else {
            return false;
        };
        match VersionVector::decode(frontier) {
            Ok(vv) if !vv.is_empty() => doc.doc().oplog_vv().includes_vv(&vv),
            _ => false,
        }
    }

    fn observe_checkpoint_frontier(&self, frontier: &[u8]) {
        if !self.barrier.blocked.load(Ordering::Acquire) || frontier.is_empty() {
            return;
        }
        let Ok(vv) = VersionVector::decode(frontier) else {
            return;
        };
        if vv.is_empty() {
            return;
        }
        self.retire_covered_rejections(&vv);
    }

    fn advance_cursor(&self, cursor: u64) {
        self.persister.applied(cursor, true);
    }

    fn relay_version(&self) -> Option<Vec<u8>> {
        if !self.relay {
            return None;
        }
        Some(self.doc.upgrade()?.doc().oplog_vv().encode())
    }

    fn relay_lacks(&self, version: &[u8]) -> bool {
        let (Some(doc), Ok(vv)) = (self.doc.upgrade(), VersionVector::decode(version)) else {
            return false;
        };
        !doc.doc().oplog_vv().includes_vv(&vv)
    }

    fn relay_behind(&self, version: &[u8]) -> bool {
        let (Some(doc), Ok(vv)) = (self.doc.upgrade(), VersionVector::decode(version)) else {
            return false;
        };
        !vv.includes_vv(&doc.doc().oplog_vv())
    }

    fn relay_export(&self, since: &[u8]) -> Option<Vec<u8>> {
        let doc = self.doc.upgrade()?;
        let vv = VersionVector::decode(since).ok()?;
        if vv.includes_vv(&doc.doc().oplog_vv()) {
            return Some(Vec::new());
        }
        doc.export(loro::ExportMode::updates(&vv)).ok()
    }

    fn relay_import(&self, bytes: &[u8], history: bool) -> RelayImport {
        let Some(doc) = self.doc.upgrade() else {
            return RelayImport::Unreadable;
        };
        let before = doc.doc().oplog_vv();
        let status = match doc.import(bytes) {
            Ok(status) => status,
            Err(err) => {
                tracing::warn!(chat = %self.chat_id, error = %err, "relay import failed");
                return RelayImport::Unreadable;
            }
        };
        if status.pending.is_some() {
            if let Err(err) = self.store.journal_chat_inbox(&parked_inbox(&self.chat_id), bytes) {
                tracing::warn!(chat = %self.chat_id, error = %err, "parked relay journal write failed")
            }
        } else if doc.doc().oplog_vv() != before {
            match self.store.journal_chat_inbox(&self.chat_id, bytes) {
                Ok(ordinal) => self.persister.note_journaled(ordinal),
                Err(err) => {
                    tracing::warn!(chat = %self.chat_id, error = %err, "relay journal write failed")
                }
            }
        }
        if doc.doc().oplog_vv() != before {
            self.persister.dirty(history);
            (self.on_applied)();
        }
        if status.pending.is_some() {
            RelayImport::Parked
        } else {
            RelayImport::Applied
        }
    }

    fn relay_durable(&self) -> bool {
        true
    }

    fn relay_defer_checkpoint(&self) -> bool {
        self.defer_checkpoint.load(Ordering::Acquire)
            && self.doc.upgrade().is_some_and(|doc| !doc.doc().oplog_vv().is_empty())
    }
}

pub(crate) struct ChatUrl {
    pub(crate) bearer: Bearer,
    pub(crate) edge: String,
    pub(crate) chat_id: String,
    pub(crate) device_id: String,
    pub(crate) host: Arc<Mutex<String>>,
}

impl UrlProvider for ChatUrl {
    fn url(&self) -> BoxFuture<'static, Result<String, SyncError>> {
        let bearer = self.bearer.clone();
        let host = lock(&self.host).clone();
        let (edge, chat, device) = (
            self.edge.clone(),
            self.chat_id.clone(),
            self.device_id.clone(),
        );
        Box::pin(async move {
            let token = bearer.get().await?;
            Ok(format!(
                "{}&hostDevice={}",
                urls::chat_ws(&edge, &chat, &token, &device),
                urls::encode(&host)
            ))
        })
    }
}

pub(crate) struct ChatHttp {
    pub(crate) bearer: Bearer,
    pub(crate) edge: String,
    pub(crate) chat_id: String,
    pub(crate) device_id: String,
    pub(crate) host: Arc<Mutex<String>>,
    pub(crate) relay: bool,
}

fn http_err(err: reqwest::Error) -> SyncError {
    SyncError::WebSocket(err.to_string())
}

impl CheckpointFetcher for ChatHttp {
    fn fetch(&self) -> BoxFuture<'static, Result<Vec<u8>, SyncError>> {
        let bearer = self.bearer.clone();
        let url = urls::chat_checkpoint(&self.edge, &self.chat_id);
        Box::pin(async move {
            let mut got: Vec<u8> = Vec::new();
            let mut seen_seq: Option<String> = None;
            let mut last_failure = None;
            for _attempt in 0..4 {
                let _permit = zeron_sync::budget::shared()
                    .http(zeron_sync::budget::Priority::Interactive)
                    .await?;
                let token = bearer.get().await?;
                let mut request = crate::auth::http()
                    .get(&url)
                    .bearer_auth(&token)
                    .timeout(Duration::from_secs(300));
                if !got.is_empty() {
                    request = request.header("range", format!("bytes={}-", got.len()));
                }
                let response = match request.send().await {
                    Ok(response) => response,
                    Err(err) => {
                        last_failure = Some(err.to_string());
                        continue;
                    }
                };
                let seq = response
                    .headers()
                    .get("x-chat2-checkpoint-seq")
                    .and_then(|v| v.to_str().ok())
                    .map(str::to_owned);
                if seq.is_some() && seen_seq.is_some() && seq != seen_seq {
                    got.clear();
                    seen_seq = seq;
                    continue;
                }
                if seq.is_some() {
                    seen_seq = seq;
                }
                match response.status().as_u16() {
                    200 => got.clear(),
                    206 => {}
                    404 => return Err(SyncError::Protocol("no checkpoint".into())),
                    code => return Err(SyncError::Protocol(format!("checkpoint HTTP {code}"))),
                }
                let mut response = response;
                loop {
                    match response.chunk().await {
                        Ok(Some(chunk)) => got.extend_from_slice(&chunk),
                        Ok(None) => return Ok(got),
                        Err(err) => {
                            last_failure = Some(err.to_string());
                            break;
                        }
                    }
                }
            }
            Err(SyncError::Protocol(format!(
                "checkpoint fetch exhausted resume attempts: {}",
                last_failure.unwrap_or_default()
            )))
        })
    }
}

impl ChatHttp {
    fn pull(&self, after: u64, reader: PullReader) -> BoxFuture<'static, Result<Vec<u8>, SyncError>> {
        let bearer = self.bearer.clone();
        let url = urls::chat_rows(&self.edge, &self.chat_id, after, &self.device_id, reader);
        Box::pin(async move {
            let _permit = zeron_sync::budget::shared()
                .http(zeron_sync::budget::Priority::Interactive)
                .await?;
            let token = bearer.get().await?;
            let response = crate::auth::http()
                .get(url)
                .bearer_auth(token)
                .timeout(Duration::from_secs(120))
                .send()
                .await
                .map_err(http_err)?;
            if !response.status().is_success() {
                return Err(SyncError::Protocol(format!(
                    "chat pull http {}",
                    response.status()
                )));
            }
            Ok(response.bytes().await.map_err(http_err)?.to_vec())
        })
    }
}

impl ChatTransport for ChatHttp {
    fn fetch_rows(&self, after: u64) -> BoxFuture<'static, Result<Vec<u8>, SyncError>> {
        let reader = if self.relay { PullReader::Relay } else { PullReader::Stored };
        self.pull(after, reader)
    }

    fn fetch_rows_fallback(&self, after: u64) -> BoxFuture<'static, Result<Vec<u8>, SyncError>> {
        let reader = if self.relay { PullReader::Socketless } else { PullReader::Stored };
        self.pull(after, reader)
    }

    fn push(
        &self,
        batch_id: String,
        bytes: Vec<u8>,
    ) -> BoxFuture<'static, Result<String, SyncError>> {
        let bearer = self.bearer.clone();
        let url = format!(
            "{}&hostDevice={}",
            urls::chat_push(&self.edge, &self.chat_id, &batch_id, &self.device_id),
            urls::encode(&lock(&self.host))
        );
        Box::pin(async move {
            let _permit = zeron_sync::budget::shared()
                .http(zeron_sync::budget::Priority::Interactive)
                .await?;
            let token = bearer.get().await?;
            let response = crate::auth::http()
                .post(url)
                .bearer_auth(token)
                .body(bytes)
                .send()
                .await
                .map_err(http_err)?;
            if !response.status().is_success() {
                return Err(SyncError::Protocol(format!(
                    "chat push http {}",
                    response.status()
                )));
            }
            response.text().await.map_err(http_err)
        })
    }
}

#[derive(Default)]
pub(crate) struct RoomStatus {
    pub connected: AtomicBool,
    pub caught_up: AtomicBool,
    pub retry_at_ms: AtomicI64,
    pub last_failure: Mutex<Option<String>>,
}

impl RoomRelay {
    fn apply_route(&self, route: &RelayRoute) {
        if lock(&self.applied).as_ref() == Some(route) {
            return;
        }
        *lock(&self.applied) = Some(route.clone());
        let relayed = route.generation >= RELAY_ROOM_GEN;
        self.relayed.store(relayed, Ordering::Release);
        *lock(&self.host) = route.host.clone();
        self.handle.set_host(Some(route.host.clone()));
        self.handle.set_hello(relayed, false);
        self.handle.set_queue_pushes(relayed && route.host_reads_queue);
        self.defer_checkpoint
            .store(relayed && (!route.on_screen || route.host_online), Ordering::Release);
    }
}

pub(crate) struct Room {
    pub(crate) chat_id: String,
    slot: Arc<Mutex<Slot>>,
    sink: Arc<ViewerSink>,
    pub(crate) status: Arc<RoomStatus>,
    pub(crate) persister: Arc<Persister>,
    cancel: CancellationToken,
    local_updates: Option<loro::Subscription>,
    relay: Option<RoomRelay>,
}

struct RoomRelay {
    handle: RelayHandle,
    host: Arc<Mutex<String>>,
    relayed: Arc<AtomicBool>,
    defer_checkpoint: Arc<AtomicBool>,
    deferred_since: Mutex<Option<std::time::Instant>>,
    applied: Mutex<Option<RelayRoute>>,
}

#[derive(Default)]
struct Slot {
    client: Option<ChatClient>,
    has_unsent_durable: bool,
    tearing_down: bool,
}

pub(crate) struct RoomDeps {
    pub bearer: Bearer,
    pub edge: String,
    pub device_id: String,
    pub store: Arc<DocsStore>,
    pub on_applied: Arc<dyn Fn() + Send + Sync>,
    pub on_status: Arc<dyn Fn() + Send + Sync>,
    pub cancel: CancellationToken,
    pub relay_layer: bool,
    pub route: RelayRoute,
    pub journaled: i64,
    pub path: super::path_gate::PathGate,
}

impl Room {
    pub(crate) fn start(
        doc: &Arc<SessionDoc>,
        chat_id: &str,
        cursor: u64,
        deps: RoomDeps,
    ) -> Arc<Self> {
        let persister = Persister::new(doc, deps.store.clone(), chat_id, cursor);
        let cancel = deps.cancel.child_token();
        persister.start(cancel.clone());
        if deps.journaled > 0 {
            persister.note_journaled(deps.journaled);
            persister.dirty(false);
        }
        let slot = Arc::new(Mutex::new(Slot::default()));
        let barrier = Arc::new(BarrierState::new(
            deps.store
                .has_rejected_chat_updates(chat_id)
                .unwrap_or(false),
        ));
        let sink = Arc::new(ViewerSink {
            doc: Arc::downgrade(doc),
            store: deps.store.clone(),
            chat_id: chat_id.to_owned(),
            persister: persister.clone(),
            on_applied: deps.on_applied.clone(),
            relay: deps.relay_layer,
            defer_checkpoint: Arc::new(AtomicBool::new(false)),
            slot: slot.clone(),
            barrier: barrier.clone(),
        });
        let relay = deps.relay_layer.then(|| {
            let _runtime = crate::runtime::handle().enter();
            let handle = RelayHandle::spawn(&deps.device_id, sink.clone(), RelayPolicy::default());
            handle.set_serve_host_only(true);
            let host = Arc::new(Mutex::new(deps.route.host.clone()));
            RoomRelay {
                handle,
                host,
                relayed: Arc::new(AtomicBool::new(false)),
                defer_checkpoint: sink.defer_checkpoint.clone(),
                deferred_since: Mutex::new(None),
                applied: Mutex::new(None),
            }
        });
        if let Some(relay) = &relay {
            relay.apply_route(&deps.route);
        }
        let host = relay
            .as_ref()
            .map_or_else(|| Arc::new(Mutex::new(deps.route.host.clone())), |r| r.host.clone());

        let publish_sink = sink.clone();
        let shortcut = relay
            .as_ref()
            .map(|r| (r.handle.clone(), r.relayed.clone()));
        let local_updates = doc
            .doc()
            .subscribe_local_update(Box::new(move |bytes: &Vec<u8>| {
                publish_sink.handle_local_update(crate::new_id(), bytes, shortcut.as_ref());
                true
            }));

        let room = Arc::new(Self {
            chat_id: chat_id.to_owned(),
            slot,
            sink: sink.clone(),
            status: Arc::new(RoomStatus::default()),
            persister,
            cancel,
            local_updates: Some(local_updates),
            relay,
        });
        room.spawn_join(sink, host, deps);
        room
    }

    pub(crate) fn set_route(&self, route: &RelayRoute) {
        let Some(relay) = &self.relay else { return };
        relay.apply_route(route);
        let guard = lock(&self.slot);
        let Some(client) = guard.client.as_ref() else { return };
        let mut since = lock(&relay.deferred_since);
        if route.on_screen && client.checkpoint_deferred() {
            let at = *since.get_or_insert_with(std::time::Instant::now);
            if !route.host_online || at.elapsed() >= DEFER_PATIENCE {
                client.read_deferred_checkpoint();
                *since = None;
            }
        } else {
            *since = None;
        }
    }


    fn spawn_join(self: &Arc<Self>, sink: Arc<ViewerSink>, host: Arc<Mutex<String>>, deps: RoomDeps) {
        let url: Arc<dyn UrlProvider> = Arc::new(ChatUrl {
            bearer: deps.bearer.clone(),
            edge: deps.edge.clone(),
            chat_id: self.chat_id.clone(),
            device_id: deps.device_id.clone(),
            host: host.clone(),
        });
        let http = Arc::new(ChatHttp {
            bearer: deps.bearer.clone(),
            edge: deps.edge.clone(),
            chat_id: self.chat_id.clone(),
            device_id: deps.device_id.clone(),
            host,
            relay: deps.relay_layer,
        });
        let relay = self.relay.as_ref().map(|relay| relay.handle.clone());
        let weak = Arc::downgrade(self);
        let cancel = self.cancel.clone();
        let device_id = deps.device_id.clone();
        let on_status = deps.on_status.clone();
        let on_applied = deps.on_applied.clone();
        let path = deps.path.clone();
        crate::runtime::shared().spawn(async move {
            let mut backoff = JOIN_RETRY_BASE;
            let client = loop {
                tokio::select! {
                    _ = cancel.cancelled() => return,
                    _ = path.ready() => {}
                }
                let Some(room) = weak.upgrade() else { return };
                let cursor = room.persister.cursor();
                let status = room.status.clone();
                drop(room);
                let attempt = ChatClient::connect_via_relay(
                    url.clone(),
                    sink.clone(),
                    http.clone(),
                    &device_id,
                    cursor,
                    http.clone(),
                    relay.clone(),
                );
                let result = tokio::select! {
                    _ = cancel.cancelled() => return,
                    result = tokio::time::timeout(Duration::from_secs(60), attempt) => result,
                };
                match result {
                    Ok(Ok(client)) => {
                        status.retry_at_ms.store(0, Ordering::Release);
                        break client;
                    }
                    Ok(Err(err)) => *lock(&status.last_failure) = Some(err.to_string()),
                    Err(_) => *lock(&status.last_failure) = Some("join timed out".into()),
                }
                status.retry_at_ms.store(
                    crate::now_ms() + backoff.as_millis() as i64,
                    Ordering::Release,
                );
                on_status();
                if !super::wait_backoff(&cancel, backoff).await {
                    return;
                }
                backoff = (backoff * 2).min(JOIN_RETRY_CAP);
            };
            let mut events = client.events();
            {
                let Some(room) = weak.upgrade() else { return };
                let mut slot = lock(&room.slot);
                if slot.tearing_down {
                    crate::runtime::shared().spawn(client.shutdown());
                    return;
                }
                slot.client = Some(client);
                slot.has_unsent_durable = false;
                sink.release_checkpoint_barrier_locked(&slot);
            }
            on_status();
            loop {
                let event = tokio::select! {
                    _ = cancel.cancelled() => return,
                    event = events.recv() => event,
                };
                let Some(room) = weak.upgrade() else { return };
                match event {
                    Ok(ChatEvent::Connected) => {
                        room.status.connected.store(true, Ordering::Release);
                        *lock(&room.status.last_failure) = None;
                        if !lock(&sink.barrier.pending).is_empty() {
                            sink.release_checkpoint_barrier();
                        }
                        on_status();
                    }
                    Ok(ChatEvent::CaughtUp { .. }) => {
                        room.status.connected.store(true, Ordering::Release);
                        room.status.caught_up.store(true, Ordering::Release);
                        on_applied();
                        on_status();
                    }
                    Ok(ChatEvent::Disconnected) => {
                        room.status.connected.store(false, Ordering::Release);
                        on_status();
                    }
                    Ok(ChatEvent::Applied) => on_applied(),
                    Ok(_) => {}
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => on_applied(),
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
                }
            }
        });
    }

    pub(crate) fn kick(&self) {
        if let Some(client) = &lock(&self.slot).client {
            if client.stats().connected {
                client.probe();
            } else {
                client.redial();
            }
        }
    }

    pub(crate) fn redial(&self) {
        if let Some(client) = &lock(&self.slot).client {
            client.redial();
        }
    }

    pub(crate) fn answered(&self) -> bool {
        self.status.caught_up.load(Ordering::Acquire)
            || lock(&self.slot).client.as_ref().is_some_and(ChatClient::caught_up)
    }

    pub(crate) fn connected(&self) -> bool {
        lock(&self.slot)
            .client
            .as_ref()
            .is_some_and(|c| c.stats().connected)
    }

    pub(crate) fn has_pending_pushes(&self) -> bool {
        self.sink.has_pending_pushes()
    }

    pub(crate) fn retry_at_ms(&self) -> Option<i64> {
        let at = self.status.retry_at_ms.load(Ordering::Acquire);
        (at > 0).then_some(at)
    }

    pub(crate) fn flush(&self) {
        self.persister.flush();
    }
}

impl Drop for Room {
    fn drop(&mut self) {
        self.local_updates.take();
        self.cancel.cancel();
        self.sink.teardown_flush();
        self.persister.flush();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sink(store: Arc<DocsStore>, doc: &Arc<SessionDoc>, chat: &str) -> ViewerSink {
        ViewerSink {
            doc: Arc::downgrade(doc),
            store: store.clone(),
            chat_id: chat.into(),
            persister: Persister::new(doc, store.clone(), chat, 0),
            on_applied: Arc::new(|| {}),
            relay: true,
            defer_checkpoint: Arc::new(AtomicBool::new(false)),
            slot: Arc::new(Mutex::new(Slot::default())),
            barrier: Arc::new(BarrierState::new(
                store.has_rejected_chat_updates(chat).unwrap_or(false),
            )),
        }
    }

    fn update(text: &str) -> (loro::LoroDoc, Vec<u8>) {
        let doc = loro::LoroDoc::new();
        doc.get_text("t").insert(0, text).unwrap();
        doc.commit();
        let bytes = doc.export(loro::ExportMode::all_updates()).unwrap();
        (doc, bytes)
    }

    #[test]
    fn a_repeat_delivery_writes_nothing_and_a_save_retires_only_what_it_holds() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(DocsStore::open(dir.path()).unwrap());
        let doc = Arc::new(SessionDoc::from_doc(loro::LoroDoc::new()));
        let sink = sink(store.clone(), &doc, "chat");
        let (_, first) = update("first");
        assert_eq!(sink.relay_import(&first, false), RelayImport::Applied);
        assert_eq!(sink.relay_import(&first, false), RelayImport::Applied, "idempotent");
        assert_eq!(store.pending_chat_inbox("chat").unwrap().0.len(), 1, "one row, however often it comes");
        assert!(sink.relay_durable());

        sink.persister.flush();
        assert!(store.pending_chat_inbox("chat").unwrap().0.is_empty(), "the save holds it");

        let (_, second) = update("second");
        assert_eq!(sink.relay_import(&second, false), RelayImport::Applied);
        assert_eq!(store.pending_chat_inbox("chat").unwrap().0.len(), 1);
        let local = load_local(&store, "chat");
        assert!(local.had_content);
        assert!(local.journaled > 0, "the load knows what it replayed");
        let text = local.doc.doc().get_text("t").to_string();
        assert!(text.contains("first") && text.contains("second"), "{text}");
    }

    #[test]
    fn a_frame_that_parks_keeps_what_it_could_apply_and_says_it_parked() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(DocsStore::open(dir.path()).unwrap());
        let doc = Arc::new(SessionDoc::from_doc(loro::LoroDoc::new()));
        let sink = sink(store.clone(), &doc, "chat");
        let (remote, first) = update("first");
        let at = remote.oplog_vv();
        remote.get_text("t").insert(0, "second ").unwrap();
        remote.commit();
        let later = remote.export(loro::ExportMode::updates(&at)).unwrap();
        assert_eq!(sink.relay_import(&later, false), RelayImport::Parked);
        assert!(store.pending_chat_inbox("chat").unwrap().0.is_empty());
        assert_eq!(store.pending_chat_inbox(&parked_inbox("chat")).unwrap().0, vec![later.clone()]);
        let reloaded = load_local(&store, "chat");
        assert_eq!(reloaded.doc.doc().get_text("t").to_string(), "");
        assert_eq!(store.pending_chat_inbox(&parked_inbox("chat")).unwrap().0.len(), 1, "still waiting");
        assert_eq!(sink.relay_import(&first, false), RelayImport::Applied);
        assert_eq!(store.pending_chat_inbox("chat").unwrap().0.len(), 1);
        assert_eq!(doc.doc().get_text("t").to_string(), "second first");
        let complete = load_local(&store, "chat");
        assert_eq!(complete.doc.doc().get_text("t").to_string(), "second first");
        assert!(store.pending_chat_inbox(&parked_inbox("chat")).unwrap().0.is_empty());
    }

    #[test]
    fn a_relayed_update_for_a_doc_thats_gone_isnt_taken_as_read() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(DocsStore::open(dir.path()).unwrap());
        let doc = Arc::new(SessionDoc::from_doc(loro::LoroDoc::new()));
        let sink = sink(store, &doc, "chat");
        drop(doc);
        let (_, bytes) = update("x");
        assert_eq!(sink.relay_import(&bytes, false), RelayImport::Unreadable);
    }

    #[test]
    fn an_ack_never_exports_the_doc_on_the_callers_thread() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(DocsStore::open(dir.path()).unwrap());
        let doc = Arc::new(SessionDoc::from_doc(loro::LoroDoc::new()));
        let sink = sink(store.clone(), &doc, "chat");
        store.enqueue_chat_update("chat", "sent", &[1]).unwrap();
        let caller = std::thread::current().id();
        let hooked_here = Arc::new(AtomicBool::new(false));
        let flag = hooked_here.clone();
        let _hook = doc.doc().subscribe_local_update(Box::new(move |_| {
            if std::thread::current().id() == caller {
                flag.store(true, Ordering::SeqCst);
            }
            true
        }));
        doc.doc().get_text("t").insert(0, "typed, not committed").unwrap();
        sink.persister.dirty(false);
        sink.acknowledge_update("sent").unwrap();
        assert!(!hooked_here.load(Ordering::SeqCst), "exported under the caller's lock");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !store.pending_chat_updates("chat").unwrap().is_empty() {
            assert!(std::time::Instant::now() < deadline, "the outbox row was never retired");
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }

    #[test]
    fn a_save_between_journal_rows_never_retires_a_row_it_does_not_hold() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(DocsStore::open(dir.path()).unwrap());
        let doc = Arc::new(SessionDoc::from_doc(loro::LoroDoc::new()));
        let sink = sink(store.clone(), &doc, "chat");
        let (_, first) = update("first");
        sink.relay_import(&first, false);
        let (_, second) = update("second");
        let row = store.journal_chat_inbox("chat", &second).unwrap();
        sink.persister.flush();
        let kept = store.pending_chat_inbox("chat").unwrap();
        assert_eq!(kept.0.len(), 1, "the later row stays");
        assert_eq!(kept.1, row);
        let text = load_local(&store, "chat").doc.doc().get_text("t").to_string();
        assert!(text.contains("first") && text.contains("second"), "{text}");
    }

    #[test]
    fn a_doc_with_nothing_in_it_never_defers_its_checkpoint() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(DocsStore::open(dir.path()).unwrap());
        let doc = Arc::new(SessionDoc::from_doc(loro::LoroDoc::new()));
        let sink = sink(store, &doc, "chat");
        sink.defer_checkpoint.store(true, Ordering::Release);
        assert!(!sink.relay_defer_checkpoint(), "with nothing to show, it reads");
        let (_, first) = update("first");
        sink.relay_import(&first, false);
        assert!(sink.relay_defer_checkpoint());
        sink.defer_checkpoint.store(false, Ordering::Release);
        assert!(!sink.relay_defer_checkpoint());
    }

    #[test]
    fn a_route_turns_every_relay_behaviour_on_or_off_together() {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let _guard = runtime.enter();
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(DocsStore::open(dir.path()).unwrap());
        let doc = Arc::new(SessionDoc::from_doc(loro::LoroDoc::new()));
        let sink = Arc::new(sink(store, &doc, "chat"));
        let handle = RelayHandle::spawn("ios", sink.clone(), RelayPolicy::default());
        let relay = RoomRelay {
            handle: handle.clone(),
            host: Arc::new(Mutex::new(String::new())),
            relayed: Arc::new(AtomicBool::new(false)),
            defer_checkpoint: sink.defer_checkpoint.clone(),
            deferred_since: Mutex::new(None),
            applied: Mutex::new(None),
        };
        let route = RelayRoute {
            generation: 3,
            host: "mac".into(),
            host_reads_queue: true,
            on_screen: true,
            host_online: true,
        };
        relay.apply_route(&route);
        assert!(relay.relayed.load(Ordering::Acquire));
        assert_eq!(*lock(&relay.host), "mac");
        assert!(relay.defer_checkpoint.load(Ordering::Acquire), "the host can answer");

        relay.apply_route(&RelayRoute { host_online: false, ..route.clone() });
        assert!(!relay.defer_checkpoint.load(Ordering::Acquire));

        relay.apply_route(&RelayRoute { host_online: false, on_screen: false, ..route.clone() });
        assert!(relay.defer_checkpoint.load(Ordering::Acquire));

        relay.apply_route(&RelayRoute { generation: 2, ..route });
        assert!(!relay.relayed.load(Ordering::Acquire));
        assert!(!relay.defer_checkpoint.load(Ordering::Acquire));
    }

    #[test]
    fn viewer_sink_holds_suffix_behind_rejection_and_retires_on_covering_checkpoint_frontier() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(DocsStore::open(dir.path()).unwrap());
        let doc = Arc::new(SessionDoc::from_doc(loro::LoroDoc::new()));
        let sink = sink(store.clone(), &doc, "viewer-barrier");

        let (doc_a, bytes_a) = update("first");
        let (_, bytes_b) = update("second");
        store
            .enqueue_chat_update("viewer-barrier", "batch-a", &bytes_a)
            .unwrap();
        store
            .enqueue_chat_update("viewer-barrier", "batch-b", &bytes_b)
            .unwrap();

        sink.reject_update("batch-a").unwrap();
        assert!(sink.barrier.blocked.load(Ordering::Acquire));
        assert!(
            sink.pending_updates().unwrap().is_empty(),
            "suffix batch-b must stay held behind rejected batch-a"
        );

        let frontier = doc_a.oplog_vv().encode();
        sink.observe_checkpoint_frontier(&frontier);

        assert!(!sink.barrier.blocked.load(Ordering::Acquire));
        assert!(
            store
                .rejected_chat_updates("viewer-barrier")
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            sink.pending_updates().unwrap(),
            vec![("batch-b".to_string(), bytes_b)]
        );
    }

    #[test]
    fn viewer_retains_failed_oversized_obligation_and_unblocks_after_covering_checkpoint() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(DocsStore::open(dir.path()).unwrap());
        let doc = Arc::new(SessionDoc::from_doc(loro::LoroDoc::new()));
        let sink = sink(store.clone(), &doc, "viewer-oversized");

        store
            .exec_sql_for_test(
                "CREATE TRIGGER fail_viewer_outbox BEFORE INSERT ON chat_outbox \
                 BEGIN SELECT RAISE(FAIL, 'simulated outbox failure'); END;",
            )
            .unwrap();

        let oversized_doc = loro::LoroDoc::new();
        let mut big = String::with_capacity(zeron_sync::chat_client::MAX_PUSH_BYTES + 200_000);
        for i in 0..70_000u32 {
            use std::fmt::Write;
            let _ = write!(&mut big, "{i:08x}-{}", i.wrapping_mul(2654435761));
        }
        oversized_doc.get_text("t").insert(0, &big).unwrap();
        oversized_doc.commit();
        let oversized_bytes = oversized_doc
            .export(loro::ExportMode::all_updates())
            .unwrap();
        assert!(oversized_bytes.len() > zeron_sync::chat_client::MAX_PUSH_BYTES);

        sink.handle_local_update("oversized-o".into(), &oversized_bytes, None);
        assert!(sink.barrier.blocked.load(Ordering::Acquire));
        assert!(
            store
                .rejected_chat_updates("viewer-oversized")
                .unwrap()
                .is_empty(),
            "failed insert must not have persisted yet"
        );
        {
            let pending = lock(&sink.barrier.pending);
            assert_eq!(pending.len(), 1);
            assert_eq!(pending[0].batch_id, "oversized-o");
            assert!(pending[0].needs_checkpoint);
        }

        store
            .exec_sql_for_test("DROP TRIGGER fail_viewer_outbox;")
            .unwrap();

        let (_, small_bytes) = update("dependent-small");
        sink.handle_local_update("small-s".into(), &small_bytes, None);

        assert!(lock(&sink.barrier.pending).is_empty());
        assert!(sink.barrier.blocked.load(Ordering::Acquire));
        let rejected = store.rejected_chat_updates("viewer-oversized").unwrap();
        assert_eq!(rejected.len(), 1);
        assert_eq!(rejected[0].0, "oversized-o");
        assert!(
            sink.pending_updates().unwrap().is_empty(),
            "dependent small update must stay held behind retried oversized obligation"
        );

        let frontier = oversized_doc.oplog_vv().encode();
        sink.observe_checkpoint_frontier(&frontier);

        assert!(!sink.barrier.blocked.load(Ordering::Acquire));
        assert!(
            store
                .rejected_chat_updates("viewer-oversized")
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            sink.pending_updates().unwrap(),
            vec![("small-s".to_string(), small_bytes)]
        );
    }

    #[test]
    fn viewer_retires_in_memory_oversized_obligation_when_covering_frontier_arrives_while_writes_fail() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(DocsStore::open(dir.path()).unwrap());
        let doc = Arc::new(SessionDoc::from_doc(loro::LoroDoc::new()));
        let sink = sink(store.clone(), &doc, "viewer-mem-retire");

        store
            .exec_sql_for_test(
                "CREATE TRIGGER fail_viewer_mem BEFORE INSERT ON chat_outbox \
                 BEGIN SELECT RAISE(FAIL, 'simulated outbox failure'); END;",
            )
            .unwrap();

        let oversized_doc = loro::LoroDoc::new();
        let mut big = String::with_capacity(zeron_sync::chat_client::MAX_PUSH_BYTES + 200_000);
        for i in 0..70_000u32 {
            use std::fmt::Write;
            let _ = write!(&mut big, "{i:08x}-{}", i.wrapping_mul(2654435761));
        }
        oversized_doc.get_text("t").insert(0, &big).unwrap();
        oversized_doc.commit();
        let oversized_bytes = oversized_doc
            .export(loro::ExportMode::all_updates())
            .unwrap();
        assert!(oversized_bytes.len() > zeron_sync::chat_client::MAX_PUSH_BYTES);

        let (_, small_bytes) = update("still-failing");
        sink.handle_local_update("oversized-o".into(), &oversized_bytes, None);
        sink.handle_local_update("small-s".into(), &small_bytes, None);
        assert!(sink.barrier.blocked.load(Ordering::Acquire));
        assert_eq!(lock(&sink.barrier.pending).len(), 2);

        let frontier = oversized_doc.oplog_vv().encode();
        sink.observe_checkpoint_frontier(&frontier);

        assert!(!sink.barrier.blocked.load(Ordering::Acquire));
        let remaining = lock(&sink.barrier.pending);
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].batch_id, "small-s");
        assert!(!remaining[0].needs_checkpoint);
    }

    #[test]
    fn viewer_parks_undurable_suffix_behind_rejection_and_restores_in_order() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(DocsStore::open(dir.path()).unwrap());
        let doc = Arc::new(SessionDoc::from_doc(loro::LoroDoc::new()));
        let sink = sink(store.clone(), &doc, "viewer-undurable");

        let (doc_a, bytes_a) = update("first");
        let (_, bytes_b) = update("second-durable");
        let (_, bytes_u) = update("third-undurable");
        let (_, bytes_c) = update("fourth-later");

        store
            .enqueue_chat_update("viewer-undurable", "batch-a", &bytes_a)
            .unwrap();
        store
            .enqueue_chat_update("viewer-undurable", "batch-b", &bytes_b)
            .unwrap();

        sink.reject_update("batch-a").unwrap();
        sink.park_undurable_updates(vec![("undurable-u".into(), bytes_u.clone())]);
        sink.handle_local_update("later-c".into(), &bytes_c, None);

        assert!(sink.barrier.blocked.load(Ordering::Acquire));
        assert!(
            sink.pending_updates().unwrap().is_empty(),
            "all dependent rows must stay held behind rejected batch-a"
        );

        let frontier = doc_a.oplog_vv().encode();
        sink.observe_checkpoint_frontier(&frontier);

        assert!(!sink.barrier.blocked.load(Ordering::Acquire));
        assert_eq!(
            sink.pending_updates().unwrap(),
            vec![
                ("batch-b".to_string(), bytes_b),
                ("undurable-u".to_string(), bytes_u),
                ("later-c".to_string(), bytes_c),
            ]
        );
    }

    struct EmptyFetcher;

    impl CheckpointFetcher for EmptyFetcher {
        fn fetch(&self) -> BoxFuture<'static, Result<Vec<u8>, SyncError>> {
            Box::pin(async { Ok(Vec::new()) })
        }
    }

    async fn spawn_mock_chat_ws() -> (String, tokio::task::JoinHandle<Vec<String>>) {
        use futures::{SinkExt, StreamExt};
        use tokio_tungstenite::tungstenite::Message as WsMessage;
        use zeron_sync::chat_frames::{decode, encode, frame_type};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            let mut pushed = Vec::new();
            let Ok((stream, _)) = listener.accept().await else {
                return pushed;
            };
            let Ok(mut ws) = tokio_tungstenite::accept_async(stream).await else {
                return pushed;
            };
            let mut seq = 0u64;
            while let Some(Ok(msg)) = ws.next().await {
                let WsMessage::Binary(raw) = msg else {
                    continue;
                };
                let Some(frame) = decode(&raw) else {
                    continue;
                };
                match frame.kind {
                    frame_type::HELLO => {
                        let state = encode(
                            frame_type::STATE,
                            &serde_json::json!({
                                "headSeq": seq,
                                "seqFloor": 0,
                                "checkpointSeq": 0,
                                "checkpointSize": 0,
                                "rowCount": 0,
                                "rowBytes": 0
                            }),
                            &[],
                        );
                        let _ = ws.send(WsMessage::Binary(state)).await;
                    }
                    frame_type::ROWS_REQ => {
                        let done = encode(
                            frame_type::ROWS_DONE,
                            &serde_json::json!({"headSeq": seq}),
                            &[],
                        );
                        let _ = ws.send(WsMessage::Binary(done)).await;
                    }
                    frame_type::PUSH => {
                        if let Some(id) = frame.header["batchId"].as_str() {
                            pushed.push(id.to_owned());
                            seq += 1;
                            let ack = encode(
                                frame_type::ACK,
                                &serde_json::json!({"batchId": id, "seq": seq}),
                                &[],
                            );
                            let _ = ws.send(WsMessage::Binary(ack)).await;
                        }
                    }
                    _ => {}
                }
            }
            pushed
        });
        (format!("ws://{addr}"), handle)
    }

    fn oversized_update() -> (loro::LoroDoc, Vec<u8>) {
        let doc = loro::LoroDoc::new();
        let mut big = String::with_capacity(zeron_sync::chat_client::MAX_PUSH_BYTES + 200_000);
        for i in 0..70_000u32 {
            use std::fmt::Write;
            let _ = write!(&mut big, "{i:08x}-{}", i.wrapping_mul(2654435761));
        }
        doc.get_text("t").insert(0, &big).unwrap();
        doc.commit();
        let bytes = doc.export(loro::ExportMode::all_updates()).unwrap();
        assert!(bytes.len() > zeron_sync::chat_client::MAX_PUSH_BYTES);
        (doc, bytes)
    }

    #[tokio::test]
    async fn viewer_teardown_flush_keeps_undurable_prefix_and_parked_suffix_ordered_atomically() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(DocsStore::open(dir.path()).unwrap());
        let doc = Arc::new(SessionDoc::from_doc(loro::LoroDoc::new()));
        let sink = Arc::new(sink(store.clone(), &doc, "viewer-teardown"));

        let (ws_url, server) = spawn_mock_chat_ws().await;
        let client = ChatClient::connect(
            &ws_url,
            sink.clone(),
            Arc::new(EmptyFetcher),
            "viewer-dev",
            0,
        )
        .await
        .unwrap();
        lock(&sink.slot).client = Some(client);

        store
            .exec_sql_for_test(
                "CREATE TRIGGER fail_viewer_teardown BEFORE INSERT ON chat_outbox \
                 BEGIN SELECT RAISE(FAIL, 'simulated outbox failure'); END;",
            )
            .unwrap();

        let (_, bytes_a) = update("prefix-a");
        let (_, oversized_b) = oversized_update();

        sink.handle_local_update("batch-a".into(), &bytes_a, None);
        sink.handle_local_update("oversized-b".into(), &oversized_b, None);

        assert_eq!(lock(&sink.barrier.pending).len(), 1);
        assert_eq!(lock(&sink.barrier.pending)[0].batch_id, "oversized-b");

        sink.teardown_flush();
        assert!(lock(&sink.slot).client.is_none());
        assert!(
            store
                .pending_chat_updates("viewer-teardown")
                .unwrap()
                .is_empty(),
            "failed teardown flush must not persist suffix without undurable prefix"
        );
        {
            let retained = lock(&sink.barrier.pending);
            assert_eq!(retained.len(), 2);
            assert_eq!(retained[0].batch_id, "batch-a");
            assert!(!retained[0].needs_checkpoint);
            assert_eq!(retained[1].batch_id, "oversized-b");
            assert!(retained[1].needs_checkpoint);
        }

        store
            .exec_sql_for_test("DROP TRIGGER fail_viewer_teardown;")
            .unwrap();
        sink.teardown_flush();

        assert!(lock(&sink.barrier.pending).is_empty());
        assert_eq!(
            store
                .pending_uploadable_chat_updates("viewer-teardown")
                .unwrap(),
            vec![("batch-a".to_string(), bytes_a)]
        );
        assert_eq!(
            store.rejected_chat_updates("viewer-teardown").unwrap(),
            vec![("oversized-b".to_string(), oversized_b)]
        );
        let _ = server.await;
    }

    #[tokio::test]
    async fn viewer_has_pending_pushes_counts_durable_checkpoint_blocked_edits() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(DocsStore::open(dir.path()).unwrap());
        let doc = Arc::new(SessionDoc::from_doc(loro::LoroDoc::new()));
        let sink = Arc::new(sink(store.clone(), &doc, "viewer-pending-flag"));

        let (ws_url, server) = spawn_mock_chat_ws().await;
        let client = ChatClient::connect(
            &ws_url,
            sink.clone(),
            Arc::new(EmptyFetcher),
            "viewer-dev",
            0,
        )
        .await
        .unwrap();
        {
            let mut slot = lock(&sink.slot);
            slot.client = Some(client);
            slot.has_unsent_durable = false;
        }
        assert!(!sink.has_pending_pushes());

        let (oversized_doc, oversized_a) = oversized_update();
        let (_, small_b) = update("dependent-b");
        sink.handle_local_update("oversized-a".into(), &oversized_a, None);
        sink.handle_local_update("small-b".into(), &small_b, None);

        assert!(lock(&sink.barrier.pending).is_empty());
        assert_eq!(
            lock(&sink.slot)
                .client
                .as_ref()
                .unwrap()
                .stats()
                .pending_pushes,
            0
        );
        assert!(
            sink.has_pending_pushes(),
            "attached room with durable checkpoint-blocked edits must report pending pushes"
        );

        let frontier = oversized_doc.oplog_vv().encode();
        sink.observe_checkpoint_frontier(&frontier);

        tokio::time::timeout(Duration::from_secs(5), async {
            while sink.has_pending_pushes() {
                tokio::time::sleep(Duration::from_millis(15)).await;
            }
        })
        .await
        .expect("dependent edit should upload and clear pending pushes after checkpoint coverage");

        sink.teardown_flush();
        let pushed = server.await.unwrap();
        assert_eq!(pushed, vec!["small-b".to_string()]);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn viewer_teardown_waits_for_rejection_handoff_before_flushing_outbox() {
        use futures::{SinkExt, StreamExt};
        use tokio_tungstenite::tungstenite::Message as WsMessage;
        use zeron_sync::chat_frames::{decode, encode, frame_type};

        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(DocsStore::open(dir.path()).unwrap());
        let doc = Arc::new(SessionDoc::from_doc(loro::LoroDoc::new()));
        let sink = Arc::new(sink(store.clone(), &doc, "viewer-handoff-teardown"));

        let quota_sent = Arc::new(Notify::new());
        let quota_sent_srv = quota_sent.clone();
        let reject_now = Arc::new(Notify::new());
        let reject_now_srv = reject_now.clone();

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
            while let Some(Ok(msg)) = ws.next().await {
                let WsMessage::Binary(raw) = msg else {
                    continue;
                };
                let Some(frame) = decode(&raw) else {
                    continue;
                };
                match frame.kind {
                    frame_type::HELLO => {
                        let state = encode(
                            frame_type::STATE,
                            &serde_json::json!({
                                "headSeq": 0,
                                "seqFloor": 0,
                                "checkpointSeq": 0,
                                "checkpointSize": 0,
                                "rowCount": 0,
                                "rowBytes": 0
                            }),
                            &[],
                        );
                        let _ = ws.send(WsMessage::Binary(state)).await;
                    }
                    frame_type::ROWS_REQ => {
                        let done = encode(
                            frame_type::ROWS_DONE,
                            &serde_json::json!({"headSeq": 0}),
                            &[],
                        );
                        let _ = ws.send(WsMessage::Binary(done)).await;
                    }
                    frame_type::PUSH => {
                        if frame.header["batchId"].as_str() == Some("batch-a") {
                            let quota = encode(
                                frame_type::ERROR,
                                &serde_json::json!({
                                    "code": "quota",
                                    "message": "wait",
                                    "batchId": "batch-a"
                                }),
                                &[],
                            );
                            let _ = ws.send(WsMessage::Binary(quota)).await;
                            quota_sent_srv.notify_one();
                            reject_now_srv.notified().await;
                            let err = encode(
                                frame_type::ERROR,
                                &serde_json::json!({
                                    "code": "too_large",
                                    "message": "too big",
                                    "batchId": "batch-a"
                                }),
                                &[],
                            );
                            let _ = ws.send(WsMessage::Binary(err)).await;
                        }
                    }
                    _ => {}
                }
            }
        });

        let client = ChatClient::connect(
            &format!("ws://{addr}"),
            sink.clone(),
            Arc::new(EmptyFetcher),
            "viewer-dev",
            0,
        )
        .await
        .unwrap();
        lock(&sink.slot).client = Some(client);

        let (doc_a, bytes_a) = update("first-a");
        let (_, bytes_b) = update("undurable-b");
        let (_, oversized_c) = oversized_update();

        sink.handle_local_update("batch-a".into(), &bytes_a, None);
        quota_sent.notified().await;
        while lock(&sink.slot)
            .client
            .as_ref()
            .is_some_and(|c| c.stats().rejected == 0)
        {
            tokio::task::yield_now().await;
        }

        store
            .exec_sql_for_test(
                "CREATE TRIGGER fail_handoff_b BEFORE INSERT ON chat_outbox \
                 BEGIN SELECT RAISE(FAIL, 'simulated outbox failure'); END;",
            )
            .unwrap();
        sink.handle_local_update("batch-b".into(), &bytes_b, None);
        sink.handle_local_update("oversized-c".into(), &oversized_c, None);
        store
            .exec_sql_for_test("DROP TRIGGER fail_handoff_b;")
            .unwrap();

        reject_now.notify_one();
        tokio::time::timeout(Duration::from_secs(5), async {
            while !store
                .rejected_chat_updates("viewer-handoff-teardown")
                .unwrap()
                .iter()
                .any(|(id, _)| id == "batch-a")
            {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("batch-a rejection should persist");
        sink.teardown_flush();

        let all_rows = store
            .pending_chat_updates("viewer-handoff-teardown")
            .unwrap();
        let ids: Vec<&str> = all_rows.iter().map(|(id, _)| id.as_str()).collect();
        assert_eq!(
            ids,
            vec!["batch-a", "batch-b", "oversized-c"],
            "teardown must persist undurable batch-b before oversized-c in exact causal order"
        );
        let frontier_a = doc_a.oplog_vv().encode();
        let reopen_sink = super::tests::sink(store.clone(), &doc, "viewer-handoff-teardown");
        reopen_sink.observe_checkpoint_frontier(&frontier_a);
        assert_eq!(
            store
                .pending_uploadable_chat_updates("viewer-handoff-teardown")
                .unwrap(),
            vec![("batch-b".to_string(), bytes_b)]
        );
        server.abort();
    }
}
