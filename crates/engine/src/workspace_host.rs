//! WorkspaceHost — owns the per-user workspace **registry** (docs/
//! registry-sync.md; replaces the Loro workspace doc after the 2026-07/08
//! wedge incidents): local snapshot persistence, edge room sync
//! (`/registry/{orgId}/ws` → room `reg1/{orgId}/{userId}`, offline-tolerant —
//! spaces/sessions are private to their owner, never org-visible), the device
//! registry row for THIS device, and the typed watch channels the
//! WatchChats/WatchDevices/WatchSessions/WatchSidebarPreferences RPC streams
//! are fed from.
//!
//! Writer discipline (kept from the doc schema): this host writes its own device row,
//! its own session-status rows, and rows for chats it hosts; renames/archives are LWW
//! sets accepted from any device (the Mutate surface).
//!
//! Liveness: `lastSeenAt` is a row write on boot/shutdown ONLY — the periodic 15s
//! heartbeat rides the room's presence frames (memory-only on the DO), so staying
//! online never grows server state.
//!
//! Migration: first boot after the update finds no `registry1` snapshot, reads
//! the legacy `workspace2` Loro snapshot, and seeds the registry from it as
//! pending upserts (historical HLCs — live writes always win). The overlay
//! serves the full sidebar before any server contact; the old `ws4` rooms are
//! simply never joined again. The legacy snapshot is kept for rollback.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};

use chrono::Utc;
use tokio::sync::watch;

use zeron_doc::{DeletedSpace, REGISTRY_DOC_ID, RegistryDoc, WorkspaceDoc};
use zeron_proto::projectless;
use zeron_proto::{Chat, ChatConfig, Device, HarnessId, Session, SidebarPreferencesState, Space};
use zeron_sync::{DocsStore, RegistryClient, RegistryTuning};

use crate::doc_host::EdgeConfig;
use crate::http_error::describe_http_error;
use crate::{EngineError, now_ms};

/// Legacy Loro workspace snapshot row — now only read once, as the migration
/// source for the registry seed. Kept on disk for rollback.
pub const WORKSPACE_DOC_ID: &str = "workspace2";
/// Legacy (pre-spaces) snapshot row — best-effort deleted on open.
const LEGACY_WORKSPACE_DOC_ID: &str = "workspace";
/// Org used when none is configured (matches the edge's dev-mode `user@org` bearers).
pub const DEFAULT_ORG_ID: &str = "dev-org";
/// User used when none is configured (dev mode without a bearer).
pub const DEFAULT_USER_ID: &str = "dev-user";
/// Presence beat cadence.
const PRESENCE_INTERVAL_MS: u64 = 15_000;
/// Dial-gate thresholds (`peer_liveness`): a device is judged `Dark` — dials
/// parked with zero network traffic — only on POSITIVE evidence: our registry
/// room joined and warm past the warm-up window, and the device's freshest
/// known heartbeat (live map ∪ session cache ∪ durable row) older than the
/// dark window. m1-laptop shape: offline 6 days, yet hot-dialed in 3-dial
/// bursts every ~60s for the life of the app.
const DIAL_GATE_WARMUP_MS: i64 = 60_000;
const DIAL_GATE_DARK_MS: i64 = 5 * 60_000;

/// A presence heartbeat younger than this marks the device alive (3 missed
/// beats = offline). Also the "peer is reachable" signal that clears the
/// peer-dial cooldown.
const PRESENCE_FRESH_MS: i64 = 45_000;
/// Relay-status probe cadence. Presence heartbeats ride the registry room, so
/// any registry pathology (or our own room connection being down) silently
/// starves them — and every device looks offline while its relay works fine.
/// Before believing "offline", ask the device's DeviceRoom
/// (`GET /device/{id}/status` → `hostConnected`), which tracks the host socket
/// authoritatively and shares no machinery with the registry room. Probes only
/// run for devices whose heartbeat is stale, so the steady state (healthy
/// room, fresh beats) sends no extra traffic.
const RELAY_PROBE_INTERVAL_MS: u64 = 30_000;
/// How often to ask the relay about a device last heard from `quiet_ms` ago.
/// A device that just went quiet is most likely a starved heartbeat (what the
/// probe exists to catch), so it's asked every [`RELAY_PROBE_INTERVAL_MS`]; one
/// gone for hours or days (a closed laptop, a Cloud machine asleep) is
/// genuinely offline, and asking every 30 s, for each such device on the
/// account, was most of a signed-in engine's idle network work. Its coming
/// back is heard from its own heartbeat and boot stamp, not from this probe.
fn relay_probe_every(quiet_ms: i64) -> std::time::Duration {
    const MINUTE: i64 = 60_000;
    let secs = match quiet_ms {
        ms if ms < 10 * MINUTE => RELAY_PROBE_INTERVAL_MS / 1000,
        ms if ms < 60 * MINUTE => 120,
        ms if ms < 24 * 60 * MINUTE => 300,
        _ => 600,
    };
    std::time::Duration::from_secs(secs)
}

/// Per-request timeout for a relay-status probe.
const RELAY_PROBE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);
/// Debounce window for local snapshot saves after a change.
const SNAPSHOT_DEBOUNCE_MS: u64 = 1_000;
/// Snapshot debounce when only the server's rows changed. Those come back
/// from the room after a restart (the snapshot's server seq backfills them),
/// so a save per remote frame bought nothing: on a 5-device account the
/// registry changed about twice a second, and each save wrote the whole
/// 2.5 MB snapshot. Local writes keep [`SNAPSHOT_DEBOUNCE_MS`].
const REMOTE_SNAPSHOT_DEBOUNCE_MS: u64 = 30_000;

/// Initial-join retry backoff (base, cap). A first registry-room join that
/// fails must not strand the device offline until an app restart — retry until
/// it lands. Jittered so N devices restarting together don't resynchronize
/// their retries into a thundering herd on the cold DO.
pub(crate) const JOIN_RETRY_BASE: std::time::Duration = std::time::Duration::from_millis(500);
/// 16s, matching the room clients' BACKOFF_CAP: the cap only bounds the dark
/// window when every event wake (online bus, system wake, token change)
/// missed, so it trades a few extra dials/minute for a tighter worst case.
pub(crate) const JOIN_RETRY_CAP: std::time::Duration = std::time::Duration::from_secs(16);

pub(crate) async fn token_changed(changes: &mut Option<tokio::sync::watch::Receiver<u64>>) {
    match changes {
        Some(changes) => {
            let _ = changes.changed().await;
        }
        None => std::future::pending::<()>().await,
    }
}

async fn token_revoked(token: &Option<Arc<dyn zeron_rpc::TokenSource>>) -> bool {
    match token {
        Some(token) => matches!(token.token().await, Err(zeron_rpc::TokenError::SignedOut)),
        // Fixed test/dev URLs have no revocable credential source.
        None => false,
    }
}

/// Quiet-probe cadence for the registry room: fixed at 15 minutes. One room
/// per engine, so the fixed cadence costs ~100 DO wakes/day total, and the
/// probe is deadline-checked — a mute room is detected within
/// probe cadence + 10s instead of hours (2026-08-04 deaf-socket lesson).
const REGISTRY_PROBE_QUIET: std::time::Duration = std::time::Duration::from_secs(900);
/// Deaf-socket escalation: live peer presence dark this long after the
/// tripwire probe → redial on a fresh socket (see `check_presence_deafness`).
const PRESENCE_DEAF_REDIAL_MS: i64 = 60_000;

/// State for the presence deafness tripwire. Presence heartbeats ride the
/// SAME socket and the same DO broadcast fan-out as row updates, so "peers I
/// was seeing live via this room all went dark at once" is a *delivery*
/// signal, and it is bounded (~45-60s) at zero server cost — every device
/// already heartbeats each 15s. The monotonic seen-cache and the relay
/// status probe deliberately keep devices *fresh-looking* through other
/// paths; they must never feed this tripwire (they'd mask exactly the
/// failure it exists to catch — 2026-08-04 deaf-socket incident).
#[derive(Default)]
struct PresenceWatch {
    /// Armed once at least one OTHER device has been seen live via the
    /// room's presence map this session.
    armed: bool,
    /// Epoch ms when live peers first all went dark (0 = not dark).
    dark_since_ms: i64,
    /// The cheap first response (probe) already fired.
    probed: bool,
}

/// Cheap decorrelation jitter (0–500ms) without pulling in a rng — derived from
/// the sub-nanosecond wall clock. Mirrors the device relay's `jitter()`.
pub(crate) fn join_retry_jitter() -> std::time::Duration {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    std::time::Duration::from_millis(u64::from(nanos) % 500)
}

/// A new projectless chat's cwd: the scratch folder the creating client
/// already picked, else one named for the chat. Older clients send `~` (or
/// nothing); new chats never run in the host's home.
fn new_projectless_cwd(
    chat_id: &str,
    requested: Option<&str>,
    created_at: chrono::DateTime<Utc>,
) -> String {
    match requested.map(str::trim) {
        Some(cwd) if projectless::is_scratch_cwd(cwd) => cwd.to_string(),
        _ => projectless::scratch_cwd(chat_id, created_at),
    }
}

/// This device's advertised capabilities: the binary's, plus
/// `cloud-session` on a Cloud session machine (device lists hide those and
/// show the account's one Cloud device instead). Orchestration's are left
/// out until it's on here ([`WorkspaceHost::set_orchestration_capabilities`]).
fn device_capabilities() -> Vec<String> {
    let mut capabilities = crate::orchestration::switch::capabilities(zeron_proto::capabilities::current(), false);
    if crate::runner::session().is_some() {
        capabilities.push(zeron_proto::CLOUD_SESSION_CAPABILITY.to_string());
    }
    if crate::doc_host::relay_layer_enabled() {
        capabilities.push(zeron_proto::relay_gen::CHAT_RELAY_CAPABILITY.to_string());
    }
    capabilities
}

#[derive(Debug, Clone)]
pub struct WorkspaceHostConfig {
    pub device_id: String,
    /// Human name for this device's registry row (hostname by default).
    pub device_name: String,
    /// `std::env::consts::OS`-style platform string.
    pub platform: String,
    pub org_id: String,
    /// The signed-in user — registries are per-user (`reg1/{orgId}/{userId}`):
    /// spaces/sessions are private to their owner, never org-visible.
    pub user_id: String,
    /// When present, the host joins `/registry/{orgId}/ws`. `None` = fully offline
    /// (local snapshots only; the registry still drives everything device-side).
    pub edge: Option<EdgeConfig>,
    /// The profile can never attach an edge (`WorkspaceScope::Local`), so
    /// registry writes fold straight into the local rows instead of queueing
    /// for acks that will never come. Only then: a replica that may attach
    /// later must keep its writes as ops — re-seeding folded rows as full
    /// upserts would revive rows another device deleted meanwhile.
    pub local_only: bool,
}

struct WorkspaceHostInner {
    store: Arc<DocsStore>,
    config: WorkspaceHostConfig,
    reg: Arc<Mutex<RegistryDoc>>,
    chats_tx: watch::Sender<Vec<Chat>>,
    devices_tx: watch::Sender<Vec<Device>>,
    sessions_tx: watch::Sender<Vec<Session>>,
    spaces_tx: watch::Sender<Vec<Space>>,
    sidebar_preferences_tx: watch::Sender<SidebarPreferencesState>,
    /// Orchestration rows (`crate::orchestration`), republished on change.
    orchestration_tx: watch::Sender<zeron_proto::orchestration::OrchestrationState>,
    /// The registry's orchestration version `orchestration_tx` holds (stored
    /// after it's sent): see `WorkspaceHost::scan_orchestration`.
    orchestration_published: AtomicU64,
    /// Progress rows (`crate::orchestration::progress`), republished on change.
    progress_tx: watch::Sender<Vec<zeron_proto::orchestration::Progress>>,
    /// The Scratchpad and its history (`crate::orchestration::scratchpad`).
    scratchpad_tx: watch::Sender<zeron_proto::scratchpad::ScratchpadState>,
    /// The account's plugin switches (`pluginSwitches` rows), by plugin id.
    plugin_switches_tx: watch::Sender<std::collections::BTreeMap<String, bool>>,
    room: Mutex<Option<Arc<RegistryClient>>>,
    /// [`WorkspaceHost::registry_synced`], published when it changes so
    /// waiters (the chat sync dispatcher's reconciliation) need not poll it.
    registry_synced_tx: watch::Sender<bool>,
    /// Bumped on every registry change (local mutation or applied server
    /// frame) — drives republish + the snapshot debounce in `workspace_task`.
    changed_tx: watch::Sender<u64>,
    /// Freshest presence heartbeat (ms) we have EVER observed per device. The
    /// room's presence map forgets entries after its 30s TTL and starts empty
    /// on a (re)join, so without this cache a receive-side hiccup snaps a
    /// device's overlay back to its boot-time row `lastSeenAt` — an instant
    /// (and false) "offline" badge for a host that beat 20s ago.
    presence_seen: Mutex<std::collections::HashMap<String, i64>>,
    /// Chats whose row this host claimed for a command that outran their
    /// `createChat` ([`WorkspaceHost::claim_chat`]).
    claimed: Mutex<std::collections::HashSet<String>>,
    /// Called with a device id whenever its presence heartbeat proves it alive —
    /// wired to `LinkCache::reset_cooldown` so a peer that comes back is dialed
    /// immediately instead of waiting out the failure backoff.
    peer_alive: Mutex<Option<PeerAliveHook>>,
    /// Deaf-socket tripwire state — see `check_presence_deafness`.
    presence_watch: Mutex<PresenceWatch>,
    /// Epoch ms of the registry room's most recent (re)join — the dial gate's
    /// warm-up clock (`peer_liveness`): a just-joined room hasn't heard
    /// anyone's heartbeat yet, and that silence must not read as "offline".
    room_joined_at: std::sync::atomic::AtomicI64,
    /// A local write since the last snapshot save: only this device holds it.
    local_unsaved: AtomicBool,
    /// The registry's last whole save and the row deltas on top of it.
    registry_base: Mutex<Option<RegistryBase>>,
    /// Kind versions the lists were last published at (see `publish_lists`).
    published: Mutex<Option<PublishedVersions>>,
    #[cfg(test)]
    snapshot_saves: std::sync::atomic::AtomicUsize,
    #[cfg(test)]
    whole_saves: std::sync::atomic::AtomicUsize,
}

/// The registry's last whole save in this process, and the row deltas saved
/// on it since (`persist`).
struct RegistryBase {
    token: u64,
    base_bytes: usize,
    delta_bytes: usize,
    delta_rows: usize,
}

/// Row deltas stay on a whole save until they pass its size (at least this
/// much) or [`REGISTRY_DELTA_ROWS`] rows; the next save is then whole. (A load
/// replays them: a few MB of JSON rows at most.)
const REGISTRY_DELTA_MIN_BUDGET: usize = 1024 * 1024;
const REGISTRY_DELTA_ROWS: usize = 512;
/// Row deltas are folded into a whole save once the registry has been quiet
/// this long, and at the latest this long after the oldest of them: a build
/// without row deltas (a downgrade after a crash) reads the whole save alone,
/// so what it can miss stays bounded in time.
const REGISTRY_COMPACT_WHEN_QUIET: std::time::Duration =
    std::time::Duration::from_secs(if cfg!(test) { 2 } else { 30 });
const REGISTRY_COMPACT_AT_MOST_EVERY: std::time::Duration =
    std::time::Duration::from_secs(if cfg!(test) { 5 } else { 300 });

#[derive(Clone, Copy, PartialEq, Eq)]
struct PublishedVersions {
    chats: u64,
    sessions: u64,
    devices: u64,
    spaces: u64,
    orchestration: u64,
    progress: u64,
    scratchpad: u64,
    plugin_switches: u64,
}

/// The registry replica a store holds: its whole snapshot plus the row
/// deltas saved on it. `None` when the store has no registry.
pub(crate) fn load_registry(store: &DocsStore, device_id: &str) -> Result<Option<RegistryDoc>, EngineError> {
    let Some((base, chain, tail)) = store.load_row_deltas(REGISTRY_DOC_ID)? else {
        return Ok(None);
    };
    let (doc, clean) = RegistryDoc::from_saved(&base, &chain, &tail, device_id)
        .map_err(|e| EngineError::Other(format!("registry snapshot load failed: {e}")))?;
    if !clean {
        tracing::warn!("registry deltas stop early; the next save is whole");
    }
    Ok(Some(doc))
}

