use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use base64::Engine as _;
use futures::future::BoxFuture;
use loro::VersionVector;
use tokio::sync::{Notify, broadcast};
use tokio_util::sync::CancellationToken;
use zeron_doc::SessionDoc;
use zeron_proto::relay_gen::RELAY_ROOM_GEN;
use zeron_sync::chat_client::{ChatTransport, EnqueueReplayResult, RowImportOutcome};
use zeron_sync::chat_export::{CappedExport, OwnOpsOrder};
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
const SILENT_HOST_PATIENCE: Duration = Duration::from_millis(500);
const VIEWER_PENDING_RETRY_BASE: Duration = Duration::from_secs(1);
const VIEWER_PENDING_RETRY_CAP: Duration = Duration::from_secs(30);
const VIEWER_CHECKPOINT_RETRY_BASE: Duration = Duration::from_secs(2);
const VIEWER_CHECKPOINT_RETRY_CAP: Duration = Duration::from_secs(60);
const VIEWER_CHECKPOINT_SINGLE_MAX: usize = 32 * 1024 * 1024;
const VIEWER_CHECKPOINT_PART_BYTES: usize = 8 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ViewerCheckpointError {
    TooLarge,
    Conflict,
    Transient,
}

trait CheckpointPoster: Send + Sync + 'static {
    fn post_checkpoint(
        &self,
        seq_covered: u64,
        frontier: Vec<u8>,
        snapshot: Vec<u8>,
    ) -> BoxFuture<'static, Result<(), ViewerCheckpointError>>;
}

struct ViewerPending {
    batch_id: String,
    bytes: Vec<u8>,
    needs_checkpoint: bool,
}

#[derive(Default)]
struct RetiringState {
    counts: HashMap<String, usize>,
    retired_seq: u64,
}

struct BarrierState {
    blocked: AtomicBool,
    pending: Mutex<Vec<ViewerPending>>,
    retiring: Mutex<RetiringState>,
    wake: Arc<Notify>,
    checkpoint_too_large_vv: Mutex<Option<VersionVector>>,
}

impl BarrierState {
    fn new(blocked: bool) -> Self {
        Self {
            blocked: AtomicBool::new(blocked),
            pending: Mutex::new(Vec::new()),
            retiring: Mutex::new(RetiringState::default()),
            wake: Arc::new(Notify::new()),
            checkpoint_too_large_vv: Mutex::new(None),
        }
    }
}

struct RetiringGuard {
    barrier: Arc<BarrierState>,
    batch_id: String,
}

