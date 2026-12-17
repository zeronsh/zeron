//! Orchestrators: long-lived manager chats with crews of threads, the board
//! their work lives on, the asks that need the person, and the Brain dump
//! that routes what the person says (docs/design/orchestrators.md).
//!
//! The rows are synced registry kinds (`zeron_doc::registry::orchestration`);
//! [`Orchestration`] is this engine's handle on them: what each chat is
//! ([`ChatRole`]), the coalesced state watch, the comms feed, and the few
//! writes other parts of the engine make. The `Orchestrate` ops live in
//! [`ops`], the Brain dump's routing in [`brain`], scheduled wakes in
//! [`wake`], machine load in [`loads`], crew reports in [`report`], how far
//! each chat's work has got in [`progress`].
//!
//! All of it is gated on one switch, the Orchestrators plugin
//! ([`switch::OrchestrationSwitch`]): its loops run only while it's on (a
//! run of them, cancelled as a whole when it goes off), its RPCs are refused
//! while it's off, and nothing else in the engine treats a chat as an
//! orchestrator's, a crew thread or the Brain dump. Its rows stay as they
//! are either way.

use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::time::Duration;

use chrono::Utc;
use tokio::sync::watch;
use zeron_proto::orchestration::{
    CrewMember, LinkKind, OrchestrationState, Orchestrator, OrchestratorKind, Priority, ReportHead,
    WorkItem, WorkItemPatch, WorkState,
};

use crate::workspace_host::WorkspaceHost;

pub(crate) mod ask_images;
pub(crate) mod brain;
pub(crate) mod crew_archive;
pub(crate) mod flow;
pub(crate) mod incoming;
pub mod comms;
pub(crate) mod loads;
pub(crate) mod ops;
pub(crate) mod one_shots;
pub(crate) mod queue;
pub(crate) mod progress;
pub mod report;
pub(crate) mod board;
pub(crate) mod board_cards;
pub(crate) mod board_checks;
pub(crate) mod derive;
pub(crate) mod placement;
pub(crate) mod scope;
pub(crate) mod scratchpad;
pub(crate) mod stale_dumps;
pub mod switch;
pub(crate) mod turn_asks;
pub(crate) mod watchers;
pub(crate) mod wake;

#[cfg(test)]
mod tests;

/// `core` with Orchestrators turned on: what orchestration's tests run on.
#[cfg(test)]
pub(crate) async fn on(core: crate::EngineCore) -> crate::EngineCore {
    core.set_orchestrators(true).await;
    core
}
#[cfg(test)]
mod flow_tests;
#[cfg(test)]
mod switch_tests;

pub use comms::CommBus;
pub use switch::OrchestrationSwitch;

/// The most often [`Orchestration::subscribe`] publishes (4/s).
pub const PUBLISH_EVERY: Duration = Duration::from_millis(250);

/// How long a change waits for the ones right behind it before a watcher on
/// changes hears it: a burst (a turn ending writes its card, crew row and
/// report together) goes as one frame.
pub const COLLECT: Duration = Duration::from_millis(50);
/// The least time between two frames to one watcher on changes: a change
/// still arrives within about this, however busy it gets.
pub const FRAME_SPACING: Duration = Duration::from_millis(100);
/// How often a watcher on changes is sent the whole state again, whatever
/// changed (a reader that lost track is set right).
pub const SNAPSHOT_EVERY: Duration = Duration::from_secs(10 * 60);

/// `rows` as change frames (`first`, when given, the state the first one
/// shows): a snapshot first and every `snapshot_every`,
/// else a delta of what changed, each change waiting `collect` for those
/// right behind it and frames at least `spacing` apart.
pub(crate) fn frames_stream(
    rows: watch::Receiver<OrchestrationState>,
    first: Option<OrchestrationState>,
    collect: Duration,
    spacing: Duration,
    snapshot_every: Duration,
) -> futures::stream::BoxStream<'static, serde_json::Value> {
    use futures::StreamExt;
    use tokio::time::Instant;
    use zeron_proto::orchestration::frames::Framer;
    struct Watcher {
        rows: watch::Receiver<OrchestrationState>,
        first: Option<OrchestrationState>,
        framer: Framer,
        sent: Option<Instant>,
        snapshot_at: Instant,
    }
    let start = Watcher { rows, first, framer: Framer::new(), sent: None, snapshot_at: Instant::now() };
    futures::stream::unfold(start, move |mut w| async move {
        loop {
            let mut whole = w.sent.is_none();
            if !whole {
                tokio::select! {
                    changed = w.rows.changed() => changed.ok()?,
                    _ = tokio::time::sleep_until(w.snapshot_at + snapshot_every) => whole = true,
                }
                if !whole {
                    tokio::time::sleep(collect).await;
                    if let Some(sent) = w.sent {
                        tokio::time::sleep_until(sent + spacing).await;
                    }
                }
            }
            let frame = if let Some(first) = w.first.take() {
                Some(w.framer.snapshot(&first))
            } else {
                let state = w.rows.borrow_and_update();
                if whole { Some(w.framer.snapshot(&state)) } else { w.framer.frame(&state) }
            };
            let Some(frame) = frame else { continue };
            let now = Instant::now();
            w.sent = Some(now);
            if whole {
                w.snapshot_at = now;
            }
            let value = serde_json::to_value(&frame).ok()?;
            return Some((value, w));
        }
    })
    .boxed()
}

/// What a chat is to orchestration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChatRole {
    Plain,
    /// The chat is a standard orchestrator (same id).
    Orchestrator {
        id: String,
    },
    /// The chat is a Brain dump (same id).
    BrainDump {
        id: String,
    },
    /// A thread in an orchestrator's crew (not released).
    Crew {
        orchestrator_id: String,
        item_id: Option<String>,
    },
}

impl ChatRole {
    /// The orchestrator this chat belongs to or is.
    pub fn orchestrator_id(&self) -> Option<&str> {
        match self {
            ChatRole::Plain => None,
            ChatRole::Orchestrator { id } | ChatRole::BrainDump { id } => Some(id),
            ChatRole::Crew {
                orchestrator_id, ..
            } => Some(orchestrator_id),
        }
    }
}

/// This engine's orchestration: cheap to clone, one per engine (the
/// runtime's `EngineCore` owns it; every `EngineRpc` shares it).
#[derive(Clone)]
pub struct Orchestration {
    inner: Arc<Inner>,
}

struct Inner {
    workspace: WorkspaceHost,
    comms: CommBus,
    /// The coalesced state (≤ 4/s, while on).
    state_tx: watch::Sender<OrchestrationState>,
    /// The newest RPC service: what scheduled wakes send through.
    rpc: Mutex<Weak<crate::rpc::EngineRpc>>,
    /// Whether Orchestrators is on.
    switch: OrchestrationSwitch,
    /// The switch is being followed (from the first RPC service on).
    following: std::sync::atomic::AtomicBool,
    /// Set once [`Orchestration::shutdown`] begins; blocks new runs.
    shutdown: std::sync::atomic::AtomicBool,
    /// Cancels the switch follower task spawned by [`Orchestration::attach_rpc`].
    follower_cancel: tokio_util::sync::CancellationToken,
    /// Switch follower task handle, joined during [`Orchestration::shutdown`].
    follower: Mutex<Option<tokio::task::JoinHandle<()>>>,
    /// The loops' run while on: cancelled as a whole when it goes off.
    run: Mutex<Option<tokio_util::sync::CancellationToken>>,
    /// Join handles of tasks spawned by the active run, joined on shutdown.
    run_handles: Mutex<Vec<tokio::task::JoinHandle<()>>>,
    /// Join handles of switch-off held-queue cleanup tasks, joined on shutdown.
    cleanup_handles: Mutex<Vec<tokio::task::JoinHandle<()>>>,
    /// Monotonic generation serialized with `state_tx` writes so a retired
    /// coalescer can never overwrite the replacement run's snapshot, and
    /// detached disable cleanup can tell when a newer transition superseded it.
    publish_gen: Arc<Mutex<u64>>,
    /// How many of the run's tasks are alive.
    tasks: Arc<std::sync::atomic::AtomicUsize>,
    /// The start-up pass ran (at the engine's start-up resume, or on the
    /// first turn on after it).
    started_up: std::sync::atomic::AtomicBool,
    /// Progress of the chats this engine hosts.
    progress: progress::ProgressBook,
    /// `createOrchestrator`'s request ids and what each made: a request
    /// sent twice (a double submit, a retry) gets the first one's id back.
    created: Mutex<CreatedBy>,
    /// The cards to work out a moment after a change (board.rs).
    board: board::Board,
    /// Held while this device's Brain dump is looked for and made
    /// (brain.rs `ensure_brain_dump`), so a window's watch and a dump at
    /// once make one, not two.
    brain_dump: Mutex<()>,
    /// Serializes workflow `startFlow` / `stopFlow` with step transitions and
    /// their thread/ask side effects so a stopped run can never launch a
    /// previously claimed step after `stopFlow` commits.
    flow_gate: Mutex<()>,
}

