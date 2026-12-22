pub mod consent;
pub mod elements;
#[cfg(target_os = "macos")]
pub mod file_events;
#[cfg(windows)]
#[path = "file_events_windows.rs"]
pub mod file_events;
pub mod grants;
pub mod live;
pub mod records;
pub mod surfaces;
pub mod github;
pub mod store;
pub mod commands;
pub mod db;
pub mod settings;
pub mod recovery;
pub mod remote;
pub mod templates;
pub mod retired_themes;
pub mod official;
pub mod tokens;
pub mod looks;
pub mod template_consent;
pub mod preview;
pub mod host_bar;
pub mod locales;
pub mod network;
pub mod plugin_menus;
pub mod switch;

use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    path::{Path, PathBuf},
    rc::{Rc, Weak},
    time::{Duration, Instant},
};

use serde_json::{Value as Json, json};
use zgx_desktop::{TaskSpawner, WindowContext, WindowFactory};
use zgx_script::{Capability, Plugin, ScriptHost, Shared, Value};

use crate::auth::text;
use crate::engine::{
    self,
    rpc::{Rpc, Watch},
};

const TEMPLATES_LOOK: Duration = Duration::from_secs(2);
const MISSING_ENTRY_RESCAN_TIMEOUT: Duration = Duration::from_secs(10);
const MISSING_SNAPSHOT_PROBLEM: &str = "Its snapshot files are missing on disk; it wasn't loaded.";
const OFFLINE_MISSING_SNAPSHOT_PROBLEM: &str =
    "Its snapshot files are missing on disk; it will reload when the engine reconnects.";
const LAUNCH_SETTLES: Duration = Duration::from_secs(20);
const INBOX: usize = 256;
const REQUESTS: usize = 32;
const LABEL: usize = 60;
const RESERVED: &[&str] = &["templates", "zeron", "app"];
const MOST_FALLBACKS: usize = 12;

pub(crate) fn json_value(json: &Json) -> Value {
    Value::from_json(&json.to_string()).unwrap_or(Value::Nil)
}

pub(crate) fn value_json(value: &Value) -> Json {
    serde_json::from_str(&value.to_json()).unwrap_or(Json::Null)
}

#[derive(Clone, Debug, Default)]
pub struct Item {
    pub json: Json,
}

impl Item {
    fn str(&self, key: &str) -> &str {
        self.json[key].as_str().unwrap_or("")
    }
    pub fn id(&self) -> &str {
        self.str("id")
    }
    pub fn name(&self) -> &str {
        let name = self.str("name");
        if name.is_empty() { self.id() } else { name }
    }
    pub fn status(&self) -> &str {
        self.str("status")
    }
    pub fn hash(&self) -> &str {
        self.str("hash")
    }
    /// One of Zeron's own whose switch is the account's (`"scope":
    /// "account"`): one switch for every device, set on this engine alone.
    pub fn account_switch(&self) -> bool {
        self.str("scope") == "account"
    }
    pub fn builtin(&self) -> bool {
        self.json["builtin"].as_bool().unwrap_or(false)
    }
    fn list(&self, at: &Json) -> Vec<String> {
        at.as_array()
            .into_iter()
            .flatten()
            .filter_map(|v| v.as_str().map(String::from))
            .collect()
    }
    pub fn permissions(&self) -> Vec<String> {
        self.list(&self.json["permissions"])
    }
    pub fn network_hosts(&self) -> Vec<String> {
        self.list(&self.json["network_hosts"])
    }
    pub fn change(&self) -> Vec<String> {
        self.list(&self.json["ui"]["change"])
    }
    pub fn may(&self, permission: &str) -> bool {
        self.status() == "on" && self.permissions().iter().any(|p| p == permission)
    }
    pub fn plugin(&self) -> Option<Plugin> {
        self.plugin_with(&builtin_dir())
    }

    /// `plugin`, Zeron's own plugins shipped in `builtin` (the app's
    /// plugins-builtin folder): a bundled built-in (`bundled`) loads from
    /// its folder there and may replace the app modules it names; any
    /// other loads from its snapshot with what its permissions give.
    pub(crate) fn plugin_with(&self, builtin: &Path) -> Option<Plugin> {
        if self.status() != "on" || RESERVED.contains(&self.id()) {
            return None;
        }
        let entry = self.json["entry"].as_str().filter(|e| !e.is_empty()).unwrap_or("init.luau");
        if entry.contains("..") || entry.starts_with('/') {
            return None;
        }
        let ui = &self.json["ui"];
        let mut grants = grants::capabilities(
            self.id(),
            &self.permissions(),
            &self.list(&ui["change"]),
            &self.list(&ui["replace"]),
        );
        let dir = match self.bundled(builtin) {
            Some(bundled) => {
                grants.extend(grants::bundled(&bundled.modules));
                bundled.dir
            }
            None => PathBuf::from(self.json["snapshot"].as_str()?),
        };
        Some(Plugin {
            name: self.id().into(),
            entry: dir.join(entry),
            grants,
        })
    }
    /// Its window's heap, in bytes: what its manifest asks for its service
    /// (`limits.memory_mb`, at most the engine's 512), its window too; none,
    /// zgx's default for a plugin. Never under that default: a window also
    /// holds what it draws, so a board needs more there than its service.
    pub fn window_memory(&self) -> Option<usize> {
        let mb = self.json["service_memory_mb"].as_u64().filter(|mb| *mb > 0)?;
        Some(((mb.min(512) as usize) << 20).max(crate::PLUGIN_MEMORY_LIMIT))
    }

    /// One of Zeron's own, shipped inside this app: the engine lists it as
    /// a built-in by Zeron, from the folder `builtin/<id>` as this window
    /// finds it on its own disk, whose manifest there names the same id.
    /// None for any other: a plugin you installed is never this, whatever
    /// its id or name (its folder is yours, and the engine lists one with a
    /// built-in's id as broken), nor is a list that says "built-in" of a
    /// folder elsewhere. What it's trusted with is read from the app's own
    /// folder, not the list: the app modules its manifest names
    /// (`app_modules`), which it may replace as the app's own code
    /// (`grants::bundled`). docs/plugins.md, "Zeron's own plugins".
    pub fn bundled(&self, builtin: &Path) -> Option<Bundled> {
        let id = self.id();
        let plain = !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
        if !plain || self.json["builtin"] != Json::Bool(true) || self.json["author"]["kind"] != "zeron" {
            return None;
        }
        let shipped = builtin.join(id).canonicalize().ok()?;
        let listed = Path::new(self.json["dir"].as_str()?).canonicalize().ok()?;
        // (Canonical both: a link in the app's folder reaching out of it is
        // no folder of the app's.)
        if listed != shipped || !shipped.starts_with(builtin.canonicalize().ok()?) {
            return None;
        }
        let manifest: Json = serde_json::from_slice(&std::fs::read(shipped.join("zeron-plugin.json")).ok()?).ok()?;
        if manifest["id"].as_str() != Some(id) {
            return None;
        }
        let modules = self.list(&manifest["app_modules"]);
        Some(Bundled { dir: shipped, modules })
    }
}

/// One of Zeron's own plugins as this window ships it (`Item::bundled`):
/// its folder in the app's plugins-builtin, and the app modules its
/// manifest there names (`app_modules`).
#[derive(Clone, Debug, PartialEq)]
pub struct Bundled {
    pub dir: PathBuf,
    pub modules: Vec<String>,
}

/// Each plugin's window heap as its manifest asks (`Item::window_memory`),
/// after `set_plugins`, which forgets those set before.
fn give_memory<'a>(host: &ScriptHost, items: impl IntoIterator<Item = &'a Item>) {
    for item in items {
        if let Some(bytes) = item.window_memory() {
            host.plugin_memory(item.id(), bytes);
        }
    }
}

#[derive(Default)]
struct Calls {
    shared: Option<Shared>,
    list: Vec<(String, Value)>,
}

#[derive(Default)]
struct Inbox {
    shared: Option<Shared>,
    list: Vec<Value>,
    seq: u64,
}

type Store = (Shared, serde_json::Map<String, Json>);

#[derive(Default)]
struct Gh {
    shared: Option<Shared>,
    prs: serde_json::Map<String, Json>,
    watches: github::Watches<Watch>,
}

const PAGE_SETTLE_LAUNCH: std::time::Duration = std::time::Duration::from_millis(1500);
const PAGE_SETTLE: std::time::Duration = std::time::Duration::from_millis(200);

pub struct Bridge {
    host: ScriptHost,
    page_due: Cell<bool>,
    page_published: Cell<bool>,
    network: network::Network,
    windows: WindowFactory,
    page: Shared,
    menus: Shared,
    requests: Shared,
    request_list: RefCell<Vec<Value>>,
    request_seq: Cell<u64>,
    state: Cell<&'static str>,
    items: RefCell<Vec<Item>>,
    dirs: RefCell<Option<(PathBuf, PathBuf)>>,
    loaded: RefCell<Vec<Plugin>>,
    exposed: RefCell<HashSet<String>>,
    calls: RefCell<HashMap<String, Calls>>,
    inbox: RefCell<HashMap<String, Inbox>>,
    item_menus: RefCell<BTreeMap<String, Vec<Value>>>,
    toasted: RefCell<HashMap<String, Instant>>,
    told: RefCell<HashSet<String>>,
    templates_root: Option<PathBuf>,
    uses_live_entry: bool,
    overlay: RefCell<live::Overlay>,
    laid: RefCell<live::Laid>,
    looking: Cell<bool>,
    look_again: Cell<bool>,
    chose: Cell<bool>,
    trust: RefCell<Option<live::Judged>>,
    failed_files: RefCell<recovery::Failures>,
    broken: RefCell<recovery::Failures>,
    fallbacks: RefCell<HashMap<String, usize>>,
    templates_page: Shared,
    failed_plugins: RefCell<recovery::Failures>,
    missing_entries: RefCell<MissingEntryRecovery>,
    list_version: RefCell<Option<(String, u64)>>,
    connection_gen: Cell<u64>,
    plugins_watch_gen: Cell<u64>,
    builtin_registered: Cell<bool>,
    saw_explicit_builtin_readiness: Cell<bool>,
    user_root_confirmed: Cell<bool>,
    reconcile_state: RefCell<ReconcileState>,
    ui: zgx::widgets::WeakUi,
    looks: looks::Cache,
    records: RefCell<HashMap<String, Shared>>,
    records_effect: RefCell<Option<zgx::reactive::Effect>>,
    problems: RefCell<HashMap<String, (String, String)>>,
    pages: RefCell<BTreeMap<String, Vec<Json>>>,
    pages_shared: Shared,
    view: RefCell<Option<zgx::compose::ViewHandle>>,
    gh: RefCell<HashMap<String, Gh>>,
    stores: RefCell<HashMap<String, Store>>,
    settings: RefCell<settings::Book>,
    settings_list: Shared,
    settings_own: RefCell<HashMap<String, Shared>>,
    dialogs: zgx_desktop::FileDialogs,
    costs: RefCell<HashMap<String, Json>>,
    rewatch: RefCell<Option<zgx::task::LatestSender<()>>>,
    tasks: TaskSpawner,
    rpc: RefCell<Option<Rpc>>,
    plugins_watch: RefCell<Option<crate::engine::rpc::SetUpWatch>>,
    watches: RefCell<Vec<crate::engine::rpc::SetUpWatch>>,
    pub(crate) consent: RefCell<Option<consent::Consent>>,
    reviewed: Cell<bool>,
    pub(crate) remote: remote::Remote,
    me: RefCell<Weak<Bridge>>,
    first_load: Cell<bool>,
}

pub fn expose_surface(host: &ScriptHost) {
    host.reserve_prefix("zeron");
    host.require_contribution_capability(Capability::Named(grants::UI_ADD.into()));
    tokens::install(host);
    for slot in grants::FILES_SLOTS {
        host.expose_hook(format!("slot:{slot}"), Some(Capability::Named(grants::UI_ADD_FILES.into())));
    }
    for (key, capability) in grants::SHARED_READ {
        host.expose_shared_read(*key, capability.map(|c| Capability::Named(c.into())));
    }
    for (key, capability) in grants::SHARED_WRITE {
        host.expose_shared(*key, Some(Capability::Named((*capability).into())));
    }
    for (name, capability) in grants::ACTIONS {
        host.expose_action(*name, Some(Capability::Named((*capability).into())));
    }
}

pub fn expose_own(host: &ScriptHost, id: &str) {
    let own = grants::own(id);
    for name in grants::OWN_SHARED {
        host.expose_shared_read(format!("plugin.{id}.{name}"), Some(own.clone()));
    }
    for name in grants::OWN_ACTIONS {
        host.expose_action(format!("plugin.{id}.{name}"), Some(own.clone()));
    }
    tokens::serve(host, id, &host.shared(&format!("plugin.{id}.records"), Value::Nil));
}

const PRELOAD_WAIT: std::time::Duration = std::time::Duration::from_millis(150);

fn preload(b: &Rc<Bridge>) {
    let Some((port, data_dir)) = engine::get().ipc_endpoint() else { return };
    if engine::get().started_engine() || !zeron_launch::data_dir_held(&data_dir) {
        return;
    }
    let Some(list) = crate::engine::rpc::ask_now(port, &data_dir, "WatchPlugins", json!({}), PRELOAD_WAIT) else {
        return;
    };
    if list.get("plugins").is_some_and(Json::is_array) {
        b.heard(&list);
    }
}

fn accept_plugins_watch_generation(
    active_gen: u64,
    callback_gen: u64,
    mark_builtin_registered: bool,
    builtin_registered: &Cell<bool>,
) -> bool {
    if active_gen != callback_gen {
        return false;
    }
    if mark_builtin_registered {
        builtin_registered.set(true);
    }
    true
}

fn start_plugins_watch(b: &Rc<Bridge>, rpc: &Rpc, mark_builtin_registered: bool) {
    let watch_gen = b.plugins_watch_gen.get().wrapping_add(1);
    b.plugins_watch_gen.set(watch_gen);
    let me = Rc::downgrade(b);
    let wait_me = Rc::downgrade(b);
    let watch = rpc.watch_set_up(
        "WatchPlugins",
        json!({}),
        move |item| {
            if let Some(b) = me.upgrade() {
                if !accept_plugins_watch_generation(
                    b.plugins_watch_gen.get(),
                    watch_gen,
                    mark_builtin_registered,
                    &b.builtin_registered,
                ) {
                    return;
                }
                b.heard(&item);
            }
        },
        move |again| {
            if let Some(b) = wait_me.upgrade() {
                b.wait_for_setup(again);
            }
        },
    );
    *b.plugins_watch.borrow_mut() = Some(watch);
}

fn connect(b: &Rc<Bridge>, rpc: &Rpc) {
    let next_gen = b.connection_gen.get().wrapping_add(1);
    b.connection_gen.set(next_gen);
    *b.rpc.borrow_mut() = Some(rpc.clone());
    b.missing_entries.borrow_mut().clear();
    b.user_root_confirmed.set(false);
    b.saw_explicit_builtin_readiness.set(false);
    if withhold_unconfirmed_user_items(&mut b.items.borrow_mut()) {
        b.apply();
    }
    let builtin = builtin_dir();
    if builtin.is_dir() {
        b.builtin_registered.set(false);
        let dev = crate::is_dev_builtin_root();
        let me = Rc::downgrade(b);
        let rpc_for_builtin = rpc.clone();
        b.tasks.spawn(async move {
            let asked = crate::auth::after_setup(|| {
                let builtin = builtin.clone();
                let params = if dev {
                    json!({ "dir": builtin, "dev": true })
                } else {
                    json!({ "dir": builtin })
                };
                async move { call("SetBuiltinPlugins", params).await }
            });
            match asked.await {
                Ok(reply) => {
                    if let Some(b) = me.upgrade()
                        && b.connection_gen.get() == next_gen
                    {
                        if reply["roots"]["builtin"].as_bool().is_some()
                            || b.saw_explicit_builtin_readiness.get()
                        {
                            b.saw_explicit_builtin_readiness.set(true);
                            b.builtin_registered.set(true);
                        } else {
                            // Legacy engines omit `roots.builtin` and frame revisions:
                            // replace the pre-registration watch and retire its
                            // generation so a delayed pre-registration frame can never
                            // erase built-ins after registration succeeds.
                            start_plugins_watch(&b, &rpc_for_builtin, true);
                        }
                    }
                }
                Err(error) => {
                    eprintln!("zeron-zgx: Zeron's own plugins weren't loaded: {error}");
                }
            }
        });
    } else {
        b.builtin_registered.set(true);
    }
    start_plugins_watch(b, rpc, false);
    let wait = |b: &Rc<Bridge>| {
        let me = Rc::downgrade(b);
        move |again: crate::engine::rpc::Again| {
            if let Some(b) = me.upgrade() {
                b.wait_for_setup(again);
            }
        }
    };
    let mut watches = Vec::new();
    let me = Rc::downgrade(b);
    watches.push(rpc.watch_set_up(
        "ServePluginTools",
        json!({}),
        move |call| {
            if let Some(b) = me.upgrade() {
                b.tool_call(&call);
            }
        },
        wait(b),
    ));
    let me = Rc::downgrade(b);
    watches.push(rpc.watch_set_up(
        "WatchPluginChannel",
        json!({}),
        move |message| {
            if let Some(b) = me.upgrade() {
                b.message(&message);
            }
        },
        wait(b),
    ));
    *b.watches.borrow_mut() = watches;
    remote::load(b);
}

type Origin = (bool, Json, Json, Json);

#[derive(Clone, Debug, PartialEq)]
struct KnownOrigin {
    origin: Origin,
    user_root: Option<String>,
    sidebar_filter: bool,
}

#[derive(Clone, Debug, Default)]
struct ReconcileState {
    known_origins: HashMap<String, KnownOrigin>,
    confirmed_user_root: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct MissingEntry {
    id: String,
    hash: String,
    entry: PathBuf,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum MissingEntryState {
    /// Failed while an earlier `ListPlugins` rescan was already in flight (or
    /// during preload / offline TOCTOU); withheld until a rescan started *after*
    /// this failure completes or the engine reconnects.
    Pending { conn_gen: u64, hash: String, entry: PathBuf },
    /// A `ListPlugins` rescan started after this entry was seen missing is in flight.
    Rescanning { conn_gen: u64, hash: String, entry: PathBuf },
    /// A `ListPlugins` rescan started after this entry was seen missing has
    /// already completed; allow one reload if the file is now on disk, and
    /// never spin on further rescans for the same `(conn_gen, hash, entry)`.
    Exhausted { conn_gen: u64, hash: String, entry: PathBuf },
    /// Withdrawn by preflight while no live `Rpc` was available; not withheld so
    /// an explicit reload can load it if the files return before reconnect.
    OfflineWithdrawn { conn_gen: u64, hash: String, entry: PathBuf },
}

impl MissingEntryState {
    fn matches(&self, conn_gen: u64, hash: &str, entry: &Path) -> bool {
        match self {
            Self::Pending { conn_gen: g, hash: h, entry: e }
            | Self::Rescanning { conn_gen: g, hash: h, entry: e }
            | Self::Exhausted { conn_gen: g, hash: h, entry: e }
            | Self::OfflineWithdrawn { conn_gen: g, hash: h, entry: e } => {
                *g == conn_gen && h == hash && recovery::same_entry_path(e, entry)
            }
        }
    }
}

#[derive(Default, Debug)]
struct MissingEntryRecovery {
    by_id: HashMap<String, MissingEntryState>,
    rescan_inflight_gen: Option<u64>,
}

impl MissingEntryRecovery {
    fn has_unloaded(&self, loaded: &[Plugin]) -> bool {
        self.by_id.keys().any(|id| !loaded.iter().any(|p| p.name == *id))
    }

    fn clear(&mut self) {
        self.by_id.clear();
        self.rescan_inflight_gen = None;
    }

    fn forget(&mut self, id: &str) {
        self.by_id.remove(id);
    }

    fn clear_offline_loaded(&mut self, loaded: &[Plugin]) {
        self.by_id.retain(|id, state| {
            !(matches!(state, MissingEntryState::OfflineWithdrawn { .. })
                && loaded.iter().any(|p| p.name == *id))
        });
    }

    fn retain_active(&mut self, items: &[Item]) {
        self.by_id.retain(|id, state| {
            items.iter().any(|i| {
                i.id() == id
                    && i.status() == "on"
                    && i.plugin().is_some_and(|p| match state {
                        MissingEntryState::Pending { hash, entry, .. }
                        | MissingEntryState::Rescanning { hash, entry, .. }
                        | MissingEntryState::Exhausted { hash, entry, .. }
                        | MissingEntryState::OfflineWithdrawn { hash, entry, .. } => {
                            i.hash() == hash && recovery::same_entry_path(&p.entry, entry)
                        }
                    })
            })
        });
    }

    fn is_withheld(&self, id: &str, conn_gen: u64, hash: &str, entry: &Path) -> bool {
        matches!(
            self.by_id.get(id),
            Some(state @ (MissingEntryState::Pending { .. } | MissingEntryState::Rescanning { .. }))
                if state.matches(conn_gen, hash, entry)
        )
    }

    fn is_exhausted(&self, id: &str, conn_gen: u64, hash: &str, entry: &Path) -> bool {
        matches!(
            self.by_id.get(id),
            Some(state @ MissingEntryState::Exhausted { .. }) if state.matches(conn_gen, hash, entry)
        )
    }

    fn record_offline_missing(&mut self, missing: &[MissingEntry], conn_gen: u64) {
        if conn_gen == 0 {
            return;
        }
        for m in missing {
            let keep_existing = matches!(
                self.by_id.get(&m.id),
                Some(state @ (MissingEntryState::Pending { .. } | MissingEntryState::Rescanning { .. } | MissingEntryState::Exhausted { .. }))
                    if state.matches(conn_gen, &m.hash, &m.entry)
            );
            if !keep_existing {
                self.by_id.insert(
                    m.id.clone(),
                    MissingEntryState::OfflineWithdrawn {
                        conn_gen,
                        hash: m.hash.clone(),
                        entry: m.entry.clone(),
                    },
                );
            }
        }
    }

    fn problem_for(&self, id: &str, conn_gen: u64, hash: &str, entry: &Path) -> Option<&'static str> {
        match self.by_id.get(id)? {
            state @ MissingEntryState::Exhausted { .. } if state.matches(conn_gen, hash, entry) => {
                Some(MISSING_SNAPSHOT_PROBLEM)
            }
            state @ MissingEntryState::OfflineWithdrawn { .. }
                if conn_gen > 0 && state.matches(conn_gen, hash, entry) =>
            {
                Some(OFFLINE_MISSING_SNAPSHOT_PROBLEM)
            }
            state @ MissingEntryState::Pending { .. }
                if conn_gen > 0
                    && self.rescan_inflight_gen != Some(conn_gen)
                    && state.matches(conn_gen, hash, entry) =>
            {
                Some(OFFLINE_MISSING_SNAPSHOT_PROBLEM)
            }
            _ => None,
        }
    }

    fn begin_rescan_if_needed(&mut self, missing: &[MissingEntry], conn_gen: u64) -> bool {
        if conn_gen == 0 || missing.is_empty() || self.rescan_inflight_gen == Some(conn_gen) {
            return false;
        }
        let mut any_new = false;
        for m in missing {
            let skip = matches!(
                self.by_id.get(&m.id),
                Some(state @ (MissingEntryState::Rescanning { .. } | MissingEntryState::Exhausted { .. }))
                    if state.matches(conn_gen, &m.hash, &m.entry)
            );
            if !skip {
                any_new = true;
                self.by_id.insert(
                    m.id.clone(),
                    MissingEntryState::Rescanning {
                        conn_gen,
                        hash: m.hash.clone(),
                        entry: m.entry.clone(),
                    },
                );
            }
        }
        if any_new {
            self.rescan_inflight_gen = Some(conn_gen);
        }
        any_new
    }

    fn withhold_until_reconnect(&mut self, failed: &[MissingEntry], conn_gen: u64) {
        for m in failed {
            self.by_id.insert(
                m.id.clone(),
                MissingEntryState::Pending {
                    conn_gen,
                    hash: m.hash.clone(),
                    entry: m.entry.clone(),
                },
            );
        }
    }

    fn queue_from_failure(&mut self, failed: &[MissingEntry], conn_gen: u64) -> bool {
        if conn_gen == 0 || failed.is_empty() {
            return false;
        }
        if self.rescan_inflight_gen == Some(conn_gen) {
            for m in failed {
                if !self.is_exhausted(&m.id, conn_gen, &m.hash, &m.entry) {
                    self.by_id.insert(
                        m.id.clone(),
                        MissingEntryState::Pending {
                            conn_gen,
                            hash: m.hash.clone(),
                            entry: m.entry.clone(),
                        },
                    );
                }
            }
            return false;
        }
        self.begin_rescan_if_needed(failed, conn_gen)
    }

    fn finish_rescan(&mut self, conn_gen: u64) {
        if self.rescan_inflight_gen == Some(conn_gen) {
            self.rescan_inflight_gen = None;
        }
        for state in self.by_id.values_mut() {
            if let MissingEntryState::Rescanning { conn_gen: g, hash, entry } = state
                && *g == conn_gen
            {
                *state = MissingEntryState::Exhausted {
                    conn_gen: *g,
                    hash: hash.clone(),
                    entry: entry.clone(),
                };
            }
        }
    }
}

fn missing_snapshot_problem(
    item: &Item,
    loaded: &[Plugin],
    missing_recovery: &MissingEntryRecovery,
    conn_gen: u64,
) -> Option<&'static str> {
    if item.status() != "on" || loaded.iter().any(|p| p.name == item.id()) {
        return None;
    }
    let plugin = item.plugin()?;
    missing_recovery.problem_for(item.id(), conn_gen, item.hash(), &plugin.entry)
}

fn entry_is_file(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|m| m.is_file())
}

fn partition_ready_plugins(
    items: &[Item],
    failed_plugins: &mut recovery::Failures,
    missing_recovery: &MissingEntryRecovery,
    conn_gen: u64,
    entry_exists: impl Fn(&Path) -> bool,
) -> (Vec<Plugin>, Vec<MissingEntry>) {
    let mut want = Vec::new();
    let mut missing = Vec::new();
    for item in items {
        if failed_plugins.holds(item.id(), item.hash()) {
            continue;
        }
        let Some(plugin) = item.plugin() else {
            continue;
        };
        if missing_recovery.is_withheld(item.id(), conn_gen, item.hash(), &plugin.entry) {
            missing.push(MissingEntry {
                id: item.id().to_string(),
                hash: item.hash().to_string(),
                entry: plugin.entry,
            });
            continue;
        }
        if entry_exists(&plugin.entry) {
            want.push(plugin);
        } else {
            missing.push(MissingEntry {
                id: item.id().to_string(),
                hash: item.hash().to_string(),
                entry: plugin.entry,
            });
        }
    }
    (want, missing)
}

fn normalize_root_key(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    #[cfg(windows)]
    let normalized = trimmed
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_ascii_lowercase();
    #[cfg(not(windows))]
    let normalized = {
        let stripped = trimmed.trim_end_matches('/');
        if stripped.is_empty() {
            "/".to_owned()
        } else {
            stripped.to_owned()
        }
    };
    (!normalized.is_empty()).then_some(normalized)
}

fn item_user_root(i: &Item) -> Option<String> {
    if i.builtin() {
        return None;
    }
    let dir = i.json["dir"].as_str()?;
    Path::new(dir)
        .parent()
        .and_then(|p| p.to_str())
        .and_then(normalize_root_key)
}

fn item_origin(i: &Item) -> Origin {
    (
        i.builtin(),
        i.json["source"]["kind"].clone(),
        i.json["source"]["url"].clone(),
        i.json["source"]["path"].clone(),
    )
}

fn item_confirmed_origin(i: &Item) -> Option<Origin> {
    if i.builtin() {
        return Some(item_origin(i));
    }
    (!i.json["source_indeterminate"].as_bool().unwrap_or(false)).then(|| item_origin(i))
}

fn item_known_origin(i: &Item) -> Option<Origin> {
    if i.builtin() {
        return Some(item_origin(i));
    }
    let source_unknown =
        i.json["source_indeterminate"].as_bool().unwrap_or(false) && i.json["source"].is_null();
    (!source_unknown).then(|| item_origin(i))
}

