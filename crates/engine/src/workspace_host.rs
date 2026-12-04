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

pub const WORKSPACE_DOC_ID: &str = "workspace2";
const LEGACY_WORKSPACE_DOC_ID: &str = "workspace";
pub const DEFAULT_ORG_ID: &str = "dev-org";
pub const DEFAULT_USER_ID: &str = "dev-user";
const PRESENCE_INTERVAL_MS: u64 = 15_000;
const DIAL_GATE_WARMUP_MS: i64 = 60_000;
const DIAL_GATE_DARK_MS: i64 = 5 * 60_000;

const PRESENCE_FRESH_MS: i64 = 45_000;
const RELAY_PROBE_INTERVAL_MS: u64 = 30_000;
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

const RELAY_PROBE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);
const SNAPSHOT_DEBOUNCE_MS: u64 = 1_000;
const REMOTE_SNAPSHOT_DEBOUNCE_MS: u64 = 30_000;

pub(crate) const JOIN_RETRY_BASE: std::time::Duration = std::time::Duration::from_millis(500);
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
        None => false,
    }
}

const REGISTRY_PROBE_QUIET: std::time::Duration = std::time::Duration::from_secs(900);
const PRESENCE_DEAF_REDIAL_MS: i64 = 60_000;

#[derive(Default)]
struct PresenceWatch {
    armed: bool,
    dark_since_ms: i64,
    probed: bool,
}

pub(crate) fn join_retry_jitter() -> std::time::Duration {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    std::time::Duration::from_millis(u64::from(nanos) % 500)
}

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
    pub device_name: String,
    pub platform: String,
    pub org_id: String,
    pub user_id: String,
    pub edge: Option<EdgeConfig>,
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
    registry_synced_tx: watch::Sender<bool>,
    changed_tx: watch::Sender<u64>,
    presence_seen: Mutex<std::collections::HashMap<String, i64>>,
    claimed: Mutex<std::collections::HashSet<String>>,
    peer_alive: Mutex<Option<PeerAliveHook>>,
    presence_watch: Mutex<PresenceWatch>,
    room_joined_at: std::sync::atomic::AtomicI64,
    local_unsaved: AtomicBool,
    registry_base: Mutex<Option<RegistryBase>>,
    published: Mutex<Option<PublishedVersions>>,
    #[cfg(test)]
    snapshot_saves: std::sync::atomic::AtomicUsize,
    #[cfg(test)]
    whole_saves: std::sync::atomic::AtomicUsize,
}

struct RegistryBase {
    token: u64,
    base_bytes: usize,
    delta_bytes: usize,
    delta_rows: usize,
}

const REGISTRY_DELTA_MIN_BUDGET: usize = 1024 * 1024;
const REGISTRY_DELTA_ROWS: usize = 512;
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

pub type PeerAliveHook = Arc<dyn Fn(&str) + Send + Sync>;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

const SLOW_REGISTRY_LOCK: std::time::Duration = std::time::Duration::from_millis(5);

