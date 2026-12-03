//! Sessions: one chat's doc mirror, its incrementally maintained transcript,
//! the composer state, and every command a viewer can issue.
//!
//! Writer discipline (what a viewer writes into the session doc):
//! - `commands`: append-only own entries (run / steer / interrupt /
//!   respondInput) with client-minted message ids for optimistic echo;
//! - `queue`: enqueue + reorder. Edits and removals go through the host
//!   (lease / acknowledgement RPCs) because it serializes them with delivery.
//!
//! The host writes all transcript entries and command outcomes.

mod snapshot;
pub(crate) mod transcript;

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock, Weak};

use tokio::sync::watch;
use zeron_doc::{
    CommandBasedOn, MessagePart, MessageRole, MessageStatus, QueueDeliveryGate, QueuedMessage,
    SessionCommandEntry, SessionCommandPayload, SessionCommandStatus, SessionDoc,
    SessionMessageEntry,
};
use zeron_sync::attachment_store::{HeldBody, HeldPayload, HeldSend, HeldUpload};
use zeron_proto::{
    ChatIndicator, ContextUsage, RunRequest, SandboxLevel, UserInputAnswer, WorktreeSpec,
};

pub use snapshot::{
    AppendHint, ComposerState, Entry, HostCapabilities, HostInfo, InputRequest, LiveStatus,
    LocalEcho, PendingKind, PendingSend, QueueGate, QueueItem, RoomState, SessionSnapshot,
    SnapshotDelta, TranscriptLoad,
};
use transcript::{Dirty, Tracker};

use crate::attachments;
use crate::client::ClientInner;
use crate::connectivity::{ConnectivityState, SendState, send_state};
use crate::error::{ClientError, Result};
use crate::{lock, now_ms, read, write};

/// Coalescing window for remote-import republishes (one display frame).
const REFRESH_FRAME: std::time::Duration = std::time::Duration::from_millis(16);
/// How long an empty transcript on screen says it's syncing. Past this, saying so
/// would be an endless spinner, so it says what it's waiting for instead.
const LOAD_PATIENCE_MS: i64 = 20_000;

impl Drop for SessionCore {
    fn drop(&mut self) {
        self.tasks.cancel();
    }
}

/// What to do with a message typed while the agent is working.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum BusyPolicy {
    /// Park it on the shared queue until the turn ends (the default).
    #[default]
    Queue,
    /// Deliver mid-turn: a steer command into the live turn when the
    /// harness steers mid-turn (the host holds it for turn-boundary agents
    /// and never interrupts to deliver it); otherwise it queues.
    Steer,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum QueueAction {
    SendNow,
    Steer,
    Remove,
}

/// Image bytes picked in the composer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutgoingAttachment {
    pub name: String,
    pub mime_type: String,
    pub data: Vec<u8>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct SendRequest {
    pub text: String,
    pub attachments: Vec<OutgoingAttachment>,
    /// Host-side isolated worktree for this run (new-session "New worktree").
    pub worktree: Option<WorktreeSpec>,
    pub busy: BusyPolicy,
}