/// "This peer is alive" callback (device id) — see `WorkspaceHost::set_peer_alive_hook`.
pub type PeerAliveHook = Arc<dyn Fn(&str) + Send + Sync>;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A wait for or hold of the registry lock this long is logged (target
/// `perf`, debug) with where it was taken.
const SLOW_REGISTRY_LOCK: std::time::Duration = std::time::Duration::from_millis(5);

thread_local! {
    /// Registry locks this thread holds now.
    static REGISTRY_LOCKS_HELD: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// How many registry locks this thread holds: work that may take long (a
/// model run, a subprocess, I/O) asserts it's 0 before it starts.
pub(crate) fn registry_locks_held() -> u32 {
    REGISTRY_LOCKS_HELD.with(|held| held.get())
}

/// The registry lock, timed. A `MutexGuard` is `!Send`, so no spawned
/// future can hold one across an `.await` (it wouldn't compile); this adds
/// the slow waits and holds to the log.
struct RegistryGuard<'a> {
    guard: MutexGuard<'a, RegistryDoc>,
    taken: std::time::Instant,
    waited: std::time::Duration,
    caller: &'static std::panic::Location<'static>,
}

#[track_caller]
fn lock_registry(mutex: &Mutex<RegistryDoc>) -> RegistryGuard<'_> {
    let caller = std::panic::Location::caller();
    let asked = std::time::Instant::now();
    let guard = lock(mutex);
    let taken = std::time::Instant::now();
    REGISTRY_LOCKS_HELD.with(|held| held.set(held.get() + 1));
    RegistryGuard { guard, taken, waited: taken - asked, caller }
}

impl std::ops::Deref for RegistryGuard<'_> {
    type Target = RegistryDoc;
    fn deref(&self) -> &RegistryDoc {
        &self.guard
    }
}

impl std::ops::DerefMut for RegistryGuard<'_> {
    fn deref_mut(&mut self) -> &mut RegistryDoc {
        &mut self.guard
    }
}

impl Drop for RegistryGuard<'_> {
    fn drop(&mut self) {
        REGISTRY_LOCKS_HELD.with(|held| held.set(held.get().saturating_sub(1)));
        let held = self.taken.elapsed();
        if held >= SLOW_REGISTRY_LOCK || self.waited >= SLOW_REGISTRY_LOCK {
            tracing::debug!(
                target: "perf",
                what = "registry_lock",
                at = %self.caller,
                held_us = held.as_micros() as u64,
                wait_us = self.waited.as_micros() as u64,
            );
        }
    }
}

/// A chat row's stored harness-native session (see
/// [`WorkspaceHost::chat_harness_session`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredHarnessSession {
    /// Empty = the "do not resume" tombstone.
    pub session_id: String,
    pub cwd: Option<String>,
    /// The harness that minted `session_id`. `None` on rows that predate
    /// the tag.
    pub harness: Option<HarnessId>,
}

#[derive(Clone)]
pub struct WorkspaceHost {
    inner: Arc<WorkspaceHostInner>,
}

/// A [`WorkspaceHost`] that doesn't keep it alive (see `WeakDocHost`).
#[derive(Clone)]
pub(crate) struct WeakWorkspaceHost(Weak<WorkspaceHostInner>);

impl WeakWorkspaceHost {
    pub(crate) fn upgrade(&self) -> Option<WorkspaceHost> {
        self.0.upgrade().map(|inner| WorkspaceHost { inner })
    }
}

impl WorkspaceHost {
    pub(crate) fn downgrade(&self) -> WeakWorkspaceHost {
        WeakWorkspaceHost(Arc::downgrade(&self.inner))
    }

    /// Load (or migrate, or init) the registry, upsert this device's row, start
    /// the change-driven task, and join the edge registry room when configured.
    pub fn open(store: Arc<DocsStore>, config: WorkspaceHostConfig) -> Result<Self, EngineError> {
        let stored = load_registry(&store, &config.device_id)?;
        let mut doc = match stored {
            Some(doc) => doc,
            None => {
                // MIGRATION (instant, one-time): seed from the legacy Loro
                // workspace snapshot when one exists. Seeds are pending upserts
                // with historical HLCs — the overlay serves the full sidebar
                // immediately, the room converges on first join, and any live
                // write beats a migrated value. The legacy snapshot stays on
                // disk for rollback.
                let mut doc = RegistryDoc::new(&config.device_id);
                match store.load_snapshot(WORKSPACE_DOC_ID) {
                    Ok(Some(bytes)) => {
                        let raw = loro::LoroDoc::new();
                        match raw.import(&bytes) {
                            Ok(_) => {
                                let legacy = WorkspaceDoc::from_doc(raw);
                                match legacy.read_all() {
                                    Ok(state) => match doc.seed_from_workspace(&state) {
                                        Ok(rows) => {
                                            tracing::info!(
                                                rows,
                                                "migrated legacy workspace doc into the registry"
                                            );
                                        }
                                        Err(err) => {
                                            tracing::warn!(error = %err, "workspace migration seed failed");
                                        }
                                    },
                                    Err(err) => {
                                        tracing::warn!(error = %err, "legacy workspace read failed; starting empty");
                                    }
                                }
                            }
                            Err(err) => {
                                tracing::warn!(error = %err, "legacy workspace import failed; starting empty");
                            }
                        }
                    }
                    Ok(None) => {}
                    Err(err) => {
                        tracing::warn!(error = %err, "legacy workspace snapshot load failed; starting empty");
                    }
                }
                doc
            }
        };
        // A Local profile never has an edge to ack a pending batch: fold the
        // queue (a pre-fix snapshot's 178k never-acked batches, or this
        // boot's migration seeds) into the local rows and keep folding every
        // write. Otherwise this re-seeds once if local-only writes exist that
        // no server has seen. The boot save below persists the result.
        doc.set_local_only(config.local_only);
        // Destructive-break hygiene: the pre-spaces row stays unreachable.
        store.delete_snapshot(LEGACY_WORKSPACE_DOC_ID).ok();

        // Boot: upsert our own device row. A user-set name (RenameDevice is LWW from
        // any device) survives restarts. The old fallback sentinel is repaired with
        // the platform-resolved name because it was never a user-selected name.
        let now = Utc::now();
        let existing = doc
            .read_devices()?
            .into_iter()
            .find(|d| d.id == config.device_id);
        doc.upsert_device(&Device {
            id: config.device_id.clone(),
            name: device_name_on_boot(
                existing.as_ref().map(|device| device.name.as_str()),
                &config.device_name,
            ),
            platform: config.platform.clone(),
            last_seen_at: Some(now),
            // First registration stamps `createdAt`; restarts keep the original
            // (the Devices page "Added …" fragment).
            created_at: existing.and_then(|d| d.created_at).or(Some(now)),
            // Every boot restamps the running binary's version (fleet staleness
            // on the Devices page; workspace version — same for every crate).
            version: Some(env!("CARGO_PKG_VERSION").to_string()),
            cursor_sdk_version: Some(zeron_harness::CursorHarness::sdk_version().into()),
            capabilities: device_capabilities(),
        })?;

        let state = doc.read_all()?;
        let (chats_tx, _) = watch::channel(state.chats);
        let (devices_tx, _) = watch::channel(state.devices);
        let (sessions_tx, _) = watch::channel(state.sessions);
        let (spaces_tx, _) = watch::channel(state.spaces);
        let preferences = doc.sidebar_preferences();
        let (sidebar_preferences_tx, _) = watch::channel(SidebarPreferencesState {
            revision: 0,
            synced: false,
            initialized: preferences.is_some(),
            sections: preferences
                .as_ref()
                .map(|p| p.sections.clone())
                .unwrap_or_default(),
            pinned_session_ids: preferences
                .map(|preferences| preferences.pinned_session_ids)
                .unwrap_or_default(),
        });
        let (orchestration_tx, _) = watch::channel(doc.read_orchestration());
        let orchestration_published = AtomicU64::new(doc.orchestration_version());
        let (progress_tx, _) = watch::channel(doc.read_progress());
        let (scratchpad_tx, _) = watch::channel(doc.read_scratchpad());
        let (plugin_switches_tx, _) = watch::channel(doc.plugin_switches());
        let (changed_tx, changed_rx) = watch::channel(0u64);
        let edge_less = config.edge.is_none();

        let host = Self {
            inner: Arc::new(WorkspaceHostInner {
                store,
                config,
                reg: Arc::new(Mutex::new(doc)),
                chats_tx,
                devices_tx,
                sessions_tx,
                spaces_tx,
                sidebar_preferences_tx,
                orchestration_tx,
                orchestration_published,
                progress_tx,
                scratchpad_tx,
                plugin_switches_tx,
                room: Mutex::new(None),
                registry_synced_tx: watch::Sender::new(edge_less),
                changed_tx,
                presence_seen: Mutex::new(std::collections::HashMap::new()),
                claimed: Mutex::default(),
                peer_alive: Mutex::new(None),
                presence_watch: Mutex::new(PresenceWatch::default()),
                room_joined_at: std::sync::atomic::AtomicI64::new(0),
                local_unsaved: AtomicBool::new(false),
                registry_base: Mutex::new(None),
                published: Mutex::new(None),
                #[cfg(test)]
                snapshot_saves: std::sync::atomic::AtomicUsize::new(0),
                #[cfg(test)]
                whole_saves: std::sync::atomic::AtomicUsize::new(0),
            }),
        };
        // A name an earlier device already has is numbered now, not after
        // the first change.
        host.inner.dedupe_own_name();
        // Persist immediately: after this boot the migration source is never
        // read again, so the registry snapshot must exist even if the process
        // dies before the first debounced save.
        if let Err(error) = host.inner.persist(true) {
            tracing::warn!(%error, "registry snapshot save failed");
        }
        // Reclaim free pages (a bloated store, or the pages a one-time
        // registry compaction just freed) off the boot path. The store gates
        // the VACUUM on its own thresholds, so ordinary boots only checkpoint.
        let store = host.inner.store.clone();
        tokio::task::spawn_blocking(move || store.reclaim_free_space());
        host.join_room();
        tokio::spawn(workspace_task(Arc::downgrade(&host.inner), changed_rx));
        if host.inner.config.edge.is_some() {
            tokio::spawn(relay_probe_task(Arc::downgrade(&host.inner)));
        }
        Ok(host)
    }

    /// Edge room join — offline-tolerant: a failed join logs and stays local-first.
    fn join_room(&self) {
        let Some(edge) = &self.inner.config.edge else {
            return;
        };
        let org_id = self.inner.config.org_id.clone();
        // Per-dial URL provider: the bearer is re-read on every (re)connect.
        let url = edge.room_url(format!("/registry/{org_id}/ws"));
        self.spawn_join(url, edge.token_changes(), Some(edge.token.clone()));
    }

    /// Test seam: join a registry room at a fixed WebSocket URL without an
    /// `EdgeConfig` — integration tests wire hosts to an in-process mock
    /// server through this. Production always goes through [`Self::join_room`].
    #[doc(hidden)]
    pub fn connect_registry_url(&self, url: &str) {
        self.spawn_join(Arc::new(zeron_sync::StaticUrl(url.to_string())), None, None);
    }

    fn spawn_join(
        &self,
        url: Arc<dyn zeron_sync::UrlProvider>,
        mut token_changes: Option<tokio::sync::watch::Receiver<u64>>,
        token: Option<Arc<dyn zeron_rpc::TokenSource>>,
    ) {
        // A room will ack from here on (the test seam joins edge-less
        // hosts): queue writes again, re-seeding any folded local-only ones.
        self.mutate(|doc| doc.set_local_only(false));
        let org_id = self.inner.config.org_id.clone();
        let reg = self.inner.reg.clone();
        let device_id = self.inner.config.device_id.clone();
        let weak = Arc::downgrade(&self.inner);
        tokio::spawn(async move {
            let mut wake = zeron_sync::wake::subscribe();
            let mut online = zeron_sync::wake::subscribe_online();
            // `RegistryClient` only self-reconnects AFTER a first successful
            // join; an INITIAL failure (a 500 from an overloaded DO, a token
            // racing a refresh, an edge deploy) must not end this task and
            // leave the device offline until an app restart. Retry the first
            // join on a capped, jittered backoff so a transient blip self-heals.
            let mut backoff = JOIN_RETRY_BASE;
            loop {
                if weak.upgrade().is_none() {
                    return; // host dropped
                }
                let tuning = RegistryTuning {
                    probe_quiet: REGISTRY_PROBE_QUIET,
                    ..RegistryTuning::default()
                };
                // Production path (token present): dual transport — the WS
                // dials as before, and a plain-HTTPS pull/push seam derived
                // from the same URL provider bootstraps the doc in ~1 RTT
                // and keeps syncing at backoff cadence when the socket can't
                // connect (airplane-wifi networks strip WS upgrades).
                let result = if token.is_some() {
                    RegistryClient::connect_via_transport(
                        url.clone(),
                        reg.clone(),
                        &device_id,
                        tuning,
                        Arc::new(WsDerivedRegistryTransport::new(url.clone())),
                    )
                    .await
                } else {
                    RegistryClient::connect_via_tuned(url.clone(), reg.clone(), &device_id, tuning)
                        .await
                };
                match result {
                    Ok(client) => {
                        let client = Arc::new(client);
                        client.set_presence(now_ms());
                        let mut events = client.events();
                        if token_revoked(&token).await {
                            return;
                        }
                        let Some(inner) = weak.upgrade() else { return };
                        *lock(&inner.room) = Some(client.clone());
                        inner
                            .room_joined_at
                            .store(now_ms(), std::sync::atomic::Ordering::Relaxed);
                        inner.bump_changed();
                        tracing::info!(org = %org_id, "registry room joined");
                        drop(inner);
                        // The slot is the sole owner. This lets engine-level
                        // revocation close the socket synchronously by taking it.
                        drop(client);
                        // The event pump lives for the client's whole life
                        // (across its self-reconnects); it ends only when the
                        // client is dropped at host teardown.
                        loop {
                            tokio::select! {
                                event = events.recv() => {
                                    let Some(inner) = weak.upgrade() else { return };
                                    if !inner.on_registry_event(event) {
                                        break;
                                    }
                                }
                                _ = token_changed(&mut token_changes) => {
                                    if token_revoked(&token).await {
                                        tracing::info!(org = %org_id,
                                            "registry credentials removed; leaving room");
                                        break;
                                    }
                                }
                            }
                        }
                        if let Some(inner) = weak.upgrade() {
                            *lock(&inner.room) = None;
                        }
                        return;
                    }
                    Err(err) => {
                        tracing::warn!(org = %org_id, error = %err, backoff_ms = backoff.as_millis() as u64,
                            "registry room join failed; retrying");
                    }
                }
                // Drain stale online events so only successes DURING this
                // wait cut it short (our own failed dial doesn't count).
                while online.try_recv().is_ok() {}
                tokio::select! {
                    _ = tokio::time::sleep(backoff + join_retry_jitter()) => {
                        backoff = (backoff * 2).min(JOIN_RETRY_CAP);
                    }
                    _ = wake.recv() => {
                        backoff = JOIN_RETRY_BASE;
                    }
                    _ = online.recv() => {
                        backoff = JOIN_RETRY_BASE;
                    }
                    _ = token_changed(&mut token_changes) => {
                        if token_revoked(&token).await {
                            return;
                        }
                        backoff = JOIN_RETRY_BASE;
                    }
                }
            }
        });
    }

    /// Close the current registry membership before account-scoped state is
    /// drained. The auth signal prevents an in-flight join from replacing it.
    pub fn disconnect_edge(&self) {
        lock(&self.inner.room).take();
    }

    /// Wire the "peer is alive" signal (fresh presence heartbeat) to a callback —
    /// the engine points this at `LinkCache::reset_cooldown`.
    pub fn set_peer_alive_hook(&self, hook: PeerAliveHook) {
        *lock(&self.inner.peer_alive) = Some(hook);
    }

    /// Test seam: write a foreign device row (the relay version gate and the
    /// dial gate read these; production rows arrive via registry sync).
    #[doc(hidden)]
    pub fn upsert_device_row(&self, device: &Device) {
        if let Err(err) = self.mutate(|doc| doc.upsert_device(device)) {
            tracing::warn!(error = %err, "device row upsert failed");
        }
    }

    /// Dial-gate verdict for `LinkCache` (park dials to registry-dark peers).
    /// `Dark` requires positive evidence; every ambiguous state — registry
    /// room down or still in its warm-up window, unknown device, heartbeat in
    /// the gray zone — stays `Unknown`, because a dead registry room (rows
    /// down, relay fine: the 2026-08-18 03:45 incident shape) must never
    /// park the relay. Un-park is presence-driven: heartbeats resume → the
    /// verdict flips and the peer-alive hook clears any dial cooldown.
    /// A deleted device row is positive evidence too: nothing answers there
    /// (a deleted Cloud session's machine was still dialed every few seconds
    /// by everything that targets its chat).
    pub fn peer_liveness(&self, device_id: &str) -> zeron_rpc::PeerLiveness {
        use zeron_rpc::PeerLiveness::{Dark, Live, Unknown};
        if device_id == self.inner.config.device_id {
            return Live;
        }
        if self.read(|doc| doc.device_deleted(device_id)) {
            return Dark;
        }
        let now = now_ms();
        let (connected, live_beat) = {
            let room = lock(&self.inner.room);
            match room.as_ref() {
                Some(room) => (
                    room.stats().connected,
                    room.presence().get(device_id).copied(),
                ),
                None => (false, None),
            }
        };
        if !connected {
            return Unknown;
        }
        let cached = lock(&self.inner.presence_seen).get(device_id).copied();
        match live_beat.into_iter().chain(cached).max() {
            Some(ms) if now.saturating_sub(ms) < PRESENCE_FRESH_MS => Live,
            Some(ms) if now.saturating_sub(ms) >= DIAL_GATE_DARK_MS => Dark,
            Some(_) => Unknown,
            None => {
                // Never heard this device beat. Silence is only evidence once
                // OUR room has been joined long enough to have heard it.
                let joined_at = self
                    .inner
                    .room_joined_at
                    .load(std::sync::atomic::Ordering::Relaxed);
                if joined_at == 0 || now.saturating_sub(joined_at) < DIAL_GATE_WARMUP_MS {
                    return Unknown;
                }
                // Fall back to the durable row: a device whose last stamped
                // sighting is ancient AND which isn't beating now is dark.
                let row_seen = self
                    .read(|doc| doc.read_devices())
                    .ok()
                    .into_iter()
                    .flatten()
                    .find(|d| d.id == device_id)
                    .and_then(|d| d.last_seen_at)
                    .map(|at| at.timestamp_millis());
                match row_seen {
                    Some(ms) if now.saturating_sub(ms) >= DIAL_GATE_DARK_MS => Dark,
                    _ => Unknown,
                }
            }
        }
    }