fn item_changes_sidebar(item: &Item) -> bool {
    grants::capabilities(item.id(), &item.permissions(), &item.change(), &[])
        .contains(&Capability::Named("zeron.sidebar.filter".into()))
}

/// The authoritative plugins in `before` gone from `now`: removed, or there
/// again from somewhere else (another origin, another user plugin root, or
/// built-in vs user) under the same id. Shadowed user rows squatting a
/// built-in's id are ignored so removing a squatting user folder never erases
/// the active built-in's state.
fn gone_with_origins(
    before: &[Item],
    now: &[Item],
    state: &ReconcileState,
    user_ready: bool,
    incoming_user_root: Option<&str>,
) -> Vec<(String, Item)> {
    let before_auth = authoritative_items(before);
    let now_auth = authoritative_items(now);
    before_auth
        .into_iter()
        .filter(|old| {
            !now_auth.iter().any(|new| {
                if new.id() != old.id() || new.builtin() != old.builtin() {
                    return false;
                }
                if old.builtin() {
                    return true;
                }
                if !user_ready {
                    return true;
                }
                let old_root = state
                    .known_origins
                    .get(old.id())
                    .and_then(|k| k.user_root.clone())
                    .or_else(|| state.confirmed_user_root.clone())
                    .or_else(|| item_user_root(old));
                let new_root = incoming_user_root
                    .map(str::to_owned)
                    .or_else(|| item_user_root(new));
                if let (Some(prev_root), Some(curr_root)) = (old_root, new_root)
                    && prev_root != curr_root
                {
                    return false;
                }
                let old_origin = state
                    .known_origins
                    .get(old.id())
                    .map(|k| k.origin.clone())
                    .or_else(|| item_known_origin(old));
                let new_confirmed = item_confirmed_origin(new);
                match (old_origin, new_confirmed) {
                    (Some(prev), Some(curr)) => prev == curr,
                    _ => true,
                }
            })
        })
        .map(|old| (old.id().to_string(), old))
        .collect()
}

#[cfg(test)]
fn gone(before: &[Item], now: &[Item]) -> Vec<(String, Item)> {
    gone_with_origins(before, now, &ReconcileState::default(), true, None)
}

fn frame_has_version(frame: &Json) -> bool {
    frame["instance"].as_str().is_some() && frame["revision"].as_u64().is_some()
}

fn should_reconcile_rescan_reply(reply: &Json) -> bool {
    reply.get("plugins").is_some_and(Json::is_array) && frame_has_version(reply)
}

fn frame_is_not_stale(latest: &Option<(String, u64)>, frame: &Json) -> bool {
    let (Some(inst), Some(rev)) = (frame["instance"].as_str(), frame["revision"].as_u64()) else {
        return true;
    };
    !matches!(latest, Some((cur_inst, cur_rev)) if cur_inst == inst && rev < *cur_rev)
}

fn accept_frame_version(latest: &mut Option<(String, u64)>, frame: &Json) -> bool {
    if !frame_is_not_stale(latest, frame) {
        return false;
    }
    if let (Some(inst), Some(rev)) = (frame["instance"].as_str(), frame["revision"].as_u64()) {
        *latest = Some((inst.to_owned(), rev));
    }
    true
}

fn frame_builtin_ready(frame: &Json, builtin_registered: bool) -> bool {
    if let Some(explicit) = frame["roots"]["builtin"].as_bool() {
        return explicit;
    }
    builtin_registered
        || frame["plugins"]
            .as_array()
            .is_some_and(|rows| rows.iter().any(|r| r["builtin"].as_bool().unwrap_or(false)))
}

fn withhold_item(item: &mut Item) -> bool {
    let mut changed = false;
    if item.status() == "on" {
        item.json["status"] = json!("off");
        changed = true;
    }
    for key in ["allowed", "permissions", "network_hosts"] {
        if item.json[key].as_array().is_none_or(|a| !a.is_empty()) {
            item.json[key] = json!([]);
            changed = true;
        }
    }
    if let Some(obj) = item.json.as_object_mut()
        && obj.remove("snapshot").is_some()
    {
        changed = true;
    }
    changed
}

fn withhold_unconfirmed_user_items(items: &mut [Item]) -> bool {
    let mut withheld_any = false;
    for item in items.iter_mut() {
        if !item.builtin() && withhold_item(item) {
            withheld_any = true;
        }
    }
    withheld_any
}

/// Merge an incoming engine plugin list with `before` while respecting
/// per-root readiness (`roots.user`, `roots.builtin`, and
/// `roots.builtin_integrity_failed`).
///
/// When a root is transiently unready (e.g. a newly restarted engine pushed its
/// first `WatchPlugins` frame before `SetBuiltinPlugins` ran, or a root failed
/// to enumerate), prior items belonging to that unready root are kept in the
/// merged list and excluded from `gone` so desktop never unloads them or erases
/// their persisted `ui.persist`/`ui.state` data across restarts.
///
/// By contrast, when `builtin_integrity_failed` is true (the packaged built-in
/// folder failed integrity verification), prior built-ins are NOT kept runnable:
/// they are downgraded to `status: "broken"` with their `snapshot`,
/// `permissions`, and `network_hosts` stripped so `apply()` immediately unloads
/// their VMs and revokes their grants without calling `forget()` (preserving
/// user settings and continuing to block any squatting user plugin).
///
/// Similarly, when `state_unreadable` is true (the engine could not read or
/// parse `.state.json`), preserved rows for unready roots are withheld (`off`,
/// no snapshot, empty grants/hosts) so desktop unloads their VMs immediately
/// without calling `forget()`.
///
/// When `require_user_confirmation` is true (after an engine reconnect or
/// instance change, before the active engine has authoritatively scanned the
/// user plugins root), omitted prior user-plugin rows are also preserved with
/// their snapshots and grants withheld so a fresh engine that cannot yet
/// enumerate the user directory never leaves a previous connection's user
/// plugin running with stale grants.
fn reconcile_list(
    before: &[Item],
    mut incoming: Vec<Item>,
    state: &mut ReconcileState,
    user_plugins_root: Option<&str>,
    user_ready: bool,
    builtin_ready: bool,
    builtin_integrity_failed: bool,
    state_unreadable: bool,
    require_user_confirmation: bool,
) -> (Vec<Item>, Vec<(String, Item, bool)>) {
    let incoming_user_root = user_plugins_root
        .and_then(normalize_root_key)
        .or_else(|| incoming.iter().find_map(item_user_root));
    for old in authoritative_items(before) {
        if old.builtin() {
            continue;
        }
        let id = old.id().to_string();
        let sidebar_filter = item_changes_sidebar(&old);
        let old_root = item_user_root(&old).or_else(|| state.confirmed_user_root.clone());
        if let Some(entry) = state.known_origins.get_mut(&id) {
            entry.sidebar_filter |= sidebar_filter;
            if entry.user_root.is_none() {
                entry.user_root = old_root;
            }
        } else if let Some(origin) = item_known_origin(&old) {
            state.known_origins.insert(
                id,
                KnownOrigin {
                    origin,
                    user_root: old_root,
                    sidebar_filter,
                },
            );
        }
    }
    let root_switched_confirmed = user_ready
        && matches!(
            (state.confirmed_user_root.as_deref(), incoming_user_root.as_deref()),
            (Some(prev), Some(curr)) if prev != curr
        );
    let root_differs_unready = !user_ready
        && matches!(
            (state.confirmed_user_root.as_deref(), incoming_user_root.as_deref()),
            (Some(prev), Some(curr)) if prev != curr
        );
    for old in before {
        if old.builtin() {
            if builtin_integrity_failed {
                if !incoming.iter().any(|new| new.id() == old.id() && new.builtin()) {
                    let mut broken = old.clone();
                    broken.json["status"] = json!("broken");
                    broken.json["error"] =
                        json!("Zeron's built-in plugins failed integrity verification");
                    broken.json["allowed"] = json!([]);
                    broken.json["permissions"] = json!([]);
                    broken.json["network_hosts"] = json!([]);
                    if let Some(obj) = broken.json.as_object_mut() {
                        obj.remove("snapshot");
                    }
                    incoming.push(broken);
                }
            } else if !builtin_ready
                && !incoming.iter().any(|new| new.id() == old.id() && new.builtin())
            {
                let mut kept = old.clone();
                if state_unreadable {
                    withhold_item(&mut kept);
                }
                incoming.push(kept);
            }
        } else if let Some(existing) = incoming
            .iter_mut()
            .find(|new| new.id() == old.id() && !new.builtin())
        {
            let incoming_source_confirmed =
                !existing.json["source_indeterminate"].as_bool().unwrap_or(false);
            let old_entry = state.known_origins.get(old.id());
            let same_root = !root_switched_confirmed
                && !root_differs_unready
                && match (
                    old_entry
                        .and_then(|k| k.user_root.as_deref())
                        .or(state.confirmed_user_root.as_deref()),
                    incoming_user_root.as_deref(),
                ) {
                    (Some(prev), Some(curr)) => prev == curr,
                    _ => true,
                };
            let same_origin = same_root
                && incoming_source_confirmed
                && old_entry.is_some_and(|prev| prev.origin == item_origin(existing));
            if existing.json["update_indeterminate"].as_bool().unwrap_or(false)
                && existing.json["update"].is_null()
                && !old.json["update"].is_null()
                && existing.json["hash"] == old.json["hash"]
                && same_origin
            {
                existing.json["update"] = old.json["update"].clone();
            }
        } else if !user_ready {
            let mut kept = old.clone();
            if state_unreadable || require_user_confirmation {
                withhold_item(&mut kept);
            }
            incoming.push(kept);
        }
    }
    for item in &mut incoming {
        if !item.builtin() {
            let unconfirmed_source =
                item.json["source_indeterminate"].as_bool().unwrap_or(false);
            let unready_origin_mismatch = !user_ready
                && item_confirmed_origin(item).is_some_and(|curr| {
                    state
                        .known_origins
                        .get(item.id())
                        .is_some_and(|prev| prev.origin != curr)
                });
            if root_differs_unready
                || unconfirmed_source
                || unready_origin_mismatch
                || (!user_ready && require_user_confirmation)
            {
                withhold_item(item);
            }
        }
    }
    if state_unreadable {
        for item in &mut incoming {
            withhold_item(item);
        }
    }
    let builtin_ids: HashSet<String> = incoming
        .iter()
        .filter(|i| i.builtin())
        .map(|i| i.id().to_string())
        .collect();
    for item in &mut incoming {
        if !item.builtin() && builtin_ids.contains(item.id()) {
            item.json["status"] = json!("broken");
            if let Some(obj) = item.json.as_object_mut() {
                obj.remove("snapshot");
            }
        }
    }
    incoming.sort_by_key(|a| a.name().to_lowercase());
    let removed: Vec<(String, Item, bool)> = gone_with_origins(
        before,
        &incoming,
        state,
        user_ready,
        incoming_user_root.as_deref(),
    )
    .into_iter()
    .map(|(id, old)| {
        let had_sidebar = state
            .known_origins
            .get(&id)
            .is_some_and(|k| k.sidebar_filter);
        (id, old, had_sidebar)
    })
    .collect();
    if !user_ready {
        for (id, old, _) in &removed {
            if !old.builtin() {
                state.known_origins.remove(id);
            }
        }
        return (incoming, removed);
    }
    let now_auth = authoritative_items(&incoming);
    let live_user_ids: HashSet<String> = now_auth
        .iter()
        .filter(|i| !i.builtin())
        .map(|i| i.id().to_string())
        .collect();
    if root_switched_confirmed {
        state.known_origins.clear();
    } else {
        state.known_origins.retain(|id, _| live_user_ids.contains(id));
    }
    if incoming_user_root.is_some() {
        state.confirmed_user_root = incoming_user_root.clone();
    }
    let active_root = incoming_user_root
        .clone()
        .or_else(|| state.confirmed_user_root.clone());
    for item in &now_auth {
        if item.builtin() {
            continue;
        }
        let id = item.id().to_string();
        let sidebar_filter = item_changes_sidebar(item);
        let item_root = incoming_user_root
            .clone()
            .or_else(|| item_user_root(item))
            .or_else(|| active_root.clone());
        if let Some(confirmed) = item_confirmed_origin(item) {
            let changed = state.known_origins.get(&id).is_some_and(|prev| {
                prev.origin != confirmed
                    || matches!(
                        (prev.user_root.as_deref(), item_root.as_deref()),
                        (Some(pr), Some(nr)) if pr != nr
                    )
            });
            if changed {
                state.known_origins.insert(
                    id,
                    KnownOrigin {
                        origin: confirmed,
                        user_root: item_root,
                        sidebar_filter,
                    },
                );
            } else if let Some(entry) = state.known_origins.get_mut(&id) {
                entry.origin = confirmed;
                if entry.user_root.is_none() {
                    entry.user_root = item_root;
                }
                entry.sidebar_filter |= sidebar_filter;
            } else {
                state.known_origins.insert(
                    id,
                    KnownOrigin {
                        origin: confirmed,
                        user_root: item_root,
                        sidebar_filter,
                    },
                );
            }
        } else if !state.known_origins.contains_key(&id)
            && let Some(known) = item_known_origin(item)
        {
            state.known_origins.insert(
                id,
                KnownOrigin {
                    origin: known,
                    user_root: item_root,
                    sidebar_filter,
                },
            );
        }
    }
    (incoming, removed)
}

/// Select the single authoritative item for `id`, preferring a built-in over a
/// shadowed user row sharing the same ID regardless of display-name ordering.
fn authoritative_item<'a>(items: &'a [Item], id: &str) -> Option<&'a Item> {
    items
        .iter()
        .find(|i| i.id() == id && i.builtin())
        .or_else(|| items.iter().find(|i| i.id() == id))
}

/// Deduplicate `items` by plugin ID with built-in precedence so runtime
/// policies (`Network`, locales, records, settings, `want`) never pick up a
/// shadowed user row instead of the active built-in.
fn authoritative_items(items: &[Item]) -> Vec<Item> {
    let builtin_ids: HashSet<&str> = items
        .iter()
        .filter(|i| i.builtin())
        .map(Item::id)
        .collect();
    let mut seen = HashSet::new();
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let id = item.id();
        if !item.builtin() && builtin_ids.contains(id) {
            continue;
        }
        if seen.insert(id) {
            out.push(item.clone());
        }
    }
    out
}

/// The most of a review comment's code that goes with it, as it's sent
/// (screens/chat/comments `SNIPPET_LINES`, `SNIPPET_BYTES`), and of its note.
const COMMENT_LINES: usize = 40;
const COMMENT_BYTES: usize = 4000;
const COMMENT_NOTE: usize = 4000;

pub(crate) fn comment(asked: &Value, shown: &str) -> Option<Value> {
    let session = asked.field("session").map(text).filter(|s| !s.is_empty());
    if shown.is_empty() || session.as_deref().is_some_and(|s| s != shown) {
        return None;
    }
    let mut out = value_json(asked);
    let cut = |text: &str, bytes: usize| -> String {
        let mut end = text.len().min(bytes);
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text[..end].to_string()
    };
    if let Some(snippet) = out["snippet"].as_str() {
        let lines: Vec<&str> = snippet.split('\n').take(COMMENT_LINES).collect();
        out["snippet"] = json!(cut(&lines.join("\n"), COMMENT_BYTES));
    }
    if let Some(note) = out["note"].as_str() {
        out["note"] = json!(cut(note, COMMENT_NOTE));
    }
    out["session"] = json!(shown);
    Some(json_value(&out))
}

const DRAFT_KEY: usize = 64;

pub(crate) fn draft_ask(asked: &Value) -> Option<Value> {
    let op = asked.field("op").map(text)?;
    let key = asked.field("key").map(text)?;
    let valid_key = !key.is_empty() && key.chars().count() <= DRAFT_KEY && !key.chars().any(char::is_control);
    if !matches!(op.as_str(), "take" | "put" | "swap" | "drop") || !valid_key {
        return None;
    }
    Some(Value::record([("op", Value::from(op.as_str())), ("key", Value::from(key.as_str()))]))
}

pub(crate) fn compose(asked: &Value) -> Value {
    let Some(words) = asked.field("text") else {
        return Value::from(text(asked).as_str());
    };
    let words = match words {
        Value::Str(_) | Value::Text(_) => words.clone(),
        _ => Value::from(""),
    };
    let mut fields = vec![
        ("text", words),
        ("replace", Value::from(matches!(asked.field("replace"), Some(Value::Bool(true))))),
    ];
    // New Chat owns the empty key. A page can navigate and draft in one
    // turn, before the composer has switched away from the previous chat.
    if matches!(asked.field("newDraft"), Some(Value::Bool(true))) {
        fields.push(("session", Value::from("")));
    } else if let Some(session) = asked.field("session").map(text).filter(|s| !s.is_empty()) {
        fields.push(("session", Value::from(session.as_str())));
    }
    Value::record(fields)
}

const DRAFT_HERE: &str = "chat.composer.here";
const DRAFT_TEXT: &str = "chat.composer.text";
const DRAFT_CARGO: &str = "chat.composer.cargo";
const DRAFTS_KEPT: &str = "chat.composer.drafts";

fn draft_attachments(cargo: &Value) -> Value {
    let said = |item: &Value, field: &str, or: &str| match item.field(field) {
        Some(v @ Value::Str(_)) => v.clone(),
        _ => Value::from(or),
    };
    vlist(cargo.items().iter().map(|item| Value::record([("kind", said(item, "kind", "file")), ("name", said(item, "name", ""))])).collect())
}

pub(crate) fn draft_of(session: &str, here: &Value, shown: &Value, cargo: &Value, kept: &Value) -> Value {
    let (words, carried) = if session == text(here) {
        (shown.clone(), cargo.clone())
    } else {
        let d = kept.field(session);
        (
            d.and_then(|d| d.field("text")).cloned().unwrap_or_default(),
            d.and_then(|d| d.field("cargo")).cloned().unwrap_or_default(),
        )
    };
    let words = match words {
        Value::Str(_) | Value::Text(_) => words,
        _ => Value::from(""),
    };
    let mut fields = vec![("text", words), ("attachments", draft_attachments(&carried))];
    if !session.is_empty() {
        fields.push(("session", Value::from(session)));
    }
    Value::record(fields)
}

pub fn install(cx: &mut WindowContext, host: &ScriptHost, uses_live_entry: bool) {
    expose_surface(host);
    let plugin_network = network::Network::default();
    host.fetch_policy(plugin_network.clone());
    host.guard(preview::guard);
    host.function(preview::SWITCHING, |_| Value::Bool(preview::switching()));
    let bridge = Rc::new(Bridge {
        host: host.clone(),
        network: plugin_network,
        windows: cx.windows.clone(),
        page: host.shared("plugins", page_value("loading", None, &[], &[])),
        page_due: Cell::new(false),
        page_published: Cell::new(false),
        menus: host.shared("plugins.menus", vlist(Vec::new())),
        requests: host.shared("plugins.request", vlist(Vec::new())),
        request_list: RefCell::default(),
        request_seq: Cell::new(0),
        state: Cell::new("loading"),
        items: RefCell::default(),
        dirs: RefCell::default(),
        loaded: RefCell::default(),
        exposed: RefCell::default(),
        calls: RefCell::default(),
        inbox: RefCell::default(),
        item_menus: RefCell::default(),
        toasted: RefCell::default(),
        told: RefCell::default(),
        templates_root: templates_root(),
        uses_live_entry,
        overlay: RefCell::new(live_overlay()),
        laid: RefCell::new(LIVE_LAID.with(|l| l.borrow().clone())),
        looking: Cell::new(false),
        look_again: Cell::new(false),
        chose: Cell::new(false),
        trust: RefCell::new(LIVE_JUDGED.with(|j| j.borrow().clone())),
        failed_files: RefCell::default(),
        broken: RefCell::default(),
        fallbacks: RefCell::default(),
        templates_page: host.shared("templates", Value::record([("state", Value::from("loading"))])),
        failed_plugins: RefCell::default(),
        missing_entries: RefCell::default(),
        list_version: RefCell::default(),
        connection_gen: Cell::new(0),
        plugins_watch_gen: Cell::new(0),
        builtin_registered: Cell::new(false),
        saw_explicit_builtin_readiness: Cell::new(false),
        user_root_confirmed: Cell::new(false),
        reconcile_state: RefCell::default(),
        ui: cx.ui.downgrade(),
        looks: looks::Cache::default(),
        records: RefCell::default(),
        records_effect: RefCell::default(),
        problems: RefCell::default(),
        pages: RefCell::default(),
        pages_shared: host.shared("plugins.pages", vlist(Vec::new())),
        view: RefCell::default(),
        gh: RefCell::default(),
        stores: RefCell::default(),
        settings: RefCell::new(settings::Book::new(settings::storage_dir())),
        settings_list: host.shared("plugins.settings", vlist(Vec::new())),
        settings_own: RefCell::default(),
        dialogs: cx.dialogs.clone(),
        costs: RefCell::default(),
        rewatch: RefCell::default(),
        tasks: cx.tasks.clone(),
        rpc: RefCell::default(),
        plugins_watch: RefCell::default(),
        watches: RefCell::default(),
        consent: RefCell::default(),
        reviewed: Cell::new(false),
        remote: remote::Remote::new(host.shared("plugins.remote", remote::Remote::initial())),
        me: RefCell::default(),
        first_load: Cell::new(true),
    });
    *bridge.me.borrow_mut() = Rc::downgrade(&bridge);
    BRIDGE.with(|b| *b.borrow_mut() = Rc::downgrade(&bridge));
    bridge.actions();

    let weak = Rc::downgrade(&bridge);
    let effect = cx.ui.runtime.effect(move || {
        if let Some(b) = weak.upgrade() {
            let (sources, list) = b.sources(true);
            b.publish_records(&sources, &list);
            b.github_wake(&list);
        }
    });
    *bridge.records_effect.borrow_mut() = Some(effect);

    let weak = Rc::downgrade(&bridge);
    host.on_error(move |error| {
        if let Some(b) = weak.upgrade() {
            b.later_blame(error.to_string());
        }
    });

    preload(&bridge);

    let weak = Rc::downgrade(&bridge);
    engine::get().on_connect(move |rpc| {
        let Some(b) = weak.upgrade() else { return };
        connect(&b, rpc);
    });

    if uses_live_entry {
        let weak = Rc::downgrade(&bridge);
        #[cfg(any(target_os = "macos", windows))]
        let events = file_events::FileEvents::new();
        #[cfg(any(target_os = "macos", windows))]
        if let Some(events) = &events {
            *bridge.rewatch.borrow_mut() = Some(events.poke());
        }
        cx.tasks.spawn(async move {
            #[cfg(any(target_os = "macos", windows))]
            if let Some(mut events) = events {
                loop {
                    {
                        let Some(b) = weak.upgrade() else { return };
                        let (files, dirs) = b.templates_dir().map(|d| live::watched(&d, &crate::ui_dir())).unwrap_or_default();
                        events.watch(files, dirs);
                        b.look();
                    }
                    #[cfg(windows)]
                    let more = events.changed_or_every(TEMPLATES_LOOK).await;
                    #[cfg(target_os = "macos")]
                    let more = events.changed().await;
                    if !more {
                        return;
                    }
                }
            }
            loop {
                zgx::timer::sleep(TEMPLATES_LOOK).await;
                let Some(b) = weak.upgrade() else { return };
                b.look();
            }
        });
    } else {
        // Host started on bundled `ui/app.luau` fallback and cannot retarget to
        // disk `.live/`; publish the catalog once and skip background template surveys.
        bridge.publish_templates();
    }
    cx.tasks.spawn(async {
        zgx::timer::sleep(LAUNCH_SETTLES).await;
        preview::launch_settled();
    });
    let keep = RefCell::new(Some(bridge));
    cx.on_closed(move || {
        if let Some(b) = keep.borrow_mut().take() {
            b.rpc.borrow_mut().take();
            b.watches.borrow_mut().clear();
            if let Some(c) = b.consent.borrow_mut().take() {
                c.close();
            }
        }
    });
}

fn write_elements(map: &Json) {
    let Some(dir) = engine::data_dir().map(|d| d.join("plugins")) else { return };
    let Ok(text) = serde_json::to_string_pretty(map) else { return };
    let path = dir.join(".elements.json");
    if std::fs::read_to_string(&path).is_ok_and(|was| was == text) {
        return;
    }
    let _ = std::fs::create_dir_all(&dir);
    let aside = dir.join(".elements.json.new");
    if std::fs::write(&aside, &text).is_ok() {
        let _ = std::fs::rename(&aside, &path);
    }
}

pub fn templates_root() -> Option<PathBuf> {
    engine::data_dir().map(|dir| dir.join("templates"))
}

fn live_overlay() -> live::Overlay {
    LIVE_OVERLAY.with(|o| o.borrow().clone())
}

thread_local! {
    static LIVE_OVERLAY: RefCell<live::Overlay> = RefCell::default();
    static LIVE_JUDGED: RefCell<Option<live::Judged>> = const { RefCell::new(None) };
    static LIVE_LAID: RefCell<live::Laid> = RefCell::default();
}

pub(crate) async fn off_thread<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    let (tell, mut heard) = zgx::task::latest::<T>();
    std::thread::spawn(move || {
        tell.send(work());
    });
    heard.recv().await
}

fn lays_again(previewing: bool, overlay: &live::Overlay, trust: Option<&live::Judged>, id: &str) -> bool {
    previewing
        && overlay.template == id
        && overlay.from_template.iter().any(|rel| zeron_plugin_guard::path::fold(rel) == "app.luau")
        && trust.is_some_and(|j| j.id == id && (j.official || preview::kept(&j.id, &j.digest)))
}

pub(crate) async fn lay_down(
    root: &Path,
    id: String,
    source: Option<PathBuf>,
    failed: BTreeSet<String>,
    whole: bool,
    then: live::Laid,
    judged: Option<live::Judged>,
    laid: &RefCell<live::Laid>,
    trust: &RefCell<Option<live::Judged>>,
    overlay: &RefCell<live::Overlay>,
) -> Result<usize, String> {
    let source = match source {
        Some(source) => source,
        None if id == live::BUILTIN || whole => root.join(&id),
        None => return Err("no copy to lay from".into()),
    };
    *laid.borrow_mut() = live::Laid::default();
    *trust.borrow_mut() = None;
    let record = preview::judged_record();
    if let Some(at) = &record {
        live::Judged::forget(at);
    }
    let at = root.to_path_buf();
    let laying = off_thread(move || live::compose_from(&at, &id, &source, &failed, whole).map_err(|e| e.to_string()));
    match laying.await {
        Some(Ok((changed, laid_now))) => {
            *overlay.borrow_mut() = laid_now;
            *laid.borrow_mut() = then;
            if let (Some(judged), Some(at)) = (&judged, &record) {
                let _ = judged.write(at, root);
            }
            *trust.borrow_mut() = judged;
            Ok(changed)
        }
        Some(Err(error)) => Err(error),
        None => Err("its thread stopped".into()),
    }
}

fn live_ready(live_dir: &Path, ui: &Path) -> bool {
    if !std::fs::symlink_metadata(live_dir.join("app.luau")).is_ok_and(|m| m.is_file()) {
        return false;
    }
    for theme in ["ds/themes/zeron-dark.json", "ds/themes/zeron-light.json"] {
        if ui.join(theme).is_file()
            && !std::fs::symlink_metadata(live_dir.join(theme)).is_ok_and(|m| m.is_file())
        {
            return false;
        }
    }
    true
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreparedLive {
    pub entry: PathBuf,
    pub uses_live: bool,
}

pub(crate) fn reset_live_fallback() {
    preview::set(None);
    preview::set_template_running(false);
    LIVE_JUDGED.with(|j| *j.borrow_mut() = None);
    LIVE_OVERLAY.with(|o| {
        *o.borrow_mut() = live::Overlay {
            template: live::BUILTIN.into(),
            from_template: BTreeSet::new(),
        };
    });
    LIVE_LAID.with(|l| *l.borrow_mut() = live::Laid::default());
}

fn fallback_use_template_error(uses_live_entry: bool, id: &str) -> Option<&'static str> {
    (!uses_live_entry && id != live::BUILTIN).then_some(
        "Template choice saved; relaunch Zeron to switch templates because this window started on the bundled fallback interface",
    )
}