impl SendRequest {
    pub fn text(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            ..Default::default()
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SendOutcome {
    /// A new turn was requested (`run`); echo id = `message_id`.
    Started { message_id: String },
    /// Delivered into the live turn (`steer`).
    Steered { message_id: String },
    /// Parked on the shared queue.
    Queued { queue_id: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueueEditLease {
    pub row_id: String,
    pub lease_id: String,
    /// Row text at lease time (edit starts from this).
    pub text: String,
    pub base_text_hash: String,
    pub expires_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QueueEditStart {
    Acquired(QueueEditLease),
    /// Another editor holds the row.
    Locked,
    /// The row left the queue.
    Missing,
    /// Host unreachable / capability missing.
    Unavailable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueueEditAction {
    /// Save the new text.
    Commit,
    /// Keep the old text, release the row.
    Cancel,
    /// Delete the row.
    Discard,
    /// Release without changing anything.
    Release,
}

impl QueueEditAction {
    fn wire(self) -> &'static str {
        match self {
            QueueEditAction::Commit => "commit",
            QueueEditAction::Cancel => "cancel",
            QueueEditAction::Discard => "discard",
            QueueEditAction::Release => "releaseUnchanged",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueueEditFinish {
    Finished,
    /// The row changed under the lease (hash mismatch).
    Conflict,
    Missing,
    /// The lease was superseded or expired.
    Lost,
    Unavailable,
}

/// Mutable per-session state behind one lock.
struct CoreState {
    tracker: Tracker,
    queue: Vec<QueuedMessage>,
    commands: Vec<SessionCommandEntry>,
    /// Own sends waiting for their bytes to reach the edge's store. Not in
    /// the doc yet, so they show from here.
    held: Vec<HeldSend>,
    /// Files kept for a retry, by the message they were sent with; let go
    /// once that message is in the transcript.
    kept: HashMap<String, Vec<String>>,
    context_usage: Option<ContextUsage>,
    /// Stable echo entries by message id.
    echoes: HashMap<String, Arc<Entry>>,
    /// The Cloud setup placeholder last shown (kept so an unchanged one
    /// keeps its `Arc` and `rev`).
    setup_placeholder: Option<Arc<Entry>>,
    pending: Vec<PendingSend>,
    /// Delivery-grace clock per message id (retry restarts it).
    grace_started: HashMap<String, i64>,
    queue_actions_pending: HashSet<String>,
    queue_error: Option<String>,
    last_submitted: Option<String>,
    transfer_progress: Option<f64>,
    hydrated: bool,
    transcript_revision: u64,
    composer_revision: u64,
}

pub(crate) struct SessionCore {
    pub(crate) chat_id: String,
    client: Weak<ClientInner>,
    /// Live chat2 room (declared before `doc`: it drops — and flushes — first).
    room: Mutex<Option<Arc<crate::live::room::Room>>>,
    /// Verified cursor restored with the local snapshot (room join cursor).
    initial_cursor: u64,
    /// Newest relay journal row replayed with that snapshot.
    journaled: std::sync::atomic::AtomicI64,
    /// When a view last attached (ms): the idle clock's and the load's starting point.
    attached_at_ms: std::sync::atomic::AtomicI64,
    refresh_wake: Arc<tokio::sync::Notify>,
    tasks: tokio_util::sync::CancellationToken,
    doc: Arc<SessionDoc>,
    write_gate: Mutex<()>,
    dirty: Arc<Mutex<Dirty>>,
    _subscription: loro::Subscription,
    state: Mutex<CoreState>,
    transcript_tx: watch::Sender<Arc<SessionSnapshot>>,
    composer: RwLock<Arc<ComposerState>>,
    /// Serializes composer recomputes: each reads its inputs and publishes
    /// under it, so an older read can't land after a newer one.
    recompute_gate: Mutex<()>,
    view_attached: AtomicBool,
    /// Last open/attach/detach (warm-set eviction order).
    touched_ms: std::sync::atomic::AtomicI64,
}

impl SessionCore {
    pub(crate) fn new(
        chat_id: &str,
        client: &Arc<ClientInner>,
        doc: SessionDoc,
        cursor: u64,
    ) -> Arc<Self> {
        let doc = Arc::new(doc);
        let dirty = Arc::new(Mutex::new(Dirty::all()));
        let sink = dirty.clone();
        let subscription = doc.doc().subscribe_root(Arc::new(move |event| {
            lock(&sink).observe(&event);
        }));
        let (transcript_tx, _) = watch::channel(Arc::new(SessionSnapshot {
            chat_id: chat_id.to_owned(),
            ..Default::default()
        }));
        let composer = Arc::new(empty_composer(chat_id));
        let refresh_wake = Arc::new(tokio::sync::Notify::new());
        let tasks = client.cancel.child_token();
        let core = Arc::new(Self {
            chat_id: chat_id.to_owned(),
            client: Arc::downgrade(client),
            room: Mutex::new(None),
            initial_cursor: cursor,
            journaled: std::sync::atomic::AtomicI64::new(0),
            attached_at_ms: std::sync::atomic::AtomicI64::new(0),
            refresh_wake: refresh_wake.clone(),
            tasks: tasks.clone(),
            doc,
            write_gate: Mutex::new(()),
            dirty,
            _subscription: subscription,
            state: Mutex::new(CoreState {
                tracker: Tracker::new(),
                queue: Vec::new(),
                commands: Vec::new(),
                held: client
                    .live()
                    .and_then(|live| live.store.held_sends_for(chat_id).ok())
                    .unwrap_or_default(),
                kept: client
                    .live()
                    .map(|live| live.escorts.kept_for_chat(chat_id))
                    .unwrap_or_default()
                    .into_iter()
                    .fold(HashMap::new(), |mut kept, (message, upload)| {
                        kept.entry(message).or_insert_with(Vec::new).push(upload);
                        kept
                    }),
                context_usage: None,
                echoes: HashMap::new(),
                setup_placeholder: None,
                pending: Vec::new(),
                grace_started: HashMap::new(),
                queue_actions_pending: HashSet::new(),
                queue_error: None,
                last_submitted: None,
                transfer_progress: None,
                hydrated: false,
                transcript_revision: 0,
                composer_revision: 0,
            }),
            transcript_tx,
            composer: RwLock::new(composer),
            recompute_gate: Mutex::new(()),
            view_attached: AtomicBool::new(false),
            touched_ms: std::sync::atomic::AtomicI64::new(now_ms()),
        });
        // Coalesced republish for remote imports (a backfill of N rows costs
        // ~one refresh per frame, not N).
        let weak = Arc::downgrade(&core);
        crate::runtime::shared().spawn(async move {
            loop {
                tokio::select! {
                    _ = tasks.cancelled() => return,
                    _ = refresh_wake.notified() => {}
                }
                let Some(core) = weak.upgrade() else { return };
                core.refresh();
                drop(core);
                tokio::time::sleep(REFRESH_FRAME).await;
            }
        });
        core
    }

    /// Remote change landed: refresh on the next frame.
    pub(crate) fn schedule_refresh(&self) {
        self.refresh_wake.notify_one();
    }

    pub(crate) fn room(&self) -> Option<Arc<crate::live::room::Room>> {
        lock(&self.room).clone()
    }

    /// Drop the room (deleted chat): its tasks stop and it flushes once.
    pub(crate) fn close_room(&self) {
        let room = lock(&self.room).take();
        drop(room);
    }

    /// Live: join the chat's chat2 room once its row says it's dialable
    /// (roomGen ≥ 2). Idempotent.
    pub(crate) fn ensure_room(self: &Arc<Self>, client: &Arc<ClientInner>) {
        let Some(live) = client.live() else { return };
        if lock(&self.room).is_some() {
            return;
        }
        let Some(chat) = client.workspace.chat(&self.chat_id) else {
            return;
        };
        if chat.room_gen.unwrap_or(1) < 2 {
            // A retired legacy (s2) room: nothing to dial. Show what's local
            // instead of an endless loader.
            let newly = !std::mem::replace(&mut lock(&self.state).hydrated, true);
            if newly {
                self.schedule_refresh();
            }
            return;
        }
        let core = Arc::downgrade(self);
        let on_applied: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            if let Some(core) = core.upgrade() {
                if core
                    .room()
                    .is_some_and(|r| r.status.caught_up.load(Ordering::Acquire))
                {
                    let newly = {
                        let mut st = lock(&core.state);
                        !std::mem::replace(&mut st.hydrated, true)
                    };
                    if newly {
                        tracing::debug!(chat = %core.chat_id, "session hydrated from the room");
                    }
                }
                core.schedule_refresh();
            }
        });
        let weak_client = Arc::downgrade(client);
        let status_core = Arc::downgrade(self);
        let on_status: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            if let Some(client) = weak_client.upgrade() {
                client.recompute_connectivity();
                if let Some(core) = status_core.upgrade() {
                    core.recompute_composer(&client);
                }
            }
        });
        let room = crate::live::room::Room::start(
            &self.doc,
            &self.chat_id,
            self.initial_cursor,
            crate::live::room::RoomDeps {
                bearer: crate::live::LiveBackend::bearer(client),
                edge: live.edge.clone(),
                device_id: client.config.device_id.clone(),
                store: live.store.clone(),
                on_applied,
                on_status,
                cancel: client.cancel.clone(),
                relay_layer: client.config.relay_layer,
                route: self.relay_route(client, &chat),
                journaled: self.journaled.load(Ordering::Acquire),
                path: client.path_gate(),
            },
        );
        let mut slot = lock(&self.room);
        if slot.is_none() {
            *slot = Some(room);
        }
    }

    /// Note the relay journal rows the local load replayed.
    pub(crate) fn set_journaled(&self, ordinal: i64) {
        self.journaled.store(ordinal, Ordering::Release);
    }

    /// Where this chat stands for the relay layer, right now.
    fn relay_route(
        &self,
        client: &Arc<ClientInner>,
        chat: &zeron_proto::Chat,
    ) -> crate::live::room::RelayRoute {
        use zeron_proto::relay_gen::CHAT_RELAY_CAPABILITY;
        let workspace = client.workspace.snapshot();
        let device = workspace.device(&chat.device_id);
        let host_online = device.is_some_and(|d| d.online);
        let on_screen = self.view_attached();
        let generation = chat.room_gen.unwrap_or(1);
        crate::live::room::RelayRoute {
            generation,
            host: chat.device_id.clone(),
            host_reads_queue: device
                .is_some_and(|d| d.capabilities.iter().any(|c| c == CHAT_RELAY_CAPABILITY)),
            on_screen,
            host_online,
        }
    }

    /// The chat's row, this screen or the app's state may have changed.
    pub(crate) fn refresh_relay(&self, client: &Arc<ClientInner>) {
        let Some(room) = self.room() else { return };
        let Some(chat) = client.workspace.chat(&self.chat_id) else {
            return;
        };
        room.set_route(&self.relay_route(client, &chat));
    }

    /// Persist the doc now (backgrounding).
    pub(crate) fn flush(&self) {
        if let Some(room) = self.room() {
            room.flush();
        }
    }

    pub(crate) fn doc(&self) -> &Arc<SessionDoc> {
        &self.doc
    }

    fn client(&self) -> Result<Arc<ClientInner>> {
        self.client.upgrade().ok_or(ClientError::Closed)
    }

    pub(crate) fn set_hydrated(&self) {
        lock(&self.state).hydrated = true;
    }

    /// Serialized doc write, then an incremental refresh.
    pub(crate) fn write<R>(
        &self,
        f: impl FnOnce(&SessionDoc) -> std::result::Result<R, zeron_doc::DocError>,
    ) -> Result<R> {
        let result = {
            let _gate = lock(&self.write_gate);
            let client = self.client()?;
            if let Some(live) = client.live() {
                // A new chat's registry row must survive alongside its outbox:
                // recovery needs its host and room generation before any UI opens it.
                live.persist_registry(&client)?;
            }
            let result = f(&self.doc)?;
            if let Some(live) = client.live() {
                live.store
                    .schedule_sync_job(&self.chat_id, crate::live::delivery::JOB)
                    .map_err(|err| ClientError::Storage(err.to_string()))?;
                live.delivery_wake.notify_one();
            }
            result
        };
        self.refresh();
        Ok(result)
    }

    pub(crate) fn snapshot(&self) -> Arc<SessionSnapshot> {
        self.transcript_tx.borrow().clone()
    }

    pub(crate) fn subscribe(&self) -> watch::Receiver<Arc<SessionSnapshot>> {
        self.transcript_tx.subscribe()
    }

    pub(crate) fn composer(&self) -> Arc<ComposerState> {
        read(&self.composer).clone()
    }

    /// Oldest unadopted send (feeds the workspace row badge).
    pub(crate) fn send_state(&self) -> Option<SendState> {
        oldest_state(&lock(&self.state).pending)
    }

    /// When this device's oldest unadopted send was made, if one waits.
    pub(crate) fn oldest_pending_send_ms(&self) -> Option<i64> {
        lock(&self.state).pending.iter().map(|p| p.sent_at_ms).min()
    }

    pub(crate) fn has_pending_sends(&self) -> bool {
        !lock(&self.state).pending.is_empty()
            || self.room().is_some_and(|room| room.has_pending_pushes())
    }

    /// Apply queued doc events + time-driven state; publish what changed.
    pub(crate) fn refresh(&self) {
        let Ok(client) = self.client() else { return };
        let dirty = std::mem::take(&mut *lock(&self.dirty));
        let now = now_ms();
        let degraded = client.chat_delivery_degraded(&self.chat_id);
        let workspace = client.workspace.snapshot();
        let (indicator_working, working_since_ms) = workspace
            .session(&self.chat_id)
            .map_or((false, None), |row| {
                (
                    row.host_indicator == ChatIndicator::Working,
                    row.working_since_ms,
                )
            });
        // A Cloud chat whose machine isn't up yet: it is being started (or
        // woken) for the latest message. Or it is up, and installs a release
        // before it answers (its edge says so: `cloud_stage`).
        let machine = workspace
            .session(&self.chat_id)
            .filter(|row| zeron_proto::is_cloud_device(&row.device_id, ""))
            .map_or(MachineWait::Up, |row| {
                if client.cloud_machine_updating(&row.device_id) {
                    MachineWait::Updating
                } else if client.cloud_machine_slow(&row.device_id) {
                    MachineWait::Slow
                } else if !workspace.device(&row.device_id).is_some_and(|d| d.online) {
                    MachineWait::Booting
                } else {
                    MachineWait::Up
                }
            });
        let cloud_booting = machine == MachineWait::Booting;
        let restored_at_ms = workspace
            .session(&self.chat_id)
            .filter(|row| zeron_proto::is_cloud_device(&row.device_id, ""))
            .and_then(|row| client.cloud_store_restored(&row.device_id, now));
        drop(workspace);
        let mut transcript_event = None;
        let send_before;
        let send_after;
        let mut ran_uploads: Vec<String> = Vec::new();
        {
            let mut st = lock(&self.state);
            send_before = oldest_state(&st.pending);
            let change = st.tracker.refresh(self.doc.doc(), &dirty);
            if dirty.queue {
                st.queue = self.doc.read_queue().unwrap_or_default();
            }
            if dirty.commands {
                st.commands = self.doc.read_commands().unwrap_or_default();
            }
            if dirty.meta {
                st.context_usage = self.doc.context_usage();
            }
            // A send its machine is updating for isn't late: it gets there.
            let held = matches!(machine, MachineWait::Updating | MachineWait::Slow);
            let echoes_changed =
                derive_pending(&mut st, &client.config.device_id, degraded, held, now);
            if !st.kept.is_empty() {
                let ran: Vec<String> = st
                    .kept
                    .keys()
                    .filter(|message| st.tracker.contains_id(message))
                    .cloned()
                    .collect();
                for message in ran {
                    ran_uploads.extend(st.kept.remove(&message).unwrap_or_default());
                }
            }
            send_after = oldest_state(&st.pending);
            let previous = self.snapshot();
            let streaming = st
                .tracker
                .entries()
                .last()
                .is_some_and(|e| e.is_streaming());
            let live = LiveFlags {
                // Saved mid-turn and with no way to hear the rest, a streaming tail
                // is only a copy of what was. "Writing…" with a clock running would
                // read as stuck, for as long as the host stays away.
                working: (indicator_working || streaming) && !degraded,
                working_since_ms,
                cloud_booting,
                restored_at_ms,
            };
            let placeholder_changed = refresh_setup_placeholder(&mut st, machine);
            let live_changed = previous.working != live.working
                || previous.working_since_ms != live.working_since_ms
                || previous.hydrated != st.hydrated
                || previous.restored_at_ms != live.restored_at_ms
                || placeholder_changed;
            if change.is_some()
                || echoes_changed
                || dirty.meta
                || live_changed
                || st.transcript_revision == 0
            {
                st.transcript_revision += 1;
                let snapshot = build_snapshot(&self.chat_id, &st, change, live, &previous);
                transcript_event = Some(snapshot.revision);
                self.transcript_tx.send_replace(Arc::new(snapshot));
            }
        }
        if let Some(revision) = transcript_event {
            client.events.session(&self.chat_id, revision);
        }
        // Files kept for a retry are let go once their message has run.
        if let Some(live) = client.live() {
            for upload_id in ran_uploads {
                live.escorts.remove_stored(&upload_id);
            }
        }
        self.recompute_composer(&client);
        if send_before != send_after {
            client.recompute_workspace();
        }
    }

    /// Rebuild the composer view (also after workspace/connectivity changes).
    pub(crate) fn recompute_composer(&self, client: &Arc<ClientInner>) {
        let _gate = lock(&self.recompute_gate);
        let workspace = client.workspace.snapshot();
        let row = workspace.session(&self.chat_id).cloned();
        let snapshot = self.snapshot();
        let degraded = client.chat_delivery_degraded(&self.chat_id);
        let room = client.room_state(&self.chat_id);
        let mut st = lock(&self.state);
        let host_id = row
            .as_ref()
            .map(|r| r.device_id.clone())
            .unwrap_or_default();
        let device = workspace.device(&host_id);
        let capabilities =
            client.host_capabilities(&host_id, row.as_ref().and_then(|r| r.harness.as_deref()));
        let indicator = row.as_ref().map_or(ChatIndicator::Idle, |r| r.indicator);
        let host_indicator = row
            .as_ref()
            .map_or(ChatIndicator::Idle, |r| r.host_indicator);
        let busy = matches!(
            host_indicator,
            ChatIndicator::Working | ChatIndicator::AwaitingInput
        );
        let turn_running = host_indicator == ChatIndicator::Working || snapshot.streaming;
        let transcript_load = self.transcript_load(client, &snapshot, row.as_deref(), device);
        let mut next = ComposerState {
            chat_id: self.chat_id.clone(),
            revision: 0,
            title: row
                .as_ref()
                .map_or_else(|| "New session".into(), |r| r.title.clone()),
            host: HostInfo {
                device_id: host_id.clone(),
                name: device.map(|d| d.name.clone()),
                online: device.is_some_and(|d| d.online),
                capabilities,
            },
            live: LiveStatus {
                indicator,
                turn_running,
                working_since_ms: row.as_ref().and_then(|r| r.working_since_ms),
                streaming: snapshot.streaming,
                // Unreachable, a stop would wait in the doc and could land on a later turn.
                // Waiting on its subagents, a stop ends them (the engine's `stop_parent`).
                can_interrupt: (busy || host_indicator == ChatIndicator::Waiting || snapshot.streaming) && !degraded,
            },
            queue: st
                .queue
                .iter()
                .map(|item| queue_item(item, &client.config.device_id, &st.queue_actions_pending))
                .collect(),
            pending_sends: st.pending.clone(),
            send_state: oldest_state(&st.pending),
            delivery_degraded: degraded,
            room,
            transfer_progress: st.transfer_progress,
            open_input: open_input(st.tracker.entries()),
            queue_error: st.queue_error.clone(),
            last_submitted_message_id: st.last_submitted.clone(),
            context_usage: st.context_usage,
            transcript_load,
        };
        let current = self.composer();
        next.revision = current.revision;
        if *current == next {
            return;
        }
        st.composer_revision += 1;
        next.revision = st.composer_revision;
        drop(st);
        let revision = next.revision;
        *write(&self.composer) = Arc::new(next);
        client.events.composer(&self.chat_id, revision);
    }

    /// Why the transcript is empty, if it is. Anything held here shows at once, so
    /// the row is only read for a chat this device has nothing of.
    fn transcript_load(
        &self,
        client: &Arc<ClientInner>,
        snapshot: &SessionSnapshot,
        row: Option<&crate::workspace::SessionRow>,
        device: Option<&crate::workspace::DeviceView>,
    ) -> TranscriptLoad {
        if client.is_demo() || !snapshot.entries.is_empty() {
            return TranscriptLoad::Ready;
        }
        let attached_at = self.attached_at_ms.load(Ordering::Acquire);
        let room = self.room();
        snapshot::transcript_load(snapshot::LoadInputs {
            has_content: false,
            has_messages: client
                .workspace
                .chat(&self.chat_id)
                .is_some_and(|chat| chat.last_message_at.is_some()),
            network: client.network_online()
                && client.connectivity().state != ConnectivityState::Offline,
            generation: row.map_or(1, |r| r.room_gen),
            room_answered: room.is_some_and(|room| room.answered()),
            host_online: device.is_some_and(|d| d.online),
            waited_too_long: self.view_attached()
                && attached_at > 0
                && now_ms() - attached_at >= LOAD_PATIENCE_MS,
        })
    }

    fn update_state(&self, f: impl FnOnce(&mut CoreState)) {
        f(&mut lock(&self.state));
        if let Ok(client) = self.client() {
            self.recompute_composer(&client);
        }
    }

    #[allow(dead_code)] // attachment escort progress (live uploads)
    pub(crate) fn set_transfer_progress(&self, progress: Option<f64>) {
        self.update_state(|st| st.transfer_progress = progress);
    }

    fn last_entry_id(&self) -> Option<String> {
        self.snapshot()
            .entries
            .get(..self.snapshot().transcript_len)
            .and_then(|e| e.last())
            .map(|e| e.id.clone())
    }

    fn queue_command(&self, device_id: &str, payload: SessionCommandPayload) -> Result<String> {
        self.queue_command_as(crate::new_id(), device_id, payload)
    }

    fn queue_command_as(
        &self,
        id: String,
        device_id: &str,
        payload: SessionCommandPayload,
    ) -> Result<String> {
        let now = now_ms();
        // A Cloud machine may be asleep for days: its messages wait a week.
        let cloud = self
            .client()
            .ok()
            .and_then(|client| client.workspace.chat(&self.chat_id))
            .is_some_and(|chat| zeron_proto::is_cloud_device(&chat.device_id, ""));
        let entry = SessionCommandEntry {
            id,
            payload,
            issued_by: device_id.to_owned(),
            issued_at: now,
            based_on: self.last_entry_id().map(|turn_id| CommandBasedOn {
                turn_id: Some(turn_id),
                frontier: None,
            }),
            expires_at: Some(now + zeron_doc::command_ttl_ms(cloud)),
            status: SessionCommandStatus::Pending,
            resolution: None,
        };
        let id = entry.id.clone();
        self.write(|doc| doc.queue_command(&entry))?;
        Ok(id)
    }

    /// A held send's bytes are safe: it enters the chat under the id it was
    /// held with, its clocks starting now. Repeatable after a crash.
    pub(crate) fn release_held(&self, send: &HeldSend, device_id: &str) -> Result<()> {
        match &send.payload.body {
            HeldBody::Command { payload } => {
                let present = self
                    .doc
                    .read_commands()
                    .is_ok_and(|commands| commands.iter().any(|c| c.id == send.id));
                if !present {
                    self.queue_command_as(send.id.clone(), device_id, payload.clone())?;
                }
            }
            HeldBody::Row { item } => {
                let present = self
                    .doc
                    .read_queue()
                    .is_ok_and(|queue| queue.iter().any(|q| q.id == item.id));
                if !present {
                    let mut item = item.clone();
                    item.issued_at = now_ms();
                    self.write(|doc| doc.push_queued(&item))?;
                }
            }
        }
        Ok(())
    }

    /// The outbox changed: show it.
    pub(crate) fn reload_held(&self) {
        let Ok(client) = self.client() else { return };
        let held = client
            .live()
            .and_then(|live| live.store.held_sends_for(&self.chat_id).ok())
            .unwrap_or_default();
        lock(&self.state).held = held;
        self.refresh();
    }

    pub(crate) fn view_attached(&self) -> bool {
        self.view_attached.load(Ordering::Acquire)
    }

    pub(crate) fn touch(&self) {
        self.touched_ms.store(now_ms(), Ordering::Release);
    }

    pub(crate) fn touched_ms(&self) -> i64 {
        self.touched_ms.load(Ordering::Acquire)
    }
}

fn empty_composer(chat_id: &str) -> ComposerState {
    ComposerState {
        chat_id: chat_id.to_owned(),
        revision: 0,
        title: "New session".into(),
        host: HostInfo {
            device_id: String::new(),
            name: None,
            online: false,
            capabilities: HostCapabilities::default(),
        },
        live: LiveStatus {
            indicator: ChatIndicator::Idle,
            turn_running: false,
            working_since_ms: None,
            streaming: false,
            can_interrupt: false,
        },
        queue: Vec::new(),
        pending_sends: Vec::new(),
        send_state: None,
        delivery_degraded: false,
        room: RoomState::default(),
        transfer_progress: None,
        open_input: None,
        queue_error: None,
        last_submitted_message_id: None,
        context_usage: None,
        transcript_load: TranscriptLoad::Ready,
    }
}

fn oldest_state(pending: &[PendingSend]) -> Option<SendState> {
    pending.iter().min_by_key(|p| p.sent_at_ms).map(|oldest| {
        if pending.iter().any(|p| p.state == SendState::Failed) {
            SendState::Failed
        } else {
            oldest.state
        }
    })
}

fn queue_item(item: &QueuedMessage, device_id: &str, pending: &HashSet<String>) -> QueueItem {
    QueueItem {
        id: item.id.clone(),
        text: item.text.clone(),
        visible_text: attachments::queue_visible_text(&item.text, &item.attachments),
        attachments: item.attachments.clone(),
        hold_for_turn_end: item.hold_for_turn_end,
        issued_by: item.issued_by.clone(),
        from_this_device: item.issued_by == device_id,
        issued_at_ms: item.issued_at,
        edited_at_ms: item.edited_at,
        gate: item.delivery_gate.as_ref().map(|gate| match gate {
            QueueDeliveryGate::Editing {
                owner_device_id,
                expires_at_ms,
                ..
            } => QueueGate::Editing {
                owner_device_id: owner_device_id.clone(),
                expires_at_ms: *expires_at_ms,
                mine: owner_device_id == device_id,
            },
            QueueDeliveryGate::ReviewRequired {
                owner_device_id, ..
            } => QueueGate::ReviewRequired {
                owner_device_id: owner_device_id.clone(),
            },
        }),
        action_pending: pending.contains(&item.id),
    }
}

/// The newest unresolved question with at least one question to answer.
fn open_input(entries: &[Arc<Entry>]) -> Option<InputRequest> {
    for entry in entries.iter().rev() {
        for part in entry.message.parts.iter().rev() {
            if let MessagePart::Input {
                request_id,
                questions,
                resolved: false,
                ..
            } = part
                && !questions.is_empty()
            {
                return Some(InputRequest {
                    entry_id: entry.id.clone(),
                    request_id: request_id.clone(),
                    questions: questions.clone(),
                });
            }
        }
    }
    None
}

/// The `pending://` upload ids a command names.
fn command_uploads(payload: &SessionCommandPayload) -> Vec<String> {
    let refs: Vec<String> = match payload {
        SessionCommandPayload::Run { request, .. } => request.attachments.clone(),
        SessionCommandPayload::Steer { prompt, .. } => attachments::parse_user_message(prompt)
            .images
            .into_iter()
            .map(|image| image.path)
            .collect(),
        _ => Vec::new(),
    };
    refs.iter()
        .filter_map(|r| attachments::parse_pending_ref(r))
        .map(|(upload_id, _)| upload_id.to_owned())
        .collect()
}

/// Own run/steer commands whose message hasn't landed = pending echoes.
/// Returns whether the echo set/states changed.
/// `held`: the chat's Cloud machine is updating before it answers, so a send
/// waiting on it isn't failed for its age (one that was refused still is).
fn derive_pending(
    st: &mut CoreState,
    device_id: &str,
    degraded: bool,
    held: bool,
    now: i64,
) -> bool {
    struct Attempt {
        text: String,
        kind: PendingKind,
        first_issued: i64,
        live: bool,
        dead: bool,
    }
    let mut order: Vec<String> = Vec::new();
    let mut attempts: HashMap<String, Attempt> = HashMap::new();
    for command in &st.commands {
        if command.issued_by != device_id {
            continue;
        }
        let (message_id, text, kind) = match &command.payload {
            SessionCommandPayload::Run { injected: _,
                request,
                message_id,
            } => (message_id, &request.prompt, PendingKind::Run),
            SessionCommandPayload::Steer { injected: _,
                prompt,
                message_id: Some(message_id),
            } => (message_id, prompt, PendingKind::Steer),
            _ => continue,
        };
        if st.tracker.contains_id(message_id) {
            continue;
        }
        let expired = now >= command.effective_expiry();
        let (live, dead) = match command.status {
            SessionCommandStatus::Pending => (!expired, expired),
            SessionCommandStatus::Applied => (true, false),
            SessionCommandStatus::Rejected
            | SessionCommandStatus::Expired
            | SessionCommandStatus::Superseded => (false, true),
            SessionCommandStatus::Cancelled => continue,
        };
        let attempt = attempts.entry(message_id.clone()).or_insert_with(|| {
            order.push(message_id.clone());
            Attempt {
                text: text.clone(),
                kind,
                first_issued: command.issued_at,
                live: false,
                dead: false,
            }
        });
        attempt.live |= live;
        attempt.dead |= dead;
    }
    let mut next = Vec::with_capacity(order.len() + st.held.len());
    for message_id in order {
        let attempt = &attempts[&message_id];
        // No path, or no host: this send is saved and goes when one's back, so that
        // doesn't count against it. "Not delivered" is for a path that's up and failing.
        if degraded && attempt.live {
            st.grace_started.insert(message_id.clone(), now);
        }
        let started = st
            .grace_started
            .get(&message_id)
            .copied()
            .unwrap_or(attempt.first_issued);
        let parsed = attachments::parse_user_message(&attempt.text);
        let dead = attempt.dead && !attempt.live;
        let mut state = send_state(started, degraded, dead, now);
        if held && !dead && state == SendState::Failed {
            state = send_state(now, degraded, false, now);
        }
        next.push(PendingSend {
            state,
            message_id,
            text: attempt.text.clone(),
            visible_text: parsed.text,
            images: parsed.images.into_iter().map(|i| i.path).collect(),
            kind: attempt.kind,
            sent_at_ms: attempt.first_issued,
            removable: false,
        });
    }
    // Held sends aren't on the delivery clock: they're still on their way to
    // the store, for as long as that takes. Only a real failure reads as one.
    for send in &st.held {
        let message_id = send.payload.message_id().unwrap_or(&send.id);
        if st.tracker.contains_id(message_id) || next.iter().any(|p| p.message_id == message_id) {
            continue;
        }
        let parsed = attachments::parse_user_message(send.payload.prompt());
        next.push(PendingSend {
            state: if send.failure.is_some() {
                SendState::Failed
            } else if degraded {
                SendState::Queued
            } else {
                SendState::Sending
            },
            message_id: message_id.to_owned(),
            text: send.payload.prompt().to_owned(),
            visible_text: parsed.text,
            images: parsed.images.into_iter().map(|i| i.path).collect(),
            kind: match &send.payload.body {
                HeldBody::Command {
                    payload: SessionCommandPayload::Steer { .. },
                } => PendingKind::Steer,
                _ => PendingKind::Run,
            },
            sent_at_ms: send.created_at,
            removable: true,
        });
    }
    let live_ids: HashSet<&str> = next.iter().map(|p| p.message_id.as_str()).collect();
    st.grace_started
        .retain(|id, _| live_ids.contains(id.as_str()));
    let changed = next != st.pending;
    if changed {
        // Rebuild echo entries, reusing unchanged Arcs.
        let mut echoes = HashMap::with_capacity(next.len());
        for pending in &next {
            let reuse = st.echoes.get(&pending.message_id).filter(|e| {
                e.echo.as_ref().map(|x| x.state) == Some(pending.state)
                    && matches!(e.message.parts.first(), Some(MessagePart::Text { text, .. }) if *text == pending.text)
            });
            let entry = match reuse {
                Some(entry) => entry.clone(),
                None => {
                    let rev = st.tracker.next_rev();
                    Arc::new(Entry {
                        id: pending.message_id.clone(),
                        rev,
                        message: Arc::new(SessionMessageEntry {
                            id: pending.message_id.clone(),
                            role: MessageRole::User,
                            parts: vec![MessagePart::Text {
                                id: "t0".into(),
                                text: pending.text.clone(),
                            }],
                            created_at: pending.sent_at_ms,
                            device_id: device_id.to_owned(),
                            status: Some(MessageStatus::Complete),
                            continuation_of: None,
                            duration_ms: None,
                        }),
                        echo: Some(LocalEcho {
                            state: pending.state,
                            sent_at_ms: pending.sent_at_ms,
                        }),
                        append: None,
                    })
                }
            };
            echoes.insert(pending.message_id.clone(), entry);
        }
        st.echoes = echoes;
        st.pending = next;
    }
    changed
}

/// Where a Cloud chat's machine is with the latest message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MachineWait {
    /// Up (or not a Cloud chat): nothing to show.
    Up,
    /// Being started or woken.
    Booting,
    /// Up, and installing a release before it answers.
    Updating,
    /// Its wake is taking far longer than normal (the edge kicks it meanwhile).
    Slow,
}

#[derive(Clone, Copy)]
struct LiveFlags {
    working: bool,
    working_since_ms: Option<i64>,
    /// The chat's Cloud machine isn't up (see [`refresh_setup_placeholder`]).
    #[allow(dead_code)]
    cloud_booting: bool,
    /// Its Cloud machine rebuilt its chat store then (a note until dismissed).
    restored_at_ms: Option<i64>,
}

/// While a Cloud chat's machine is being started or woken for the latest
/// message, that message gets the machine's first setup step right away —
/// "Starting a machine" (a new chat) or "Waking the machine" — as the
/// desktop shows it, and "Updating the machine" while it installs a release
/// before it answers. The entry has the id the machine's own setup entry will
/// have (`cloud_setup_entry_id`), so the real steps replace it in place; it
/// goes as soon as anything follows the message. Returns whether it changed.
fn refresh_setup_placeholder(st: &mut CoreState, machine: MachineWait) -> bool {
    // Decide first (reading the transcript), then build (minting a rev).
    let wanted = {
        let transcript = st.tracker.entries();
        let latest_user = st
            .pending
            .iter()
            .rev()
            .find_map(|p| st.echoes.get(&p.message_id))
            .or_else(|| transcript.iter().rev().find(|e| e.role() == MessageRole::User));
        latest_user.filter(|_| machine != MachineWait::Up).and_then(|message| {
            let setup_id = zeron_proto::cloud_setup_entry_id(&message.id);
            // Nothing after the message in the doc, and no setup entry yet.
            let answered = transcript.iter().any(|e| e.id == setup_id)
                || transcript
                    .iter()
                    .position(|e| e.id == message.id)
                    .is_some_and(|ix| ix + 1 < transcript.len());
            let waking = transcript.iter().any(|e| e.role() == MessageRole::Assistant);
            let name = if machine == MachineWait::Updating {
                "Updating the machine"
            } else if machine == MachineWait::Slow {
                "Waking the machine is taking longer than usual"
            } else if waking {
                "Waking the machine"
            } else {
                "Starting a machine"
            };
            (!answered).then(|| (message.id.clone(), setup_id, name, message.message.created_at))
        })
    };
    let next = wanted.map(|(message_id, setup_id, name, created_at)| {
        if let Some(current) = &st.setup_placeholder
            && current.id == setup_id
            && matches!(current.message.parts.first(), Some(MessagePart::Tool { call: zeron_proto::ToolCall::Unknown { name: n, .. }, .. }) if n == name)
        {
            return current.clone();
        }
        Arc::new(Entry {
            id: setup_id.clone(),
            rev: st.tracker.next_rev(),
            message: Arc::new(SessionMessageEntry {
                id: setup_id,
                role: MessageRole::Assistant,
                parts: vec![MessagePart::Tool {
                    id: zeron_proto::cloud_setup_part_id(&message_id, "machine"),
                    call: zeron_proto::ToolCall::Unknown { name: name.into(), input: None },
                    is_error: false,
                    resolved: false,
                    output: None,
                    diff: None,
                    output_ref: None,
                    output_bytes: None,
                    diff_ref: None,
                    diff_stats: None,
                    subagent_ref: None,
                    subagent_status: None,
                    subagent_tail: None,
                    preview_paths: Vec::new(),
                    exit_code: None,
                    output_truncated: false,
                    output_lines: None,
                    review: None,
                    chats: Vec::new(),
                    privacy_suppressed: false,
                    execution_key: None,
                }],
                created_at: created_at + 1,
                device_id: String::new(),
                status: Some(MessageStatus::Streaming),
                continuation_of: None,
                duration_ms: None,
            }),
            echo: None,
            append: None,
        })
    });
    let changed = next.as_ref().map(|e| (&e.id, e.rev)) != st.setup_placeholder.as_ref().map(|e| (&e.id, e.rev));
    st.setup_placeholder = next;
    changed
}

fn build_snapshot(
    chat_id: &str,
    st: &CoreState,
    change: Option<transcript::TranscriptChange>,
    live: LiveFlags,
    previous: &SessionSnapshot,
) -> SessionSnapshot {
    let transcript = st.tracker.entries();
    let mut entries: Vec<Arc<Entry>> = Vec::with_capacity(transcript.len() + st.pending.len());
    entries.extend(transcript.iter().cloned());
    let transcript_len = entries.len();
    for pending in &st.pending {
        if let Some(echo) = st.echoes.get(&pending.message_id) {
            entries.push(echo.clone());
        }
    }
    if let Some(placeholder) = &st.setup_placeholder {
        entries.push(placeholder.clone());
    }
    let index: HashMap<String, usize> = entries
        .iter()
        .enumerate()
        .map(|(i, e)| (e.id.clone(), i))
        .collect();
    let streaming = transcript.last().is_some_and(|e| e.is_streaming());
    let mut snapshot = SessionSnapshot {
        chat_id: chat_id.to_owned(),
        revision: st.transcript_revision,
        entries,
        transcript_len,
        streaming,
        working: live.working,
        working_since_ms: live.working_since_ms,
        pending: st.pending.clone(),
        context_usage: st.context_usage,
        hydrated: st.hydrated,
        restored_at_ms: live.restored_at_ms,
        delta: SnapshotDelta::default(),
        index: Arc::new(index),
    };
    snapshot.delta = match change {
        Some(change) if change.reset => SnapshotDelta {
            reset: true,
            changed: snapshot.entries.iter().map(|e| e.id.clone()).collect(),
            removed: Vec::new(),
        },
        _ => snapshot.changes_since(previous),
    };
    snapshot
}

/// Stops a [`SessionHandle::watch`] when dropped.
#[derive(Debug)]
pub struct SnapshotWatch {
    cancel: tokio_util::sync::CancellationToken,
}

impl Drop for SnapshotWatch {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

/// One open chat. Cheap to clone; all clones share the session.
#[derive(Clone)]
pub struct SessionHandle {
    pub(crate) core: Arc<SessionCore>,
}

impl std::fmt::Debug for SessionHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SessionHandle")
            .field("chat_id", &self.core.chat_id)
            .finish()
    }
}

impl SessionHandle {
    pub fn chat_id(&self) -> &str {
        &self.core.chat_id
    }

    /// This chat's subagents, whatever they run as: its transcript's spawns,
    /// then the chats it delegated to ([`crate::subagents::all_subagents`]).
    pub fn subagents(&self) -> Vec<crate::SubagentInfo> {
        let entries = self.snapshot().transcript_messages();
        match self.core.client() {
            Ok(client) => crate::subagents::all_subagents(&entries, &self.core.chat_id, &client.workspace.snapshot()),
            Err(_) => crate::subagents::subagents(&entries),
        }
    }

    /// The current transcript (O(1): an `Arc` clone).
    pub fn snapshot(&self) -> Arc<SessionSnapshot> {
        self.core.snapshot()
    }

    /// Stop showing that the chat's Cloud machine rebuilt its chat store
    /// ([`SessionSnapshot::restored_at_ms`]), for every chat on it, until it
    /// rebuilds again. Kept across launches.
    pub fn dismiss_restored_note(&self) {
        let Ok(client) = self.core.client() else { return };
        let device_id = client
            .workspace
            .snapshot()
            .session(&self.core.chat_id)
            .map(|row| row.device_id.clone());
        if let Some(device_id) = device_id {
            client.dismiss_cloud_store_restored(&device_id);
        }
    }

    /// Transcript subscription for Rust consumers (the layout engine). The
    /// watch coalesces: after `changed()`, diff with
    /// [`SessionSnapshot::changes_since`] against the last snapshot you
    /// processed rather than trusting `delta` alone.
    pub fn subscribe(&self) -> watch::Receiver<Arc<SessionSnapshot>> {
        self.core.subscribe()
    }

    /// Callback-style subscription: `f` gets the current snapshot at once,
    /// then every newer one (coalesced — diff with
    /// [`SessionSnapshot::changes_since`]). Runs on a client runtime thread;
    /// dropping the returned guard stops it.
    pub fn watch(&self, f: impl Fn(Arc<SessionSnapshot>) + Send + Sync + 'static) -> SnapshotWatch {
        let mut rx = self.subscribe();
        let cancel = tokio_util::sync::CancellationToken::new();
        let token = cancel.clone();
        crate::runtime::shared().spawn(async move {
            let first = rx.borrow_and_update().clone();
            f(first);
            loop {
                tokio::select! {
                    _ = token.cancelled() => return,
                    changed = rx.changed() => if changed.is_err() { return },
                }
                let next = rx.borrow_and_update().clone();
                f(next);
            }
        });
        SnapshotWatch { cancel }
    }

    pub fn composer(&self) -> Arc<ComposerState> {
        self.core.composer()
    }

    /// Tell the client whether a transcript view is on screen (marks seen on
    /// attach; prioritizes this room's sync in live mode).
    pub fn set_view_attached(&self, attached: bool) {
        let was = self.core.view_attached.swap(attached, Ordering::AcqRel);
        self.core.touch();
        if attached && !was {
            self.core.attached_at_ms.store(now_ms(), Ordering::Release);
        }
        if attached
            && !was
            && let Some(room) = self.core.room()
        {
            // On screen: verify the room is live now rather than trusting a
            // quiet socket (the 15-min quiet probe is far too slow for a
            // chat someone is looking at).
            room.kick();
        }
        if attached != was
            && let Ok(client) = self.core.client()
        {
            // On screen or not decides what the room may read while the host is away.
            self.core.refresh_relay(&client);
            self.core.recompute_composer(&client);
        }
        if attached && !was {
            self.mark_seen();
        }
    }

    pub fn mark_seen(&self) {
        if let Ok(client) = self.core.client() {
            client.mark_seen(&self.core.chat_id);
        }
    }

    /// Send a message: a new turn when idle; while the agent works, park it
    /// on the shared queue (or steer, per `busy`). Attachments ride
    /// `pending://` refs; their bytes are escorted to the host.
    pub fn send(&self, request: SendRequest) -> Result<SendOutcome> {
        let client = self.core.client()?;
        let chat = client
            .workspace
            .chat(&self.core.chat_id)
            .ok_or_else(|| ClientError::NotFound(self.core.chat_id.clone()))?;
        if request.text.trim().is_empty() && request.attachments.is_empty() {
            return Err(ClientError::InvalidArgument("empty message".into()));
        }
        let composer = self.composer();
        // A turn is running, or a Run of ours is about to start one on a
        // reachable host (don't double-start in that ~RTT window).
        let starting = composer
            .pending_sends
            .iter()
            .any(|p| p.kind == PendingKind::Run && p.state == SendState::Sending);
        let busy = composer.live.turn_running || starting;
        let caps = &composer.host.capabilities;
        if !request.attachments.is_empty()
            && !composer.host.capabilities.queued_attachments
            && !client.is_demo()
        {
            return Err(ClientError::Unsupported(
                "the host is too old for image attachments — update Zeron on it".into(),
            ));
        }
        // A Cloud machine may be asleep: the bytes go to the edge's store, and
        // the message waits until they're there.
        let via_store = !request.attachments.is_empty()
            && client.live().is_some()
            && zeron_proto::is_cloud_device(&chat.device_id, "")
            && composer.host.capabilities.attachment_store;
        let refs = client.stage_attachments(
            &self.core.chat_id,
            &chat.device_id,
            &request.attachments,
            via_store,
        )?;
        let prompt_text = request.text.trim_end().to_owned();
        let device_id = client.config.device_id.clone();

        // Steering is a Steer command, never a queue row: the host no longer
        // steers rows on its own, and the row's only other exit on mobile was
        // an interrupting Send now, which killed the live turn (and a Codex
        // app-server's subagents with it).
        let steer = busy
            && request.busy == BusyPolicy::Steer
            && caps.mid_turn_steering == Some(true)
            && refs.is_empty();
        let outcome = if !steer
            && busy
            && caps.message_queue
            && (refs.is_empty() || caps.queue_attachments)
        {
            let text = if refs.is_empty() || caps.clean_attachment_text {
                if prompt_text.is_empty() {
                    attachments::ATTACHMENT_ONLY_TEXT.to_owned()
                } else {
                    prompt_text.clone()
                }
            } else {
                attachments::with_attachments(&prompt_text, &refs)
            };
            let id = self.enqueue_inner(
                &device_id,
                &text,
                refs.clone(),
                request.busy == BusyPolicy::Queue,
            )?;
            SendOutcome::Queued { queue_id: id }
        } else {
            let content = attachments::with_attachments(&prompt_text, &refs);
            let message_id = crate::new_id();
            if busy {
                self.send_command(
                    &client,
                    &device_id,
                    SessionCommandPayload::Steer { injected: None,
                        prompt: content,
                        message_id: Some(message_id.clone()),
                    },
                    &refs,
                    via_store,
                )?;
                SendOutcome::Steered { message_id }
            } else {
                let config = chat.config.as_ref();
                let request = RunRequest {
                    prompt: content,
                    harness: config.map(|c| c.harness),
                    model: config.and_then(|c| c.model.clone()),
                    reasoning: config.and_then(|c| c.reasoning),
                    model_options: config.map(|c| c.model_options.clone()).unwrap_or_default(),
                    cwd: chat.cwd.clone().unwrap_or_else(|| "~".into()),
                    sandbox: config.map_or(SandboxLevel::WorkspaceWrite, |c| c.sandbox),
                    auto_approve: false,
                    access: config.map(|c| c.access).unwrap_or_default(),
                    plan: config.is_some_and(|c| c.plan),
                    code_mode: false,
                    zeron_mcp_only: false,
                    resume: None,
                    attachments: refs.clone(),
                    worktree: request.worktree.clone(),
                    mcp: None,
                    env: Default::default(),
                    extra_mcp: Vec::new(),
                    system_instructions: None,
                    disable_native_subagents: false,
                };
                self.send_command(
                    &client,
                    &device_id,
                    SessionCommandPayload::Run { injected: None,
                        request,
                        message_id: message_id.clone(),
                    },
                    &refs,
                    via_store,
                )?;
                SendOutcome::Started { message_id }
            }
        };
        if let SendOutcome::Started { message_id } | SendOutcome::Steered { message_id } = &outcome
        {
            let id = message_id.clone();
            self.core.update_state(|st| st.last_submitted = Some(id));
        }
        client.after_command(&self.core, !refs.is_empty());
        Ok(outcome)
    }

    /// Into the chat now, or into the outbox while its bytes go up (or while
    /// an earlier send of this chat is still there: nothing overtakes it).
    fn send_command(
        &self,
        client: &Arc<ClientInner>,
        device_id: &str,
        payload: SessionCommandPayload,
        refs: &[String],
        via_store: bool,
    ) -> Result<()> {
        if via_store || self.behind_held(client) {
            let id = crate::new_id();
            self.hold(client, &id, HeldBody::Command { payload }, refs)
        } else {
            self.core.queue_command(device_id, payload).map(|_| ())
        }
    }

    fn behind_held(&self, client: &Arc<ClientInner>) -> bool {
        client.live().is_some_and(|live| {
            live.store
                .has_active_held_send(&self.core.chat_id)
                .unwrap_or(false)
        })
    }

    fn hold(
        &self,
        client: &Arc<ClientInner>,
        id: &str,
        body: HeldBody,
        refs: &[String],
    ) -> Result<()> {
        let Some(live) = client.live() else {
            return Err(ClientError::Storage("signed out".into()));
        };
        let payload = HeldPayload {
            body,
            uploads: refs
                .iter()
                .filter_map(|r| attachments::parse_pending_ref(r))
                .map(|(upload_id, file_name)| HeldUpload {
                    upload_id: upload_id.to_owned(),
                    file_name: file_name.to_owned(),
                })
                // Only what's stashed for the store (a later send's refs may
                // be going over the peer link).
                .filter(|upload| {
                    live.escorts
                        .load(&upload.upload_id)
                        .is_some_and(|(meta, _)| meta.via_store)
                })
                .collect(),
            also_peer: false,
        };
        // Kept here until the message has run: a retry after it expired
        // uploads them again.
        let message_id = match &payload.body {
            HeldBody::Row { item } => Some(item.id.clone()),
            HeldBody::Command { .. } => payload.message_id().map(str::to_owned),
        };
        if let Some(message_id) = message_id {
            for upload in &payload.uploads {
                live.escorts.keep_for(&upload.upload_id, &message_id);
            }
            if !payload.uploads.is_empty() {
                lock(&self.core.state)
                    .kept
                    .entry(message_id)
                    .or_default()
                    .extend(payload.uploads.iter().map(|u| u.upload_id.clone()));
            }
        }
        live.store
            .hold_send(id, &self.core.chat_id, &payload, now_ms())
            .map_err(|err| ClientError::Storage(err.to_string()))?;
        self.core.reload_held();
        live.held.spawn(client, &self.core.chat_id);
        Ok(())
    }

    /// Remove a send still in this device's outbox, failed or uploading (a
    /// pending send with `removable`): it never goes out. `false` when it
    /// already went out, or isn't one of those.
    pub fn remove_send(&self, message_id: &str) -> Result<bool> {
        let client = self.core.client()?;
        let Some(live) = client.live() else {
            return Ok(false);
        };
        let held = live
            .store
            .held_sends_for(&self.core.chat_id)
            .map_err(|err| ClientError::Storage(err.to_string()))?;
        let Some(send) = held
            .iter()
            .find(|send| send.payload.message_id() == Some(message_id) || send.id == message_id)
        else {
            return Ok(false);
        };
        let removed = live.held.remove(&client, &send.id)?;
        self.core.reload_held();
        Ok(removed)
    }

    /// Stop the live turn.
    pub fn interrupt(&self) -> Result<()> {
        let client = self.core.client()?;
        self.core.queue_command(
            &client.config.device_id,
            SessionCommandPayload::Interrupt {},
        )?;
        client.after_command(&self.core, false);
        Ok(())
    }

    /// Answer the open question panel.
    pub fn respond_input(&self, request_id: &str, answers: Vec<UserInputAnswer>) -> Result<()> {
        let client = self.core.client()?;
        self.core.queue_command(
            &client.config.device_id,
            SessionCommandPayload::RespondInput {
                request_id: request_id.to_owned(),
                answers,
            },
        )?;
        client.after_command(&self.core, false);
        Ok(())
    }

    fn enqueue_inner(
        &self,
        device_id: &str,
        text: &str,
        attachments: Vec<String>,
        hold_for_turn_end: bool,
    ) -> Result<String> {
        let mut item = QueuedMessage::new(crate::new_id(), text, device_id);
        item.attachments = attachments;
        item.hold_for_turn_end = hold_for_turn_end;
        item.issued_at = now_ms();
        let id = item.id.clone();
        let client = self.core.client()?;
        let stored = client.live().is_some_and(|live| {
            item.attachments
                .iter()
                .filter_map(|r| attachments::parse_pending_ref(r))
                .any(|(upload_id, _)| {
                    live.escorts
                        .load(upload_id)
                        .is_some_and(|(meta, _)| meta.via_store)
                })
        });
        if stored || self.behind_held(&client) {
            let refs = item.attachments.clone();
            self.hold(&client, &id, HeldBody::Row { item }, &refs)?;
        } else {
            self.core.write(|doc| doc.push_queued(&item))?;
        }
        Ok(id)
    }

    /// Park a message on the shared queue directly.
    pub fn enqueue(
        &self,
        text: &str,
        attachments: Vec<String>,
        hold_for_turn_end: bool,
    ) -> Result<String> {
        let client = self.core.client()?;
        if text.trim().is_empty() {
            return Err(ClientError::InvalidArgument("empty message".into()));
        }
        let id = self.enqueue_inner(
            &client.config.device_id,
            text,
            attachments,
            hold_for_turn_end,
        )?;
        client.after_command(&self.core, false);
        Ok(id)
    }

    /// Move a queue row to `to` (clamped). Rows under a delivery gate or with
    /// an action in flight don't move.
    pub fn move_queued(&self, id: &str, to: usize) -> Result<bool> {
        {
            let st = lock(&self.core.state);
            let row = st.queue.iter().find(|q| q.id == id);
            if row.is_none_or(|r| r.delivery_gate.is_some())
                || st.queue_actions_pending.contains(id)
            {
                return Ok(false);
            }
        }
        let moved = self.core.write(|doc| doc.move_queued(id, to))?;
        if moved && let Ok(client) = self.core.client() {
            client.after_command(&self.core, false);
        }
        Ok(moved)
    }

    /// Nudge a row one slot up (`-1`) or down (`+1`).
    pub fn move_queued_by(&self, id: &str, delta: i32) -> Result<bool> {
        let (from, count) = {
            let st = lock(&self.core.state);
            (st.queue.iter().position(|q| q.id == id), st.queue.len())
        };
        let Some(from) = from else { return Ok(false) };
        let to = from as i64 + delta as i64;
        if to < 0 || to >= count as i64 {
            return Ok(false);
        }
        self.move_queued(id, to as usize)
    }

    async fn queue_rpc(
        &self,
        method: &'static str,
        params: serde_json::Value,
    ) -> Result<serde_json::Value> {
        let client = self.core.client()?;
        let host = self.composer().host.device_id.clone();
        if host.is_empty() {
            return Err(ClientError::HostUnavailable("no host".into()));
        }
        client.host_rpc(&host, method, params).await
    }

    pub async fn begin_queued_edit(&self, id: &str, instance_id: &str) -> QueueEditStart {
        let composer = self.composer();
        if !composer.host.capabilities.queue_edit_lease
            || !composer
                .queue
                .iter()
                .any(|q| q.id == id && !q.action_pending)
        {
            return QueueEditStart::Unavailable;
        }
        let Ok(client) = self.core.client() else {
            return QueueEditStart::Unavailable;
        };
        let reply = self
            .queue_rpc(
                zeron_rpc::methods::BEGIN_QUEUED_MESSAGE_EDIT,
                serde_json::json!({
                    "chatId": self.core.chat_id,
                    "id": id,
                    "editorDeviceId": client.config.device_id,
                    "editorInstanceId": instance_id,
                }),
            )
            .await;
        match reply {
            Ok(value) => match value.get("outcome").and_then(|o| o.as_str()) {
                Some("acquired") => {
                    let field = |k: &str| value.get(k).and_then(|v| v.as_str()).map(str::to_owned);
                    match (
                        field("leaseId"),
                        field("baseTextHash"),
                        value.get("expiresAtMs").and_then(|v| v.as_i64()),
                    ) {
                        (Some(lease_id), Some(base_text_hash), Some(expires_at_ms)) => {
                            QueueEditStart::Acquired(QueueEditLease {
                                row_id: id.to_owned(),
                                lease_id,
                                text: field("text").unwrap_or_default(),
                                base_text_hash,
                                expires_at_ms,
                            })
                        }
                        _ => QueueEditStart::Unavailable,
                    }
                }
                Some("locked") => QueueEditStart::Locked,
                _ => QueueEditStart::Missing,
            },
            Err(_) => QueueEditStart::Unavailable,
        }
    }

    pub async fn renew_queued_edit(&self, lease: &QueueEditLease) -> bool {
        self.queue_rpc(
            zeron_rpc::methods::RENEW_QUEUED_MESSAGE_EDIT,
            serde_json::json!({
                "chatId": self.core.chat_id,
                "id": lease.row_id,
                "leaseId": lease.lease_id,
            }),
        )
        .await
        .is_ok_and(|v| v.get("outcome").and_then(|o| o.as_str()) == Some("renewed"))
    }

    pub async fn finish_queued_edit(
        &self,
        lease: &QueueEditLease,
        action: QueueEditAction,
        text: Option<String>,
    ) -> QueueEditFinish {
        let mut params = serde_json::json!({
            "chatId": self.core.chat_id,
            "id": lease.row_id,
            "leaseId": lease.lease_id,
            "action": action.wire(),
            "expectedTextHash": lease.base_text_hash,
        });
        if let Some(text) = text {
            params["text"] = serde_json::Value::String(text);
        }
        match self
            .queue_rpc(zeron_rpc::methods::FINISH_QUEUED_MESSAGE_EDIT, params)
            .await
        {
            Ok(value) => match value.get("outcome").and_then(|o| o.as_str()) {
                Some("committed" | "cancelled" | "discarded" | "released") => {
                    QueueEditFinish::Finished
                }
                Some("conflict") => QueueEditFinish::Conflict,
                Some("missing") => QueueEditFinish::Missing,
                _ => QueueEditFinish::Lost,
            },
            Err(_) => QueueEditFinish::Unavailable,
        }
    }

    async fn queue_action(&self, id: &str, action: QueueAction) -> Result<bool> {
        let send_now = action != QueueAction::Remove;
        {
            let mut st = lock(&self.core.state);
            let Some(row) = st.queue.iter().find(|q| q.id == id) else {
                return Ok(false);
            };
            if st.queue_actions_pending.contains(id) || (send_now && row.delivery_gate.is_some()) {
                return Ok(false);
            }
            st.queue_actions_pending.insert(id.to_owned());
            st.queue_error = None;
        }
        if let Ok(client) = self.core.client() {
            self.core.recompute_composer(&client);
        }
        let method = match action {
            QueueAction::SendNow => zeron_rpc::methods::SEND_QUEUED_MESSAGE_NOW,
            QueueAction::Steer => zeron_rpc::methods::STEER_QUEUED_MESSAGE_NOW,
            QueueAction::Remove => zeron_rpc::methods::REMOVE_QUEUED_MESSAGE,
        };
        let result = self
            .queue_rpc(
                method,
                serde_json::json!({ "chatId": self.core.chat_id, "id": id }),
            )
            .await;
        let label = if send_now { "send now" } else { "remove" };
        let key = if send_now { "sent" } else { "removed" };
        let outcome = match result {
            Ok(value) if value.get(key).and_then(|v| v.as_bool()) == Some(true) => {
                if !send_now {
                    // Apply only a confirmed removal; sends leave it to sync.
                    let _ = self.core.write(|doc| doc.remove_queued(id));
                }
                Ok(true)
            }
            Ok(_) => Err(
                "The host did not confirm the action. The message may have already left the queue."
                    .to_owned(),
            ),
            Err(err) => Err(format!(
                "Couldn't complete {label}. Check the connection to the chat host and the queue before retrying. ({err})"
            )),
        };
        let id = id.to_owned();
        match outcome {
            Ok(done) => {
                self.core.update_state(|st| {
                    st.queue_actions_pending.remove(&id);
                });
                Ok(done)
            }
            Err(message) => {
                self.core.update_state(|st| {
                    st.queue_actions_pending.remove(&id);
                    st.queue_error = Some(message.clone());
                });
                Err(ClientError::HostUnavailable(message))
            }
        }
    }

    /// Deliver a queued row now (interrupting the live turn if needed).
    pub async fn send_queued_now(&self, id: &str) -> Result<bool> {
        self.queue_action(id, QueueAction::SendNow).await
    }

    /// Deliver a queued row without interrupting: steered into a live turn
    /// that reads mid-turn, else sent next at the turn boundary.
    pub async fn steer_queued_now(&self, id: &str) -> Result<bool> {
        self.queue_action(id, QueueAction::Steer).await
    }

    /// A row's primary action, as the desktop resolves it: text never
    /// interrupts the turn (steer / send next); only attachments, which need
    /// a fresh request, send now.
    pub async fn deliver_queued_now(&self, id: &str) -> Result<bool> {
        let has_attachments = lock(&self.core.state)
            .queue
            .iter()
            .any(|q| q.id == id && !q.attachments.is_empty());
        if has_attachments {
            self.send_queued_now(id).await
        } else {
            self.steer_queued_now(id).await
        }
    }

    /// Remove a queued row (applied locally only after the host acks).
    pub async fn remove_queued(&self, id: &str) -> Result<bool> {
        self.queue_action(id, QueueAction::Remove).await
    }

    pub fn clear_queue_error(&self) {
        self.core.update_state(|st| st.queue_error = None);
    }

    /// "Not delivered — tap to retry": restart grace clocks, re-issue dead
    /// attempts (fresh command id, same message id — the host dedupes the
    /// user entry by message id), kick the room, nudge the host.
    pub fn retry_delivery(&self) -> Result<()> {
        let client = self.core.client()?;
        let now = now_ms();
        let device_id = client.config.device_id.clone();
        if let Some(live) = client.live() {
            live.store
                .retry_held_sends(&self.core.chat_id, now)
                .map_err(|err| ClientError::Storage(err.to_string()))?;
            self.core.reload_held();
            live.held.kick();
            live.held.spawn(&client, &self.core.chat_id);
        }
        let (commands, pending_ids) = {
            let mut st = lock(&self.core.state);
            let ids: Vec<String> = st.pending.iter().map(|p| p.message_id.clone()).collect();
            for id in &ids {
                st.grace_started.insert(id.clone(), now);
            }
            (st.commands.clone(), ids)
        };
        let landed = |id: &str| !pending_ids.iter().any(|p| p == id);
        let mut latest_dead: HashMap<String, SessionCommandEntry> = HashMap::new();
        let mut live: HashSet<String> = HashSet::new();
        for command in &commands {
            if command.issued_by != device_id {
                continue;
            }
            let message_id = match &command.payload {
                SessionCommandPayload::Run { message_id, .. } => message_id.clone(),
                SessionCommandPayload::Steer {
                    message_id: Some(message_id),
                    ..
                } => message_id.clone(),
                _ => continue,
            };
            if landed(&message_id) {
                continue;
            }
            let expired = now >= command.effective_expiry();
            match command.status {
                SessionCommandStatus::Pending if !expired => {
                    live.insert(message_id);
                }
                SessionCommandStatus::Applied => {
                    live.insert(message_id);
                }
                SessionCommandStatus::Rejected
                | SessionCommandStatus::Expired
                | SessionCommandStatus::Pending => {
                    let newer = latest_dead
                        .get(&message_id)
                        .is_none_or(|existing| existing.issued_at < command.issued_at);
                    if newer {
                        latest_dead.insert(message_id, command.clone());
                    }
                }
                _ => {}
            }
        }
        for (message_id, attempt) in latest_dead {
            if live.contains(&message_id) {
                continue;
            }
            tracing::info!(chat = %self.core.chat_id, old = %attempt.id, "retry re-issues a dead send attempt");
            // Its files were kept here: they go up again first, since the
            // edge's copy may be gone by now.
            let uploads = command_uploads(&attempt.payload);
            let kept = !uploads.is_empty()
                && client
                    .live()
                    .is_some_and(|live| uploads.iter().all(|id| live.escorts.stored(id)));
            if kept {
                let refs: Vec<String> = match &attempt.payload {
                    SessionCommandPayload::Run { request, .. } => request.attachments.clone(),
                    SessionCommandPayload::Steer { prompt, .. } => {
                        attachments::parse_user_message(prompt)
                            .images
                            .into_iter()
                            .map(|image| image.path)
                            .collect()
                    }
                    _ => Vec::new(),
                };
                self.hold(
                    &client,
                    &crate::new_id(),
                    HeldBody::Command {
                        payload: attempt.payload.clone(),
                    },
                    &refs,
                )?;
            } else {
                self.core
                    .queue_command(&device_id, attempt.payload.clone())?;
            }
        }
        self.core.refresh();
        client.after_command(&self.core, true);
        client.kick_room(&self.core.chat_id);
        Ok(())
    }
}

#[cfg(test)]
mod setup_placeholder_tests {
    use super::*;

    fn state_with_pending_send() -> CoreState {
        let mut st = CoreState {
            tracker: Tracker::new(),
            queue: Vec::new(),
            commands: Vec::new(),
            held: Vec::new(),
            kept: HashMap::new(),
            context_usage: None,
            echoes: HashMap::new(),
            setup_placeholder: None,
            pending: Vec::new(),
            grace_started: HashMap::new(),
            queue_actions_pending: HashSet::new(),
            queue_error: None,
            last_submitted: None,
            transfer_progress: None,
            hydrated: true,
            transcript_revision: 0,
            composer_revision: 0,
        };
        let pending = PendingSend {
            message_id: "m1".into(),
            text: "read the readme".into(),
            visible_text: "read the readme".into(),
            images: Vec::new(),
            kind: PendingKind::Run,
            sent_at_ms: 1_000,
            state: crate::connectivity::SendState::Sending,
            removable: false,
        };
        st.echoes.insert(
            "m1".into(),
            Arc::new(Entry {
                id: "m1".into(),
                rev: 1,
                message: Arc::new(SessionMessageEntry {
                    id: "m1".into(),
                    role: MessageRole::User,
                    parts: vec![MessagePart::Text { id: "t0".into(), text: pending.text.clone() }],
                    created_at: 1_000,
                    device_id: "phone".into(),
                    status: Some(MessageStatus::Complete),
                    continuation_of: None,
                    duration_ms: None,
                }),
                echo: Some(LocalEcho { state: pending.state, sent_at_ms: 1_000 }),
                append: None,
            }),
        );
        st.pending.push(pending);
        st
    }

    #[test]
    fn a_new_cloud_chat_shows_its_machine_starting_until_the_machine_is_up() {
        let mut st = state_with_pending_send();
        assert!(refresh_setup_placeholder(&mut st, MachineWait::Booting));
        let placeholder = st.setup_placeholder.clone().expect("placeholder under the message");
        assert_eq!(placeholder.id, zeron_proto::cloud_setup_entry_id("m1"));
        assert!(placeholder.is_streaming());
        assert!(matches!(
            placeholder.message.parts.first(),
            Some(MessagePart::Tool { call: zeron_proto::ToolCall::Unknown { name, .. }, .. }) if name == "Starting a machine"
        ));
        // Unchanged: the same entry (row reuse), no change reported.
        assert!(!refresh_setup_placeholder(&mut st, MachineWait::Booting));
        assert!(Arc::ptr_eq(&placeholder, st.setup_placeholder.as_ref().unwrap()));
        // The machine is up: the placeholder goes (its own entry takes over).
        assert!(refresh_setup_placeholder(&mut st, MachineWait::Up));
        assert!(st.setup_placeholder.is_none());
    }

    #[test]
    fn a_chat_on_a_machine_that_is_up_shows_no_placeholder() {
        let mut st = state_with_pending_send();
        assert!(!refresh_setup_placeholder(&mut st, MachineWait::Up));
        assert!(st.setup_placeholder.is_none());
    }

    fn step_name(st: &CoreState) -> Option<String> {
        match st.setup_placeholder.as_ref()?.message.parts.first() {
            Some(MessagePart::Tool { call: zeron_proto::ToolCall::Unknown { name, .. }, .. }) => {
                Some(name.clone())
            }
            _ => None,
        }
    }

    #[test]
    fn a_woken_machine_that_updates_before_it_answers_says_so() {
        let mut st = state_with_pending_send();
        assert!(refresh_setup_placeholder(&mut st, MachineWait::Booting));
        assert_eq!(step_name(&st).as_deref(), Some("Starting a machine"));
        // Its heartbeat is back, and it installs a release: the same step,
        // saying what it waits on now.
        assert!(refresh_setup_placeholder(&mut st, MachineWait::Updating));
        assert_eq!(st.setup_placeholder.as_ref().unwrap().id, zeron_proto::cloud_setup_entry_id("m1"));
        assert_eq!(step_name(&st).as_deref(), Some("Updating the machine"));
        assert!(!refresh_setup_placeholder(&mut st, MachineWait::Updating));
        // Done: the machine's own steps take over.
        assert!(refresh_setup_placeholder(&mut st, MachineWait::Up));
        assert!(st.setup_placeholder.is_none());
    }

    #[test]
    fn a_wake_taking_longer_than_usual_says_so() {
        let mut st = state_with_pending_send();
        assert!(refresh_setup_placeholder(&mut st, MachineWait::Slow));
        assert_eq!(
            step_name(&st).as_deref(),
            Some("Waking the machine is taking longer than usual")
        );
        assert!(refresh_setup_placeholder(&mut st, MachineWait::Up));
        assert!(st.setup_placeholder.is_none());
    }

    #[test]
    fn a_send_its_machine_updates_for_is_not_failed_for_its_age() {
        let mut st = state_with_pending_send();
        st.pending.clear();
        st.echoes.clear();
        st.commands = vec![zeron_doc::SessionCommandEntry {
            id: "cmd1".into(),
            payload: SessionCommandPayload::Steer { injected: None,
                prompt: "read the readme".into(),
                message_id: Some("m1".into()),
            },
            issued_by: "phone".into(),
            issued_at: 1_000,
            based_on: None,
            expires_at: None,
            status: SessionCommandStatus::Pending,
            resolution: None,
        }];
        let late = 1_000 + crate::connectivity::UNDELIVERED_GRACE_MS + 1;
        derive_pending(&mut st, "phone", false, false, late);
        assert_eq!(st.pending[0].state, SendState::Failed, "late, nothing holds it");
        derive_pending(&mut st, "phone", false, true, late);
        assert_eq!(st.pending[0].state, SendState::Sending, "its machine updates first");
        // A send that was refused failed, update or not.
        st.commands[0].status = SessionCommandStatus::Rejected;
        derive_pending(&mut st, "phone", false, true, late);
        assert_eq!(st.pending[0].state, SendState::Failed);
    }
}