    pub fn device_id(&self) -> &str {
        &self.inner.config.device_id
    }

    pub fn connected(&self) -> bool {
        lock(&self.inner.room)
            .as_ref()
            .is_some_and(|room| room.stats().connected)
    }

    /// True once this replica has applied a server state this process (WS
    /// hello answer or HTTPS pull) — or when no edge is configured at all
    /// (local-only: the local table IS the whole truth). Destructive repair
    /// (the orphan sweep) gates on this: a replica that has not heard from
    /// the server this boot may be arbitrarily behind (gapped cursor,
    /// pre-heal, offline at boot), and "row absent locally" on such a view
    /// is not evidence of deletion.
    /// Follows [`Self::registry_synced`] (it only ever turns true).
    pub fn watch_registry_synced(&self) -> watch::Receiver<bool> {
        self.inner.registry_synced_tx.subscribe()
    }

    pub fn registry_synced(&self) -> bool {
        if self.inner.config.edge.is_none() {
            return true;
        }
        lock(&self.inner.room)
            .as_ref()
            .is_some_and(|room| room.stats().synced)
    }

    /// Probe the registry room's liveness NOW (window-focus sweep). Probes are
    /// deadline-checked in the client: an unanswered probe tears the session
    /// down for a fresh socket, so a deaf-receiving room (2026-08-04 incident)
    /// heals within seconds of the user looking at the app.
    pub fn probe(&self) {
        if let Some(room) = lock(&self.inner.room).as_ref() {
            room.probe();
        }
    }

    /// Registry room introspection for SyncStatus / `zeron sync`.
    /// `None` = no room yet (edge-less, or the initial join is still retrying).
    pub fn sync_status(&self) -> Option<zeron_sync::RoomStatsSnapshot> {
        lock(&self.inner.room).as_ref().map(|room| room.stats())
    }

    /// The registry room's reconnect posture (next-dial deadline + sticky
    /// last failure) for the connectivity stream. `None` = no room yet.
    pub fn reconnect_state(&self) -> Option<zeron_sync::ReconnectState> {
        lock(&self.inner.room)
            .as_ref()
            .map(|room| room.reconnect_state())
    }

    /// Whether this engine was configured with edge transports at all
    /// (`false` = local profile: connectivity is `Disabled`, hide the pill).
    pub fn edge_expected(&self) -> bool {
        self.inner.config.edge.is_some()
    }

    /// The edge this workspace syncs through (`None` = local/offline profile)
    /// — also where account-scoped HTTP calls (Cloud, vault) go.
    pub fn edge(&self) -> Option<&EdgeConfig> {
        self.inner.config.edge.as_ref()
    }

    /// The workspace org (`ws3/{orgId}/…` rooms, `/cloud/{orgId}` routes).
    pub fn org_id(&self) -> &str {
        &self.inner.config.org_id
    }

    // ── registry access helpers ─────────────────────────────────────────────

    /// Run a mutation under the registry lock, then wake the publish/persist
    /// task and push the write to the room.
    #[track_caller]
    fn mutate<R>(&self, f: impl FnOnce(&mut RegistryDoc) -> R) -> R {
        let result = f(&mut lock_registry(&self.inner.reg));
        self.inner.local_unsaved.store(true, Ordering::Release);
        self.inner.bump_changed();
        if let Some(room) = lock(&self.inner.room).as_ref() {
            room.nudge();
        }
        result
    }

    #[track_caller]
    fn read<R>(&self, f: impl FnOnce(&RegistryDoc) -> R) -> R {
        f(&lock_registry(&self.inner.reg))
    }

    /// The chat row as currently known (overlay view).
    pub fn chat(&self, chat_id: &str) -> Result<Option<Chat>, EngineError> {
        Ok(self.read(|doc| doc.chat(chat_id))?)
    }

    /// Whether `chat_id`'s parent is unknown here yet: this host claimed its
    /// row for a command that arrived first ([`Self::claim_chat`]), and its
    /// `createChat` hasn't landed ([`RegistryDoc::chat_parent_recorded`]).
    pub fn parent_unknown(&self, chat_id: &str) -> bool {
        lock(&self.inner.claimed).contains(chat_id)
            && !self.read(|doc| doc.chat_parent_recorded(chat_id))
    }

    /// The space row as currently known (overlay view).
    pub fn space(&self, space_id: &str) -> Result<Option<Space>, EngineError> {
        Ok(self.read(|doc| doc.space(space_id))?)
    }

    pub fn read_chats(&self) -> Result<Vec<Chat>, EngineError> {
        Ok(self.read(|doc| doc.read_chats())?)
    }

    pub fn read_devices(&self) -> Result<Vec<Device>, EngineError> {
        Ok(self.read(|doc| doc.read_devices())?)
    }

    pub fn read_sessions(&self) -> Result<Vec<Session>, EngineError> {
        Ok(self.read(|doc| doc.read_sessions())?)
    }

    /// How the person runs `harness` on Cloud (Settings → Providers, Cloud):
    /// the account's choices, which every Cloud machine follows.
    pub fn cloud_agent_choices(&self, harness: HarnessId) -> zeron_doc::CloudAgentChoices {
        self.read(|doc| doc.cloud_agent_choices(harness.as_str()))
    }

    /// Make one of `harness`'s choices on Cloud, for every Cloud machine (a
    /// person's device's to make: the room refuses a Cloud runner's).
    pub fn set_cloud_agent_choice(&self, harness: HarnessId, choice: zeron_doc::CloudAgentChoice, on: bool) {
        self.mutate(|doc| doc.set_cloud_agent_choice(harness.as_str(), choice, on));
    }

    pub fn change_sidebar_pin(
        &self,
        change: &zeron_proto::SidebarPinChange,
    ) -> Result<(), EngineError> {
        let synced = self.sync_status().is_some_and(|status| status.synced);
        self.mutate(|doc| {
            if self.edge_expected() && !synced && doc.sidebar_preferences().is_none() {
                return Err(EngineError::Other("Pins are still syncing".into()));
            }
            Ok(doc.change_sidebar_pin(change)?)
        })?;
        if matches!(
            change,
            zeron_proto::SidebarPinChange::Section {
                change: zeron_proto::SidebarSectionChange::Import { .. }
            }
        ) {
            // The UI removes its legacy copy only after this acknowledgement:
            // a whole save, which every build reads.
            self.inner.persist(true)?;
        }
        Ok(())
    }

    // ── orchestration rows (crate::orchestration) ───────────────────────────

    /// Orchestration as the registry holds it now.
    #[track_caller]
    pub fn orchestration_state(&self) -> zeron_proto::orchestration::OrchestrationState {
        self.read(|doc| doc.read_orchestration())
    }

    /// `f` of the orchestration rows without waiting on the registry lock:
    /// the published value when it's current, or while the lock is busy (a
    /// save, a publish); read now only when the lock is free and the value
    /// is behind. For scans whose writes read the rows again under the lock.
    /// `f` must be quick (it runs with the watch value borrowed).
    pub fn scan_orchestration<R>(
        &self,
        f: impl FnOnce(&zeron_proto::orchestration::OrchestrationState) -> R,
    ) -> R {
        let fresh = match self.inner.reg.try_lock() {
            Ok(doc) if doc.orchestration_version() != self.inner.orchestration_published.load(Ordering::Acquire) => {
                Some(doc.read_orchestration())
            }
            Ok(_) => None,
            Err(std::sync::TryLockError::Poisoned(poisoned)) => Some(poisoned.into_inner().read_orchestration()),
            Err(std::sync::TryLockError::WouldBlock) => None,
        };
        match fresh {
            Some(state) => f(&state),
            None => f(&self.inner.orchestration_tx.borrow()),
        }
    }

    /// Registry rows per kind and pending ops (introspection: the engine's
    /// `perf` stats line).
    /// How many times rows of `kind` changed here (tests: nothing written).
    #[cfg(test)]
    pub(crate) fn kind_version(&self, kind: &str) -> u64 {
        self.read(|doc| doc.kind_version(kind))
    }

    pub(crate) fn registry_stats(&self) -> (Vec<(String, usize)>, usize) {
        self.read(|doc| (doc.row_counts(), doc.pending_ops_len()))
    }

    /// Orchestration, republished on every change (not coalesced: see
    /// `Orchestration::subscribe`).
    pub fn watch_orchestration_rows(
        &self,
    ) -> watch::Receiver<zeron_proto::orchestration::OrchestrationState> {
        self.inner.orchestration_tx.subscribe()
    }

    /// Every chat's progress row, republished on every change (not
    /// coalesced: see `orchestration::progress::stream`).
    pub fn watch_progress_rows(&self) -> watch::Receiver<Vec<zeron_proto::orchestration::Progress>> {
        self.inner.progress_tx.subscribe()
    }

    /// The Scratchpad and its history, republished on every change.
    pub fn watch_scratchpad(&self) -> watch::Receiver<zeron_proto::scratchpad::ScratchpadState> {
        self.inner.scratchpad_tx.subscribe()
    }

    /// The account's plugin switches (`pluginSwitches` rows) by plugin id,
    /// republished when one changes here or lands from another device.
    pub fn watch_plugin_switches(&self) -> watch::Receiver<std::collections::BTreeMap<String, bool>> {
        self.inner.plugin_switches_tx.subscribe()
    }

    /// The account's switch for plugin `id`, as the registry holds it now.
    pub fn plugin_switch(&self, id: &str) -> Option<bool> {
        self.read(|doc| doc.plugin_switch(id))
    }

    /// Advertise orchestration's device capabilities on this device's row
    /// (`on`), or take them off: other devices route orchestration work
    /// only to a device that advertises them. Written only when it changes.
    pub fn set_orchestration_capabilities(&self, on: bool) -> Result<bool, EngineError> {
        let me = self.inner.config.device_id.clone();
        let wanted = |current: &[String]| {
            let mut next = crate::orchestration::switch::capabilities(current.to_vec(), false);
            if on {
                next.extend(crate::orchestration::switch::CAPABILITIES.iter().map(|c| (*c).to_owned()));
            }
            next
        };
        let Some(device) = self.read_devices()?.into_iter().find(|d| d.id == me) else { return Ok(false) };
        if wanted(&device.capabilities) == device.capabilities {
            return Ok(false);
        }
        self.mutate(|doc| -> Result<(), zeron_doc::DocError> {
            let Some(mut device) = doc.read_devices()?.into_iter().find(|d| d.id == me) else { return Ok(()) };
            device.capabilities = wanted(&device.capabilities);
            doc.upsert_device(&device)
        })?;
        Ok(true)
    }

    /// Set plugin `id`'s switch for the whole account (synced). Published
    /// to [`Self::watch_plugin_switches`] at once, not at the next publish.
    pub fn set_plugin_switch(&self, id: &str, on: bool) -> Result<bool, EngineError> {
        let (written, switches) = self.mutate(|doc| {
            doc.set_plugin_switch(id, on).map(|written| (written, doc.plugin_switches()))
        })?;
        publish_if_changed(&self.inner.plugin_switches_tx, switches);
        Ok(written)
    }

    /// Whether this engine runs a Cloud session's machine (whose registry
    /// writes are limited to the rows it hosts).
    pub fn is_cloud(&self) -> bool {
        self.inner.config.platform == zeron_proto::CLOUD_PLATFORM
    }

    /// Read orchestration rows under the registry lock.
    #[track_caller]
    pub fn read_orchestration_with<R>(&self, f: impl FnOnce(&RegistryDoc) -> R) -> R {
        self.read(f)
    }

    /// Change orchestration rows under the registry lock (a read and the
    /// write it decides are one step), then publish and push.
    #[track_caller]
    pub fn write_orchestration<R>(&self, f: impl FnOnce(&mut RegistryDoc) -> R) -> R {
        self.mutate(f)
    }

    /// Put a chat in an orchestrator's crew (`parent` = the orchestrator's
    /// chat, kind crew) or take it out (`None`: top-level again). `false`
    /// when no such chat.
    pub fn set_chat_parent(
        &self,
        chat_id: &str,
        parent: Option<(&str, zeron_proto::ChildKind)>,
    ) -> Result<bool, EngineError> {
        Ok(self.mutate(|doc| doc.set_chat_parent(chat_id, parent))?)
    }

    // ── watches (WatchChats / WatchDevices / merged WatchSessions) ──────────

    pub fn watch_chats(&self) -> watch::Receiver<Vec<Chat>> {
        self.inner.chats_tx.subscribe()
    }

    pub fn watch_devices(&self) -> watch::Receiver<Vec<Device>> {
        self.inner.devices_tx.subscribe()
    }

    /// Raw workspace session-status rows (all devices').
    pub fn watch_session_rows(&self) -> watch::Receiver<Vec<Session>> {
        self.inner.sessions_tx.subscribe()
    }

    pub fn watch_spaces(&self) -> watch::Receiver<Vec<Space>> {
        self.inner.spaces_tx.subscribe()
    }

    pub fn watch_sidebar_preferences(&self) -> watch::Receiver<SidebarPreferencesState> {
        self.inner.sidebar_preferences_tx.subscribe()
    }

    /// Mutation acknowledgements and watches share the same ordered revision.
    pub fn sidebar_preferences_snapshot(&self) -> SidebarPreferencesState {
        let synced = self.sync_status().is_some_and(|status| status.synced);
        let doc = lock_registry(&self.inner.reg);
        self.inner.publish_sidebar_preferences(&doc, synced);
        self.inner.sidebar_preferences_tx.borrow().clone()
    }

    /// [`Self::merged_sessions_watch`], as it stands.
    pub fn merged_sessions(&self, local: &watch::Receiver<Vec<Session>>) -> Vec<Session> {
        merge_sessions(
            &self.inner.config.device_id,
            &self.inner.sessions_tx.borrow(),
            &local.borrow(),
        )
    }