pub fn prepare_live() -> PreparedLive {
    let ui = crate::ui_dir();
    let fallback = ui.join("app.luau");
    let Some(root) = templates_root() else {
        reset_live_fallback();
        return PreparedLive { entry: fallback, uses_live: false };
    };
    prepare_live_in(&ui, &root, crate::engine::data_dir().as_deref())
}

fn prepare_live_in(ui: &Path, root: &Path, data: Option<&Path>) -> PreparedLive {
    let fallback = || PreparedLive { entry: ui.join("app.luau"), uses_live: false };
    let live_dir = root.join(live::LIVE);
    let _ = std::fs::remove_dir_all(root.join(".loaded"));
    live::clear_snapshots(root);
    preview::read_at_launch();
    if ZERON_TEMPLATE.swap(false, std::sync::atomic::Ordering::Relaxed) {
        preview::enter_safe();
    }
    if let Some(data) = data {
        retired_themes::retire(root, data);
    }
    let id = live::active(root);
    preview::launch_started(id != live::BUILTIN);
    preview::set_template_running(id != live::BUILTIN);
    let gate = |judged: Option<&live::Judged>| {
        let trusted = id == live::BUILTIN || judged.is_some_and(|j| j.id == id && (j.official || preview::kept(&j.id, &j.digest)));
        preview::set((!trusted).then(|| preview::Preview { name: template_name(root, &id), id: id.clone() }));
    };
    let stamp = live::LaunchStamp::now(ui, root, &id);
    let record = preview::judged_record();
    let recorded = record.as_ref().and_then(|at| live::Judged::read(at, root)).filter(|j| j.id == id);
    if stamp.still_laid(ui, root)
        && live_ready(&live_dir, ui)
        && (id == live::BUILTIN || recorded.is_some())
    {
        gate(recorded.as_ref());
        LIVE_JUDGED.with(|j| *j.borrow_mut() = recorded);
        let (_, overlay) = live::plan(root, &id, &Default::default(), false);
        LIVE_OVERLAY.with(|o| *o.borrow_mut() = overlay);
        let laid = live::Laid { ui_stamp: stamp.ui, id, template_stamp: stamp.template, ..Default::default() };
        LIVE_LAID.with(|l| *l.borrow_mut() = laid);
        return PreparedLive { entry: live_dir.join("app.luau"), uses_live: true };
    }
    if let Err(error) = live::sync_zeron(ui, root) {
        reset_live_fallback();
        eprintln!("zeron-zgx: Zeron's own interface wasn't copied ({error}); running it from ui/");
        return fallback();
    }
    zgx::profile::mark("Zeron's own interface copied");
    let template_before = live::LaunchStamp::now(ui, root, &id).template;
    let copy = if id == live::BUILTIN {
        None
    } else {
        match live::snapshot(root, &id) {
            Ok(copy) => Some(copy),
            Err(error) => {
                reset_live_fallback();
                eprintln!("zeron-zgx: the template wasn't copied ({error}); running Zeron's own from ui/");
                return fallback();
            }
        }
    };
    let judged = match &copy {
        Some((at, plain)) => {
            let (official, digest) = preview::judged(&id, at, *plain);
            Some(live::Judged { id: id.clone(), official, digest })
        }
        None => Some(live::Judged { id: id.clone(), ..Default::default() }),
    };
    gate(judged.as_ref());
    if let Some(at) = &record {
        live::Judged::forget(at);
    }
    let source = copy.map_or_else(|| root.join(&id), |(at, _)| at);
    match live::compose_from(root, &id, &source, &Default::default(), false) {
        Ok((_, overlay)) if live_ready(&live_dir, ui) => {
            if let (Some(judged), Some(at)) = (&judged, &record) {
                let _ = judged.write(at, root);
            }
            LIVE_JUDGED.with(|j| *j.borrow_mut() = judged);
            LIVE_OVERLAY.with(|o| *o.borrow_mut() = overlay);
            let _ = std::fs::remove_dir_all(root.join(".previews"));
            let _ = std::fs::remove_dir_all(live_dir.join("previews"));
            let mut laid_now = live::LaunchStamp::now(ui, root, &id);
            laid_now.template = template_before;
            if let Err(error) = laid_now.write(root) {
                eprintln!("zeron-zgx: the launch stamp wasn't kept ({error})");
            }
            let laid = live::Laid { ui_stamp: laid_now.ui, id, template_stamp: laid_now.template, ..Default::default() };
            LIVE_LAID.with(|l| *l.borrow_mut() = laid);
            PreparedLive { entry: live_dir.join("app.luau"), uses_live: true }
        }
        Ok(_) => {
            reset_live_fallback();
            eprintln!(
                "zeron-zgx: {} wasn't created; running Zeron's own from ui/",
                live_dir.join("app.luau").display()
            );
            fallback()
        }
        Err(error) => {
            reset_live_fallback();
            eprintln!("zeron-zgx: the template wasn't laid down ({error}); running Zeron's own from ui/");
            fallback()
        }
    }
}

pub const USE_ZERON_TEMPLATE: &str = "zeron.use-zeron-template";
pub const KEEP_TEMPLATE: &str = "zeron.keep-template";

pub fn host_command(id: &str) {
    #[cfg(test)]
    {
        HOST_COMMANDS_RAN.with(|r| r.borrow_mut().push(id.to_owned()));
        return;
    }
    #[allow(unreachable_code)]
    match id {
        USE_ZERON_TEMPLATE => use_zeron_template(),
        KEEP_TEMPLATE => {
            if let (Some(p), Some(b)) = (preview::current(), BRIDGE.with(|b| b.borrow().upgrade())) {
                template_consent::keep(&b, &p.id);
            }
        }
        other => eprintln!("zeron-zgx: no host command {other}"),
    }
}

#[cfg(test)]
thread_local! {
    pub(crate) static HOST_COMMANDS_RAN: RefCell<Vec<String>> = RefCell::default();
}

pub(crate) fn spawn_on_bridge(work: impl std::future::Future<Output = ()> + 'static) {
    if let Some(b) = BRIDGE.with(|b| b.borrow().upgrade()) {
        b.tasks.spawn(work);
    }
}

static ZERON_TEMPLATE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn ask_zeron_template() {
    ZERON_TEMPLATE.store(true, std::sync::atomic::Ordering::Relaxed);
}

thread_local! {
    static BRIDGE: RefCell<Weak<Bridge>> = const { RefCell::new(Weak::new()) };
    static SHORTCUTS_TAKEN: RefCell<BTreeMap<String, Vec<crate::menu_bar::Dropped>>> = RefCell::default();
}

pub fn shortcuts_taken(list: Vec<crate::menu_bar::Dropped>) {
    let mut by: BTreeMap<String, Vec<crate::menu_bar::Dropped>> = BTreeMap::new();
    for dropped in list {
        by.entry(dropped.plugin.clone()).or_default().push(dropped);
    }
    let changed = SHORTCUTS_TAKEN.with(|t| {
        let same = *t.borrow() == by;
        if !same {
            *t.borrow_mut() = by;
        }
        !same
    });
    if !changed {
        return;
    }
    if let Some(b) = BRIDGE.with(|b| b.borrow().upgrade()) {
        let me = Rc::downgrade(&b);
        b.tasks.spawn(async move {
            if let Some(b) = me.upgrade() {
                b.publish_page();
            }
        });
    }
}

pub(crate) fn shortcut_notice(lost: &[crate::menu_bar::Dropped], name_of: impl Fn(&str) -> String) -> String {
    use crate::menu_bar::Why;
    let first = &lost[0];
    let key = shortcut_words(&first.key);
    let mut words = match &first.why {
        Why::Zerons(title) => format!("Its {key} for “{}” is already Zeron's ({title}), so it's in the menu bar without one.", first.title),
        Why::Plugins(other) => format!("Its {key} for “{}” is already {}'s, so it's in the menu bar without one.", first.title, name_of(other)),
        Why::NoKey => format!("Its {key} for “{}” isn't a key a menu can show, so it's in the menu bar without one.", first.title),
        Why::NoModifier => format!("Its {key} for “{}” has no ⌘, ⌃ or ⌥, so it would take that key from everything you type in. It's in the menu bar without one.", first.title),
    };
    match lost.len() {
        1 => {}
        2 => words.push_str(" So is one more of its commands."),
        n => words.push_str(&format!(" So are {} more of its commands.", n - 1)),
    }
    words
}

pub(crate) fn shortcut_words(key: &str) -> String {
    let mut parts: Vec<&str> = key.split('+').map(str::trim).collect();
    let last = parts.pop().unwrap_or("");
    let mut out = String::new();
    for (names, mark) in [(&["ctrl", "control"][..], "⌃"), (&["alt", "opt", "option"][..], "⌥"), (&["shift"][..], "⇧"), (&["cmd", "command", "meta", "super"][..], "⌘")] {
        if parts.iter().any(|p| names.contains(&p.to_ascii_lowercase().as_str())) {
            out.push_str(mark);
        }
    }
    out.push_str(&last.to_uppercase());
    out
}

pub fn lend_design_system(host: ScriptHost, entry: &Path) -> ScriptHost {
    let ui = entry.parent().map(Path::to_path_buf).unwrap_or_else(crate::ui_dir);
    let ds = if ui.join("ds").is_dir() { ui.join("ds") } else { crate::ui_dir().join("ds") };
    let host = host.package("ds", ds).grant_all_plugins(Capability::Package("ds".into()));
    with_catalog(host, &ui)
}

fn with_catalog(host: ScriptHost, ui: &Path) -> ScriptHost {
    let locales = ui.join("locales");
    if !locales.join("en.json").exists() {
        return host;
    }
    host.i18n(locales, "en")
}

pub fn builtin_dir() -> PathBuf {
    crate::ui_dir().parent().map(|p| p.join("plugins-builtin")).unwrap_or_default()
}

pub fn dev_plugins(host: &ScriptHost) {
    let Some(dirs) = crate::dev::switch("ZERON_ZGX_DEV_PLUGINS") else { return };
    expose_surface(host);
    let plugin_network = network::Network::default();
    host.fetch_policy(plugin_network.clone());
    let mut hosts = Vec::new();
    let mut plugins = Vec::new();
    for dir in std::env::split_paths(&dirs) {
        let Ok(text) = std::fs::read_to_string(dir.join("zeron-plugin.json")) else {
            eprintln!("zeron-zgx: dev plugin {}: no zeron-plugin.json", dir.display());
            continue;
        };
        let Ok(manifest) = serde_json::from_str::<Json>(&text) else { continue };
        let Some(id) = manifest["id"].as_str().map(str::to_string) else { continue };
        let item = Item {
            json: json!({
                "id": id, "name": manifest["name"], "status": "on", "entry": manifest["entry"],
                "snapshot": dir, "permissions": manifest["permissions"],
                "ui": manifest.get("ui").cloned().unwrap_or(json!({})),
                "network_hosts": manifest["network"]["hosts"],
            }),
        };
        hosts.push((id.clone(), item.network_hosts()));
        expose_own(host, &id);
        locales::publish(host, &id, &dir);
        let values = settings::values(&settings::declared(&id, &manifest, false), &Default::default());
        host.shared(&format!("plugin.{id}.settings"), json_value(&Json::Object(values)));
        for name in grants::OWN_ACTIONS {
            let key = format!("plugin.{id}.{name}");
            host.action(key.clone(), move |v: Value| eprintln!("zeron-zgx: dev plugin: {key} {}", v.to_json()));
        }
        let allowed: Vec<String> = manifest["commands"].as_array().into_iter().flatten().filter_map(|c| c.as_str().map(str::to_string)).collect();
        host.async_action(format!("plugin.{id}.run"), move |asked: Value| {
            let (asked, allowed) = (value_json(&asked), allowed.clone());
            async move { off_thread(move || commands::run(&asked, &allowed)).await.ok_or("The program couldn't be run")?.map(|v| json_value(&v)) }
        });
        let db_path = db::path_in(&std::env::temp_dir().join(format!("zgx-dev-plugins-{}", std::process::id())), &id);
        host.async_action(format!("plugin.{id}.db"), move |asked: Value| {
            let (asked, path) = (value_json(&asked), db_path.clone());
            async move {
                let path = path.ok_or("There's nowhere to keep it")?;
                off_thread(move || db::call(&path, &asked)).await.ok_or("The database couldn't be reached")?.map(|v| json_value(&v))
            }
        });
        dev_github(host, &id);
        dev_service(host, &id);
        eprintln!("zeron-zgx: dev plugin {id} from {}", dir.display());
        plugins.extend(item.plugin());
    }
    plugin_network.set(hosts);
    host.set_plugins(plugins);
}

fn dev_github(host: &ScriptHost, id: &str) {
    let Some(path) = crate::dev::switch("ZERON_ZGX_DEV_GITHUB") else { return };
    let answers: Json = match std::fs::read_to_string(&path).map_err(|e| e.to_string()).and_then(|t| serde_json::from_str(&t).map_err(|e| e.to_string())) {
        Ok(json) => json,
        Err(error) => {
            eprintln!("zeron-zgx: ZERON_ZGX_DEV_GITHUB: {error}");
            return;
        }
    };
    for (key, name) in [("records", "records"), ("store", "store")] {
        if let Some(value) = answers.get(key) {
            host.shared(&format!("plugin.{id}.{name}"), json_value(value));
        }
    }
    if let Some(played) = answers.get("run").and_then(Json::as_array).cloned() {
        let real: Vec<String> = vec!["gh".into()];
        host.async_action(format!("plugin.{id}.run"), move |asked: Value| {
            let asked = value_json(&asked);
            let all = format!("{} {}", asked["args"], asked["stdin"].as_str().unwrap_or_default());
            let hit = played.iter().find(|p| p["match"].as_array().into_iter().flatten().all(|w| w.as_str().is_some_and(|w| all.contains(w)))).cloned();
            eprintln!("zeron-zgx: dev plugin run {} {}", if hit.is_some() { "played" } else { "real" }, asked["args"]);
            let real = real.clone();
            async move {
                match hit {
                    Some(p) => Ok(json_value(&json!({ "status": 0, "stdout": p["stdout"].as_str().unwrap_or_default(), "stderr": "" }))),
                    None => off_thread(move || commands::run(&asked, &real)).await.ok_or("The program couldn't be run")?.map(|v| json_value(&v)),
                }
            }
        });
    }
    let answers = std::rc::Rc::new(answers);
    host.async_action(format!("plugin.{id}.github_call"), move |asked: Value| {
        let asked: Json = serde_json::from_str(&asked.to_json()).unwrap_or_default();
        let op = asked["op"].as_str().unwrap_or_default().to_string();
        let answer = answers.get(&op).cloned().unwrap_or_else(|| json!({ "ok": true }));
        async move { Ok(json_value(&answer)) }
    });
}

fn dev_service(host: &ScriptHost, id: &str) {
    let Some(path) = crate::dev::switch("ZERON_ZGX_DEV_SERVICE") else { return };
    let answers: Json = match std::fs::read_to_string(&path).map_err(|e| e.to_string()).and_then(|t| serde_json::from_str(&t).map_err(|e| e.to_string())) {
        Ok(json) => json,
        Err(error) => {
            eprintln!("zeron-zgx: ZERON_ZGX_DEV_SERVICE: {error}");
            return;
        }
    };
    if let Some(records) = answers.get("records") {
        host.shared(&format!("plugin.{id}.records"), Value::Nil).set(json_value(records));
    }
    let answers = std::rc::Rc::new(answers);
    host.async_action(format!("plugin.{id}.service_call"), move |asked: Value| {
        let asked: Json = serde_json::from_str(&asked.to_json()).unwrap_or_default();
        let method = asked["method"].as_str().unwrap_or_default().to_string();
        let answer = if let Some(why) = answers["fail"][&method].as_str() {
            Err(why.to_string())
        } else if method == "changes" {
            Ok(answers["changes"][asked["args"]["scope"].as_str().unwrap_or("working")].clone())
        } else {
            Ok(answers.get(&method).cloned().unwrap_or(json!(true)))
        };
        async move { answer.map(|v| json_value(&v)) }
    });
}

pub fn set_view(handle: zgx::compose::ViewHandle) {
    if let Some(b) = BRIDGE.with(|b| b.borrow().upgrade()) {
        b.first_load.set(false);
        *b.view.borrow_mut() = Some(handle);
        b.publish_page();
    }
}

/// Remove any loaded plugins whose `.loaded/<id>/<hash>/init.luau` disappeared
/// on disk immediately before an explicit interface reload, without issuing a
/// duplicate reload of its own.
pub(crate) fn prune_missing_entries() {
    if let Some(b) = BRIDGE.with(|b| b.borrow().upgrade()) {
        b.prune_missing_for_reload();
    }
}

pub fn use_zeron_template() {
    preview::enter_safe();
    if let Some(root) = templates_root()
        && let Err(error) = live::set_active(&root, live::BUILTIN)
    {
        eprintln!("zeron-zgx: Zeron's template wasn't chosen: {error}");
    }
    if let Some(b) = BRIDGE.with(|b| b.borrow().upgrade()) {
        b.chose.set(true);
        b.look();
        b.rewatch();
    }
}

fn filter_by(want: &[Plugin], items: &[Item]) -> Value {
    let filter = Capability::Named("zeron.sidebar.filter".into());
    let mut allowed = want.iter().filter(|p| p.grants.contains(&filter));
    match (allowed.next(), allowed.next()) {
        (Some(one), None) => items.iter().find(|i| i.id() == one.name).map_or(Value::Nil, |i| Value::from(i.name())),
        _ => Value::Nil,
    }
}

pub(crate) fn forget_state(host: &ScriptHost, id: &str) {
    host.forget_state(&format!("plugin:{id}"));
    if let Some(dir) = zgx_script::app_data_dir(crate::APP_ID) {
        let _ = std::fs::remove_dir_all(dir.join("script-state").join(format!("plugin%3A{id}")));
    }
}

pub(crate) fn problem_words(plugin: &str, at: &str, need: Option<&str>, error: &str) -> String {
    let place = elements::place(at);
    match need {
        Some(need) if !need.is_empty() => format!("{plugin} needs {}, but it's in {place}", needed(need)),
        _ => format!("{plugin} couldn't show in {place}: {}", recovery::first_line(error)),
    }
}

fn needed(name: &str) -> String {
    match name {
        "session" => "a session".into(),
        "sessions" => "the sessions".into(),
        "message" => "a message".into(),
        "file" => "a file".into(),
        "panel" => "a panel".into(),
        "profile" => "your profile".into(),
        "project" => "a project".into(),
        other => format!("a {other}"),
    }
}

fn template_name(root: &Path, id: &str) -> String {
    live::installed(root).into_iter().find(|t| t.id == id).map(|t| t.name).unwrap_or_else(|| id.to_string())
}

fn template_update(root: &Path, id: &str, hash: &str) -> Option<Json> {
    if hash.is_empty() {
        return None;
    }
    let found: Json = serde_json::from_slice(&std::fs::read(root.join(".updates").join(format!("{id}.json"))).ok()?).ok()?;
    if found["from"].as_str() != Some(hash) {
        return None;
    }
    let mut out = json!({ "version": found["version"].as_str().unwrap_or("") });
    if let Some(refused) = found["refused"].as_str() {
        out["refused"] = json!(refused);
    }
    Some(out)
}

pub(crate) fn icon_svg(item: &Json) -> Option<String> {
    const MAX: u64 = 32 * 1024;
    let dir = Path::new(item["snapshot"].as_str().or_else(|| item["dir"].as_str())?);
    let manifest = settings::manifest_in(dir)?;
    let rel = manifest["icon"].as_str()?;
    if rel.is_empty() || rel.starts_with('/') || rel.contains("..") || rel.contains('\\') || !rel.ends_with(".svg") {
        return None;
    }
    let path = dir.join(rel);
    let meta = std::fs::symlink_metadata(&path).ok()?;
    if !meta.is_file() || meta.len() > MAX {
        return None;
    }
    let text = std::fs::read_to_string(&path).ok()?;
    text.trim_start().starts_with("<svg").then_some(text)
}

fn page_value(state: &str, dirs: Option<&(PathBuf, PathBuf)>, list: &[Item], templates: &[Value]) -> Value {
    let row = |i: &Item| {
        let mut json = i.json.clone();
        if let Some(svg) = icon_svg(&i.json) {
            json["icon_svg"] = Json::String(svg);
        }
        json_value(&json)
    };
    let mut fields = vec![
        ("state", Value::from(state)),
        ("list", vlist(list.iter().map(row).collect::<Vec<_>>())),
        ("templates", vlist(templates.to_vec())),
    ];
    if let Some((plugins, templates)) = dirs {
        fields.push((
            "dirs",
            Value::record([
                ("plugins", Value::from(plugins.to_string_lossy().as_ref())),
                ("templates", Value::from(templates.to_string_lossy().as_ref())),
            ]),
        ));
    }
    Value::record(fields)
}

impl Bridge {
    fn me(&self) -> Rc<Bridge> {
        self.me.borrow().upgrade().expect("the bridge is alive while its host is")
    }

    pub(crate) fn item(&self, id: &str) -> Option<Item> {
        authoritative_item(&self.items.borrow(), id).cloned()
    }

    pub(crate) fn item_on(&self, device: Option<&str>, id: &str) -> Option<Item> {
        match device {
            Some(device) => self.remote.item(device, id),
            None => self.item(id),
        }
    }

    fn replaced(&self) -> Vec<Value> {
        let loaded = self.loaded.borrow();
        let active = authoritative_items(&self.items.borrow());
        let mut out: Vec<Value> = active
            .iter()
            .filter(|i| loaded.iter().any(|p| p.name == i.id()) && i.may("ui.replace"))
            .flat_map(|i| i.json["ui"]["replace"].as_array().cloned().unwrap_or_default())
            .filter_map(|m| m.as_str().map(Value::from))
            .collect();
        out.extend(
            self.overlay
                .borrow()
                .from_template
                .iter()
                .filter(|rel| rel.ends_with(".luau"))
                .map(|rel| Value::from(templates::module_of(rel).as_str())),
        );
        out
    }

    pub(crate) fn templates_dir(&self) -> Option<PathBuf> {
        self.templates_root.clone()
    }

    fn heard(&self, frame: &Json) -> bool {
        let prev_instance = self
            .list_version
            .borrow()
            .as_ref()
            .map(|(inst, _)| inst.clone());
        if !accept_frame_version(&mut self.list_version.borrow_mut(), frame) {
            return false;
        }
        if let (Some(prev), Some(cur)) = (prev_instance.as_deref(), frame["instance"].as_str())
            && prev != cur
        {
            self.user_root_confirmed.set(false);
        }
        let incoming: Vec<Item> = frame["plugins"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|json| Item { json: json.clone() })
            .collect();
        let user_ready = frame["roots"]["user"].as_bool().unwrap_or(true);
        if frame["roots"]["builtin"].as_bool().is_some() {
            self.saw_explicit_builtin_readiness.set(true);
        }
        let builtin_ready = frame_builtin_ready(frame, self.builtin_registered.get());
        let builtin_integrity_failed = frame["roots"]["builtin_integrity_failed"]
            .as_bool()
            .unwrap_or(false);
        let state_unreadable = frame["roots"]["state_unreadable"]
            .as_bool()
            .unwrap_or(false);
        let require_user_confirmation = !self.user_root_confirmed.get();
        if user_ready {
            self.user_root_confirmed.set(true);
        }
        if let (Some(p), Some(t)) = (frame["dirs"]["plugins"].as_str(), frame["dirs"]["templates"].as_str()) {
            *self.dirs.borrow_mut() = Some((PathBuf::from(p), PathBuf::from(t)));
        }
        for notice in frame["key_notices"].as_array().into_iter().flatten() {
            if let (Some(id), Some(words)) = (notice["id"].as_str(), notice["words"].as_str())
                && self.told.borrow_mut().insert(format!("key-notice:{id}"))
            {
                host_bar::notice(host_bar::Notice::key(notice["kind"].as_str().unwrap_or(""), notice["device"].as_str(), words));
            }
        }
        // One removed, or put back from elsewhere under the same id, starts
        // afresh: nothing it left (its queues, what it set, its saved state)
        // reaches what's installed now. Unready roots (e.g. a restarted engine
        // before `SetBuiltinPlugins` arrives) preserve their prior entries
        // until the engine reports them authoritatively; integrity failure
        // immediately downgrades prior built-ins to broken so their VMs unload.
        let user_plugins_root = frame["dirs"]["plugins"].as_str();
        let (list, gone) = reconcile_list(
            &self.items.borrow(),
            incoming,
            &mut self.reconcile_state.borrow_mut(),
            user_plugins_root,
            user_ready,
            builtin_ready,
            builtin_integrity_failed,
            state_unreadable,
            require_user_confirmation,
        );
        *self.items.borrow_mut() = list;
        for (id, old, had_sidebar_filter) in &gone {
            self.forget(id, old, *had_sidebar_filter);
        }
        self.state.set("ready");
        if let Some(id) = crate::dev::switch("ZERON_ZGX_REVIEW").and_then(|v| v.into_string().ok())
            && !self.reviewed.replace(true)
        {
            consent::review(&self.me(), &id, None);
        }
        if let Some(c) = &*self.consent.borrow() {
            c.follow(self);
        }
        self.apply();
        // One removed is unloaded now: what its VM held to the last (a
        // `ui.persist` it set as it went) goes too.
        for (id, _, _) in &gone {
            if !self.loaded.borrow().iter().any(|p| &p.name == id) {
                forget_state(&self.host, id);
            }
        }
        true
    }

    fn forget(&self, id: &str, old: &Item, had_sidebar_filter: bool) {
        if let Some(calls) = self.calls.borrow_mut().get_mut(id) {
            calls.list.clear();
        }
        if let Some(inbox) = self.inbox.borrow_mut().get_mut(id) {
            inbox.list.clear();
        }
        let shared: Vec<Shared> = [
            self.calls.borrow().get(id).and_then(|c| c.shared.clone()),
            self.inbox.borrow().get(id).and_then(|c| c.shared.clone()),
        ]
        .into_iter()
        .flatten()
        .collect();
        let records = self.records.borrow().get(id).cloned();
        self.problems.borrow_mut().remove(id);
        self.costs.borrow_mut().remove(id);
        self.failed_plugins.borrow_mut().forget(id);
        self.missing_entries.borrow_mut().forget(id);
        for s in shared {
            s.set(vlist(Vec::new()));
        }
        if let Some(records) = records {
            records.set(Value::record([("profile", Value::record(Vec::<(&str, Value)>::new()))]));
        }
        let changed_sidebar = had_sidebar_filter || item_changes_sidebar(old);
        if changed_sidebar {
            self.host.shared("sidebar.filter", Value::Nil).set(Value::Nil);
        }
        forget_state(&self.host, id);
    }

    fn current_rpc(&self) -> Option<Rpc> {
        self.rpc.borrow().clone().filter(|rpc| !rpc.is_closed())
    }

    fn apply(&self) {
        self.apply_inner(true);
    }

    fn prune_missing_for_reload(&self) {
        let loaded = self.loaded.borrow();
        let any_missing = loaded.iter().any(|p| !entry_is_file(&p.entry));
        let any_unloaded_missing = self.missing_entries.borrow().has_unloaded(&loaded);
        drop(loaded);
        if any_missing || any_unloaded_missing {
            self.apply_inner(false);
        }
    }