/// The newest request ids, oldest dropped past [`CREATED_KEPT`].
#[derive(Default)]
pub(crate) struct CreatedBy {
    ids: std::collections::HashMap<String, String>,
    order: std::collections::VecDeque<String>,
}

const CREATED_KEPT: usize = 256;

impl CreatedBy {
    pub(crate) fn get(&self, request: &str) -> Option<String> {
        self.ids.get(request).cloned()
    }

    pub(crate) fn put(&mut self, request: String, id: String) {
        if self.ids.insert(request.clone(), id).is_none() {
            self.order.push_back(request);
            while self.order.len() > CREATED_KEPT {
                if let Some(old) = self.order.pop_front() {
                    self.ids.remove(&old);
                }
            }
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Orchestration {
    /// Orchestration that's off and stays off (a bare assembly).
    pub fn new(workspace: WorkspaceHost) -> Self {
        Self::with_switch(workspace, OrchestrationSwitch::default())
    }

    /// Orchestration following `switch`. Nothing runs until an RPC service
    /// is attached ([`Self::attach_rpc`]) with the switch on.
    pub fn with_switch(workspace: WorkspaceHost, switch: OrchestrationSwitch) -> Self {
        let (state_tx, _) = watch::channel(workspace.orchestration_state());
        Self {
            inner: Arc::new(Inner {
                workspace,
                comms: CommBus::new(),
                state_tx,
                rpc: Mutex::new(Weak::new()),
                switch,
                following: std::sync::atomic::AtomicBool::new(false),
                shutdown: std::sync::atomic::AtomicBool::new(false),
                follower_cancel: tokio_util::sync::CancellationToken::new(),
                follower: Mutex::new(None),
                run: Mutex::new(None),
                run_handles: Mutex::new(Vec::new()),
                cleanup_handles: Mutex::new(Vec::new()),
                publish_gen: Arc::new(Mutex::new(0)),
                tasks: Arc::default(),
                started_up: std::sync::atomic::AtomicBool::new(false),
                progress: progress::ProgressBook::default(),
                created: Mutex::new(CreatedBy::default()),
                board: board::Board::default(),
                brain_dump: Mutex::new(()),
                flow_gate: Mutex::new(()),
            }),
        }
    }

    /// Whether Orchestrators is on.
    pub fn is_on(&self) -> bool {
        self.inner.switch.is_on()
    }

    pub fn switch(&self) -> &OrchestrationSwitch {
        &self.inner.switch
    }

    /// How many of orchestration's tasks are running (none while it's off).
    pub fn running_tasks(&self) -> usize {
        self.inner.tasks.load(std::sync::atomic::Ordering::Acquire)
    }

    /// Whether [`Self::shutdown`] has begun.
    pub(crate) fn is_shutting_down(&self) -> bool {
        self.inner.shutdown.load(std::sync::atomic::Ordering::Acquire)
    }

    /// Spawn a tracked cleanup / queue-release task joined by [`Self::shutdown`]
    /// before session teardown. Returns `false` without spawning once shutdown
    /// has begun.
    pub(crate) fn spawn_cleanup<F>(&self, task: F) -> bool
    where
        F: std::future::Future<Output = ()> + Send + 'static,
    {
        let mut cleanups = lock(&self.inner.cleanup_handles);
        if self.inner.shutdown.load(std::sync::atomic::Ordering::Acquire) {
            return false;
        }
        cleanups.retain(|h| !h.is_finished());
        cleanups.push(tokio::spawn(task));
        true
    }

    /// Run `task` as one of orchestration's, ended when it goes off. Not
    /// started at all while it's off (`false`).
    pub(crate) fn spawn<F>(&self, task: F) -> bool
    where
        F: std::future::Future<Output = ()> + Send + 'static,
    {
        let token = {
            let run = lock(&self.inner.run);
            if self.inner.shutdown.load(std::sync::atomic::Ordering::Acquire) {
                return false;
            }
            let Some(token) = run.clone() else { return false };
            token
        };
        struct Alive(Arc<std::sync::atomic::AtomicUsize>);
        impl Drop for Alive {
            fn drop(&mut self) {
                self.0.fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
            }
        }
        self.inner.tasks.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        let alive = Alive(self.inner.tasks.clone());
        let handle = tokio::spawn(async move {
            let _alive = alive;
            tokio::select! {
                _ = token.cancelled() => {}
                _ = task => {}
            }
        });
        let mut handles = lock(&self.inner.run_handles);
        handles.retain(|h| !h.is_finished());
        handles.push(handle);
        true
    }

    /// Stop the switch follower, cancel the active run without releasing paused
    /// queues, and wait for every orchestration task — including any in-flight
    /// switch-off queue cleanup — to finish before the engine tears down
    /// sessions and workspace storage.
    pub(crate) async fn shutdown(&self) {
        // Close cleanup registration and unconditionally advance `publish_gen`
        // so any already-spawned disable cleanup immediately sees shutdown +
        // superseded generation and no new cleanup task can register.
        let initial_cleanups = {
            let mut cleanups = lock(&self.inner.cleanup_handles);
            self.inner.shutdown.store(true, std::sync::atomic::Ordering::Release);
            *lock(&self.inner.publish_gen) += 1;
            std::mem::take(&mut *cleanups)
        };
        self.inner.follower_cancel.cancel();
        let follower = lock(&self.inner.follower).take();
        if let Some(handle) = follower {
            let _ = handle.await;
        }
        self.stop_run(false, None);
        loop {
            let handles = std::mem::take(&mut *lock(&self.inner.run_handles));
            if handles.is_empty() {
                break;
            }
            for handle in handles {
                let _ = handle.await;
            }
        }
        for handle in initial_cleanups {
            let _ = handle.await;
        }
        loop {
            let cleanups = std::mem::take(&mut *lock(&self.inner.cleanup_handles));
            if cleanups.is_empty() {
                break;
            }
            for handle in cleanups {
                let _ = handle.await;
            }
        }
        *lock(&self.inner.rpc) = Weak::new();
    }

    /// `stream` until Orchestrators goes off (a window watching it then
    /// sees it end; nothing more is sent). Empty while it's off, and also
    /// closes if a quick `on -> off -> on` flip bumped `disable_gen` before
    /// the waiter was polled.
    pub(crate) fn until_off<T: Send + 'static>(
        &self,
        stream: futures::stream::BoxStream<'static, T>,
    ) -> futures::stream::BoxStream<'static, T> {
        use futures::StreamExt;
        if let Some(mut state) = self.inner.switch.watch_state() {
            let (on, open_epoch) = *state.borrow();
            let off = async move {
                if !on {
                    return;
                }
                let _ = state.wait_for(|&(on, epoch)| !on || epoch != open_epoch).await;
            };
            return stream.take_until(off).boxed();
        }
        let mut on = self.inner.switch.watch();
        let off = async move {
            let _ = on.wait_for(|on| !*on).await;
        };
        stream.take_until(off).boxed()
    }

    fn current_run_gen(&self) -> u64 {
        *lock(&self.inner.publish_gen)
    }

    /// The switch went on: the coalescer and every loop of
    /// [`Self::attach_rpc`]'s list, as one run.
    fn start_run(&self) {
        {
            let mut run = lock(&self.inner.run);
            if self.inner.shutdown.load(std::sync::atomic::Ordering::Acquire) || run.is_some() {
                return;
            }
            *run = Some(tokio_util::sync::CancellationToken::new());
        }
        tracing::info!("orchestration: on");
        // Advance `publish_gen`, subscribe to rows, and seed `state_tx` under
        // `publish_gen` so no retired coalescer can overwrite the fresh seed
        // and no write committed between subscribe and first poll is missed.
        let (rows, my_gen) = {
            let mut gen_guard = lock(&self.inner.publish_gen);
            *gen_guard += 1;
            let my_gen = *gen_guard;
            let rows = self.inner.workspace.watch_orchestration_rows();
            self.inner.state_tx.send_replace(self.inner.workspace.orchestration_state());
            (rows, my_gen)
        };
        let ws = self.inner.workspace.clone();
        self.spawn(coalesce(
            rows,
            self.inner.state_tx.clone(),
            self.inner.publish_gen.clone(),
            my_gen,
            move || ws.orchestration_state(),
        ));
        wake::start(self.clone());
        watchers::start(self.clone());
        progress::start(self.clone());
        queue::start(self.clone());
        board::start(self.clone());
        start_stats(self.clone());
        if let Some(rpc) = self.rpc() {
            rpc.hold_paused_queues();
        }
        self.set_capabilities(true);
    }

    /// The switch went off (or rotated across a quick `on -> off -> on`):
    /// cancel any active run and retire its coalescer. When `release_held` is
    /// true (the switch is actually off), supersede any earlier cleanup and
    /// schedule queue release for the latest disable epoch EVEN if there is no
    /// active run token (e.g. a coalesced `off1 -> on -> off2` transition),
    /// checking the epoch and shutdown state at send admission.
    fn stop_run(&self, release_held: bool, disabled_epoch: Option<u64>) {
        let cancelled = if let Some(token) = lock(&self.inner.run).take() {
            token.cancel();
            true
        } else {
            false
        };
        if !cancelled && !release_held {
            return;
        }
        let stopped_gen = {
            let mut gen_guard = lock(&self.inner.publish_gen);
            *gen_guard += 1;
            *gen_guard
        };
        if cancelled {
            tracing::info!("orchestration: off");
        }
        if !release_held {
            return;
        }
        self.set_capabilities(false);
        if let Some(rpc) = self.rpc() {
            let threads: Vec<String> = self.scan(|state| {
                state.items.iter().filter(|i| !i.removed && i.paused()).flat_map(|i| i.threads.iter().cloned()).collect()
            });
            if !threads.is_empty() {
                let orch = self.clone();
                self.spawn_cleanup(async move {
                    for t in threads {
                        let allow = {
                            let orch = orch.clone();
                            move || {
                                if orch.inner.shutdown.load(std::sync::atomic::Ordering::Acquire) {
                                    return false;
                                }
                                let (on, current_epoch) = orch.switch().state();
                                if on {
                                    return false;
                                }
                                if let Some(expected) = disabled_epoch
                                    && current_epoch != expected
                                {
                                    return false;
                                }
                                orch.current_run_gen() == stopped_gen
                            }
                        };
                        // (Its hold only: never a turn the person runs.)
                        if let Err(error) = rpc.doc_host_ref().unhold_queue_for_hold_gen(&t, None, allow).await {
                            tracing::warn!(%error, thread = %t, "orchestration off: held messages weren't released");
                        }
                    }
                });
            }
        }
    }

    /// Advertise (or take off) the device capabilities that route
    /// orchestration work here, on this device's row.
    fn set_capabilities(&self, on: bool) {
        if let Err(error) = self.inner.workspace.set_orchestration_capabilities(on) {
            tracing::warn!(%error, on, "orchestration: device capabilities weren't updated");
        }
    }

    /// Whether the start-up pass is still owed (taken once).
    pub(crate) fn take_start_up(&self) -> bool {
        !self.inner.started_up.swap(true, std::sync::atomic::Ordering::AcqRel)
    }

    pub fn workspace(&self) -> &WorkspaceHost {
        &self.inner.workspace
    }

    pub fn device_id(&self) -> &str {
        self.inner.workspace.device_id()
    }

    /// The board's touched cards and timers (board.rs).
    pub(crate) fn board(&self) -> &board::Board {
        &self.inner.board
    }

    /// Serialize workflow `startFlow` / `stopFlow` with step transitions.
    pub(crate) fn lock_flow(&self) -> std::sync::MutexGuard<'_, ()> {
        lock(&self.inner.flow_gate)
    }