    /// WatchSessions source: remote devices' rows from the registry merged with
    /// this engine's live status watch (the local view is fresher for our own runs).
    pub fn merged_sessions_watch(
        &self,
        local: watch::Receiver<Vec<Session>>,
    ) -> watch::Receiver<Vec<Session>> {
        let mut rows = self.watch_session_rows();
        let mut local = local;
        let device_id = self.inner.config.device_id.clone();
        let (tx, rx) = watch::channel(merge_sessions(&device_id, &rows.borrow(), &local.borrow()));
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    changed = rows.changed() => if changed.is_err() { break },
                    changed = local.changed() => if changed.is_err() { break },
                }
                let merged = merge_sessions(
                    &device_id,
                    &rows.borrow_and_update(),
                    &local.borrow_and_update(),
                );
                if tx.send(merged).is_err() {
                    break; // no receivers left
                }
            }
        });
        rx
    }

    // ── chat ownership ──────────────────────────────────────────────────────

    /// Whether the chat's row was deleted (on any device). A chat whose row
    /// hasn't synced in yet is not.
    pub fn chat_deleted(&self, chat_id: &str) -> bool {
        self.read(|doc| doc.chat_deleted(chat_id))
    }

    /// Writer discipline: the chat's host is its row's `deviceId`. Unknown chats
    /// are claimable — the first run command claims them via [`Self::claim_chat`].
    pub fn is_host(&self, chat_id: &str) -> bool {
        match self.read(|doc| doc.chat(chat_id)) {
            Ok(Some(chat)) => chat.device_id == self.inner.config.device_id,
            Ok(None) => true,
            Err(err) => {
                tracing::warn!(chat = %chat_id, error = %err, "registry chat read failed");
                true
            }
        }
    }

    /// Claim-on-first-command: create the chat row under OUR device id when a run
    /// command arrives for a chat with no row yet. No-op when the row exists.
    ///
    /// The claim is a PARTIAL row write (identity/cwd/space only): the command
    /// plane is nudged and outruns the registry channel, so the client's
    /// `createChat` for the same chat routinely arrives AFTER the claim with
    /// older clocks — fields the claim never wrote (`config`, `title`) must
    /// still land then.
    ///
    /// Resolve project cwd claims to a space. A projectless target (`~` from
    /// older clients, or a scratch folder) mints no project when the run
    /// outruns createChat on the registry channel; the new row gets its own
    /// scratch folder either way.
    pub fn claim_chat(&self, chat_id: &str, cwd: Option<&str>) -> Result<(), EngineError> {
        if self.read(|doc| doc.chat(chat_id))?.is_some() {
            return Ok(());
        }
        // A deleted chat isn't unclaimed: a newer write would bring its row
        // back (the last words of a run ended by the delete).
        if self.chat_deleted(chat_id) {
            return Ok(());
        }
        let now = Utc::now();
        let (cwd, space_id) = match cwd {
            Some(cwd) if projectless::is_projectless_cwd(Some(cwd)) => {
                (Some(new_projectless_cwd(chat_id, Some(cwd), now)), None)
            }
            Some(cwd) => (Some(cwd.to_string()), Some(self.space_for_path(cwd)?)),
            None => (None, None),
        };
        self.mutate(|doc| doc.claim_chat(chat_id, cwd.as_deref(), space_id.as_deref(), now));
        lock(&self.inner.claimed).insert(chat_id.to_owned());
        Ok(())
    }

    /// An own-device space whose path matches, else one at the path's parent
    /// checkout root, else a freshly created one at that root.
    ///
    /// A linked-worktree cwd resolves to the checkout root FIRST: claiming at
    /// the worktree path itself minted a phantom sidebar space named after the
    /// worktree folder ("clever-ember") next to the project's real space.
    fn space_for_path(&self, path: &str) -> Result<String, EngineError> {
        let device_id = &self.inner.config.device_id;
        let spaces = self.read(|doc| doc.read_spaces())?;
        if let Some(space) = spaces
            .iter()
            .find(|s| s.device_id == *device_id && s.path == path)
        {
            return Ok(space.id.clone());
        }
        let root = linked_worktree_root(std::path::Path::new(path));
        if let Some(root) = root.as_deref()
            && let Some(space) = spaces.iter().find(|s| {
                s.device_id == *device_id
                    && (s.path == root || same_file::is_same_file(&s.path, root).unwrap_or(false))
            })
        {
            return Ok(space.id.clone());
        }
        let space = Space {
            id: crate::new_id(),
            device_id: device_id.clone(),
            path: root.unwrap_or_else(|| path.to_string()),
            name: None,
            git_detected: false,
            git_checked_at: None,
            checkout_id: None,
            repository_id: None,
            github_repo: None,
            icon: None,
            created_at: Utc::now(),
        };
        self.mutate(|doc| doc.upsert_space(&space))?;
        Ok(space.id)
    }

    /// The chat's configured harness/model row, when present (RunRequest harness
    /// selection; callers fall back to the engine default).
    pub fn chat_config(&self, chat_id: &str) -> Option<ChatConfig> {
        match self.read(|doc| doc.chat(chat_id)) {
            Ok(chat) => chat.and_then(|c| c.config),
            Err(err) => {
                tracing::warn!(chat = %chat_id, error = %err, "registry chat read failed");
                None
            }
        }
    }

    // ── host-side row writes ────────────────────────────────────────────────

    /// Sidebar freshness on message persist: preview = first 120 chars of the last
    /// message's text. Claims the row first so a pre-workspace chat gains one.
    pub fn note_message(&self, chat_id: &str, text: &str) {
        // Annotation tokens carry their element as hex; previews read the label.
        let text = zeron_proto::annotation::annotation_display(text);
        let preview: String = text.chars().take(120).collect();
        let result = self.claim_chat(chat_id, None).and_then(|_| {
            self.mutate(|doc| doc.set_chat_last_message(chat_id, &preview, Utc::now()))
                .map_err(EngineError::from)
        });
        if let Err(err) = result {
            tracing::warn!(chat = %chat_id, error = %err, "registry last-message write failed");
        }
    }

    /// Resume continuity: stamp the chat row with the harness-native session id
    /// of its latest run and the cwd it was created under. An empty `session_id`
    /// tombstones the row ("do not resume" after a rejected resume). Best-effort:
    /// a missing chat row (claim happens on first command) just returns.
    ///
    /// `harness` names the provider that minted `session_id`: an id is only
    /// meaningful to that harness, and resume checks the tag.
    pub fn set_chat_harness_session(
        &self,
        chat_id: &str,
        session_id: &str,
        cwd: &str,
        harness: Option<HarnessId>,
    ) {
        let slug = harness.map(HarnessId::as_str);
        match self.mutate(|doc| doc.set_chat_harness_session(chat_id, session_id, cwd, slug)) {
            Ok(_) => {}
            Err(err) => {
                tracing::warn!(chat = %chat_id, error = %err, "registry harness-session write failed");
            }
        }
    }

    /// The chat row's stored harness session, if stamped. The empty-string
    /// tombstone passes through — callers must treat it as "explicitly no
    /// resume" (and must NOT fall back to older sources).
    pub fn chat_harness_session(&self, chat_id: &str) -> Option<StoredHarnessSession> {
        match self.read(|doc| doc.chat(chat_id)) {
            Ok(chat) => {
                let chat = chat?;
                let id = chat.harness_session_id?;
                Some(StoredHarnessSession {
                    session_id: id,
                    cwd: chat.harness_session_cwd,
                    harness: chat
                        .harness_session_harness
                        .as_deref()
                        .and_then(HarnessId::from_slug),
                })
            }
            Err(err) => {
                tracing::warn!(chat = %chat_id, error = %err, "registry chat read failed");
                None
            }
        }
    }

    /// Session-status row upsert (sessions engine transitions land here too, in
    /// addition to the local watch channel).
    pub fn record_session(&self, session: &Session) {
        // (A deleted chat's run settling: its status row went with the chat.)
        if self.chat_deleted(&session.chat_id) {
            return;
        }
        if let Err(err) = self.mutate(|doc| doc.upsert_session(session)) {
            tracing::warn!(chat = %session.chat_id, error = %err, "registry session write failed");
        }
    }

    // ── Mutate surface (LWW writes accepted from any device) ────────────────

    /// Create a chat, usually *in a project*: the project fixes the host device
    /// and base cwd (`cwd` override = an isolated-worktree path). With no
    /// `space_id` the chat is project-less: `device_id` picks the host and the
    /// cwd defaults to the chat's own scratch folder (expanded and created
    /// host-side when the run spawns).
    pub fn create_chat(
        &self,
        chat_id: &str,
        space_id: Option<&str>,
        device_id: Option<&str>,
        config: Option<ChatConfig>,
        cwd: Option<String>,
    ) -> Result<(), EngineError> {
        self.create_chat_with_parent(chat_id, space_id, device_id, config, cwd, None)
    }

    /// [`create_chat`](Self::create_chat) recording the creating chat
    /// (`parentChatId`) — the Zeron MCP's orchestration link.
    pub fn create_chat_with_parent(
        &self,
        chat_id: &str,
        space_id: Option<&str>,
        device_id: Option<&str>,
        config: Option<ChatConfig>,
        cwd: Option<String>,
        parent_chat_id: Option<String>,
    ) -> Result<(), EngineError> {
        self.create_chat_hosted(
            chat_id,
            space_id,
            device_id,
            None,
            config,
            cwd,
            parent_chat_id,
            None,
        )
    }

    /// [`create_chat_with_parent`](Self::create_chat_with_parent) with an
    /// explicit host: a chat run on Cloud is hosted by its session device,
    /// not the device owning the project's folder, nor (for a side chat of a
    /// Cloud chat with no project) the device that asked. `host: None` keeps
    /// the project's owner, or the named device.
    #[allow(clippy::too_many_arguments)]
    pub fn create_chat_hosted(
        &self,
        chat_id: &str,
        space_id: Option<&str>,
        device_id: Option<&str>,
        host: Option<&str>,
        config: Option<ChatConfig>,
        cwd: Option<String>,
        parent_chat_id: Option<String>,
        child_kind: Option<zeron_proto::ChildKind>,
    ) -> Result<(), EngineError> {
        self.create_chat_titled(chat_id, space_id, device_id, host, config, cwd, parent_chat_id, child_kind, None)
    }

    /// [`create_chat_hosted`](Self::create_chat_hosted) with the chat's
    /// title on its row from the first write: a chat named by whoever
    /// created it (a crew thread, an agent's `create_chat`) is never seen
    /// untitled, by the Map, the sidebar or a peer. A blank title is none.
    #[allow(clippy::too_many_arguments)]
    pub fn create_chat_titled(
        &self,
        chat_id: &str,
        space_id: Option<&str>,
        device_id: Option<&str>,
        host: Option<&str>,
        config: Option<ChatConfig>,
        cwd: Option<String>,
        parent_chat_id: Option<String>,
        child_kind: Option<zeron_proto::ChildKind>,
        title: Option<&str>,
    ) -> Result<(), EngineError> {
        if self.read(|doc| doc.chat(chat_id))?.is_some() {
            return Ok(()); // idempotent: optimistic client retries never duplicate
        }
        let space = match space_id {
            Some(space_id) => match self.read(|doc| doc.space(space_id))? {
                Some(space) => Some(space),
                None => return Err(EngineError::Other(format!("no such space: {space_id}"))),
            },
            None => None,
        };
        let host_device = match (&space, device_id, host) {
            // An explicit host always wins: a side chat of a Cloud chat runs
            // on that machine, never on the computer that asked for it.
            (_, _, Some(host)) => host.to_string(),
            (Some(space), _, None) => space.device_id.clone(),
            (None, Some(device_id), _) => device_id.to_string(),
            (None, None, _) => {
                return Err(EngineError::Other(
                    "createChat needs a spaceId or a deviceId".into(),
                ));
            }
        };
        let created_at = Utc::now();
        let cwd = match &space {
            Some(space) => cwd.unwrap_or_else(|| space.path.clone()),
            None if projectless::is_projectless_cwd(cwd.as_deref()) => {
                if self.hosts_scratch_folders(&host_device)? {
                    new_projectless_cwd(chat_id, cwd.as_deref(), created_at)
                } else {
                    "~".to_string()
                }
            }
            None => cwd.unwrap_or_default(),
        };
        let parent = parent_chat_id.filter(|p| !p.trim().is_empty());
        self.mutate(|doc| {
            doc.upsert_chat(&Chat {
                id: chat_id.to_string(),
                device_id: host_device.clone(),
                title: title.map(str::trim).filter(|t| !t.is_empty()).map(str::to_owned),
                archived: false,
                cwd: Some(cwd),
                branch: None,
                checkout_id: None,
                source_context: None,
                config,
                last_message_preview: None,
                last_message_at: None,
                created_at: Utc::now(),
                harness_session_id: None,
                // Born on chat2: a brand-new chat has an empty doc — nothing
                // to seed, no migration race to lose. Only pre-existing chats
                // go through the seed+flip path (the host migration sweep).
                room_gen: Some(2),
                harness_session_cwd: None,
                harness_session_harness: None,
                space_id: space.as_ref().map(|s| s.id.clone()),
                last_seen_at: None,
                // (What a child is to its parent: only a child has a kind.)
                child_kind: child_kind.filter(|_| parent.is_some()),
                parent_chat_id: parent,
                sleep: None,
                started_by: None,
            })
        })?;
        Ok(())
    }

    /// Whether `device_id` creates scratch folders for projectless chats: this
    /// engine does; a peer must advertise it (older hosts only expand `~`).
    fn hosts_scratch_folders(&self, device_id: &str) -> Result<bool, EngineError> {
        if device_id == self.inner.config.device_id {
            return Ok(true);
        }
        Ok(self.read_devices()?.iter().any(|device| {
            device.id == device_id
                && device
                    .capabilities
                    .iter()
                    .any(|c| c == zeron_proto::capabilities::PROJECTLESS_SCRATCH_V1)
        }))
    }

    // ── spaces (Mutate surface + owner stamps) ──────────────────────────────

    /// Create a space (any device). Idempotent by id; a live duplicate of the
    /// same `(deviceId, path)` is a no-op backstop (the UI reuses via
    /// WatchSpaces). `git_detected` is seeded from the picker's FolderEntry;
    /// the owning device's SpacesSync re-verifies.
    pub fn create_space(
        &self,
        space_id: &str,
        device_id: &str,
        path: &str,
        name: Option<String>,
        git_detected: bool,
    ) -> Result<(), EngineError> {
        let spaces = self.read(|doc| doc.read_spaces())?;
        if spaces
            .iter()
            .any(|s| s.id == space_id || (s.device_id == device_id && s.path == path))
        {
            return Ok(());
        }
        self.mutate(|doc| {
            doc.upsert_space(&Space {
                id: space_id.to_string(),
                device_id: device_id.to_string(),
                path: path.to_string(),
                name,
                git_detected,
                git_checked_at: None,
                checkout_id: None,
                repository_id: None,
                github_repo: None,
                icon: None,
                created_at: Utc::now(),
            })
        })?;
        Ok(())
    }

    /// A project that lives only on Cloud: owned by the logical Cloud device
    /// (which has no engine to stamp it), so its GitHub repository is set
    /// here. Every session in it runs on a Cloud machine cloning that
    /// repository. Idempotent like [`Self::create_space`]; also a no-op when
    /// Cloud already has a project for the repository.
    pub fn create_cloud_space(
        &self,
        space_id: &str,
        device_id: &str,
        path: &str,
        name: Option<String>,
        github_repo: &str,
    ) -> Result<(), EngineError> {
        if !device_id.starts_with(zeron_proto::CLOUD_DEVICE_PREFIX) {
            return Err(EngineError::Other(
                "Only Cloud projects name their repository.".into(),
            ));
        }
        let spaces = self.read(|doc| doc.read_spaces())?;
        if spaces.iter().any(|s| {
            s.id == space_id
                || (s.device_id == device_id
                    && (s.path == path
                        || s.github_repo
                            .as_deref()
                            .is_some_and(|repo| repo.eq_ignore_ascii_case(github_repo))))
        }) {
            return Ok(());
        }
        self.mutate(|doc| {
            doc.upsert_space(&Space {
                id: space_id.to_string(),
                device_id: device_id.to_string(),
                path: path.to_string(),
                name,
                git_detected: true,
                git_checked_at: Some(Utc::now()),
                checkout_id: None,
                // Groups with the clones of the repository on other devices.
                repository_id: Some(zeron_proto::view::cloud_repository_id(&spaces, github_repo)),
                github_repo: Some(github_repo.to_string()),
                icon: None,
                created_at: Utc::now(),
            })
        })?;
        Ok(())
    }

    pub fn rename_space(&self, space_id: &str, name: Option<&str>) -> Result<bool, EngineError> {
        Ok(self.mutate(|doc| doc.rename_space(space_id, name))?)
    }

    pub fn set_space_icon(&self, space_id: &str, icon: Option<&zeron_proto::SpaceIcon>) -> Result<bool, EngineError> {
        Ok(self.mutate(|doc| doc.set_space_icon(space_id, icon))?)
    }

    /// Hard-delete a space and its chats (registry cascade — one atomic batch).
    /// The caller (rpc layer) tears down live runs / doc-host handles for the
    /// returned chat ids.
    pub fn delete_space(&self, space_id: &str) -> Result<DeletedSpace, EngineError> {
        Ok(self.mutate(|doc| doc.delete_space(space_id))?)
    }

    /// A chat put to sleep until `until` (any device; `None` wakes it).
    pub fn set_chat_sleep(
        &self,
        chat_id: &str,
        until: Option<chrono::DateTime<Utc>>,
    ) -> Result<bool, EngineError> {
        Ok(self.mutate(|doc| doc.set_chat_sleep(chat_id, until, Utc::now()))?)
    }

    /// A sleeping chat woken early (its host saw it start asking for the
    /// person, or fail). `false` when it wasn't asleep.
    pub fn wake_chat(&self, chat_id: &str, at: chrono::DateTime<Utc>) -> Result<bool, EngineError> {
        Ok(self.mutate(|doc| doc.wake_chat(chat_id, at))?)
    }

    /// Synced seen marker (any device; LWW + monotonic guard in the doc layer).
    pub fn mark_chat_seen(
        &self,
        chat_id: &str,
        at: chrono::DateTime<Utc>,
    ) -> Result<bool, EngineError> {
        Ok(self.mutate(|doc| doc.set_chat_seen(chat_id, at))?)
    }

    /// Owner-only git stamp (SpacesSync). Refuses rows owned by another device.
    pub fn set_space_git(
        &self,
        space_id: &str,
        detected: bool,
        checkout_id: Option<&str>,
        repository_id: Option<&str>,
        github_repo: Option<&str>,
    ) -> Result<bool, EngineError> {
        match self.read(|doc| doc.space(space_id))? {
            Some(space) if space.device_id == self.inner.config.device_id => {
                Ok(self.mutate(|doc| {
                    doc.set_space_git(
                        space_id,
                        detected,
                        checkout_id,
                        repository_id,
                        github_repo,
                        Utc::now(),
                    )
                })?)
            }
            Some(space) => {
                tracing::warn!(
                    space = %space_id, owner = %space.device_id,
                    "refusing git stamp on space owned by another device"
                );
                Ok(false)
            }
            None => Ok(false),
        }
    }

    /// Cloud projects of `github_repo` that still carry another identity
    /// than `repository_id` (a full clone's `commit:<root>`) take it, so they
    /// group with this device's clone. Cloud projects have no engine of their
    /// own to stamp them; only ever toward the commit form, so a shallow clone
    /// elsewhere (remote form) can't flip them back. Returns how many moved.
    pub fn align_cloud_spaces(
        &self,
        github_repo: &str,
        repository_id: &str,
    ) -> Result<usize, EngineError> {
        if !repository_id.starts_with("commit:") || repository_id["commit:".len()..].contains(':') {
            return Ok(0);
        }
        let stale: Vec<Space> = self
            .read(|doc| doc.read_spaces())?
            .into_iter()
            .filter(|s| s.device_id.starts_with(zeron_proto::CLOUD_DEVICE_PREFIX))
            .filter(|s| {
                s.github_repo
                    .as_deref()
                    .is_some_and(|repo| repo.eq_ignore_ascii_case(github_repo))
            })
            .filter(|s| {
                s.repository_id.as_deref() != Some(repository_id)
                    && !s
                        .repository_id
                        .as_deref()
                        .is_some_and(|id| id.starts_with("commit:"))
            })
            .collect();
        if stale.is_empty() {
            return Ok(0);
        }
        self.mutate(|doc| {
            for space in &stale {
                doc.set_space_git(
                    &space.id,
                    space.git_detected,
                    space.checkout_id.as_deref(),
                    Some(repository_id),
                    space.github_repo.as_deref(),
                    space.git_checked_at.unwrap_or_else(Utc::now),
                )?;
            }
            Ok::<_, zeron_doc::DocError>(true)
        })?;
        Ok(stale.len())
    }

    pub fn read_spaces(&self) -> Result<Vec<Space>, EngineError> {
        Ok(self.read(|doc| doc.read_spaces())?)
    }

    pub fn rename_chat(&self, chat_id: &str, title: &str) -> Result<bool, EngineError> {
        Ok(self.mutate(|doc| doc.rename_chat(chat_id, title))?)
    }

    /// Backdate a chat's activity timestamps (epoch ms). Returns false when
    /// the chat doesn't exist.
    pub fn set_chat_activity(
        &self,
        chat_id: &str,
        last_message_at: Option<i64>,
        created_at: Option<i64>,
    ) -> Result<bool, EngineError> {
        // Only these fields: a whole-row write would put this device's copy of
        // the rest back with a newer clock, the generation included.
        Ok(self.mutate(|doc| doc.set_chat_activity(chat_id, last_message_at, created_at))?)
    }

    /// Re-home a chat to another device (tooling/seeds; a future device
    /// migration flow will drive this). Returns false when the chat doesn't
    /// exist.
    pub fn set_chat_host(&self, chat_id: &str, device_id: &str) -> Result<bool, EngineError> {
        Ok(self.mutate(|doc| doc.set_chat_host(chat_id, device_id))?)
    }

    /// Upsert a chat row copied verbatim from another profile (local→synced
    /// import). Same write path as every live mutation, so the row persists
    /// and pushes like any other; the caller fixes `room_gen` beforehand.
    pub fn import_chat_row(&self, chat: &Chat) -> Result<(), EngineError> {
        Ok(self.mutate(|doc| doc.upsert_chat(chat))?)
    }

    /// Upsert a space row copied verbatim from another profile (local→synced
    /// import).
    pub fn import_space_row(&self, space: &Space) -> Result<(), EngineError> {
        Ok(self.mutate(|doc| doc.upsert_space(space))?)
    }

    /// Flip the chat's sync room generation (docs/chat2-sync.md M2) — the
    /// host calls this in the same breath as seeding the chat2 checkpoint.
    pub fn set_chat_room_gen(&self, chat_id: &str, room_gen: u32) -> Result<bool, EngineError> {
        Ok(self.mutate(|doc| doc.set_chat_room_gen(chat_id, room_gen))?)
    }

    pub fn set_chat_archived(&self, chat_id: &str, archived: bool) -> Result<bool, EngineError> {
        Ok(self.mutate(|doc| doc.set_chat_archived(chat_id, archived))?)
    }

    /// LWW full-config replace on the chat row (zeron `SetChatConfig` — the
    /// composer's mid-session model/reasoning/options changes). Returns false
    /// when the chat doesn't exist.
    pub fn set_chat_config(&self, chat_id: &str, config: &ChatConfig) -> Result<bool, EngineError> {
        Ok(self.mutate(|doc| doc.set_chat_config(chat_id, config))?)
    }

    /// Tombstone: removes the chats (and session-status) row; the per-chat session
    /// doc remains untouched.
    pub fn delete_chat(&self, chat_id: &str) -> Result<bool, EngineError> {
        Ok(self.mutate(|doc| doc.delete_chat(chat_id))?)
    }

    pub fn rename_device(&self, device_id: &str, name: &str) -> Result<bool, EngineError> {
        Ok(self.mutate(|doc| doc.rename_device(device_id, name))?)
    }

    /// Another device removed from the account: its row tombstoned (see
    /// `RegistryDoc::delete_device`). The rpc layer refuses this device and
    /// one that's online; `false` when it was already gone.
    pub fn delete_device(&self, device_id: &str) -> Result<bool, EngineError> {
        Ok(self.mutate(|doc| doc.delete_device(device_id))?)
    }

    // ── git metadata (diff-sync host writes) ────────────────────────────────

    /// HEAD-watcher reconciliation: the branch checked out at the chat's cwd.
    pub fn set_chat_branch(&self, chat_id: &str, branch: &str) -> Result<bool, EngineError> {
        Ok(self.mutate(|doc| doc.set_chat_branch(chat_id, branch))?)
    }

    pub fn set_chat_source_context(
        &self,
        chat_id: &str,
        context: &zeron_proto::ConversationSourceContext,
    ) -> Result<bool, EngineError> {
        Ok(self.mutate(|doc| doc.set_chat_source_context(chat_id, context))?)
    }

    /// Retarget a chat onto another folder (mid-session switch to an existing
    /// worktree). Resume is cwd-scoped — the next run there starts fresh.
    pub fn set_chat_cwd(&self, chat_id: &str, cwd: &str) -> Result<bool, EngineError> {
        Ok(self.mutate(|doc| doc.set_chat_cwd(chat_id, cwd))?)
    }

    /// Canonical checkout identity for the chat's cwd (diff grouping key).
    pub fn set_chat_checkout(&self, chat_id: &str, checkout_id: &str) -> Result<bool, EngineError> {
        Ok(self.mutate(|doc| doc.set_chat_checkout(chat_id, checkout_id))?)
    }

    // ── persistence / teardown ──────────────────────────────────────────────

    /// Persist the snapshot now (shutdown path; bypasses the debounce),
    /// whole: a build without row deltas then reads all of it.
    pub fn flush(&self) {
        self.inner.save_compacted();
    }

    /// Shutdown: stamp our `lastSeenAt` (the only periodic-ish row write besides
    /// boot) and flush the snapshot.
    pub fn shutdown(&self) {
        let now = Utc::now();
        let device_id = self.inner.config.device_id.clone();
        if let Err(err) = self.mutate(|doc| doc.set_device_last_seen(&device_id, now)) {
            tracing::warn!(error = %err, "device lastSeenAt stamp failed");
        }
        self.inner.save_compacted();
    }
}