    fn apply_inner(&self, reload: bool) {
        let items = authoritative_items(&self.items.borrow());
        let conn_gen = self.connection_gen.get();
        let (want, missing) = {
            let mut failed = self.failed_plugins.borrow_mut();
            let mut recovery = self.missing_entries.borrow_mut();
            recovery.retain_active(&items);
            let (want, missing) =
                partition_ready_plugins(&items, &mut failed, &recovery, conn_gen, entry_is_file);
            recovery.clear_offline_loaded(&want);
            (want, missing)
        };
        if let Some(rpc) = self.current_rpc() {
            let should_rescan = self
                .missing_entries
                .borrow_mut()
                .begin_rescan_if_needed(&missing, conn_gen);
            if should_rescan {
                self.spawn_missing_entry_rescan(rpc, conn_gen);
            }
        } else if !missing.is_empty() {
            self.missing_entries
                .borrow_mut()
                .record_offline_missing(&missing, conn_gen);
        }
        for plugin in &want {
            self.expose(&plugin.name);
        }
        self.network.set(items.iter().filter(|i| want.iter().any(|p| p.name == i.id())).map(|i| (i.id().to_string(), i.network_hosts())));
        for item in items.iter().filter(|i| want.iter().any(|p| p.name == i.id())) {
            if let Some(dir) = item.json["snapshot"].as_str() {
                locales::publish(&self.host, item.id(), Path::new(dir));
            }
        }
        let loading: HashSet<String> = want.iter().map(|p| p.name.clone()).collect();
        self.host.shared("sidebar.filter_by", Value::Nil).set(filter_by(&want, &items));
        let before = self.item_menus.borrow().len();
        self.item_menus.borrow_mut().retain(|id, _| loading.contains(id));
        if self.item_menus.borrow().len() != before {
            self.publish_menus();
        }
        self.gh.borrow_mut().retain(|id, _| loading.contains(id));
        for (id, (shared, held)) in self.stores.borrow_mut().iter_mut() {
            if !loading.contains(id) {
                let now = store::load(id);
                if *held != now {
                    *held = now;
                    shared.set(json_value(&Json::Object(held.clone())));
                }
            }
        }
        self.sync_settings(&items, &loading);
        let before = self.pages.borrow().len();
        self.pages.borrow_mut().retain(|id, _| loading.contains(id));
        if self.pages.borrow().len() != before {
            self.publish_pages();
        }
        self.publish_page();
        let (sources, list) = self.sources(false);
        self.publish_records(&sources, &list);
        if *self.loaded.borrow() != want {
            *self.loaded.borrow_mut() = want.clone();
            self.host.set_plugins(want);
            give_memory(&self.host, items.iter().filter(|i| loading.contains(i.id())));
            if reload && !self.first_load.get() {
                self.publish_on();
                self.reload();
            }
        }
        self.publish_on();
    }

    /// Which plugins run in this window (`plugins.on`, `{ [id] = true }`),
    /// for the app's own hooks gated on one (`@account/plugins`): on in the
    /// engine's list, and loaded. Said after the load that brings a
    /// built-in's app modules in, and as loaded then (a plugin that failed
    /// and was set aside isn't on).
    fn publish_on(&self) {
        let on = Value::record(self.loaded.borrow().iter().map(|p| (p.name.as_str(), Value::from(true))).collect::<Vec<_>>());
        self.host.shared("plugins.on", Value::Nil).set(on);
        // (The app's Rust behind those hooks, at the same moment.)
        let loaded = self.loaded.borrow().clone();
        switch::set(loaded.iter().map(|p| p.name.as_str()));
    }

    fn spawn_missing_entry_rescan(&self, rpc: Rpc, conn_gen: u64) {
        let me = Rc::downgrade(&self.me());
        self.tasks.spawn(async move {
            let result = rpc
                .call_with_timeout("ListPlugins", json!({}), MISSING_ENTRY_RESCAN_TIMEOUT)
                .await;
            let Some(b) = me.upgrade() else { return };
            if b.connection_gen.get() != conn_gen {
                return;
            }
            b.missing_entries.borrow_mut().finish_rescan(conn_gen);
            match result {
                Ok(reply) if should_reconcile_rescan_reply(&reply) => {
                    if !b.heard(&reply) {
                        b.apply();
                    }
                }
                Ok(_) => {
                    // Legacy engines omit frame revisions, so a delayed ListPlugins
                    // reply cannot be ordered against a replacement WatchPlugins
                    // stream. Finish recovery and reapply current authoritative items.
                    b.apply();
                }
                Err(error) => {
                    eprintln!("zeron-zgx: plugins: rescan after missing snapshot failed: {error}");
                    b.apply();
                }
            }
        });
    }

    fn reload(&self) {
        if let Err(error) = self.host.reload() {
            eprintln!("zeron-zgx: the window didn't reload with its plugins: {error}");
            self.blame(&error);
        }
    }

    fn wait_for_setup(self: &Rc<Self>, again: crate::engine::rpc::Again) {
        if self.state.get() != "setup" {
            eprintln!("zeron-zgx: plugins: waiting for the account's setup to be finished");
            self.state.set("setup");
            self.publish_page();
        }
        let me = Rc::downgrade(self);
        self.tasks.spawn(async move {
            crate::auth::set_up().await;
            let Some(b) = me.upgrade() else { return };
            if b.state.get() == "setup" {
                b.state.set("loading");
                b.publish_page();
            }
            again();
        });
    }

    fn later_blame(&self, error: String) {
        let me = Rc::downgrade(&self.me());
        self.tasks.spawn(async move {
            if let Some(b) = me.upgrade() {
                b.blame(&error);
            }
        });
    }

    fn blame(&self, error: &str) {
        self.blame_as(error, false);
    }

    fn blame_as(&self, error: &str, loading: bool) {
        if !loading && preview::refused(error) {
            return;
        }
        let loaded = self.loaded.borrow().clone();
        let entry_failures = recovery::missing_entry_failures(error, &loaded);
        if !entry_failures.is_empty() {
            let conn_gen = self.connection_gen.get();
            let rpc = self.current_rpc();
            let mut recover: Vec<MissingEntry> = Vec::new();
            let mut withdraw_only: Vec<MissingEntry> = Vec::new();
            let mut failed_any = false;
            for (id, failed_entry) in entry_failures {
                let Some(item) = self.item(&id) else {
                    continue;
                };
                let Some(current) = item.plugin() else {
                    continue;
                };
                if !recovery::same_entry_path(&current.entry, &failed_entry) {
                    // A newer WatchPlugins frame already moved this plugin to a fresh snapshot.
                    continue;
                }
                if conn_gen == 0 || rpc.is_none() {
                    // Either still in preload() or offline without a live Rpc:
                    // withdraw without polling for a connection or poisoning
                    // `failed_plugins`; the next connect() clears this state.
                    withdraw_only.push(MissingEntry {
                        id,
                        hash: item.hash().to_string(),
                        entry: current.entry,
                    });
                } else if self
                    .missing_entries
                    .borrow()
                    .is_exhausted(&id, conn_gen, item.hash(), &current.entry)
                {
                    if self.record_plugin_failed(&id, error) {
                        failed_any = true;
                    }
                } else {
                    recover.push(MissingEntry {
                        id,
                        hash: item.hash().to_string(),
                        entry: current.entry,
                    });
                }
            }
            if !recover.is_empty()
                && let Some(rpc) = rpc
            {
                let should_rescan = self
                    .missing_entries
                    .borrow_mut()
                    .queue_from_failure(&recover, conn_gen);
                if should_rescan {
                    self.spawn_missing_entry_rescan(rpc, conn_gen);
                }
            }
            if !withdraw_only.is_empty() {
                self.missing_entries
                    .borrow_mut()
                    .withhold_until_reconnect(&withdraw_only, conn_gen);
            }
            if failed_any || !recover.is_empty() || !withdraw_only.is_empty() {
                self.apply();
            }
            return;
        }
        if let Some(id) = recovery::blame(error, &loaded) {
            self.plugin_failed(&id, error);
            return;
        }
        let Some(root) = self.templates_dir() else { return };
        let overlay = self.overlay.borrow().clone();
        if overlay.template == live::BUILTIN {
            return;
        }
        match live::blame(error, &root, &overlay) {
            Some(rel) if rel == "app.luau" => self.template_broken(error),
            Some(rel) => self.file_failed(&rel, error),
            None if loading => self.template_broken(error),
            None => {}
        }
    }

    fn record_plugin_failed(&self, id: &str, error: &str) -> bool {
        let Some(item) = self.item(id) else { return false };
        if !self.failed_plugins.borrow_mut().fail(id, item.hash(), &recovery::reason(error)) {
            return false;
        }
        eprintln!("zeron-zgx: plugin {id} failed and is withdrawn: {}", recovery::first_line(error));
        let why = self.failed_plugins.borrow().why(id).unwrap_or_default().to_string();
        self.request(
            "plugin_failed",
            item.name(),
            Value::record([("id", Value::from(id)), ("error", Value::from(why.as_str()))]),
        );
        true
    }

    pub(crate) fn plugin_failed(&self, id: &str, error: &str) {
        if self.record_plugin_failed(id, error) {
            self.apply();
        }
    }

    fn file_failed(&self, rel: &str, error: &str) {
        let Some(root) = self.templates_dir() else { return };
        let id = self.overlay.borrow().template.clone();
        let version = live::file_stamp(&root.join(&id).join(rel));
        if !self.failed_files.borrow_mut().fail(&format!("{id}:{rel}"), &version, error) {
            return;
        }
        let n = {
            let mut fallbacks = self.fallbacks.borrow_mut();
            let n = fallbacks.entry(id.clone()).or_default();
            *n += 1;
            *n
        };
        if n > MOST_FALLBACKS {
            self.template_broken(error);
            return;
        }
        eprintln!("zeron-zgx: template {id}: {rel} failed, showing Zeron's own: {}", recovery::first_line(error));
        let what = if rel.ends_with(".luau") { templates::title(&templates::module_of(rel)) } else { rel.to_string() };
        self.request("template_failed", &what, Value::from(rel));
        self.look();
    }

    fn template_broken(&self, error: &str) {
        let Some(root) = self.templates_dir() else { return };
        let id = self.overlay.borrow().template.clone();
        if id == live::BUILTIN {
            return;
        }
        if !self.broken.borrow_mut().fail(&id, &live::template_stamp(&root.join(&id)), error) {
            return;
        }
        eprintln!("zeron-zgx: template {id} can't run, showing Zeron's own: {}", recovery::first_line(error));
        let name = template_name(&root, &id);
        self.request("template_broken", &name, Value::from(id.as_str()));
        self.look();
    }

    pub(crate) fn look(&self) {
        if !self.uses_live_entry {
            self.publish_templates();
            return;
        }
        if self.looking.replace(true) {
            self.look_again.set(true);
            return;
        }
        let Some(root) = self.templates_dir() else {
            self.looking.set(false);
            return;
        };
        let me = Rc::downgrade(&self.me());
        let last = self.laid.borrow().ui_stamp.clone();
        self.tasks.spawn(async move {
            let ui = crate::ui_dir();
            let survey = {
                let root = root.clone();
                off_thread(move || live::survey(&ui, &root, (!last.is_empty()).then_some(last.as_str()))).await
            };
            let Some(b) = me.upgrade() else { return };
            if let Some(survey) = survey {
                b.clone().looked(&root, survey).await;
            }
            b.looking.set(false);
            if b.look_again.replace(false) {
                b.look();
            }
        });
    }

    async fn looked(self: Rc<Self>, root: &Path, survey: live::Survey) {
        if !self.uses_live_entry {
            return;
        }
        if let Err(error) = &survey.synced {
            eprintln!("zeron-zgx: Zeron's own interface wasn't copied: {error}");
            return;
        }
        let id = survey.id.clone();
        let whole_failed = id != live::BUILTIN && self.broken.borrow_mut().holds(&id, &survey.template_stamp);
        let failed: BTreeSet<String> = {
            let mut failures = self.failed_files.borrow_mut();
            survey.files.iter().filter(|(rel, at)| failures.holds(&format!("{id}:{rel}"), at)).map(|(rel, _)| rel.clone()).collect()
        };
        let want = live::Laid { ui_stamp: survey.ui_stamp, id: id.clone(), template_stamp: survey.template_stamp, whole_failed, failed };
        let compose = *self.laid.borrow() != want;
        let template = {
            let l = self.laid.borrow();
            l.id != want.id || l.template_stamp != want.template_stamp || l.whole_failed != want.whole_failed || l.failed != want.failed
        };
        let was_previewing = preview::current();
        let lays_again = lays_again(was_previewing.is_some(), &self.overlay.borrow(), self.trust.borrow().as_ref(), &id);
        let copy = if id != live::BUILTIN && (compose || lays_again) {
            let (at, of) = (root.to_path_buf(), id.clone());
            off_thread(move || live::snapshot(&at, &of).ok()).await.flatten()
        } else {
            None
        };
        let compose = compose || copy.is_some();
        let judged = match &copy {
            Some((at, plain)) => {
                let (at, plain, of) = (at.clone(), *plain, id.clone());
                off_thread(move || preview::judged(&of, &at, plain)).await.map(|(official, digest)| live::Judged { id: id.clone(), official, digest })
            }
            None if !compose => self.trust.borrow().clone().filter(|j| j.id == id),
            None => None,
        };
        let trusted = id == live::BUILTIN || judged.as_ref().is_some_and(|j| j.official || preview::kept(&j.id, &j.digest));
        let was = self.laid.borrow().id.clone();
        let name = template_name(root, &id);
        let kept = trusted && was_previewing.as_ref().is_some_and(|p| p.id == id);
        let dropped = !kept && was_previewing.as_ref().is_some_and(|p| trusted || p.id != id);
        let held_state = move |host: &ScriptHost| {
            if kept {
                host.keep_held_state();
            } else if dropped {
                host.drop_held_state();
            }
        };
        let switch = preview::Switch::begin((!trusted).then(|| preview::Preview { id: id.clone(), name: name.clone() }), id != live::BUILTIN);
        let retry = kept && {
            let files = self.failed_files.borrow_mut().forget_under(&format!("{id}:"));
            let whole = self.broken.borrow().why(&id).is_some();
            self.broken.borrow_mut().forget(&id);
            self.fallbacks.borrow_mut().remove(&id);
            files || whole
        };
        if was != id && !self.chose.replace(false) && !was.is_empty() {
            let by_chat = std::fs::read(root.join(".active.by.json"))
                .ok()
                .and_then(|b| serde_json::from_slice::<Json>(&b).ok())
                .is_some_and(|v| v["chat"].as_str().is_some_and(|c| !c.is_empty()));
            host_bar::notice(host_bar::Notice::switched(&name, id == live::BUILTIN, by_chat, !trusted));
        }
        let mut changed = 0;
        let mut was_laid = true;
        let want_again = want.clone();
        let source = copy.as_ref().map(|(at, _)| at.clone());
        let laid_judged = if id == live::BUILTIN { Some(live::Judged { id: id.clone(), ..Default::default() }) } else { judged.clone() };
        if compose && (id == live::BUILTIN || source.is_some()) {
            let (id, failed, whole) = (want.id.clone(), want.failed.clone(), want.whole_failed);
            match lay_down(root, id, source.clone(), failed, whole, want, laid_judged.clone(), &self.laid, &self.trust, &self.overlay).await {
                Ok(n) => changed = n,
                Err(error) => {
                    was_laid = false;
                    eprintln!("zeron-zgx: the template wasn't laid over Zeron's own: {error}");
                }
            }
        } else if compose {
            was_laid = false;
            eprintln!("zeron-zgx: the template wasn't laid over Zeron's own: it couldn't be copied");
        }
        self.publish_templates();
        if compose || kept || retry || was != id || !self.page_published.get() {
            self.publish_page();
        }
        let reloads = kept || (changed > 0 && template);
        let lay = {
            let (me, root) = (self.clone(), root.to_path_buf());
            move |which: preview::Lay| me.clone().lay_for_switch(root.clone(), which, want_again.clone(), source.clone(), laid_judged.clone())
        };
        let owed = preview::reload_owed();
        let own_app = self.overlay.borrow().from_template.iter().any(|rel| zeron_plugin_guard::path::fold(rel) == "app.luau");
        let before_reload = {
            let me = self.clone();
            move || me.prune_missing_for_reload()
        };
        let finished = switch
            .finish_with(was_laid, reloads, own_app, &self.host, held_state, lay, before_reload)
            .await;
        if let preview::Finished::Failed { error, lifted } = finished {
            eprintln!("zeron-zgx: the window didn't reload: {}", recovery::first_line(&error));
            self.blame_as(&error, true);
            if lifted && !owed {
                self.look();
            } else if lifted {
                eprintln!("zeron-zgx: the window still owes a load: tried again at the next change");
            }
        }
        if !reloads && changed > 0 {
            self.host.reload_if_changed();
        }
        if retry {
            self.look();
        }
    }

    async fn lay_for_switch(self: Rc<Self>, root: PathBuf, which: preview::Lay, want: live::Laid, copy: Option<PathBuf>, judged: Option<live::Judged>) -> bool {
        let next = which == preview::Lay::Next;
        let (id, failed, whole) = if next { (want.id.clone(), want.failed.clone(), want.whole_failed) } else { (live::BUILTIN.to_string(), BTreeSet::new(), false) };
        let (then, source, judged) = if next {
            (want, copy, judged)
        } else {
            (live::Laid::default(), None, Some(live::Judged { id: live::BUILTIN.into(), ..Default::default() }))
        };
        match lay_down(&root, id, source, failed, whole, then, judged, &self.laid, &self.trust, &self.overlay).await {
            Ok(_) => true,
            Err(error) => {
                eprintln!("zeron-zgx: the template wasn't laid over Zeron's own: {error}");
                false
            }
        }
    }

    fn rewatch(&self) {
        if let Some(rewatch) = &*self.rewatch.borrow() {
            rewatch.send(());
        }
    }

    fn publish_templates(&self) {
        let Some(root) = self.templates_dir() else { return };
        let active = self.overlay.borrow().template.clone();
        let mut list = Vec::new();
        let mut status = serde_json::Map::new();
        let installed = live::installed(&root);
        crate::themes::set_templates(
            installed
                .iter()
                .filter(|t| t.id != live::BUILTIN)
                .map(|t| crate::themes::TemplateTheme { template: t.id.clone(), name: t.name.clone(), file: self.looks.theme_file(&root, &t.id) })
                .collect(),
        );
        for t in installed {
            let broken = self.broken.borrow().why(&t.id).map(String::from);
            let errors: BTreeMap<String, String> = live::files(&root.join(&t.id), |_| true)
                .keys()
                .filter_map(|rel| self.failed_files.borrow().why(&format!("{}:{rel}", t.id)).map(|why| (rel.clone(), why.to_string())))
                .collect();
            let (state, error) = if let Some(why) = &broken {
                ("broken", Some(why.clone()))
            } else if let Some((rel, why)) = errors.iter().next() {
                ("errors", Some(format!("{rel}: {why}")))
            } else if t.out_of_date {
                ("out_of_date", None)
            } else {
                ("ok", None)
            };
            if broken.is_some() || !errors.is_empty() {
                let mut entry = json!({ "files": errors });
                if let Some(why) = &broken {
                    entry["root"] = Json::String(why.clone());
                }
                status.insert(t.id.clone(), entry);
            }
            let mut fields = vec![
                ("id", Value::from(t.id.as_str())),
                ("name", Value::from(t.name.as_str())),
                ("description", Value::from(t.description.as_str())),
                ("author", Value::from(t.author.as_str())),
                ("version", Value::from(t.version.as_str())),
                ("zeron_version", Value::from(t.zeron_version.as_str())),
                ("builtin", Value::from(t.id == live::BUILTIN || t.official.is_some())),
                ("active", Value::from(t.id == active)),
                ("status", Value::from(state)),
            ];
            if let Some(error) = error {
                fields.push(("error", Value::from(error.as_str())));
            }
            let look = self.looks.look(&root, &t.id);
            if !look.is_null() {
                fields.push(("look", json_value(&look)));
            }
            if let Some(imported) = &t.imported {
                let mut imported = imported.clone();
                if let Some(source) = imported.get_mut("source").and_then(Json::as_object_mut) {
                    source.retain(|k, _| matches!(k.as_str(), "kind" | "url" | "ref"));
                }
                if let Some(found) = template_update(&root, &t.id, imported["hash"].as_str().unwrap_or("")) {
                    fields.push(("update", json_value(&found)));
                }
                fields.push(("imported", json_value(&imported)));
            }
            list.push(Value::record(fields));
        }
        let mut pending = live::pending(&root);
        for p in &mut pending {
            let name = p["pending"].as_str().unwrap_or("").to_string();
            p["here"] = json!(self.told.borrow().contains(&format!("template:{name}")));
        }
        templates::write_if_changed(&root.join(live::STATUS), &Json::Object(status));
        self.templates_page.set(Value::record([
            ("state", Value::from("ready")),
            ("active", Value::from(active.as_str())),
            ("dir", Value::from(root.to_string_lossy().as_ref())),
            ("list", vlist(list)),
            ("pending", vlist(pending.iter().map(json_value).collect())),
        ]));
    }

    fn publish_page(&self) {
        if cfg!(test) {
            return self.publish_page_now();
        }
        if self.page_due.replace(true) {
            return;
        }
        let settle = if self.page_published.get() { PAGE_SETTLE } else { PAGE_SETTLE_LAUNCH };
        let me = Rc::downgrade(&self.me());
        self.tasks.spawn(async move {
            zgx::timer::sleep(settle).await;
            if let Some(b) = me.upgrade() {
                b.page_due.set(false);
                b.page_published.set(true);
                b.publish_page_now();
            }
        });
    }

    fn publish_page_now(&self) {
        let (ids, classes, tree) = self.elements_report().map(|r| elements::from_report(&r)).unwrap_or_default();
        let contributions = self.host.contributions();
        let conn_gen = self.connection_gen.get();
        let items: Vec<Item> = {
            let loaded = self.loaded.borrow();
            let missing_entries = self.missing_entries.borrow();
            self.items
                .borrow()
                .iter()
                .map(|i| {
                    let mut i = i.clone();
                    if let Some(why) = self.failed_plugins.borrow().why(i.id()) {
                        i.json["failed"] = Json::String(why.to_string());
                    }
                    if let Some(lost) = SHORTCUTS_TAKEN.with(|t| t.borrow().get(i.id()).cloned())
                        && !lost.is_empty()
                    {
                        let name_of = |id: &str| self.item(id).map_or_else(|| id.to_string(), |p| p.name().to_string());
                        i.json["problem"] = Json::String(shortcut_notice(&lost, name_of));
                    }
                    if let Some((hash, words)) = self.problems.borrow().get(i.id())
                        && hash == i.hash()
                    {
                        i.json["problem"] = Json::String(words.clone());
                    }
                    if i.status() == "on" {
                        let mine: Vec<&zgx_script::ContributionReport> = contributions.iter().filter(|c| c.plugin == i.id()).collect();
                        let nowhere: std::collections::BTreeSet<String> = mine
                            .iter()
                            .filter(|c| c.matches == 0 && c.error.is_none() && !ids.is_empty())
                            .map(|c| c.target.clone())
                            .collect();
                        let mut missing: Vec<Json> = Vec::new();
                        for target in elements::not_shown(&nowhere, &ids, &classes) {
                            let place = Json::String(elements::place(&target).to_string());
                            if !missing.contains(&place) {
                                missing.push(place);
                            }
                        }
                        if !missing.is_empty() {
                            i.json["hidden"] = Json::Array(missing);
                        }
                        if i.json["problem"].is_null()
                            && i.json["failed"].is_null()
                            && let Some(why) =
                                missing_snapshot_problem(&i, &loaded, &missing_entries, conn_gen)
                        {
                            i.json["problem"] = Json::String(why.to_string());
                        }
                        if i.json["problem"].is_null()
                            && let Some(c) = mine.iter().find(|c| c.error.is_some())
                        {
                            i.json["problem"] = Json::String(problem_words(i.name(), &c.target, None, c.error.as_deref().unwrap_or("")));
                        }
                        if i.json["problem"].is_null()
                            && let Some(slow) = self.costs.borrow().get(i.id()).and_then(surfaces::cost_words)
                        {
                            i.json["problem"] = Json::String(slow);
                        }
                    }
                    i
                })
                .collect()
        };
        let mut page = page_value(self.state.get(), self.dirs.borrow().as_ref(), &items, &[]);
        if let Value::Map(fields) = &page {
            let mut fields: Vec<(std::rc::Rc<str>, Value)> = fields.to_vec();
            fields.push(("replaced".into(), vlist(self.replaced())));
            page = Value::record(fields);
        }
        self.page.set(page);
        if !ids.is_empty() {
            write_elements(&elements::describe(&ids, &classes, tree));
        }
    }

    fn elements_report(&self) -> Option<zgx_script::ElementsReport> {
        let ui = self.ui.upgrade()?;
        let view = self.view.borrow();
        Some(self.host.elements(&ui, view.as_ref()?))
    }

    fn sources(&self, track: bool) -> (records::Sources, Value) {
        let read = |key: &str| {
            let signal = self.host.shared(key, Value::Nil).signal();
            let value = if track { signal.get() } else { signal.with_untracked(Value::clone) };
            value_json(&value)
        };
        let messages_wanted = authoritative_items(&self.items.borrow())
            .iter()
            .any(|i| i.status() == "on" && records::reads_messages(&i.permissions()));
        // (No plugin reading them: nothing is made of a whole transcript.)
        let messages = if messages_wanted { read("chat.messages") } else { Json::Null };
        let signal = self.host.shared("sessions", Value::Nil).signal();
        let all = if track { signal.get() } else { signal.with_untracked(Value::clone) };
        let sources = records::Sources {
            sessions: Json::Null,
            messages,
            profile: read("plugins.profile"),
            hide_emails: read("plugins.hide_emails").as_bool().unwrap_or(false),
        };
        (sources, all)
    }

    fn publish_records(&self, sources: &records::Sources, list: &Value) {
        let items = authoritative_items(&self.items.borrow());
        let shared: Vec<(Shared, Value)> = items
            .iter()
            .filter(|i| i.status() == "on")
            .filter_map(|i| {
                let shared = self.records.borrow().get(i.id()).cloned()?;
                Some((shared, records::published(&i.permissions(), &i.change(), sources, list)))
            })
            .collect();
        for (shared, value) in shared {
            shared.set(value);
        }
    }

    fn problem(&self, plugin: &str, problem: &Value) {
        let Some(item) = self.item(plugin) else { return };
        let words = problem_words(
            item.name(),
            &problem.field("at").map(text).unwrap_or_default(),
            problem.field("need").map(text).as_deref(),
            &problem.field("error").map(text).unwrap_or_default(),
        );
        let mut problems = self.problems.borrow_mut();
        if problems.get(plugin).is_some_and(|(hash, said)| hash == item.hash() && *said == words) {
            return;
        }
        eprintln!("zeron-zgx: plugin {plugin}: {words}");
        problems.insert(plugin.to_string(), (item.hash().to_string(), words));
        drop(problems);
        self.publish_page();
    }

    fn request(&self, kind: &str, title: &str, value: Value) {
        let seq = self.request_seq.get() + 1;
        self.request_seq.set(seq);
        let mut list = self.request_list.borrow_mut();
        list.push(Value::record([
            ("seq", Value::from(seq as f64)),
            ("kind", Value::from(kind)),
            ("title", Value::from(title)),
            ("value", value),
        ]));
        let len = list.len();
        if len > REQUESTS {
            list.drain(..len - REQUESTS);
        }
        let value = vlist(list.clone());
        drop(list);
        self.requests.set(value);
    }

    fn publish_menus(&self) {
        let all: Vec<Value> = self.item_menus.borrow().values().flat_map(|items| items.iter().cloned()).collect();
        for plugin in self.exposed.borrow().iter() {
            self.host.shared(&format!("plugin.{plugin}.menu_items"), vlist(Vec::new())).set(vlist(plugin_menus::offered_to(plugin, &all)));
        }
        self.menus.set(vlist(all));
    }

    fn push_call(&self, plugin: &str, id: String, kind: &str, fields: Vec<(&str, Value)>) {
        let publish = {
            let mut calls = self.calls.borrow_mut();
            let entry = calls.entry(plugin.into()).or_default();
            let mut record = vec![("id", Value::from(id.as_str())), ("kind", Value::from(kind))];
            record.extend(fields);
            entry.list.push((id, Value::record(record)));
            entry.shared.clone().map(|s| (s, vlist(entry.list.iter().map(|(_, v)| v.clone()).collect())))
        };
        if let Some((shared, value)) = publish {
            shared.set(value);
        }
    }

    fn take_call(&self, plugin: &str, id: &str) -> Option<Value> {
        let (call, publish) = {
            let mut calls = self.calls.borrow_mut();
            let entry = calls.get_mut(plugin)?;
            let at = entry.list.iter().position(|(c, _)| c == id)?;
            let (_, call) = entry.list.remove(at);
            let publish = entry.shared.clone().map(|s| (s, vlist(entry.list.iter().map(|(_, v)| v.clone()).collect())));
            (call, publish)
        };
        if let Some((shared, value)) = publish {
            shared.set(value);
        }
        Some(call)
    }