thread_local! {
    static REGISTRY_LOCKS_HELD: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

pub(crate) fn registry_locks_held() -> u32 {
    REGISTRY_LOCKS_HELD.with(|held| held.get())
}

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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredHarnessSession {
    pub session_id: String,
    pub cwd: Option<String>,
    pub harness: Option<HarnessId>,
}

#[derive(Clone)]
pub struct WorkspaceHost {
    inner: Arc<WorkspaceHostInner>,
}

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

    pub fn open(store: Arc<DocsStore>, config: WorkspaceHostConfig) -> Result<Self, EngineError> {
        let stored = load_registry(&store, &config.device_id)?;
        let mut doc = match stored {
            Some(doc) => doc,
            None => {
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
        doc.set_local_only(config.local_only);
        store.delete_snapshot(LEGACY_WORKSPACE_DOC_ID).ok();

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
            created_at: existing.and_then(|d| d.created_at).or(Some(now)),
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
        host.inner.dedupe_own_name();
        if let Err(error) = host.inner.persist(true) {
            tracing::warn!(%error, "registry snapshot save failed");
        }
        let store = host.inner.store.clone();
        tokio::task::spawn_blocking(move || store.reclaim_free_space());
        host.join_room();
        tokio::spawn(workspace_task(Arc::downgrade(&host.inner), changed_rx));
        if host.inner.config.edge.is_some() {
            tokio::spawn(relay_probe_task(Arc::downgrade(&host.inner)));
        }
        Ok(host)
    }

    fn join_room(&self) {
        let Some(edge) = &self.inner.config.edge else {
            return;
        };
        let org_id = self.inner.config.org_id.clone();
        let url = edge.room_url(format!("/registry/{org_id}/ws"));
        self.spawn_join(url, edge.token_changes(), Some(edge.token.clone()));
    }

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
        self.mutate(|doc| doc.set_local_only(false));
        let org_id = self.inner.config.org_id.clone();
        let reg = self.inner.reg.clone();
        let device_id = self.inner.config.device_id.clone();
        let weak = Arc::downgrade(&self.inner);
        tokio::spawn(async move {
            let mut wake = zeron_sync::wake::subscribe();
            let mut online = zeron_sync::wake::subscribe_online();
            let mut backoff = JOIN_RETRY_BASE;
            loop {
                if weak.upgrade().is_none() {
                    return;
                }
                let tuning = RegistryTuning {
                    probe_quiet: REGISTRY_PROBE_QUIET,
                    ..RegistryTuning::default()
                };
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
                        drop(client);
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

    pub fn disconnect_edge(&self) {
        lock(&self.inner.room).take();
    }

    pub fn set_peer_alive_hook(&self, hook: PeerAliveHook) {
        *lock(&self.inner.peer_alive) = Some(hook);
    }

    #[doc(hidden)]
    pub fn upsert_device_row(&self, device: &Device) {
        if let Err(err) = self.mutate(|doc| doc.upsert_device(device)) {
            tracing::warn!(error = %err, "device row upsert failed");
        }
    }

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
                let joined_at = self
                    .inner
                    .room_joined_at
                    .load(std::sync::atomic::Ordering::Relaxed);
                if joined_at == 0 || now.saturating_sub(joined_at) < DIAL_GATE_WARMUP_MS {
                    return Unknown;
                }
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

    pub fn probe(&self) {
        if let Some(room) = lock(&self.inner.room).as_ref() {
            room.probe();
        }
    }

    pub fn sync_status(&self) -> Option<zeron_sync::RoomStatsSnapshot> {
        lock(&self.inner.room).as_ref().map(|room| room.stats())
    }

    pub fn reconnect_state(&self) -> Option<zeron_sync::ReconnectState> {
        lock(&self.inner.room)
            .as_ref()
            .map(|room| room.reconnect_state())
    }

    pub fn edge_expected(&self) -> bool {
        self.inner.config.edge.is_some()
    }

    pub fn edge(&self) -> Option<&EdgeConfig> {
        self.inner.config.edge.as_ref()
    }

    pub fn org_id(&self) -> &str {
        &self.inner.config.org_id
    }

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

    pub fn chat(&self, chat_id: &str) -> Result<Option<Chat>, EngineError> {
        Ok(self.read(|doc| doc.chat(chat_id))?)
    }

    pub fn parent_unknown(&self, chat_id: &str) -> bool {
        lock(&self.inner.claimed).contains(chat_id)
            && !self.read(|doc| doc.chat_parent_recorded(chat_id))
    }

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

    pub fn cloud_agent_choices(&self, harness: HarnessId) -> zeron_doc::CloudAgentChoices {
        self.read(|doc| doc.cloud_agent_choices(harness.as_str()))
    }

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
            self.inner.persist(true)?;
        }
        Ok(())
    }

    #[track_caller]
    pub fn orchestration_state(&self) -> zeron_proto::orchestration::OrchestrationState {
        self.read(|doc| doc.read_orchestration())
    }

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

    #[cfg(test)]
    pub(crate) fn kind_version(&self, kind: &str) -> u64 {
        self.read(|doc| doc.kind_version(kind))
    }

    pub(crate) fn registry_stats(&self) -> (Vec<(String, usize)>, usize) {
        self.read(|doc| (doc.row_counts(), doc.pending_ops_len()))
    }

    pub fn watch_orchestration_rows(
        &self,
    ) -> watch::Receiver<zeron_proto::orchestration::OrchestrationState> {
        self.inner.orchestration_tx.subscribe()
    }

    pub fn watch_progress_rows(&self) -> watch::Receiver<Vec<zeron_proto::orchestration::Progress>> {
        self.inner.progress_tx.subscribe()
    }

    pub fn watch_scratchpad(&self) -> watch::Receiver<zeron_proto::scratchpad::ScratchpadState> {
        self.inner.scratchpad_tx.subscribe()
    }

    pub fn watch_plugin_switches(&self) -> watch::Receiver<std::collections::BTreeMap<String, bool>> {
        self.inner.plugin_switches_tx.subscribe()
    }

    pub fn plugin_switch(&self, id: &str) -> Option<bool> {
        self.read(|doc| doc.plugin_switch(id))
    }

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

    pub fn set_plugin_switch(&self, id: &str, on: bool) -> Result<bool, EngineError> {
        let (written, switches) = self.mutate(|doc| {
            doc.set_plugin_switch(id, on).map(|written| (written, doc.plugin_switches()))
        })?;
        publish_if_changed(&self.inner.plugin_switches_tx, switches);
        Ok(written)
    }

    pub fn is_cloud(&self) -> bool {
        self.inner.config.platform == zeron_proto::CLOUD_PLATFORM
    }

    #[track_caller]
    pub fn read_orchestration_with<R>(&self, f: impl FnOnce(&RegistryDoc) -> R) -> R {
        self.read(f)
    }

    #[track_caller]
    pub fn write_orchestration<R>(&self, f: impl FnOnce(&mut RegistryDoc) -> R) -> R {
        self.mutate(f)
    }

    pub fn set_chat_parent(
        &self,
        chat_id: &str,
        parent: Option<(&str, zeron_proto::ChildKind)>,
    ) -> Result<bool, EngineError> {
        Ok(self.mutate(|doc| doc.set_chat_parent(chat_id, parent))?)
    }

    pub fn watch_chats(&self) -> watch::Receiver<Vec<Chat>> {
        self.inner.chats_tx.subscribe()
    }

    pub fn watch_devices(&self) -> watch::Receiver<Vec<Device>> {
        self.inner.devices_tx.subscribe()
    }

    pub fn watch_session_rows(&self) -> watch::Receiver<Vec<Session>> {
        self.inner.sessions_tx.subscribe()
    }

    pub fn watch_spaces(&self) -> watch::Receiver<Vec<Space>> {
        self.inner.spaces_tx.subscribe()
    }

    pub fn watch_sidebar_preferences(&self) -> watch::Receiver<SidebarPreferencesState> {
        self.inner.sidebar_preferences_tx.subscribe()
    }

    pub fn sidebar_preferences_snapshot(&self) -> SidebarPreferencesState {
        let synced = self.sync_status().is_some_and(|status| status.synced);
        let doc = lock_registry(&self.inner.reg);
        self.inner.publish_sidebar_preferences(&doc, synced);
        self.inner.sidebar_preferences_tx.borrow().clone()
    }

    pub fn merged_sessions(&self, local: &watch::Receiver<Vec<Session>>) -> Vec<Session> {
        merge_sessions(
            &self.inner.config.device_id,
            &self.inner.sessions_tx.borrow(),
            &local.borrow(),
        )
    }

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
                    break;
                }
            }
        });
        rx
    }

    pub fn chat_deleted(&self, chat_id: &str) -> bool {
        self.read(|doc| doc.chat_deleted(chat_id))
    }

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

    pub fn claim_chat(&self, chat_id: &str, cwd: Option<&str>) -> Result<(), EngineError> {
        if self.read(|doc| doc.chat(chat_id))?.is_some() {
            return Ok(());
        }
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

    pub fn chat_config(&self, chat_id: &str) -> Option<ChatConfig> {
        match self.read(|doc| doc.chat(chat_id)) {
            Ok(chat) => chat.and_then(|c| c.config),
            Err(err) => {
                tracing::warn!(chat = %chat_id, error = %err, "registry chat read failed");
                None
            }
        }
    }

    pub fn note_message(&self, chat_id: &str, text: &str) {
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

    pub fn record_session(&self, session: &Session) {
        if self.chat_deleted(&session.chat_id) {
            return;
        }
        if let Err(err) = self.mutate(|doc| doc.upsert_session(session)) {
            tracing::warn!(chat = %session.chat_id, error = %err, "registry session write failed");
        }
    }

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
            return Ok(());
        }
        let space = match space_id {
            Some(space_id) => match self.read(|doc| doc.space(space_id))? {
                Some(space) => Some(space),
                None => return Err(EngineError::Other(format!("no such space: {space_id}"))),
            },
            None => None,
        };
        let host_device = match (&space, device_id, host) {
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
                room_gen: Some(2),
                harness_session_cwd: None,
                harness_session_harness: None,
                space_id: space.as_ref().map(|s| s.id.clone()),
                last_seen_at: None,
                child_kind: child_kind.filter(|_| parent.is_some()),
                parent_chat_id: parent,
                sleep: None,
                started_by: None,
            })
        })?;
        Ok(())
    }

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

    pub fn delete_space(&self, space_id: &str) -> Result<DeletedSpace, EngineError> {
        Ok(self.mutate(|doc| doc.delete_space(space_id))?)
    }

    pub fn set_chat_sleep(
        &self,
        chat_id: &str,
        until: Option<chrono::DateTime<Utc>>,
    ) -> Result<bool, EngineError> {
        Ok(self.mutate(|doc| doc.set_chat_sleep(chat_id, until, Utc::now()))?)
    }

    pub fn wake_chat(&self, chat_id: &str, at: chrono::DateTime<Utc>) -> Result<bool, EngineError> {
        Ok(self.mutate(|doc| doc.wake_chat(chat_id, at))?)
    }

    pub fn mark_chat_seen(
        &self,
        chat_id: &str,
        at: chrono::DateTime<Utc>,
    ) -> Result<bool, EngineError> {
        Ok(self.mutate(|doc| doc.set_chat_seen(chat_id, at))?)
    }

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

    pub fn set_chat_activity(
        &self,
        chat_id: &str,
        last_message_at: Option<i64>,
        created_at: Option<i64>,
    ) -> Result<bool, EngineError> {
        Ok(self.mutate(|doc| doc.set_chat_activity(chat_id, last_message_at, created_at))?)
    }

    pub fn set_chat_host(&self, chat_id: &str, device_id: &str) -> Result<bool, EngineError> {
        Ok(self.mutate(|doc| doc.set_chat_host(chat_id, device_id))?)
    }

    pub fn import_chat_row(&self, chat: &Chat) -> Result<(), EngineError> {
        Ok(self.mutate(|doc| doc.upsert_chat(chat))?)
    }

    pub fn import_space_row(&self, space: &Space) -> Result<(), EngineError> {
        Ok(self.mutate(|doc| doc.upsert_space(space))?)
    }

    pub fn set_chat_room_gen(&self, chat_id: &str, room_gen: u32) -> Result<bool, EngineError> {
        Ok(self.mutate(|doc| doc.set_chat_room_gen(chat_id, room_gen))?)
    }

    pub fn set_chat_archived(&self, chat_id: &str, archived: bool) -> Result<bool, EngineError> {
        Ok(self.mutate(|doc| doc.set_chat_archived(chat_id, archived))?)
    }

    pub fn set_chat_config(&self, chat_id: &str, config: &ChatConfig) -> Result<bool, EngineError> {
        Ok(self.mutate(|doc| doc.set_chat_config(chat_id, config))?)
    }

    /// Atomically replace `chat_id`'s config with `replacement` only if the
    /// current stored config in the registry still equals `expected`.
    pub fn set_chat_config_if(
        &self,
        chat_id: &str,
        expected: &ChatConfig,
        replacement: &ChatConfig,
    ) -> Result<bool, EngineError> {
        Ok(self.mutate(|doc| -> Result<bool, zeron_doc::DocError> {
            let current = doc.chat(chat_id)?.and_then(|c| c.config);
            if current.as_ref() != Some(expected) {
                return Ok(false);
            }
            doc.set_chat_config(chat_id, replacement)
        })?)
    }

    pub fn delete_chat(&self, chat_id: &str) -> Result<bool, EngineError> {
        Ok(self.mutate(|doc| doc.delete_chat(chat_id))?)
    }

    pub fn rename_device(&self, device_id: &str, name: &str) -> Result<bool, EngineError> {
        Ok(self.mutate(|doc| doc.rename_device(device_id, name))?)
    }

    pub fn delete_device(&self, device_id: &str) -> Result<bool, EngineError> {
        Ok(self.mutate(|doc| doc.delete_device(device_id))?)
    }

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

    pub fn set_chat_cwd(&self, chat_id: &str, cwd: &str) -> Result<bool, EngineError> {
        Ok(self.mutate(|doc| doc.set_chat_cwd(chat_id, cwd))?)
    }

    pub fn set_chat_checkout(&self, chat_id: &str, checkout_id: &str) -> Result<bool, EngineError> {
        Ok(self.mutate(|doc| doc.set_chat_checkout(chat_id, checkout_id))?)
    }

    pub fn flush(&self) {
        self.inner.save_compacted();
    }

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

    fn on_registry_event(
        &self,
        event: Result<zeron_sync::RegistryEvent, tokio::sync::broadcast::error::RecvError>,
    ) -> bool {
        use tokio::sync::broadcast::error::RecvError;
        match event {
            Ok(zeron_sync::RegistryEvent::Connected) => {
                self.room_joined_at
                    .store(now_ms(), std::sync::atomic::Ordering::Relaxed);
                self.bump_changed();
            }
            Ok(zeron_sync::RegistryEvent::Applied) => self.bump_changed(),
            Ok(zeron_sync::RegistryEvent::Presence) => self.publish_presence(),
            Ok(zeron_sync::RegistryEvent::Disconnected) => {}
            Err(RecvError::Lagged(_)) => self.bump_changed(),
            Err(RecvError::Closed) => return false,
        }
        true
    }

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
        let owns_sidebar = self.config.platform != zeron_proto::CLOUD_PLATFORM;
        let mut published = lock(&self.published);
        let mut doc = lock_registry(&self.reg);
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
        *published = (!failed).then_some(now);
    }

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

    fn overlay_presence(&self, devices: &mut [Device]) {
        let mut alive_peers: Vec<String> = Vec::new();
        {
            let room = lock(&self.room);
            let mut live_map = room
                .as_ref()
                .map(|room| room.presence())
                .unwrap_or_default();
            if let Some(at) = room.as_ref().and_then(|room| room.own_presence()) {
                let entry = live_map.entry(self.config.device_id.clone()).or_insert(at);
                *entry = (*entry).max(at);
            }
            let mut seen = lock(&self.presence_seen);
            let now = now_ms();
            let mut live_fresh_peers = 0usize;
            for device in devices.iter_mut() {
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

    fn row_deltas_outstanding(&self) -> bool {
        lock(&self.registry_base).as_ref().is_some_and(|base| base.delta_rows > 0)
    }

    fn save_compacted(&self) {
        if let Err(error) = self.persist(true) {
            tracing::warn!(%error, "registry snapshot save failed");
        }
    }

    fn persist(&self, compact: bool) -> Result<usize, EngineError> {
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

    fn presence_tick(&self) {
        if let Some(room) = lock(&self.room).as_ref() {
            room.set_presence(now_ms());
        }
    }
}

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
        target = std::fs::canonicalize(path.join(target)).ok()?;
    }
    let worktrees = target.parent()?;
    let dot_git = worktrees.parent()?;
    if worktrees.file_name()? != "worktrees" || dot_git.file_name()? != ".git" {
        return None;
    }
    Some(dot_git.parent()?.to_string_lossy().into_owned())
}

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

async fn relay_probe_task(weak: Weak<WorkspaceHostInner>) {
    let mut tick =
        zeron_sync::wake::beat_interval(std::time::Duration::from_millis(RELAY_PROBE_INTERVAL_MS));
    let client = reqwest::Client::new();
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
            continue;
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
        if refreshed && let Some(inner) = weak.upgrade() {
            inner.publish_presence();
        }
    }
}