impl WorkspaceHostInner {
    fn bump_changed(&self) {
        self.changed_tx.send_modify(|v| *v = v.wrapping_add(1));
    }

    fn publish(&self) {
        self.publish_lists(false);
        // (Any device row may have changed: one came in, or the person
        // renamed one.)
        self.dedupe_own_name();
    }

    /// When an earlier device has this device's name, this device takes the
    /// lowest free `<name>-N` (`device_names`). Only ever this device's own
    /// row; a no-op when its name is its own.
    fn dedupe_own_name(&self) {
        let me = self.config.device_id.as_str();
        let renamed = {
            let mut doc = lock_registry(&self.reg);
            let Ok(devices) = doc.read_devices() else { return };
            let Some(name) = crate::device_names::deduped_name(&devices, me) else {
                return;
            };
            tracing::info!(%name, "devices: an earlier device has this name; numbered");
            doc.rename_device(me, &name).unwrap_or(false)
        };
        if renamed {
            self.local_unsaved.store(true, Ordering::Release);
            self.bump_changed();
            if let Some(room) = lock(&self.room).as_ref() {
                room.nudge();
            }
        }
    }

    /// One registry room event; `false` when the client is gone.
    fn on_registry_event(
        &self,
        event: Result<zeron_sync::RegistryEvent, tokio::sync::broadcast::error::RecvError>,
    ) -> bool {
        use tokio::sync::broadcast::error::RecvError;
        match event {
            Ok(zeron_sync::RegistryEvent::Connected) => {
                // Re-join: restart the dial gate's warm-up clock (presence map
                // is empty again; silence isn't evidence yet).
                self.room_joined_at
                    .store(now_ms(), std::sync::atomic::Ordering::Relaxed);
                self.bump_changed();
            }
            Ok(zeron_sync::RegistryEvent::Applied) => self.bump_changed(),
            Ok(zeron_sync::RegistryEvent::Presence) => self.publish_presence(),
            Ok(zeron_sync::RegistryEvent::Disconnected) => {}
            // Events were dropped (the pump fell behind): any of them may
            // have been an applied frame, and a presence frame no longer
            // republishes everything. Republish (and save) as for one.
            Err(RecvError::Lagged(_)) => self.bump_changed(),
            Err(RecvError::Closed) => return false,
        }
        true
    }

    /// A presence frame changes only the device overlay (`overlay_presence`):
    /// every row change also bumps `changed_tx`, which runs the full publish.
    /// So a heartbeat re-reads the devices alone, not every chat and session.
    fn publish_presence(&self) {
        let devices = lock_registry(&self.reg).read_devices();
        match devices {
            Ok(mut devices) => {
                self.overlay_presence(&mut devices);
                publish_if_changed(&self.devices_tx, devices);
            }
            Err(err) => tracing::warn!(error = %err, "registry read failed"),
        }
    }

    fn publish_lists(&self, clock_tick: bool) {
        let registry_synced = lock(&self.room)
            .as_ref()
            .is_some_and(|room| room.stats().synced);
        if registry_synced {
            self.registry_synced_tx.send_if_modified(|synced| !std::mem::replace(synced, true));
        }
        // Sidebar pins are viewport state. A Cloud device has no viewport, and
        // the edge refuses its writes to rows it doesn't own: reconciling here
        // would rewrite the missing preferences row after every refused push.
        let owns_sidebar = self.config.platform != zeron_proto::CLOUD_PLATFORM;
        let mut published = lock(&self.published);
        let mut doc = lock_registry(&self.reg);
        // Each list is rebuilt only when a row of its kind changed since it
        // was last published; reads re-parse only the rows that changed
        // (`RegistryDoc` keeps them parsed). On a 5-device account the
        // registry changes ~twice a second, mostly session rows: a full read
        // of every list for each change was most of the engine's CPU.
        let now = PublishedVersions {
            chats: doc.kind_version(zeron_doc::KIND_CHATS),
            sessions: doc.kind_version(zeron_doc::KIND_SESSIONS),
            devices: doc.kind_version(zeron_doc::KIND_DEVICES),
            spaces: doc.kind_version(zeron_doc::KIND_SPACES)
                .wrapping_add(doc.kind_version(zeron_doc::KIND_REPOSITORY_LOOKS)),
            orchestration: doc.orchestration_version(),
            progress: doc.progress_version(),
            scratchpad: doc.scratchpad_version(),
            plugin_switches: doc.plugin_switches_version(),
        };
        let last = *published;
        let changed = |pick: fn(&PublishedVersions) -> u64| last.is_none_or(|last| pick(&last) != pick(&now));
        let chats = changed(|v| v.chats).then(|| doc.read_chats());
        let sessions = changed(|v| v.sessions).then(|| doc.read_sessions());
        let devices = (clock_tick || changed(|v| v.devices)).then(|| doc.read_devices());
        let spaces = changed(|v| v.spaces).then(|| doc.read_spaces());
        let orchestration = changed(|v| v.orchestration).then(|| doc.read_orchestration());
        let progress = changed(|v| v.progress).then(|| doc.read_progress());
        let scratchpad = changed(|v| v.scratchpad).then(|| doc.read_scratchpad());
        let plugin_switches = changed(|v| v.plugin_switches).then(|| doc.plugin_switches());
        // Pins reconcile against the chats as they read now: just read, or
        // (unchanged) as last published.
        let reconciled = match &chats {
            Some(Ok(chats)) => doc.reconcile_sidebar_pins_with(
                registry_synced && owns_sidebar,
                chats.iter().map(|c| c.id.as_str()),
            ),
            Some(Err(_)) => doc.reconcile_sidebar_pins(registry_synced && owns_sidebar),
            None => {
                let current = self.chats_tx.borrow();
                doc.reconcile_sidebar_pins_with(
                    registry_synced && owns_sidebar,
                    current.iter().map(|c| c.id.as_str()),
                )
            }
        };
        match reconciled {
            Ok(true) => {
                // Persist and transmit cleanup just like a user mutation.
                self.local_unsaved.store(true, Ordering::Release);
                self.bump_changed();
                if let Some(room) = lock(&self.room).as_ref() {
                    room.nudge();
                }
            }
            Ok(false) => {}
            Err(error) => tracing::warn!(%error, "sidebar pin cleanup failed"),
        }
        self.publish_sidebar_preferences(&doc, registry_synced);
        drop(doc);
        let mut failed = false;
        // Retain the latest value even with no subscribers, but don't wake
        // every list for unrelated registry/presence changes.
        match chats {
            Some(Ok(chats)) => publish_if_changed(&self.chats_tx, chats),
            Some(Err(err)) => {
                failed = true;
                tracing::warn!(error = %err, "registry read failed");
            }
            None => {}
        }
        match devices {
            Some(Ok(mut devices)) => {
                self.overlay_presence(&mut devices);
                // The periodic presence tick also drives time-based expiry.
                // Unrelated registry writes need no synthetic device event.
                if clock_tick {
                    self.devices_tx.send_replace(devices);
                } else {
                    publish_if_changed(&self.devices_tx, devices);
                }
            }
            Some(Err(err)) => {
                failed = true;
                tracing::warn!(error = %err, "registry read failed");
            }
            None => {}
        }
        match sessions {
            Some(Ok(sessions)) => publish_if_changed(&self.sessions_tx, sessions),
            Some(Err(err)) => {
                failed = true;
                tracing::warn!(error = %err, "registry read failed");
            }
            None => {}
        }
        match spaces {
            Some(Ok(spaces)) => publish_if_changed(&self.spaces_tx, spaces),
            Some(Err(err)) => {
                failed = true;
                tracing::warn!(error = %err, "registry read failed");
            }
            None => {}
        }
        if let Some(orchestration) = orchestration {
            publish_if_changed(&self.orchestration_tx, orchestration);
            self.orchestration_published.store(now.orchestration, Ordering::Release);
        }
        if let Some(progress) = progress {
            publish_if_changed(&self.progress_tx, progress);
        }
        if let Some(scratchpad) = scratchpad {
            publish_if_changed(&self.scratchpad_tx, scratchpad);
        }
        if let Some(plugin_switches) = plugin_switches {
            publish_if_changed(&self.plugin_switches_tx, plugin_switches);
        }
        // A failed read retries every list on the next publish.
        *published = (!failed).then_some(now);
    }

    /// Called under the registry lock so publications cannot overtake one another.
    fn publish_sidebar_preferences(&self, doc: &RegistryDoc, synced: bool) {
        let preferences = doc.sidebar_preferences();
        let initialized = preferences.is_some();
        let sections = preferences
            .as_ref()
            .map(|p| p.sections.clone())
            .unwrap_or_default();
        let pins = preferences
            .map(|p| p.pinned_session_ids)
            .unwrap_or_default();
        self.sidebar_preferences_tx.send_if_modified(|current| {
            // Readiness is sticky for this host. A caller that sampled stats
            // before another publisher acquired the lock must not regress it.
            let synced = synced || current.synced;
            if current.synced == synced
                && current.initialized == initialized
                && current.pinned_session_ids == pins
                && current.sections == sections
            {
                return false;
            }
            *current = SidebarPreferencesState {
                revision: current.revision + 1,
                synced,
                initialized,
                pinned_session_ids: pins,
                sections,
            };
            true
        });
    }