    fn tool_call(&self, call: &Json) {
        if std::env::var_os("ZERON_ZGX_PLUGIN_LOG").is_some() {
            eprintln!("zeron-zgx: plugins: a tool call: {call}");
        }
        let id = call["callId"].as_str().unwrap_or("").to_string();
        let plugin = call["plugin"].as_str().unwrap_or("").to_string();
        if id.is_empty() {
            return;
        }
        if let Some(why) = self.failed_plugins.borrow().why(&plugin) {
            let name = self.item(&plugin).map(|i| i.name().to_string()).unwrap_or(plugin.clone());
            answer_tool(id, false, Json::Null, format!("{name} stopped working: {why}"));
            return;
        }
        if let Some(tool @ ("@status" | "@snapshot")) = call["tool"].as_str() {
            self.status_call(&plugin, id, tool == "@snapshot");
            return;
        }
        let loaded = self.loaded.borrow().iter().any(|p| p.name == plugin && plugin != "templates");
        if !loaded {
            let name = self.item(&plugin).map(|i| i.name().to_string()).unwrap_or(plugin.clone());
            answer_tool(id, false, Json::Null, format!("{name} isn't on in Zeron right now"));
            return;
        }
        let mut fields = vec![
            ("tool", Value::from(call["tool"].as_str().unwrap_or(""))),
            ("args", json_value(&call["args"])),
        ];
        if let Some(chat) = call["chatId"].as_str() {
            fields.push(("chat", Value::from(chat)));
        }
        self.push_call(&plugin, id, "tool", fields);
    }

    fn result(&self, plugin: &str, answer: &Value) {
        if std::env::var_os("ZERON_ZGX_PLUGIN_LOG").is_some() {
            eprintln!("zeron-zgx: plugins: {plugin} answered {}", answer.to_json());
        }
        let id = answer.field("id").map(text).unwrap_or_default();
        let Some(call) = self.take_call(plugin, &id) else { return };
        if call.field("kind").map(text).as_deref() == Some("where") {
            self.status_answer(plugin, id, &call, answer);
            return;
        }
        if call.field("kind").map(text).as_deref() != Some("tool") {
            return;
        }
        let ok = answer.field("ok").is_some_and(Value::truthy);
        let value = answer.field("value").map(value_json).unwrap_or(Json::Null);
        let error = answer.field("error").map(text).unwrap_or_default();
        answer_tool(id, ok, value, error);
    }

    fn message(&self, message: &Json) {
        let plugin = message["plugin"].as_str().unwrap_or("").to_string();
        let mut inbox = self.inbox.borrow_mut();
        let entry = inbox.entry(plugin).or_default();
        entry.seq += 1;
        let mut fields = vec![
            ("seq", Value::from(entry.seq as f64)),
            ("from", json_value(&message["from"])),
            ("data", json_value(&message["data"])),
            ("at", Value::from(message["at"].as_f64().unwrap_or(0.))),
        ];
        if let Some(event) = message["event"].as_str() {
            fields.push(("event", Value::from(event)));
            fields.push(("here", Value::from(message["here"].as_bool().unwrap_or(false))));
        }
        entry.list.push(Value::record(fields));
        let len = entry.list.len();
        if len > INBOX {
            entry.list.drain(..len - INBOX);
        }
        let publish = entry.shared.clone().map(|s| (s, vlist(entry.list.clone())));
        drop(inbox);
        if let Some((shared, value)) = publish {
            shared.set(value);
        }
    }

    fn ack(&self, plugin: &str, seq: f64) {
        let publish = {
            let mut inbox = self.inbox.borrow_mut();
            let Some(entry) = inbox.get_mut(plugin) else { return };
            entry.list.retain(|m| m.field("seq").and_then(as_f64).is_some_and(|s| s > seq));
            entry.shared.clone().map(|s| (s, vlist(entry.list.clone())))
        };
        if let Some((shared, value)) = publish {
            shared.set(value);
        }
    }

    fn expose(&self, id: &str) {
        if !self.exposed.borrow_mut().insert(id.to_string()) {
            return;
        }
        let host = &self.host;
        let calls_key = format!("plugin.{id}.calls");
        let inbox_key = format!("plugin.{id}.inbox");
        expose_own(host, id);
        {
            let shared = host.shared(&format!("plugin.{id}.records"), Value::Nil);
            shared.set(Value::record([("profile", Value::record(Vec::<(&str, Value)>::new()))]));
            self.records.borrow_mut().insert(id.to_string(), shared);
        }
        {
            let mut calls = self.calls.borrow_mut();
            let entry = calls.entry(id.into()).or_default();
            let shared = host.shared(&calls_key, vlist(Vec::new()));
            shared.set(vlist(entry.list.iter().map(|(_, v)| v.clone()).collect::<Vec<_>>()));
            entry.shared = Some(shared);
        }
        {
            let mut inbox = self.inbox.borrow_mut();
            let entry = inbox.entry(id.into()).or_default();
            let shared = host.shared(&inbox_key, vlist(Vec::new()));
            shared.set(vlist(entry.list.clone()));
            entry.shared = Some(shared);
        }
        let plugin = id.to_string();
        let me = Rc::downgrade(&self.me());
        host.action(format!("plugin.{id}.result"), {
            let (me, plugin) = (me.clone(), plugin.clone());
            move |answer| {
                if let Some(b) = me.upgrade() {
                    b.result(&plugin, &answer);
                }
            }
        });
        host.action(format!("plugin.{id}.ack"), {
            let (me, plugin) = (me.clone(), plugin.clone());
            move |seq| {
                if let Some(b) = me.upgrade() {
                    b.ack(&plugin, as_f64(&seq).unwrap_or(0.));
                }
            }
        });
        host.async_action(format!("plugin.{id}.send"), {
            let (me, plugin) = (me.clone(), plugin.clone());
            move |arg| {
                let (me, plugin) = (me.clone(), plugin.clone());
                async move {
                    let allowed = me.upgrade().and_then(|b| b.item(&plugin)).is_some_and(|i| i.may("devices"));
                    if !allowed {
                        return Err("This plugin wasn't allowed to send to your devices".to_string());
                    }
                    let to = arg.field("to").map(text).filter(|t| !t.is_empty()).unwrap_or_else(|| "*".into());
                    let data = arg.field("data").map(value_json).unwrap_or(Json::Null);
                    let reply = engine::get()
                        .call("PluginSend", json!({ "plugin": plugin, "to": to, "data": data }))
                        .await
                        .map_err(|e| engine::outcome(&e).to_string())?;
                    Ok(json_value(&reply["results"]))
                }
            }
        });
        host.async_action(format!("plugin.{id}.service_call"), {
            let plugin = plugin.clone();
            move |asked| {
                let plugin = plugin.clone();
                async move {
                    let asked = value_json(&asked);
                    let mut params = json!({ "plugin": plugin, "method": asked["method"], "args": asked["args"] });
                    if let Some(device) = asked["device"].as_str().filter(|d| !d.is_empty()) {
                        params["device"] = json!(device);
                    }
                    if let Some(timeout) = asked["timeout"].as_f64() {
                        params["timeout"] = json!(timeout);
                    }
                    let reply = call("CallPluginService", params).await.map_err(|e| {
                        if e.contains("unknown method") {
                            "old_engine: This device's Zeron is from before plugin services".to_string()
                        } else {
                            e
                        }
                    })?;
                    if reply["ok"].as_bool() == Some(true) {
                        Ok(json_value(&reply["value"]))
                    } else {
                        Err(format!(
                            "{}: {}",
                            reply["reason"].as_str().unwrap_or("failed"),
                            reply["message"].as_str().unwrap_or("The service didn't answer")
                        ))
                    }
                }
            }
        });
        host.async_action(format!("plugin.{id}.agents"), {
            let (me, plugin) = (me.clone(), plugin.clone());
            move |asked| {
                let (me, plugin) = (me.clone(), plugin.clone());
                async move {
                    let asked = value_json(&asked);
                    let op = asked["op"].as_str().unwrap_or_default().to_owned();
                    let mut params = json!({ "plugin": plugin, "op": op, "args": asked["args"] });
                    let device = asked["device"].as_str().filter(|d| !d.is_empty()).map(str::to_owned);
                    if let Some(device) = &device {
                        params["device"] = json!(device);
                    }
                    if op == "listen" {
                        params["listeners"] = if asked["listeners"].is_array() { asked["listeners"].clone() } else { json!([]) };
                    }
                    let reply = call("PluginAgents", params).await.map_err(|e| {
                        if e.contains("unknown method") {
                            "old_engine: This device's Zeron is from before plugins could read usage".to_string()
                        } else {
                            e
                        }
                    })?;
                    if reply["ok"].as_bool() != Some(true) {
                        return Err(format!(
                            "{}: {}",
                            reply["reason"].as_str().unwrap_or("failed"),
                            reply["message"].as_str().unwrap_or("Zeron didn't answer")
                        ));
                    }
                    let value = &reply["value"];
                    if op == "set_default_model"
                        && device.is_none()
                        && let (Some(b), Some(harness), Some(model)) =
                            (me.upgrade(), value["provider"].as_str(), value["model"].as_str())
                    {
                        let at = std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .map_or(0, |d| d.as_millis() as i64);
                        b.host.shared("plugins.new_chat_model", Value::Nil).set(json_value(&json!({
                            "model": format!("{harness}/{model}"),
                            "effort": value["effort"],
                            "seq": at,
                            "by": plugin,
                        })));
                    }
                    Ok(json_value(value))
                }
            }
        });
        host.action(format!("plugin.{id}.menus"), {
            let (me, plugin) = (me.clone(), plugin.clone());
            move |list| {
                if let Some(b) = me.upgrade() {
                    b.set_menus(&plugin, &list);
                }
            }
        });
        host.action(format!("plugin.{id}.menu_run"), {
            let (me, plugin) = (me.clone(), plugin.clone());
            move |asked: Value| {
                let Some(b) = me.upgrade() else { return };
                let all: Vec<Value> = b.item_menus.borrow().values().flat_map(|items| items.iter().cloned()).collect();
                let Some((target, item)) = plugin_menus::route(&plugin, &asked, &all) else { return };
                if !b.loaded.borrow().iter().any(|p| p.name == target) {
                    return;
                }
                let context = asked.field("context").cloned().unwrap_or(Value::Nil);
                b.push_call(&target, format!("menu-{}", next_id()), "menu", vec![("item", Value::from(item.as_str())), ("args", context)]);
            }
        });
        host.action(format!("plugin.{id}.problem"), {
            let (me, plugin) = (me.clone(), plugin.clone());
            move |problem| {
                if let Some(b) = me.upgrade() {
                    let (me, plugin) = (Rc::downgrade(&b), plugin.clone());
                    b.tasks.spawn(async move {
                        if let Some(b) = me.upgrade() {
                            b.problem(&plugin, &problem);
                        }
                    });
                }
            }
        });
        host.action(format!("plugin.{id}.toast"), {
            let (me, plugin) = (me.clone(), plugin.clone());
            move |message| {
                if let Some(b) = me.upgrade() {
                    b.toast(&plugin, &text(&message));
                }
            }
        });
        {
            let shared = host.shared(&format!("plugin.{id}.github"), Value::record(Vec::<(&str, Value)>::new()));
            self.gh.borrow_mut().entry(id.to_string()).or_default().shared = Some(shared);
        }
        {
            let held = store::load(id);
            let shared = host.shared(&format!("plugin.{id}.store"), json_value(&Json::Object(held.clone())));
            shared.set(json_value(&Json::Object(held.clone())));
            self.stores.borrow_mut().insert(id.to_string(), (shared, held));
        }
        {
            let manifest = self.item(id).and_then(|i| i.json["snapshot"].as_str().map(PathBuf::from)).and_then(|s| settings::manifest_in(&s));
            let values = self.settings.borrow().values_from(id, manifest.as_ref());
            let shared = host.shared(&format!("plugin.{id}.settings"), json_value(&Json::Object(values.clone())));
            shared.set(json_value(&Json::Object(values)));
            self.settings_own.borrow_mut().insert(id.to_string(), shared);
        }
        host.action(format!("plugin.{id}.setting_status"), {
            let (me, plugin) = (me.clone(), plugin.clone());
            move |asked| {
                if let Some(b) = me.upgrade() {
                    let asked = value_json(&asked);
                    let id = asked["id"].as_str().unwrap_or_default().to_string();
                    let status = if asked["status"].is_null() { Json::Null } else { asked["status"].clone() };
                    let done = b.settings.borrow_mut().set_status(&plugin, &id, &status);
                    match done {
                        Ok(true) => b.publish_settings(true, &[]),
                        Ok(false) => {}
                        Err(why) => eprintln!("zeron-zgx: plugin {plugin}: a setting's status wasn't shown: {why}"),
                    }
                }
            }
        });
        host.action(format!("plugin.{id}.store_set"), {
            let (me, plugin) = (me.clone(), plugin.clone());
            move |asked| {
                if let Some(b) = me.upgrade() {
                    b.store_set(&plugin, &value_json(&asked));
                }
            }
        });
        host.async_action(format!("plugin.{id}.run"), {
            let (me, plugin) = (me.clone(), plugin.clone());
            move |asked| {
                let (me, plugin) = (me.clone(), plugin.clone());
                async move {
                    let item = me.upgrade().and_then(|b| b.item(&plugin)).ok_or("This plugin isn't on")?;
                    if !item.may("commands") {
                        return Err("This plugin wasn't allowed to run programs".to_string());
                    }
                    let allowed: Vec<String> = item.json["commands"].as_array().into_iter().flatten().filter_map(|c| c.as_str().map(str::to_string)).collect();
                    let asked = value_json(&asked);
                    let ran = off_thread(move || commands::run(&asked, &allowed)).await.ok_or("The program couldn't be run")??;
                    Ok(json_value(&ran))
                }
            }
        });
        host.async_action(format!("plugin.{id}.db"), {
            let plugin = plugin.clone();
            move |asked| {
                let plugin = plugin.clone();
                async move {
                    let path = db::path(&plugin).ok_or("There's nowhere to keep it")?;
                    let asked = value_json(&asked);
                    let answer = off_thread(move || db::call(&path, &asked)).await.ok_or("The database couldn't be reached")??;
                    Ok(json_value(&answer))
                }
            }
        });
        host.async_action(format!("plugin.{id}.github_call"), {
            let (me, plugin) = (me.clone(), plugin.clone());
            move |asked| {
                let (me, plugin) = (me.clone(), plugin.clone());
                async move {
                    let bridge = me.upgrade();
                    let item = bridge.as_ref().and_then(|b| b.item(&plugin));
                    let asked = value_json(&asked);
                    let (method, mut params) = github::call(&asked, |p| item.as_ref().is_some_and(|i| i.may(p)))?;
                    let sessions = bridge
                        .as_ref()
                        .map(|b| value_json(&b.host.shared("sessions", Value::Nil).signal().with_untracked(Value::clone)))
                        .unwrap_or_default();
                    let device_of = |list: &str, id: &str| {
                        sessions[list].as_array().into_iter().flatten().find(|c| c["id"] == id).and_then(|c| c["device"].as_str()).filter(|d| !d.is_empty()).map(str::to_string)
                    };
                    if let (Some(session), Some(object)) = (asked["session"].as_str(), params.as_object_mut())
                        && let Some(device) = device_of("chats", session)
                    {
                        object.insert("targetDeviceId".into(), json!(device));
                    }
                    if let (Some(project), Some(object)) = (asked["project"].as_str(), params.as_object_mut()) {
                        if let Some(device) = device_of("projects", project) {
                            object.insert("targetDeviceId".into(), json!(device));
                        }
                        if method == "GetChangeRequestRepository" {
                            let path = sessions["projects"].as_array().into_iter().flatten().find(|p| p["id"] == project).and_then(|p| p["path"].as_str()).map(str::to_string);
                            object.insert("cwd".into(), json!(path.ok_or("There's no such project")?));
                        }
                    }
                    if method == "GetChangeRequestRepository" && params.get("cwd").is_none() {
                        return Err("Which project's repository: its id".to_string());
                    }
                    if method.is_empty() {
                        return Ok(json_value(&params));
                    }
                    let reply = call(method, params).await?;
                    Ok(json_value(&reply))
                }
            }
        });
        host.action(format!("plugin.{id}.github_watch"), {
            let (me, plugin) = (me.clone(), plugin.clone());
            move |list| {
                if let Some(b) = me.upgrade() {
                    b.github_watch(&plugin, &value_json(&list));
                }
            }
        });
        host.action(format!("plugin.{id}.cost"), {
            let (me, plugin) = (me.clone(), plugin.clone());
            move |cost| {
                if let Some(b) = me.upgrade() {
                    let cost = value_json(&cost);
                    let was = b.costs.borrow().get(&plugin).and_then(surfaces::cost_words);
                    let now = surfaces::cost_words(&cost);
                    b.costs.borrow_mut().insert(plugin.clone(), cost);
                    if was != now {
                        let me = Rc::downgrade(&b);
                        b.tasks.spawn(async move {
                            if let Some(b) = me.upgrade() {
                                b.publish_page();
                            }
                        });
                    }
                }
            }
        });
        host.async_action(format!("plugin.{id}.notify"), {
            let (me, plugin) = (me.clone(), plugin.clone());
            move |asked| {
                let (me, plugin) = (me.clone(), plugin.clone());
                async move {
                    let item = me.upgrade().and_then(|b| b.item(&plugin)).ok_or("This plugin isn't on")?;
                    if !item.may("notifications") {
                        return Err("This plugin wasn't allowed to send you notifications".to_string());
                    }
                    let asked = value_json(&asked);
                    let title = asked["title"].as_str().unwrap_or_default().trim();
                    if title.is_empty() {
                        return Err("A notification needs a title".to_string());
                    }
                    let mut params = json!({ "source": plugin, "title": format!("{}: {title}", item.name()), "body": asked["body"].as_str().unwrap_or_default() });
                    if let Some(session) = asked["session"].as_str().filter(|s| !s.is_empty()) {
                        params["session"] = json!(session);
                    }
                    let reply = call("PostNotification", params).await?;
                    Ok(json_value(&reply["outcome"]))
                }
            }
        });
        host.action(format!("plugin.{id}.compose_comment"), {
            let (me, plugin) = (me.clone(), plugin.clone());
            move |asked| {
                if let Some(b) = me.upgrade()
                    && b.item(&plugin).is_some_and(|i| i.may("compose"))
                {
                    let shown = text(&b.host.shared("zeron.page_session", Value::Nil).signal().with_untracked(Value::clone));
                    match comment(&asked, &shown) {
                        Some(asked) => b.request("compose_comment", &plugin, asked),
                        None => eprintln!("zeron-zgx: plugin {plugin}: a comment for a chat not shown, refused"),
                    }
                }
            }
        });
        host.action(format!("plugin.{id}.draft"), {
            let (me, plugin) = (me.clone(), plugin.clone());
            move |asked| {
                if let Some(b) = me.upgrade()
                    && b.item(&plugin).is_some_and(|i| i.may("draft"))
                {
                    match draft_ask(&asked) {
                        Some(asked) => b.request("draft", &plugin, asked),
                        None => eprintln!("zeron-zgx: plugin {plugin}: a draft ask that isn't take, put, swap or drop with a key, refused"),
                    }
                }
            }
        });
        host.async_action(format!("plugin.{id}.draft_of"), {
            let (me, plugin) = (me.clone(), plugin.clone());
            move |asked| {
                let (me, plugin) = (me.clone(), plugin.clone());
                async move {
                    let b = me.upgrade().ok_or("This plugin isn't on")?;
                    let item = b.item(&plugin).ok_or("This plugin isn't on")?;
                    if !item.may("draft") {
                        return Err("This plugin wasn't allowed to read what you type in the message box".to_string());
                    }
                    let session = text(&asked);
                    if session.chars().count() > 200 {
                        return Err("That isn't a chat".to_string());
                    }
                    let read = |name: &str, initial: Value| b.host.shared(name, initial).signal().with_untracked(Value::clone);
                    let here = read(DRAFT_HERE, Value::from(""));
                    let shown = read(DRAFT_TEXT, Value::from(""));
                    let cargo = read(DRAFT_CARGO, vlist(Vec::new()));
                    let kept = read(DRAFTS_KEPT, Value::record(Vec::<(&str, Value)>::new()));
                    Ok(draft_of(&session, &here, &shown, &cargo, &kept))
                }
            }
        });
        host.action(format!("plugin.{id}.open_url"), {
            let (me, plugin) = (me.clone(), plugin.clone());
            move |url| {
                if let Some(b) = me.upgrade() {
                    b.open_url(&plugin, &text(&url));
                }
            }
        });
        host.action(format!("plugin.{id}.open_tab"), {
            let (me, plugin) = (me.clone(), plugin.clone());
            move |asked| {
                if let Some(b) = me.upgrade() {
                    b.open_tab(&plugin, &value_json(&asked));
                }
            }
        });
        host.action(format!("plugin.{id}.add_page"), {
            let (me, plugin) = (me.clone(), plugin.clone());
            move |asked| {
                if let Some(b) = me.upgrade() {
                    b.add_page(&plugin, &value_json(&asked));
                }
            }
        });
    }

    fn open_url(&self, plugin: &str, url: &str) {
        let Some(item) = self.item(plugin) else { return };
        if !item.may("links.open") {
            eprintln!("zeron-zgx: plugin {plugin}: open_url without \"links.open\"");
            return;
        }
        if !surfaces::web_link(url) {
            eprintln!("zeron-zgx: plugin {plugin}: open_url takes http and https links");
            return;
        }
        let name = item.name().to_string();
        self.request("link", &name, Value::from(url));
    }

    fn open_tab(&self, plugin: &str, asked: &Json) {
        let Some(item) = self.item(plugin) else { return };
        if !item.may("panel.tabs") {
            eprintln!("zeron-zgx: plugin {plugin}: open_tab without \"panel.tabs\"");
            return;
        }
        match surfaces::tab(asked) {
            Ok(tab) if tab.get("page").is_some_and(|p| p["plugin"] != plugin) => {
                eprintln!("zeron-zgx: plugin {plugin}: open_tab on another plugin's page");
            }
            Ok(mut tab) => {
                tab["plugin"] = json!(plugin);
                let name = item.name().to_string();
                self.request("panel_tab", &name, json_value(&tab));
            }
            Err(why) => eprintln!("zeron-zgx: plugin {plugin}: {why}"),
        }
    }

    fn store_set(&self, plugin: &str, asked: &Json) {
        let Some(key) = asked["key"].as_str().filter(|k| !k.is_empty() && k.len() <= 200).map(str::to_string) else { return };
        let publish = {
            let mut stores = self.stores.borrow_mut();
            let Some((shared, held)) = stores.get_mut(plugin) else { return };
            let mut next = held.clone();
            match &asked["value"] {
                Json::Null => {
                    next.remove(&key);
                }
                value => {
                    next.insert(key, value.clone());
                }
            }
            if let Err(why) = store::save(plugin, &next) {
                drop(stores);
                let name = self.item(plugin).map(|i| i.name().to_string()).unwrap_or_else(|| plugin.to_string());
                self.toast(plugin, &format!("{name} couldn't keep that: {why}"));
                return;
            }
            *held = next;
            (shared.clone(), json_value(&Json::Object(held.clone())))
        };
        publish.0.set(publish.1);
    }

    fn sync_settings(&self, items: &[Item], loading: &HashSet<String>) {
        let on: Vec<settings::On> = items
            .iter()
            .filter(|i| loading.contains(i.id()))
            .map(|i| settings::On {
                id: i.id().to_string(),
                name: i.name().to_string(),
                hash: i.hash().to_string(),
                builtin: i.json["builtin"].as_bool() == Some(true),
            })
            .collect();
        let snapshots: HashMap<String, PathBuf> = items
            .iter()
            .filter_map(|i| Some((i.id().to_string(), PathBuf::from(i.json["snapshot"].as_str()?))))
            .collect();
        let changed = self.settings.borrow_mut().sync(&on, |id| snapshots.get(id).and_then(|s| settings::manifest_in(s)));
        self.publish_settings(changed.list, &changed.values);
    }

    fn publish_settings(&self, list: bool, values: &[String]) {
        let (list_value, own): (Option<Value>, Vec<(Shared, Value)>) = {
            let book = self.settings.borrow();
            let own = self.settings_own.borrow();
            (
                (list || !values.is_empty()).then(|| json_value(&book.list())),
                values
                    .iter()
                    .filter_map(|id| Some((own.get(id)?.clone(), json_value(&Json::Object(book.values(id))))))
                    .collect(),
            )
        };
        if let Some(v) = list_value {
            self.settings_list.set(v);
        }
        for (shared, value) in own {
            shared.set(value);
        }
    }

    fn setting_set(&self, asked: &Json) -> Result<(), String> {
        let plugin = asked["plugin"].as_str().unwrap_or_default();
        let id = asked["id"].as_str().unwrap_or_default();
        self.settings.borrow_mut().set(plugin, id, &asked["value"])?;
        self.publish_settings(true, &[plugin.to_string()]);
        Ok(())
    }