async fn workspace_task(weak: Weak<WorkspaceHostInner>, mut changed_rx: watch::Receiver<u64>) {
    let synced = weak
        .upgrade()
        .is_some_and(|inner| inner.config.edge.is_some());
    let mut presence =
        zeron_sync::wake::beat_interval(std::time::Duration::from_millis(PRESENCE_INTERVAL_MS));
    let mut save_deadline: Option<tokio::time::Instant> = None;
    let mut last_change = tokio::time::Instant::now();
    let mut oldest_delta: Option<tokio::time::Instant> = None;
    loop {
        let sleep_until = save_deadline.unwrap_or_else(tokio::time::Instant::now);
        let compact_at = oldest_delta.map(|oldest| {
            (last_change + REGISTRY_COMPACT_WHEN_QUIET).min(oldest + REGISTRY_COMPACT_AT_MOST_EVERY)
        });
        tokio::select! {
            changed = changed_rx.changed() => {
                if changed.is_err() {
                    break;
                }
                last_change = tokio::time::Instant::now();
                let Some(inner) = weak.upgrade() else { break };
                inner.publish();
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
            let status = resp.status();
            if matches!(status.as_u16(), 400 | 413) {
                // The room refused this batch; the body says why.
                let body = resp.text().await.unwrap_or_default();
                return Err(zeron_sync::SyncError::Refused(if body.is_empty() {
                    format!("registry push http {status}")
                } else {
                    body
                }));
            }
            if !status.is_success() {
                return Err(zeron_sync::SyncError::Protocol(format!(
                    "registry push http {status}"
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
        let names: Vec<String> = host.read_devices().unwrap().into_iter().map(|d| d.name).collect();
        assert!(names.contains(&"Honeypot".to_string()), "{names:?}");

        host.rename_device("test-device", "studio").unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        assert_eq!(own_name(&host), "studio");
        host.upsert_device_row(&older("other-older", "laptop"));
        host.rename_device("test-device", "Laptop").unwrap();
        settled(host.clone(), "Laptop-1").await;
    }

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
            let store = DocsStore::open(dir.path()).unwrap();
            load_registry(&store, "test-device").unwrap().unwrap().read_all().unwrap()
        };
        tokio::time::sleep(std::time::Duration::from_millis(1_500)).await;

        host.inner.bump_changed();
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        host.create_space("kept", "test-device", "/project", None, false).unwrap();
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
        tokio::time::sleep(std::time::Duration::from_millis(1_300)).await;
        assert!(store.row_delta_stats(REGISTRY_DOC_ID).unwrap().0 > 0, "no row delta was written");
        tokio::time::sleep(REGISTRY_COMPACT_WHEN_QUIET + std::time::Duration::from_millis(1_000)).await;
        assert_eq!(store.row_delta_stats(REGISTRY_DOC_ID).unwrap(), (0, 0), "row deltas never folded in");
        let loaded = load_registry(&store, "test-device").unwrap().unwrap();
        assert_eq!(loaded.read_spaces().unwrap()[0].id, "space");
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

        let loaded = load_registry(&store, "test-device").unwrap().unwrap();
        assert_eq!(loaded.read_sessions().unwrap(), host.read_sessions().unwrap());
        assert_eq!(loaded.read_chats().unwrap(), host.read_chats().unwrap());
        host.flush();
        assert_eq!(store.row_delta_stats(REGISTRY_DOC_ID).unwrap(), (0, 0));
        assert_eq!(whole(), whole_before + 1);
        let loaded = load_registry(&store, "test-device").unwrap().unwrap();
        assert_eq!(loaded.read_sessions().unwrap(), host.read_sessions().unwrap());
    }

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
                local_only: true,
            },
        )
        .unwrap();
        let saves = || host.inner.snapshot_saves.load(std::sync::atomic::Ordering::Relaxed);
        tokio::time::sleep(std::time::Duration::from_millis(1_500)).await;
        host.flush();
        let base = saves();

        host.inner.bump_changed();
        tokio::time::sleep(std::time::Duration::from_millis(1_500)).await;
        assert_eq!(saves(), base, "a server-only change saved within the second");

        host.create_space("space", "test-device", "/project", None, false).unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(1_500)).await;
        assert_eq!(saves(), base + 1, "a local write must save within the second");

        host.inner.bump_changed();
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        host.rename_space("space", Some("Renamed")).unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(1_500)).await;
        assert_eq!(saves(), base + 2);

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
        assert_eq!(
            host.peer_liveness("cloud-1"),
            zeron_rpc::PeerLiveness::Unknown
        );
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
        let saved = store.load_snapshot(REGISTRY_DOC_ID).unwrap().unwrap();
        assert!(saved.len() * 100 < bloated, "{} vs {bloated}", saved.len());
        assert_eq!(
            RegistryDoc::from_bytes(&saved, "test-device")
                .unwrap()
                .pending_len(),
            0
        );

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
                edge: Some(EdgeConfig::with_static_token("http://127.0.0.1:1", "test")),
                local_only: false,
            },
        )
        .unwrap();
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
        let store = Arc::new(DocsStore::open(dir.path()).unwrap());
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
        let primary = dir.path().join("primary");
        std::fs::create_dir_all(primary.join(".git")).unwrap();
        assert_eq!(linked_worktree_root(&primary), None);
        let plain = dir.path().join("plain");
        std::fs::create_dir_all(&plain).unwrap();
        assert_eq!(linked_worktree_root(&plain), None);
        let odd = dir.path().join("odd");
        std::fs::create_dir_all(&odd).unwrap();
        std::fs::write(odd.join(".git"), "gitdir: /somewhere/else\n").unwrap();
        assert_eq!(linked_worktree_root(&odd), None);
    }
}