    /// Fold the 15s presence heartbeats into the device rows' `lastSeenAt`
    /// before publishing. The row is written on boot/shutdown ONLY (server-
    /// state hygiene), so without this overlay every device looks offline
    /// ~70s after its boot — and a genuinely dead host is indistinguishable
    /// from slow sync. Fresh remote heartbeats also fire the peer-alive hook
    /// (dial-cooldown reset).
    fn overlay_presence(&self, devices: &mut [Device]) {
        let mut alive_peers: Vec<String> = Vec::new();
        {
            // No live room handle is NOT "everyone is offline": the cache (fed
            // by past heartbeats and the relay-status probe) still overlays —
            // a dead registry room must never fake an offline badge for
            // devices whose relay connection is fine.
            let room = lock(&self.room);
            let mut live_map = room
                .as_ref()
                .map(|room| room.presence())
                .unwrap_or_default();
            // The room never echoes our own beat back to us, so the map
            // above only ever held our entry from a rejoin's hello state:
            // after a reset our own `lastSeenAt` froze at that instant while
            // the heartbeat kept going. Our own sent beat is the self view.
            if let Some(at) = room.as_ref().and_then(|room| room.own_presence()) {
                let entry = live_map.entry(self.config.device_id.clone()).or_insert(at);
                *entry = (*entry).max(at);
            }
            let mut seen = lock(&self.presence_seen);
            let now = now_ms();
            let mut live_fresh_peers = 0usize;
            for device in devices.iter_mut() {
                // Freshest of the live presence entry and the cache: the room
                // map's 30s TTL (and its empty state right after a rejoin)
                // must not erase freshness this engine already witnessed — the
                // device is offline only once heartbeats genuinely stop
                // arriving for the UI's whole online window.
                let live = live_map.get(&device.id).copied();
                if device.id != self.config.device_id
                    && live.is_some_and(|ms| now.saturating_sub(ms) < PRESENCE_FRESH_MS)
                {
                    live_fresh_peers += 1;
                }
                let cached = seen.get(&device.id).copied();
                let Some(ms) = live.into_iter().chain(cached).max() else {
                    continue;
                };
                seen.insert(device.id.clone(), ms);
                if let Some(at) = chrono::DateTime::<Utc>::from_timestamp_millis(ms)
                    && device.last_seen_at.is_none_or(|prev| prev < at)
                {
                    device.last_seen_at = Some(at);
                }
                if device.id != self.config.device_id && now.saturating_sub(ms) < PRESENCE_FRESH_MS
                {
                    alive_peers.push(device.id.clone());
                }
            }
            if let Some(room) = room.as_ref() {
                self.check_presence_deafness(room, live_fresh_peers, now);
            }
        }
        if alive_peers.is_empty() {
            return;
        }
        let hook = lock(&self.peer_alive).clone();
        if let Some(hook) = hook {
            for id in &alive_peers {
                hook(id);
            }
        }
    }

    /// The deaf-socket tripwire (see [`PresenceWatch`]). LIVE presence
    /// freshness only — never the seen-cache or relay probe. Escalation
    /// ladder: first all-dark observation → deadline-checked probe (free on a
    /// healthy room); still dark [`PRESENCE_DEAF_REDIAL_MS`] later → fresh-
    /// socket redial (the only cure when the server→client path drops even
    /// probe answers). Disarms after the redial and re-arms when a peer is
    /// next seen live, so a genuinely-offline fleet costs one probe + one
    /// redial, ever.
    fn check_presence_deafness(&self, room: &RegistryClient, live_fresh_peers: usize, now: i64) {
        let mut watch = lock(&self.presence_watch);
        if live_fresh_peers > 0 {
            watch.armed = true;
            watch.dark_since_ms = 0;
            watch.probed = false;
            return;
        }
        if !watch.armed {
            return;
        }
        if watch.dark_since_ms == 0 {
            watch.dark_since_ms = now;
        }
        if !watch.probed {
            tracing::info!(
                "all live peer presence went dark; probing registry room (deaf-socket tripwire)"
            );
            room.probe();
            watch.probed = true;
        } else if now.saturating_sub(watch.dark_since_ms) > PRESENCE_DEAF_REDIAL_MS {
            tracing::warn!(
                dark_ms = now.saturating_sub(watch.dark_since_ms),
                "peer presence still dark after probe; requesting registry room redial"
            );
            room.redial();
            watch.armed = false;
            watch.dark_since_ms = 0;
            watch.probed = false;
        }
    }

    fn save_snapshot(&self) {
        if let Err(error) = self.persist(false) {
            tracing::warn!(%error, "registry snapshot save failed");
        }
    }

    /// Row deltas wait on the last whole save (see `persist`).
    fn row_deltas_outstanding(&self) -> bool {
        lock(&self.registry_base).as_ref().is_some_and(|base| base.delta_rows > 0)
    }

    fn save_compacted(&self) {
        if let Err(error) = self.persist(true) {
            tracing::warn!(%error, "registry snapshot save failed");
        }
    }

    /// Save what changed since the last save: a row delta on the last whole
    /// save while the deltas stay under budget, else (and when `compact`:
    /// shutdown, flush) the whole replica. Returns the bytes written.
    ///
    /// A local session-status write changes one row; saving the whole
    /// replica (2.56 MB on a 5-device account) for each was ~all of the
    /// store's writes.
    fn persist(&self, compact: bool) -> Result<usize, EngineError> {
        // Keep export and disk write serialized (`registry_base` is held
        // across both): an older background snapshot must not overwrite an
        // acknowledged migration's durable snapshot. The registry itself is
        // locked only to copy what the save records; encoding and the SQLite
        // write run without it, so a save never stalls the registry's
        // readers and writers (the orchestration ticks waited seconds on it).
        let mut base = lock(&self.registry_base);
        let failed = |error: zeron_sync::StoreError| {
            EngineError::Other(format!("registry snapshot save failed: {error}"))
        };
        // The copy, and whether this device had unsaved writes (cleared with
        // the copy: a write after this point is a new one).
        let begin = |delta: bool| {
            let mut doc = lock_registry(&self.reg);
            let had_local = self.local_unsaved.swap(false, Ordering::AcqRel);
            (doc.begin_save(delta), had_local)
        };
        // Not stored: what it copied is unsaved again.
        let abort = |save: zeron_doc::PendingSave, had_local: bool| {
            lock_registry(&self.reg).abort_save(save);
            if had_local {
                self.local_unsaved.store(true, Ordering::Release);
            }
        };
        let try_delta = !compact
            && base.as_ref().is_some_and(|state| {
                state.delta_bytes < state.base_bytes.max(REGISTRY_DELTA_MIN_BUDGET)
                    && state.delta_rows < REGISTRY_DELTA_ROWS
            });
        let (mut save, mut had_local) = begin(try_delta);
        let mut saved = None;
        if save.is_delta()
            && let Some(state) = base.as_mut()
        {
            let appended = save
                .encode()
                .map_err(EngineError::from)
                .and_then(|delta| {
                    let stored = self
                        .store
                        .append_row_delta(REGISTRY_DOC_ID, state.token, &delta)
                        .map_err(failed)?;
                    Ok(stored.then_some(delta.len()))
                });
            match appended {
                Ok(Some(len)) => {
                    state.delta_bytes += len;
                    state.delta_rows += 1;
                    saved = Some(Ok(len));
                }
                Ok(None) => {
                    // Another full write replaced the base: save whole.
                    abort(save, had_local);
                    (save, had_local) = begin(false);
                }
                Err(error) => {
                    abort(save, had_local);
                    return Err(error);
                }
            }
        }
        let saved = saved.unwrap_or_else(|| {
            let whole = (|| -> Result<usize, EngineError> {
                let bytes = save.encode()?;
                let token = self
                    .store
                    .save_snapshot_base(REGISTRY_DOC_ID, &bytes)
                    .map_err(failed)?;
                *base = Some(RegistryBase {
                    token,
                    base_bytes: bytes.len(),
                    delta_bytes: 0,
                    delta_rows: 0,
                });
                #[cfg(test)]
                self.whole_saves.fetch_add(1, Ordering::Relaxed);
                Ok(bytes.len())
            })();
            if whole.is_err() {
                abort(save, had_local);
            }
            whole
        });
        #[cfg(test)]
        if saved.is_ok() {
            self.snapshot_saves.fetch_add(1, Ordering::Relaxed);
        }
        saved
    }

    /// Presence heartbeat — a memory-only frame on the room, never a row write.
    fn presence_tick(&self) {
        if let Some(room) = lock(&self.room).as_ref() {
            room.set_presence(now_ms());
        }
    }
}

/// The parent checkout root of a linked git worktree: `<path>/.git` is a FILE
/// containing `gitdir: <root>/.git/worktrees/<name>`. `None` for a primary
/// checkout (`.git` is a directory), a non-repo folder, or any other layout
/// (bare-repo worktrees have no `<root>` working copy to attribute to). Pure
/// fs reads — no git subprocess; this runs on the synchronous claim path.
pub(crate) fn linked_worktree_root(path: &std::path::Path) -> Option<String> {
    let gitfile = path.join(".git");
    if !std::fs::metadata(&gitfile).ok()?.is_file() {
        return None;
    }
    let content = std::fs::read_to_string(&gitfile).ok()?;
    let target = content
        .lines()
        .find_map(|line| line.strip_prefix("gitdir:"))?
        .trim();
    let mut target = std::path::PathBuf::from(target);
    if target.is_relative() {
        // Rare (`worktree.useRelativePaths`); canonicalize resolves the
        // `../..` hops against the real filesystem.
        target = std::fs::canonicalize(path.join(target)).ok()?;
    }
    let worktrees = target.parent()?;
    let dot_git = worktrees.parent()?;
    if worktrees.file_name()? != "worktrees" || dot_git.file_name()? != ".git" {
        return None;
    }
    Some(dot_git.parent()?.to_string_lossy().into_owned())
}

/// Local live statuses win for this device's chats; every other device's rows come
/// from the registry. Sorted by chat id (stable stream output).
fn merge_sessions(device_id: &str, rows: &[Session], local: &[Session]) -> Vec<Session> {
    let mut merged: std::collections::HashMap<String, Session> = rows
        .iter()
        .filter(|s| s.device_id != device_id)
        .map(|s| (s.chat_id.clone(), s.clone()))
        .collect();
    for session in local {
        merged.insert(session.chat_id.clone(), session.clone());
    }
    let mut list: Vec<Session> = merged.into_values().collect();
    list.sort_by(|a, b| a.chat_id.cmp(&b.chat_id));
    list
}

/// Background task: relay-verified presence. Every [`RELAY_PROBE_INTERVAL_MS`],
/// for each known device whose merged heartbeat freshness has gone stale, ask
/// its DeviceRoom whether the host socket is live (`/device/{id}/status`); a
/// positive answer refreshes the presence cache so the overlay keeps the badge
/// online. The DeviceRoom shares no machinery with the registry room, so a
/// false "offline" now requires BOTH independent paths to be down — at which
/// point the device is, for every purpose the app has, genuinely offline.
/// Steady state (healthy room, fresh heartbeats) probes nothing.
async fn relay_probe_task(weak: Weak<WorkspaceHostInner>) {
    // On the beat grid (`zeron_sync::wake`): it wakes with the sockets' pings.
    let mut tick =
        zeron_sync::wake::beat_interval(std::time::Duration::from_millis(RELAY_PROBE_INTERVAL_MS));
    let client = reqwest::Client::new();
    // When each device was last probed (epoch ms).
    let mut probed: std::collections::HashMap<String, i64> = std::collections::HashMap::new();
    loop {
        tick.tick().await;
        let Some(inner) = weak.upgrade() else { return };
        let Some(edge) = inner.config.edge.clone() else {
            return;
        };
        let self_id = inner.config.device_id.clone();
        let now = now_ms();
        let stale: Vec<String> = {
            let Ok(devices) = lock_registry(&inner.reg).read_devices() else {
                continue;
            };
            let seen = lock(&inner.presence_seen);
            // (Deleted devices aren't listed: a retired Cloud machine is never asked.)
            probed.retain(|id, _| devices.iter().any(|d| &d.id == id));
            devices
                .into_iter()
                .filter(|d| d.id != self_id)
                .filter(|d| {
                    let heard = seen
                        .get(&d.id)
                        .copied()
                        .into_iter()
                        .chain(d.last_seen_at.map(|at| at.timestamp_millis()))
                        .max();
                    if heard.is_some_and(|ms| now.saturating_sub(ms) < PRESENCE_FRESH_MS) {
                        return false;
                    }
                    let quiet = heard.map_or(i64::MAX, |ms| now.saturating_sub(ms));
                    probed.get(&d.id).is_none_or(|at| {
                        now.saturating_sub(*at) >= relay_probe_every(quiet).as_millis() as i64
                    })
                })
                .map(|d| d.id)
                .collect()
        };
        for id in &stale {
            probed.insert(id.clone(), now);
        }
        drop(inner);
        if stale.is_empty() {
            continue;
        }
        let Ok(bearer) = edge.bearer().await else {
            continue; // no usable token yet
        };
        let mut refreshed = false;
        for device_id in stale {
            let url = format!(
                "{}/device/{}/status",
                edge.url.trim_end_matches('/'),
                device_id
            );
            let response = client
                .get(&url)
                .bearer_auth(&bearer)
                .timeout(RELAY_PROBE_TIMEOUT)
                .send()
                .await;
            let Ok(response) = response else { continue };
            if !response.status().is_success() {
                continue;
            }
            let Ok(body) = response.json::<serde_json::Value>().await else {
                continue;
            };
            if body
                .get("hostConnected")
                .and_then(serde_json::Value::as_bool)
                == Some(true)
            {
                let Some(inner) = weak.upgrade() else { return };
                lock(&inner.presence_seen).insert(device_id.clone(), now_ms());
                tracing::debug!(device = %device_id, "presence: relay-verified alive");
                refreshed = true;
            }
        }
        // Presence changed, not a row: republish the devices (a plain publish
        // skips lists whose rows didn't change).
        if refreshed && let Some(inner) = weak.upgrade() {
            inner.publish_presence();
        }
    }
}

/// Background task: reacts to registry changes (local mutations and applied
/// server frames) by re-publishing the watch channels and debouncing snapshots,
/// and refreshes presence every [`PRESENCE_INTERVAL_MS`]. Holds only a weak
/// handle so a dropped host tears the task down.
async fn workspace_task(weak: Weak<WorkspaceHostInner>, mut changed_rx: watch::Receiver<u64>) {
    // Presence is other devices' and ours to them, through the edge: a
    // local profile (no edge, this device alone) has none to refresh.
    let synced = weak
        .upgrade()
        .is_some_and(|inner| inner.config.edge.is_some());
    // On the beat grid, with the sockets' pings (`zeron_sync::wake`).
    let mut presence =
        zeron_sync::wake::beat_interval(std::time::Duration::from_millis(PRESENCE_INTERVAL_MS));
    let mut save_deadline: Option<tokio::time::Instant> = None;
    let mut last_change = tokio::time::Instant::now();
    // When the oldest row delta not yet in a whole save was written.
    let mut oldest_delta: Option<tokio::time::Instant> = None;
    loop {
        let sleep_until = save_deadline.unwrap_or_else(tokio::time::Instant::now);
        let compact_at = oldest_delta.map(|oldest| {
            (last_change + REGISTRY_COMPACT_WHEN_QUIET).min(oldest + REGISTRY_COMPACT_AT_MOST_EVERY)
        });
        tokio::select! {
            changed = changed_rx.changed() => {
                if changed.is_err() {
                    break; // host (and its change sender) is gone
                }
                last_change = tokio::time::Instant::now();
                let Some(inner) = weak.upgrade() else { break };
                inner.publish();
                // Local writes (and queued ops a re-seed made) are only on
                // this device until saved; server rows come back by seq.
                let local = inner.local_unsaved.load(Ordering::Acquire)
                    || lock_registry(&inner.reg).pending_len() > 0;
                let delay = if local { SNAPSHOT_DEBOUNCE_MS } else { REMOTE_SNAPSHOT_DEBOUNCE_MS };
                let wanted = tokio::time::Instant::now() + std::time::Duration::from_millis(delay);
                save_deadline = Some(save_deadline.map_or(wanted, |due| due.min(wanted)));
            }
            _ = tokio::time::sleep_until(sleep_until), if save_deadline.is_some() => {
                save_deadline = None;
                let Some(inner) = weak.upgrade() else { break };
                let saving = inner.clone();
                if let Err(error) = tokio::task::spawn_blocking(move || saving.save_snapshot()).await {
                    tracing::warn!(%error, "registry snapshot worker failed");
                }
                oldest_delta = match (oldest_delta, inner.row_deltas_outstanding()) {
                    (_, false) => None,
                    (Some(oldest), true) => Some(oldest),
                    (None, true) => Some(tokio::time::Instant::now()),
                };
            }
            _ = tokio::time::sleep_until(compact_at.unwrap_or_else(tokio::time::Instant::now)), if compact_at.is_some() && save_deadline.is_none() => {
                let Some(inner) = weak.upgrade() else { break };
                let saving = inner.clone();
                if let Err(error) = tokio::task::spawn_blocking(move || saving.save_compacted()).await {
                    tracing::warn!(%error, "registry compaction failed");
                }
                if !inner.row_deltas_outstanding() {
                    oldest_delta = None;
                }
            }
            _ = presence.tick(), if synced => {
                let Some(inner) = weak.upgrade() else { break };
                inner.presence_tick();
                // Re-publish on the same cadence: remote heartbeats decay when a
                // device goes silent, and watchers (the UI online dot, "host
                // offline" hints) need a tick to observe that staleness.
                inner.publish_lists(true);
            }
        }
    }
}