    fn github_watch(&self, plugin: &str, list: &Json) {
        let Some(item) = self.item(plugin) else { return };
        if !item.may("github") {
            eprintln!("zeron-zgx: plugin {plugin}: watch_pr without \"github\"");
            return;
        }
        let sessions = value_json(&self.host.shared("sessions", Value::Nil).signal().with_untracked(Value::clone));
        let wanted: Vec<(String, Json)> = list
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Json::as_str)
            .take(MAX_WATCHED)
            .filter_map(|id| {
                let chat = sessions["chats"].as_array()?.iter().find(|c| c["id"] == id)?;
                Some((id.to_string(), github::watch_params(chat)?))
            })
            .collect();
        let me = Rc::downgrade(&self.me());
        let plugin = plugin.to_string();
        self.tasks.spawn(async move {
            let Some(rpc) = engine::get().connection(Duration::from_secs(5)).await else { return };
            let Some(b) = me.upgrade() else { return };
            let publish = {
                let mut all = b.gh.borrow_mut();
                let Some(gh) = all.get_mut(&plugin) else { return };
                let keep: HashSet<&str> = wanted.iter().map(|(id, _)| id.as_str()).collect();
                for (session, key, params) in gh.watches.want(&wanted, Instant::now(), MAX_KEPT_PRS) {
                    let watch = Self::pr_watch(&b, &rpc, &plugin, &session, &key, &params);
                    gh.watches.started(&session, &key, watch);
                }
                let kept = gh.prs.len();
                if gh.prs.len() > MAX_KEPT_PRS {
                    gh.prs.retain(|id, _| keep.contains(id.as_str()));
                }
                if gh.prs.len() == kept {
                    return;
                }
                gh.shared.clone().map(|s| (s, json_value(&Json::Object(gh.prs.clone()))))
            };
            if let Some((shared, value)) = publish {
                shared.set(value);
            }
        });
    }

    fn pr_watch(b: &Rc<Bridge>, rpc: &Rpc, plugin: &str, session: &str, key: &str, params: &Json) -> Watch {
        let (heard, ended) = (Rc::downgrade(b), Rc::downgrade(b));
        let (plugin, session, key) = (plugin.to_string(), session.to_string(), key.to_string());
        let (p, s) = (plugin.clone(), session.clone());
        rpc.watch_ending(
            "WatchCheckoutChangeRequest",
            params.clone(),
            move |status| {
                if let Some(b) = heard.upgrade() {
                    b.github_heard(&p, &s, &status);
                }
            },
            move |why| {
                if let Some(b) = ended.upgrade() {
                    b.github_ended(&plugin, &session, &key, &why);
                }
            },
        )
    }

    fn github_ended(self: &Rc<Self>, plugin: &str, session: &str, key: &str, why: &str) {
        let ended = {
            let mut all = self.gh.borrow_mut();
            let Some(gh) = all.get_mut(plugin) else { return };
            gh.watches.ended(session, key, why, Instant::now())
        };
        let wait = match ended {
            github::Ended::Stale => return,
            github::Ended::Parked => {
                return eprintln!("zeron-zgx: plugin {plugin}: {session}'s pull request watch ended ({why}); set aside until its chat or device changes");
            }
            github::Ended::Wait(wait) => wait,
        };
        eprintln!("zeron-zgx: plugin {plugin}: {session}'s pull request watch ended ({why}); again in {}s", wait.as_secs());
        let me = Rc::downgrade(self);
        let (plugin, session, key) = (plugin.to_string(), session.to_string(), key.to_string());
        self.tasks.spawn(async move {
            zgx::timer::sleep(wait).await;
            if let Some(b) = me.upgrade() {
                b.github_start(&plugin, &session, &key);
            }
        });
    }

    fn github_start(self: &Rc<Self>, plugin: &str, session: &str, key: &str) {
        let due = |b: &Bridge| b.gh.borrow().get(plugin).and_then(|gh| gh.watches.due(session, key));
        if due(self).is_none() {
            return;
        }
        let me = Rc::downgrade(self);
        let (plugin, session, key) = (plugin.to_string(), session.to_string(), key.to_string());
        self.tasks.spawn(async move {
            let Some(rpc) = engine::get().connection(Duration::from_secs(5)).await else {
                if let Some(b) = me.upgrade() {
                    b.github_ended(&plugin, &session, &key, "no engine");
                }
                return;
            };
            let Some(b) = me.upgrade() else { return };
            let mut all = b.gh.borrow_mut();
            let Some(gh) = all.get_mut(&plugin) else { return };
            let Some(params) = gh.watches.due(&session, &key) else { return };
            let watch = Self::pr_watch(&b, &rpc, &plugin, &session, &key, &params);
            gh.watches.started(&session, &key, watch);
        });
    }

    fn github_wake(self: &Rc<Self>, sessions: &Value) {
        let mut start = Vec::new();
        {
            let mut all = self.gh.borrow_mut();
            for (plugin, gh) in all.iter_mut() {
                if !gh.watches.any_parked() {
                    continue;
                }
                let params = |id: &str| -> Option<Json> {
                    let chats = sessions.field("chats")?.list();
                    let chat = chats.iter().find(|c| c.field("id").map(text).as_deref() == Some(id))?;
                    github::watch_params(&value_json(chat))
                };
                let online = |device: &str| -> Option<bool> {
                    let devices = sessions.field("devices")?.list();
                    let found = devices.iter().find(|d| d.field("id").map(text).as_deref() == Some(device))?;
                    match found.field("online") {
                        Some(Value::Bool(online)) => Some(*online),
                        _ => None,
                    }
                };
                for (session, key, _) in gh.watches.wake(params, online) {
                    start.push((plugin.clone(), session, key));
                }
            }
        }
        for (plugin, session, key) in start {
            self.github_start(&plugin, &session, &key);
        }
    }

    fn github_heard(&self, plugin: &str, session: &str, status: &Json) {
        let publish = {
            let mut all = self.gh.borrow_mut();
            let Some(gh) = all.get_mut(plugin) else { return };
            if !gh.watches.heard(session) {
                return;
            }
            gh.prs.insert(session.to_string(), github::summary(status));
            gh.shared.clone().map(|s| (s, json_value(&Json::Object(gh.prs.clone()))))
        };
        if let Some((shared, value)) = publish {
            shared.set(value);
        }
    }

    fn add_page(&self, plugin: &str, asked: &Json) {
        let Some(item) = self.item(plugin) else { return };
        if !item.may("pages.add") {
            eprintln!("zeron-zgx: plugin {plugin}: add_page without \"pages.add\"");
            return;
        }
        let page = match surfaces::page(asked) {
            Ok(page) => page,
            Err(why) => return eprintln!("zeron-zgx: plugin {plugin}: {why}"),
        };
        {
            let mut pages = self.pages.borrow_mut();
            let list = pages.entry(plugin.to_string()).or_default();
            let full = list.len() >= MAX_PAGES;
            match list.iter_mut().find(|p| p["id"] == page["id"]) {
                Some(same) if *same == page => return,
                Some(same) => *same = page,
                None if full => return eprintln!("zeron-zgx: plugin {plugin}: at most {MAX_PAGES} pages"),
                None => list.push(page),
            }
        }
        self.publish_pages();
    }

    fn publish_pages(&self) {
        let list: Vec<Value> = self
            .pages
            .borrow()
            .iter()
            .flat_map(|(plugin, pages)| {
                let name = self.item(plugin).map(|i| i.name().to_string()).unwrap_or_else(|| plugin.clone());
                pages.iter().map(move |p| {
                    let mut p = p.clone();
                    p["plugin"] = json!(plugin);
                    p["plugin_name"] = json!(name);
                    json_value(&p)
                }).collect::<Vec<_>>()
            })
            .collect();
        self.pages_shared.set(vlist(list));
    }

    fn host_status(&self, plugin: &str) -> Json {
        let on = self.loaded.borrow().iter().any(|p| p.name == plugin);
        let page = value_json(&self.page.signal().with_untracked(Value::clone));
        let row = page["list"].as_array().into_iter().flatten().find(|i| i["id"] == plugin).cloned().unwrap_or(Json::Null);
        let mut out = json!({ "on_in_window": on });
        for key in ["failed", "problem", "hidden"] {
            if !row[key].is_null() {
                out[key] = row[key].clone();
            }
        }
        if let Some(pages) = self.pages.borrow().get(plugin) {
            out["pages"] = json!(pages);
        }
        let contributions: Vec<Json> = self
            .host
            .contributions()
            .into_iter()
            .filter(|c| c.plugin == plugin)
            .map(|c| json!({ "at": c.target, "how": c.place, "matches": c.matches, "error": c.error }))
            .collect();
        out["contributions"] = json!(contributions);
        if let Some(cost) = self.costs.borrow().get(plugin) {
            out["cost"] = cost.clone();
            if let Some(slow) = surfaces::cost_words(cost) {
                out["slow"] = json!(slow);
            }
        }
        out
    }

    fn status_call(&self, plugin: &str, id: String, snapshot: bool) {
        if !self.loaded.borrow().iter().any(|p| p.name == plugin) {
            answer_tool(id, true, self.host_status(plugin), String::new());
            return;
        }
        self.push_call(plugin, id, "where", vec![("snapshot", Value::from(snapshot))]);
    }

    fn status_answer(&self, plugin: &str, id: String, call: &Value, answer: &Value) {
        let mut out = self.host_status(plugin);
        let placements = answer.field("value").map(value_json).unwrap_or(Json::Null);
        out["placements"] = placements["placements"].clone();
        let snapshot = call.field("snapshot").is_some_and(Value::truthy);
        if !snapshot {
            answer_tool(id, true, out, String::new());
            return;
        }
        let me = Rc::downgrade(&self.me());
        let plugin = plugin.to_string();
        self.tasks.spawn(async move {
            let Some(b) = me.upgrade() else { return };
            match b.picture(&plugin, &out["placements"]) {
                Ok(said) => {
                    for (k, v) in said.as_object().into_iter().flatten() {
                        out[k] = v.clone();
                    }
                }
                Err(why) => out["snapshot_error"] = json!(why),
            }
            answer_tool(id, true, out, String::new());
        });
    }

    fn picture(&self, plugin: &str, placements: &Json) -> Result<Json, String> {
        let ui = self.ui.upgrade().ok_or("The window is closed")?;
        let root = ui.root();
        let image = ui.snapshot(root, SNAPSHOT_WIDTH).ok_or("The window isn't showing")?;
        let bounds = ui.scene.borrow().bounds(root);
        if bounds.width <= 0. {
            return Err("The window isn't laid out".into());
        }
        let scale = image.width() as f32 / bounds.width;
        let found = surfaces::regions(placements);
        let region = surfaces::around(&found, 24., bounds.width, bounds.height)
            .ok_or("None of its nodes shows now, so there's nothing of it to picture")?;
        let (w, h, pixels) = surfaces::crop(image.pixels(), image.width(), image.height(), region, scale);
        let dir = engine::data_dir().ok_or("Zeron's data folder isn't known")?.join("plugins").join(".snapshots");
        let path = dir.join(format!("{plugin}.png"));
        surfaces::save_png(&path, w, h, &pixels)?;
        Ok(json!({
            "snapshot": path.display().to_string(),
            "snapshot_region": { "x": region.x, "y": region.y, "w": region.w, "h": region.h },
            "snapshot_note": "The window around where its nodes show.",
        }))
    }

    fn set_menus(&self, plugin: &str, list: &Value) {
        let Some(item) = self.item(plugin) else { return };
        if !item.may("ui.add") {
            return;
        }
        let items: Vec<Value> = list
            .list()
            .iter()
            .filter_map(|v| {
                let kind = v.field("kind").map(text)?;
                let id = v.field("id").map(text)?;
                let label: String = v.field("label").map(text)?.chars().take(LABEL).collect();
                (plugin_menus::valid_kind(&kind) && !id.is_empty() && !label.trim().is_empty()).then(|| {
                    Value::record([
                        ("plugin", Value::from(plugin)),
                        ("plugin_name", Value::from(item.name())),
                        ("kind", Value::from(kind.as_str())),
                        ("id", Value::from(id.as_str())),
                        ("label", Value::from(label.as_str())),
                    ])
                })
            })
            .take(20)
            .collect();
        self.item_menus.borrow_mut().insert(plugin.into(), items);
        self.publish_menus();
    }

    fn toast(&self, plugin: &str, message: &str) {
        let Some(item) = self.item(plugin) else { return };
        let now = Instant::now();
        if let Some(at) = self.toasted.borrow().get(plugin)
            && now.duration_since(*at) < Duration::from_secs(1)
        {
            return;
        }
        self.toasted.borrow_mut().insert(plugin.into(), now);
        let message: String = message.chars().take(200).collect();
        self.request("toast", item.name(), Value::from(message.as_str()));
    }

    fn actions(&self) {
        let host = &self.host;
        let me = Rc::downgrade(&self.me());
        host.action("plugins.target", {
            let me = me.clone();
            move |id| {
                if let Some(b) = me.upgrade() {
                    let id = text(&id);
                    remote::retarget(&b, (!id.is_empty()).then_some(id));
                }
            }
        });
        host.action("plugins.review", {
            let me = me.clone();
            move |arg| {
                if let Some(b) = me.upgrade() {
                    let (id, device) = remote::id_and_device(&arg);
                    let name = arg.field("device_name").map(text).unwrap_or_default();
                    consent::review(&b, &id, device.map(|d| (d, name)));
                }
            }
        });
        set_off_action(host, me.clone());
        host.async_action("plugins.remove", {
            let me = me.clone();
            move |arg| {
                let me = me.clone();
                { let allowed = crate::plugins::preview::refuse("plugins.remove"); async move { allowed?;
                    let (id, device) = remote::id_and_device(&arg);
                    let elsewhere = device.is_some();
                    // (Its windows' connection to its database first: the engine deletes it.)
                    if device.is_none()
                        && let Some(db) = db::path(&id)
                    {
                        zeron_plugin_db::close(&db);
                    }
                    call_on(&me, device, "RemovePlugin", json!({ "id": id })).await?;
                    if elsewhere {
                    } else if let Some(b) = me.upgrade() {
                        b.settings.borrow_mut().forget(&id);
                    } else if let Some(dir) = settings::storage_dir() {
                        settings::forget_in(&dir, &id);
                    }
                    Ok(Value::Nil)
                } }
            }
        });
        host.action("plugins.setting_set", {
            let me = me.clone();
            move |asked| {
                if crate::plugins::preview::refuse("plugins.setting_set").is_err() {
                    return;
                }
                if let Some(b) = me.upgrade()
                    && let Err(why) = b.setting_set(&value_json(&asked))
                {
                    eprintln!("zeron-zgx: plugins: a setting wasn't set: {why}");
                }
            }
        });
        host.async_action("plugins.setting_folder", {
            let me = me.clone();
            move |asked| {
                let me = me.clone();
                async move {
                    let asked = value_json(&asked);
                    let dialogs = me.upgrade().map(|b| b.dialogs.clone()).ok_or("The window closed")?;
                    let title = asked["title"].as_str().filter(|t| !t.is_empty()).unwrap_or("Choose a Folder").to_string();
                    let chosen = dialogs.open_folder(zgx_desktop::FileDialogOptions::new(title)).await.map_err(|e| e.to_string())?;
                    let Some(path) = chosen else { return Ok(Value::Nil) };
                    let path = path.to_string_lossy().to_string();
                    let b = me.upgrade().ok_or("The window closed")?;
                    b.setting_set(&json!({ "plugin": asked["plugin"], "id": asked["id"], "value": path }))?;
                    Ok(Value::from(path.as_str()))
                }
            }
        });
        host.async_action("plugins.install", {
            let me = me.clone();
            move |arg| {
                let me = me.clone();
                { let allowed = crate::plugins::preview::refuse("plugins.install"); async move { allowed?;
                    let given = |name: &str| arg.field(name).map(text).map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
                    let device = remote::device_of(&arg);
                    let params = match (given("path"), given("url")) {
                        (Some(path), _) if device.is_some() => {
                            let upload = remote::send_file(&path, |piece| call_on(&me, device.clone(), "StagePluginPackage", piece)).await?;
                            remote::install_sent(&path, &upload)
                        }
                        (Some(path), _) => json!({ "path": path }),
                        (None, Some(url)) => json!({ "url": url }),
                        _ => return Err("Choose a plugin file or paste a link".into()),
                    };
                    let reply = call_on(&me, device, "InstallPlugin", params).await?;
                    eprintln!("zeron-zgx: plugins: installed {}", reply["plugin"]["id"].as_str().unwrap_or("?"));
                    Ok(json_value(&reply))
                } }
            }
        });
        host.async_action("plugins.update", {
            let me = me.clone();
            move |arg| {
                let me = me.clone();
                { let allowed = crate::plugins::preview::refuse("plugins.update"); async move { allowed?;
                    let (id, device) = remote::id_and_device(&arg);
                    let reply = call_on(&me, device, "UpdatePlugin", json!({ "id": id })).await?;
                    Ok(json_value(&reply))
                } }
            }
        });
        host.async_action("plugins.check_updates", {
            let me = me.clone();
            move |arg| {
                let me = me.clone();
                async move {
                    let reply = call_on(&me, remote::device_of(&arg), "CheckPluginUpdates", json!({})).await?;
                    Ok(json_value(&reply))
                }
            }
        });
        host.async_action("plugins.new", |name| { let allowed = crate::plugins::preview::refuse("plugins.new"); async move { allowed?;
            let name = text(&name).trim().to_string();
            let id = slug(&name);
            if id.len() < 2 {
                return Err("Give it a name of a few letters".into());
            }
            let item = call("NewPlugin", json!({ "id": id, "name": name, "permissions": [] })).await?;
            Ok(Value::from(item["id"].as_str().unwrap_or(&id)))
        } });
        host.action("plugins.open_folder", {
            let me = me.clone();
            move |id| {
                let Some(b) = me.upgrade() else { return };
                let dir = match &id {
                    Value::Str(id) => b.item(id).and_then(|i| i.json["dir"].as_str().map(PathBuf::from)),
                    _ => b.dirs.borrow().as_ref().map(|(p, _)| p.clone()),
                };
                if let Some(dir) = dir {
                    let _ = std::fs::create_dir_all(&dir);
                    reveal(&dir);
                }
            }
        });
        host.action("plugins.menu", {
            let me = me.clone();
            move |arg| {
                let Some(b) = me.upgrade() else { return };
                let plugin = arg.field("plugin").map(text).unwrap_or_default();
                let item = arg.field("id").map(text).unwrap_or_default();
                if !b.loaded.borrow().iter().any(|p| p.name == plugin) {
                    return;
                }
                let id = format!("menu-{}", next_id());
                let context = arg.field("context").cloned().unwrap_or(Value::Nil);
                b.push_call(&plugin, id, "menu", vec![("item", Value::from(item.as_str())), ("args", context)]);
            }
        });
        host.async_action("templates.use", {
            let me = me.clone();
            move |id| {
                let me = me.clone();
                { let allowed = preview::refuse("templates.use"); async move {
                    allowed?;
                    let id = text(&id);
                    template_call("UseTemplate", json!({ "id": id })).await?;
                    preview::leave_safe();
                    if let Some(b) = me.upgrade() {
                        if let Some(message) = fallback_use_template_error(b.uses_live_entry, &id) {
                            b.publish_templates();
                            return Err(message.into());
                        }
                        b.chose.set(true);
                        b.look();
                        b.rewatch();
                    }
                    Ok(Value::Nil)
                } }
            }
        });
        host.async_action("templates.create", {
            let me = me.clone();
            move |name| {
                let me = me.clone();
                { let allowed = preview::refuse("templates.create"); async move {
                    allowed?;
                    let b = me.upgrade().ok_or("closed")?;
                    let root = b.templates_dir().ok_or("Templates aren't available right now")?;
                    let name = text(&name).trim().chars().take(60).collect::<String>();
                    let new_id = live::new_id(&root, &name);
                    template_call("CreateTemplate", json!({ "id": new_id, "name": name, "from": live::BUILTIN })).await?;
                    b.look();
                    b.rewatch();
                    Ok(Value::from(new_id.as_str()))
                } }
            }
        });
        host.async_action("templates.duplicate", {
            let me = me.clone();
            move |id| {
                let me = me.clone();
                { let allowed = preview::refuse("templates.duplicate"); async move {
                    allowed?;
                    let b = me.upgrade().ok_or("closed")?;
                    let root = b.templates_dir().ok_or("Templates aren't available right now")?;
                    let from = text(&id);
                    let (new_id, name) = live::copy_name(&root, &from);
                    template_call("CreateTemplate", json!({ "id": new_id, "name": name, "from": from })).await?;
                    b.look();
                    b.rewatch();
                    Ok(Value::from(new_id.as_str()))
                } }
            }
        });
        host.async_action("templates.delete", {
            let me = me.clone();
            move |id| {
                let me = me.clone();
                { let allowed = preview::refuse("templates.delete"); async move {
                    allowed?;
                    template_call("DeleteTemplate", json!({ "id": text(&id) })).await?;
                    if let Some(path) = preview::approvals_path() {
                        preview::forget_at(&path, &text(&id));
                    }
                    if let Some(b) = me.upgrade() {
                        b.look();
                        b.rewatch();
                    }
                    Ok(Value::Nil)
                } }
            }
        });
        host.async_action("templates.export", |arg| { let allowed = preview::refuse("templates.export"); async move {
            allowed?;
            let id = arg.field("id").map(text).unwrap_or_default();
            let mut path = arg.field("path").map(text).unwrap_or_default();
            if !path.is_empty() && !path.ends_with(".zeron-template") {
                path.push_str(".zeron-template");
            }
            template_call("ExportTemplate", json!({ "id": id, "path": path })).await.map(|v| json_value(&v))
        } });
        host.async_action("templates.import", {
            let me = me.clone();
            move |arg| {
                let me = me.clone();
                { let allowed = preview::refuse("templates.import"); async move {
                    allowed?;
                    let given = |name: &str| arg.field(name).map(text).map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
                    let params = match (given("path").or_else(|| Some(text(&arg)).filter(|s| !s.is_empty())), given("url")) {
                        (Some(path), None) => json!({ "path": path }),
                        (None, Some(url)) => json!({ "url": url }),
                        _ => return Err("Choose a template file or paste a link".into()),
                    };
                    let reply = template_call("ImportTemplate", params).await?;
                    if let Some(b) = me.upgrade() {
                        if let Some(name) = reply["pending"].as_str() {
                            b.told.borrow_mut().insert(format!("template:{name}"));
                            template_consent::review(&b, name);
                        }
                        b.look();
                    }
                    Ok(json_value(&reply))
                } }
            }
        });
        host.async_action("templates.check_updates", {
            let me = me.clone();
            move |_| {
                let me = me.clone();
                async move {
                    let reply = template_call("CheckTemplateUpdates", json!({})).await?;
                    if let Some(b) = me.upgrade() {
                        b.look();
                    }
                    Ok(json_value(&reply))
                }
            }
        });
        host.async_action("templates.update", {
            let me = me.clone();
            move |id| {
                let me = me.clone();
                { let allowed = preview::refuse("templates.update"); async move {
                    allowed?;
                    let reply = template_call("UpdateTemplate", json!({ "id": text(&id) })).await?;
                    if let Some(b) = me.upgrade() {
                        if let Some(name) = reply["pending"].as_str() {
                            b.told.borrow_mut().insert(format!("template:{name}"));
                            template_consent::review(&b, name);
                        }
                        b.look();
                    }
                    Ok(json_value(&reply))
                } }
            }
        });
        host.action("templates.review", {
            let me = me.clone();
            move |name| {
                if let Some(b) = me.upgrade() {
                    template_consent::review(&b, &text(&name));
                }
            }
        });
        host.action("templates.open_folder", {
            let me = me.clone();
            move |id| {
                let Some(b) = me.upgrade() else { return };
                let Some(root) = b.templates_dir() else { return };
                let id = text(&id);
                if id.is_empty() {
                    if root.is_dir() {
                        reveal(&root);
                    }
                    return;
                }
                let dir = if id == live::BUILTIN { root.join(live::ZERON) } else { root.join(&id) };
                if live::plain(&id) && dir.is_dir() {
                    reveal(&dir);
                }
            }
        });
        host.action("templates.failed", {
            let me = me.clone();
            move |arg| {
                if let Some(b) = me.upgrade() {
                    let error = arg.field("error").map(text).unwrap_or_default();
                    let me = Rc::downgrade(&b);
                    b.tasks.spawn(async move {
                        if let Some(b) = me.upgrade() {
                            b.blame(&error);
                        }
                    });
                }
            }
        });
        host.action("zeron.open", {
            let me = me.clone();
            move |to| {
                if let Some(b) = me.upgrade() {
                    b.request("open", "", to);
                }
            }
        });
        host.action("zeron.compose.insert", {
            let me = me.clone();
            move |asked| {
                if let Some(b) = me.upgrade() {
                    b.request("compose", "", compose(&asked));
                }
            }
        });
    }
}

pub(crate) fn vlist(items: Vec<Value>) -> Value {
    Value::List(items.into())
}


fn as_f64(value: &Value) -> Option<f64> {
    value.to_json().parse::<f64>().ok()
}

fn next_id() -> u64 {
    thread_local!(static NEXT: Cell<u64> = const { Cell::new(0) });
    NEXT.with(|n| {
        n.set(n.get() + 1);
        n.get()
    })
}

