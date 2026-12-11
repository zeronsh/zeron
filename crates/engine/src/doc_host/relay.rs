use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::Duration;

use tokio::time::Instant;
use tokio_util::sync::CancellationToken;
use zeron_proto::relay_gen::{RELAY_ROOM_GEN, STORED_ROOM_GEN};
use zeron_sync::chat_relay::{RelayEvent, RelayHandle, RelayPolicy};

use super::{ChatDocHandle, DocHost, lock};

pub(super) const HEAL_REASON: &str = "relay-heal";

const MAINTENANCE_TICK: Duration = Duration::from_secs(1);
const MODE_REFRESH: Duration = Duration::from_secs(10);
const LEGACY_HOLD: Duration = Duration::from_secs(600);
const CLOUD_QUIET: Duration = Duration::from_secs(3);
const CLOUD_MIN_GAP: Duration = Duration::from_secs(10);
const CLOUD_MAX_GAP: Duration = Duration::from_secs(60);
const SLEEP_CHECKPOINT_WAIT: Duration = Duration::from_secs(20);
const CHECKPOINT_RETRY_MIN: Duration = Duration::from_secs(2);
const CHECKPOINT_RETRY_MAX: Duration = Duration::from_secs(300);
const LINGER_AFTER_PEER: Duration = Duration::from_secs(15);
const RELAY_SNAPSHOT_LIMIT: usize = 24 * 1024 * 1024;

pub fn relay_layer_enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| relay_layer_on(std::env::var("ZERON_RELAY_LAYER").ok().as_deref()))
}

pub fn relay_layer_on(flag: Option<&str>) -> bool {
    flag.is_none_or(|flag| flag == "1")
}

#[derive(Default)]
struct CheckpointBackoff {
    wait: Duration,
    until: Option<Instant>,
}

#[derive(Default)]
struct Unretired {
    ids: Vec<String>,
    settled: usize,
}

#[derive(Default)]
struct Journal {
    newest: i64,
    settled: i64,
}

pub(crate) struct ChatRelayState {
    pub(super) relay: RelayHandle,
    relaying: AtomicBool,
    hosting: AtomicBool,
    heal_owed: AtomicBool,
    healed: AtomicBool,
    room_offered: AtomicBool,
    mode_epoch: AtomicU64,
    checkpoint_backoff: Mutex<CheckpointBackoff>,
    legacy_until: Mutex<Option<Instant>>,
    unretired: Mutex<Unretired>,
    commits: AtomicU64,
    checkpointed: Mutex<Option<(loro::VersionVector, Instant)>>,
    caught_up: AtomicBool,
    relayed_here: AtomicBool,
    too_large: AtomicBool,
    journal: Mutex<Journal>,
    heal_version: Mutex<Option<loro::VersionVector>>,
    heal_claims: AtomicBool,
    stirred: tokio::sync::Notify,
}

impl ChatRelayState {
    pub(super) fn new(relay: RelayHandle) -> Arc<Self> {
        Arc::new(Self {
            relay,
            relaying: AtomicBool::new(false),
            hosting: AtomicBool::new(false),
            heal_owed: AtomicBool::new(false),
            healed: AtomicBool::new(false),
            room_offered: AtomicBool::new(true),
            mode_epoch: AtomicU64::new(0),
            checkpoint_backoff: Mutex::new(CheckpointBackoff::default()),
            legacy_until: Mutex::new(None),
            unretired: Mutex::new(Unretired::default()),
            commits: AtomicU64::new(0),
            checkpointed: Mutex::new(None),
            caught_up: AtomicBool::new(false),
            relayed_here: AtomicBool::new(false),
            too_large: AtomicBool::new(false),
            journal: Mutex::new(Journal::default()),
            heal_version: Mutex::new(None),
            heal_claims: AtomicBool::new(true),
            stirred: tokio::sync::Notify::new(),
        })
    }

    pub(super) fn relaying(&self) -> bool {
        self.relaying.load(Ordering::Acquire)
    }

    pub(super) fn caught_up(&self) -> bool {
        self.caught_up.load(Ordering::Acquire)
    }

    pub(super) fn checkpoint_refused(&self, status: u16, body: &str, handle: Option<&ChatDocHandle>) {
        if status == 413 {
            self.too_large.store(true, Ordering::Release);
        } else if status == 409 && body.contains("stale") {
            self.caught_up.store(false, Ordering::Release);
            if let Some(handle) = handle
                && let Some(client) = &*lock(&handle.chat2)
            {
                client.redial();
            }
        }
    }

    fn retirable_journal(&self, saved: bool) -> Option<i64> {
        let mut journal = lock(&self.journal);
        let through = (saved && journal.settled > 0).then_some(journal.settled);
        if through.is_some() {
            journal.settled = 0;
        }
        if journal.settled == 0 && journal.newest > 0 {
            journal.settled = journal.newest;
            journal.newest = 0;
        }
        through
    }

    fn retirable(&self, saved: bool) -> Vec<String> {
        let mut unretired = lock(&self.unretired);
        let settled = unretired.settled;
        let retired = if saved { unretired.ids.drain(..settled).collect() } else { Vec::new() };
        unretired.settled = unretired.ids.len();
        retired
    }

    pub(crate) fn uploadable(&self, pending: Vec<(String, Vec<u8>)>) -> Vec<(String, Vec<u8>)> {
        if self.holds_uploads() {
            return Vec::new();
        }
        let unretired = lock(&self.unretired);
        pending
            .into_iter()
            .filter(|(id, _)| !unretired.ids.contains(id))
            .collect()
    }

    fn holds_uploads(&self) -> bool {
        self.hosting.load(Ordering::Acquire)
            && (self.relaying()
                || (self.heal_owed.load(Ordering::Acquire)
                    && !self.healed.load(Ordering::Acquire)
                    && !self.refused_as_too_large()))
    }

    pub(super) fn adopt_unrelayed(&self, pending: Vec<(String, Vec<u8>)>) -> usize {
        if !self.relaying() {
            return 0;
        }
        let mut unretired = lock(&self.unretired);
        let mut adopted = 0;
        for (id, bytes) in pending {
            if !unretired.ids.contains(&id) {
                self.relay.local_update(bytes, true);
                unretired.ids.push(id);
                adopted += 1;
            }
        }
        adopted
    }

    pub(crate) fn republishes_queue_rows(&self) -> bool {
        self.hosting.load(Ordering::Acquire) && !self.relaying()
    }

    pub(crate) fn is_hosting(&self) -> bool {
        self.hosting.load(Ordering::Acquire)
    }

    pub(super) fn mark_caught_up(&self) {
        self.caught_up.store(true, Ordering::Release);
    }

    pub(super) fn publish_local(&self, batch_id: &str, bytes: &[u8]) -> bool {
        self.commits.fetch_add(1, Ordering::Relaxed);
        let relaying = self.relaying();
        self.relay.local_update(bytes.to_vec(), relaying);
        if relaying {
            lock(&self.unretired).ids.push(batch_id.to_string());
        }
        self.stirred.notify_one();
        relaying
    }

    pub(super) fn publish_oversized_local(&self, bytes: &[u8]) {
        self.commits.fetch_add(1, Ordering::Relaxed);
        let relaying = self.relaying();
        self.relay.local_update(bytes.to_vec(), relaying);
        self.stirred.notify_one();
    }

    fn settled(&self) -> bool {
        lock(&self.unretired).ids.is_empty() && {
            let journal = lock(&self.journal);
            journal.newest == 0 && journal.settled == 0
        }
    }

    pub(super) fn checkpoint_landed(&self, version: loro::VersionVector, reason: &str, epoch: u64) {
        *lock(&self.checkpointed) = Some((version, Instant::now()));
        *lock(&self.checkpoint_backoff) = CheckpointBackoff::default();
        if reason == HEAL_REASON && epoch == self.mode_epoch() && !self.relaying() {
            self.heal_owed.store(false, Ordering::Release);
            self.healed.store(true, Ordering::Release);
        }
    }

    pub(super) fn heal_claim(&self) -> Option<loro::VersionVector> {
        if !self.heal_claims.load(Ordering::Acquire) {
            return None;
        }
        lock(&self.heal_version).clone()
    }

    pub(super) fn heal_claim_answered(&self, answer: crate::chat2_checkpoint::HealClaim, epoch: u64) {
        use crate::chat2_checkpoint::HealClaim;
        match answer {
            HealClaim::Healed if epoch == self.mode_epoch() && !self.relaying() => {
                self.heal_owed.store(false, Ordering::Release);
                self.healed.store(true, Ordering::Release);
            }
            HealClaim::Unsupported => self.heal_claims.store(false, Ordering::Release),
            _ => {}
        }
    }

    pub(super) fn mode_epoch(&self) -> u64 {
        self.mode_epoch.load(Ordering::Acquire)
    }

    pub(super) fn checkpoint_failed(&self) {
        let mut backoff = lock(&self.checkpoint_backoff);
        backoff.wait = (backoff.wait * 2).clamp(CHECKPOINT_RETRY_MIN, CHECKPOINT_RETRY_MAX);
        backoff.until = Some(Instant::now() + backoff.wait);
    }

    pub(super) fn refused_as_too_large(&self) -> bool {
        self.too_large.load(Ordering::Acquire)
    }

    pub(super) fn checkpoint_may_run(&self) -> bool {
        lock(&self.checkpoint_backoff).until.is_none_or(|until| Instant::now() >= until)
    }

    fn checkpoint_covers(&self, version: &loro::VersionVector) -> bool {
        lock(&self.checkpointed)
            .as_ref()
            .is_some_and(|(reached, _)| reached.includes_vv(version))
    }
}

impl ChatDocHandle {
    pub(super) fn relay_lets_socket_close(&self) -> bool {
        let Some(state) = lock(&self.relay).clone() else {
            return true;
        };
        if state.too_large.load(Ordering::Acquire) {
            return !state.relay.recently_active(LINGER_AFTER_PEER);
        }
        if state.relay.recently_active(LINGER_AFTER_PEER) || state.heal_owed.load(Ordering::Acquire) {
            return false;
        }
        !(state.relaying()
            && crate::runner::session().is_some()
            && !state.checkpoint_covers(&self.doc.doc().oplog_vv()))
    }

    pub(crate) fn note_journaled(&self, ordinal: i64) {
        if let Some(state) = &*lock(&self.relay) {
            lock(&state.journal).newest = ordinal;
            state.stirred.notify_one();
        }
    }
}

impl DocHost {
    pub(super) fn relay_state_for(
        &self,
        handle: &Weak<ChatDocHandle>,
        device: &str,
        sink: Arc<dyn zeron_sync::chat_client::ChatDocSink>,
    ) -> Option<Arc<ChatRelayState>> {
        let handle = handle.upgrade()?;
        let state = lock(&handle.relay)
            .get_or_insert_with(|| {
                let state = ChatRelayState::new(RelayHandle::spawn(device, sink, RelayPolicy::default()));
                if let Ok((_, newest)) = self.inner.store.pending_chat_inbox(&handle.chat_id) {
                    lock(&state.journal).newest = newest;
                }
                state
            })
            .clone();
        self.refresh_relay_mode(&handle, &state);
        Some(state)
    }