fn publish_if_changed<T: PartialEq>(sender: &watch::Sender<T>, value: T) {
    sender.send_if_modified(|current| {
        if *current == value {
            false
        } else {
            *current = value;
            true
        }
    });
}

fn device_name_on_boot(existing_name: Option<&str>, detected_name: &str) -> String {
    existing_name
        .filter(|name| {
            let name = name.trim();
            !name.is_empty() && name != crate::LEGACY_UNKNOWN_DEVICE_NAME
        })
        .unwrap_or(detected_name)
        .to_string()
}

/// Plain-HTTPS registry pull/push derived from the SAME WebSocket URL
/// provider the dial uses (`wss://…/registry/{org}/ws?token=…&device=…`):
/// swap the scheme, swap the `/ws` leaf for `/rows` or `/push`, keep the
/// fresh token+device the provider already mints per attempt. No second
/// auth path to maintain, and the `?beat=1` keeps presence alive for a
/// device that can only reach the edge over HTTPS.
struct WsDerivedRegistryTransport {
    url: Arc<dyn zeron_sync::UrlProvider>,
    client: reqwest::Client,
}

impl WsDerivedRegistryTransport {
    fn new(url: Arc<dyn zeron_sync::UrlProvider>) -> Self {
        Self {
            url,
            client: reqwest::Client::new(),
        }
    }

    async fn leaf_url(
        provider: &Arc<dyn zeron_sync::UrlProvider>,
        leaf: &str,
    ) -> Result<(reqwest::Url, Option<String>), zeron_sync::SyncError> {
        let ws = provider.url().await?;
        let mut u = reqwest::Url::parse(&ws)
            .map_err(|e| zeron_sync::SyncError::Protocol(format!("bad ws url: {e}")))?;
        let scheme = if u.scheme() == "wss" { "https" } else { "http" };
        let _ = u.set_scheme(scheme);
        let path = u.path().to_string();
        let Some(base) = path.strip_suffix("/ws") else {
            return Err(zeron_sync::SyncError::Protocol(
                "ws url without /ws leaf".into(),
            ));
        };
        let new_path = format!("{base}/{leaf}");
        u.set_path(&new_path);
        // Move the WS URL's ?token= into a bearer header (HTTP supports
        // headers; query strings can reach request logs). Other params
        // (device) stay.
        let token = u
            .query_pairs()
            .find(|(k, _)| k == "token")
            .map(|(_, v)| v.into_owned());
        let kept: Vec<(String, String)> = u
            .query_pairs()
            .filter(|(k, _)| k != "token")
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect();
        u.query_pairs_mut().clear();
        for (k, v) in kept {
            u.query_pairs_mut().append_pair(&k, &v);
        }
        Ok((u, token))
    }
}

impl zeron_sync::RegistryTransport for WsDerivedRegistryTransport {
    fn fetch(
        &self,
        since: u64,
    ) -> futures::future::BoxFuture<'static, Result<String, zeron_sync::SyncError>> {
        let provider = self.url.clone();
        let client = self.client.clone();
        Box::pin(async move {
            let (mut u, token) = Self::leaf_url(&provider, "rows").await?;
            u.query_pairs_mut()
                .append_pair("since", &since.to_string())
                .append_pair("beat", "1");
            let mut req = client.get(u);
            if let Some(token) = token {
                req = req.bearer_auth(token);
            }
            let resp = req
                .send()
                .await
                .map_err(|e| zeron_sync::SyncError::WebSocket(describe_http_error(e)))?;
            if !resp.status().is_success() {
                return Err(zeron_sync::SyncError::Protocol(format!(
                    "registry pull http {}",
                    resp.status()
                )));
            }
            resp.text()
                .await
                .map_err(|e| zeron_sync::SyncError::WebSocket(describe_http_error(e)))
        })
    }

    fn push(
        &self,
        body: String,
    ) -> futures::future::BoxFuture<'static, Result<String, zeron_sync::SyncError>> {
        let provider = self.url.clone();
        let client = self.client.clone();
        Box::pin(async move {
            let (u, token) = Self::leaf_url(&provider, "push").await?;
            let mut req = client
                .post(u)
                .header("content-type", "application/json")
                .body(body);
            if let Some(token) = token {
                req = req.bearer_auth(token);
            }
            let resp = req
                .send()
                .await
                .map_err(|e| zeron_sync::SyncError::WebSocket(describe_http_error(e)))?;
            if !resp.status().is_success() {
                return Err(zeron_sync::SyncError::Protocol(format!(
                    "registry push http {}",
                    resp.status()
                )));
            }
            resp.text()
                .await
                .map_err(|e| zeron_sync::SyncError::WebSocket(describe_http_error(e)))
        })
    }
}

#[cfg(test)]
mod tests {

    #[test]
    fn relay_probes_slow_down_with_how_long_a_device_has_been_gone() {
        let minute = 60_000;
        assert_eq!(relay_probe_every(0).as_secs(), 30);
        assert_eq!(relay_probe_every(9 * minute).as_secs(), 30);
        assert_eq!(relay_probe_every(30 * minute).as_secs(), 120);
        assert_eq!(relay_probe_every(5 * 60 * minute).as_secs(), 300);
        assert_eq!(relay_probe_every(3 * 24 * 60 * minute).as_secs(), 600);
        assert_eq!(
            relay_probe_every(i64::MAX).as_secs(),
            600,
            "never heard from"
        );
    }
    use super::{device_name_on_boot, linked_worktree_root, relay_probe_every};

    #[tokio::test]
    async fn registry_http_sync_retains_dns_cause() {
        use super::*;
        use crate::http_error::test_support::FailingDns;
        use zeron_sync::RegistryTransport;

        let dns = Arc::new(FailingDns::default());
        let transport = WsDerivedRegistryTransport {
            url: Arc::new(zeron_sync::StaticUrl(
                "wss://edge.invalid/registry/org/ws?token=token-secret".into(),
            )),
            client: dns.client(),
        };
        let pull = transport.fetch(0).await.unwrap_err();
        let push = transport.push("{}".into()).await.unwrap_err();
        for error in [pull, push] {
            let message = error.to_string();
            assert!(message.contains("injected DNS lookup failure"), "{message}");
            assert!(!message.contains("token-secret"), "{message}");
        }
    }

    /// An earlier device with this device's name: this one becomes
    /// "<name>-1", on its own row, as soon as it sees it; a person's rename
    /// to a taken name is numbered the same way, and a unique one stays.
    #[tokio::test]
    async fn a_device_whose_name_is_taken_numbers_itself() {
        use super::*;
        let dir = tempfile::tempdir().unwrap();
        let host = WorkspaceHost::open(
            Arc::new(DocsStore::open(dir.path()).unwrap()),
            WorkspaceHostConfig {
                device_id: "test-device".into(),
                device_name: "honeypot".into(),
                platform: "linux".into(),
                org_id: "test-org".into(),
                user_id: "test-user".into(),
                edge: None,
                local_only: true,
            },
        )
        .unwrap();
        let own_name = |host: &WorkspaceHost| {
            host.read_devices().unwrap().into_iter().find(|d| d.id == "test-device").unwrap().name
        };
        let settled = |host: WorkspaceHost, want: &'static str| async move {
            tokio::time::timeout(std::time::Duration::from_secs(5), async {
                while own_name(&host) != want {
                    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                }
            })
            .await
            .unwrap_or_else(|_| panic!("own name {:?}, wanted {want}", own_name(&host)));
        };
        assert_eq!(own_name(&host), "honeypot");
        let older = |id: &str, name: &str| Device {
            id: id.into(),
            name: name.into(),
            platform: "linux".into(),
            last_seen_at: None,
            created_at: chrono::DateTime::from_timestamp_millis(1),
            version: None,
            cursor_sdk_version: None,
            capabilities: vec![],
        };
        host.upsert_device_row(&older("older-device", "Honeypot"));
        settled(host.clone(), "honeypot-1").await;
        // The older one keeps its name.
        let names: Vec<String> = host.read_devices().unwrap().into_iter().map(|d| d.name).collect();
        assert!(names.contains(&"Honeypot".to_string()), "{names:?}");