    /// Everything, read now.
    pub fn state(&self) -> OrchestrationState {
        self.inner.workspace.orchestration_state()
    }

    /// `f` of the rows without waiting on the registry lock or copying them
    /// ([`WorkspaceHost::scan_orchestration`]): for the timers' scans, whose
    /// writes read their rows again under the lock. `f` must be quick.
    pub(crate) fn scan<R>(&self, f: impl FnOnce(&OrchestrationState) -> R) -> R {
        self.inner.workspace.scan_orchestration(f)
    }

    /// Everything, now and on every change, at most [`PUBLISH_EVERY`].
    pub fn subscribe(&self) -> watch::Receiver<OrchestrationState> {
        self.inner.state_tx.subscribe()
    }

    /// `WatchOrchestration`: the state as it is now (a write just made is
    /// in it), then every change, at most [`PUBLISH_EVERY`].
    pub(crate) fn stream(&self) -> futures::stream::BoxStream<'static, serde_json::Value> {
        use futures::StreamExt;
        let mut rx = self.subscribe();
        rx.mark_unchanged();
        let first = serde_json::to_value(self.state()).ok();
        futures::stream::iter(first)
            .chain(futures::stream::unfold(rx, |mut rx| async move {
                rx.changed().await.ok()?;
                let perf_t = std::time::Instant::now();
                let value = serde_json::to_value(&*rx.borrow_and_update()).ok()?;
                tracing::debug!(target: "perf", what = "orch_push", bytes = value.to_string().len() as u64, us = perf_t.elapsed().as_micros() as u64);
                Some((value, rx))
            }))
            .boxed()
    }

    /// `WatchOrchestration {changes: true}`: the state as it is now, then
    /// only what changed, coalesced ([`COLLECT`], [`FRAME_SPACING`]), and
    /// the whole state again every [`SNAPSHOT_EVERY`]
    /// (`zeron_proto::orchestration::frames`).
    pub(crate) fn changes_stream(&self) -> futures::stream::BoxStream<'static, serde_json::Value> {
        // (The first frame is read now, so a write just made is in it.)
        let mut rows = self.inner.workspace.watch_orchestration_rows();
        rows.mark_unchanged();
        frames_stream(rows, Some(self.state()), COLLECT, FRAME_SPACING, SNAPSHOT_EVERY)
    }

    /// How far the chats hosted here have got.
    pub(crate) fn progress(&self) -> &progress::ProgressBook {
        &self.inner.progress
    }

    /// Turn the automatic progress notes on or off (on unless
    /// `ZERON_PROGRESS_NOTES=0`). On-demand notes and the deterministic
    /// fields stay on.
    pub fn set_auto_progress_notes(&self, on: bool) {
        self.inner.progress.set_auto_notes(on);
    }

    pub fn comms(&self) -> &CommBus {
        &self.inner.comms
    }

    /// What `chat_id` is: an orchestrator or Brain dump (its row has the
    /// chat's id), a thread in a crew (not released), or plain. From the
    /// rows alone, never from an id's shape: a role is a privilege.
    /// Resolve `chat_id`'s live orchestration role inside an already-open
    /// registry transaction.
    pub(crate) fn role_in_doc(doc: &zeron_doc::RegistryDoc, chat_id: &str) -> ChatRole {
        if let Some(o) = doc.orchestrator(chat_id) {
            return match o.kind {
                OrchestratorKind::BrainDump => ChatRole::BrainDump { id: o.id },
                _ => ChatRole::Orchestrator { id: o.id },
            };
        }
        match doc.crew_member(chat_id) {
            Some(member) if !member.released => ChatRole::Crew {
                orchestrator_id: member.orchestrator_id,
                item_id: member.item_id,
            },
            _ => ChatRole::Plain,
        }
    }

    pub fn role_of(&self, chat_id: &str) -> ChatRole {
        self.inner
            .workspace
            .read_orchestration_with(|doc| Self::role_in_doc(doc, chat_id))
    }

    /// A thread's crew row, unless it was released.
    pub fn crew_of(&self, chat_id: &str) -> Option<CrewMember> {
        self.inner
            .workspace
            .read_orchestration_with(|doc| doc.crew_member(chat_id))
            .filter(|m| !m.released)
    }

    /// What `createOrchestrator` made for each request id (held while one
    /// is created, so a second with the same id waits for the first's).
    pub(crate) fn created(&self) -> std::sync::MutexGuard<'_, CreatedBy> {
        lock(&self.inner.created)
    }

    /// Held while this device's Brain dump is looked for and made.
    pub(crate) fn brain_dump_lock(&self) -> std::sync::MutexGuard<'_, ()> {
        lock(&self.inner.brain_dump)
    }

    pub fn orchestrator(&self, id: &str) -> Option<Orchestrator> {
        self.inner
            .workspace
            .read_orchestration_with(|doc| doc.orchestrator(id))
    }

    /// A card on the board (`None` once it was taken off).
    pub fn item(&self, id: &str) -> Option<WorkItem> {
        self.inner
            .workspace
            .read_orchestration_with(|doc| doc.work_item(id))
            .filter(|i| !i.removed)
    }

    /// Record a crew thread's newest report on its crew row. `false` when
    /// the chat isn't in a crew.
    pub fn set_last_report(&self, chat_id: &str, head: ReportHead) -> bool {
        self.inner.workspace.write_orchestration(|doc| {
            let Some(mut member) = doc.crew_member(chat_id) else {
                return false;
            };
            member.last_report = Some(head);
            doc.upsert_crew_member(&member);
            true
        })
    }

    /// Create (`id: None`) or patch a work item. The item's id, or why not.
    pub fn patch_item(&self, patch: WorkItemPatch) -> Result<String, String> {
        self.inner
            .workspace
            .write_orchestration(|doc| apply_item_patch(doc, patch))
    }

    /// The newest RPC service: what scheduled wakes and other engine-side
    /// sends go through. Called by `EngineCore::rpc_service`; from the first
    /// one on, the switch is followed: on starts orchestration's loops
    /// (scheduled wakes; the watchers of asks, chases, sweeps, crew
    /// auto-archive and route answers; progress; the queue; the board and
    /// its stall wakes; stats), off cancels them.
    pub(crate) fn attach_rpc(&self, rpc: &Arc<crate::rpc::EngineRpc>) {
        if self.inner.shutdown.load(std::sync::atomic::Ordering::Acquire) {
            return;
        }
        *lock(&self.inner.rpc) = Arc::downgrade(rpc);
        if self.inner.following.swap(true, std::sync::atomic::Ordering::AcqRel) {
            return;
        }
        let orch = Arc::downgrade(&self.inner);
        let cancel = self.inner.follower_cancel.clone();
        if let Some(mut state) = self.inner.switch.watch_state() {
            let (initial_on, mut last_epoch) = *state.borrow_and_update();
            // (Settled now, so an engine starting with it on is running when
            // this returns.)
            if initial_on {
                self.start_run();
            } else {
                self.set_capabilities(false);
            }
            let handle = tokio::spawn(async move {
                loop {
                    tokio::select! {
                        _ = cancel.cancelled() => break,
                        res = state.changed() => {
                            if res.is_err() {
                                break;
                            }
                        }
                    }
                    let Some(inner) = orch.upgrade() else { break };
                    let orch = Orchestration { inner };
                    if orch.inner.shutdown.load(std::sync::atomic::Ordering::Acquire) {
                        break;
                    }
                    let (on, epoch) = *state.borrow_and_update();
                    if on {
                        if epoch != last_epoch {
                            last_epoch = epoch;
                            // Quick `on -> off -> on`: retire the previous run
                            // without releasing held queues for cards still paused.
                            orch.stop_run(false, None);
                        }
                        orch.start_run();
                    } else {
                        last_epoch = epoch;
                        orch.stop_run(true, Some(epoch));
                    }
                }
            });
            *lock(&self.inner.follower) = Some(handle);
            return;
        }
        let mut on = self.inner.switch.watch();
        // (Settled now, so an engine starting with it on is running when
        // this returns.)
        if *on.borrow_and_update() {
            self.start_run();
        } else {
            self.set_capabilities(false);
        }
        let handle = tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = cancel.cancelled() => break,
                    res = on.changed() => {
                        if res.is_err() {
                            break;
                        }
                    }
                }
                let Some(inner) = orch.upgrade() else { break };
                let orch = Orchestration { inner };
                if orch.inner.shutdown.load(std::sync::atomic::Ordering::Acquire) {
                    break;
                }
                if *on.borrow_and_update() {
                    orch.start_run();
                } else {
                    orch.stop_run(true, None);
                }
            }
        });
        *lock(&self.inner.follower) = Some(handle);
    }

    pub(crate) fn rpc(&self) -> Option<Arc<crate::rpc::EngineRpc>> {
        lock(&self.inner.rpc).upgrade()
    }
}