    pub(super) fn spawn_relay_maintenance(
        &self,
        handle: &Arc<ChatDocHandle>,
        state: Arc<ChatRelayState>,
        cancel: CancellationToken,
    ) {
        let host = self.clone();
        let weak = Arc::downgrade(handle);
        self.spawn_sync_worker(cancel, async move {
            let mut events = state.relay.events();
            let mut next_tick = Instant::now();
            let mut resting = false;
            let mut adopt_owed = true;
            let mut last_refresh: Option<Instant> = None;
            let mut last_room = None;
            let mut last_commits = 0u64;
            let mut last_commit_at = Instant::now();
            loop {
                tokio::select! {
                    _ = state.stirred.notified(), if resting => {
                        resting = false;
                        next_tick = Instant::now();
                    }
                    event = events.recv() => {
                        let Some(handle) = weak.upgrade() else { return };
                        if matches!(event, Ok(RelayEvent::LegacyPeer)) {
                            *lock(&state.legacy_until) = Some(Instant::now() + legacy_hold());
                            host.refresh_relay_mode(&handle, &state);
                            last_refresh = Some(Instant::now());
                        }
                    }
                    _ = tokio::time::sleep_until(next_tick) => {
                        let Some(handle) = weak.upgrade() else { return };
                        let now = Instant::now();
                        let room = lock(&handle.chat2).as_ref().and_then(|c| c.relay_answer());
                        let was_relaying = state.relaying();
                        if room != last_room || last_refresh.is_none_or(|at| now - at >= MODE_REFRESH) {
                            last_room = room;
                            last_refresh = Some(now);
                            host.refresh_relay_mode(&handle, &state);
                            adopt_owed = true;
                        }
                        adopt_owed |= state.relaying() != was_relaying;
                        if state.relaying()
                            && std::mem::take(&mut adopt_owed)
                            && let Ok(pending) = host
                                .inner
                                .store
                                .pending_non_rejected_chat_updates(&handle.chat_id)
                            && !pending.is_empty()
                        {
                            let adopted = state.adopt_unrelayed(pending);
                            if adopted > 0 {
                                tracing::info!(chat = %handle.chat_id, adopted, "chat relay: relayed commits left from before a restart");
                            }
                        }
                        let saved = handle.persistence.as_ref().is_some_and(|p| p.is_clean());
                        let retired = state.retirable(saved);
                        if let Err(err) = host
                            .inner
                            .store
                            .retire_non_rejected_chat_updates(&handle.chat_id, &retired)
                        {
                            tracing::warn!(%err, "chat relay: outbox retirement failed");
                        }
                        if let Some(through) = state.retirable_journal(saved)
                            && let Err(err) = host.inner.store.retire_chat_inbox(&handle.chat_id, through)
                        {
                            tracing::warn!(%err, "chat relay: journal retirement failed");
                        }
                        if !state.caught_up()
                            && lock(&handle.chat2)
                                .as_ref()
                                .is_some_and(|client| client.caught_up() && client.stats().server_known)
                        {
                            state.caught_up.store(true, Ordering::Release);
                        }

                        if state.heal_owed.load(Ordering::Acquire) {
                            host.spawn_chat2_checkpoint(&handle, HEAL_REASON);
                        }

                        let commits = state.commits.load(Ordering::Relaxed);
                        if commits != last_commits {
                            last_commits = commits;
                            last_commit_at = now;
                        }
                        if state.relaying() && crate::runner::session().is_some() {
                            host.cloud_checkpoint_due(&handle, &state, now, last_commit_at);
                        }
                        resting = room.is_some()
                            && state.caught_up()
                            && !state.heal_owed.load(Ordering::Acquire)
                            && crate::runner::session().is_none()
                            && last_commit_at < now
                            && state.settled();
                        next_tick = if resting {
                            last_refresh.map_or(now, |at| at + MODE_REFRESH).max(now + MAINTENANCE_TICK)
                        } else {
                            now + MAINTENANCE_TICK
                        };
                    }
                }
            }
        });
    }

    pub(super) fn refresh_relay_mode(&self, handle: &Arc<ChatDocHandle>, state: &ChatRelayState) {
        let Some(workspace) = self.workspace() else {
            state.relay.set_host(None);
            return;
        };
        let chat_id = &handle.chat_id;
        let Ok(Some(chat)) = workspace.chat(chat_id) else {
            state.relay.set_host(None);
            return;
        };
        let (answer, socketless, room_dirty) = lock(&handle.chat2).as_ref().map_or(
            (None, false, false),
            |client| (client.relay_answer(), client.socketless(), client.room_relay_dirty()),
        );
        if let Some(offered) = answer {
            state.room_offered.store(offered, Ordering::Release);
        } else if socketless {
            state.room_offered.store(false, Ordering::Release);
        }
        let offered = state.room_offered.load(Ordering::Acquire);
        let is_host = chat.device_id == workspace.device_id();
        let mut generation = chat.room_gen.unwrap_or(1);
        let size = handle_size(handle);
        let small_enough = size.is_none_or(|bytes| bytes <= relay_snapshot_limit());

        if is_host
            && generation == STORED_ROOM_GEN
            && small_enough
            && size.is_some()
            && answer == Some(true)
        {
            match workspace.set_chat_room_gen(chat_id, RELAY_ROOM_GEN) {
                Ok(_) => {
                    tracing::info!(chat = %chat_id, "chat relay: moved to generation 3");
                    generation = RELAY_ROOM_GEN;
                }
                Err(err) => tracing::warn!(chat = %chat_id, %err, "chat relay: generation write failed"),
            }
        }

        let holding_for_legacy = lock(&state.legacy_until).is_some_and(|until| Instant::now() < until);
        let relaying = decide_relaying(is_host, offered, generation, small_enough, holding_for_legacy);
        state.hosting.store(is_host, Ordering::Release);
        tracing::debug!(chat = %chat_id, is_host, ?answer, offered, generation, small_enough, holding_for_legacy, relaying, "chat relay: mode");
        if state.relaying.swap(relaying, Ordering::AcqRel) && !relaying {
            state.mode_epoch.fetch_add(1, Ordering::AcqRel);
            *lock(&state.heal_version) = Some(handle.doc.doc().oplog_vv());
        }
        state.relay.set_hello(generation >= RELAY_ROOM_GEN, relaying);
        if relaying {
            state.relayed_here.store(true, Ordering::Release);
            state.healed.store(false, Ordering::Release);
            state.heal_owed.store(false, Ordering::Release);
            *lock(&state.heal_version) = None;
        } else if is_host
            && (generation >= RELAY_ROOM_GEN || room_dirty || state.relayed_here.load(Ordering::Acquire))
            && !state.healed.load(Ordering::Acquire)
        {
            tracing::info!(chat = %chat_id, "chat relay: storing; a checkpoint is owed");
            lock(&state.heal_version).get_or_insert_with(|| handle.doc.doc().oplog_vv());
            state.heal_owed.store(true, Ordering::Release);
            self.spawn_chat2_checkpoint(handle, HEAL_REASON);
        }

        if is_host
            && generation >= RELAY_ROOM_GEN
            && !small_enough
            && state.healed.load(Ordering::Acquire)
        {
            match workspace.set_chat_room_gen(chat_id, STORED_ROOM_GEN) {
                Ok(_) => {
                    tracing::info!(chat = %chat_id, "chat relay: moved back to generation 2");
                    generation = STORED_ROOM_GEN;
                }
                Err(err) => tracing::warn!(chat = %chat_id, %err, "chat relay: generation write failed"),
            }
        }

        let remote_relay_host = !is_host
            && generation >= RELAY_ROOM_GEN
            && workspace.read_devices().is_ok_and(|devices| {
                devices.iter().any(|device| {
                    device.id == chat.device_id
                        && device.supports(zeron_proto::relay_gen::CHAT_RELAY_CAPABILITY)
                })
            });
        state.relay.set_queue_pushes(offered && remote_relay_host);
        state.relay.set_policy(RelayPolicy { confirm_queue: is_host });
        state.relay.set_host_mode(Some(chat.device_id), remote_relay_host);
    }

    fn cloud_checkpoint_due(
        &self,
        handle: &Arc<ChatDocHandle>,
        state: &ChatRelayState,
        now: Instant,
        last_commit_at: Instant,
    ) {
        let version = handle.doc.doc().oplog_vv();
        if state.checkpoint_covers(&version) {
            return;
        }
        let last_at = lock(&state.checkpointed).as_ref().map(|(_, at)| *at);
        let since = last_at.map_or(Duration::MAX, |at| now - at);
        let turn_ended = now - last_commit_at >= CLOUD_QUIET && since >= CLOUD_MIN_GAP;
        if turn_ended || since >= CLOUD_MAX_GAP {
            self.spawn_chat2_checkpoint(handle, "relay-cloud");
        }
    }