        // The person names it something unique: it stays.
        host.rename_device("test-device", "studio").unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        assert_eq!(own_name(&host), "studio");
        // Or something taken: numbered.
        host.upsert_device_row(&older("other-older", "laptop"));
        host.rename_device("test-device", "Laptop").unwrap();
        settled(host.clone(), "Laptop-1").await;
    }

    /// The event pump falling behind (the broadcast channel overflowed)
    /// drops events, applied frames among them. That must still republish
    /// and save: presence frames no longer republish everything.
    #[tokio::test]
    async fn a_lagged_registry_event_pump_still_republishes() {
        use super::*;
        let dir = tempfile::tempdir().unwrap();
        let host = WorkspaceHost::open(
            Arc::new(DocsStore::open(dir.path()).unwrap()),
            WorkspaceHostConfig {
                device_id: "test-device".into(),
                device_name: "Test device".into(),
                platform: "macos".into(),
                org_id: "test-org".into(),
                user_id: "test-user".into(),
                edge: None,
                local_only: true,
            },
        )
        .unwrap();
        // A real overflow: capacity 2, five sends, the receiver lags.
        let (tx, mut rx) = tokio::sync::broadcast::channel(2);
        for _ in 0..5 {
            tx.send(zeron_sync::RegistryEvent::Applied).unwrap();
        }
        let lagged = rx.recv().await;
        assert!(matches!(lagged, Err(tokio::sync::broadcast::error::RecvError::Lagged(_))));
        let mut changed = host.inner.changed_tx.subscribe();
        changed.mark_unchanged();
        assert!(host.inner.on_registry_event(lagged));
        assert!(changed.has_changed().unwrap(), "a lagged pump dropped applied frames silently");
        drop(tx);
        while let Ok(event) = rx.try_recv() {
            assert!(host.inner.on_registry_event(Ok(event)));
        }
        assert!(!host.inner.on_registry_event(Err(tokio::sync::broadcast::error::RecvError::Closed)));
    }

    /// A crash loses nothing local: what is on disk 1.5 s after a local
    /// write holds it, even while server changes keep arriving (their long
    /// debounce never delays a local write's save). Read through a second
    /// store on the same files while the host still runs: exactly what a
    /// crash at that moment leaves behind.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_crash_after_a_local_write_loses_nothing_local() {
        use super::*;
        let dir = tempfile::tempdir().unwrap();
        let host = WorkspaceHost::open(
            Arc::new(DocsStore::open(dir.path()).unwrap()),
            WorkspaceHostConfig {
                device_id: "test-device".into(),
                device_name: "Test device".into(),
                platform: "macos".into(),
                org_id: "test-org".into(),
                user_id: "test-user".into(),
                edge: None,
                local_only: true,
            },
        )
        .unwrap();
        let on_disk = || {
            // As a reopen reads it: the whole save plus its row deltas.
            let store = DocsStore::open(dir.path()).unwrap();
            load_registry(&store, "test-device").unwrap().unwrap().read_all().unwrap()
        };
        tokio::time::sleep(std::time::Duration::from_millis(1_500)).await;

        // A server change arrives first and starts its long debounce.
        host.inner.bump_changed();
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        host.create_space("kept", "test-device", "/project", None, false).unwrap();
        // Server changes keep coming while the local write waits to save.
        for _ in 0..7 {
            host.inner.bump_changed();
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        }
        let state = on_disk();
        assert!(
            state.spaces.iter().any(|space| space.id == "kept"),
            "a local write was missing from disk 1.4 s later"
        );
        host.rename_space("kept", Some("Renamed")).unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(1_500)).await;
        assert_eq!(
            on_disk().spaces.iter().find(|space| space.id == "kept").unwrap().name.as_deref(),
            Some("Renamed")
        );
    }

    /// Row deltas don't wait on disk indefinitely: once the registry has
    /// been quiet (and at the latest after a fixed time) they fold into a
    /// whole save, which a build without row deltas reads in full.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn row_deltas_fold_into_a_whole_save_once_the_registry_is_quiet() {
        use super::*;
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(DocsStore::open(dir.path()).unwrap());
        let host = WorkspaceHost::open(
            store.clone(),
            WorkspaceHostConfig {
                device_id: "test-device".into(),
                device_name: "Test device".into(),
                platform: "macos".into(),
                org_id: "test-org".into(),
                user_id: "test-user".into(),
                edge: None,
                local_only: true,
            },
        )
        .unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(1_500)).await;
        host.create_space("space", "test-device", "/project", None, false).unwrap();
        // The debounced save (1 s) writes a row delta...
        tokio::time::sleep(std::time::Duration::from_millis(1_300)).await;
        assert!(store.row_delta_stats(REGISTRY_DOC_ID).unwrap().0 > 0, "no row delta was written");
        // ...and a quiet registry folds it into a whole save.
        tokio::time::sleep(REGISTRY_COMPACT_WHEN_QUIET + std::time::Duration::from_millis(1_000)).await;
        assert_eq!(store.row_delta_stats(REGISTRY_DOC_ID).unwrap(), (0, 0), "row deltas never folded in");
        let loaded = load_registry(&store, "test-device").unwrap().unwrap();
        assert_eq!(loaded.read_spaces().unwrap()[0].id, "space");
        // A busy registry still folds them in at the latest bound.
        let whole = host.inner.whole_saves.load(std::sync::atomic::Ordering::Relaxed);
        for i in 0..10 {
            host.rename_space("space", Some(&format!("n{i}"))).unwrap();
            tokio::time::sleep(std::time::Duration::from_millis(700)).await;
        }
        assert!(
            host.inner.whole_saves.load(std::sync::atomic::Ordering::Relaxed) > whole,
            "a busy registry never folded its deltas"
        );
    }

    /// A steady stream of session-status changes (every agent turn writes
    /// one): each change saves as one small row delta, never the whole
    /// registry, and republishes the session list alone, re-parsing only the
    /// session that changed. The store then loads back the same replica,
    /// and a flush folds the deltas into one whole save.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_session_status_stream_saves_and_publishes_only_what_changed() {
        use super::*;
        use zeron_proto::SessionStatus;
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(DocsStore::open(dir.path()).unwrap());
        let host = WorkspaceHost::open(
            store.clone(),
            WorkspaceHostConfig {
                device_id: "test-device".into(),
                device_name: "Test device".into(),
                platform: "macos".into(),
                org_id: "test-org".into(),
                user_id: "test-user".into(),
                edge: None,
                local_only: true,
            },
        )
        .unwrap();
        let session = |chat: &str, status| Session {
            last_completed_turn: None,
            last_turn_outcome: None,
            terminal_activity: None,
            running_subagents: 0,
            background_tasks: Vec::new(),
            chat_id: chat.into(),
            device_id: "test-device".into(),
            status,
            started_at: None,
            updated_at: Utc::now(),
            waiting: None,
            live: Default::default(),
            blocked_on_wait: false,
        };
        for i in 0..300 {
            let id = format!("chat-{i:03}");
            host.create_chat(&id, None, Some("test-device"), None, Some(format!("/work/{i}"))).unwrap();
            host.record_session(&session(&id, SessionStatus::Idle));
        }
        host.flush();
        host.inner.publish();
        let whole = || host.inner.whole_saves.load(std::sync::atomic::Ordering::Relaxed);
        let parsed = || lock_registry(&host.inner.reg).rows_parsed();
        let (whole_before, parsed_before) = (whole(), parsed());
        let mut chats = host.watch_chats();
        chats.mark_unchanged();
        let mut sessions = host.watch_session_rows();
        sessions.mark_unchanged();
        let statuses = [SessionStatus::Working, SessionStatus::Idle];
        for turn in 0..100 {
            host.record_session(&session(&format!("chat-{:03}", turn % 5), statuses[turn % 2]));
            host.inner.publish();
            let written = host.inner.persist(false).unwrap();
            assert!(written < 4_096, "change {turn} saved {written} B");
        }
        assert_eq!(whole(), whole_before, "a whole registry save during a session-status stream");
        assert_eq!(store.row_delta_stats(REGISTRY_DOC_ID).unwrap().0, 100);
        let reparsed = parsed() - parsed_before;
        assert!(reparsed <= 100, "{reparsed} rows parsed for 100 one-row changes");
        assert!(!chats.has_changed().unwrap(), "the chat list republished for session changes");
        assert!(sessions.has_changed().unwrap());

        // What's on disk loads back the same.
        let loaded = load_registry(&store, "test-device").unwrap().unwrap();
        assert_eq!(loaded.read_sessions().unwrap(), host.read_sessions().unwrap());
        assert_eq!(loaded.read_chats().unwrap(), host.read_chats().unwrap());
        // A flush (shutdown, a version change) folds them into a whole save.
        host.flush();
        assert_eq!(store.row_delta_stats(REGISTRY_DOC_ID).unwrap(), (0, 0));
        assert_eq!(whole(), whole_before + 1);
        let loaded = load_registry(&store, "test-device").unwrap().unwrap();
        assert_eq!(loaded.read_sessions().unwrap(), host.read_sessions().unwrap());
    }

    /// Server rows come back from the room after a restart; local writes
    /// exist only here. So a server frame doesn't save the 2.5 MB snapshot
    /// within the second, a local write still does, and flush saves at once.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn only_local_registry_writes_save_within_the_second() {
        use super::*;
        let dir = tempfile::tempdir().unwrap();
        let host = WorkspaceHost::open(
            Arc::new(DocsStore::open(dir.path()).unwrap()),
            WorkspaceHostConfig {
                device_id: "test-device".into(),
                device_name: "Test device".into(),
                platform: "macos".into(),
                org_id: "test-org".into(),
                user_id: "test-user".into(),
                edge: None,
                // Local-only: writes fold in, nothing waits in `pending` (with
                // no transport, unsent writes would keep every save prompt).
                local_only: true,
            },
        )
        .unwrap();
        let saves = || host.inner.snapshot_saves.load(std::sync::atomic::Ordering::Relaxed);
        // Let boot's own writes settle.
        tokio::time::sleep(std::time::Duration::from_millis(1_500)).await;
        host.flush();
        let base = saves();

        // A server frame applied (RegistryEvent::Applied): no local write.
        host.inner.bump_changed();
        tokio::time::sleep(std::time::Duration::from_millis(1_500)).await;
        assert_eq!(saves(), base, "a server-only change saved within the second");

        // A local write: saved on the 1 s debounce, as before.
        host.create_space("space", "test-device", "/project", None, false).unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(1_500)).await;
        assert_eq!(saves(), base + 1, "a local write must save within the second");

        // A server change first, then a local write: the local deadline wins.
        host.inner.bump_changed();
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        host.rename_space("space", Some("Renamed")).unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(1_500)).await;
        assert_eq!(saves(), base + 2);

        // Shutdown flushes whatever the long debounce still holds.
        host.inner.bump_changed();
        host.flush();
        assert_eq!(saves(), base + 3);
        let saved = host.inner.store.load_snapshot(REGISTRY_DOC_ID).unwrap().unwrap();
        let reloaded = RegistryDoc::from_bytes(&saved, "test-device").unwrap();
        assert_eq!(reloaded.read_all().unwrap().spaces[0].name.as_deref(), Some("Renamed"));
    }

    #[tokio::test]
    async fn presence_publish_keeps_unchanged_lists_quiet_and_late_subscribers_current() {
        use super::*;

        let dir = tempfile::tempdir().unwrap();
        let host = WorkspaceHost::open(
            Arc::new(DocsStore::open(dir.path()).unwrap()),
            WorkspaceHostConfig {
                device_id: "test-device".into(),
                device_name: "Test device".into(),
                platform: "macos".into(),
                org_id: "test-org".into(),
                user_id: "test-user".into(),
                edge: None,
                local_only: false,
            },
        )
        .unwrap();
        let chats = host.watch_chats();
        let sessions = host.watch_session_rows();
        let mut spaces = host.watch_spaces();
        let devices = host.watch_devices();

        host.inner.publish();
        assert!(!chats.has_changed().unwrap());
        assert!(!sessions.has_changed().unwrap());
        assert!(!spaces.has_changed().unwrap());
        assert!(!devices.has_changed().unwrap());
        host.inner.publish_lists(true);
        assert!(
            devices.has_changed().unwrap(),
            "presence expiry still ticks"
        );
        assert!(!chats.has_changed().unwrap());
        assert!(!sessions.has_changed().unwrap());
        assert!(!spaces.has_changed().unwrap());

        host.create_space("space", "test-device", "/project", None, false)
            .unwrap();
        host.inner.publish();
        assert!(
            spaces.has_changed().unwrap(),
            "real changes must wake readers"
        );
        assert_eq!(spaces.borrow_and_update()[0].id, "space");
        assert!(!chats.has_changed().unwrap());
        assert!(!sessions.has_changed().unwrap());
        drop(spaces);

        host.rename_space("space", Some("Renamed")).unwrap();
        host.inner.publish();
        assert_eq!(
            host.watch_spaces().borrow()[0].name.as_deref(),
            Some("Renamed")
        );
    }

    #[tokio::test]
    async fn a_deleted_device_is_never_dialed() {
        use super::*;

        let dir = tempfile::tempdir().unwrap();
        let host = WorkspaceHost::open(
            Arc::new(DocsStore::open(dir.path()).unwrap()),
            WorkspaceHostConfig {
                device_id: "laptop".into(),
                device_name: "Laptop".into(),
                platform: "macos".into(),
                org_id: "test-org".into(),
                user_id: "test-user".into(),
                edge: None,
                local_only: false,
            },
        )
        .unwrap();
        // Unknown and room-less: ambiguous, never parked.
        assert_eq!(
            host.peer_liveness("cloud-1"),
            zeron_rpc::PeerLiveness::Unknown
        );
        // The edge tombstones a deleted Cloud session's device: positive
        // evidence that nothing answers, whatever the room's state.
        let _ = lock_registry(&host.inner.reg).apply_rows(
            1,
            vec![zeron_doc::RegistryRow {
                kind: zeron_doc::KIND_DEVICES.into(),
                id: "cloud-1".into(),
                seq: 1,
                deleted: true,
                del_hlc: Some("0000000005000-000000-cloud-edge".into()),
                fields: Default::default(),
                clocks: Default::default(),
            }],
        );
        assert_eq!(host.peer_liveness("cloud-1"), zeron_rpc::PeerLiveness::Dark);
        assert_eq!(host.peer_liveness("laptop"), zeron_rpc::PeerLiveness::Live);
    }

    /// A claimed row doesn't know its parent until the chat's `createChat`
    /// lands, which records `parentChatId` even when it has none; a row this
    /// host never claimed always knows it.
    #[tokio::test]
    async fn a_claimed_chat_knows_its_parent_once_its_create_lands() {
        use super::*;

        let dir = tempfile::tempdir().unwrap();
        let host = WorkspaceHost::open(
            Arc::new(DocsStore::open(dir.path()).unwrap()),
            WorkspaceHostConfig {
                device_id: "test-device".into(),
                device_name: "Test device".into(),
                platform: "macos".into(),
                org_id: "test-org".into(),
                user_id: "test-user".into(),
                edge: None,
                local_only: false,
            },
        )
        .unwrap();
        host.create_chat("created", None, Some("test-device"), None, None)
            .unwrap();
        assert!(!host.parent_unknown("created"));

        host.claim_chat("claimed", Some("/tmp")).unwrap();
        assert!(host.parent_unknown("claimed"));
        let mut chat = host.chat("claimed").unwrap().expect("the claimed row");
        chat.parent_chat_id = None;
        host.mutate(|doc| doc.upsert_chat(&chat)).unwrap();
        assert!(!host.parent_unknown("claimed"));
    }

    #[tokio::test]
    async fn sidebar_preferences_watch_preserves_explicit_empty_state() {
        use super::*;

        let dir = tempfile::tempdir().unwrap();
        let host = WorkspaceHost::open(
            Arc::new(DocsStore::open(dir.path()).unwrap()),
            WorkspaceHostConfig {
                device_id: "test-device".into(),
                device_name: "Test device".into(),
                platform: "macos".into(),
                org_id: "test-org".into(),
                user_id: "test-user".into(),
                edge: None,
                local_only: false,
            },
        )
        .unwrap();
        let mut preferences = host.watch_sidebar_preferences();
        assert!(!preferences.borrow().initialized);

        host.change_sidebar_pin(&zeron_proto::SidebarPinChange::Unpin {
            session_id: "absent".into(),
        })
        .unwrap();
        host.inner.publish();
        assert!(preferences.has_changed().unwrap());
        let state = preferences.borrow_and_update();
        assert!(state.initialized);
        assert!(!state.synced);
        assert!(state.pinned_session_ids.is_empty());
        let first_revision = state.revision;
        drop(state);
        let acknowledgement = host.sidebar_preferences_snapshot();
        assert_eq!(acknowledgement.revision, first_revision);
        assert!(
            !preferences.has_changed().unwrap(),
            "unchanged acknowledgements must not churn watches"
        );
        host.create_chat("cached", None, Some("test-device"), None, None)
            .unwrap();
        host.change_sidebar_pin(&zeron_proto::SidebarPinChange::Pin {
            session_id: "cached".into(),
            after: None,
            before: None,
        })
        .unwrap();
        let acknowledgement = host.sidebar_preferences_snapshot();
        assert!(acknowledgement.revision > first_revision);
        assert_eq!(*preferences.borrow(), acknowledgement);
        host.change_sidebar_pin(&zeron_proto::SidebarPinChange::Section {
            change: zeron_proto::SidebarSectionChange::Create {
                id: "focus".into(),
                name: "Focus".into(),
            },
        })
        .unwrap();
        let sections = host.sidebar_preferences_snapshot();
        assert!(sections.revision > acknowledgement.revision);
        assert_eq!(sections.sections[0].name, "Focus");
        assert_eq!(*preferences.borrow(), sections);
        host.change_sidebar_pin(&zeron_proto::SidebarPinChange::Section {
            change: zeron_proto::SidebarSectionChange::Collapse {
                id: "focus".into(),
                collapsed: true,
            },
        })
        .unwrap();
        let collapsed = host.sidebar_preferences_snapshot();
        assert!(collapsed.revision > sections.revision);
        assert!(collapsed.sections[0].collapsed);
        assert_eq!(*preferences.borrow(), collapsed);
    }

    /// A pre-fix `registry1` snapshot: one never-acked batch per session-row
    /// touch. Marking each batch in flight as it is written stops the doc
    /// coalescing; `in_flight` is not persisted, so it reloads all-unsent.
    fn save_bloated_registry(store: &zeron_sync::DocsStore, touches: usize) -> usize {
        use super::*;

        let mut doc = RegistryDoc::new("test-device");
        for i in 0..touches {
            doc.upsert_session(&running_session(
                Utc::now() + chrono::Duration::milliseconds(i as i64),
            ))
            .unwrap();
            doc.take_pushable();
        }
        assert_eq!(doc.pending_len(), touches);
        let bytes = doc.to_bytes().unwrap();
        store.save_snapshot(REGISTRY_DOC_ID, &bytes).unwrap();
        bytes.len()
    }

    fn running_session(at: chrono::DateTime<chrono::Utc>) -> zeron_proto::Session {
        zeron_proto::Session {
            chat_id: "chat-1".into(),
            device_id: "test-device".into(),
            status: zeron_proto::SessionStatus::Working,
            last_completed_turn: None,
            started_at: None,
            updated_at: at,
            last_turn_outcome: None,
            terminal_activity: None,
            running_subagents: 0,
            background_tasks: Vec::new(),
            waiting: None,
            live: Default::default(),
            blocked_on_wait: false,
        }
    }

    #[tokio::test]
    async fn local_profile_compacts_a_bloated_registry_and_never_queues() {
        use super::*;

        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(DocsStore::open(dir.path()).unwrap());
        let bloated = save_bloated_registry(&store, 5_000);
        let host = WorkspaceHost::open(
            store.clone(),
            WorkspaceHostConfig {
                device_id: "test-device".into(),
                device_name: "Test device".into(),
                platform: "macos".into(),
                org_id: "test-org".into(),
                user_id: "test-user".into(),
                edge: None,
                local_only: true,
            },
        )
        .unwrap();
        assert_eq!(host.read(|doc| doc.pending_len()), 0);
        assert_eq!(host.read_sessions().unwrap().len(), 1);
        // The boot save already persisted the compacted snapshot.
        let saved = store.load_snapshot(REGISTRY_DOC_ID).unwrap().unwrap();
        assert!(saved.len() * 100 < bloated, "{} vs {bloated}", saved.len());
        assert_eq!(
            RegistryDoc::from_bytes(&saved, "test-device")
                .unwrap()
                .pending_len(),
            0
        );

        // The 10 s running-chat heartbeat no longer accumulates anything.
        for i in 0..100 {
            host.record_session(&running_session(Utc::now() + chrono::Duration::seconds(i)));
        }
        assert_eq!(host.read(|doc| doc.pending_len()), 0);
    }

    #[tokio::test]
    async fn synced_profile_coalesces_a_bloated_registry() {
        use super::*;

        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(DocsStore::open(dir.path()).unwrap());
        save_bloated_registry(&store, 5_000);
        let host = WorkspaceHost::open(
            store.clone(),
            WorkspaceHostConfig {
                device_id: "test-device".into(),
                device_name: "Test device".into(),
                platform: "macos".into(),
                org_id: "test-org".into(),
                user_id: "test-user".into(),
                // Unreachable edge: writes queue (and retry) without acks.
                edge: Some(EdgeConfig::with_static_token("http://127.0.0.1:1", "test")),
                local_only: false,
            },
        )
        .unwrap();
        // The session row and this boot's device row: in flight at most once
        // plus one coalesced unsent op each.
        assert!(host.read(|doc| doc.pending_ops_len()) <= 4);
        for i in 0..100 {
            host.record_session(&running_session(Utc::now() + chrono::Duration::seconds(i)));
        }
        assert!(host.read(|doc| doc.pending_ops_len()) <= 4);
        let saved = store.load_snapshot(REGISTRY_DOC_ID).unwrap().unwrap();
        assert!(
            RegistryDoc::from_bytes(&saved, "test-device")
                .unwrap()
                .pending_ops_len()
                <= 4
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn boot_compaction_reclaims_the_freed_store_pages() {
        use super::*;

        let dir = tempfile::tempdir().unwrap();
        let on_disk = || {
            ["docs.sqlite3", "docs.sqlite3-wal"]
                .iter()
                .map(|f| std::fs::metadata(dir.path().join(f)).map_or(0, |m| m.len()))
                .sum::<u64>()
        };
        // The store opens (and runs its own maintenance) BEFORE the registry
        // shrinks, exactly as at boot.
        let store = Arc::new(DocsStore::open(dir.path()).unwrap());
        // ~40 MiB of never-acked writes, built as raw snapshot JSON.
        let mut snapshot: serde_json::Value =
            serde_json::from_slice(&RegistryDoc::new("test-device").to_bytes().unwrap()).unwrap();
        let preview = "x".repeat(8 * 1024);
        snapshot["pending"] = (0..5_000)
            .map(|i| {
                serde_json::json!({
                    "batch": format!("b-{i}"),
                    "ops": [{
                        "kind": "chats",
                        "id": "chat-1",
                        "op": "update",
                        "set": { "lastMessagePreview": preview },
                        "hlc": format!("{:013}-000000-test-device", i + 1),
                    }],
                })
            })
            .collect();
        store
            .save_snapshot(REGISTRY_DOC_ID, &serde_json::to_vec(&snapshot).unwrap())
            .unwrap();
        let bloated = on_disk();
        assert!(bloated > 40 * 1024 * 1024, "{bloated}");

        let _host = WorkspaceHost::open(
            store.clone(),
            WorkspaceHostConfig {
                device_id: "test-device".into(),
                device_name: "Test device".into(),
                platform: "macos".into(),
                org_id: "test-org".into(),
                user_id: "test-user".into(),
                edge: None,
                local_only: true,
            },
        )
        .unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while on_disk() * 4 > bloated {
            assert!(
                std::time::Instant::now() < deadline,
                "store not reclaimed after the boot compaction"
            );
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    }

    #[test]
    fn boot_repairs_the_legacy_unknown_device_sentinel() {
        assert_eq!(
            device_name_on_boot(Some("unknown-device"), "MacBook Pro"),
            "MacBook Pro"
        );
    }

    #[test]
    fn boot_preserves_a_user_selected_device_name() {
        assert_eq!(
            device_name_on_boot(Some("Work laptop"), "MacBook Pro"),
            "Work laptop"
        );
    }

    #[test]
    fn linked_worktree_resolves_to_the_checkout_root() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("proj");
        let wt = dir.path().join("clever-ember");
        std::fs::create_dir_all(root.join(".git").join("worktrees").join("clever-ember")).unwrap();
        std::fs::create_dir_all(&wt).unwrap();
        std::fs::write(
            wt.join(".git"),
            format!(
                "gitdir: {}\n",
                root.join(".git/worktrees/clever-ember").display()
            ),
        )
        .unwrap();
        assert_eq!(
            linked_worktree_root(&wt).as_deref(),
            Some(root.to_str().unwrap())
        );
    }

    #[test]
    fn primary_checkouts_and_plain_folders_resolve_to_none() {
        let dir = tempfile::tempdir().unwrap();
        // Primary checkout: `.git` is a directory.
        let primary = dir.path().join("primary");
        std::fs::create_dir_all(primary.join(".git")).unwrap();
        assert_eq!(linked_worktree_root(&primary), None);
        // Not a repo at all.
        let plain = dir.path().join("plain");
        std::fs::create_dir_all(&plain).unwrap();
        assert_eq!(linked_worktree_root(&plain), None);
        // A `.git` file pointing somewhere that is not `<root>/.git/worktrees/<name>`.
        let odd = dir.path().join("odd");
        std::fs::create_dir_all(&odd).unwrap();
        std::fs::write(odd.join(".git"), "gitdir: /somewhere/else\n").unwrap();
        assert_eq!(linked_worktree_root(&odd), None);
    }
}