/// The coalescer: `rows` notifications into `tx`, at most every [`PUBLISH_EVERY`].
/// Uses `rows` only as a change trigger and reads `read_authoritative()` before
/// publishing so a lagged workspace watch value can never overwrite a fresher
/// seed or prior publication; also checks `publish_gen` under lock so a retired
/// coalescer can never overwrite a newer run's seeded snapshot.
async fn coalesce(
    mut rows: watch::Receiver<OrchestrationState>,
    tx: watch::Sender<OrchestrationState>,
    publish_gen: Arc<Mutex<u64>>,
    my_gen: u64,
    read_authoritative: impl Fn() -> OrchestrationState + Send + 'static,
) {
    loop {
        let _ = rows.borrow_and_update();
        let next = read_authoritative();
        let published = {
            let current_gen = lock(&publish_gen);
            if *current_gen != my_gen {
                break;
            }
            tx.send_if_modified(|current| {
                if *current == next {
                    false
                } else {
                    *current = next;
                    true
                }
            })
        };
        if published {
            tokio::time::sleep(PUBLISH_EVERY).await;
        }
        if rows.changed().await.is_err() {
            break;
        }
    }
}

/// Once a minute, when the `perf` target logs at debug: what the engine
/// holds (registry rows per kind, unsent ops, warm chat docs, tracked
/// progress, one-shot runs) and its RSS, to tell what grows.
fn start_stats(orch: Orchestration) {
    let task = orch.clone();
    task.spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(60));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tick.tick().await;
            if !tracing::enabled!(target: "perf", tracing::Level::DEBUG) {
                continue;
            }
            let Some(rpc) = orch.rpc() else { continue };
            let (rows, pending_ops) = orch.workspace().registry_stats();
            let (warm_docs, warm_bytes) = rpc.doc_host_ref().warm_stats();
            let rss_kb = std::fs::read_to_string("/proc/self/statm")
                .ok()
                .and_then(|s| s.split_whitespace().nth(1)?.parse::<u64>().ok())
                .map_or(0, |pages| pages * 4);
            let rows: Vec<String> = rows.into_iter().map(|(kind, n)| format!("{kind}={n}")).collect();
            let shots = orch.progress().one_shot_stats();
            tracing::debug!(
                target: "perf",
                what = "engine_stats",
                rss_kb,
                rows = %rows.join(","),
                pending_ops,
                warm_docs,
                warm_bytes,
                progress_chats = orch.progress().tracked(),
                %shots,
            );
        }
    });
}

/// `patch` applied to the board (under the registry lock).
pub(crate) fn apply_item_patch(
    doc: &mut zeron_doc::RegistryDoc,
    patch: WorkItemPatch,
) -> Result<String, String> {
    let now = Utc::now();
    let existing = match patch.id.as_deref().filter(|id| !id.trim().is_empty()) {
        Some(id) => Some(
            doc.work_item(id)
                .filter(|i| !i.removed)
                .ok_or_else(|| format!("No board item {id}"))?,
        ),
        None => None,
    };
    let created = existing.is_none();
    let mut item = match existing {
        Some(item) => item,
        None => {
            let title = patch
                .title
                .as_deref()
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .ok_or("A new board item needs a title")?;
            let owner = patch.orchestrator_id.clone().flatten();
            // New items go to the end of their board.
            let order = doc
                .read_work_items()
                .iter()
                .filter(|i| i.orchestrator_id == owner)
                .map(|i| i.order)
                .fold(0.0f64, f64::max)
                + 1.0;
            WorkItem {
                id: uuid::Uuid::new_v4().simple().to_string(),
                orchestrator_id: owner,
                title: title.to_owned(),
                detail: String::new(),
                state: WorkState::Inbox,
                priority: Priority::Normal,
                progress: None,
                threads: Vec::new(),
                links: Vec::new(),
                outcome: None,
                source: None,
                order,
                created_at: now,
                updated_at: now,
                done_at: None,
                removed: Default::default(),
                removed_at: Default::default(),
                space_id: None,
                device_id: None,
                waiting: None,
                moved_at: None,
                moved_route_state: None,
                approved_at: None,
                paused_at: None,
                check: None,
                threads_at: None,
                flow: None,
                depends_on: Vec::new(),
            }
        }
    };
    if let Some(owner) = patch.orchestrator_id {
        if let Some(id) = owner.as_deref()
            && doc.orchestrator(id).is_none()
        {
            return Err(format!("No orchestrator {id}"));
        }
        item.orchestrator_id = owner;
    }
    if let Some(title) = patch
        .title
        .map(|t| t.trim().to_owned())
        .filter(|t| !t.is_empty())
    {
        item.title = title;
    }
    if let Some(detail) = patch.detail {
        item.detail = detail;
    }
    // (Its column is worked out, never set: `patch.state` is read by the
    // op, as what the person did, and ignored from an agent. A new card
    // shows as planned to a reader from before places until it is.)
    if created {
        item.state = if patch.held == Some(true) { WorkState::Inbox } else { WorkState::Planned };
    }
    if let Some(priority) = patch.priority {
        item.priority = priority;
    }
    if let Some(progress) = patch.progress {
        item.progress = progress.map(|p| p.clamp(0.0, 1.0));
    }
    if let Some(threads) = patch.threads {
        let mut seen = std::collections::HashSet::new();
        let threads: Vec<String> = threads
            .into_iter()
            .filter(|t| seen.insert(t.clone()))
            .collect();
        // A thread new to it: about to start (the board check's grace).
        if threads.iter().any(|t| !item.threads.contains(t)) {
            item.threads_at = Some(now);
        }
        item.threads = threads;
    }
    if let Some(links) = patch.links {
        item.links = links;
    }
    if let Some(outcome) = patch.outcome {
        item.outcome = outcome;
    }
    if let Some(source) = patch.source {
        item.source = Some(source);
    }
    if let Some(order) = patch.order.filter(|o| o.is_finite()) {
        item.order = order;
    }
    if let Some(space) = patch.space_id {
        item.space_id = space.filter(|s| !s.trim().is_empty());
    }
    if let Some(device) = patch.device_id {
        item.device_id = device.filter(|d| !d.trim().is_empty());
    }
    if let Some(waiting) = patch.waiting {
        item.waiting = waiting.map(|w| excerpt(&w, 140)).filter(|w| !w.is_empty());
    }
    item.updated_at = now;
    let id = item.id.clone();
    doc.upsert_work_item(&item);
    // What the engine keeps of it: its finish line, held for later or not.
    // A new card's row is made with it; a card from before places gets its
    // row when it's first worked out.
    if created || patch.finish.is_some() || patch.held.is_some() {
        let mut row = match doc.board_card(&id) {
            Some(row) => Some(row),
            None if created => {
                let mut row = zeron_proto::orchestration::BoardCard::new(&id, now);
                row.reason = "Planned".into();
                Some(row)
            }
            None => None,
        };
        if let Some(row) = row.as_mut() {
            if let Some(finish) = patch.finish {
                row.finish = finish;
            }
            if let Some(held) = patch.held {
                row.held = held;
                row.status = if held {
                    zeron_proto::orchestration::CardStatus::Held
                } else {
                    zeron_proto::orchestration::CardStatus::Next
                };
            }
            row.updated_at = now;
            doc.upsert_board_card(row);
        }
    }
    Ok(id)
}