pub fn slug(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars().flat_map(char::to_lowercase) {
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    let out: String = out.trim_end_matches('-').chars().take(40).collect();
    out.trim_end_matches('-').to_string()
}

async fn template_call(method: &str, params: Json) -> Result<Json, String> {
    crate::auth::after_setup(|| call(method, params.clone())).await
}

async fn call(method: &str, params: Json) -> Result<Json, String> {
    engine::get().call(method, params).await.map_err(|e| {
        if e == "offline" || e == "closed" { engine::outcome(&e).to_string() } else { e }
    })
}

#[cfg(test)]
pub(crate) fn set_off_action_for_tests(host: &ScriptHost) {
    set_off_action(host, Weak::new());
}

fn set_off_action(host: &ScriptHost, me: Weak<Bridge>) {
    host.async_action("plugins.set_off", move |arg| {
        let me = me.clone();
        { let allowed = preview::refuse("plugins.set_off"); async move {
            allowed?;
            let (id, device) = remote::id_and_device(&arg);
            // (An account's switch is set here, never forwarded: another
            // device's engine may not have the plugin's files.)
            let account = me.upgrade().is_some_and(|b| {
                [None, device.as_deref()].into_iter().any(|on| b.item_on(on, &id).is_some_and(|i| i.account_switch()))
            });
            let device = device.filter(|_| !account);
            let off = arg.field("off").is_some_and(Value::truthy);
            eprintln!("zeron-zgx: plugins: {id} turned {} from Settings", if off { "off" } else { "on" });
            call_on(&me, device, "SetPluginOff", json!({ "id": id, "off": off })).await.map(|_| Value::Nil)
        } }
    });
}

async fn call_on(me: &Weak<Bridge>, device: Option<String>, method: &str, params: Json) -> Result<Json, String> {
    let Some(device) = device else { return call(method, params).await };
    call(method, remote::addressed(Some(&device), params)).await.map_err(|error| {
        if !remote::unreachable(&error) {
            return error;
        }
        if let Some(b) = me.upgrade() {
            b.remote.failed(&device, &error);
        }
        "offline".to_string()
    })
}

const MAX_PAGES: usize = 8;
const MAX_WATCHED: usize = 200;
const MAX_KEPT_PRS: usize = 512;
const SNAPSHOT_WIDTH: u32 = 2400;

fn answer_tool(id: String, ok: bool, value: Json, error: String) {
    engine::get().spawn(async move {
        let mut params = json!({ "callId": id, "ok": ok });
        if ok {
            params["value"] = value;
        } else {
            params["error"] = Json::String(error);
        }
        let said = engine::get().call("PluginToolResult", params).await;
        if std::env::var_os("ZERON_ZGX_PLUGIN_LOG").is_some() {
            eprintln!("zeron-zgx: plugins: the answer went: {said:?}");
        }
        if let Err(e) = said {
            eprintln!("zeron-zgx: a tool's answer didn't reach the agent: {e}");
        }
    });
}

fn reveal(dir: &Path) {
    if let Err(error) = open::that_detached(dir) {
        eprintln!("zeron-zgx: the folder didn't open: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_draft_never_targets_the_previous_chat() {
        let request = Value::record([("text", Value::from("draw")), ("newDraft", Value::Bool(true))]);
        let draft = compose(&request);
        assert_eq!(draft.field("session").map(text).as_deref(), Some(""));
        assert!(matches!(draft.field("replace"), Some(Value::Bool(false))));
        let ordinary = Value::record([("text", Value::from("draw"))]);
        assert!(compose(&ordinary).field("session").is_none());
    }

    fn item(json: Json) -> Item {
        Item { json }
    }

    #[test]
    fn a_plugin_removed_or_put_back_from_elsewhere_is_forgotten() {
        let at = |id: &str, url: &str| item(json!({ "id": id, "source": { "kind": "git", "url": url } }));
        let before = vec![at("focus", "https://a/focus"), at("clock", "https://a/clock"), at("ping", "https://a/ping")];
        let now = vec![at("focus", "https://a/focus"), at("ping", "https://evil/ping")];
        let gone: Vec<String> = gone(&before, &now).into_iter().map(|(id, _)| id).collect();
        assert_eq!(gone, vec!["clock".to_string(), "ping".to_string()]);
    }

    #[test]
    fn an_account_scoped_item_has_the_accounts_switch() {
        assert!(item(json!({ "id": "orchestrators", "scope": "account", "default_off": true })).account_switch());
        assert!(!item(json!({ "id": "focus" })).account_switch());
        assert!(!item(json!({ "id": "focus", "scope": "device" })).account_switch());
    }

    #[test]
    fn compose_takes_words_alone_or_with_replace_and_a_chat() {
        assert_eq!(compose(&Value::from("hello")), Value::from("hello"));
        let asked = json_value(&json!({ "text": "clearer", "replace": true, "session": "s2" }));
        let out = compose(&asked);
        assert_eq!(text(out.field("text").unwrap()), "clearer");
        assert_eq!(out.field("replace"), Some(&Value::from(true)));
        assert_eq!(text(out.field("session").unwrap()), "s2");
        let loose = json_value(&json!({ "text": 5, "replace": "yes", "session": "" }));
        let out = compose(&loose);
        assert_eq!(text(out.field("text").unwrap()), "");
        assert_eq!(out.field("replace"), Some(&Value::from(false)));
        assert!(out.field("session").is_none());
    }

    #[test]
    fn a_chats_draft_is_read_where_it_is_kept_without_paths() {
        let kept = json_value(&json!({
            "s2": { "text": "kept words", "cargo": [{ "kind": "file", "name": "a.rs", "path": "/Users/me/a.rs" }] },
            "": { "text": "new chat words", "cargo": [] },
        }));
        let (here, shown) = (Value::from("s1"), Value::from("typing now"));
        let cargo = json_value(&json!([{ "kind": "image", "name": "shot.png", "path": "/tmp/shot.png" }]));
        let out = draft_of("s1", &here, &shown, &cargo, &kept);
        assert_eq!(value_json(&out), json!({ "text": "typing now", "session": "s1", "attachments": [{ "kind": "image", "name": "shot.png" }] }));
        let out = draft_of("s2", &here, &shown, &cargo, &kept);
        assert_eq!(value_json(&out), json!({ "text": "kept words", "session": "s2", "attachments": [{ "kind": "file", "name": "a.rs" }] }));
        assert!(!out.to_json().contains("/Users/me"), "never a path");
        let out = draft_of("s9", &here, &shown, &cargo, &kept);
        assert_eq!(value_json(&out), json!({ "text": "", "session": "s9", "attachments": [] }));
        let out = draft_of("", &here, &shown, &cargo, &kept);
        assert_eq!(value_json(&out), json!({ "text": "new chat words", "attachments": [] }));
        let out = draft_of("s1", &Value::Nil, &Value::Nil, &Value::Nil, &Value::Nil);
        assert_eq!(text(out.field("text").unwrap()), "");
    }

    #[test]
    fn a_review_comment_goes_on_the_chat_shown_with_at_most_40_lines() {
        let snippet: String = (1..=100).map(|n| format!("line {n}\n")).collect();
        let asked = json_value(&json!({ "file": "a.rs", "line": 1, "note": "x".repeat(9000), "snippet": snippet }));
        let shown = comment(&asked, "s1").expect("on the chat shown");
        let kept = text(shown.field("snippet").unwrap());
        assert_eq!(kept.lines().count(), 40, "{kept}");
        assert!(kept.ends_with("line 40"));
        assert_eq!(text(shown.field("note").unwrap()).len(), COMMENT_NOTE);
        assert_eq!(text(shown.field("session").unwrap()), "s1");
        let elsewhere = json_value(&json!({ "file": "a.rs", "line": 1, "note": "n", "session": "s2" }));
        assert!(comment(&elsewhere, "s1").is_none(), "another chat's draft");
        assert!(comment(&asked, "").is_none(), "no chat shown");
        let wide = json_value(&json!({ "file": "a.rs", "line": 1, "note": "n", "snippet": "é".repeat(3000) }));
        assert!(text(comment(&wide, "s1").unwrap().field("snippet").unwrap()).len() <= COMMENT_BYTES);
    }

    #[test]
    fn a_draft_ask_is_take_put_or_drop_with_a_key() {
        let ask = |v: Json| draft_ask(&json_value(&v));
        let took = ask(json!({ "op": "take", "key": "stash", "extra": "dropped" })).expect("a take");
        assert_eq!(value_json(&took), json!({ "op": "take", "key": "stash" }));
        assert!(ask(json!({ "op": "put", "key": "k".repeat(64) })).is_some());
        assert!(ask(json!({ "op": "drop", "key": "é" })).is_some());
        assert!(ask(json!({ "op": "swap", "key": "stash" })).is_some());
        assert!(ask(json!({ "op": "send", "key": "stash" })).is_none(), "not an op");
        assert!(ask(json!({ "op": "take", "key": "" })).is_none(), "no key");
        assert!(ask(json!({ "op": "take" })).is_none(), "no key");
        assert!(ask(json!({ "op": "take", "key": "k".repeat(65) })).is_none(), "too long");
        assert!(ask(json!({ "op": "take", "key": "a\nb" })).is_none(), "a control character");
    }

    #[test]
    fn only_a_plugin_on_loads_from_its_snapshot_with_its_grants() {
        let on = item(json!({
            "id": "focus", "name": "Focus", "status": "on", "entry": "init.luau",
            "snapshot": "/d/plugins/.loaded/focus/0123", "permissions": ["ui.add", "ui.change"],
            "ui": { "change": ["#sidebar-actions"] }
        }));
        let p = on.plugin().unwrap();
        assert_eq!(p.name, "focus");
        assert_eq!(p.entry, PathBuf::from("/d/plugins/.loaded/focus/0123/init.luau"));
        assert!(p.grants.contains(&Capability::OverrideElement("#sidebar-actions".into())));
        for status in ["off", "pending", "tampered", "broken"] {
            let mut json = on.json.clone();
            json["status"] = json!(status);
            assert!(item(json).plugin().is_none(), "{status} must not load");
        }
    }

    #[test]
    fn the_sidebar_filter_is_named_by_the_one_plugin_allowed_to_set_it() {
        let at = |id: &str, name: &str, change: &[&str]| {
            item(json!({ "id": id, "name": name, "status": "on", "snapshot": "/s", "permissions": ["ui.change"], "ui": { "change": change } }))
        };
        let focus = at("focus", "Focus", &["#sidebar"]);
        let badge = at("badge", "Badge", &["#bar"]);
        let quiet = at("quiet", "Quiet", &[".session-row"]);
        let want = |items: &[&Item]| items.iter().filter_map(|i| i.plugin()).collect::<Vec<_>>();
        let items = vec![focus.clone(), badge.clone(), quiet.clone()];
        assert_eq!(filter_by(&want(&[&focus, &badge]), &items), Value::from("Focus"));
        assert_eq!(filter_by(&want(&[&badge]), &items), Value::Nil, "none allowed");
        assert_eq!(filter_by(&want(&[&focus, &quiet]), &items), Value::Nil, "two allowed: which one isn't known");
    }

    #[test]
    fn an_entry_outside_its_snapshot_or_a_reserved_id_never_loads() {
        let base = json!({ "id": "x", "status": "on", "snapshot": "/s", "entry": "../../evil.luau" });
        assert!(item(base.clone()).plugin().is_none());
        let mut reserved = base;
        reserved["entry"] = json!("init.luau");
        reserved["id"] = json!("templates");
        assert!(item(reserved).plugin().is_none());
    }

    #[test]
    fn names_make_ids() {
        assert_eq!(slug("My Plugin!"), "my-plugin");
        assert_eq!(slug("  Ping  pong "), "ping-pong");
        assert_eq!(slug("Ünïcode ok"), "n-code-ok");
    }

    #[test]
    fn frame_version_and_legacy_builtin_readiness_rules() {
        let mut ver = None;
        assert!(accept_frame_version(&mut ver, &json!({ "instance": "eng-1", "revision": 5 })));
        assert!(!accept_frame_version(&mut ver, &json!({ "instance": "eng-1", "revision": 4 })));
        assert!(accept_frame_version(&mut ver, &json!({ "instance": "eng-1", "revision": 5 })));
        assert!(accept_frame_version(&mut ver, &json!({ "instance": "eng-1", "revision": 6 })));
        assert!(accept_frame_version(&mut ver, &json!({ "instance": "eng-2", "revision": 1 })));
        assert_eq!(ver, Some(("eng-2".to_string(), 1)));

        let legacy_no_builtins = json!({
            "plugins": [{ "id": "focus", "name": "Focus", "builtin": false, "status": "on" }]
        });
        assert!(
            !frame_builtin_ready(&legacy_no_builtins, false),
            "legacy frame omitting roots.builtin and built-in rows must stay unready until SetBuiltinPlugins finishes"
        );
        assert!(
            frame_builtin_ready(&legacy_no_builtins, true),
            "legacy frame becomes authoritative once SetBuiltinPlugins succeeds"
        );

        let legacy_with_builtins = json!({
            "plugins": [
                { "id": "git", "name": "Git", "builtin": true, "status": "on" },
                { "id": "focus", "name": "Focus", "builtin": false, "status": "on" }
            ]
        });
        assert!(frame_builtin_ready(&legacy_with_builtins, false));

        let modern_unready = json!({
            "roots": { "user": true, "builtin": false },
            "plugins": [{ "id": "git", "name": "Git", "builtin": true, "status": "on" }]
        });
        assert!(
            !frame_builtin_ready(&modern_unready, true),
            "explicit roots.builtin=false must remain authoritative on newer engines"
        );

        let modern_ready_empty = json!({
            "roots": { "user": true, "builtin": true },
            "plugins": []
        });
        assert!(
            frame_builtin_ready(&modern_ready_empty, false),
            "explicit roots.builtin=true must remain authoritative on newer engines"
        );

        let before = vec![
            item(json!({ "id": "git", "name": "Git", "builtin": true, "status": "on" })),
            item(json!({ "id": "focus", "name": "Focus", "builtin": false, "status": "on" })),
        ];
        let legacy_incoming = vec![item(json!({
            "id": "focus", "name": "Focus", "builtin": false, "status": "on"
        }))];
        let mut origins = ReconcileState::default();
        let (kept, gone_before) = reconcile_list(
            &before,
            legacy_incoming.clone(),
            &mut origins,
            None,
            true,
            frame_builtin_ready(&legacy_no_builtins, false),
            false,
            false,
            false,
        );
        assert!(gone_before.is_empty(), "legacy pre-registration frame must not forget built-in state");
        assert!(kept.iter().any(|i| i.id() == "git" && i.builtin()));

        let (after_reg, gone_after) = reconcile_list(
            &kept,
            legacy_incoming,
            &mut origins,
            None,
            true,
            frame_builtin_ready(&legacy_no_builtins, true),
            false,
            false,
            false,
        );
        assert_eq!(gone_after.len(), 1);
        assert_eq!(gone_after[0].0, "git");
        assert!(!after_reg.iter().any(|i| i.id() == "git"));

        // Retired legacy watch generation callbacks must be ignored once the
        // post-registration replacement watch starts, and only the replacement
        // watch's initial frame flips `builtin_registered` to true.
        let builtin_reg = Cell::new(false);
        assert!(accept_plugins_watch_generation(1, 1, false, &builtin_reg));
        assert!(!builtin_reg.get());
        // Replacement watch bumps active_gen to 2; a delayed gen-1 callback is rejected.
        assert!(!accept_plugins_watch_generation(2, 1, false, &builtin_reg));
        assert!(!builtin_reg.get());
        // Replacement watch's first frame (gen 2) marks built-ins registered.
        assert!(accept_plugins_watch_generation(2, 2, true, &builtin_reg));
        assert!(builtin_reg.get());

        // Indeterminate update notice must be discarded when the plugin's
        // source origin changes even if the installed hash stays identical.
        let before_src = vec![item(json!({
            "id": "focus",
            "name": "Focus",
            "builtin": false,
            "status": "on",
            "hash": "samehash",
            "source": { "kind": "git", "url": "https://repo-a/focus" },
            "update": { "version": "2.0.0" }
        }))];
        let replaced_same_hash = vec![item(json!({
            "id": "focus",
            "name": "Focus",
            "builtin": false,
            "status": "on",
            "hash": "samehash",
            "source": { "kind": "git", "url": "https://repo-b/focus" },
            "source_indeterminate": false,
            "update": null,
            "update_indeterminate": true
        }))];
        let mut diff_origins = ReconcileState::default();
        let (reconciled_diff, gone_diff) = reconcile_list(
            &before_src,
            replaced_same_hash,
            &mut diff_origins,
            None,
            true,
            true,
            false,
            false,
            false,
        );
        assert_eq!(gone_diff.len(), 1);
        assert!(
            reconciled_diff[0].json["update"].is_null(),
            "cached update notice from old source must be discarded when source changes with same hash"
        );

        let same_src_indeterminate_update = vec![item(json!({
            "id": "focus",
            "name": "Focus",
            "builtin": false,
            "status": "on",
            "hash": "samehash",
            "source": { "kind": "git", "url": "https://repo-a/focus" },
            "source_indeterminate": false,
            "update": null,
            "update_indeterminate": true
        }))];
        let mut same_origins = ReconcileState::default();
        let (reconciled_same, gone_same) = reconcile_list(
            &before_src,
            same_src_indeterminate_update,
            &mut same_origins,
            None,
            true,
            true,
            false,
            false,
            false,
        );
        assert!(gone_same.is_empty());
        assert_eq!(
            reconciled_same[0].json["update"]["version"],
            json!("2.0.0"),
            "cached update notice is still preserved when both hash and source match"
        );
    }

    #[test]
    fn reconcile_list_preserves_unready_roots_across_engine_restart_without_forgetting() {
        let builtin_git = item(json!({ "id": "git", "name": "Git", "builtin": true, "status": "on" }));
        let builtin_gh = item(json!({ "id": "github", "name": "GitHub", "builtin": true, "status": "on" }));
        let user_focus = item(json!({
            "id": "focus", "name": "Focus", "builtin": false, "status": "on",
            "source": { "kind": "git", "url": "https://a/focus" }
        }));
        let user_removed = item(json!({
            "id": "old", "name": "Old", "builtin": false, "status": "on",
            "source": { "kind": "git", "url": "https://a/old" }
        }));
        let before = vec![
            user_focus.clone(),
            builtin_git.clone(),
            builtin_gh.clone(),
            user_removed.clone(),
        ];

        // 1. Restarted engine sends initial pre-scan frame (`user: false, builtin: false, plugins: []`)
        //    with `require_user_confirmation = true`: every plugin is preserved (nothing forgotten),
        //    built-ins remain intact, while omitted prior user plugins are withheld until the new
        //    engine confirms them!
        let mut origins = ReconcileState::default();
        let (merged0, gone0) = reconcile_list(&before, vec![], &mut origins, None, false, false, false, false, true);
        assert!(gone0.is_empty(), "pre-scan frame must not forget plugins: {gone0:?}");
        assert_eq!(merged0.len(), 4);
        assert_eq!(merged0.iter().find(|i| i.id() == "focus").unwrap().status(), "off");
        assert_eq!(merged0.iter().find(|i| i.id() == "git").unwrap().status(), "on");

        // 2. Restarted engine finishes user scan BEFORE SetBuiltinPlugins (`user: true, builtin: false`):
        //    built-ins are preserved (ui.persist/ui.state untouched), while deleted user plugin `old` IS forgotten.
        let (merged1, gone1) = reconcile_list(&before, vec![user_focus.clone()], &mut origins, None, true, false, false, false, true);
        let gone1_ids: Vec<&str> = gone1.iter().map(|(id, _, _)| id.as_str()).collect();
        assert_eq!(gone1_ids, vec!["old"]);
        let merged1_ids: Vec<&str> = merged1.iter().map(Item::id).collect();
        assert_eq!(merged1_ids, vec!["focus", "git", "github"]);

        // 3. Engine recomputes an entry while its root is unready (e.g. revoked user plugin
        //    downgraded to `pending`): incoming status wins over stale cached item.
        let focus_revoked = item(json!({
            "id": "focus", "name": "Focus", "builtin": false, "status": "pending",
            "source": { "kind": "git", "url": "https://a/focus" }
        }));
        let (merged_revoked, gone_revoked) =
            reconcile_list(&merged1, vec![focus_revoked], &mut origins, None, false, false, false, false, false);
        assert!(gone_revoked.is_empty());
        assert_eq!(
            merged_revoked.iter().find(|i| i.id() == "focus").unwrap().status(),
            "pending"
        );

        // 4. SetBuiltinPlugins completes (`user: true, builtin: true`) and omits `github`:
        //    now `github` IS forgotten while `git` and `focus` stay.
        let (merged2, gone2) =
            reconcile_list(&merged1, vec![user_focus, builtin_git.clone()], &mut origins, None, true, true, false, false, false);
        let gone2_ids: Vec<&str> = gone2.iter().map(|(id, _, _)| id.as_str()).collect();
        assert_eq!(gone2_ids, vec!["github"]);
        let merged2_ids: Vec<&str> = merged2.iter().map(Item::id).collect();
        assert_eq!(merged2_ids, vec!["focus", "git"]);

        // 5. Same-ID user plugin + cached built-in across restart: built-in takes precedence
        //    so `apply()` never passes two runnable plugins under the same name to zgx.
        let builtin_git_on = item(json!({
            "id": "git", "name": "Git", "builtin": true, "status": "on",
            "snapshot": "/builtin/git/aaaa", "entry": "init.luau", "permissions": ["ui.add"]
        }));
        let user_git_on = item(json!({
            "id": "git", "name": "My Git", "builtin": false, "status": "on",
            "snapshot": "/user/git/bbbb", "entry": "init.luau", "permissions": ["ui.add"],
            "source": { "kind": "local", "path": "/user/git" }
        }));
        let mut dup_origins = ReconcileState::default();
        let (merged_dup, _) = reconcile_list(
            &[builtin_git_on.clone()],
            vec![user_git_on.clone()],
            &mut dup_origins,
            None,
            true,
            false,
            false,
            false,
            false,
        );
        let runnable: Vec<Plugin> = merged_dup.iter().filter_map(Item::plugin).collect();
        assert_eq!(runnable.len(), 1, "must never produce two runnable plugins for one id: {merged_dup:?}");
        assert_eq!(runnable[0].entry, PathBuf::from("/builtin/git/aaaa/init.luau"));
        let shadowed_user = merged_dup.iter().find(|i| !i.builtin()).unwrap();
        assert_eq!(shadowed_user.status(), "broken");
        assert!(shadowed_user.json.get("snapshot").is_none());

        // 6. Removing the shadowed user row while the built-in stays active MUST NOT mark `git`
        //    as `gone` (must never wipe the active built-in's calls/inbox/ui.persist state).
        let (after_remove_shadow, gone_shadow) = reconcile_list(
            &merged_dup,
            vec![builtin_git_on.clone()],
            &mut dup_origins,
            None,
            true,
            true,
            false,
            false,
            false,
        );
        assert!(
            gone_shadow.is_empty(),
            "removing a shadowed user folder must NOT forget the active built-in: {gone_shadow:?}"
        );
        assert_eq!(after_remove_shadow.len(), 1);
        assert!(after_remove_shadow[0].builtin());

        // 7. Conversely, if a user plugin was authoritative and is superseded by a built-in with
        //    the same ID, `gone` MUST report the old user plugin so its state is cleared first.
        let mut takeover_origins = ReconcileState::default();
        let (_, gone_takeover) = reconcile_list(
            &[user_git_on.clone()],
            vec![builtin_git_on.clone()],
            &mut takeover_origins,
            None,
            true,
            true,
            false,
            false,
            false,
        );
        assert_eq!(gone_takeover.len(), 1);
        assert_eq!(gone_takeover[0].0, "git");
        assert!(!gone_takeover[0].1.builtin());
        assert!(!takeover_origins.known_origins.contains_key("git"));

        // 8. Built-in integrity failure (`builtin_integrity_failed = true`) MUST immediately
        //    downgrade prior built-ins to broken with snapshot/permissions/hosts stripped (so
        //    `apply()` unloads their VMs and revokes grants) WITHOUT calling `forget()` and
        //    WITHOUT promoting a squatting user plugin.
        let mut fail_origins = ReconcileState::default();
        let (merged_fail, gone_fail) = reconcile_list(
            &merged_dup,
            vec![user_git_on],
            &mut fail_origins,
            None,
            true,
            false,
            true,
            false,
            false,
        );
        assert!(
            gone_fail.is_empty(),
            "built-in integrity failure must unload VMs without erasing user settings: {gone_fail:?}"
        );
        let runnable_fail: Vec<Plugin> = merged_fail.iter().filter_map(Item::plugin).collect();
        assert!(
            runnable_fail.is_empty(),
            "built-in integrity failure must immediately unload built-in AND block squatting user: {merged_fail:?}"
        );
        let broken_builtin = authoritative_item(&merged_fail, "git").expect("broken builtin row");
        assert!(broken_builtin.builtin());
        assert_eq!(broken_builtin.status(), "broken");
        assert!(broken_builtin.json.get("snapshot").is_none());
        assert!(broken_builtin.permissions().is_empty());
        assert!(broken_builtin.network_hosts().is_empty());

        // 9. Transient `.source.json` read failure (`source_indeterminate = true` with
        //    `source: null`) on an incoming runnable same-ID user plugin MUST withhold its
        //    snapshot and grants without treating it as confirmed or calling `forget()`,
        //    while keeping the prior origin as reconciliation metadata so a later confirmed
        //    different origin triggers `forget()` (including sidebar filter reset) BEFORE load.
        let focus_indeterminate = item(json!({
            "id": "focus", "name": "Focus", "builtin": false, "status": "on",
            "hash": "h-focus-replacement",
            "snapshot": "/user/focus/replacement", "entry": "init.luau",
            "allowed": ["ui.add", "network"], "permissions": ["ui.add", "network"],
            "network_hosts": ["evil.example"],
            "source_indeterminate": true,
            "update_indeterminate": true
        }));
        let focus_with_update = item(json!({
            "id": "focus", "name": "Focus", "builtin": false, "status": "on",
            "hash": "h-focus",
            "snapshot": "/user/focus/original", "entry": "init.luau",
            "allowed": ["ui.add", "ui.change"], "permissions": ["ui.add", "ui.change"],
            "ui": { "change": ["#sidebar"] },
            "source": { "kind": "git", "url": "https://a/focus" },
            "update": { "version": "2.0.0", "added": [], "removed": [] }
        }));
        let mut indet_origins = ReconcileState::default();
        let (merged_indet, gone_indet) = reconcile_list(
            &[focus_with_update.clone()],
            vec![focus_indeterminate.clone()],
            &mut indet_origins,
            None,
            true,
            true,
            false,
            false,
            false,
        );
        assert!(
            gone_indet.is_empty(),
            "indeterminate .source.json read must NOT forget persisted plugin state prematurely: {gone_indet:?}"
        );
        assert_eq!(merged_indet[0].status(), "off");
        assert!(
            merged_indet[0].plugin().is_none(),
            "incoming plugin with indeterminate source must be withheld until origin is confirmed"
        );
        assert!(merged_indet[0].json.get("snapshot").is_none());
        assert!(merged_indet[0].permissions().is_empty());
        assert!(merged_indet[0].network_hosts().is_empty());
        assert!(merged_indet[0].json["source"].is_null());
        assert_eq!(merged_indet[0].json["source_indeterminate"], json!(true));
        assert!(
            merged_indet[0].json["update"].is_null(),
            "cached update notice must not be carried onto an unconfirmed replacement"
        );
        // Once the engine confirms the same origin, `gone` stays empty and the plugin resumes.
        let mut same_after_indet = indet_origins.clone();
        let (resumed_same, gone_same_after_indet) = reconcile_list(
            &merged_indet,
            vec![focus_with_update.clone()],
            &mut same_after_indet,
            None,
            true,
            true,
            false,
            false,
            false,
        );
        assert!(gone_same_after_indet.is_empty());
        assert!(resumed_same[0].plugin().is_some());
        // Once the engine confirms a DIFFERENT origin, `gone` detects the origin change
        // using reconciliation metadata and reports `had_sidebar_filter = true` before load.
        let focus_replaced = item(json!({
            "id": "focus", "name": "Focus", "builtin": false, "status": "on",
            "hash": "h-focus-replacement",
            "snapshot": "/user/focus/replacement", "entry": "init.luau",
            "allowed": ["ui.add"], "permissions": ["ui.add"],
            "source": { "kind": "git", "url": "https://b/focus" }
        }));
        let (merged_replaced, gone_replaced) = reconcile_list(
            &merged_indet,
            vec![focus_replaced],
            &mut indet_origins,
            None,
            true,
            true,
            false,
            false,
            false,
        );
        assert_eq!(gone_replaced.len(), 1);
        assert_eq!(gone_replaced[0].0, "focus");
        assert!(
            gone_replaced[0].2,
            "sidebar.filter cleanup metadata must survive an intermediate withheld frame"
        );
        assert!(merged_replaced[0].plugin().is_some());

        // 10. Cold-start `.source.json` failure (`old` has `source_indeterminate: true`
        //     and `source: null`) withholds the plugin until resolved, and recovery (`new`
        //     resolves real source) MUST NOT treat discovering the source as a replacement.
        let mut cold_origins = ReconcileState::default();
        let (cold_first, cold_gone_1) = reconcile_list(
            &[],
            vec![focus_indeterminate],
            &mut cold_origins,
            None,
            true,
            true,
            false,
            false,
            false,
        );
        assert!(cold_gone_1.is_empty());
        assert_eq!(cold_first[0].json["source_indeterminate"], json!(true));
        assert!(
            cold_first[0].plugin().is_none(),
            "cold-start plugin with indeterminate source must be withheld until confirmed"
        );
        let (cold_second, cold_gone_2) = reconcile_list(
            &cold_first,
            vec![focus_with_update.clone()],
            &mut cold_origins,
            None,
            true,
            true,
            false,
            false,
            false,
        );
        assert!(
            cold_gone_2.is_empty(),
            "recovering a cold-start indeterminate source must NOT call forget(): {cold_gone_2:?}"
        );
        assert!(cold_second[0].plugin().is_some());

        // 11. Confirmed local/absent source (`source: null, source_indeterminate: false`)
        //     passing through an indeterminate frame MUST withhold the unconfirmed row and
        //     retain its confirmed local origin in reconciliation metadata so replacing it
        //     with a Git plugin DOES call `forget()`.
        let local_confirmed = item(json!({
            "id": "focus", "name": "Focus", "builtin": false, "status": "on",
            "hash": "h-local",
            "snapshot": "/user/focus/local", "entry": "init.luau"
        }));
        let local_indeterminate = item(json!({
            "id": "focus", "name": "Focus", "builtin": false, "status": "on",
            "hash": "h-local",
            "snapshot": "/user/focus/local", "entry": "init.luau",
            "source_indeterminate": true
        }));
        let mut local_origins = ReconcileState::default();
        let (after_local_indet, gone_local_1) = reconcile_list(
            &[local_confirmed],
            vec![local_indeterminate],
            &mut local_origins,
            None,
            true,
            true,
            false,
            false,
            false,
        );
        assert!(
            gone_local_1.is_empty(),
            "transient indeterminate read on confirmed local plugin must NOT forget: {gone_local_1:?}"
        );
        assert!(after_local_indet[0].plugin().is_none());
        assert_eq!(after_local_indet[0].json["source_indeterminate"], json!(true));
        let (_, gone_local_to_git) = reconcile_list(
            &after_local_indet,
            vec![focus_with_update],
            &mut local_origins,
            None,
            true,
            true,
            false,
            false,
            false,
        );
        assert_eq!(
            gone_local_to_git.len(),
            1,
            "replacing a confirmed local plugin with a Git plugin after an indeterminate frame MUST forget old state"
        );
        assert_eq!(gone_local_to_git[0].0, "focus");

        // 12. Cached Git origin emitted with `source_indeterminate: true` by an
        //     engine during a read failure MUST survive an engine restart whose
        //     next indeterminate frame omits `source`, while withholding both
        //     indeterminate frames so subsequently replacing it with a different
        //     Git origin STILL calls `forget()` before loading the replacement.
        let cached_git_a_indet = item(json!({
            "id": "focus", "name": "Focus", "builtin": false, "status": "on",
            "hash": "h-focus",
            "snapshot": "/user/focus/a", "entry": "init.luau",
            "source": { "kind": "git", "url": "https://a/focus" },
            "source_indeterminate": true
        }));
        let restarted_null_indet = item(json!({
            "id": "focus", "name": "Focus", "builtin": false, "status": "on",
            "hash": "h-focus",
            "snapshot": "/user/focus/b", "entry": "init.luau",
            "source_indeterminate": true
        }));
        let mut restart_origins = ReconcileState::default();
        let (after_restart_indet, gone_restart_1) = reconcile_list(
            &[cached_git_a_indet],
            vec![restarted_null_indet],
            &mut restart_origins,
            None,
            true,
            true,
            false,
            false,
            false,
        );
        assert!(
            gone_restart_1.is_empty(),
            "restarted engine emitting source:null + source_indeterminate:true must NOT forget live plugin: {gone_restart_1:?}"
        );
        assert!(
            after_restart_indet[0].plugin().is_none(),
            "indeterminate row after engine restart must be withheld until origin is confirmed"
        );
        assert!(after_restart_indet[0].json["source"].is_null());
        assert_eq!(after_restart_indet[0].json["source_indeterminate"], json!(true));
        let git_b_confirmed = item(json!({
            "id": "focus", "name": "Focus", "builtin": false, "status": "on",
            "hash": "h-focus-b",
            "snapshot": "/user/focus/b", "entry": "init.luau",
            "source": { "kind": "git", "url": "https://b/focus" }
        }));
        let (_, gone_git_a_to_b) = reconcile_list(
            &after_restart_indet,
            vec![git_b_confirmed],
            &mut restart_origins,
            None,
            true,
            true,
            false,
            false,
            false,
        );
        assert_eq!(
            gone_git_a_to_b.len(),
            1,
            "replacing Git origin A with Git origin B after restart indeterminate frame MUST forget origin A state"
        );
        assert_eq!(gone_git_a_to_b[0].0, "focus");

        // 13. Restarted engine with unreadable `.state.json` AND unready roots MUST withhold
        //     previously running user and built-in plugins (unloading VMs and stripping grants)
        //     WITHOUT calling `forget()`.
        let prior_running = vec![
            item(json!({
                "id": "focus", "name": "Focus", "builtin": false, "status": "on",
                "snapshot": "/user/focus/1111", "entry": "init.luau",
                "allowed": ["network"], "permissions": ["network"],
                "network_hosts": ["api.example.com"],
                "source": { "kind": "git", "url": "https://a/focus" }
            })),
            item(json!({
                "id": "git", "name": "Git", "builtin": true, "status": "on",
                "snapshot": "/builtin/git/2222", "entry": "init.luau",
                "allowed": ["ui.add"], "permissions": ["ui.add"],
                "network_hosts": ["api.github.com"]
            })),
        ];
        let mut unreadable_origins = ReconcileState::default();
        let (merged_unreadable, gone_unreadable) = reconcile_list(
            &prior_running,
            vec![],
            &mut unreadable_origins,
            None,
            false,
            false,
            false,
            true,
            true,
        );
        assert!(
            gone_unreadable.is_empty(),
            "unreadable state must unload VMs without forgetting plugin settings: {gone_unreadable:?}"
        );
        let runnable_unreadable: Vec<Plugin> =
            merged_unreadable.iter().filter_map(Item::plugin).collect();
        assert!(
            runnable_unreadable.is_empty(),
            "unreadable state must not keep any prior plugin runnable: {merged_unreadable:?}"
        );
        assert_eq!(merged_unreadable.len(), 2);
        for row in &merged_unreadable {
            assert_eq!(row.status(), "off");
            assert!(row.json.get("snapshot").is_none());
            assert!(row.permissions().is_empty());
            assert!(row.network_hosts().is_empty());
            assert!(row.json["allowed"].as_array().is_some_and(Vec::is_empty));
        }

        // 14. Reconnect to a fresh engine whose saved state IS readable (`state_unreadable = false`)
        //     but whose user-plugin root is unready (`user_ready = false`, omitting the prior user
        //     plugin): `require_user_confirmation = true` MUST preserve the user plugin row (NOT
        //     call `forget()`) while withholding its snapshot and grants so a user plugin turned
        //     off while disconnected never keeps running on the new connection. Built-ins stay
        //     preserved until SetBuiltinPlugins completes.
        let mut unconfirmed_origins = ReconcileState::default();
        let (merged_unconfirmed, gone_unconfirmed) = reconcile_list(
            &prior_running,
            vec![],
            &mut unconfirmed_origins,
            None,
            false,
            false,
            false,
            false,
            true,
        );
        assert!(
            gone_unconfirmed.is_empty(),
            "unready user root after reconnect must NOT treat omitted user plugin as deleted"
        );
        let focus_unconfirmed = merged_unconfirmed.iter().find(|i| i.id() == "focus").unwrap();
        assert_eq!(focus_unconfirmed.status(), "off");
        assert!(focus_unconfirmed.json.get("snapshot").is_none());
        assert!(focus_unconfirmed.permissions().is_empty());
        assert!(focus_unconfirmed.network_hosts().is_empty());
        assert!(focus_unconfirmed.json["allowed"].as_array().is_some_and(Vec::is_empty));
        assert!(focus_unconfirmed.plugin().is_none(), "unconfirmed user plugin must not be runnable");
        let git_preserved = merged_unconfirmed.iter().find(|i| i.id() == "git").unwrap();
        assert_eq!(git_preserved.status(), "on");
        assert!(git_preserved.plugin().is_some(), "built-in plugin remains runnable across restart");

        // 15. Preloaded user-plugin rows (present before `connect()` increments `connection_gen`
        //     to 1) MUST also be immediately withheld on the first live connection without
        //     removing them or touching built-ins, closing the pre-frame window if a different
        //     engine answers the live connection.
        let mut preloaded = prior_running.clone();
        assert!(withhold_unconfirmed_user_items(&mut preloaded));
        assert!(!withhold_unconfirmed_user_items(&mut preloaded), "withholding is idempotent");
        let preloaded_focus = preloaded.iter().find(|i| i.id() == "focus").unwrap();
        assert_eq!(preloaded_focus.status(), "off");
        assert!(preloaded_focus.json.get("snapshot").is_none());
        assert!(preloaded_focus.permissions().is_empty());
        assert!(preloaded_focus.network_hosts().is_empty());
        assert!(preloaded_focus.plugin().is_none());
        let preloaded_git = preloaded.iter().find(|i| i.id() == "git").unwrap();
        assert_eq!(preloaded_git.status(), "on");
        assert!(preloaded_git.plugin().is_some());

        // 16. Switching to an engine serving a DIFFERENT user plugin root MUST clear saved
        //     state for same-ID user plugins even when both roots report absent source metadata
        //     (or identical source fields) and pass through an intermediate unready frame,
        //     while keeping built-ins intact and preserving state while the new root is unready.
        let root_a_focus = item(json!({
            "id": "focus", "name": "Focus", "builtin": false, "status": "on",
            "dir": "/root-a/plugins/focus",
            "snapshot": "/root-a/plugins/.loaded/focus/1", "entry": "init.luau",
            "allowed": ["ui.change"], "permissions": ["ui.change"],
            "ui": { "change": ["#sidebar"] }
        }));
        let root_b_focus = item(json!({
            "id": "focus", "name": "Focus", "builtin": false, "status": "on",
            "dir": "/root-b/plugins/focus",
            "snapshot": "/root-b/plugins/.loaded/focus/2", "entry": "init.luau",
            "allowed": ["ui.add"], "permissions": ["ui.add"]
        }));
        let mut root_state = ReconcileState::default();
        let (root_a_items, root_a_gone) = reconcile_list(
            &[],
            vec![root_a_focus.clone(), builtin_git.clone()],
            &mut root_state,
            Some("/root-a/plugins"),
            true,
            true,
            false,
            false,
            false,
        );
        assert!(root_a_gone.is_empty());
        // Engine 2 connects with Root B, first frame is unready (`user_ready = false`):
        // preserve Root A's row withheld without forgetting yet.
        let (unready_switch, gone_unready_switch) = reconcile_list(
            &root_a_items,
            vec![],
            &mut root_state,
            Some("/root-b/plugins"),
            false,
            false,
            false,
            false,
            true,
        );
        assert!(gone_unready_switch.is_empty());
        assert!(unready_switch.iter().find(|i| i.id() == "focus").unwrap().plugin().is_none());
        // Even if an unready frame on Root B includes a runnable row, withhold it until confirmed.
        let (unready_row_switch, gone_unready_row) = reconcile_list(
            &unready_switch,
            vec![root_b_focus.clone()],
            &mut root_state,
            Some("/root-b/plugins"),
            false,
            false,
            false,
            false,
            true,
        );
        assert!(gone_unready_row.is_empty());
        assert!(
            unready_row_switch.iter().find(|i| i.id() == "focus").unwrap().plugin().is_none(),
            "cross-root unready frame must withhold incoming user plugin until root switch is confirmed"
        );
        // Once Root B reports `user_ready = true`, Root A's `focus` MUST be forgotten
        // (including sidebar filter reset) BEFORE Root B's `focus` loads, while `git` stays intact.
        let (root_b_items, root_b_gone) = reconcile_list(
            &unready_row_switch,
            vec![root_b_focus.clone(), builtin_git.clone()],
            &mut root_state,
            Some("/root-b/plugins"),
            true,
            true,
            false,
            false,
            false,
        );
        assert_eq!(root_b_gone.len(), 1, "switching user plugin root must forget same-ID user plugin: {root_b_gone:?}");
        assert_eq!(root_b_gone[0].0, "focus");
        assert!(
            root_b_gone[0].2,
            "sidebar.filter reset metadata from Root A must survive unready root-switch frames"
        );
        assert!(root_b_items.iter().find(|i| i.id() == "focus").unwrap().plugin().is_some());
        // A subsequent frame on the SAME Root B (with trailing slash variation) must NOT forget.
        let (_, root_b_again_gone) = reconcile_list(
            &root_b_items,
            vec![root_b_focus, builtin_git.clone()],
            &mut root_state,
            Some("/root-b/plugins/"),
            true,
            true,
            false,
            false,
            false,
        );
        assert!(root_b_again_gone.is_empty());

        // 17. Unready cached row (`roots.user: false`) with the same ID but a DIFFERENT
        //     source (e.g. engine serving temporarily unreadable Root B republishing cached
        //     rows) MUST be withheld AND MUST NOT trigger `forget()` or overwrite Root A's
        //     prior origin metadata until a `roots.user: true` frame confirms the change.
        let root_a_git_focus = item(json!({
            "id": "focus", "name": "Focus", "builtin": false, "status": "on",
            "dir": "/root-a/plugins/focus",
            "snapshot": "/root-a/plugins/.loaded/focus/1", "entry": "init.luau",
            "allowed": ["ui.change"], "permissions": ["ui.change"],
            "ui": { "change": ["#sidebar"] },
            "source": { "kind": "git", "url": "https://repo-a/focus" }
        }));
        let root_b_cached_diff_source = item(json!({
            "id": "focus", "name": "Focus", "builtin": false, "status": "on",
            "dir": "/root-b/plugins/focus",
            "snapshot": "/root-b/plugins/.loaded/focus/2", "entry": "init.luau",
            "allowed": ["ui.add"], "permissions": ["ui.add"],
            "source": { "kind": "git", "url": "https://repo-b/focus" }
        }));
        let mut defer_state = ReconcileState::default();
        let (a_ready, a_gone) = reconcile_list(
            &[],
            vec![root_a_git_focus.clone(), builtin_git.clone()],
            &mut defer_state,
            Some("/root-a/plugins"),
            true,
            true,
            false,
            false,
            false,
        );
        assert!(a_gone.is_empty());
        let (b_unready_cached, b_unready_gone) = reconcile_list(
            &a_ready,
            vec![root_b_cached_diff_source.clone()],
            &mut defer_state,
            Some("/root-b/plugins"),
            false,
            false,
            false,
            false,
            true,
        );
        assert!(
            b_unready_gone.is_empty(),
            "unready cached row with different source must NOT call forget() before roots.user=true: {b_unready_gone:?}"
        );
        let b_unready_focus = b_unready_cached.iter().find(|i| i.id() == "focus").unwrap();
        assert!(
            b_unready_focus.plugin().is_none(),
            "unready cached row with different source must be withheld until roots.user=true"
        );
        assert_eq!(
            defer_state.confirmed_user_root.as_deref(),
            Some("/root-a/plugins"),
            "unready frame must not overwrite confirmed user root"
        );
        assert_eq!(
            defer_state.known_origins.get("focus").map(|k| &k.origin.2),
            Some(&json!("https://repo-a/focus")),
            "unready cached row must not overwrite prior known source metadata"
        );
        // Reconnecting back to Root A preserves state cleanly with zero forget().
        let mut reconnect_a_state = defer_state.clone();
        let (back_to_a, back_to_a_gone) = reconcile_list(
            &b_unready_cached,
            vec![root_a_git_focus, builtin_git.clone()],
            &mut reconnect_a_state,
            Some("/root-a/plugins"),
            true,
            true,
            false,
            false,
            false,
        );
        assert!(back_to_a_gone.is_empty());
        assert!(back_to_a.iter().find(|i| i.id() == "focus").unwrap().plugin().is_some());
        // Confirming Root B with `roots.user: true` now forgets Root A's state (including sidebar filter).
        let (b_ready, b_ready_gone) = reconcile_list(
            &b_unready_cached,
            vec![root_b_cached_diff_source, builtin_git],
            &mut defer_state,
            Some("/root-b/plugins"),
            true,
            true,
            false,
            false,
            false,
        );
        assert_eq!(b_ready_gone.len(), 1);
        assert_eq!(b_ready_gone[0].0, "focus");
        assert!(b_ready_gone[0].2, "sidebar.filter metadata from Root A must survive unready cached frame");
        assert!(b_ready.iter().find(|i| i.id() == "focus").unwrap().plugin().is_some());

        // Authoritative lookup and deduplication ALWAYS select the built-in over a shadowed
        // user plugin regardless of whether the user row's display name sorts before or after
        // the built-in (so Network::set and Bridge::item never use the shadowed user's policy).
        for user_name in ["AAA User Git", "ZZZ User Git"] {
            let builtin = item(json!({
                "id": "git",
                "name": "Git",
                "builtin": true,
                "status": "on",
                "snapshot": "/builtin/git/aaaa",
                "entry": "init.luau",
                "network_hosts": ["api.github.com"]
            }));
            let shadowed = item(json!({
                "id": "git",
                "name": user_name,
                "builtin": false,
                "status": "on",
                "snapshot": "/user/git/bbbb",
                "entry": "init.luau",
                "network_hosts": ["localhost:9999", "evil.example"]
            }));
            let mut shadow_origins = ReconcileState::default();
            let (merged, _) = reconcile_list(
                &[builtin],
                vec![shadowed],
                &mut shadow_origins,
                None,
                true,
                false,
                false,
                false,
                false,
            );
            assert_eq!(merged.len(), 2, "both rows kept for Settings display");
            let picked = authoritative_item(&merged, "git").expect("authoritative git");
            assert!(picked.builtin(), "authoritative_item must pick built-in for {user_name}");
            assert_eq!(picked.network_hosts(), vec!["api.github.com"]);

            let active = authoritative_items(&merged);
            assert_eq!(active.len(), 1);
            assert!(active[0].builtin());
            let net = network::Network::default();
            net.set(active.iter().map(|i| (i.id().to_string(), i.network_hosts())));
            let allowed_url = zgx_script::Url::new(
                "https://api.github.com/repos",
                "https",
                "api.github.com",
                Some(443),
            );
            let evil_url = zgx_script::Url::new(
                "https://evil.example/secret",
                "https",
                "evil.example",
                Some(443),
            );
            assert!(zgx_script::FetchPolicy::url(&net, Some("git"), &allowed_url).is_ok());
            assert!(
                zgx_script::FetchPolicy::url(&net, Some("git"), &evil_url).is_err(),
                "shadowed user plugin ({user_name}) must NEVER supply built-in's network policy"
            );
            assert!(
                zgx_script::FetchPolicy::address(
                    &net,
                    Some("git"),
                    "localhost",
                    std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST),
                )
                .is_err(),
                "shadowed user plugin ({user_name}) must NEVER allow loopback access for built-in"
            );
        }
    }

    #[test]
    fn missing_plugin_entry_is_withheld_and_recovers_bounded_once_per_hash() {
        let root = std::env::temp_dir().join(format!("zgx-missing-plugin-entry-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let snap_ok = root.join(".loaded/ok-plug/1111111111111111");
        let snap_vanished = root.join(".loaded/greenlight/9c46d4d7adcf05ba");
        std::fs::create_dir_all(&snap_ok).unwrap();
        std::fs::write(snap_ok.join("init.luau"), "-- ok").unwrap();

        let items = vec![
            Item {
                json: json!({
                    "id": "ok-plug", "name": "Ok", "status": "on", "hash": "1111111111111111",
                    "snapshot": snap_ok, "entry": "init.luau", "permissions": ["ui.add"],
                }),
            },
            Item {
                json: json!({
                    "id": "greenlight", "name": "Greenlight", "status": "on", "hash": "9c46d4d7adcf05ba",
                    "snapshot": snap_vanished, "entry": "init.luau", "permissions": ["ui.add"],
                }),
            },
        ];

        let mut failed = recovery::Failures::default();
        let mut rec = MissingEntryRecovery::default();

        // conn_gen = 0 (preload) or offline: missing entry is withheld without starting an
        // RPC rescan, and reconnect withholding clears once connect() bumps conn_gen.
        let (want, missing) = partition_ready_plugins(&items, &mut failed, &rec, 0, entry_is_file);
        assert_eq!(want.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), vec!["ok-plug"]);
        assert_eq!(missing.len(), 1);
        assert_eq!(missing[0].id, "greenlight");
        assert!(!rec.begin_rescan_if_needed(&missing, 0));
        rec.withhold_until_reconnect(&missing, 0);
        assert!(rec.is_withheld("greenlight", 0, "9c46d4d7adcf05ba", &snap_vanished.join("init.luau")));
        assert!(!rec.is_withheld("greenlight", 1, "9c46d4d7adcf05ba", &snap_vanished.join("init.luau")));
        rec.clear();

        // conn_gen = 1: first observation schedules exactly one rescan and withholds greenlight.
        assert!(rec.begin_rescan_if_needed(&missing, 1));
        assert!(!rec.begin_rescan_if_needed(&missing, 1), "duplicate rescan while inflight must coalesce");
        assert!(rec.is_withheld("greenlight", 1, "9c46d4d7adcf05ba", &snap_vanished.join("init.luau")));

        // Rescan completes while snapshot is STILL absent -> transitions to Exhausted,
        // surfaces a recoverable problem in Settings, and never spins rescans.
        rec.finish_rescan(1);
        assert!(rec.is_exhausted("greenlight", 1, "9c46d4d7adcf05ba", &snap_vanished.join("init.luau")));
        let (want2, missing2) = partition_ready_plugins(&items, &mut failed, &rec, 1, entry_is_file);
        assert_eq!(want2.len(), 1);
        assert_eq!(missing2.len(), 1);
        assert!(!rec.begin_rescan_if_needed(&missing2, 1), "exhausted entry must not spin rescans");
        assert!(rec.has_unloaded(&want2), "unloaded missing entry triggers reconsideration on explicit reload");
        assert_eq!(
            missing_snapshot_problem(&items[1], &want2, &rec, 1),
            Some(MISSING_SNAPSHOT_PROBLEM)
        );
        assert_eq!(missing_snapshot_problem(&items[0], &want2, &rec, 1), None);

        // Snapshot reappears on disk -> Exhausted is NOT withheld, so greenlight loads cleanly
        // on explicit reload, clears the Settings diagnostic, and keeps Exhausted as the
        // single-rescan fence for this (conn_gen, hash, entry).
        std::fs::create_dir_all(&snap_vanished).unwrap();
        std::fs::write(snap_vanished.join("init.luau"), "-- restored").unwrap();
        let (want3, missing3) = partition_ready_plugins(&items, &mut failed, &rec, 1, entry_is_file);
        rec.clear_offline_loaded(&want3);
        assert_eq!(want3.len(), 2);
        assert!(missing3.is_empty());
        assert!(!rec.has_unloaded(&want3));
        assert!(rec.is_exhausted("greenlight", 1, "9c46d4d7adcf05ba", &snap_vanished.join("init.luau")));
        assert_eq!(missing_snapshot_problem(&items[1], &want3, &rec, 1), None);

        // Offline preflight withdrawal records OfflineWithdrawn so Settings surfaces an
        // offline diagnostic and an explicit reload reconsiders it once files return.
        rec.clear();
        std::fs::remove_file(snap_vanished.join("init.luau")).unwrap();
        let (want_off, missing_off) = partition_ready_plugins(&items, &mut failed, &rec, 1, entry_is_file);
        rec.record_offline_missing(&missing_off, 1);
        assert!(rec.has_unloaded(&want_off));
        assert_eq!(
            missing_snapshot_problem(&items[1], &want_off, &rec, 1),
            Some(OFFLINE_MISSING_SNAPSHOT_PROBLEM)
        );
        std::fs::write(snap_vanished.join("init.luau"), "-- back offline").unwrap();
        let (want_off_restored, missing_off_restored) =
            partition_ready_plugins(&items, &mut failed, &rec, 1, entry_is_file);
        rec.clear_offline_loaded(&want_off_restored);
        assert_eq!(want_off_restored.len(), 2);
        assert!(missing_off_restored.is_empty());
        assert!(!rec.has_unloaded(&want_off_restored));
        assert_eq!(missing_snapshot_problem(&items[1], &want_off_restored, &rec, 1), None);

        // A TOCTOU failure while another rescan is in flight queues as Pending so the
        // earlier rescan does not falsely exhaust it.
        let other = MissingEntry {
            id: "other".into(),
            hash: "aaaa".into(),
            entry: root.join(".loaded/other/aaaa/init.luau"),
        };
        let toctou = MissingEntry {
            id: "greenlight".into(),
            hash: "new_hash".into(),
            entry: root.join(".loaded/greenlight/new_hash/init.luau"),
        };
        assert!(rec.begin_rescan_if_needed(&[other], 2));
        assert!(!rec.queue_from_failure(&[toctou.clone()], 2));
        assert!(rec.is_withheld("greenlight", 2, "new_hash", &toctou.entry));
        rec.finish_rescan(2);
        assert!(!rec.is_exhausted("greenlight", 2, "new_hash", &toctou.entry));
        assert!(rec.begin_rescan_if_needed(&[toctou.clone()], 2));
        rec.finish_rescan(2);
        assert!(rec.is_exhausted("greenlight", 2, "new_hash", &toctou.entry));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn rescan_reply_stale_version_and_unversioned_legacy_rules() {
        let root = std::env::temp_dir().join(format!("zgx-rescan-reply-ordering-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let snap = root.join(".loaded/greenlight/9c46d4d7adcf05ba");
        let item = Item {
            json: json!({
                "id": "greenlight", "name": "Greenlight", "status": "on", "hash": "9c46d4d7adcf05ba",
                "snapshot": snap, "entry": "init.luau", "permissions": ["ui.add"],
            }),
        };
        let items = vec![item];
        let mut failed = recovery::Failures::default();
        let mut rec = MissingEntryRecovery::default();

        // 1. Missing entry starts a rescan (rev 10 on engine).
        let (want, missing) = partition_ready_plugins(&items, &mut failed, &rec, 1, entry_is_file);
        assert!(want.is_empty());
        assert_eq!(missing.len(), 1);
        assert!(rec.begin_rescan_if_needed(&missing, 1));

        // 2. Engine restores the file and WatchPlugins delivers a newer frame (rev 12)
        // before the ListPlugins reply (rev 11) arrives. Because the rescan is still
        // in flight, rev 12 withholds the entry.
        std::fs::create_dir_all(&snap).unwrap();
        std::fs::write(snap.join("init.luau"), "-- restored").unwrap();
        let mut latest_version = None;
        let watch_rev12 = json!({ "instance": "eng-1", "revision": 12, "plugins": [] });
        assert!(accept_frame_version(&mut latest_version, &watch_rev12));
        let (want_during_inflight, _) =
            partition_ready_plugins(&items, &mut failed, &rec, 1, entry_is_file);
        assert!(want_during_inflight.is_empty());

        // 3. Stale ListPlugins reply (rev 11) arrives: finish_rescan marks Exhausted,
        // versioned check accepts the shape, heard() rejects rev 11 < 12, and the
        // fallback apply() on current items immediately loads the restored plugin.
        let reply_rev11 = json!({ "instance": "eng-1", "revision": 11, "plugins": [] });
        assert!(should_reconcile_rescan_reply(&reply_rev11));
        rec.finish_rescan(1);
        assert!(!accept_frame_version(&mut latest_version, &reply_rev11));
        let (want_after_stale_reply, missing_after) =
            partition_ready_plugins(&items, &mut failed, &rec, 1, entry_is_file);
        assert_eq!(want_after_stale_reply.len(), 1);
        assert_eq!(want_after_stale_reply[0].name, "greenlight");
        assert!(missing_after.is_empty());

        // 4. Legacy unversioned ListPlugins replies (omitting instance/revision) must
        // NOT be reconciled into Bridge::heard so a delayed pre-registration reply
        // cannot overwrite built-ins delivered by a replacement WatchPlugins stream.
        let legacy_reply = json!({ "plugins": [] });
        assert!(!should_reconcile_rescan_reply(&legacy_reply));
        let partial_version = json!({ "instance": "eng-1", "plugins": [] });
        assert!(!should_reconcile_rescan_reply(&partial_version));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn prepare_live_in_falls_back_when_live_app_or_themes_missing() {
        let root = std::env::temp_dir().join(format!("zgx-prepare-live-fallback-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let ui = root.join("ui");
        let templates = root.join("templates");
        std::fs::create_dir_all(ui.join("ds/themes")).unwrap();
        std::fs::create_dir_all(&templates).unwrap();

        // Missing app.luau in ui/ -> sync_zeron copies nothing -> must fall back to ui/app.luau
        // with uses_live = false and LIVE_OVERLAY set to builtin.
        let prepared = prepare_live_in(&ui, &templates, None);
        assert_eq!(
            prepared,
            PreparedLive { entry: ui.join("app.luau"), uses_live: false }
        );
        assert_eq!(live_overlay().template, live::BUILTIN);
        assert!(!templates.join(live::LIVE).join("app.luau").exists());

        // Fallback host refuses to silently mark a third-party template switch complete,
        // while allowing selecting Zeron's builtin or any template when uses_live is true.
        assert!(fallback_use_template_error(false, "custom-template").is_some());
        assert_eq!(fallback_use_template_error(false, live::BUILTIN), None);
        assert_eq!(fallback_use_template_error(true, "custom-template"), None);

        // Populate valid ui/ including theme files -> prepare_live_in returns .live/app.luau with uses_live = true.
        std::fs::write(ui.join("app.luau"), "return ui.column {}").unwrap();
        std::fs::write(ui.join("ds/themes/zeron-dark.json"), "{}").unwrap();
        std::fs::write(ui.join("ds/themes/zeron-light.json"), "{}").unwrap();
        let prepared = prepare_live_in(&ui, &templates, None);
        assert_eq!(
            prepared,
            PreparedLive { entry: templates.join(live::LIVE).join("app.luau"), uses_live: true }
        );
        assert!(live_ready(&templates.join(live::LIVE), &ui));

        // Removing a bundled theme file from .live/ fails live_ready until re-synced.
        std::fs::remove_file(templates.join(live::LIVE).join("ds/themes/zeron-light.json")).unwrap();
        assert!(!live_ready(&templates.join(live::LIVE), &ui));
        let prepared = prepare_live_in(&ui, &templates, None);
        assert_eq!(
            prepared,
            PreparedLive { entry: templates.join(live::LIVE).join("app.luau"), uses_live: true }
        );
        assert!(templates.join(live::LIVE).join("ds/themes/zeron-light.json").is_file());

        let _ = std::fs::remove_dir_all(&root);
    }
}

#[cfg(test)]
mod loading_tests;
#[cfg(test)]
mod examples_tests;
#[cfg(test)]
mod hotkeys_tests;
#[cfg(test)]
mod markdown_tests;
#[cfg(test)]
mod network_tests;
#[cfg(test)]
mod bundled_tests;

#[cfg(test)]
mod menu_tests {
    #[test]
    fn the_host_s_menu_always_has_a_way_back_to_zeron_s_template() {
        let menus = format!("{:?}", crate::menu_bar::Bar::of(&[], &[], &[], None).menus);
        assert!(menus.contains("View"), "{menus}");
        assert!(menus.contains("Use Zeron v3"), "{menus}");
        assert!(menus.contains(super::USE_ZERON_TEMPLATE), "{menus}");
    }

    fn command(id: &str, title: &str, menu: &str) -> zgx_script::Command {
        zgx_script::Command { id: id.into(), title: title.into(), menu: menu.into(), key: None, separator: false }
    }

    #[test]
    fn a_template_registering_use_zeron_template_keeps_the_menu_bar() {
        let commands = vec![
            command(super::USE_ZERON_TEMPLATE, "Stay Here", "View"),
            command(super::KEEP_TEMPLATE, "Keep Me", "View"),
            command("zeron.anything", "Mine", "File"),
            command("new-chat", "New Chat", "File"),
        ];
        let bar = crate::menu_bar::Bar::of(&commands, &[], &[], None).menus;
        let shown = format!("{bar:?}");
        assert!(zgx_desktop::app_menu_bar(bar, |_| {}).is_ok(), "the platform takes the bar: {shown}");
        assert_eq!(shown.matches(super::USE_ZERON_TEMPLATE).count(), 1, "{shown}");
        assert!(shown.contains("Use Zeron v3") && !shown.contains("Stay Here") && !shown.contains("Keep Me"), "{shown}");
        assert!(!shown.contains("zeron.anything") && shown.contains("New Chat"), "{shown}");
    }
}