    pub(super) async fn checkpoint_relayed_chats_for_sleep(&self) -> Result<(), String> {
        let handles: Vec<_> = lock(&self.inner.handles).values().cloned().collect();
        for handle in handles {
            let Some(state) = lock(&handle.relay).clone().filter(|s| s.relaying()) else {
                continue;
            };
            if state.too_large.load(Ordering::Acquire) {
                tracing::warn!(chat = %handle.chat_id, "chat relay: sleeping with a chat too big to checkpoint");
                continue;
            }
            let deadline = Instant::now() + SLEEP_CHECKPOINT_WAIT;
            while !state.checkpoint_covers(&handle.doc.doc().oplog_vv()) {
                if Instant::now() >= deadline {
                    return Err(format!("chat {} couldn't save its checkpoint", handle.chat_id));
                }
                self.spawn_chat2_checkpoint(&handle, "relay-sleep");
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
        }
        Ok(())
    }

    pub async fn checkpoint_relayed_chats_before_stop(&self, budget: Duration) {
        let owed = |handle: &Arc<ChatDocHandle>| {
            lock(&handle.relay).clone().is_some_and(|state| {
                state.relaying()
                    && !state.too_large.load(Ordering::Acquire)
                    && !state.checkpoint_covers(&handle.doc.doc().oplog_vv())
            })
        };
        let mut waiting: Vec<_> = lock(&self.inner.handles)
            .values()
            .filter(|handle| owed(handle))
            .cloned()
            .collect();
        if waiting.is_empty() {
            return;
        }
        let total = waiting.len();
        let deadline = Instant::now() + budget;
        while Instant::now() < deadline {
            waiting.retain(|handle| owed(handle));
            if waiting.is_empty() {
                tracing::info!(chats = total, "chat relay: checkpoints saved before stopping");
                return;
            }
            for handle in &waiting {
                self.spawn_chat2_checkpoint(handle, "relay-sleep");
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        tracing::warn!(chats = waiting.len(), "chat relay: stopping with checkpoints still owed");
    }

    pub(super) fn spawn_rollback_heal(&self, handle: &Arc<ChatDocHandle>, cancel: CancellationToken) {
        let owed = |host: &DocHost, chat: &str| {
            host.workspace().is_some_and(|workspace| {
                workspace.is_host(chat)
                    && matches!(workspace.chat(chat), Ok(Some(row)) if row.room_gen.unwrap_or(1) >= RELAY_ROOM_GEN)
            })
        };
        if !owed(self, &handle.chat_id) {
            return;
        }
        let host = self.clone();
        let weak = Arc::downgrade(handle);
        self.spawn_sync_worker(cancel, async move {
            let mut wait = CHECKPOINT_RETRY_MIN;
            loop {
                tokio::time::sleep(wait).await;
                let Some(handle) = weak.upgrade() else { return };
                if !owed(&host, &handle.chat_id) {
                    return;
                }
                let ready = lock(&handle.chat2)
                    .as_ref()
                    .is_some_and(|client| client.caught_up() && client.stats().server_known);
                if ready {
                    tracing::info!(chat = %handle.chat_id, "chat relay: layer off; healing a generation 3 chat");
                    host.spawn_chat2_checkpoint(&handle, HEAL_REASON);
                    wait = (wait * 2).min(CHECKPOINT_RETRY_MAX);
                }
            }
        });
    }

    pub(super) fn finish_rollback_heal(&self, chat: &str) {
        if let Some(workspace) = self.workspace() {
            match workspace.set_chat_room_gen(chat, STORED_ROOM_GEN) {
                Ok(_) => tracing::info!(chat = %chat, "chat relay: layer off; moved back to generation 2"),
                Err(err) => tracing::warn!(chat = %chat, %err, "chat relay: generation write failed"),
            }
        }
    }
}

pub(super) fn posts_checkpoint(reason: &str, room_gen: u32, is_host: bool) -> bool {
    is_host || room_gen < RELAY_ROOM_GEN || reason.starts_with("relay-")
}

fn legacy_hold() -> Duration {
    #[cfg(debug_assertions)]
    if let Some(secs) = std::env::var("ZERON_RELAY_LEGACY_HOLD_SECS").ok().and_then(|v| v.parse().ok()) {
        return Duration::from_secs(secs);
    }
    LEGACY_HOLD
}

fn relay_snapshot_limit() -> usize {
    #[cfg(debug_assertions)]
    if let Some(limit) = std::env::var("ZERON_RELAY_SNAPSHOT_LIMIT").ok().and_then(|v| v.parse().ok()) {
        return limit;
    }
    RELAY_SNAPSHOT_LIMIT
}

fn handle_size(handle: &ChatDocHandle) -> Option<usize> {
    chat_size(
        handle.snapshot_bytes.load(Ordering::Relaxed),
        handle.persistence.as_ref().map_or(0, |saved| saved.snapshot_bytes()),
    )
}

fn chat_size(loaded: usize, saved: usize) -> Option<usize> {
    let bytes = loaded.max(saved);
    (bytes > 0).then_some(bytes)
}

fn decide_relaying(
    is_host: bool,
    room_offers: bool,
    generation: u32,
    small_enough: bool,
    holding_for_legacy: bool,
) -> bool {
    is_host && room_offers && generation >= RELAY_ROOM_GEN && small_enough && !holding_for_legacy
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_layer_runs_by_default_or_when_asked() {
        assert!(relay_layer_on(None), "unset: on, whatever the edge");
        assert!(relay_layer_on(Some("1")));
    }

    #[test]
    fn the_layer_stays_off_only_when_switched_off() {
        assert!(!relay_layer_on(Some("0")), "the kill switch");
        assert!(!relay_layer_on(Some("")));
        assert!(!relay_layer_on(Some("true")), "only 1 means on");
        assert!(!relay_layer_on(Some("off")));
    }

    fn state() -> Arc<ChatRelayState> {
        struct NoDoc;
        impl zeron_sync::chat_client::ChatDocSink for NoDoc {
            fn apply_row(&self, _: &[u8], _: u64) -> zeron_sync::chat_client::RowImportOutcome {
                zeron_sync::chat_client::RowImportOutcome::Applied
            }
            fn apply_checkpoint(&self, _: &[u8], _: u64) -> Result<(), String> {
                Ok(())
            }
            fn contains_frontier(&self, _: &[u8]) -> bool {
                true
            }
            fn advance_cursor(&self, _: u64) {}
        }
        ChatRelayState::new(RelayHandle::spawn("device", Arc::new(NoDoc), RelayPolicy::default()))
    }

    #[tokio::test]
    async fn a_relayed_commit_is_retired_only_a_tick_after_a_save() {
        let state = state();
        state.relaying.store(true, Ordering::Release);
        assert!(state.publish_local("a", b"x"), "relayed, so no stored row");
        assert!(state.retirable(true).is_empty());
        state.publish_local("b", b"x");
        assert_eq!(state.retirable(false), Vec::<String>::new(), "not saved yet");
        assert_eq!(state.retirable(true), vec!["a".to_string(), "b".to_string()]);
    }

    #[tokio::test]
    async fn a_join_doesnt_upload_what_the_doc_already_holds() {
        let state = state();
        state.relaying.store(true, Ordering::Release);
        state.publish_local("relayed", b"x");
        state.relaying.store(false, Ordering::Release);
        assert!(!state.publish_local("stored", b"x"), "storing: it goes to rows");
        let pending = vec![
            ("relayed".to_string(), vec![1]),
            ("stored".to_string(), vec![2]),
            ("from-before-a-crash".to_string(), vec![3]),
        ];
        let ids: Vec<String> = state.uploadable(pending).into_iter().map(|(id, _)| id).collect();
        assert_eq!(ids, vec!["stored".to_string(), "from-before-a-crash".to_string()]);
    }

    #[tokio::test]
    async fn a_restarted_host_relays_what_it_relayed_before_instead_of_storing_it() {
        let state = state();
        state.hosting.store(true, Ordering::Release);
        state.relaying.store(true, Ordering::Release);
        let pending = vec![("from-before-a-crash".to_string(), vec![3])];
        assert!(state.uploadable(pending.clone()).is_empty(), "never as a stored row");
        assert_eq!(state.adopt_unrelayed(pending.clone()), 1);
        assert_eq!(state.adopt_unrelayed(pending), 0, "once");
        assert!(state.retirable(true).is_empty());
        assert_eq!(state.retirable(true), vec!["from-before-a-crash".to_string()]);
    }

    #[tokio::test]
    async fn a_host_that_stopped_relaying_stores_only_after_its_heal() {
        let state = state();
        state.hosting.store(true, Ordering::Release);
        state.heal_owed.store(true, Ordering::Release);
        let pending = vec![("from-before-a-crash".to_string(), vec![3])];
        assert!(state.uploadable(pending.clone()).is_empty(), "rows before the heal would park on old readers");
        state.healed.store(true, Ordering::Release);
        assert_eq!(state.uploadable(pending.clone()).len(), 1);
        state.healed.store(false, Ordering::Release);
        state.checkpoint_refused(413, "", None);
        assert_eq!(state.uploadable(pending).len(), 1, "a chat too big to heal stores anyway");
    }

    #[test]
    fn only_the_host_checkpoints_a_relayed_chat() {
        assert!(posts_checkpoint("threshold", RELAY_ROOM_GEN, true));
        assert!(!posts_checkpoint("threshold", RELAY_ROOM_GEN, false));
        assert!(!posts_checkpoint("durable-rejection", RELAY_ROOM_GEN, false));
        assert!(posts_checkpoint("threshold", STORED_ROOM_GEN, false), "a stored chat, as before");
        assert!(posts_checkpoint(HEAL_REASON, RELAY_ROOM_GEN, false));
    }

    #[test]
    fn the_journal_retires_only_what_a_later_save_covers() {
        let state = runtime_state();
        lock(&state.journal).newest = 7;
        assert_eq!(state.retirable_journal(true), None, "listed this tick: a save now may not cover it");
        lock(&state.journal).newest = 9;
        assert_eq!(state.retirable_journal(false), None, "not saved yet");
        assert_eq!(state.retirable_journal(true), Some(7));
        assert_eq!(state.retirable_journal(false), None, "9 is listed now");
        assert_eq!(state.retirable_journal(true), Some(9));
        assert_eq!(state.retirable_journal(true), None);
    }

    fn runtime_state() -> Arc<ChatRelayState> {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let _guard = runtime.enter();
        let state = state();
        std::mem::forget(runtime);
        state
    }

    async fn edge_counting_checkpoints() -> (String, Arc<AtomicU64>) {
        let posts = Arc::new(AtomicU64::new(0));
        let counted = posts.clone();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            loop {
                let (mut stream, _) = listener.accept().await.unwrap();
                let counted = counted.clone();
                tokio::spawn(async move {
                    let mut buffer = vec![0; 256 * 1024];
                    let read = stream.read(&mut buffer).await.unwrap_or(0);
                    let head = String::from_utf8_lossy(&buffer[..read]).to_string();
                    if head.starts_with("POST") && head.contains("/checkpoint") {
                        counted.fetch_add(1, Ordering::SeqCst);
                    }
                    let body = "{\"ok\":true}";
                    let reply = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                    let _ = stream.write_all(reply.as_bytes()).await;
                });
            }
        });
        (url, posts)
    }

    fn host_on(url: &str, dir: &std::path::Path) -> (DocHost, Arc<zeron_sync::DocsStore>) {
        let store = Arc::new(zeron_sync::DocsStore::open(dir).unwrap());
        let host = DocHost::new(
            store.clone(),
            crate::doc_host::DocHostConfig {
                device_id: "host".into(),
                default_harness: zeron_proto::HarnessId::Mock,
                edge: Some(crate::doc_host::EdgeConfig::with_static_token(url, "test")),
            },
        );
        (host, store)
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_checkpoint_waits_until_this_process_has_caught_up() {
        let (url, posts) = edge_counting_checkpoints().await;
        let dir = tempfile::tempdir().unwrap();
        let (host, _store) = host_on(&url, dir.path());
        let handle = host.open_local("chat").unwrap();
        let state = state();
        *lock(&handle.relay) = Some(state.clone());
        for reason in [HEAL_REASON, "relay-cloud", "relay-sleep"] {
            host.spawn_chat2_checkpoint(&handle, reason);
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(posts.load(Ordering::SeqCst), 0, "a doc this empty could replace everything");
        state.caught_up.store(true, Ordering::Release);
        host.spawn_chat2_checkpoint(&handle, HEAL_REASON);
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while posts.load(Ordering::SeqCst) == 0 && std::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(posts.load(Ordering::SeqCst), 1);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_stop_saves_what_a_relaying_chat_owes_and_never_waits_past_its_budget() {
        let (url, posts) = edge_counting_checkpoints().await;
        let dir = tempfile::tempdir().unwrap();
        let (host, _store) = host_on(&url, dir.path());
        let handle = host.open_local("chat").unwrap();
        let owed = state();
        owed.caught_up.store(true, Ordering::Release);
        owed.relaying.store(true, Ordering::Release);
        *lock(&handle.relay) = Some(owed.clone());
        let started = std::time::Instant::now();
        host.checkpoint_relayed_chats_before_stop(Duration::from_secs(5)).await;
        assert!(posts.load(Ordering::SeqCst) >= 1, "the owed checkpoint went");
        assert!(owed.checkpoint_covers(&handle.doc.doc().oplog_vv()));
        assert!(started.elapsed() < Duration::from_secs(5), "it returned once saved");
        let before = posts.load(Ordering::SeqCst);
        host.checkpoint_relayed_chats_before_stop(Duration::from_secs(5)).await;
        assert_eq!(posts.load(Ordering::SeqCst), before);

        let dir = tempfile::tempdir().unwrap();
        let silent = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let (host, _store) = host_on(&format!("http://{}", silent.local_addr().unwrap()), dir.path());
        let handle = host.open_local("chat").unwrap();
        let silent_state = state();
        silent_state.caught_up.store(true, Ordering::Release);
        silent_state.relaying.store(true, Ordering::Release);
        *lock(&handle.relay) = Some(silent_state.clone());
        let started = std::time::Instant::now();
        host.checkpoint_relayed_chats_before_stop(Duration::from_millis(600)).await;
        assert!(started.elapsed() < Duration::from_secs(2));
        assert!(!silent_state.checkpoint_covers(&handle.doc.doc().oplog_vv()));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_checkpoint_the_room_refused_as_too_big_is_not_sent_again() {
        let (url, posts) = edge_counting_checkpoints().await;
        let dir = tempfile::tempdir().unwrap();
        let (host, _store) = host_on(&url, dir.path());
        let handle = host.open_local("chat").unwrap();
        let state = state();
        state.caught_up.store(true, Ordering::Release);
        *lock(&handle.relay) = Some(state.clone());
        state.checkpoint_refused(413, "{\"error\":\"too_large\"}", None);
        for reason in [HEAL_REASON, "relay-cloud", "relay-sleep"] {
            host.spawn_chat2_checkpoint(&handle, reason);
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert_eq!(posts.load(Ordering::SeqCst), 0);
        assert!(crate::doc_host::checkpoint_fits(256 * 1024 * 1024));
        assert!(!crate::doc_host::checkpoint_fits(256 * 1024 * 1024 + 1));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn what_came_by_relay_survives_a_crash_before_the_save() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(zeron_sync::DocsStore::open(dir.path()).unwrap());
        let host = DocHost::new(
            store.clone(),
            crate::doc_host::DocHostConfig {
                device_id: "viewer".into(),
                default_harness: zeron_proto::HarnessId::Mock,
                edge: None,
            },
        );
        let workspace = crate::workspace_host::WorkspaceHost::open(
            store.clone(),
            crate::workspace_host::WorkspaceHostConfig {
                device_id: "viewer".into(),
                device_name: "viewer".into(),
                platform: "linux".into(),
                org_id: "org".into(),
                user_id: "user".into(),
                edge: None,
                local_only: false,
            },
        )
        .unwrap();
        workspace.create_chat("chat", None, Some("host"), None, None).unwrap();
        let mut row = workspace.chat("chat").unwrap().unwrap();
        row.room_gen = Some(RELAY_ROOM_GEN);
        workspace.import_chat_row(&row).unwrap();
        host.set_workspace(workspace);

        let remote = loro::LoroDoc::new();
        remote.get_text("relayed").insert(0, "kept").unwrap();
        remote.commit();
        let update = remote.export(loro::ExportMode::all_updates()).unwrap();
        store.journal_chat_inbox("chat", &update).unwrap();

        let handle = host.open_local("chat").unwrap();
        assert_eq!(handle.doc.doc().get_text("relayed").to_string(), "kept");
        let (_, newest) = store.pending_chat_inbox("chat").unwrap();
        store.retire_chat_inbox("chat", newest).unwrap();
        assert!(store.pending_chat_inbox("chat").unwrap().0.is_empty());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_viewer_knows_to_use_the_queue_before_its_first_dial() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(zeron_sync::DocsStore::open(dir.path()).unwrap());
        let host = DocHost::new(
            store.clone(),
            crate::doc_host::DocHostConfig {
                device_id: "viewer".into(),
                default_harness: zeron_proto::HarnessId::Mock,
                edge: None,
            },
        );
        let workspace = crate::workspace_host::WorkspaceHost::open(
            store.clone(),
            crate::workspace_host::WorkspaceHostConfig {
                device_id: "viewer".into(),
                device_name: "viewer".into(),
                platform: "linux".into(),
                org_id: "org".into(),
                user_id: "user".into(),
                edge: None,
                local_only: false,
            },
        )
        .unwrap();
        workspace.upsert_device_row(&zeron_proto::Device {
            id: "host".into(),
            name: "host".into(),
            platform: "linux".into(),
            last_seen_at: Some(chrono::Utc::now()),
            created_at: None,
            version: None,
            cursor_sdk_version: None,
            capabilities: vec![zeron_proto::relay_gen::CHAT_RELAY_CAPABILITY.into()],
        });
        workspace.create_chat("chat", None, Some("host"), None, None).unwrap();
        let mut row = workspace.chat("chat").unwrap().unwrap();
        row.room_gen = Some(RELAY_ROOM_GEN);
        workspace.import_chat_row(&row).unwrap();
        host.set_workspace(workspace);
        let handle = host.open_local("chat").unwrap();
        let state = state();
        assert!(lock(&handle.chat2).is_none(), "no client yet");
        host.refresh_relay_mode(&handle, &state);
        assert!(state.relay.queue_pushes(), "a send goes to the queue from the first push");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_chat_loaded_from_disk_has_its_size_before_any_save() {
        let dir = tempfile::tempdir().unwrap();
        let (host, store) = host_on("http://127.0.0.1:1", dir.path());
        let doc = loro::LoroDoc::new();
        doc.get_text("body").insert(0, &"x".repeat(200_000)).unwrap();
        doc.commit();
        let snapshot = doc.export(loro::ExportMode::Snapshot).unwrap();
        store
            .save_snapshot_with_cursor("big", &snapshot, 0, crate::chat2_host::CHAT2_DOC_EPOCH)
            .unwrap();
        let handle = host.open_local("big").unwrap();
        assert_eq!(handle_size(&handle), Some(snapshot.len()), "known from the load, before a save");
    }

    #[test]
    fn a_chat_flips_only_once_its_size_is_known_and_small() {
        assert_eq!(chat_size(0, 0), None, "opened from rows, not saved yet");
        assert_eq!(chat_size(40 << 20, 0), Some(40 << 20), "loaded big, not saved yet");
        assert_eq!(chat_size(1000, 40 << 20), Some(40 << 20), "grew since it was loaded");
        assert_eq!(chat_size(40 << 20, 1000), Some(40 << 20));
        assert!(chat_size(40 << 20, 0).is_some_and(|bytes| bytes > RELAY_SNAPSHOT_LIMIT));
    }

    #[test]
    fn any_doubt_means_stored_rows() {
        assert!(decide_relaying(true, true, RELAY_ROOM_GEN, true, false));
        assert!(!decide_relaying(false, true, RELAY_ROOM_GEN, true, false), "not the host");
        assert!(!decide_relaying(true, false, RELAY_ROOM_GEN, true, false), "the room doesn't offer it");
        assert!(!decide_relaying(true, true, STORED_ROOM_GEN, true, false), "the chat is on stored rows");
        assert!(!decide_relaying(true, true, RELAY_ROOM_GEN, false, false), "too big to checkpoint");
        assert!(!decide_relaying(true, true, RELAY_ROOM_GEN, true, true), "an old reader is here");
    }

    #[derive(Default)]
    struct OldRoomSeen {
        hellos: Vec<serde_json::Value>,
        rows: Vec<Vec<u8>>,
        refused: Vec<u8>,
        checkpoint_posts: usize,
    }

    async fn room_without_the_layer() -> (String, Arc<Mutex<OldRoomSeen>>) {
        use futures::{SinkExt, StreamExt};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use zeron_sync::chat_frames::{decode, encode, frame_type};

        let seen = Arc::new(Mutex::new(OldRoomSeen::default()));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let room = seen.clone();
        tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else { return };
                let seen = room.clone();
                tokio::spawn(async move {
                    let mut buffer = vec![0; 64 * 1024];
                    let headers = loop {
                        let n = stream.peek(&mut buffer).await.unwrap_or(0);
                        if n == 0 {
                            return;
                        }
                        if let Some(end) = buffer[..n].windows(4).position(|v| v == b"\r\n\r\n") {
                            break String::from_utf8_lossy(&buffer[..end]).to_ascii_lowercase();
                        }
                        tokio::time::sleep(Duration::from_millis(1)).await;
                    };
                    if !headers.contains("upgrade: websocket") {
                        let first = headers.lines().next().unwrap_or_default().to_owned();
                        let _ = stream.read(&mut buffer).await;
                        let reply: &[u8] = if first.starts_with("post") && first.contains("/checkpoint") {
                            lock(&seen).checkpoint_posts += 1;
                            b"HTTP/1.1 200 OK\r\nContent-Length: 11\r\nConnection: close\r\n\r\n{\"ok\":true}"
                        } else {
                            b"HTTP/1.1 503 Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                        };
                        let _ = stream.write_all(reply).await;
                        return;
                    }
                    let Ok(mut ws) = tokio_tungstenite::accept_async(stream).await else { return };
                    let mut head = 0u64;
                    while let Some(Ok(message)) = ws.next().await {
                        if let tokio_tungstenite::tungstenite::Message::Text(text) = &message {
                            if text == "ping" {
                                let _ = ws.send("pong".into()).await;
                            }
                            continue;
                        }
                        let Some(frame) = decode(&message.into_data()) else { continue };
                        let reply = match frame.kind {
                            frame_type::HELLO => {
                                lock(&seen).hellos.push(frame.header.clone());
                                encode(
                                    frame_type::STATE,
                                    &serde_json::json!({
                                        "headSeq": head, "seqFloor": 0, "checkpointSeq": 0,
                                        "checkpointSize": 0, "rowCount": head, "rowBytes": 0,
                                    }),
                                    &[],
                                )
                            }
                            frame_type::ROWS_REQ => {
                                encode(frame_type::ROWS_DONE, &serde_json::json!({ "headSeq": head }), &[])
                            }
                            frame_type::PUSH => {
                                lock(&seen).rows.push(frame.payload.to_vec());
                                head += 1;
                                encode(
                                    frame_type::ACK,
                                    &serde_json::json!({ "batchId": frame.header["batchId"], "seq": head, "dup": false }),
                                    &[],
                                )
                            }
                            frame_type::PRESENCE => continue,
                            frame_type::PROBE => {
                                encode(frame_type::PROBE_OK, &serde_json::json!({ "headSeq": head }), &[])
                            }
                            other => {
                                lock(&seen).refused.push(other);
                                encode(
                                    frame_type::ERROR,
                                    &serde_json::json!({ "code": "bad_frame", "message": format!("unexpected type {other}") }),
                                    &[],
                                )
                            }
                        };
                        if ws.send(reply.into()).await.is_err() {
                            return;
                        }
                    }
                });
            }
        });
        (url, seen)
    }

    async fn until(what: &str, mut condition: impl FnMut() -> bool) {
        let deadline = std::time::Instant::now() + Duration::from_secs(15);
        while !condition() {
            assert!(std::time::Instant::now() < deadline, "timed out waiting for {what}");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_host_with_the_layer_on_stays_on_stored_rows_in_a_room_without_it() {
        let _budget_guard = super::super::SYNC_TEST_LOCK.lock().await;
        assert!(relay_layer_on(None), "this is what an engine runs by default");
        let (url, seen) = room_without_the_layer().await;
        let dir = tempfile::tempdir().unwrap();
        let (host, store) = host_on(&url, dir.path());
        let workspace = crate::workspace_host::WorkspaceHost::open(
            store.clone(),
            crate::workspace_host::WorkspaceHostConfig {
                device_id: "host".into(),
                device_name: "host".into(),
                platform: "linux".into(),
                org_id: "org".into(),
                user_id: "user".into(),
                edge: None,
                local_only: false,
            },
        )
        .unwrap();
        workspace.create_chat("chat", None, Some("host"), None, None).unwrap();
        assert_eq!(workspace.chat("chat").unwrap().unwrap().room_gen, Some(STORED_ROOM_GEN));
        host.set_workspace(workspace);
        let handle = host.open("chat").unwrap();

        until("the room's answer", || {
            lock(&handle.chat2).as_ref().is_some_and(|client| client.relay_answer() == Some(false))
        })
        .await;
        let state = lock(&handle.relay).clone().expect("the layer is on: the chat has relay state");
        assert_eq!(lock(&seen).hellos[0]["relay"], 1, "the engine says it can; the room ignores it");

        let body = handle.doc.doc().get_text("body");
        for word in ["stored ", "as ", "rows"] {
            body.insert(body.len_unicode(), word).unwrap();
            handle.doc.doc().commit();
        }
        until("the commits as stored rows", || {
            let reader = loro::LoroDoc::new();
            for row in &lock(&seen).rows {
                let _ = reader.import(row);
            }
            reader.get_text("body").to_string() == "stored as rows"
        })
        .await;

        tokio::time::sleep(MAINTENANCE_TICK * 3).await;
        host.refresh_relay_mode(&handle, &state);
        let row = host.workspace().unwrap().chat("chat").unwrap().unwrap();
        assert_eq!(row.room_gen, Some(STORED_ROOM_GEN), "still on generation 2");
        assert!(!state.relaying());
        assert!(!state.heal_owed.load(Ordering::Acquire), "no heal: it never relayed");
        assert!(!state.relay.queue_pushes());
        let pending = store.pending_chat_updates("chat").unwrap();
        assert_eq!(state.uploadable(pending.clone()).len(), pending.len(), "a rejoin uploads the whole outbox, as before");
        let seen = lock(&seen);
        assert!(seen.refused.is_empty(), "no relay frame reached a room that never offered: {:?}", seen.refused);
        assert!(seen.hellos.iter().all(|hello| hello.get("relaying").is_none_or(|v| v.is_null())));
        assert!(seen.hellos.iter().all(|hello| hello.get("gen").is_none_or(|v| v.is_null())));
    }

    async fn edge_answering_heals(heal: u16) -> (String, Arc<AtomicU64>, Arc<AtomicU64>) {
        let (claims, uploads) = (Arc::new(AtomicU64::new(0)), Arc::new(AtomicU64::new(0)));
        let (claimed, uploaded) = (claims.clone(), uploads.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            loop {
                let (mut stream, _) = listener.accept().await.unwrap();
                let (claimed, uploaded) = (claimed.clone(), uploaded.clone());
                tokio::spawn(async move {
                    let mut buffer = vec![0; 256 * 1024];
                    let read = stream.read(&mut buffer).await.unwrap_or(0);
                    let head = String::from_utf8_lossy(&buffer[..read]).to_string();
                    let status = if head.starts_with("POST") && head.contains("/heal") {
                        assert!(head.to_ascii_lowercase().contains("x-chat2-version:"), "a claim names its version");
                        claimed.fetch_add(1, Ordering::SeqCst);
                        heal
                    } else {
                        if head.starts_with("POST") && head.contains("/checkpoint") {
                            uploaded.fetch_add(1, Ordering::SeqCst);
                        }
                        200
                    };
                    let body = "{\"ok\":true}";
                    let reply = format!("HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                    let _ = stream.write_all(reply.as_bytes()).await;
                });
            }
        });
        (url, claims, uploads)
    }

    fn owing_heal(handle: &ChatDocHandle) -> Arc<ChatRelayState> {
        let state = state();
        state.hosting.store(true, Ordering::Release);
        state.caught_up.store(true, Ordering::Release);
        state.heal_owed.store(true, Ordering::Release);
        *lock(&state.heal_version) = Some(handle.doc.doc().oplog_vv());
        state
    }

    async fn settle(what: &str, done: impl Fn() -> bool) {
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while !done() {
            assert!(std::time::Instant::now() < deadline, "timed out waiting for {what}");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_heal_the_rooms_checkpoint_already_covers_sends_no_snapshot() {
        let (url, claims, uploads) = edge_answering_heals(200).await;
        let dir = tempfile::tempdir().unwrap();
        let (host, _store) = host_on(&url, dir.path());
        let handle = host.open_local("chat").unwrap();
        let state = owing_heal(&handle);
        *lock(&handle.relay) = Some(state.clone());
        host.spawn_chat2_checkpoint(&handle, HEAL_REASON);
        settle("the heal", || state.healed.load(Ordering::Acquire)).await;
        assert_eq!(claims.load(Ordering::SeqCst), 1);
        assert!(!state.heal_owed.load(Ordering::Acquire));
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(uploads.load(Ordering::SeqCst), 0, "the room already holds it all: nothing uploaded");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_heal_the_rooms_checkpoint_doesnt_cover_uploads_the_snapshot() {
        let (url, claims, uploads) = edge_answering_heals(409).await;
        let dir = tempfile::tempdir().unwrap();
        let (host, _store) = host_on(&url, dir.path());
        let handle = host.open_local("chat").unwrap();
        let state = owing_heal(&handle);
        *lock(&handle.relay) = Some(state.clone());
        host.spawn_chat2_checkpoint(&handle, HEAL_REASON);
        settle("the heal", || state.healed.load(Ordering::Acquire)).await;
        assert_eq!(claims.load(Ordering::SeqCst), 1);
        assert_eq!(uploads.load(Ordering::SeqCst), 1, "the full heal, as before");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_edge_without_heal_claims_gets_the_snapshot_and_no_more_claims() {
        let (url, claims, uploads) = edge_answering_heals(404).await;
        let dir = tempfile::tempdir().unwrap();
        let (host, _store) = host_on(&url, dir.path());
        let handle = host.open_local("chat").unwrap();
        let state = owing_heal(&handle);
        *lock(&handle.relay) = Some(state.clone());
        host.spawn_chat2_checkpoint(&handle, HEAL_REASON);
        settle("the heal", || state.healed.load(Ordering::Acquire)).await;
        assert_eq!(uploads.load(Ordering::SeqCst), 1);
        state.healed.store(false, Ordering::Release);
        state.heal_owed.store(true, Ordering::Release);
        settle("the in-flight flag", || !handle.checkpointing.load(Ordering::Acquire)).await;
        host.spawn_chat2_checkpoint(&handle, HEAL_REASON);
        settle("the second heal", || uploads.load(Ordering::SeqCst) == 2).await;
        assert_eq!(claims.load(Ordering::SeqCst), 1, "asked once");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_claim_answered_after_relaying_again_settles_nothing() {
        let (url, _claims, _uploads) = edge_answering_heals(200).await;
        let dir = tempfile::tempdir().unwrap();
        let (host, _store) = host_on(&url, dir.path());
        let handle = host.open_local("chat").unwrap();
        let state = owing_heal(&handle);
        let epoch = state.mode_epoch();
        state.mode_epoch.fetch_add(1, Ordering::AcqRel);
        state.heal_claim_answered(crate::chat2_checkpoint::HealClaim::Healed, epoch);
        assert!(!state.healed.load(Ordering::Acquire));
        assert!(state.heal_owed.load(Ordering::Acquire));
        state.relaying.store(true, Ordering::Release);
        state.heal_claim_answered(crate::chat2_checkpoint::HealClaim::Healed, state.mode_epoch());
        assert!(!state.healed.load(Ordering::Acquire), "relaying: nothing to heal yet");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn stopping_relaying_records_what_the_heal_must_cover() {
        let (url, _claims, _uploads) = edge_answering_heals(409).await;
        let dir = tempfile::tempdir().unwrap();
        let (host, store) = host_on(&url, dir.path());
        let workspace = crate::workspace_host::WorkspaceHost::open(
            store.clone(),
            crate::workspace_host::WorkspaceHostConfig {
                device_id: "host".into(),
                device_name: "host".into(),
                platform: "linux".into(),
                org_id: "org".into(),
                user_id: "user".into(),
                edge: None,
                local_only: false,
            },
        )
        .unwrap();
        workspace.create_chat("chat", None, Some("host"), None, None).unwrap();
        let mut row = workspace.chat("chat").unwrap().unwrap();
        row.room_gen = Some(RELAY_ROOM_GEN);
        workspace.import_chat_row(&row).unwrap();
        host.set_workspace(workspace);
        let handle = host.open_local("chat").unwrap();
        handle.doc.doc().get_text("body").insert(0, "relayed").unwrap();
        handle.doc.doc().commit();
        let relayed = handle.doc.doc().oplog_vv();
        let state = state();
        state.relaying.store(true, Ordering::Release);
        state.room_offered.store(false, Ordering::Release);
        host.refresh_relay_mode(&handle, &state);
        assert!(!state.relaying());
        assert!(state.heal_owed.load(Ordering::Acquire));
        assert_eq!(lock(&state.heal_version).clone(), Some(relayed), "everything relayed");
        state.room_offered.store(true, Ordering::Release);
        state.relaying.store(true, Ordering::Release);
        *lock(&state.heal_version) = None;
        assert_eq!(state.heal_claim(), None);
    }

    #[tokio::test]
    async fn relay_adoption_and_retirement_preserve_checkpoint_obligations() {
        let dir = tempfile::tempdir().unwrap();
        let store = zeron_sync::DocsStore::open(dir.path()).unwrap();
        store
            .enqueue_chat_update("chat", "ordinary", b"regular-row")
            .unwrap();
        store
            .enqueue_rejected_chat_update("chat", "obligation", b"indivisible-row")
            .unwrap();

        let state = state();
        state.relaying.store(true, Ordering::Release);
        let pending = store.pending_non_rejected_chat_updates("chat").unwrap();
        assert_eq!(state.adopt_unrelayed(pending), 1);

        let _ = state.retirable(false);
        let retired = state.retirable(true);
        assert_eq!(retired, vec!["ordinary".to_string()]);
        store.acknowledge_chat_updates("chat", &retired).unwrap();

        assert!(store.pending_non_rejected_chat_updates("chat").unwrap().is_empty());
        assert_eq!(
            store.rejected_chat_updates("chat").unwrap(),
            vec![("obligation".to_string(), b"indivisible-row".to_vec())]
        );
    }

    fn incompressible_string(len: usize, mut seed: u64) -> String {
        (0..len)
            .map(|_| {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                (33 + (seed % 90) as u8) as char
            })
            .collect()
    }

    async fn read_http_request(
        stream: &mut tokio::net::TcpStream,
    ) -> Option<(String, Vec<(String, String)>, Vec<u8>)> {
        use tokio::io::AsyncReadExt;

        let mut buf = Vec::new();
        let mut chunk = vec![0u8; 64 * 1024];
        let head_end = loop {
            if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                break pos + 4;
            }
            let n = stream.read(&mut chunk).await.ok()?;
            if n == 0 {
                return None;
            }
            buf.extend_from_slice(&chunk[..n]);
        };
        let head = String::from_utf8_lossy(&buf[..head_end - 4]).to_string();
        let mut lines = head.lines();
        let first = lines.next()?.to_string();
        let mut headers = Vec::new();
        let mut content_len = 0usize;
        for line in lines {
            if let Some((k, v)) = line.split_once(':') {
                let key = k.trim().to_ascii_lowercase();
                let val = v.trim().to_string();
                if key == "content-length" {
                    content_len = val.parse().unwrap_or(0);
                }
                headers.push((key, val));
            }
        }
        let mut body = buf[head_end..].to_vec();
        while body.len() < content_len {
            let n = stream.read(&mut chunk).await.ok()?;
            if n == 0 {
                break;
            }
            body.extend_from_slice(&chunk[..n]);
        }
        body.truncate(content_len);
        Some((first, headers, body))
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn dependent_outbox_rows_wait_for_covering_checkpoint_before_push() {
        use base64::Engine as _;
        use futures::{SinkExt, StreamExt};
        use std::sync::atomic::AtomicUsize;
        use tokio::io::AsyncWriteExt;
        use zeron_sync::chat_frames::{decode, encode, frame_type};

        let _budget_guard = super::super::SYNC_TEST_LOCK.lock().await;
        let checkpoint_gate = Arc::new(tokio::sync::Notify::new());
        let checkpoint_arrived = Arc::new(AtomicBool::new(false));
        let checkpoint_committed = Arc::new(AtomicBool::new(false));
        let checkpoint_body: Arc<Mutex<Option<Vec<u8>>>> = Arc::new(Mutex::new(None));
        let checkpoint_frontier: Arc<Mutex<Vec<u8>>> = Arc::new(Mutex::new(Vec::new()));
        let pushed_before_checkpoint = Arc::new(AtomicUsize::new(0));
        let pushed_after_checkpoint: Arc<Mutex<Vec<Vec<u8>>>> = Arc::new(Mutex::new(Vec::new()));

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());

        let srv_gate = checkpoint_gate.clone();
        let srv_arrived = checkpoint_arrived.clone();
        let srv_committed = checkpoint_committed.clone();
        let srv_body = checkpoint_body.clone();
        let srv_frontier = checkpoint_frontier.clone();
        let srv_before = pushed_before_checkpoint.clone();
        let srv_after = pushed_after_checkpoint.clone();
        let server = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else { return };
                let gate = srv_gate.clone();
                let arrived = srv_arrived.clone();
                let committed = srv_committed.clone();
                let cp_body = srv_body.clone();
                let cp_frontier = srv_frontier.clone();
                let before = srv_before.clone();
                let after = srv_after.clone();
                tokio::spawn(async move {
                    let mut peek = vec![0u8; 64 * 1024];
                    let headers = loop {
                        let n = stream.peek(&mut peek).await.unwrap_or(0);
                        if n == 0 {
                            return;
                        }
                        if let Some(end) = peek[..n].windows(4).position(|v| v == b"\r\n\r\n") {
                            break String::from_utf8_lossy(&peek[..end]).to_ascii_lowercase();
                        }
                        tokio::time::sleep(Duration::from_millis(1)).await;
                    };
                    if !headers.contains("upgrade: websocket") {
                        let Some((first, hdrs, body)) = read_http_request(&mut stream).await else {
                            return;
                        };
                        if first.starts_with("POST") && first.contains("/checkpoint") {
                            arrived.store(true, Ordering::Release);
                            gate.notified().await;
                            let frontier = hdrs
                                .iter()
                                .find(|(k, _)| k == "x-chat2-frontier")
                                .and_then(|(_, v)| {
                                    base64::engine::general_purpose::STANDARD.decode(v).ok()
                                })
                                .unwrap_or_default();
                            *lock(&cp_frontier) = frontier;
                            *lock(&cp_body) = Some(body);
                            committed.store(true, Ordering::Release);
                            let reply = b"HTTP/1.1 200 OK\r\nContent-Length: 11\r\nConnection: close\r\n\r\n{\"ok\":true}";
                            let _ = stream.write_all(reply).await;
                        } else {
                            let reply = b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                            let _ = stream.write_all(reply).await;
                        }
                        return;
                    }
                    let Ok(mut ws) = tokio_tungstenite::accept_async(stream).await else {
                        return;
                    };
                    let mut head = 0u64;
                    while let Some(Ok(message)) = ws.next().await {
                        if let tokio_tungstenite::tungstenite::Message::Text(text) = &message {
                            if text == "ping" {
                                let _ = ws.send("pong".into()).await;
                            }
                            continue;
                        }
                        let Some(frame) = decode(&message.into_data()) else {
                            continue;
                        };
                        let reply = match frame.kind {
                            frame_type::HELLO => encode(
                                frame_type::STATE,
                                &serde_json::json!({
                                    "headSeq": head, "seqFloor": 0, "checkpointSeq": 0,
                                    "checkpointSize": 0, "rowCount": head, "rowBytes": 0,
                                }),
                                &[],
                            ),
                            frame_type::ROWS_REQ => encode(
                                frame_type::ROWS_DONE,
                                &serde_json::json!({ "headSeq": head }),
                                &[],
                            ),
                            frame_type::PUSH => {
                                if !committed.load(Ordering::Acquire) {
                                    before.fetch_add(1, Ordering::SeqCst);
                                } else {
                                    lock(&after).push(frame.payload.to_vec());
                                }
                                head += 1;
                                encode(
                                    frame_type::ACK,
                                    &serde_json::json!({
                                        "batchId": frame.header["batchId"],
                                        "seq": head,
                                        "dup": false
                                    }),
                                    &[],
                                )
                            }
                            frame_type::PRESENCE => continue,
                            frame_type::PROBE => encode(
                                frame_type::PROBE_OK,
                                &serde_json::json!({ "headSeq": head }),
                                &[],
                            ),
                            _ => continue,
                        };
                        if ws.send(reply.into()).await.is_err() {
                            return;
                        }
                    }
                });
            }
        });

        let dir = tempfile::tempdir().unwrap();
        let (host, store) = host_on(&url, dir.path());
        let workspace = crate::workspace_host::WorkspaceHost::open(
            store.clone(),
            crate::workspace_host::WorkspaceHostConfig {
                device_id: "host".into(),
                device_name: "host".into(),
                platform: "linux".into(),
                org_id: "org".into(),
                user_id: "user".into(),
                edge: None,
                local_only: false,
            },
        )
        .unwrap();
        workspace.create_chat("gen2-barrier", None, Some("host"), None, None).unwrap();
        let mut row = workspace.chat("gen2-barrier").unwrap().unwrap();
        row.room_gen = Some(STORED_ROOM_GEN);
        workspace.import_chat_row(&row).unwrap();
        host.set_workspace(workspace);

        let handle = host.open("gen2-barrier").unwrap();
        until("gen2 client caught up", || {
            lock(&handle.chat2)
                .as_ref()
                .is_some_and(|client| client.caught_up())
        })
        .await;
        until("initial outbox flushed", || {
            store
                .pending_chat_updates("gen2-barrier")
                .unwrap()
                .is_empty()
        })
        .await;
        pushed_before_checkpoint.store(0, Ordering::SeqCst);

        let oversized = incompressible_string(1_300_000, 0x1234_abcd_5678_ef01);
        handle
            .doc
            .doc()
            .get_map("data")
            .insert("big", oversized.as_str())
            .unwrap();
        handle.doc.doc().commit();

        handle
            .doc
            .doc()
            .get_map("data")
            .insert("followup", "depends-on-big")
            .unwrap();
        handle.doc.doc().commit();

        until("checkpoint request reaches server", || {
            checkpoint_arrived.load(Ordering::Acquire)
        })
        .await;
        tokio::time::sleep(Duration::from_millis(250)).await;

        assert_eq!(
            pushed_before_checkpoint.load(Ordering::SeqCst),
            0,
            "dependent row must not be pushed while checkpoint obligation is unresolved"
        );
        assert!(handle.has_checkpoint_barrier());
        assert!(
            store
                .pending_uploadable_chat_updates("gen2-barrier")
                .unwrap()
                .is_empty(),
            "durable replay must also hold dependent rows behind the checkpoint barrier"
        );
        assert_eq!(
            store
                .pending_non_rejected_chat_updates("gen2-barrier")
                .unwrap()
                .len(),
            1,
            "dependent row must be durably persisted while waiting"
        );

        checkpoint_gate.notify_waiters();
        until("checkpoint retires obligation and pushes dependent row", || {
            !handle.has_checkpoint_barrier()
                && store
                    .rejected_chat_updates("gen2-barrier")
                    .unwrap()
                    .is_empty()
                && store
                    .pending_chat_updates("gen2-barrier")
                    .unwrap()
                    .is_empty()
        })
        .await;

        assert_eq!(
            pushed_before_checkpoint.load(Ordering::SeqCst),
            0,
            "no dependent row may race ahead of checkpoint acceptance"
        );
        let after_rows = lock(&pushed_after_checkpoint).clone();
        assert!(
            !after_rows.is_empty(),
            "dependent row must be pushed once checkpoint lands"
        );
        let snapshot = lock(&checkpoint_body).clone().expect("checkpoint uploaded");
        let restored = loro::LoroDoc::new();
        restored.import(&snapshot).unwrap();
        for row_bytes in after_rows {
            let status = restored.import(&row_bytes).unwrap();
            assert!(status.pending.is_none());
        }
        let map = restored.get_map("data");
        assert_eq!(
            map.get("big")
                .unwrap()
                .into_value()
                .unwrap()
                .into_string()
                .unwrap()
                .as_ref(),
            oversized.as_str()
        );
        assert_eq!(
            map.get("followup")
                .unwrap()
                .into_value()
                .unwrap()
                .into_string()
                .unwrap()
                .as_ref(),
            "depends-on-big"
        );

        host.shutdown_workers().await;
        server.abort();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn non_host_oversized_commit_routes_through_relay_to_host_checkpoint_with_followup() {
        use base64::Engine as _;
        use futures::{SinkExt, StreamExt};
        use std::sync::atomic::AtomicUsize;
        use tokio::io::AsyncWriteExt;
        use zeron_sync::chat_frames::{decode, encode, frame_type, is_relay_frame};

        let _budget_guard = super::super::SYNC_TEST_LOCK.lock().await;
        let peers: Arc<
            Mutex<std::collections::HashMap<String, tokio::sync::mpsc::UnboundedSender<Vec<u8>>>>,
        > = Arc::new(Mutex::new(std::collections::HashMap::new()));
        let checkpoint_body: Arc<Mutex<Option<Vec<u8>>>> = Arc::new(Mutex::new(None));
        let checkpoint_frontier: Arc<Mutex<Vec<u8>>> = Arc::new(Mutex::new(Vec::new()));
        let pushed_rows = Arc::new(AtomicUsize::new(0));

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());

        let srv_peers = peers.clone();
        let srv_cp_body = checkpoint_body.clone();
        let srv_cp_frontier = checkpoint_frontier.clone();
        let srv_pushed = pushed_rows.clone();
        let server = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else { return };
                let peers = srv_peers.clone();
                let cp_body = srv_cp_body.clone();
                let cp_frontier = srv_cp_frontier.clone();
                let pushed = srv_pushed.clone();
                tokio::spawn(async move {
                    let mut peek = vec![0u8; 64 * 1024];
                    let headers = loop {
                        let n = stream.peek(&mut peek).await.unwrap_or(0);
                        if n == 0 {
                            return;
                        }
                        if let Some(end) = peek[..n].windows(4).position(|v| v == b"\r\n\r\n") {
                            break String::from_utf8_lossy(&peek[..end]).to_ascii_lowercase();
                        }
                        tokio::time::sleep(Duration::from_millis(1)).await;
                    };
                    if !headers.contains("upgrade: websocket") {
                        let Some((first, hdrs, body)) = read_http_request(&mut stream).await else {
                            return;
                        };
                        if first.starts_with("POST") && first.contains("/checkpoint") {
                            let frontier = hdrs
                                .iter()
                                .find(|(k, _)| k == "x-chat2-frontier")
                                .and_then(|(_, v)| {
                                    base64::engine::general_purpose::STANDARD.decode(v).ok()
                                })
                                .unwrap_or_default();
                            *lock(&cp_frontier) = frontier;
                            *lock(&cp_body) = Some(body);
                            let reply = b"HTTP/1.1 200 OK\r\nContent-Length: 11\r\nConnection: close\r\n\r\n{\"ok\":true}";
                            let _ = stream.write_all(reply).await;
                        } else if first.starts_with("GET") && first.contains("/rows") {
                            let frontier = lock(&cp_frontier).clone();
                            let cp_size = lock(&cp_body).as_ref().map_or(0, Vec::len);
                            let state_frame = encode(
                                frame_type::STATE,
                                &serde_json::json!({
                                    "headSeq": 0, "seqFloor": 0, "checkpointSeq": 0,
                                    "checkpointSize": cp_size, "rowCount": 0, "rowBytes": 0,
                                    "relay": 1,
                                }),
                                &frontier,
                            );
                            let mut payload = Vec::with_capacity(4 + state_frame.len());
                            payload.extend_from_slice(&(state_frame.len() as u32).to_le_bytes());
                            payload.extend_from_slice(&state_frame);
                            let reply = format!(
                                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                payload.len()
                            );
                            let _ = stream.write_all(reply.as_bytes()).await;
                            let _ = stream.write_all(&payload).await;
                        } else {
                            let reply = b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                            let _ = stream.write_all(reply).await;
                        }
                        return;
                    }
                    let Ok(ws) = tokio_tungstenite::accept_async(stream).await else {
                        return;
                    };
                    let (mut ws_tx, mut ws_rx) = ws.split();
                    let (out_tx, mut out_rx) = tokio::sync::mpsc::unbounded_channel::<Vec<u8>>();
                    let writer = tokio::spawn(async move {
                        while let Some(frame) = out_rx.recv().await {
                            if ws_tx.send(frame.into()).await.is_err() {
                                break;
                            }
                        }
                    });
                    let mut device = String::new();
                    while let Some(Ok(message)) = ws_rx.next().await {
                        if let tokio_tungstenite::tungstenite::Message::Text(text) = &message {
                            if text == "ping" {
                                continue;
                            }
                            continue;
                        }
                        let Some(frame) = decode(&message.into_data()) else {
                            continue;
                        };
                        match frame.kind {
                            frame_type::HELLO => {
                                device = frame.header["device"]
                                    .as_str()
                                    .unwrap_or("")
                                    .to_string();
                                lock(&peers).insert(device.clone(), out_tx.clone());
                                let frontier = lock(&cp_frontier).clone();
                                let cp_size = lock(&cp_body).as_ref().map_or(0, Vec::len);
                                let _ = out_tx.send(encode(
                                    frame_type::STATE,
                                    &serde_json::json!({
                                        "headSeq": 0, "seqFloor": 0, "checkpointSeq": 0,
                                        "checkpointSize": cp_size, "rowCount": 0, "rowBytes": 0,
                                        "relay": 1,
                                    }),
                                    &frontier,
                                ));
                            }
                            frame_type::ROWS_REQ => {
                                let _ = out_tx.send(encode(
                                    frame_type::ROWS_DONE,
                                    &serde_json::json!({ "headSeq": 0 }),
                                    &[],
                                ));
                            }
                            frame_type::PUSH | frame_type::ENQUEUE => {
                                pushed.fetch_add(1, Ordering::SeqCst);
                                let _ = out_tx.send(encode(
                                    frame_type::QUEUED,
                                    &serde_json::json!({ "batchId": frame.header["batchId"] }),
                                    &[],
                                ));
                            }
                            frame_type::QUEUE_REQ => {
                                let _ = out_tx.send(encode(
                                    frame_type::QUEUE_DONE,
                                    &serde_json::json!({}),
                                    &[],
                                ));
                            }
                            frame_type::PROBE => {
                                let _ = out_tx.send(encode(
                                    frame_type::PROBE_OK,
                                    &serde_json::json!({ "headSeq": 0 }),
                                    &[],
                                ));
                            }
                            kind if is_relay_frame(kind) => {
                                let mut header = frame.header.clone();
                                header["device"] = serde_json::json!(device);
                                let to = header["to"].as_str().map(str::to_string);
                                let forwarded = encode(kind, &header, &frame.payload);
                                let map = lock(&peers);
                                if let Some(target) = to {
                                    if let Some(tx) = map.get(&target) {
                                        let _ = tx.send(forwarded);
                                    }
                                } else {
                                    for (peer_id, tx) in map.iter() {
                                        if peer_id != &device {
                                            let _ = tx.send(forwarded.clone());
                                        }
                                    }
                                }
                            }
                            _ => {}
                        }
                    }
                    if !device.is_empty() {
                        lock(&peers).remove(&device);
                    }
                    writer.abort();
                });
            }
        });

        let make_peer = |dev: &str, dir: &std::path::Path| {
            let store = Arc::new(zeron_sync::DocsStore::open(dir).unwrap());
            let doc_host = DocHost::new(
                store.clone(),
                crate::doc_host::DocHostConfig {
                    device_id: dev.into(),
                    default_harness: zeron_proto::HarnessId::Mock,
                    edge: Some(crate::doc_host::EdgeConfig::with_static_token(&url, "test")),
                },
            );
            let workspace = crate::workspace_host::WorkspaceHost::open(
                store.clone(),
                crate::workspace_host::WorkspaceHostConfig {
                    device_id: dev.into(),
                    device_name: dev.into(),
                    platform: "linux".into(),
                    org_id: "org".into(),
                    user_id: "user".into(),
                    edge: None,
                    local_only: false,
                },
            )
            .unwrap();
            workspace.upsert_device_row(&zeron_proto::Device {
                id: "host".into(),
                name: "host".into(),
                platform: "linux".into(),
                last_seen_at: Some(chrono::Utc::now()),
                created_at: None,
                version: None,
                cursor_sdk_version: None,
                capabilities: vec![zeron_proto::relay_gen::CHAT_RELAY_CAPABILITY.into()],
            });
            workspace
                .create_chat("relay-big", None, Some("host"), None, None)
                .unwrap();
            let mut row = workspace.chat("relay-big").unwrap().unwrap();
            row.room_gen = Some(RELAY_ROOM_GEN);
            workspace.import_chat_row(&row).unwrap();
            doc_host.set_workspace(workspace);
            (doc_host, store)
        };

        let host_dir = tempfile::tempdir().unwrap();
        let viewer_dir = tempfile::tempdir().unwrap();
        let (host_engine, _host_store) = make_peer("host", host_dir.path());
        let (viewer_engine, viewer_store) = make_peer("viewer", viewer_dir.path());

        let host_handle = host_engine.open("relay-big").unwrap();
        let viewer_handle = viewer_engine.open("relay-big").unwrap();

        until("host and viewer connected to relay room", || {
            lock(&host_handle.chat2)
                .as_ref()
                .is_some_and(|c| c.caught_up() && c.relay_room())
                && lock(&viewer_handle.chat2)
                    .as_ref()
                    .is_some_and(|c| c.caught_up() && c.relay_room())
                && lock(&host_handle.relay)
                    .as_ref()
                    .is_some_and(|s| s.is_hosting() && s.caught_up())
        })
        .await;
        pushed_rows.store(0, Ordering::SeqCst);

        let oversized = incompressible_string(1_300_000, 0xfeed_face_cafe_babe);
        viewer_handle
            .doc
            .doc()
            .get_map("data")
            .insert("big", oversized.as_str())
            .unwrap();
        viewer_handle.doc.doc().commit();

        viewer_handle
            .doc
            .doc()
            .get_map("data")
            .insert("followup", "dependent-from-viewer")
            .unwrap();
        viewer_handle.doc.doc().commit();

        assert!(viewer_handle.has_checkpoint_barrier());
        assert_eq!(
            pushed_rows.load(Ordering::SeqCst),
            0,
            "non-host oversized commit and dependent followup must stay out of capped row queue"
        );

        until("host checkpoints oversized non-host commit and followup", || {
            let Some(snapshot) = lock(&checkpoint_body).clone() else {
                return false;
            };
            let doc = loro::LoroDoc::new();
            if doc.import(&snapshot).is_err() {
                return false;
            }
            let map = doc.get_map("data");
            let has_big = map
                .get("big")
                .and_then(|v| v.into_value().ok())
                .and_then(|v| v.into_string().ok())
                .is_some_and(|s| s.as_ref() == oversized.as_str());
            let has_followup = map
                .get("followup")
                .and_then(|v| v.into_value().ok())
                .and_then(|v| v.into_string().ok())
                .is_some_and(|s| s.as_ref() == "dependent-from-viewer");
            has_big && has_followup
        })
        .await;

        viewer_engine
            .poll_host_checkpoint_for_rejection(&viewer_handle)
            .await;
        assert!(
            viewer_store
                .rejected_chat_updates("relay-big")
                .unwrap()
                .is_empty()
        );
        assert!(!viewer_handle.has_checkpoint_barrier());

        host_engine.shutdown_workers().await;
        viewer_engine.shutdown_workers().await;
        server.abort();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn release_checkpoint_barrier_stops_at_next_legacy_oversized_row_and_holds_dependent_row() {
        let _budget_guard = super::super::SYNC_TEST_LOCK.lock().await;
        let (url, seen) = room_without_the_layer().await;
        let dir = tempfile::tempdir().unwrap();
        let (host, store) = host_on(&url, dir.path());
        let workspace = crate::workspace_host::WorkspaceHost::open(
            store.clone(),
            crate::workspace_host::WorkspaceHostConfig {
                device_id: "host".into(),
                device_name: "host".into(),
                platform: "linux".into(),
                org_id: "org".into(),
                user_id: "user".into(),
                edge: None,
                local_only: false,
            },
        )
        .unwrap();
        workspace
            .create_chat("legacy-chain", None, Some("host"), None, None)
            .unwrap();
        let mut row = workspace.chat("legacy-chain").unwrap().unwrap();
        row.room_gen = Some(STORED_ROOM_GEN);
        workspace.import_chat_row(&row).unwrap();
        host.set_workspace(workspace);

        let handle = host.open("legacy-chain").unwrap();
        until("client connected", || {
            lock(&handle.chat2)
                .as_ref()
                .is_some_and(|client| client.caught_up())
        })
        .await;
        until("initial outbox flushed", || {
            store.pending_chat_updates("legacy-chain").unwrap().is_empty()
        })
        .await;
        lock(&seen).rows.clear();

        let oversized = vec![0xCD; zeron_sync::chat_client::MAX_PUSH_BYTES + 256];
        store
            .enqueue_rejected_chat_update("legacy-chain", "row-a", &oversized)
            .unwrap();
        handle.note_checkpoint_barrier();
        store
            .enqueue_chat_update("legacy-chain", "row-b-legacy-big", &oversized)
            .unwrap();
        store
            .enqueue_chat_update("legacy-chain", "row-c-dependent", b"depends-on-b")
            .unwrap();

        let mut events = lock(&handle.chat2)
            .as_ref()
            .expect("client connected")
            .events();

        store.acknowledge_chat_update("legacy-chain", "row-a").unwrap();
        handle.release_checkpoint_barrier(&store);

        let rejected: Vec<String> = store
            .rejected_chat_updates("legacy-chain")
            .unwrap()
            .into_iter()
            .map(|(id, _)| id)
            .collect();
        assert_eq!(rejected, vec!["row-b-legacy-big"]);
        assert!(handle.has_checkpoint_barrier());
        assert!(
            store
                .pending_uploadable_chat_updates("legacy-chain")
                .unwrap()
                .is_empty(),
            "dependent row-c must remain held behind newly promoted row-b"
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(
            lock(&seen).rows.is_empty(),
            "release loop must stop at oversized row-b and never push row-c"
        );

        let mut saw_rejected_event = false;
        while let Ok(ev) = events.try_recv() {
            if ev == zeron_sync::chat_client::ChatEvent::PushRejected {
                saw_rejected_event = true;
                break;
            }
        }
        assert!(
            saw_rejected_event,
            "discovering legacy oversized row-b during release must trigger checkpoint recovery"
        );

        store
            .acknowledge_chat_update("legacy-chain", "row-b-legacy-big")
            .unwrap();
        handle.release_checkpoint_barrier(&store);
        until("row-c pushed once row-b retires", || {
            !handle.has_checkpoint_barrier()
                && store.pending_chat_updates("legacy-chain").unwrap().is_empty()
                && lock(&seen)
                    .rows
                    .iter()
                    .any(|bytes| bytes == b"depends-on-b")
        })
        .await;

        host.shutdown_workers().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn barrier_clear_serializes_with_concurrent_durable_rejection() {
        let dir = tempfile::tempdir().unwrap();
        let (host, store) = host_on("http://127.0.0.1:1", dir.path());
        let handle = host.open_local("barrier-race").unwrap();
        let oversized = vec![0xEF; zeron_sync::chat_client::MAX_PUSH_BYTES + 256];

        for iter in 0..30usize {
            let a = format!("a-{iter}");
            let b = format!("b-{iter}");
            let c = format!("c-{iter}");
            store
                .enqueue_rejected_chat_update("barrier-race", &a, &oversized)
                .unwrap();
            handle.note_checkpoint_barrier();
            store
                .enqueue_chat_update("barrier-race", &b, &oversized)
                .unwrap();
            store
                .enqueue_chat_update("barrier-race", &c, b"dep")
                .unwrap();
            store.acknowledge_chat_update("barrier-race", &a).unwrap();

            let h1 = handle.clone();
            let s1 = store.clone();
            let h2 = handle.clone();
            let s2 = store.clone();
            let barrier = Arc::new(std::sync::Barrier::new(2));
            let b1 = barrier.clone();
            let b2 = barrier.clone();

            let t1 = tokio::task::spawn_blocking(move || {
                b1.wait();
                h1.release_checkpoint_barrier(&s1);
            });
            let t2 = tokio::task::spawn_blocking(move || {
                b2.wait();
                let _ = h2.select_uploadable_prefix(&s2);
            });
            t1.await.unwrap();
            t2.await.unwrap();

            assert!(
                store.has_rejected_chat_updates("barrier-race").unwrap(),
                "legacy oversized row must be marked rejected"
            );
            assert!(
                handle.has_checkpoint_barrier(),
                "checkpoint_barrier must never be overwritten with stale false while a rejection exists"
            );

            store.acknowledge_chat_update("barrier-race", &b).unwrap();
            store.acknowledge_chat_update("barrier-race", &c).unwrap();
            handle.release_checkpoint_barrier(&store);
            assert!(!handle.has_checkpoint_barrier());
        }

        host.shutdown_workers().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn oversized_checkpoint_parks_retries_until_document_changes() {
        use futures::{SinkExt, StreamExt};
        use std::sync::atomic::AtomicUsize;
        use tokio::io::AsyncWriteExt;
        use zeron_sync::chat_frames::{decode, encode, frame_type};

        let _budget_guard = super::super::SYNC_TEST_LOCK.lock().await;
        let checkpoint_posts = Arc::new(AtomicUsize::new(0));
        let reject_413 = Arc::new(AtomicBool::new(true));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());

        let srv_posts = checkpoint_posts.clone();
        let srv_reject = reject_413.clone();
        let server = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else { return };
                let posts = srv_posts.clone();
                let reject = srv_reject.clone();
                tokio::spawn(async move {
                    let mut peek = vec![0u8; 64 * 1024];
                    let headers = loop {
                        let n = stream.peek(&mut peek).await.unwrap_or(0);
                        if n == 0 {
                            return;
                        }
                        if let Some(end) = peek[..n].windows(4).position(|v| v == b"\r\n\r\n") {
                            break String::from_utf8_lossy(&peek[..end]).to_ascii_lowercase();
                        }
                        tokio::time::sleep(Duration::from_millis(1)).await;
                    };
                    if !headers.contains("upgrade: websocket") {
                        let Some((first, _, _)) = read_http_request(&mut stream).await else {
                            return;
                        };
                        if first.starts_with("POST") && first.contains("/checkpoint") {
                            posts.fetch_add(1, Ordering::SeqCst);
                            let reply: &[u8] = if reject.load(Ordering::Acquire) {
                                b"HTTP/1.1 413 Payload Too Large\r\nContent-Length: 21\r\nConnection: close\r\n\r\n{\"error\":\"too_large\"}"
                            } else {
                                b"HTTP/1.1 200 OK\r\nContent-Length: 11\r\nConnection: close\r\n\r\n{\"ok\":true}"
                            };
                            let _ = stream.write_all(reply).await;
                        } else {
                            let reply = b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                            let _ = stream.write_all(reply).await;
                        }
                        return;
                    }
                    let Ok(mut ws) = tokio_tungstenite::accept_async(stream).await else {
                        return;
                    };
                    while let Some(Ok(message)) = ws.next().await {
                        if matches!(&message, tokio_tungstenite::tungstenite::Message::Text(_)) {
                            continue;
                        }
                        let Some(frame) = decode(&message.into_data()) else {
                            continue;
                        };
                        let reply = match frame.kind {
                            frame_type::HELLO => encode(
                                frame_type::STATE,
                                &serde_json::json!({
                                    "headSeq": 0, "seqFloor": 0, "checkpointSeq": 0,
                                    "checkpointSize": 0, "rowCount": 0, "rowBytes": 0,
                                }),
                                &[],
                            ),
                            frame_type::ROWS_REQ => encode(
                                frame_type::ROWS_DONE,
                                &serde_json::json!({ "headSeq": 0 }),
                                &[],
                            ),
                            frame_type::PUSH => encode(
                                frame_type::ACK,
                                &serde_json::json!({
                                    "batchId": frame.header["batchId"],
                                    "seq": 1,
                                    "dup": false
                                }),
                                &[],
                            ),
                            _ => continue,
                        };
                        if ws.send(reply.into()).await.is_err() {
                            return;
                        }
                    }
                });
            }
        });

        let dir = tempfile::tempdir().unwrap();
        let (host, store) = host_on(&url, dir.path());
        let workspace = crate::workspace_host::WorkspaceHost::open(
            store.clone(),
            crate::workspace_host::WorkspaceHostConfig {
                device_id: "host".into(),
                device_name: "host".into(),
                platform: "linux".into(),
                org_id: "org".into(),
                user_id: "user".into(),
                edge: None,
                local_only: false,
            },
        )
        .unwrap();
        workspace
            .create_chat("size-park", None, Some("host"), None, None)
            .unwrap();
        let mut row = workspace.chat("size-park").unwrap().unwrap();
        row.room_gen = Some(STORED_ROOM_GEN);
        workspace.import_chat_row(&row).unwrap();
        host.set_workspace(workspace);

        let handle = host.open("size-park").unwrap();
        until("client caught up", || {
            lock(&handle.chat2)
                .as_ref()
                .is_some_and(|client| client.caught_up())
        })
        .await;

        handle.doc.doc().get_text("body").insert(0, "v1").unwrap();
        handle.doc.doc().commit();
        let blob = handle
            .doc
            .doc()
            .export(loro::ExportMode::all_updates())
            .unwrap();
        handle.enqueue_checkpoint_obligation(&store, blob);

        until("first checkpoint attempt rejected with 413 and parked", || {
            checkpoint_posts.load(Ordering::SeqCst) == 1
                && !handle.checkpointing.load(Ordering::Acquire)
                && handle.checkpoint_parked_for_size()
        })
        .await;

        assert!(handle.has_checkpoint_barrier());
        assert!(store.has_rejected_chat_updates("size-park").unwrap());

        host.spawn_chat2_checkpoint(&handle, "durable-rejection");
        tokio::time::sleep(Duration::from_millis(150)).await;
        assert_eq!(
            checkpoint_posts.load(Ordering::SeqCst),
            1,
            "unchanged document must stay parked and not retry durable-rejection"
        );

        reject_413.store(false, Ordering::Release);
        handle.doc.doc().get_text("body").insert(2, " v2").unwrap();
        handle.doc.doc().commit();
        assert!(
            !handle.checkpoint_parked_for_size(),
            "document version change must unpark checkpoint retries"
        );

        host.spawn_chat2_checkpoint(&handle, "durable-rejection");
        until("checkpoint succeeds once document changed", || {
            checkpoint_posts.load(Ordering::SeqCst) == 2
                && !handle.has_checkpoint_barrier()
                && !store.has_rejected_chat_updates("size-park").unwrap()
        })
        .await;

        host.shutdown_workers().await;
        server.abort();
    }

    #[tokio::test]
    async fn relay_retirement_preserves_batch_rejected_after_adoption() {
        let dir = tempfile::tempdir().unwrap();
        let store = zeron_sync::DocsStore::open(dir.path()).unwrap();
        store
            .enqueue_chat_update("relay-adopt-reject", "batch-a", &[1, 2, 3])
            .unwrap();
        store
            .enqueue_chat_update("relay-adopt-reject", "batch-b", &[4, 5, 6])
            .unwrap();

        let state = state();
        state.relaying.store(true, Ordering::Release);
        let pending = store
            .pending_non_rejected_chat_updates("relay-adopt-reject")
            .unwrap();
        assert_eq!(state.adopt_unrelayed(pending), 2);

        store
            .reject_chat_update("relay-adopt-reject", "batch-a")
            .unwrap();

        let _ = state.retirable(false);
        let retired = state.retirable(true);
        assert_eq!(retired.len(), 2);

        store
            .retire_non_rejected_chat_updates("relay-adopt-reject", &retired)
            .unwrap();

        let still_rejected = store.rejected_chat_updates("relay-adopt-reject").unwrap();
        assert_eq!(still_rejected.len(), 1);
        assert_eq!(still_rejected[0].0, "batch-a");
        assert!(
            store
                .pending_non_rejected_chat_updates("relay-adopt-reject")
                .unwrap()
                .is_empty()
        );
    }
}