/// `links` merged into `into`: a link to a target already there replaces it.
pub(crate) fn merge_links(
    into: &mut Vec<zeron_proto::orchestration::WorkLink>,
    links: Vec<zeron_proto::orchestration::WorkLink>,
) {
    for link in links {
        if link.kind == LinkKind::Other && link.target.is_empty() {
            continue;
        }
        match into.iter_mut().find(|l| l.target == link.target) {
            Some(existing) => *existing = link,
            None => into.push(link),
        }
    }
}

/// The first line of `text`, at most `max` characters (an ellipsis when cut).
pub(crate) fn excerpt(text: &str, max: usize) -> String {
    let line = text
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("");
    if line.chars().count() <= max {
        return line.to_owned();
    }
    let mut cut: String = line.chars().take(max.saturating_sub(1)).collect();
    cut.push('…');
    cut
}

#[cfg(test)]
mod frames_stream_tests {
    use std::time::Duration;

    use futures::StreamExt;
    use tokio::sync::watch;
    use zeron_proto::orchestration::frames::{Followed, Follower, Heard};
    use zeron_proto::orchestration::{OrchestrationState, Orchestrator};

    use super::frames_stream;

    fn orchestrator(id: &str, name: &str) -> Orchestrator {
        serde_json::from_value(serde_json::json!({
            "id": id, "kind": "standard", "name": name, "hue": 0,
            "createdAt": "2026-11-15T00:00:00Z", "updatedAt": "2026-11-15T00:00:00Z",
        }))
        .unwrap()
    }

    fn state(names: &[(&str, &str)]) -> OrchestrationState {
        OrchestrationState {
            orchestrators: names.iter().map(|(id, name)| orchestrator(id, name)).collect(),
            ..Default::default()
        }
    }

    const COLLECT: Duration = Duration::from_millis(50);
    const SPACING: Duration = Duration::from_millis(100);
    const WHOLE: Duration = Duration::from_secs(600);

    /// A burst of writes goes as one delta of what moved, soon after the
    /// first; a reader applying the frames has the state the engine has.
    #[tokio::test(start_paused = true)]
    async fn a_burst_is_one_delta_and_the_reader_keeps_up() {
        let (tx, rx) = watch::channel(state(&[("o1", "one"), ("o2", "two")]));
        let mut frames = frames_stream(rx, None, COLLECT, SPACING, WHOLE);
        let mut reader = Follower::default();
        let first = frames.next().await.unwrap();
        assert_eq!(first["frame"], "snapshot");
        assert_eq!(reader.hear(Heard::read(&first).unwrap()), Followed::Changed);

        let started = tokio::time::Instant::now();
        tx.send_replace(state(&[("o1", "one!"), ("o2", "two")]));
        tx.send_replace(state(&[("o1", "one!!"), ("o2", "two")]));
        tx.send_replace(state(&[("o1", "one!!"), ("o2", "two"), ("o3", "three")]));
        let delta = frames.next().await.unwrap();
        // Within the collect window plus the spacing, never sooner than it.
        let waited = started.elapsed();
        assert!(waited >= COLLECT && waited <= SPACING + COLLECT, "{waited:?}");
        assert_eq!(delta["frame"], "delta");
        assert_eq!(delta["version"], 2);
        let changed: Vec<&str> =
            delta["orchestrators"]["changed"].as_array().unwrap().iter().map(|o| o["id"].as_str().unwrap()).collect();
        assert_eq!(changed, ["o1", "o3"]);
        assert!(delta.get("items").is_none() && delta.get("dumps").is_none());
        assert_eq!(reader.hear(Heard::read(&delta).unwrap()), Followed::Changed);
        assert_eq!(reader.state.as_ref(), Some(&*tx.borrow()));
    }

    /// A write that changes nothing sends nothing; the whole state is sent
    /// again on its period.
    #[tokio::test(start_paused = true)]
    async fn nothing_changed_sends_nothing_and_the_whole_state_comes_again() {
        let s = state(&[("o1", "one")]);
        let (tx, rx) = watch::channel(s.clone());
        let mut frames = frames_stream(rx, Some(s.clone()), COLLECT, SPACING, WHOLE);
        assert_eq!(frames.next().await.unwrap()["version"], 1);
        tx.send_replace(s.clone());
        let next = tokio::time::timeout(WHOLE - Duration::from_secs(1), frames.next()).await;
        assert!(next.is_err(), "nothing changed, nothing sent");
        let again = frames.next().await.unwrap();
        assert_eq!(again["frame"], "snapshot");
        assert_eq!(again["version"], 2);
    }