impl Drop for RetiringGuard {
    fn drop(&mut self) {
        let mut retiring = lock(&self.barrier.retiring);
        if let Some(count) = retiring.counts.get_mut(&self.batch_id) {
            *count -= 1;
            if *count == 0 {
                retiring.counts.remove(&self.batch_id);
            }
        }
        retiring.retired_seq = retiring.retired_seq.wrapping_add(1);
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
    pub(crate) relayed: Arc<AtomicBool>,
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
        let pending = loop {
            let (before_seq, before_empty) = {
                let r = lock(&self.barrier.retiring);
                (r.retired_seq, r.counts.is_empty())
            };
            let raw = self
                .store
                .pending_uploadable_chat_updates(&self.chat_id)
                .map_err(|e| e.to_string())?;
            let r = lock(&self.barrier.retiring);
            if r.retired_seq != before_seq {
                continue;
            }
            if before_empty && r.counts.is_empty() {
                break raw;
            }
            break raw
                .into_iter()
                .filter(|(id, _)| !r.counts.contains_key(id))
                .collect();
        };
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
            self.barrier.wake.notify_one();
        }
    }

    fn wake_checkpoint_if_parked_for_size(&self) {
        if !self.barrier.blocked.load(Ordering::Acquire) {
            return;
        }
        let Some(doc) = self.doc.upgrade() else {
            return;
        };
        let mut parked = lock(&self.barrier.checkpoint_too_large_vv);
        if parked
            .as_ref()
            .is_some_and(|vv| *vv != doc.doc().oplog_vv())
        {
            *parked = None;
            drop(parked);
            self.barrier.wake.notify_one();
        }
    }

    fn park_checkpoint_too_large(&self, vv: VersionVector) -> bool {
        let Some(doc) = self.doc.upgrade() else {
            return true;
        };
        let mut parked = lock(&self.barrier.checkpoint_too_large_vv);
        if doc.doc().oplog_vv() == vv {
            *parked = Some(vv);
            true
        } else {
            *parked = None;
            false
        }
    }

    fn can_viewer_checkpoint_locked(&self, client: &ChatClient) -> bool {
        if !self.barrier.blocked.load(Ordering::Acquire) {
            return false;
        }
        let effective_relay = self.relay
            && self.relayed.load(Ordering::Acquire)
            && client.relay_answer() != Some(false);
        if effective_relay {
            return false;
        }
        if !client.caught_up() || !client.stats().server_known {
            return false;
        }
        let Some(doc) = self.doc.upgrade() else {
            return false;
        };
        if lock(&self.barrier.checkpoint_too_large_vv)
            .as_ref()
            .is_some_and(|vv| *vv == doc.doc().oplog_vv())
        {
            return false;
        }
        let has_in_memory_obligation = lock(&self.barrier.pending)
            .iter()
            .any(|entry| entry.needs_checkpoint);
        has_in_memory_obligation
            || self
                .store
                .has_rejected_chat_updates(&self.chat_id)
                .unwrap_or(false)
    }

    fn prepare_viewer_checkpoint(&self) -> Option<(u64, VersionVector, Vec<u8>, Vec<u8>)> {
        let slot = lock(&self.slot);
        if slot.tearing_down {
            return None;
        }
        let client = slot.client.as_ref()?;
        if !self.can_viewer_checkpoint_locked(client) {
            return None;
        }
        let stats = client.stats();
        let floor = stats.seq_floor.min(stats.head_seq);
        let seq_covered = stats.cursor.min(stats.head_seq).max(floor);
        drop(slot);
        let doc = self.doc.upgrade()?;
        let snapshot = doc.export_snapshot().ok()?;
        if snapshot.is_empty() {
            return None;
        }
        let vv = loro::LoroDoc::decode_import_blob_meta(&snapshot, true)
            .ok()?
            .partial_end_vv;
        let frontier = vv.encode();
        if frontier.is_empty() {
            return None;
        }
        Some((seq_covered, vv, frontier, snapshot))
    }

    fn handle_local_export(
        &self,
        exported: CappedExport,
        shortcut: Option<&(RelayHandle, Arc<AtomicBool>)>,
    ) {
        self.wake_checkpoint_if_parked_for_size();
        match exported {
            CappedExport::NeedsCheckpoint { blob } => {
                self.handle_oversized_update(crate::new_id(), &blob, shortcut);
            }
            CappedExport::Chunks(chunks) => {
                if chunks.is_empty() {
                    return;
                }
                let batches: Vec<(String, Vec<u8>)> = chunks
                    .into_iter()
                    .map(|bytes| (crate::new_id(), bytes))
                    .collect();
                self.handle_local_batches(batches, shortcut);
            }
        }
    }

    #[cfg_attr(not(test), allow(dead_code))]
    fn handle_local_update(
        &self,
        batch_id: String,
        bytes: &[u8],
        shortcut: Option<&(RelayHandle, Arc<AtomicBool>)>,
    ) {
        self.wake_checkpoint_if_parked_for_size();
        if bytes.len() > zeron_sync::chat_client::MAX_PUSH_BYTES {
            self.handle_oversized_update(batch_id, bytes, shortcut);
        } else {
            self.handle_local_batches(vec![(batch_id, bytes.to_vec())], shortcut);
        }
    }

    fn handle_oversized_update(
        &self,
        batch_id: String,
        bytes: &[u8],
        shortcut: Option<&(RelayHandle, Arc<AtomicBool>)>,
    ) {
        let mut slot = lock(&self.slot);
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
        drop(slot);
        self.barrier.wake.notify_one();
        if let Some((relay, _)) = shortcut {
            relay.local_update(bytes.to_vec(), false);
        }
        self.persister.dirty(false);
    }

    fn handle_local_batches(
        &self,
        batches: Vec<(String, Vec<u8>)>,
        shortcut: Option<&(RelayHandle, Arc<AtomicBool>)>,
    ) {
        if batches.is_empty() {
            return;
        }
        let relay_chunks: Vec<Vec<u8>> = if shortcut
            .is_some_and(|(_, relayed)| relayed.load(Ordering::Acquire))
        {
            batches.iter().map(|(_, bytes)| bytes.clone()).collect()
        } else {
            Vec::new()
        };
        let mut slot = lock(&self.slot);
        let mut persisted = false;
        let mut flushed_any = false;
        let mut wake_needed = false;
        loop {
            let mut pending = lock(&self.barrier.pending);
            let mut client_flushed = true;
            if !persisted {
                client_flushed = !slot.tearing_down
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
                    match self.store.enqueue_chat_updates(&self.chat_id, &batches) {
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
                    for (batch_id, bytes) in &batches {
                        pending.push(ViewerPending {
                            batch_id: batch_id.clone(),
                            bytes: bytes.clone(),
                            needs_checkpoint: false,
                        });
                    }
                    wake_needed = true;
                }
                drop(pending);
                self.release_checkpoint_barrier_locked(&slot);
                break;
            }
            let blocked = self.barrier.blocked.load(Ordering::Acquire);
            if !blocked && !slot.tearing_down && client_flushed && pending.is_empty() {
                match &slot.client {
                    Some(client) if persisted => {
                        let epoch_before = client.rejection_epoch();
                        match client.enqueue_replay_prefix(epoch_before, batches.clone()) {
                            EnqueueReplayResult::Enqueued | EnqueueReplayResult::Deferred => break,
                            EnqueueReplayResult::StaleEpoch => {
                                drop(pending);
                                continue;
                            }
                        }
                    }
                    Some(client) => {
                        let epoch_before = client.rejection_epoch();
                        match client.enqueue_replay_with_undurable(
                            epoch_before,
                            Vec::new(),
                            batches.clone(),
                        ) {
                            EnqueueReplayResult::Enqueued => break,
                            EnqueueReplayResult::Deferred => {
                                for (batch_id, bytes) in &batches {
                                    pending.push(ViewerPending {
                                        batch_id: batch_id.clone(),
                                        bytes: bytes.clone(),
                                        needs_checkpoint: false,
                                    });
                                }
                                wake_needed = true;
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
                            for (batch_id, bytes) in &batches {
                                pending.push(ViewerPending {
                                    batch_id: batch_id.clone(),
                                    bytes: bytes.clone(),
                                    needs_checkpoint: false,
                                });
                            }
                            wake_needed = true;
                        }
                        break;
                    }
                }
            } else {
                if !persisted {
                    for (batch_id, bytes) in &batches {
                        pending.push(ViewerPending {
                            batch_id: batch_id.clone(),
                            bytes: bytes.clone(),
                            needs_checkpoint: false,
                        });
                    }
                    wake_needed = true;
                } else if slot.client.is_none() {
                    slot.has_unsent_durable = true;
                }
                break;
            }
        }
        drop(slot);
        if wake_needed {
            self.barrier.wake.notify_one();
        }
        if let Some((relay, _)) = shortcut {
            for bytes in relay_chunks {
                relay.local_update(bytes, false);
            }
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
                self.wake_checkpoint_if_parked_for_size();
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

    fn on_update_persisted(&self) {
        self.barrier.wake.notify_one();
    }

    fn acknowledge_update(&self, batch_id: &str) -> Result<(), String> {
        let persister = self.persister.clone();
        let store = self.store.clone();
        let chat_id = self.chat_id.clone();
        let batch_id = batch_id.to_owned();
        let barrier = self.barrier.clone();
        {
            let mut retiring = lock(&barrier.retiring);
            *retiring.counts.entry(batch_id.clone()).or_insert(0) += 1;
        }
        crate::runtime::shared().spawn_blocking(move || {
            let _guard = RetiringGuard {
                barrier,
                batch_id: batch_id.clone(),
            };
            persister.flush();
            if let Err(err) = store.acknowledge_chat_update(&chat_id, &batch_id) {
                tracing::warn!(chat = %chat_id, error = %err, "outbox retirement failed");
            }
        });
        Ok(())
    }

    fn reject_update(&self, batch_id: &str) -> Result<(), String> {
        {
            let _pending = lock(&self.barrier.pending);
            self.store
                .reject_chat_update(&self.chat_id, batch_id)
                .map_err(|e| e.to_string())?;
            self.barrier.blocked.store(true, Ordering::Release);
        }
        self.barrier.wake.notify_one();
        Ok(())
    }

    fn park_undurable_updates(&self, updates: Vec<(String, Vec<u8>)>) {
        if updates.is_empty() {
            return;
        }
        {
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
        self.barrier.wake.notify_one();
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

async fn fetch_checkpoint_with_resume<F, Fut>(
    url: &str,
    mut get_token: F,
) -> Result<Vec<u8>, SyncError>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<String, SyncError>>,
{
    let mut got: Vec<u8> = Vec::new();
    let mut seen_etag: Option<String> = None;
    let mut last_failure = None;
    for _attempt in 0..4 {
        let _permit = zeron_sync::budget::shared()
            .http(zeron_sync::budget::Priority::Interactive)
            .await?;
        let token = get_token().await?;
        let mut request = crate::auth::http()
            .get(url)
            .bearer_auth(&token)
            .timeout(Duration::from_secs(300));
        if !got.is_empty() {
            if let Some(etag) = &seen_etag {
                request = request
                    .header("range", format!("bytes={}-", got.len()))
                    .header("if-range", etag);
            } else {
                got.clear();
            }
        }
        let response = match request.send().await {
            Ok(response) => response,
            Err(err) => {
                last_failure = Some(err.to_string());
                continue;
            }
        };
        let etag = response
            .headers()
            .get("etag")
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        match response.status().as_u16() {
            200 => {
                got.clear();
                seen_etag = etag;
            }
            206 => {
                if seen_etag.is_none() || etag != seen_etag {
                    got.clear();
                    seen_etag = None;
                    continue;
                }
            }
            416 if !got.is_empty() => {
                got.clear();
                seen_etag = None;
                continue;
            }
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
}

impl CheckpointFetcher for ChatHttp {
    fn fetch(&self) -> BoxFuture<'static, Result<Vec<u8>, SyncError>> {
        let bearer = self.bearer.clone();
        let url = urls::chat_checkpoint(&self.edge, &self.chat_id);
        Box::pin(async move {
            fetch_checkpoint_with_resume(&url, move || {
                let bearer = bearer.clone();
                async move { bearer.get().await }
            })
            .await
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
                return Err(zeron_sync::http_status_error(
                    "chat pull",
                    response.status(),
                    response.headers(),
                ));
            }
            Ok(response.bytes().await.map_err(http_err)?.to_vec())
        })
    }
}

async fn push_row_http<F, Fut>(url: &str, bytes: Vec<u8>, get_token: F) -> Result<String, SyncError>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = Result<String, SyncError>>,
{
    let _permit = zeron_sync::budget::shared()
        .http(zeron_sync::budget::Priority::Interactive)
        .await?;
    let token = get_token().await?;
    let response = crate::auth::http()
        .post(url)
        .bearer_auth(token)
        .body(bytes)
        .send()
        .await
        .map_err(http_err)?;
    if !response.status().is_success() {
        return Err(zeron_sync::http_status_error(
            "chat push",
            response.status(),
            response.headers(),
        ));
    }
    response.text().await.map_err(http_err)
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
        Box::pin(
            async move { push_row_http(&url, bytes, || async move { bearer.get().await }).await },
        )
    }
}

fn acked_upload_id(body: &str, expected: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(body)
        .ok()
        .and_then(|v| v.get("upload").and_then(|u| u.as_str()).map(|s| s == expected))
        .unwrap_or(false)
}

#[allow(clippy::too_many_arguments)]
async fn post_checkpoint_http<F, Fut>(
    checkpoint_url: &str,
    part_url: &str,
    commit_url: &str,
    device: &str,
    seq_covered: u64,
    frontier: Vec<u8>,
    snapshot: Vec<u8>,
    single_max: usize,
    part_bytes: usize,
    mut get_token: F,
) -> Result<(), ViewerCheckpointError>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<String, SyncError>>,
{
    let frontier_b64 = base64::engine::general_purpose::STANDARD.encode(&frontier);
    let len = snapshot.len();
    if len <= single_max {
        let _permit = zeron_sync::budget::shared()
            .http(zeron_sync::budget::Priority::Interactive)
            .await
            .map_err(|_| ViewerCheckpointError::Transient)?;
        let token = get_token()
            .await
            .map_err(|_| ViewerCheckpointError::Transient)?;
        let url = format!("{checkpoint_url}?seqCovered={seq_covered}&notify=1&device={device}");
        let response = crate::auth::http()
            .post(url)
            .bearer_auth(&token)
            .header("x-chat2-frontier", &frontier_b64)
            .timeout(Duration::from_secs(300))
            .body(snapshot)
            .send()
            .await
            .map_err(|_| ViewerCheckpointError::Transient)?;
        return match response.status().as_u16() {
            200..=299 => Ok(()),
            413 => Err(ViewerCheckpointError::TooLarge),
            409 => Err(ViewerCheckpointError::Conflict),
            _ => Err(ViewerCheckpointError::Transient),
        };
    }
    let upload = crate::new_id();
    for offset in (0..len).step_by(part_bytes) {
        let _permit = zeron_sync::budget::shared()
            .http(zeron_sync::budget::Priority::Interactive)
            .await
            .map_err(|_| ViewerCheckpointError::Transient)?;
        let token = get_token()
            .await
            .map_err(|_| ViewerCheckpointError::Transient)?;
        let end = (offset + part_bytes).min(len);
        let response = crate::auth::http()
            .post(format!("{part_url}?offset={offset}&upload={upload}"))
            .bearer_auth(&token)
            .timeout(Duration::from_secs(300))
            .body(snapshot[offset..end].to_vec())
            .send()
            .await
            .map_err(|_| ViewerCheckpointError::Transient)?;
        match response.status().as_u16() {
            200..=299 => {
                let body = response.text().await.unwrap_or_default();
                if !acked_upload_id(&body, &upload) {
                    return Err(ViewerCheckpointError::Transient);
                }
            }
            413 => return Err(ViewerCheckpointError::TooLarge),
            409 => return Err(ViewerCheckpointError::Conflict),
            _ => return Err(ViewerCheckpointError::Transient),
        }
    }
    let _permit = zeron_sync::budget::shared()
        .http(zeron_sync::budget::Priority::Interactive)
        .await
        .map_err(|_| ViewerCheckpointError::Transient)?;
    let token = get_token()
        .await
        .map_err(|_| ViewerCheckpointError::Transient)?;
    let url = format!(
        "{commit_url}?seqCovered={seq_covered}&staged={len}&upload={upload}&notify=1&device={device}"
    );
    let response = crate::auth::http()
        .post(url)
        .bearer_auth(&token)
        .header("x-chat2-frontier", &frontier_b64)
        .timeout(Duration::from_secs(300))
        .send()
        .await
        .map_err(|_| ViewerCheckpointError::Transient)?;
    match response.status().as_u16() {
        200..=299 => Ok(()),
        413 => Err(ViewerCheckpointError::TooLarge),
        409 => Err(ViewerCheckpointError::Conflict),
        _ => Err(ViewerCheckpointError::Transient),
    }
}

impl CheckpointPoster for ChatHttp {
    fn post_checkpoint(
        &self,
        seq_covered: u64,
        frontier: Vec<u8>,
        snapshot: Vec<u8>,
    ) -> BoxFuture<'static, Result<(), ViewerCheckpointError>> {
        let bearer = self.bearer.clone();
        let checkpoint_url = urls::chat_checkpoint(&self.edge, &self.chat_id);
        let part_url = urls::chat_checkpoint_upload_part(&self.edge, &self.chat_id);
        let commit_url = urls::chat_checkpoint_upload_commit(&self.edge, &self.chat_id);
        let device = urls::encode(&self.device_id);
        Box::pin(async move {
            post_checkpoint_http(
                &checkpoint_url,
                &part_url,
                &commit_url,
                &device,
                seq_covered,
                frontier,
                snapshot,
                VIEWER_CHECKPOINT_SINGLE_MAX,
                VIEWER_CHECKPOINT_PART_BYTES,
                move || {
                    let bearer = bearer.clone();
                    async move { bearer.get().await }
                },
            )
            .await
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
    fn apply_route(&self, route: &RelayRoute) -> bool {
        if lock(&self.applied).as_ref() == Some(route) {
            return false;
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
        true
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
    on_screen_since: Mutex<Option<std::time::Instant>>,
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
        let relayed = Arc::new(AtomicBool::new(
            deps.relay_layer && deps.route.generation >= RELAY_ROOM_GEN,
        ));
        let sink = Arc::new(ViewerSink {
            doc: Arc::downgrade(doc),
            store: deps.store.clone(),
            chat_id: chat_id.to_owned(),
            persister: persister.clone(),
            on_applied: deps.on_applied.clone(),
            relay: deps.relay_layer,
            relayed: relayed.clone(),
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
                relayed,
                defer_checkpoint: sink.defer_checkpoint.clone(),
                on_screen_since: Mutex::new(None),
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
        let publish_doc = Arc::downgrade(doc);
        let own_order = Mutex::new(OwnOpsOrder::new(doc.doc()));
        let shortcut = relay
            .as_ref()
            .map(|r| (r.handle.clone(), r.relayed.clone()));
        let local_updates = doc
            .doc()
            .subscribe_local_update(Box::new(move |bytes: &Vec<u8>| {
                let exported = match publish_doc.upgrade() {
                    Some(doc) => lock(&own_order).order(doc.doc(), bytes),
                    None if bytes.len() > zeron_sync::chat_client::MAX_PUSH_BYTES => {
                        CappedExport::NeedsCheckpoint {
                            blob: bytes.clone(),
                        }
                    }
                    None => CappedExport::Chunks(vec![bytes.clone()]),
                };
                publish_sink.handle_local_export(exported, shortcut.as_ref());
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

    pub(crate) fn set_route(&self, route: &RelayRoute) -> Option<Duration> {
        let relay = self.relay.as_ref()?;
        if relay.apply_route(route) && self.sink.barrier.blocked.load(Ordering::Acquire) {
            self.sink.barrier.wake.notify_one();
        }
        let guard = lock(&self.slot);
        let client = guard.client.as_ref()?;
        let mut seen = lock(&relay.on_screen_since);
        if !route.on_screen {
            *seen = None;
            return None;
        }
        let watched = seen.get_or_insert_with(std::time::Instant::now).elapsed();
        let waited = client.checkpoint_deferred_for()?.min(watched);
        let patience = if relay.handle.host_heard() { DEFER_PATIENCE } else { SILENT_HOST_PATIENCE };
        if route.host_online && waited < patience {
            return Some(patience - waited);
        }
        client.read_deferred_checkpoint();
        None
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
            let events = client.events();
            let room_status = {
                let Some(room) = weak.upgrade() else { return };
                let mut slot = lock(&room.slot);
                if slot.tearing_down {
                    crate::runtime::shared().spawn(client.shutdown());
                    return;
                }
                slot.client = Some(client);
                slot.has_unsent_durable = false;
                sink.release_checkpoint_barrier_locked(&slot);
                room.status.clone()
            };
            on_status();
            run_room_event_loop(
                sink,
                room_status,
                cancel,
                events,
                http,
                on_applied,
                on_status,
            )
            .await;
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

async fn run_room_event_loop(
    sink: Arc<ViewerSink>,
    status: Arc<RoomStatus>,
    cancel: CancellationToken,
    mut events: broadcast::Receiver<ChatEvent>,
    poster: Arc<dyn CheckpointPoster>,
    on_applied: Arc<dyn Fn() + Send + Sync>,
    on_status: Arc<dyn Fn() + Send + Sync>,
) {
    let mut pending_backoff = VIEWER_PENDING_RETRY_BASE;
    let mut pending_retry_at: Option<tokio::time::Instant> = None;
    let mut checkpoint_backoff = VIEWER_CHECKPOINT_RETRY_BASE;
    let mut checkpoint_retry_at: Option<tokio::time::Instant> = None;
    let mut checkpoint_task: Option<
        tokio::task::JoinHandle<(u64, VersionVector, usize, Result<(), ViewerCheckpointError>)>,
    > = None;

    let drain_pending = |sink: &ViewerSink,
                         retry_at: &mut Option<tokio::time::Instant>,
                         backoff: &mut Duration,
                         escalate: bool| {
        if !lock(&sink.barrier.pending).is_empty() {
            sink.release_checkpoint_barrier();
        }
        if lock(&sink.barrier.pending).is_empty() {
            *retry_at = None;
            *backoff = VIEWER_PENDING_RETRY_BASE;
        } else if escalate {
            *backoff = (*backoff * 2).min(VIEWER_PENDING_RETRY_CAP);
            *retry_at = Some(tokio::time::Instant::now() + *backoff);
        } else if retry_at.is_none() {
            *retry_at = Some(tokio::time::Instant::now() + *backoff);
        }
    };

    let start_checkpoint = |sink: &ViewerSink,
                            poster: &Arc<dyn CheckpointPoster>,
                            task: &mut Option<
                                tokio::task::JoinHandle<(
                                    u64,
                                    VersionVector,
                                    usize,
                                    Result<(), ViewerCheckpointError>,
                                )>,
                            >,
                            retry_at: &mut Option<tokio::time::Instant>,
                            backoff: &mut Duration| {
        if task.is_some() {
            return;
        }
        if let Some((seq_covered, vv, frontier, snapshot)) = sink.prepare_viewer_checkpoint() {
            *retry_at = None;
            let len = snapshot.len();
            let poster = poster.clone();
            *task = Some(tokio::spawn(async move {
                let res = poster.post_checkpoint(seq_covered, frontier, snapshot).await;
                (seq_covered, vv, len, res)
            }));
        } else if !sink.barrier.blocked.load(Ordering::Acquire) {
            *retry_at = None;
            *backoff = VIEWER_CHECKPOINT_RETRY_BASE;
        }
    };

    drain_pending(&sink, &mut pending_retry_at, &mut pending_backoff, false);
    start_checkpoint(
        &sink,
        &poster,
        &mut checkpoint_task,
        &mut checkpoint_retry_at,
        &mut checkpoint_backoff,
    );

    loop {
        tokio::select! {
            _ = cancel.cancelled() => {
                if let Some(task) = checkpoint_task.take() {
                    task.abort();
                }
                return;
            }
            done = async { checkpoint_task.as_mut().unwrap().await }, if checkpoint_task.is_some() => {
                checkpoint_task = None;
                match done {
                    Ok((seq_covered, vv, len, Ok(()))) => {
                        if let Some(client) = lock(&sink.slot).client.as_ref() {
                            client.note_checkpoint(seq_covered, len as u64);
                        }
                        *lock(&sink.barrier.checkpoint_too_large_vv) = None;
                        sink.retire_covered_rejections(&vv);
                        checkpoint_backoff = VIEWER_CHECKPOINT_RETRY_BASE;
                        checkpoint_retry_at = None;
                        drain_pending(&sink, &mut pending_retry_at, &mut pending_backoff, false);
                        start_checkpoint(
                            &sink,
                            &poster,
                            &mut checkpoint_task,
                            &mut checkpoint_retry_at,
                            &mut checkpoint_backoff,
                        );
                    }
                    Ok((_, vv, _, Err(ViewerCheckpointError::TooLarge))) => {
                        checkpoint_retry_at = None;
                        if !sink.park_checkpoint_too_large(vv) {
                            start_checkpoint(
                                &sink,
                                &poster,
                                &mut checkpoint_task,
                                &mut checkpoint_retry_at,
                                &mut checkpoint_backoff,
                            );
                        }
                    }
                    Ok((_, _, _, Err(ViewerCheckpointError::Conflict))) => {
                        if let Some(client) = lock(&sink.slot).client.as_ref() {
                            client.refresh_checkpoint();
                        }
                        if sink.barrier.blocked.load(Ordering::Acquire) {
                            checkpoint_retry_at = Some(tokio::time::Instant::now() + checkpoint_backoff);
                            checkpoint_backoff = (checkpoint_backoff * 2).min(VIEWER_CHECKPOINT_RETRY_CAP);
                        }
                    }
                    Ok((_, _, _, Err(ViewerCheckpointError::Transient))) | Err(_) => {
                        if sink.barrier.blocked.load(Ordering::Acquire) {
                            checkpoint_retry_at = Some(tokio::time::Instant::now() + checkpoint_backoff);
                            checkpoint_backoff = (checkpoint_backoff * 2).min(VIEWER_CHECKPOINT_RETRY_CAP);
                        }
                    }
                }
            }
            _ = sink.barrier.wake.notified() => {
                drain_pending(&sink, &mut pending_retry_at, &mut pending_backoff, false);
                if checkpoint_retry_at.is_none() {
                    start_checkpoint(
                        &sink,
                        &poster,
                        &mut checkpoint_task,
                        &mut checkpoint_retry_at,
                        &mut checkpoint_backoff,
                    );
                } else if !sink.barrier.blocked.load(Ordering::Acquire) {
                    checkpoint_retry_at = None;
                    checkpoint_backoff = VIEWER_CHECKPOINT_RETRY_BASE;
                }
            }
            _ = async { tokio::time::sleep_until(pending_retry_at.unwrap()).await }, if pending_retry_at.is_some() => {
                pending_retry_at = None;
                drain_pending(&sink, &mut pending_retry_at, &mut pending_backoff, true);
            }
            _ = async { tokio::time::sleep_until(checkpoint_retry_at.unwrap()).await }, if checkpoint_retry_at.is_some() => {
                checkpoint_retry_at = None;
                start_checkpoint(
                    &sink,
                    &poster,
                    &mut checkpoint_task,
                    &mut checkpoint_retry_at,
                    &mut checkpoint_backoff,
                );
            }
            event = events.recv() => {
                match event {
                    Ok(ChatEvent::Connected) => {
                        status.connected.store(true, Ordering::Release);
                        *lock(&status.last_failure) = None;
                        drain_pending(&sink, &mut pending_retry_at, &mut pending_backoff, false);
                        start_checkpoint(
                            &sink,
                            &poster,
                            &mut checkpoint_task,
                            &mut checkpoint_retry_at,
                            &mut checkpoint_backoff,
                        );
                        on_status();
                    }
                    Ok(ChatEvent::CaughtUp { .. }) => {
                        status.connected.store(true, Ordering::Release);
                        status.caught_up.store(true, Ordering::Release);
                        drain_pending(&sink, &mut pending_retry_at, &mut pending_backoff, false);
                        start_checkpoint(
                            &sink,
                            &poster,
                            &mut checkpoint_task,
                            &mut checkpoint_retry_at,
                            &mut checkpoint_backoff,
                        );
                        on_applied();
                        on_status();
                    }
                    Ok(ChatEvent::Disconnected) => {
                        status.connected.store(false, Ordering::Release);
                        on_status();
                    }
                    Ok(ChatEvent::Applied) => {
                        drain_pending(&sink, &mut pending_retry_at, &mut pending_backoff, false);
                        on_applied();
                    }
                    Ok(ChatEvent::PushRejected) => {
                        start_checkpoint(
                            &sink,
                            &poster,
                            &mut checkpoint_task,
                            &mut checkpoint_retry_at,
                            &mut checkpoint_backoff,
                        );
                    }
                    Ok(_) => {}
                    Err(broadcast::error::RecvError::Lagged(_)) => {
                        drain_pending(&sink, &mut pending_retry_at, &mut pending_backoff, false);
                        start_checkpoint(
                            &sink,
                            &poster,
                            &mut checkpoint_task,
                            &mut checkpoint_retry_at,
                            &mut checkpoint_backoff,
                        );
                        on_applied();
                    }
                    Err(broadcast::error::RecvError::Closed) => {
                        if let Some(task) = checkpoint_task.take() {
                            task.abort();
                        }
                        return;
                    }
                }
            }
        }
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
            relayed: Arc::new(AtomicBool::new(true)),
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
            on_screen_since: Mutex::new(None),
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

    struct MockCheckpointPoster {
        posts: Arc<Mutex<Vec<(u64, Vec<u8>, Vec<u8>)>>>,
        reject_413: Arc<AtomicBool>,
    }

    impl CheckpointPoster for MockCheckpointPoster {
        fn post_checkpoint(
            &self,
            seq_covered: u64,
            frontier: Vec<u8>,
            snapshot: Vec<u8>,
        ) -> BoxFuture<'static, Result<(), ViewerCheckpointError>> {
            let posts = self.posts.clone();
            let reject_413 = self.reject_413.clone();
            Box::pin(async move {
                posts.lock().unwrap().push((seq_covered, frontier, snapshot));
                if reject_413.load(Ordering::Acquire) {
                    Err(ViewerCheckpointError::TooLarge)
                } else {
                    Ok(())
                }
            })
        }
    }

    #[test]
    fn viewer_splits_oversized_multi_op_update_into_capped_causal_chunks() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(DocsStore::open(dir.path()).unwrap());
        let doc = Arc::new(SessionDoc::from_doc(loro::LoroDoc::new()));
        let mut sink = sink(store.clone(), &doc, "viewer-chunked");
        sink.relay = false;

        let mut own_order = OwnOpsOrder::new(doc.doc());
        let make_blob = |mut seed: u64| -> String {
            (0..450_000)
                .map(|_| {
                    seed ^= seed << 13;
                    seed ^= seed >> 7;
                    seed ^= seed << 17;
                    (33 + (seed % 90) as u8) as char
                })
                .collect()
        };
        let first_val = make_blob(0x1111_2222_3333_4444);
        let second_val = make_blob(0x5555_6666_7777_8888);
        let third_val = make_blob(0x9999_aaaa_bbbb_cccc);
        let map = doc.doc().get_map("parts");
        map.insert("a", first_val.as_str()).unwrap();
        map.insert("b", second_val.as_str()).unwrap();
        map.insert("c", third_val.as_str()).unwrap();
        doc.doc().commit();
        let raw = doc.doc().export(loro::ExportMode::all_updates()).unwrap();
        assert!(raw.len() > zeron_sync::chat_client::MAX_PUSH_BYTES);

        let exported = own_order.order(doc.doc(), &raw);
        assert!(matches!(exported, CappedExport::Chunks(ref c) if c.len() >= 2));
        sink.handle_local_export(exported, None);

        assert!(!sink.barrier.blocked.load(Ordering::Acquire));
        assert!(store.rejected_chat_updates("viewer-chunked").unwrap().is_empty());
        let uploadable = store
            .pending_uploadable_chat_updates("viewer-chunked")
            .unwrap();
        assert!(uploadable.len() >= 2);
        let restored = loro::LoroDoc::new();
        for (_, chunk) in uploadable {
            assert!(chunk.len() <= zeron_sync::chat_client::MAX_PUSH_BYTES);
            restored.import(&chunk).unwrap();
        }
        assert_eq!(
            restored
                .get_map("parts")
                .get("c")
                .unwrap()
                .into_value()
                .unwrap()
                .into_string()
                .unwrap()
                .as_ref(),
            third_val.as_str()
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn viewer_posts_checkpoint_for_indivisible_oversized_edit_in_non_relay_room() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(DocsStore::open(dir.path()).unwrap());
        let doc = Arc::new(SessionDoc::from_doc(loro::LoroDoc::new()));
        let mut s = sink(store.clone(), &doc, "viewer-non-relay-cp");
        s.relay = false;
        let sink = Arc::new(s);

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
        let events = client.events();
        lock(&sink.slot).client = Some(client);

        tokio::time::timeout(Duration::from_secs(5), async {
            while !lock(&sink.slot)
                .client
                .as_ref()
                .is_some_and(ChatClient::caught_up)
            {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("viewer should catch up");

        let posts = Arc::new(Mutex::new(Vec::new()));
        let reject_413 = Arc::new(AtomicBool::new(false));
        let poster = Arc::new(MockCheckpointPoster {
            posts: posts.clone(),
            reject_413: reject_413.clone(),
        });
        let cancel = CancellationToken::new();
        let status = Arc::new(RoomStatus::default());
        let loop_task = tokio::spawn(run_room_event_loop(
            sink.clone(),
            status,
            cancel.clone(),
            events,
            poster,
            Arc::new(|| {}),
            Arc::new(|| {}),
        ));

        let mut big = String::with_capacity(zeron_sync::chat_client::MAX_PUSH_BYTES + 200_000);
        for i in 0..70_000u32 {
            use std::fmt::Write;
            let _ = write!(&mut big, "{i:08x}-{}", i.wrapping_mul(2654435761));
        }
        doc.doc().get_text("t").insert(0, &big).unwrap();
        doc.doc().commit();
        let oversized_bytes = doc.doc().export(loro::ExportMode::all_updates()).unwrap();
        assert!(oversized_bytes.len() > zeron_sync::chat_client::MAX_PUSH_BYTES);

        let (_, small_bytes) = update("followup-after-oversized");
        sink.handle_local_update("oversized-o".into(), &oversized_bytes, None);
        sink.handle_local_update("small-s".into(), &small_bytes, None);

        tokio::time::timeout(Duration::from_secs(5), async {
            while sink.has_pending_pushes() || posts.lock().unwrap().is_empty() {
                tokio::time::sleep(Duration::from_millis(15)).await;
            }
        })
        .await
        .expect("non-relay viewer should post checkpoint and upload dependent edit");

        assert!(!sink.barrier.blocked.load(Ordering::Acquire));
        assert!(
            store
                .rejected_chat_updates("viewer-non-relay-cp")
                .unwrap()
                .is_empty()
        );
        assert_eq!(posts.lock().unwrap().len(), 1);
        let posted_snapshot = posts.lock().unwrap()[0].2.clone();
        let restored = loro::LoroDoc::new();
        restored.import(&posted_snapshot).unwrap();
        assert_eq!(restored.get_text("t").to_string(), big);

        cancel.cancel();
        let _ = loop_task.await;
        sink.teardown_flush();
        let pushed = server.await.unwrap();
        assert_eq!(pushed, vec!["small-s".to_string()]);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn viewer_drains_retry_queue_when_outbox_writes_recover_on_same_connection() {
        use futures::{SinkExt, StreamExt};
        use tokio_tungstenite::tungstenite::Message as WsMessage;
        use zeron_sync::chat_frames::{decode, encode, frame_type};

        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(DocsStore::open(dir.path()).unwrap());
        let doc = Arc::new(SessionDoc::from_doc(loro::LoroDoc::new()));
        let mut s = sink(store.clone(), &doc, "viewer-drain-recover");
        s.relay = false;
        let sink = Arc::new(s);

        let quota_sent = Arc::new(Notify::new());
        let quota_sent_srv = quota_sent.clone();
        let ack_lead = Arc::new(Notify::new());
        let ack_lead_srv = ack_lead.clone();

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let mut pushed = Vec::new();
            let (stream, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
            let mut seq = 0u64;
            let mut sent_quota = false;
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
                        let id = frame.header["batchId"].as_str().unwrap_or("").to_owned();
                        if id == "lead-0" && !sent_quota {
                            sent_quota = true;
                            let quota = encode(
                                frame_type::ERROR,
                                &serde_json::json!({
                                    "code": "quota",
                                    "message": "wait",
                                    "batchId": "lead-0"
                                }),
                                &[],
                            );
                            let _ = ws.send(WsMessage::Binary(quota)).await;
                            quota_sent_srv.notify_one();
                            ack_lead_srv.notified().await;
                            seq += 1;
                            let ack = encode(
                                frame_type::ACK,
                                &serde_json::json!({"batchId": "lead-0", "seq": seq}),
                                &[],
                            );
                            let _ = ws.send(WsMessage::Binary(ack)).await;
                        } else {
                            pushed.push(id.clone());
                            seq += 1;
                            let ack = encode(
                                frame_type::ACK,
                                &serde_json::json!({"batchId": id, "seq": seq}),
                                &[],
                            );
                            let _ = ws.send(WsMessage::Binary(ack)).await;
                            if pushed.iter().any(|b| b == "edit-b") {
                                break;
                            }
                        }
                    }
                    _ => {}
                }
            }
            pushed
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
        let events = client.events();
        lock(&sink.slot).client = Some(client);

        let cancel = CancellationToken::new();
        let status = Arc::new(RoomStatus::default());
        let poster = Arc::new(MockCheckpointPoster {
            posts: Arc::new(Mutex::new(Vec::new())),
            reject_413: Arc::new(AtomicBool::new(false)),
        });
        let loop_task = tokio::spawn(run_room_event_loop(
            sink.clone(),
            status,
            cancel.clone(),
            events,
            poster,
            Arc::new(|| {}),
            Arc::new(|| {}),
        ));

        let (_, lead_bytes) = update("lead");
        let (_, bytes_a) = update("edit-a");
        let (_, bytes_b) = update("edit-b");

        sink.handle_local_update("lead-0".into(), &lead_bytes, None);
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
                "CREATE TRIGGER fail_viewer_recover BEFORE INSERT ON chat_outbox \
                 BEGIN SELECT RAISE(FAIL, 'simulated outbox failure'); END;",
            )
            .unwrap();

        sink.handle_local_update("edit-a".into(), &bytes_a, None);
        sink.handle_local_update("edit-b".into(), &bytes_b, None);
        assert_eq!(lock(&sink.barrier.pending).len(), 1);
        assert_eq!(lock(&sink.barrier.pending)[0].batch_id, "edit-b");

        store
            .exec_sql_for_test("DROP TRIGGER fail_viewer_recover;")
            .unwrap();
        ack_lead.notify_one();

        let pushed = tokio::time::timeout(Duration::from_secs(5), server)
            .await
            .expect("edit-b must drain from viewer retry queue on same connection after SQLite recovers")
            .unwrap();
        assert_eq!(pushed, vec!["edit-a".to_string(), "edit-b".to_string()]);
        assert!(lock(&sink.barrier.pending).is_empty());

        cancel.cancel();
        let _ = loop_task.await;
        sink.teardown_flush();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn viewer_rechecks_doc_version_after_checkpoint_413() {
        use futures::{SinkExt, StreamExt};
        use tokio_tungstenite::tungstenite::Message as WsMessage;
        use zeron_sync::chat_frames::{decode, encode, frame_type};

        struct Gated413Poster {
            started_first: Arc<Notify>,
            release_first: Arc<Notify>,
            attempts: Arc<Mutex<Vec<Vec<u8>>>>,
        }

        impl CheckpointPoster for Gated413Poster {
            fn post_checkpoint(
                &self,
                _seq_covered: u64,
                frontier: Vec<u8>,
                _snapshot: Vec<u8>,
            ) -> BoxFuture<'static, Result<(), ViewerCheckpointError>> {
                let started_first = self.started_first.clone();
                let release_first = self.release_first.clone();
                let attempts = self.attempts.clone();
                Box::pin(async move {
                    let idx = {
                        let mut guard = attempts.lock().unwrap();
                        guard.push(frontier);
                        guard.len()
                    };
                    match idx {
                        1 => {
                            started_first.notify_one();
                            release_first.notified().await;
                            Err(ViewerCheckpointError::TooLarge)
                        }
                        2 => Err(ViewerCheckpointError::TooLarge),
                        _ => Ok(()),
                    }
                })
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(DocsStore::open(dir.path()).unwrap());
        let doc = Arc::new(SessionDoc::from_doc(loro::LoroDoc::new()));
        let mut s = sink(store.clone(), &doc, "viewer-413-recheck");
        s.relay = false;
        let sink = Arc::new(s);

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
            while let Some(Ok(msg)) = ws.next().await {
                let WsMessage::Binary(raw) = msg else { continue };
                let Some(frame) = decode(&raw) else { continue };
                match frame.kind {
                    frame_type::HELLO => {
                        let state = encode(
                            frame_type::STATE,
                            &serde_json::json!({
                                "headSeq": 0, "seqFloor": 0, "checkpointSeq": 0,
                                "checkpointSize": 0, "rowCount": 0, "rowBytes": 0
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
        let events = client.events();
        lock(&sink.slot).client = Some(client);

        let started_first = Arc::new(Notify::new());
        let release_first = Arc::new(Notify::new());
        let attempts = Arc::new(Mutex::new(Vec::new()));
        let poster = Arc::new(Gated413Poster {
            started_first: started_first.clone(),
            release_first: release_first.clone(),
            attempts: attempts.clone(),
        });
        let cancel = CancellationToken::new();
        let loop_task = tokio::spawn(run_room_event_loop(
            sink.clone(),
            Arc::new(RoomStatus::default()),
            cancel.clone(),
            events,
            poster,
            Arc::new(|| {}),
            Arc::new(|| {}),
        ));

        doc.doc().get_text("t").insert(0, "version-a").unwrap();
        doc.doc().commit();
        let bytes_a = doc.doc().export(loro::ExportMode::all_updates()).unwrap();
        let vv_a = doc.doc().oplog_vv().encode();
        sink.handle_oversized_update("oversized-a".into(), &bytes_a, None);

        tokio::time::timeout(Duration::from_secs(5), started_first.notified())
            .await
            .expect("first checkpoint upload must start");

        doc.doc().get_text("t").insert(9, "-version-b").unwrap();
        doc.doc().commit();
        let vv_b = doc.doc().oplog_vv().encode();
        sink.wake_checkpoint_if_parked_for_size();

        release_first.notify_one();

        tokio::time::timeout(Duration::from_secs(5), async {
            while attempts.lock().unwrap().len() < 2 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("version B must be tried immediately after version A returns 413");
        assert_eq!(attempts.lock().unwrap().as_slice(), &[vv_a, vv_b.clone()]);

        tokio::time::sleep(Duration::from_millis(80)).await;
        assert_eq!(attempts.lock().unwrap().len(), 2, "unchanged version B stays parked");
        assert_eq!(
            lock(&sink.barrier.checkpoint_too_large_vv)
                .as_ref()
                .map(VersionVector::encode),
            Some(vv_b)
        );

        doc.doc().get_text("t").insert(19, "-version-c").unwrap();
        doc.doc().commit();
        let vv_c = doc.doc().oplog_vv().encode();
        sink.wake_checkpoint_if_parked_for_size();

        tokio::time::timeout(Duration::from_secs(5), async {
            while sink.barrier.blocked.load(Ordering::Acquire) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("version C should succeed and release barrier");
        assert_eq!(attempts.lock().unwrap().len(), 3);
        assert_eq!(attempts.lock().unwrap()[2], vv_c);

        cancel.cancel();
        let _ = loop_task.await;
        sink.teardown_flush();
        server.abort();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn viewer_conflict_refreshes_checkpoint_merges_peer_edit_and_retries() {
        use futures::{SinkExt, StreamExt};
        use tokio_tungstenite::tungstenite::Message as WsMessage;
        use zeron_sync::chat_frames::{decode, encode, frame_type};

        struct SnapshotFetcher(Arc<Mutex<Option<Vec<u8>>>>);
        impl zeron_sync::chat_client::CheckpointFetcher for SnapshotFetcher {
            fn fetch(&self) -> BoxFuture<'static, Result<Vec<u8>, SyncError>> {
                let bytes = self.0.lock().unwrap().clone().unwrap_or_default();
                Box::pin(async move { Ok(bytes) })
            }
        }

        struct FrontierGuardPoster {
            server_frontier: Arc<Mutex<Vec<u8>>>,
            server_snapshot: Arc<Mutex<Option<Vec<u8>>>>,
            attempts: Arc<Mutex<Vec<Vec<u8>>>>,
        }

        impl CheckpointPoster for FrontierGuardPoster {
            fn post_checkpoint(
                &self,
                _seq_covered: u64,
                frontier: Vec<u8>,
                snapshot: Vec<u8>,
            ) -> BoxFuture<'static, Result<(), ViewerCheckpointError>> {
                let server_frontier = self.server_frontier.clone();
                let server_snapshot = self.server_snapshot.clone();
                let attempts = self.attempts.clone();
                Box::pin(async move {
                    attempts.lock().unwrap().push(frontier.clone());
                    let held = server_frontier.lock().unwrap().clone();
                    let next = VersionVector::decode(&frontier).unwrap();
                    let prev = VersionVector::decode(&held).unwrap();
                    if !next.includes_vv(&prev) {
                        return Err(ViewerCheckpointError::Conflict);
                    }
                    *server_frontier.lock().unwrap() = frontier;
                    *server_snapshot.lock().unwrap() = Some(snapshot);
                    Ok(())
                })
            }
        }

        let peer_a = loro::LoroDoc::new();
        peer_a.set_peer_id(101).unwrap();
        peer_a.get_text("peer_a").insert(0, "peer-a-oversized").unwrap();
        peer_a.commit();
        let peer_a_snapshot = peer_a.export(loro::ExportMode::Snapshot).unwrap();
        let peer_a_frontier = peer_a.oplog_vv().encode();

        let server_frontier = Arc::new(Mutex::new(Vec::<u8>::new()));
        let server_snapshot = Arc::new(Mutex::new(None::<Vec<u8>>));
        let server_frontier_srv = server_frontier.clone();
        let server_snapshot_srv = server_snapshot.clone();

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else { return };
                let sf = server_frontier_srv.clone();
                let ss = server_snapshot_srv.clone();
                tokio::spawn(async move {
                    let Ok(mut ws) = tokio_tungstenite::accept_async(stream).await else { return };
                    while let Some(Ok(msg)) = ws.next().await {
                        let WsMessage::Binary(raw) = msg else { continue };
                        let Some(frame) = decode(&raw) else { continue };
                        match frame.kind {
                            frame_type::HELLO => {
                                let frontier = sf.lock().unwrap().clone();
                                let cp_size = ss.lock().unwrap().as_ref().map_or(0, Vec::len);
                                let state = encode(
                                    frame_type::STATE,
                                    &serde_json::json!({
                                        "headSeq": 0, "seqFloor": 0, "checkpointSeq": 0,
                                        "checkpointSize": cp_size, "rowCount": 0, "rowBytes": 0
                                    }),
                                    &frontier,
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
                            _ => {}
                        }
                    }
                });
            }
        });

        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(DocsStore::open(dir.path()).unwrap());
        let doc = Arc::new(SessionDoc::from_doc(loro::LoroDoc::new()));
        doc.doc().set_peer_id(202).unwrap();
        let mut s = sink(store.clone(), &doc, "viewer-conflict-merge");
        s.relay = false;
        let sink = Arc::new(s);

        let client = ChatClient::connect(
            &format!("ws://{addr}"),
            sink.clone(),
            Arc::new(SnapshotFetcher(server_snapshot.clone())),
            "viewer-b",
            0,
        )
        .await
        .unwrap();
        let events = client.events();
        lock(&sink.slot).client = Some(client);

        *server_frontier.lock().unwrap() = peer_a_frontier.clone();
        *server_snapshot.lock().unwrap() = Some(peer_a_snapshot);

        let attempts = Arc::new(Mutex::new(Vec::new()));
        let poster = Arc::new(FrontierGuardPoster {
            server_frontier: server_frontier.clone(),
            server_snapshot: server_snapshot.clone(),
            attempts: attempts.clone(),
        });
        let cancel = CancellationToken::new();
        let loop_task = tokio::spawn(run_room_event_loop(
            sink.clone(),
            Arc::new(RoomStatus::default()),
            cancel.clone(),
            events,
            poster,
            Arc::new(|| {}),
            Arc::new(|| {}),
        ));

        doc.doc().get_text("peer_b").insert(0, "viewer-b-oversized").unwrap();
        doc.doc().commit();
        let bytes_b = doc.doc().export(loro::ExportMode::all_updates()).unwrap();
        sink.handle_oversized_update("oversized-b".into(), &bytes_b, None);

        tokio::time::timeout(Duration::from_secs(5), async {
            while sink.barrier.blocked.load(Ordering::Acquire) {
                tokio::time::sleep(Duration::from_millis(15)).await;
            }
        })
        .await
        .expect("viewer B must merge peer A checkpoint on 409 conflict and retry with merged frontier");

        assert!(attempts.lock().unwrap().len() >= 2);
        let merged = server_snapshot.lock().unwrap().clone().unwrap();
        let restored = loro::LoroDoc::new();
        restored.import(&merged).unwrap();
        assert_eq!(restored.get_text("peer_a").to_string(), "peer-a-oversized");
        assert_eq!(restored.get_text("peer_b").to_string(), "viewer-b-oversized");
        assert!(
            store
                .rejected_chat_updates("viewer-conflict-merge")
                .unwrap()
                .is_empty()
        );

        cancel.cancel();
        let _ = loop_task.await;
        sink.teardown_flush();
        server.abort();
    }

    #[test]
    fn viewer_excludes_retiring_acknowledged_batch_from_prefix_replay() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(DocsStore::open(dir.path()).unwrap());
        let doc = Arc::new(SessionDoc::from_doc(loro::LoroDoc::new()));
        let s = sink(store.clone(), &doc, "viewer-retiring-filter");
        let (_, lead_bytes) = update("lead");
        let (_, next_bytes) = update("next");
        store
            .enqueue_chat_update("viewer-retiring-filter", "lead-0", &lead_bytes)
            .unwrap();
        store
            .enqueue_chat_update("viewer-retiring-filter", "next-1", &next_bytes)
            .unwrap();

        {
            let mut retiring = lock(&s.barrier.retiring);
            retiring.counts.insert("lead-0".into(), 1);
        }

        let ids: Vec<String> = s
            .pending_updates()
            .unwrap()
            .into_iter()
            .map(|(id, _)| id)
            .collect();
        assert_eq!(ids, vec!["next-1".to_string()]);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn viewer_checkpoint_resume_discards_stale_prefix_when_replaced_at_same_seq() {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

        let first = vec![0x11u8; 64];
        let replacement = vec![0x22u8; 96];
        let first_srv = first.clone();
        let replacement_srv = replacement.clone();
        let seen_if_ranges = Arc::new(Mutex::new(Vec::<Option<String>>::new()));
        let seen_if_ranges_srv = seen_if_ranges.clone();

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            for attempt in 0..2 {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut buf = vec![0u8; 4096];
                let n = stream.read(&mut buf).await.unwrap();
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                let if_range = req.lines().find_map(|line| {
                    let lower = line.to_ascii_lowercase();
                    lower
                        .strip_prefix("if-range:")
                        .map(|_| line.split_once(':').map(|(_, v)| v.trim().to_owned()).unwrap())
                });
                seen_if_ranges_srv.lock().unwrap().push(if_range.clone());
                if attempt == 0 {
                    let head = format!(
                        "HTTP/1.1 200 OK\r\ncontent-length: {}\r\netag: \"1\"\r\nx-chat2-checkpoint-seq: 5\r\nconnection: close\r\n\r\n",
                        first_srv.len()
                    );
                    let _ = stream.write_all(head.as_bytes()).await;
                    let _ = stream.write_all(&first_srv[..24]).await;
                    let _ = stream.shutdown().await;
                } else {
                    assert_eq!(if_range.as_deref(), Some("\"1\""));
                    let head = format!(
                        "HTTP/1.1 200 OK\r\ncontent-length: {}\r\netag: \"2\"\r\nx-chat2-checkpoint-seq: 5\r\nconnection: close\r\n\r\n",
                        replacement_srv.len()
                    );
                    let _ = stream.write_all(head.as_bytes()).await;
                    let _ = stream.write_all(&replacement_srv).await;
                    let _ = stream.shutdown().await;
                }
            }
        });

        let url = format!("http://{addr}/chat2/same-seq-resume/checkpoint");
        let fetched = fetch_checkpoint_with_resume(&url, || async { Ok("token".to_owned()) })
            .await
            .unwrap();
        server.await.unwrap();
        assert_eq!(fetched, replacement);
        assert_eq!(
            seen_if_ranges.lock().unwrap().as_slice(),
            &[None, Some("\"1\"".to_string())]
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn viewer_posts_checkpoint_in_gen2_stored_room_on_relay_capable_edge_with_host_offline() {
        use futures::{SinkExt, StreamExt};
        use tokio_tungstenite::tungstenite::Message as WsMessage;
        use zeron_sync::chat_frames::{decode, encode, frame_type};

        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(DocsStore::open(dir.path()).unwrap());
        let doc = Arc::new(SessionDoc::from_doc(loro::LoroDoc::new()));
        let mut s = sink(store.clone(), &doc, "viewer-gen2-relay-edge");
        s.relay = true;
        s.relayed = Arc::new(AtomicBool::new(false));
        let sink = Arc::new(s);

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let mut pushed = Vec::new();
            let (stream, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
            let mut seq = 0u64;
            while let Some(Ok(msg)) = ws.next().await {
                let WsMessage::Binary(raw) = msg else { continue };
                let Some(frame) = decode(&raw) else { continue };
                match frame.kind {
                    frame_type::HELLO => {
                        let state = encode(
                            frame_type::STATE,
                            &serde_json::json!({
                                "headSeq": 0, "seqFloor": 0, "checkpointSeq": 0,
                                "checkpointSize": 0, "rowCount": 0, "rowBytes": 0,
                                "relay": 1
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
                        let id = frame.header["batchId"].as_str().unwrap_or("").to_owned();
                        pushed.push(id.clone());
                        seq += 1;
                        let ack = encode(
                            frame_type::ACK,
                            &serde_json::json!({"batchId": id, "seq": seq}),
                            &[],
                        );
                        let _ = ws.send(WsMessage::Binary(ack)).await;
                    }
                    _ => {}
                }
            }
            pushed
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
        let events = client.events();
        lock(&sink.slot).client = Some(client);

        let posts = Arc::new(Mutex::new(Vec::new()));
        let poster = Arc::new(MockCheckpointPoster {
            posts: posts.clone(),
            reject_413: Arc::new(AtomicBool::new(false)),
        });
        let cancel = CancellationToken::new();
        let loop_task = tokio::spawn(run_room_event_loop(
            sink.clone(),
            Arc::new(RoomStatus::default()),
            cancel.clone(),
            events,
            poster,
            Arc::new(|| {}),
            Arc::new(|| {}),
        ));

        let mut big = String::with_capacity(zeron_sync::chat_client::MAX_PUSH_BYTES + 200_000);
        for i in 0..70_000u32 {
            use std::fmt::Write;
            let _ = write!(&mut big, "{i:08x}-{}", i.wrapping_mul(2654435761));
        }
        doc.doc().get_text("t").insert(0, &big).unwrap();
        doc.doc().commit();
        let oversized_bytes = doc.doc().export(loro::ExportMode::all_updates()).unwrap();
        assert!(oversized_bytes.len() > zeron_sync::chat_client::MAX_PUSH_BYTES);

        let (_, small_bytes) = update("followup-in-gen2");
        sink.handle_local_update("oversized-gen2".into(), &oversized_bytes, None);
        sink.handle_local_update("small-gen2".into(), &small_bytes, None);

        tokio::time::timeout(Duration::from_secs(5), async {
            while sink.has_pending_pushes() || posts.lock().unwrap().is_empty() {
                tokio::time::sleep(Duration::from_millis(15)).await;
            }
        })
        .await
        .expect("gen-2 stored room on relay-capable edge must recover via viewer checkpoint");

        assert!(!sink.barrier.blocked.load(Ordering::Acquire));
        assert_eq!(posts.lock().unwrap().len(), 1);
        cancel.cancel();
        let _ = loop_task.await;
        sink.teardown_flush();
        let pushed = server.await.unwrap();
        assert_eq!(pushed, vec!["small-gen2".to_string()]);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn viewer_multipart_aborts_before_writing_part_zero_when_edge_lacks_upload_id_support() {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

        let heard = Arc::new(Mutex::new(Vec::<String>::new()));
        let heard_srv = heard.clone();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else { return };
                let heard_srv = heard_srv.clone();
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 65536];
                    let Ok(n) = stream.read(&mut buf).await else { return };
                    let head = String::from_utf8_lossy(&buf[..n]).to_string();
                    let mut parts = head.split_whitespace();
                    let method = parts.next().unwrap_or_default().to_owned();
                    let target = parts.next().unwrap_or_default().to_owned();
                    heard_srv.lock().unwrap().push(format!("{method} {target}"));
                    let reply = if target.contains("/checkpoint-upload-part")
                        || target.contains("/checkpoint-upload-commit")
                    {
                        "HTTP/1.1 404 Not Found\r\ncontent-length: 9\r\nconnection: close\r\n\r\nnot found".to_owned()
                    } else {
                        let body = r#"{"ok":true,"staged":16}"#;
                        format!(
                            "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                            body.len()
                        )
                    };
                    let _ = stream.write_all(reply.as_bytes()).await;
                });
            }
        });

        let cp_url = format!("http://{addr}/chat2/legacy-edge/checkpoint");
        let part_url = format!("http://{addr}/chat2/legacy-edge/checkpoint-upload-part");
        let commit_url = format!("http://{addr}/chat2/legacy-edge/checkpoint-upload-commit");
        let result = post_checkpoint_http(
            &cp_url,
            &part_url,
            &commit_url,
            "viewer-1",
            3,
            vec![1, 1, 20],
            vec![7u8; 40],
            16,
            16,
            || async { Ok("token".to_owned()) },
        )
        .await;
        assert_eq!(result, Err(ViewerCheckpointError::Transient));
        let requests = heard.lock().unwrap().clone();
        assert_eq!(requests.len(), 1);
        assert!(requests[0].starts_with("POST /chat2/legacy-edge/checkpoint-upload-part?offset=0&upload="));
        server.abort();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn viewer_checkpoint_resume_restarts_from_zero_when_old_edge_omits_etag() {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

        let first = vec![0x11u8; 64];
        let replacement = vec![0x22u8; 96];
        let first_srv = first.clone();
        let replacement_srv = replacement.clone();
        let seen_ranges = Arc::new(Mutex::new(Vec::<Option<String>>::new()));
        let seen_ranges_srv = seen_ranges.clone();

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            for attempt in 0..2 {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut buf = vec![0u8; 4096];
                let n = stream.read(&mut buf).await.unwrap();
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                let range = req.lines().find_map(|line| {
                    line.to_ascii_lowercase()
                        .strip_prefix("range:")
                        .map(|_| line.split_once(':').map(|(_, v)| v.trim().to_owned()).unwrap())
                });
                seen_ranges_srv.lock().unwrap().push(range);
                if attempt == 0 {
                    let head = format!(
                        "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nx-chat2-checkpoint-seq: 5\r\nconnection: close\r\n\r\n",
                        first_srv.len()
                    );
                    let _ = stream.write_all(head.as_bytes()).await;
                    let _ = stream.write_all(&first_srv[..24]).await;
                    let _ = stream.shutdown().await;
                } else {
                    let head = format!(
                        "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nx-chat2-checkpoint-seq: 5\r\nconnection: close\r\n\r\n",
                        replacement_srv.len()
                    );
                    let _ = stream.write_all(head.as_bytes()).await;
                    let _ = stream.write_all(&replacement_srv).await;
                    let _ = stream.shutdown().await;
                }
            }
        });

        let url = format!("http://{addr}/chat2/old-edge-no-etag/checkpoint");
        let fetched = fetch_checkpoint_with_resume(&url, || async { Ok("token".to_owned()) })
            .await
            .unwrap();
        server.await.unwrap();
        assert_eq!(fetched, replacement);
        assert_eq!(seen_ranges.lock().unwrap().as_slice(), &[None, None]);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn chat_http_push_maps_overloaded_503_and_429_retry_after_to_throttled() {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let replies = [
                "HTTP/1.1 503 Service Unavailable\r\ncontent-type: application/json\r\nretry-after: 5\r\ncontent-length: 22\r\nconnection: close\r\n\r\n{\"error\":\"overloaded\"}",
                "HTTP/1.1 429 Too Many Requests\r\ncontent-type: application/json\r\nretry-after: 7\r\ncontent-length: 17\r\nconnection: close\r\n\r\n{\"error\":\"quota\"}",
            ];
            for reply in replies {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut buf = vec![0u8; 4096];
                let _ = stream.read(&mut buf).await;
                let _ = stream.write_all(reply.as_bytes()).await;
                let _ = stream.shutdown().await;
            }
        });

        let url = format!("http://{addr}/chat2/chat-overload/rows?batchId=b1&device=dev-1");
        let err503 = push_row_http(&url, vec![1, 2, 3], || async {
            Ok("test-token".to_owned())
        })
        .await
        .unwrap_err();
        assert!(matches!(
            err503,
            SyncError::Throttled {
                retry_after: Some(d),
                ..
            } if d == Duration::from_secs(5)
        ));

        let err429 = push_row_http(&url, vec![4, 5, 6], || async {
            Ok("test-token".to_owned())
        })
        .await
        .unwrap_err();
        assert!(matches!(
            err429,
            SyncError::Throttled {
                retry_after: Some(d),
                ..
            } if d == Duration::from_secs(7)
        ));

        server.await.unwrap();
    }
}