    #[tokio::test]
    async fn coalesce_publishes_a_write_made_before_its_first_poll() {
        let initial = state(&[("o1", "one")]);
        let updated = state(&[("o1", "one"), ("o2", "two")]);
        let (rows_tx, rows_rx) = watch::channel(initial.clone());
        let (state_tx, mut sub) = watch::channel(initial);
        sub.mark_unchanged();
        let publish_gen = std::sync::Arc::new(std::sync::Mutex::new(1u64));

        // Commit a write AFTER subscribing to `rows_rx` and BEFORE `coalesce` is polled.
        rows_tx.send_replace(updated.clone());
        let rows_reader = rows_rx.clone();
        let task = tokio::spawn(super::coalesce(rows_rx, state_tx, publish_gen, 1, move || {
            rows_reader.borrow().clone()
        }));

        tokio::time::timeout(Duration::from_secs(2), sub.changed())
            .await
            .expect("initial pre-poll write must be published, not discarded")
            .unwrap();
        assert_eq!(*sub.borrow_and_update(), updated);
        task.abort();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn retired_coalescer_cannot_overwrite_new_runs_snapshot() {
        let stale_a = state(&[("o1", "stale-A")]);
        let fresh_b = state(&[("o1", "fresh-B"), ("o2", "new")]);
        let (_rows_tx, rows_rx) = watch::channel(stale_a.clone());
        let (state_tx, sub) = watch::channel(OrchestrationState::default());
        let publish_gen = std::sync::Arc::new(std::sync::Mutex::new(1u64));

        // Hold `publish_gen` while the old gen-1 coalescer clones `stale_a` on
        // another worker thread and waits to publish; then advance the generation
        // and seed `fresh_b` as `start_run` does.
        let stale_reader = stale_a.clone();
        let old_task = {
            let mut guard = publish_gen.lock().unwrap();
            let task = tokio::spawn(super::coalesce(
                rows_rx,
                state_tx.clone(),
                publish_gen.clone(),
                1,
                move || stale_reader.clone(),
            ));
            std::thread::sleep(Duration::from_millis(20));
            *guard = 2;
            state_tx.send_replace(fresh_b.clone());
            task
        };

        tokio::time::timeout(Duration::from_secs(2), old_task)
            .await
            .expect("retired coalescer must exit once generation advances")
            .unwrap();
        assert_eq!(
            *sub.borrow(),
            fresh_b,
            "retired coalescer must never overwrite the replacement run's seeded snapshot"
        );
    }

    #[tokio::test]
    async fn coalesce_never_overwrites_fresh_seed_with_stale_cached_watch_value() {
        let stale_cached = state(&[("o1", "stale-cached")]);
        let fresh_seed = state(&[("o1", "fresh-seed"), ("o2", "just-written")]);
        let (_rows_tx, rows_rx) = watch::channel(stale_cached);
        let (state_tx, mut sub) = watch::channel(fresh_seed.clone());
        sub.mark_unchanged();
        let publish_gen = std::sync::Arc::new(std::sync::Mutex::new(1u64));
        let auth_state = fresh_seed.clone();

        // `rows_rx` still holds `stale_cached`, while `state_tx` was seeded with
        // `fresh_seed` and the authoritative reader returns `fresh_seed`.
        let task = tokio::spawn(super::coalesce(
            rows_rx,
            state_tx,
            publish_gen,
            1,
            move || auth_state.clone(),
        ));
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(
            *sub.borrow(),
            fresh_seed,
            "coalescer must never overwrite a fresh seed with a stale cached watch value"
        );
        assert!(
            !sub.has_changed().unwrap(),
            "no spurious stale frame should be emitted when authoritative state matches seed"
        );
        task.abort();
    }

    #[tokio::test]
    async fn orchestration_shutdown_cancels_and_joins_all_tasks_and_releases_workspace() {
        let temp = tempfile::tempdir().unwrap();
        let core = crate::EngineCore::assemble_with_profile(
            crate::EngineProfile::local(temp.path()).unwrap(),
            std::sync::Arc::new(crate::registry::HarnessRegistry::new()),
            zeron_proto::HarnessId::Codex,
            None,
        )
        .unwrap();
        core.set_orchestrators(true).await;
        let rpc = core.rpc_service();
        drop(rpc);
        assert!(
            core.orchestration.running_tasks() > 0,
            "enabled orchestration should have active background tasks"
        );
        let probe = core.doc_host.retirement_probe();
        let weak_orch = std::sync::Arc::downgrade(&core.orchestration.inner);
        core.shutdown().await;
        assert_eq!(
            core.orchestration.running_tasks(),
            0,
            "shutdown must cancel and join every orchestration task"
        );
        drop(core);
        assert!(
            weak_orch.upgrade().is_none(),
            "no background task may retain Orchestration after shutdown"
        );
        assert!(
            probe(),
            "DocHost/workspace must be fully released after shutdown on a surviving runtime"
        );
    }

    #[tokio::test]
    async fn a_quick_disable_and_reenable_closes_open_streams_and_bumps_disable_gen() {
        let (bool_tx, bool_rx) = watch::channel(true);
        let (state_tx, state_rx) = watch::channel((true, 0u64));
        let sw = super::switch::OrchestrationSwitch::from_state_watch(bool_rx, state_rx);
        let temp = tempfile::tempdir().unwrap();
        let core = crate::EngineCore::assemble_with_profile(
            crate::EngineProfile::local(temp.path()).unwrap(),
            std::sync::Arc::new(crate::registry::HarnessRegistry::new()),
            zeron_proto::HarnessId::Codex,
            None,
        )
        .unwrap();
        let orch = super::Orchestration::with_switch(core.workspace.clone(), sw);
        let rpc = core.rpc_service();
        orch.attach_rpc(&rpc);
        let first_run = super::lock(&orch.inner.run).clone().expect("initial run started");

        let pending = futures::stream::pending::<u8>().boxed();
        let mut stream = orch.until_off(pending);

        // Toggle on -> off -> on synchronously before `stream` or the follower
        // is polled: `bool_tx` ends on `true`, while `disable_gen` bumped 0 -> 1.
        bool_tx.send_replace(false);
        state_tx.send_replace((false, 1));
        bool_tx.send_replace(true);
        state_tx.send_replace((true, 1));

        let ended = tokio::time::timeout(Duration::from_secs(1), stream.next())
            .await
            .expect("open stream must close across a quick disable/re-enable cycle");
        assert_eq!(ended, None);

        // The switch follower must also cancel the old run and install a new one.
        tokio::time::timeout(Duration::from_secs(2), first_run.cancelled())
            .await
            .expect("old run must be cancelled across a quick disable/re-enable cycle");
        assert!(super::lock(&orch.inner.run).is_some(), "fresh run started after re-enable");
        core.shutdown().await;
    }

    #[tokio::test]
    async fn disable_cleanup_does_not_release_paused_card_queue_after_reenable() {
        let (bool_tx, bool_rx) = watch::channel(true);
        let (state_tx, state_rx) = watch::channel((true, 0u64));
        let sw = super::switch::OrchestrationSwitch::from_state_watch(bool_rx, state_rx);
        let temp = tempfile::tempdir().unwrap();
        let core = crate::EngineCore::assemble_with_profile(
            crate::EngineProfile::local(temp.path()).unwrap(),
            std::sync::Arc::new(crate::registry::HarnessRegistry::new()),
            zeron_proto::HarnessId::Codex,
            None,
        )
        .unwrap();
        let orch = super::Orchestration::with_switch(core.workspace.clone(), sw);
        let rpc = core.rpc_service();
        orch.attach_rpc(&rpc);

        // Create a locally hosted chat on a paused card with a held queued prompt.
        let chat_id = "paused-thread-1";
        let config = zeron_proto::ChatConfig {
            harness: zeron_proto::HarnessId::Codex,
            model: None,
            reasoning: None,
            unrecognized_reasoning: None,
            model_options: Default::default(),
            sandbox: zeron_proto::SandboxLevel::WorkspaceWrite,
            unrecognized_sandbox: None,
            access: Default::default(),
            plan: false,
        };
        core.workspace
            .create_chat(chat_id, None, Some(&core.device_id), Some(config), None)
            .unwrap();
        let now = chrono::Utc::now();
        core.workspace.write_orchestration(|doc| {
            let mut item = zeron_proto::orchestration::WorkItem {
                id: "card-1".into(),
                orchestrator_id: None,
                title: "Paused card".into(),
                detail: String::new(),
                state: zeron_proto::orchestration::WorkState::Active,
                priority: zeron_proto::orchestration::Priority::Normal,
                progress: None,
                threads: vec![chat_id.into()],
                links: vec![],
                outcome: None,
                source: None,
                order: 0.0,
                created_at: now,
                updated_at: now,
                done_at: None,
                removed: false,
                removed_at: None,
                space_id: None,
                device_id: None,
                waiting: None,
                moved_at: None,
                moved_route_state: None,
                approved_at: None,
                paused_at: Some(now),
                check: None,
                threads_at: None,
                flow: None,
                depends_on: Vec::new(),
            };
            item.paused_at = Some(now);
            doc.upsert_work_item(&item);
        });
        assert!(core.doc_host.hold_queue(chat_id));
        let handle = core.doc_host.open(chat_id).unwrap();
        handle
            .doc()
            .insert_queued(
                0,
                &zeron_doc::QueuedMessage {
                    id: "q-1".into(),
                    text: "do not run while paused".into(),
                    attachments: Vec::new(),
                    hold_for_turn_end: false,
                    issued_by: core.device_id.clone(),
                    issued_at: now.timestamp_millis(),
                    edited_at: None,
                    delivery_gate: None,
                    injected: None,
                    config: None,
                },
            )
            .unwrap();
        let first_run = super::lock(&orch.inner.run).clone().expect("initial run");

        // Quick on -> off -> on before follower polls: run rotates, queue stays held.
        bool_tx.send_replace(false);
        state_tx.send_replace((false, 1));
        bool_tx.send_replace(true);
        state_tx.send_replace((true, 1));

        tokio::time::timeout(Duration::from_secs(2), first_run.cancelled())
            .await
            .expect("old run retired");
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(core.doc_host.queue_held(chat_id), "queue must stay held after quick on->off->on");
        assert_eq!(handle.doc().read_queue().unwrap().len(), 1, "queued prompt must remain unsent");

        // Conditional release must refuse when `allow` sees Orchestrators is back on
        // (or a superseded disable generation).
        let orch_pred = orch.clone();
        let refused = core
            .doc_host
            .release_queue_if(chat_id, move || {
                let (on, epoch) = orch_pred.switch().state();
                !on && epoch == 1
            })
            .await
            .unwrap();
        assert_eq!(refused, None);
        assert!(core.doc_host.queue_held(chat_id));
        assert_eq!(handle.doc().read_queue().unwrap().len(), 1);

        core.shutdown().await;
    }

    #[tokio::test]
    async fn shutdown_joins_disable_cleanup_and_prevents_releasing_paused_queue() {
        let (bool_tx, bool_rx) = watch::channel(true);
        let (state_tx, state_rx) = watch::channel((true, 0u64));
        let sw = super::switch::OrchestrationSwitch::from_state_watch(bool_rx, state_rx);
        let temp = tempfile::tempdir().unwrap();
        let core = crate::EngineCore::assemble_with_profile(
            crate::EngineProfile::local(temp.path()).unwrap(),
            std::sync::Arc::new(crate::registry::HarnessRegistry::new()),
            zeron_proto::HarnessId::Codex,
            None,
        )
        .unwrap();
        let orch = super::Orchestration::with_switch(core.workspace.clone(), sw);
        let rpc = core.rpc_service();
        orch.attach_rpc(&rpc);

        let chat_id = "paused-shutdown-thread";
        let config = zeron_proto::ChatConfig {
            harness: zeron_proto::HarnessId::Codex,
            model: None,
            reasoning: None,
            unrecognized_reasoning: None,
            model_options: Default::default(),
            sandbox: zeron_proto::SandboxLevel::WorkspaceWrite,
            unrecognized_sandbox: None,
            access: Default::default(),
            plan: false,
        };
        core.workspace
            .create_chat(chat_id, None, Some(&core.device_id), Some(config), None)
            .unwrap();
        let now = chrono::Utc::now();
        core.workspace.write_orchestration(|doc| {
            doc.upsert_work_item(&zeron_proto::orchestration::WorkItem {
                id: "card-shutdown".into(),
                orchestrator_id: None,
                title: "Paused before quit".into(),
                detail: String::new(),
                state: zeron_proto::orchestration::WorkState::Active,
                priority: zeron_proto::orchestration::Priority::Normal,
                progress: None,
                threads: vec![chat_id.into()],
                links: vec![],
                outcome: None,
                source: None,
                order: 0.0,
                created_at: now,
                updated_at: now,
                done_at: None,
                removed: false,
                removed_at: None,
                space_id: None,
                device_id: None,
                waiting: None,
                moved_at: None,
                moved_route_state: None,
                approved_at: None,
                paused_at: Some(now),
                check: None,
                threads_at: None,
                flow: None,
                depends_on: Vec::new(),
            });
        });
        assert!(core.doc_host.hold_queue(chat_id));
        let handle = core.doc_host.open(chat_id).unwrap();
        handle
            .doc()
            .insert_queued(
                0,
                &zeron_doc::QueuedMessage {
                    id: "q-shutdown".into(),
                    text: "stay queued on quit".into(),
                    attachments: Vec::new(),
                    hold_for_turn_end: false,
                    issued_by: core.device_id.clone(),
                    issued_at: now.timestamp_millis(),
                    edited_at: None,
                    delivery_gate: None,
                    injected: None,
                    config: None,
                },
            )
            .unwrap();

        // Disable Orchestrators and immediately shut down orchestration:
        // cleanup is registered, sees shutdown, and is joined cleanly.
        bool_tx.send_replace(false);
        state_tx.send_replace((false, 1));
        orch.shutdown().await;
        assert!(super::lock(&orch.inner.cleanup_handles).is_empty());
        assert_eq!(orch.running_tasks(), 0);
        drop(rpc);
        core.shutdown().await;
    }

    #[tokio::test]
    async fn coalesced_off_on_off_schedules_cleanup_even_without_active_run_and_stale_resume_cannot_release_later_pause() {
        let (bool_tx, bool_rx) = watch::channel(true);
        let (state_tx, state_rx) = watch::channel((true, 0u64));
        let sw = super::switch::OrchestrationSwitch::from_state_watch(bool_rx, state_rx);
        let temp = tempfile::tempdir().unwrap();
        let core = crate::EngineCore::assemble_with_profile(
            crate::EngineProfile::local(temp.path()).unwrap(),
            std::sync::Arc::new(crate::registry::HarnessRegistry::new()),
            zeron_proto::HarnessId::Codex,
            None,
        )
        .unwrap();
        let orch = super::Orchestration::with_switch(core.workspace.clone(), sw);
        let rpc = core.rpc_service();
        orch.attach_rpc(&rpc);

        let chat_id = "paused-coalesced-thread";
        let config = zeron_proto::ChatConfig {
            harness: zeron_proto::HarnessId::Codex,
            model: None,
            reasoning: None,
            unrecognized_reasoning: None,
            model_options: Default::default(),
            sandbox: zeron_proto::SandboxLevel::WorkspaceWrite,
            unrecognized_sandbox: None,
            access: Default::default(),
            plan: false,
        };
        core.workspace
            .create_chat(chat_id, None, Some(&core.device_id), Some(config), None)
            .unwrap();
        let now = chrono::Utc::now();
        core.workspace.write_orchestration(|doc| {
            doc.upsert_work_item(&zeron_proto::orchestration::WorkItem {
                id: "card-coalesced".into(),
                orchestrator_id: None,
                title: "Paused card".into(),
                detail: String::new(),
                state: zeron_proto::orchestration::WorkState::Active,
                priority: zeron_proto::orchestration::Priority::Normal,
                progress: None,
                threads: vec![chat_id.into()],
                links: vec![],
                outcome: None,
                source: None,
                order: 0.0,
                created_at: now,
                updated_at: now,
                done_at: None,
                removed: false,
                removed_at: None,
                space_id: None,
                device_id: None,
                waiting: None,
                moved_at: None,
                moved_route_state: None,
                approved_at: None,
                paused_at: Some(now),
                check: None,
                threads_at: None,
                flow: None,
                depends_on: Vec::new(),
            });
        });

        // 1. Capture hold_gen during a Resume, then run a LATER Pause before
        //    the Resume reaches `release_queue_for_hold_gen`: the stale Resume
        //    must be rejected even if the queue now has a held message.
        assert!(core.doc_host.hold_queue(chat_id));
        let ((), resume_gens) = core
            .doc_host
            .capture_hold_gens_during(&[chat_id.to_owned()], || Ok::<(), ()>(()))
            .unwrap();
        let stale_resume_gen = resume_gens[chat_id];
        // Later Pause bumps hold_gen and holds a queued message.
        assert!(core.doc_host.hold_queue(chat_id));
        let handle = core.doc_host.open(chat_id).unwrap();
        handle
            .doc()
            .insert_queued(
                0,
                &zeron_doc::QueuedMessage {
                    id: "q-later-pause".into(),
                    text: "must stay held for later pause".into(),
                    attachments: Vec::new(),
                    hold_for_turn_end: false,
                    issued_by: core.device_id.clone(),
                    issued_at: now.timestamp_millis(),
                    edited_at: None,
                    delivery_gate: None,
                    injected: None,
                    config: None,
                },
            )
            .unwrap();
        let stale_release = core
            .doc_host
            .release_queue_for_hold_gen(chat_id, Some(stale_resume_gen), || true)
            .await
            .unwrap();
        assert_eq!(stale_release, None, "earlier Resume must not release a later Pause");
        assert!(core.doc_host.queue_held(chat_id), "queue must remain held");
        assert_eq!(handle.doc().read_queue().unwrap().len(), 1);

        // 2. Coalesced off1 -> on -> off2: first disable takes the run token;
        //    a second disable epoch with NO active run token must STILL advance
        //    `publish_gen` and schedule replacement cleanup that releases the
        //    held empty queue.
        let _ = handle.doc().take_queued("q-later-pause");
        assert!(core.doc_host.queue_held(chat_id));
        bool_tx.send_replace(false);
        state_tx.send_replace((false, 1));
        // Simulate first stop taking the run token (e.g. while epoch already moved to 2).
        orch.stop_run(false, None);
        assert!(super::lock(&orch.inner.run).is_none());
        let gen_before = orch.current_run_gen();
        state_tx.send_replace((false, 2));
        orch.stop_run(true, Some(2));
        assert!(orch.current_run_gen() > gen_before, "second disable must supersede prior epoch");
        let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
        while core.doc_host.queue_held(chat_id) && tokio::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(
            !core.doc_host.queue_held(chat_id),
            "second disable epoch must still release held queue even when run token was already taken"
        );

        // 3. `hold_queues_during_checked` with `None` (AlreadyPaused)
        //    must be a complete no-op on queue holds.
        let noop: Result<(), ()> = core
            .doc_host
            .hold_queues_during_checked(&[chat_id.to_owned()], || Ok(((), None)));
        assert!(noop.is_ok());
        assert!(!core.doc_host.queue_held(chat_id), "AlreadyPaused must not hold an unheld queue");

        // 4. `pause_item` holds a card's thread and queues a pause-bound Interrupt;
        //    clearing the pause before that Interrupt drains must leave the queue
        //    unheld (an earlier Pause must not re-pause or stop a resumed thread).
        core.workspace.write_orchestration(|doc| {
            let mut item = doc.work_item("card-coalesced").unwrap();
            item.paused_at = None;
            doc.upsert_work_item(&item);
        });
        rpc.pause_item("card-coalesced", chrono::Utc::now()).unwrap();
        assert!(core.doc_host.queue_held(chat_id));
        rpc.resume_item("card-coalesced", false, chrono::Utc::now()).await.unwrap();
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(
            !core.doc_host.queue_held(chat_id),
            "delayed Pause interrupt must not re-pause a resumed thread"
        );

        orch.shutdown().await;
        drop(rpc);
        core.shutdown().await;
    }

    #[tokio::test]
    async fn remote_pause_interrupt_shared_thread_hold_and_single_resume_claim() {
        let temp = tempfile::tempdir().unwrap();
        let core = crate::EngineCore::assemble_with_profile(
            crate::EngineProfile::local(temp.path()).unwrap(),
            std::sync::Arc::new(crate::registry::HarnessRegistry::new()),
            zeron_proto::HarnessId::Codex,
            None,
        )
        .unwrap();
        core.set_orchestrators(true).await;
        let rpc = core.rpc_service();
        let here = core.doc_host.device_id().to_owned();
        let now = chrono::Utc::now();

        let make_chat = |chat_id: &str| {
            let config = zeron_proto::ChatConfig {
                harness: zeron_proto::HarnessId::Codex,
                model: None,
                reasoning: None,
                unrecognized_reasoning: None,
                model_options: Default::default(),
                sandbox: zeron_proto::SandboxLevel::WorkspaceWrite,
                unrecognized_sandbox: None,
                access: zeron_proto::AccessMode::FullAccess,
                plan: false,
            };
            core.workspace
                .create_chat(chat_id, None, Some(&here), Some(config), None)
                .unwrap();
        };
        let make_item = |id: &str, title: &str, thread: &str, paused_at| {
            zeron_proto::orchestration::WorkItem {
                id: id.into(),
                orchestrator_id: None,
                title: title.into(),
                detail: String::new(),
                state: zeron_proto::orchestration::WorkState::Active,
                priority: zeron_proto::orchestration::Priority::Normal,
                progress: None,
                threads: vec![thread.into()],
                links: Vec::new(),
                outcome: None,
                source: None,
                order: 0.0,
                created_at: now,
                updated_at: now,
                done_at: None,
                removed: false,
                removed_at: None,
                space_id: None,
                device_id: None,
                waiting: None,
                moved_at: None,
                moved_route_state: None,
                approved_at: None,
                paused_at,
                check: None,
                threads_at: None,
                flow: None,
                depends_on: Vec::new(),
            }
        };

        // ── 1. Delayed remote PauseInterrupt must be ignored after Resume or re-Pause ──
        let remote_thread = "remote-pause-thread";
        make_chat(remote_thread);
        let t1 = now - chrono::TimeDelta::seconds(30);
        let t2 = now - chrono::TimeDelta::seconds(5);
        let card_remote = make_item("card-remote-pause", "Remote pause check", remote_thread, None);
        core.workspace.write_orchestration(|doc| doc.upsert_work_item(&card_remote));

        let make_pause_cmd = |cmd_id: &str, paused_at: chrono::DateTime<chrono::Utc>| {
            zeron_doc::SessionCommandEntry {
                id: cmd_id.into(),
                payload: zeron_doc::SessionCommandPayload::PauseInterrupt {
                    item_id: "card-remote-pause".into(),
                    paused_at,
                },
                issued_by: "other-device".into(),
                issued_at: chrono::Utc::now().timestamp_millis(),
                based_on: None,
                expires_at: Some(chrono::Utc::now().timestamp_millis() + 60_000),
                status: zeron_doc::SessionCommandStatus::Pending,
                resolution: None,
            }
        };

        // Stale remote PauseInterrupt after card resumed -> superseded, queue stays unheld.
        let outcome = core
            .doc_host
            .ingest_relayed_command(remote_thread, make_pause_cmd("cmd-stale-resumed", t1))
            .await
            .unwrap();
        assert_eq!(outcome, "superseded");
        assert!(
            !core.doc_host.queue_held(remote_thread),
            "delayed remote PauseInterrupt after Resume must not hold the queue"
        );

        // Card re-paused at t2 -> stale remote PauseInterrupt for t1 is also superseded.
        core.workspace.write_orchestration(|doc| {
            let mut item = doc.work_item("card-remote-pause").unwrap();
            item.paused_at = Some(t2);
            doc.upsert_work_item(&item);
        });
        let outcome = core
            .doc_host
            .ingest_relayed_command(remote_thread, make_pause_cmd("cmd-stale-older", t1))
            .await
            .unwrap();
        assert_eq!(outcome, "superseded");
        assert!(
            !core.doc_host.queue_held(remote_thread),
            "stale remote PauseInterrupt for an older paused_at must not act"
        );

        // Live matching remote PauseInterrupt for t2 -> executes and holds the queue.
        let outcome = core
            .doc_host
            .ingest_relayed_command(remote_thread, make_pause_cmd("cmd-live-pause", t2))
            .await
            .unwrap();
        assert_eq!(outcome, "executed");
        assert!(
            core.doc_host.queue_held(remote_thread),
            "live matching remote PauseInterrupt must hold the thread's queue"
        );

        // ── 2. Shared thread stays held while another card owning it is still paused ──
        let shared_thread = "shared-paused-thread";
        make_chat(shared_thread);
        for cid in ["card-shared-a", "card-shared-b"] {
            let item = make_item(cid, cid, shared_thread, None);
            core.workspace.write_orchestration(|doc| doc.upsert_work_item(&item));
        }
        rpc.pause_item("card-shared-a", now).unwrap();
        rpc.pause_item("card-shared-b", now + chrono::TimeDelta::milliseconds(1))
            .unwrap();
        assert!(core.doc_host.queue_held(shared_thread));
        let queued = zeron_doc::QueuedMessage {
            id: "held-msg-shared".into(),
            text: "Wait until both cards resume".into(),
            attachments: Vec::new(),
            hold_for_turn_end: false,
            issued_by: here.clone(),
            issued_at: chrono::Utc::now().timestamp_millis(),
            edited_at: None,
            delivery_gate: None,
            injected: None,
            config: None,
        };
        core.doc_host
            .open(shared_thread)
            .unwrap()
            .doc()
            .push_queued(&queued)
            .unwrap();

        // Resuming A while B is still paused must keep the shared thread held and
        // must NOT dispatch the queued prompt or enqueue a [Resumed] fallback.
        rpc.resume_item("card-shared-a", true, chrono::Utc::now())
            .await
            .unwrap();
        assert!(!core.orchestration.item("card-shared-a").unwrap().paused());
        assert!(core.orchestration.item("card-shared-b").unwrap().paused());
        assert!(
            core.doc_host.queue_held(shared_thread),
            "shared thread must stay held while card B is still paused"
        );
        let still_queued = core
            .doc_host
            .open(shared_thread)
            .unwrap()
            .doc()
            .read_queue()
            .unwrap();
        assert_eq!(still_queued.len(), 1, "held prompt must remain queued while card B is paused");
        let resumed_cmds = core
            .doc_host
            .open(shared_thread)
            .unwrap()
            .doc()
            .read_commands()
            .unwrap()
            .into_iter()
            .filter(|c| matches!(
                &c.payload,
                zeron_doc::SessionCommandPayload::Run { request, .. }
                    if request.prompt.contains("[Resumed]")
            ))
            .count();
        assert_eq!(resumed_cmds, 0, "must not send carry-on while another card holds the thread");

        // ── 3. Concurrent explicit Resumes consume the pause only once ──
        let single_thread = "single-resume-thread";
        make_chat(single_thread);
        let single_card = make_item("card-single-resume", "Single resume claim", single_thread, None);
        core.workspace.write_orchestration(|doc| doc.upsert_work_item(&single_card));
        rpc.pause_item("card-single-resume", now).unwrap();

        let (r1, r2) = tokio::join!(
            rpc.resume_item("card-single-resume", true, chrono::Utc::now()),
            rpc.resume_item("card-single-resume", true, chrono::Utc::now()),
        );
        r1.unwrap();
        r2.unwrap();
        let carry_ons = core
            .doc_host
            .open(single_thread)
            .unwrap()
            .doc()
            .read_commands()
            .unwrap()
            .into_iter()
            .filter(|c| matches!(
                &c.payload,
                zeron_doc::SessionCommandPayload::Run { request, .. }
                    if request.prompt.contains("[Resumed]")
            ))
            .count();
        assert_eq!(
            carry_ons, 1,
            "overlapping explicit Resumes must send at most one [Resumed] continuation"
        );

        drop(rpc);
        core.shutdown().await;
    }
}
