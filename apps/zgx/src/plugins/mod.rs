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
        if self.status() != "on" || RESERVED.contains(&self.id()) {
            return None;
        }
        let snapshot = PathBuf::from(self.json["snapshot"].as_str()?);
        let entry = self.json["entry"].as_str().filter(|e| !e.is_empty()).unwrap_or("init.luau");
        if entry.contains("..") || entry.starts_with('/') {
            return None;
        }
        let ui = &self.json["ui"];
        Some(Plugin {
            name: self.id().into(),
            entry: snapshot.join(entry),
            grants: grants::capabilities(
                self.id(),
                &self.permissions(),
                &self.list(&ui["change"]),
                &self.list(&ui["replace"]),
            ),
        })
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
    /// Plugins whose snapshot file disappeared on disk; triggers one verified
    /// `ListPlugins` rescan + same-hash reload before falling back to failure.
    missing_snapshots: RefCell<recovery::MissingSnapshots>,
    /// Latest `(engine_instance_id, revision)` applied by `Bridge::heard`, used
    /// to reject stale out-of-order frames from the same engine while accepting
    /// revision 1 after an engine restart.
    list_version: RefCell<Option<(String, u64)>>,
    /// Incremented on every `connect()` so an in-flight `ListPlugins` recovery
    /// RPC from a previous engine connection is dropped cleanly.
    connection_gen: Cell<u64>,
    /// Latest `(user_ready, builtin_ready)` reported by the active engine
    /// connection, used to gate reconnect snapshot recovery until the new
    /// engine's authoritative root is ready.
    roots_ready: Cell<(bool, bool)>,
    /// Whether the active engine connection/instance has authoritatively scanned
    /// the user plugins root (`roots.user == true`) at least once. Reset to
    /// `false` on `connect()` and whenever the engine `instance` changes so
    /// prior user-plugin rows preserved across an unready reconnect have their
    /// snapshots and grants withheld until the active engine confirms them.
    user_root_confirmed: Cell<bool>,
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

fn connect(b: &Rc<Bridge>, rpc: &Rpc) {
    let next_gen = b.connection_gen.get().wrapping_add(1);
    b.connection_gen.set(next_gen);
    b.roots_ready.set((false, false));
    b.user_root_confirmed.set(false);
    b.missing_snapshots.borrow_mut().on_reconnect();
    // Whenever a live connection starts without a confirmed user root
    // (including connection_gen == 1 when `preload()` supplied rows from a
    // possibly different engine, as well as later reconnects), immediately
    // withhold any existing user-plugin rows without calling `forget()` so
    // stale user VMs and grants never stay active until the live engine
    // confirms them.
    if withhold_unconfirmed_user_items(&mut b.items.borrow_mut()) {
        b.apply();
    }
    // Zeron's own plugins, shipped beside the app's scripts: the engine
    // scans them with yours (each connection: an engine started again
    // forgets). Development checkouts pass `dev: true`; packaged / beta
    // builds omit it so the engine enforces full packaged verification.
    let builtin = builtin_dir();
    if builtin.is_dir() {
        let dev = crate::is_dev_builtin_root();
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
            if let Err(error) = asked.await {
                eprintln!("zeron-zgx: Zeron's own plugins weren't loaded: {error}");
            }
        });
    }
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
        "WatchPlugins",
        json!({}),
        move |item| {
            if let Some(b) = me.upgrade() {
                b.heard(&item);
            }
        },
        wait(b),
    ));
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

/// The authoritative plugins in `before` gone from `now`: removed, or there
/// again from somewhere else (another origin, including built-in vs user) under
/// the same id. Shadowed user rows squatting a built-in's id are ignored so
/// removing a squatting user folder never erases the active built-in's state.
fn gone(before: &[Item], now: &[Item]) -> Vec<(String, Item)> {
    let before_auth = authoritative_items(before);
    let now_auth = authoritative_items(now);
    let origin = |i: &Item| {
        (
            i.builtin(),
            i.json["source"]["kind"].clone(),
            i.json["source"]["url"].clone(),
            i.json["source"]["path"].clone(),
        )
    };
    before_auth
        .into_iter()
        .filter(|old| {
            !now_auth.iter().any(|new| {
                if new.id() != old.id() || new.builtin() != old.builtin() {
                    return false;
                }
                let old_source_unknown = old.json["source_indeterminate"].as_bool().unwrap_or(false)
                    && old.json["source"].is_null();
                let new_source_unknown = new.json["source_indeterminate"].as_bool().unwrap_or(false)
                    && new.json["source"].is_null();
                old_source_unknown || new_source_unknown || origin(new) == origin(old)
            })
        })
        .map(|old| (old.id().to_string(), old))
        .collect()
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
    user_ready: bool,
    builtin_ready: bool,
    builtin_integrity_failed: bool,
    state_unreadable: bool,
    require_user_confirmation: bool,
) -> (Vec<Item>, Vec<(String, Item)>) {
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
            // If `.source.json` hit a transient read failure (e.g. after an
            // engine restart before the engine has its own cached source, or if
            // the root moved mid-scan), preserve desktop's last known origin
            // (whether a non-null source — including one cached by the previous
            // engine during a read failure — OR a confirmed absent/local
            // source) so `gone()` neither forgets a live plugin nor loses a
            // confirmed origin if a different plugin later replaces it.
            // On a cold start where `old` itself had `source: null` and
            // `source_indeterminate: true`, keep `source_indeterminate: true`
            // until resolved.
            let old_source_known = !old.json["source"].is_null()
                || !old.json["source_indeterminate"].as_bool().unwrap_or(false);
            if existing.json["source_indeterminate"].as_bool().unwrap_or(false)
                && existing.json["source"].is_null()
                && old_source_known
            {
                if old.json["source"].is_null() {
                    if let Some(obj) = existing.json.as_object_mut() {
                        obj.remove("source");
                    }
                } else {
                    existing.json["source"] = old.json["source"].clone();
                }
                existing.json["source_indeterminate"] = json!(false);
            }
            // Similarly, if `.updates/<id>.json` hit a transient read failure
            // (e.g. after an engine restart with no cached prior update), keep
            // desktop's last known update notice when the installed hash still
            // matches.
            if existing.json["update_indeterminate"].as_bool().unwrap_or(false)
                && existing.json["update"].is_null()
                && !old.json["update"].is_null()
                && existing.json["hash"] == old.json["hash"]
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
    let removed = gone(before, &incoming);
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
    if let Some(session) = asked.field("session").map(text).filter(|s| !s.is_empty()) {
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

pub fn install(cx: &mut WindowContext, host: &ScriptHost) {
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
        missing_snapshots: RefCell::default(),
        list_version: RefCell::default(),
        connection_gen: Cell::new(0),
        roots_ready: Cell::new((true, true)),
        user_root_confirmed: Cell::new(false),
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
    cx.tasks.spawn(async {
        zgx::timer::sleep(LAUNCH_SETTLES).await;
        preview::launch_settled();
    });
    let keep = RefCell::new(Some(bridge));
    cx.on_closed(move || {
        if let Some(b) = keep.borrow_mut().take() {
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

pub fn prepare_live() -> PathBuf {
    let fallback = crate::ui_dir().join("app.luau");
    let Some(root) = templates_root() else { return fallback };
    let _ = std::fs::remove_dir_all(root.join(".loaded"));
    live::clear_snapshots(&root);
    preview::read_at_launch();
    if ZERON_TEMPLATE.swap(false, std::sync::atomic::Ordering::Relaxed) {
        preview::enter_safe();
    }
    if let Some(data) = crate::engine::data_dir() {
        retired_themes::retire(&root, &data);
    }
    let ui = crate::ui_dir();
    let id = live::active(&root);
    preview::launch_started(id != live::BUILTIN);
    preview::set_template_running(id != live::BUILTIN);
    let gate = |judged: Option<&live::Judged>| {
        let trusted = id == live::BUILTIN || judged.is_some_and(|j| j.id == id && (j.official || preview::kept(&j.id, &j.digest)));
        preview::set((!trusted).then(|| preview::Preview { name: template_name(&root, &id), id: id.clone() }));
    };
    let stamp = live::LaunchStamp::now(&ui, &root, &id);
    let record = preview::judged_record();
    let recorded = record.as_ref().and_then(|at| live::Judged::read(at, &root)).filter(|j| j.id == id);
    if stamp.still_laid(&ui, &root) && (id == live::BUILTIN || recorded.is_some()) {
        gate(recorded.as_ref());
        LIVE_JUDGED.with(|j| *j.borrow_mut() = recorded);
        let (_, overlay) = live::plan(&root, &id, &Default::default(), false);
        LIVE_OVERLAY.with(|o| *o.borrow_mut() = overlay);
        let laid = live::Laid { ui_stamp: stamp.ui, id, template_stamp: stamp.template, ..Default::default() };
        LIVE_LAID.with(|l| *l.borrow_mut() = laid);
        return root.join(live::LIVE).join("app.luau");
    }
    if let Err(error) = live::sync_zeron(&ui, &root) {
        eprintln!("zeron-zgx: Zeron's own interface wasn't copied ({error}); running it from ui/");
        return fallback;
    }
    zgx::profile::mark("Zeron's own interface copied");
    let template_before = live::LaunchStamp::now(&ui, &root, &id).template;
    let copy = if id == live::BUILTIN {
        None
    } else {
        match live::snapshot(&root, &id) {
            Ok(copy) => Some(copy),
            Err(error) => {
                gate(None);
                eprintln!("zeron-zgx: the template wasn't copied ({error}); running Zeron's own from ui/");
                return fallback;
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
    match live::compose_from(&root, &id, &source, &Default::default(), false) {
        Ok((_, overlay)) => {
            if let (Some(judged), Some(at)) = (&judged, &record) {
                let _ = judged.write(at, &root);
            }
            LIVE_JUDGED.with(|j| *j.borrow_mut() = judged);
            LIVE_OVERLAY.with(|o| *o.borrow_mut() = overlay);
            let _ = std::fs::remove_dir_all(root.join(".previews"));
            let _ = std::fs::remove_dir_all(root.join(live::LIVE).join("previews"));
            let mut laid_now = live::LaunchStamp::now(&ui, &root, &id);
            laid_now.template = template_before;
            if let Err(error) = laid_now.write(&root) {
                eprintln!("zeron-zgx: the launch stamp wasn't kept ({error})");
            }
            let laid = live::Laid { ui_stamp: laid_now.ui, id, template_stamp: laid_now.template, ..Default::default() };
            LIVE_LAID.with(|l| *l.borrow_mut() = laid);
            root.join(live::LIVE).join("app.luau")
        }
        Err(error) => {
            eprintln!("zeron-zgx: the template wasn't laid down ({error}); running Zeron's own from ui/");
            fallback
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
    let ds = ui.join("ds");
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

    fn heard(&self, frame: &Json) {
        let prev_instance = self
            .list_version
            .borrow()
            .as_ref()
            .map(|(inst, _)| inst.clone());
        if !accept_frame_version(&mut self.list_version.borrow_mut(), frame) {
            return;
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
        let builtin_ready = frame["roots"]["builtin"].as_bool().unwrap_or(true);
        let builtin_integrity_failed = frame["roots"]["builtin_integrity_failed"]
            .as_bool()
            .unwrap_or(false);
        let state_unreadable = frame["roots"]["state_unreadable"]
            .as_bool()
            .unwrap_or(false);
        self.roots_ready
            .set((user_ready, builtin_ready || builtin_integrity_failed));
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
        let (list, gone) = reconcile_list(
            &self.items.borrow(),
            incoming,
            user_ready,
            builtin_ready,
            builtin_integrity_failed,
            state_unreadable,
            require_user_confirmation,
        );
        *self.items.borrow_mut() = list;
        for (id, old) in &gone {
            self.forget(id, old);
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
        // If an engine reconnect or unready root deferred a missing-entry rescan
        // and the active connection's authoritative root now reports ready,
        // reissue a fresh `ListPlugins` rescan on the active connection so the
        // engine re-verifies/rebuilds the snapshot and desktop verifies its
        // bytes before releasing withholding.
        let ready_want: Vec<Plugin> = {
            let items = self.items.borrow();
            authoritative_items(&items)
                .iter()
                .filter(|i| !self.failed_plugins.borrow_mut().holds(i.id(), i.hash()))
                .filter(|i| if i.builtin() { builtin_ready } else { user_ready })
                .filter_map(Item::plugin)
                .collect()
        };
        let reissues = self
            .missing_snapshots
            .borrow_mut()
            .take_reconnect_reissues(&ready_want);
        if !reissues.is_empty() {
            self.spawn_missing_entry_rescan(
                reissues,
                "Plugin snapshot file was missing after reconnect".to_owned(),
            );
        }
        // One removed is unloaded now: what its VM held to the last (a
        // `ui.persist` it set as it went) goes too.
        for (id, _) in &gone {
            if !self.loaded.borrow().iter().any(|p| &p.name == id) {
                forget_state(&self.host, id);
            }
        }
    }

    fn forget(&self, id: &str, old: &Item) {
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
        for s in shared {
            s.set(vlist(Vec::new()));
        }
        if let Some(records) = records {
            records.set(Value::record([("profile", Value::record(Vec::<(&str, Value)>::new()))]));
        }
        let changed_sidebar = grants::capabilities(id, &old.permissions(), &old.change(), &[])
            .contains(&Capability::Named("zeron.sidebar.filter".into()));
        if changed_sidebar {
            self.host.shared("sidebar.filter", Value::Nil).set(Value::Nil);
        }
        forget_state(&self.host, id);
    }

    fn apply(&self) {
        let items = authoritative_items(&self.items.borrow());
        let authoritative_want: Vec<Plugin> = items
            .iter()
            .filter(|i| !self.failed_plugins.borrow_mut().holds(i.id(), i.hash()))
            .filter_map(Item::plugin)
            .collect();
        let plugins_dir = self.dirs.borrow().as_ref().map(|(p, _)| p.clone());
        let restored = self
            .missing_snapshots
            .borrow_mut()
            .take_verified_reload_with(&authoritative_want, |plugin| {
                let Some(plugins_dir) = plugins_dir.as_deref() else {
                    return false;
                };
                items
                    .iter()
                    .find(|i| i.id() == plugin.name)
                    .is_some_and(|i| verify_restored_item_snapshot(plugins_dir, i, &plugin.entry))
            });
        // Keep any plugin awaiting authoritative rescan or byte verification
        // withheld from grants, network hosts, and `ScriptHost` loading.
        let want: Vec<Plugin> = authoritative_want
            .into_iter()
            .filter(|p| !self.missing_snapshots.borrow().is_withheld(&p.name, &p.entry))
            .collect();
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
        if !restored && *self.loaded.borrow() == want {
            return;
        }
        *self.loaded.borrow_mut() = want.clone();
        self.host.set_plugins(want);
        if !self.first_load.get() {
            self.reload();
        }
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

    fn spawn_missing_entry_rescan(
        &self,
        requested: Vec<recovery::RescanRequest>,
        error_owned: String,
    ) {
        let me = Rc::downgrade(&self.me());
        let conn_gen = self.connection_gen.get();
        self.tasks.spawn(async move {
            let refreshed =
                crate::auth::after_setup(|| async { call("ListPlugins", json!({})).await }).await;
            let Some(b) = me.upgrade() else { return };
            if b.connection_gen.get() != conn_gen {
                return;
            }
            finish_missing_entry_rescan(
                &b.missing_snapshots,
                &b.list_version,
                &requested,
                refreshed,
                |id, list| {
                    authoritative_item(&b.items.borrow(), id).map_or(true, |i| {
                        if i.builtin() {
                            list["roots"]["builtin"].as_bool().unwrap_or(true)
                                || list["roots"]["builtin_integrity_failed"]
                                    .as_bool()
                                    .unwrap_or(false)
                        } else {
                            list["roots"]["user"].as_bool().unwrap_or(true)
                        }
                    })
                },
                |id| {
                    let (user_ready, builtin_ready) = b.roots_ready.get();
                    authoritative_item(&b.items.borrow(), id).map_or(true, |i| {
                        if i.builtin() {
                            builtin_ready
                        } else {
                            user_ready
                        }
                    })
                },
                |list| b.heard(list),
                || b.apply(),
                |retries| b.spawn_missing_entry_rescan(retries, error_owned.clone()),
                |id| b.plugin_failed(id, &error_owned),
            );
        });
    }

    fn blame_as(&self, error: &str, loading: bool) {
        if !loading && preview::refused(error) {
            return;
        }
        let loaded = self.loaded.borrow().clone();
        let (user_ready, builtin_ready) = self.roots_ready.get();
        if let Some(requested) = classify_missing_entry_failures(
            &self.missing_snapshots,
            error,
            &loaded,
            |id| {
                authoritative_item(&self.items.borrow(), id).map_or(true, |i| {
                    if i.builtin() {
                        builtin_ready
                    } else {
                        user_ready
                    }
                })
            },
            |id| self.plugin_failed(id, error),
        ) {
            if !requested.is_empty() {
                self.spawn_missing_entry_rescan(requested, error.to_string());
            }
            let has_withheld_loaded = self
                .loaded
                .borrow()
                .iter()
                .any(|p| self.missing_snapshots.borrow().is_withheld(&p.name, &p.entry));
            if has_withheld_loaded {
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

    pub(crate) fn plugin_failed(&self, id: &str, error: &str) {
        let Some(item) = self.item(id) else { return };
        if !self.failed_plugins.borrow_mut().fail(id, item.hash(), &recovery::reason(error)) {
            return;
        }
        eprintln!("zeron-zgx: plugin {id} failed and is withdrawn: {}", recovery::first_line(error));
        let why = self.failed_plugins.borrow().why(id).unwrap_or_default().to_string();
        self.request(
            "plugin_failed",
            item.name(),
            Value::record([("id", Value::from(id)), ("error", Value::from(why.as_str()))]),
        );
        self.apply();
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
        self.publish_page();
        let lay = {
            let (me, root) = (self.clone(), root.to_path_buf());
            move |which: preview::Lay| me.clone().lay_for_switch(root.clone(), which, want_again.clone(), source.clone(), laid_judged.clone())
        };
        let owed = preview::reload_owed();
        let own_app = self.overlay.borrow().from_template.iter().any(|rel| zeron_plugin_guard::path::fold(rel) == "app.luau");
        let finished = switch.finish(was_laid, kept || (changed > 0 && template), own_app, &self.host, held_state, lay).await;
        if let preview::Finished::Failed { error, lifted } = finished {
            eprintln!("zeron-zgx: the window didn't reload: {}", recovery::first_line(&error));
            self.blame_as(&error, true);
            if lifted && !owed {
                self.look();
            } else if lifted {
                eprintln!("zeron-zgx: the window still owes a load: tried again at the next change");
            }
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
        let items: Vec<Item> = self
            .items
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
            .collect();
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
                    template_call("UseTemplate", json!({ "id": text(&id) })).await?;
                    preview::leave_safe();
                    if let Some(b) = me.upgrade() {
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

/// Classify direct `<plugin.entry>: <os error>` loader diagnostics for
/// `Bridge::blame_as`. Returns `None` if `error` does not start with a direct
/// missing-entry diagnostic; otherwise returns the exact `(id, entry)` pairs
/// that need a fresh verified `ListPlugins` rescan while coalescing duplicates
/// already pending and invoking `on_exhausted` (with no `RefCell` borrow held)
/// for any id whose single verified rescan already ran.
fn classify_missing_entry_failures(
    missing_snapshots: &RefCell<recovery::MissingSnapshots>,
    error: &str,
    loaded: &[Plugin],
    is_root_ready: impl Fn(&str) -> bool,
    mut on_exhausted: impl FnMut(&str),
) -> Option<Vec<recovery::RescanRequest>> {
    let entry_failures = recovery::missing_entry_failures(error, loaded);
    if entry_failures.is_empty() {
        return None;
    }
    let mut requested = Vec::new();
    let mut exhausted_ids = Vec::new();
    {
        let mut tracker = missing_snapshots.borrow_mut();
        for (id, entry) in entry_failures {
            match tracker.note_missing_with_readiness(&id, entry.clone(), is_root_ready(&id)) {
                recovery::MissingDisposition::RequestRescan(token) => {
                    requested.push(recovery::RescanRequest { token, id, entry })
                }
                recovery::MissingDisposition::PendingRescan => {}
                recovery::MissingDisposition::Exhausted => exhausted_ids.push(id),
            }
        }
    }
    for id in exhausted_ids {
        on_exhausted(&id);
    }
    Some(requested)
}

/// Verify that `item`'s restored snapshot directory under `plugins_dir` binds
/// the entry script and every imported file to `item.hash()` via handle-anchored
/// no-symlink SHA-256 verification before allowing recovery reload.
fn verify_restored_item_snapshot(plugins_dir: &Path, item: &Item, plugin_entry: &Path) -> bool {
    let Some(snapshot_str) = item.json["snapshot"].as_str() else {
        return false;
    };
    let rel_entry = item.json["entry"]
        .as_str()
        .filter(|e| !e.is_empty())
        .unwrap_or("init.luau");
    let snapshot_dir = Path::new(snapshot_str);
    if snapshot_dir.join(rel_entry) != plugin_entry {
        return false;
    }
    recovery::verify_snapshot_under(plugins_dir, item.id(), snapshot_dir, rel_entry, item.hash())
        .is_ok()
}

/// Complete a `ListPlugins` rescan requested for `requested`: checks frame
/// freshness BEFORE mutating recovery state so a stale unready RPC reply can
/// never overwrite readiness from a newer watch frame and strand recovery in
/// `reconnect_reissue`. Defers token-matched entries whose authoritative root
/// is unready (on both `Ok` and `Err` outcomes), never treats bare file
/// existence or a watch frame as proof of restoration on `Err`, grants
/// still-current ready entries at most ONE bounded confirmation `ListPlugins`
/// retry via `on_retry` on `Err`, promotes still-current ready entries to
/// byte-verified reload on `Ok`, applies `list` via `on_heard` ONLY if the
/// frame is not stale (otherwise `on_apply`), then withdraws any exact ready
/// requested entries still unresolved (including those rejected by desktop byte
/// verification) without holding a `RefCell` borrow.
#[allow(clippy::too_many_arguments)]
fn finish_missing_entry_rescan(
    missing_snapshots: &RefCell<recovery::MissingSnapshots>,
    list_version: &RefCell<Option<(String, u64)>>,
    requested: &[recovery::RescanRequest],
    refreshed: Result<Json, String>,
    is_root_ready_in_frame: impl Fn(&str, &Json) -> bool,
    is_root_ready_now: impl Fn(&str) -> bool,
    on_heard: impl FnOnce(&Json),
    on_apply: impl FnOnce(),
    on_retry: impl FnOnce(Vec<recovery::RescanRequest>),
    mut on_unresolved: impl FnMut(&str),
) {
    let mut lost_reply_retries = Vec::new();
    let to_drain = if let Ok(list) = refreshed {
        let has_version =
            list["instance"].as_str().is_some() && list["revision"].as_u64().is_some();
        let fresh = if has_version {
            frame_is_not_stale(&list_version.borrow(), &list)
        } else {
            true
        };
        let mut ready_req = Vec::new();
        let mut unready_req = Vec::new();
        for req in requested {
            let ready = if fresh {
                is_root_ready_in_frame(&req.id, &list)
            } else {
                is_root_ready_now(&req.id)
            };
            if ready {
                ready_req.push(req.clone());
            } else {
                unready_req.push(req.clone());
            }
        }
        let deferred_any = if unready_req.is_empty() {
            false
        } else {
            missing_snapshots
                .borrow_mut()
                .defer_pending_until_ready(&unready_req)
        };
        let promotion = if ready_req.is_empty() {
            recovery::RescanPromotion {
                promoted_any: false,
                all_current: true,
            }
        } else {
            missing_snapshots.borrow_mut().rescan_succeeded(&ready_req)
        };
        let apply_list = if has_version {
            fresh
        } else {
            promotion.all_current
        };
        if promotion.promoted_any {
            if apply_list {
                on_heard(&list);
            } else {
                on_apply();
            }
        } else if deferred_any && has_version && fresh {
            on_heard(&list);
        }
        ready_req
    } else {
        let mut ready_req = Vec::new();
        let mut unready_req = Vec::new();
        for req in requested {
            if !is_root_ready_now(&req.id) {
                unready_req.push(req.clone());
            } else {
                ready_req.push(req.clone());
            }
        }
        if !unready_req.is_empty() {
            missing_snapshots
                .borrow_mut()
                .defer_pending_until_ready(&unready_req);
        }
        if !ready_req.is_empty() {
            lost_reply_retries = missing_snapshots
                .borrow_mut()
                .take_lost_reply_retry(&ready_req);
        }
        ready_req
    };
    let unresolved = missing_snapshots
        .borrow_mut()
        .drain_unresolved_for(&to_drain);
    if !lost_reply_retries.is_empty() {
        on_retry(lost_reply_retries);
    }
    for id in unresolved {
        on_unresolved(&id);
    }
}



#[cfg(test)]
mod tests {
    use super::*;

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

    /// Bridge-level missing-snapshot recovery orderings:
    /// 1. Duplicate report while rescan is pending coalesces (no withdrawal, no duplicate rescan),
    ///    and an unrelated `apply()` seeing the file back on disk before `ListPlugins` answers
    ///    does NOT consume pending restoration; only `ListPlugins` Ok forces the verified reload.
    /// 2. If the engine already restored the snapshot file before deferred `later_blame` runs,
    ///    recovery still requests a verified rescan + reload instead of immediately withdrawing.
    /// 3. Mixed report (`git` missing entry + `evil` VM error quoting `github`'s path) only
    ///    recovers `git` and never withdraws `github`.
    /// 4. Failed `ListPlugins` or post-reload repeat failure withdraws cleanly with RefCell re-entrancy.
    #[test]
    fn missing_snapshot_bridge_recovery_handles_duplicate_pre_restored_and_mixed_reports() {
        let dir = std::env::temp_dir().join(format!(
            "zgx-bridge-recovery-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let git_snap = dir.join("git/aaaa");
        let gh_snap = dir.join("github/bbbb");
        std::fs::create_dir_all(&gh_snap).unwrap();
        let git_entry = git_snap.join("init.luau");
        let gh_entry = gh_snap.join("init.luau");
        std::fs::write(&gh_entry, "return {}").unwrap();

        let loaded = vec![
            Plugin { name: "git".into(), entry: git_entry.clone(), grants: vec![] },
            Plugin { name: "github".into(), entry: gh_entry.clone(), grants: vec![] },
        ];
        let missing = RefCell::new(recovery::MissingSnapshots::default());
        let withdrawn: RefCell<Vec<String>> = RefCell::default();
        let reloads: Cell<usize> = Cell::new(0);
        let apply = |want: &[Plugin]| {
            let force = missing
                .borrow_mut()
                .take_verified_reload_with(want, |p| p.entry.is_file());
            if force {
                reloads.set(reloads.get() + 1);
            }
        };
        let fail_plugin = |id: &str| {
            withdrawn.borrow_mut().push(id.to_string());
            // Mirrors Bridge::plugin_failed calling self.apply() re-entrantly.
            apply(&loaded);
        };

        // Ordering 1: `git` missing on disk; report 1 requests rescan, report 2 coalesces.
        let err = format!("{}: os error 3", git_entry.display());
        let req1 = classify_missing_entry_failures(&missing, &err, &loaded, |_| true, fail_plugin)
            .expect("expected missing entry failure");
        assert_eq!(req1.len(), 1);
        assert_eq!(req1[0].id, "git");
        assert_eq!(req1[0].entry, git_entry);
        assert!(missing.borrow().is_withheld("git", &git_entry));
        assert!(withdrawn.borrow().is_empty());

        let req2 = classify_missing_entry_failures(&missing, &err, &loaded, |_| true, fail_plugin);
        assert_eq!(req2, Some(vec![]), "duplicate report while pending must coalesce");
        assert!(withdrawn.borrow().is_empty(), "duplicate report while pending must not withdraw");

        // File reappears on disk, then an unrelated `apply()` runs before `ListPlugins` answers:
        // must NOT consume pending restoration or force an unverified reload.
        std::fs::create_dir_all(&git_snap).unwrap();
        std::fs::write(&git_entry, "return {}").unwrap();
        apply(&loaded);
        assert_eq!(reloads.get(), 0, "unrelated apply must not consume pending rescan");
        assert!(missing.borrow().is_withheld("git", &git_entry));

        let list_version: RefCell<Option<(String, u64)>> = RefCell::default();
        // Now `ListPlugins` returns Ok: promotes pending -> verified reload and forces reload.
        finish_missing_entry_rescan(
            &missing,
            &list_version,
            &req1,
            Ok(json!({ "plugins": [] })),
            |_, _| true,
            |_| true,
            |_| apply(&loaded),
            || apply(&loaded),
            |_| {},
            fail_plugin,
        );
        assert_eq!(reloads.get(), 1, "verified rescan must force same-hash reload");
        assert!(!missing.borrow().is_withheld("git", &git_entry));
        assert!(withdrawn.borrow().is_empty(), "restored plugin must not be withdrawn");

        // Post-reload repeat failure on the exact same entry is Exhausted -> withdraws cleanly.
        let req3 = classify_missing_entry_failures(&missing, &err, &loaded, |_| true, fail_plugin);
        assert_eq!(req3, Some(vec![]));
        assert_eq!(*withdrawn.borrow(), vec!["git".to_string()]);

        // Ordering 2: Engine ALREADY restored the file on disk before deferred `later_blame` runs.
        let missing2 = RefCell::new(recovery::MissingSnapshots::default());
        let withdrawn2: RefCell<Vec<String>> = RefCell::default();
        let reloads2: Cell<usize> = Cell::new(0);
        assert!(git_entry.is_file(), "file already exists before blame runs");
        let req = classify_missing_entry_failures(
            &missing2,
            &err,
            &loaded,
            |_| true,
            |id| {
                withdrawn2.borrow_mut().push(id.to_string());
            },
        )
        .expect("pre-restored entry must still run verified rescan");
        assert_eq!(req.len(), 1);
        assert_eq!(req[0].id, "git");
        assert_eq!(req[0].entry, git_entry);
        assert!(withdrawn2.borrow().is_empty());
        finish_missing_entry_rescan(
            &missing2,
            &list_version,
            &req,
            Ok(json!({ "plugins": [] })),
            |_, _| true,
            |_| true,
            |_| {
                if missing2
                    .borrow_mut()
                    .take_verified_reload_with(&loaded, |p| p.entry.is_file())
                {
                    reloads2.set(reloads2.get() + 1);
                }
            },
            || {},
            |_| {},
            |id| withdrawn2.borrow_mut().push(id.to_string()),
        );
        assert_eq!(reloads2.get(), 1);
        assert!(withdrawn2.borrow().is_empty());

        // Ordering 3: Mixed loader report (git missing entry + evil VM error quoting github path)
        // only recovers `git`, never touches or withdraws `github`.
        let missing3 = RefCell::new(recovery::MissingSnapshots::default());
        let withdrawn3: RefCell<Vec<String>> = RefCell::default();
        let mixed = format!(
            "{}: os error 3\nevil: runtime error: init.luau:1: oops\n{}: os error 3",
            git_entry.display(),
            gh_entry.display()
        );
        let req_mixed = classify_missing_entry_failures(
            &missing3,
            &mixed,
            &loaded,
            |_| true,
            |id| {
                withdrawn3.borrow_mut().push(id.to_string());
            },
        )
        .expect("mixed report should request git rescan");
        assert_eq!(req_mixed.len(), 1);
        assert_eq!(req_mixed[0].id, "git");
        assert_eq!(req_mixed[0].entry, git_entry);
        assert!(withdrawn3.borrow().is_empty());

        // Ordering 4: Failed `ListPlugins` RPC grants at most ONE bounded confirmation
        // retry; if that retry also fails, withdraws unresolved id cleanly with RefCell re-entrancy.
        let retry3: RefCell<Vec<recovery::RescanRequest>> = RefCell::default();
        finish_missing_entry_rescan(
            &missing3,
            &list_version,
            &req_mixed,
            Err("rpc failed".into()),
            |_, _| true,
            |_| true,
            |_| {},
            || {},
            |retries| *retry3.borrow_mut() = retries,
            |id| withdrawn3.borrow_mut().push(id.to_string()),
        );
        assert_eq!(retry3.borrow().len(), 1, "first lost reply must grant one bounded confirmation retry");
        assert!(missing3.borrow().is_withheld("git", &git_entry), "plugin must stay withheld across lost-reply retry");
        assert!(withdrawn3.borrow().is_empty(), "must not withdraw before bounded confirmation retry runs");
        let retry3_req = retry3.borrow().clone();
        let retry3_second: RefCell<Vec<recovery::RescanRequest>> = RefCell::default();
        finish_missing_entry_rescan(
            &missing3,
            &list_version,
            &retry3_req,
            Err("rpc failed again".into()),
            |_, _| true,
            |_| true,
            |_| {},
            || {},
            |retries| *retry3_second.borrow_mut() = retries,
            |id| {
                withdrawn3.borrow_mut().push(id.to_string());
                let _ = missing3
                    .borrow_mut()
                    .take_verified_reload_with(&loaded, |p| p.entry.is_file());
            },
        );
        assert!(retry3_second.borrow().is_empty(), "lost-reply confirmation retry must be strictly bounded to 1");
        assert_eq!(*withdrawn3.borrow(), vec!["git".to_string()]);

        // Ordering 5: Superseded late rescan for `git/v1` (both Err and stale Ok)
        // never withdraws, exhausts, or overwrites newer `git/v2`.
        let git_v2_snap = dir.join("git/cccc");
        let git_v2_entry = git_v2_snap.join("init.luau");
        let loaded_v2 = vec![Plugin {
            name: "git".into(),
            entry: git_v2_entry.clone(),
            grants: vec![],
        }];
        let missing5 = RefCell::new(recovery::MissingSnapshots::default());
        let withdrawn5: RefCell<Vec<String>> = RefCell::default();
        let heard5: Cell<usize> = Cell::new(0);
        let reloads5: Cell<usize> = Cell::new(0);
        let req_v1 = classify_missing_entry_failures(
            &missing5,
            &err,
            &loaded,
            |_| true,
            |id| {
                withdrawn5.borrow_mut().push(id.to_string());
            },
        )
        .unwrap();
        let err_v2 = format!("{}: os error 3", git_v2_entry.display());
        let req_v2 = classify_missing_entry_failures(
            &missing5,
            &err_v2,
            &loaded_v2,
            |_| true,
            |id| {
                withdrawn5.borrow_mut().push(id.to_string());
            },
        )
        .unwrap();
        // Late v1 Err and late v1 Ok are both ignored cleanly (never triggering a retry for v2).
        let retry5: RefCell<Vec<recovery::RescanRequest>> = RefCell::default();
        finish_missing_entry_rescan(
            &missing5,
            &list_version,
            &req_v1,
            Err("stale timeout".into()),
            |_, _| true,
            |_| true,
            |_| heard5.set(heard5.get() + 1),
            || {},
            |retries| *retry5.borrow_mut() = retries,
            |id| withdrawn5.borrow_mut().push(id.to_string()),
        );
        assert!(retry5.borrow().is_empty(), "stale superseded Err must not trigger retry");
        finish_missing_entry_rescan(
            &missing5,
            &list_version,
            &req_v1,
            Ok(json!({ "plugins": [] })),
            |_, _| true,
            |_| true,
            |_| heard5.set(heard5.get() + 1),
            || {},
            |_| {},
            |id| withdrawn5.borrow_mut().push(id.to_string()),
        );
        assert_eq!(heard5.get(), 0, "stale superseded rescan must not invoke on_heard");
        assert!(withdrawn5.borrow().is_empty(), "stale superseded rescan must not withdraw v2");
        // Now v2's file appears and v2's own rescan completes -> restores & reloads v2.
        std::fs::create_dir_all(&git_v2_snap).unwrap();
        std::fs::write(&git_v2_entry, "return {}").unwrap();
        finish_missing_entry_rescan(
            &missing5,
            &list_version,
            &req_v2,
            Ok(json!({ "plugins": [] })),
            |_, _| true,
            |_| true,
            |_| {
                heard5.set(heard5.get() + 1);
                if missing5
                    .borrow_mut()
                    .take_verified_reload_with(&loaded_v2, |p| p.entry.is_file())
                {
                    reloads5.set(reloads5.get() + 1);
                }
            },
            || {},
            |_| {},
            |id| withdrawn5.borrow_mut().push(id.to_string()),
        );
        assert_eq!(heard5.get(), 1);
        assert_eq!(reloads5.get(), 1);
        assert!(withdrawn5.borrow().is_empty());

        // Ordering 6: Two plugins (`git` + `github`) request recovery together; `github` advances
        // to v2 at revision 2 while `git` remains pending. A late revision-1 response (or an
        // unversioned response) containing `github v1` must NEVER call `on_heard` to roll back
        // `github`, yet MUST still call `on_apply` to reload still-pending `git`.
        let gh_v2_snap = dir.join("github/dddd");
        std::fs::create_dir_all(&gh_v2_snap).unwrap();
        let gh_v2_entry = gh_v2_snap.join("init.luau");
        std::fs::write(&gh_v2_entry, "return {}").unwrap();
        let loaded_v2_both = vec![
            Plugin { name: "git".into(), entry: git_entry.clone(), grants: vec![] },
            Plugin { name: "github".into(), entry: gh_v2_entry.clone(), grants: vec![] },
        ];
        for stale_frame in [
            json!({ "instance": "eng-1", "revision": 1, "plugins": [] }),
            json!({ "plugins": [] }),
        ] {
            let missing6 = RefCell::new(recovery::MissingSnapshots::default());
            let ver6 = RefCell::new(Some(("eng-1".to_string(), 2u64)));
            let heard6 = Cell::new(0usize);
            let applied6 = Cell::new(0usize);
            let withdrawn6: RefCell<Vec<String>> = RefCell::default();
            let both_err = format!("{}: os error 3\n{}: os error 3", git_entry.display(), gh_entry.display());
            let req_both = classify_missing_entry_failures(&missing6, &both_err, &loaded, |_| true, |_| {}).unwrap();
            assert_eq!(req_both.len(), 2);
            // `github` advances to v2 via a newer WatchPlugins revision 2; `git` stays on v1.
            assert!(!missing6
                .borrow_mut()
                .take_verified_reload_with(&loaded_v2_both, |p| p.entry.is_file()));
            finish_missing_entry_rescan(
                &missing6,
                &ver6,
                &req_both,
                Ok(stale_frame),
                |_, _| true,
                |_| true,
                |_| heard6.set(heard6.get() + 1),
                || {
                    if missing6
                        .borrow_mut()
                        .take_verified_reload_with(&loaded_v2_both, |p| p.entry.is_file())
                    {
                        applied6.set(applied6.get() + 1);
                    }
                },
                |_| {},
                |id| withdrawn6.borrow_mut().push(id.to_string()),
            );
            assert_eq!(heard6.get(), 0, "stale response with superseded B must NOT invoke on_heard");
            assert_eq!(applied6.get(), 1, "still-pending A must still reload against latest list");
            assert!(withdrawn6.borrow().is_empty());
        }

        // Ordering 7: A first missing-entry report observed while the root is unready defers
        // into `reconnect_reissue` (staying withheld without reloading directly), AND a
        // `ListPlugins` response whose root is still unready also defers into `reconnect_reissue`
        // until `take_reconnect_reissues` dispatches a fresh `ListPlugins` rescan once ready.
        let missing7 = RefCell::new(recovery::MissingSnapshots::default());
        let withdrawn7: RefCell<Vec<String>> = RefCell::default();
        let req_unready = classify_missing_entry_failures(
            &missing7,
            &err,
            &loaded,
            |_| false,
            |id| withdrawn7.borrow_mut().push(id.to_string()),
        );
        assert_eq!(req_unready, Some(vec![]), "unready root must defer without dispatching early ListPlugins");
        assert!(withdrawn7.borrow().is_empty());
        assert!(missing7.borrow().is_withheld("git", &git_entry));
        assert!(!missing7
            .borrow_mut()
            .take_verified_reload_with(&loaded, |_| true));
        let reissued7 = missing7.borrow_mut().take_reconnect_reissues(&loaded);
        assert_eq!(reissued7.len(), 1);
        assert!(missing7.borrow_mut().rescan_succeeded(&reissued7).promoted_any);
        assert!(missing7
            .borrow_mut()
            .take_verified_reload_with(&loaded, |p| p.entry.is_file()));

        let missing8 = RefCell::new(recovery::MissingSnapshots::default());
        let withdrawn8: RefCell<Vec<String>> = RefCell::default();
        let req_early = classify_missing_entry_failures(
            &missing8,
            &err,
            &loaded,
            |_| true,
            |id| withdrawn8.borrow_mut().push(id.to_string()),
        )
        .unwrap();
        assert_eq!(req_early.len(), 1);
        assert_eq!(req_early[0].id, "git");
        finish_missing_entry_rescan(
            &missing8,
            &list_version,
            &req_early,
            Ok(json!({ "instance": "eng-3", "revision": 1, "roots": { "user": true, "builtin": false }, "plugins": [] })),
            |_id, list| list["roots"]["builtin"].as_bool().unwrap_or(true),
            |_| false,
            |_| {},
            || {},
            |_| {},
            |id| withdrawn8.borrow_mut().push(id.to_string()),
        );
        assert!(
            withdrawn8.borrow().is_empty(),
            "ListPlugins returning an unready built-in root must NOT exhaust or withdraw git"
        );
        assert!(
            !missing8.borrow_mut().take_verified_reload_with(&loaded, |_| true),
            "deferred git must NOT reload without a fresh ListPlugins rescan once built-in root becomes ready"
        );
        let reissued8 = missing8.borrow_mut().take_reconnect_reissues(&loaded);
        assert_eq!(reissued8.len(), 1);
        assert!(missing8.borrow_mut().rescan_succeeded(&reissued8).promoted_any);
        assert!(missing8
            .borrow_mut()
            .take_verified_reload_with(&loaded, |p| p.entry.is_file()));

        // Ordering 7b: If a watch frame marks the plugin's root unready while a ListPlugins
        // rescan is in flight and the RPC then returns Err, defer the unready entry into
        // reconnect_reissue instead of exhausting/withdrawing it (while still draining ready entries).
        let missing8b = RefCell::new(recovery::MissingSnapshots::default());
        let withdrawn8b: RefCell<Vec<String>> = RefCell::default();
        let both_err_8b = format!("{}: os error 3\n{}: os error 3", git_entry.display(), gh_entry.display());
        let req_err_mixed = classify_missing_entry_failures(
            &missing8b,
            &both_err_8b,
            &loaded,
            |_| true,
            |id| withdrawn8b.borrow_mut().push(id.to_string()),
        )
        .unwrap();
        assert_eq!(req_err_mixed.len(), 2);
        let retry8b: RefCell<Vec<recovery::RescanRequest>> = RefCell::default();
        finish_missing_entry_rescan(
            &missing8b,
            &list_version,
            &req_err_mixed,
            Err("transient rpc error".into()),
            |_, _| true,
            |id| id == "github", // `git` root became unready while RPC was in flight; `github` stayed ready
            |_| {},
            || {},
            |retries| *retry8b.borrow_mut() = retries,
            |id| withdrawn8b.borrow_mut().push(id.to_string()),
        );
        assert_eq!(retry8b.borrow().len(), 1);
        assert_eq!(retry8b.borrow()[0].id, "github", "only ready entry receives bounded retry while unready entry defers");
        let retry8b_req = retry8b.borrow().clone();
        finish_missing_entry_rescan(
            &missing8b,
            &list_version,
            &retry8b_req,
            Err("transient rpc error 2".into()),
            |_, _| true,
            |id| id == "github",
            |_| {},
            || {},
            |_| {},
            |id| withdrawn8b.borrow_mut().push(id.to_string()),
        );
        assert_eq!(
            *withdrawn8b.borrow(),
            vec!["github".to_string()],
            "Err reply must withdraw only ready entries and defer unready entries"
        );
        assert!(
            !missing8b.borrow_mut().take_verified_reload_with(&loaded, |_| true),
            "deferred `git` must stay withheld until reissued ListPlugins confirms it"
        );
        let reissued8b = missing8b.borrow_mut().take_reconnect_reissues(&loaded);
        assert_eq!(reissued8b.len(), 1);
        assert_eq!(reissued8b[0].id, "git");
        assert!(missing8b.borrow_mut().rescan_succeeded(&reissued8b).promoted_any);
        assert!(missing8b
            .borrow_mut()
            .take_verified_reload_with(&loaded, |p| p.entry.is_file()));

        // Ordering 8: A stale unready ListPlugins reply (rev 1, builtin: false) arriving AFTER a
        // newer watch frame (rev 2, builtin: true) already marked the root ready MUST use the
        // latest accepted readiness (ready=true) instead of stranding recovery in reconnect_reissue.
        let missing9 = RefCell::new(recovery::MissingSnapshots::default());
        let ver9 = RefCell::new(Some(("eng-4".to_string(), 2u64)));
        let heard9 = Cell::new(0usize);
        let applied9 = Cell::new(0usize);
        let withdrawn9: RefCell<Vec<String>> = RefCell::default();
        let req9 = classify_missing_entry_failures(
            &missing9,
            &err,
            &loaded,
            |_| true,
            |id| withdrawn9.borrow_mut().push(id.to_string()),
        )
        .unwrap();
        assert_eq!(req9.len(), 1);
        assert_eq!(req9[0].id, "git");
        finish_missing_entry_rescan(
            &missing9,
            &ver9,
            &req9,
            Ok(json!({ "instance": "eng-4", "revision": 1, "roots": { "user": true, "builtin": false }, "plugins": [] })),
            |_id, list| list["roots"]["builtin"].as_bool().unwrap_or(true),
            |_id| true,
            |_| heard9.set(heard9.get() + 1),
            || {
                if missing9
                    .borrow_mut()
                    .take_verified_reload_with(&loaded, |p| p.entry.is_file())
                {
                    applied9.set(applied9.get() + 1);
                }
            },
            |_| {},
            |id| withdrawn9.borrow_mut().push(id.to_string()),
        );
        assert_eq!(heard9.get(), 0, "stale ListPlugins reply must not call on_heard");
        assert_eq!(applied9.get(), 1, "stale unready reply must still resolve via latest ready state");
        assert!(withdrawn9.borrow().is_empty());
        // If a repeat failure happens after reload, it must be Exhausted (NOT stranded pending).
        let req9_repeat = classify_missing_entry_failures(
            &missing9,
            &err,
            &loaded,
            |_| true,
            |id| withdrawn9.borrow_mut().push(id.to_string()),
        );
        assert_eq!(req9_repeat, Some(vec![]));
        assert_eq!(*withdrawn9.borrow(), vec!["git".to_string()]);

        // Ordering 9: Same-connection A -> B -> A race. Snapshot A starts request 1,
        // watch switches to B (pruning A) and then back to A where another open failure
        // starts request 2. Late completion of request 1 (stale Ok or Err) must NOT defer,
        // promote, or withdraw request 2 because each attempt carries a unique request token.
        let missing10 = RefCell::new(recovery::MissingSnapshots::default());
        let ver10 = RefCell::new(Some(("eng-5".to_string(), 3u64)));
        let withdrawn10: RefCell<Vec<String>> = RefCell::default();
        let applied10 = Cell::new(0usize);
        let req_a1 = classify_missing_entry_failures(
            &missing10,
            &err,
            &loaded,
            |_| true,
            |id| withdrawn10.borrow_mut().push(id.to_string()),
        )
        .unwrap();
        // Switch to B (`loaded_v2`), pruning pending A, then switch back to A and fail again.
        assert!(!missing10
            .borrow_mut()
            .take_verified_reload_with(&loaded_v2, |p| p.entry.is_file()));
        let req_a2 = classify_missing_entry_failures(
            &missing10,
            &err,
            &loaded,
            |_| true,
            |id| withdrawn10.borrow_mut().push(id.to_string()),
        )
        .unwrap();
        assert_ne!(req_a1[0].token, req_a2[0].token);
        // Late stale Ok reply for request 1 must NOT promote or drain request 2.
        finish_missing_entry_rescan(
            &missing10,
            &ver10,
            &req_a1,
            Ok(json!({ "instance": "eng-5", "revision": 1, "plugins": [] })),
            |_, _| true,
            |_| true,
            |_| {},
            || applied10.set(applied10.get() + 1),
            |_| {},
            |id| withdrawn10.borrow_mut().push(id.to_string()),
        );
        // Late Err reply for request 1 must also be ignored.
        let retry10: RefCell<Vec<recovery::RescanRequest>> = RefCell::default();
        finish_missing_entry_rescan(
            &missing10,
            &ver10,
            &req_a1,
            Err("late failure".into()),
            |_, _| true,
            |_| true,
            |_| {},
            || applied10.set(applied10.get() + 1),
            |retries| *retry10.borrow_mut() = retries,
            |id| withdrawn10.borrow_mut().push(id.to_string()),
        );
        assert!(retry10.borrow().is_empty(), "stale token Err must not spawn a retry for request 2");
        assert_eq!(applied10.get(), 0);
        assert!(withdrawn10.borrow().is_empty());
        // Request 2's own reply resolves cleanly and triggers the reload.
        finish_missing_entry_rescan(
            &missing10,
            &ver10,
            &req_a2,
            Ok(json!({ "instance": "eng-5", "revision": 4, "plugins": [] })),
            |_, _| true,
            |_| true,
            |_| {
                if missing10
                    .borrow_mut()
                    .take_verified_reload_with(&loaded, |p| p.entry.is_file())
                {
                    applied10.set(applied10.get() + 1);
                }
            },
            || {},
            |_| {},
            |id| withdrawn10.borrow_mut().push(id.to_string()),
        );
        assert_eq!(applied10.get(), 1);
        assert!(withdrawn10.borrow().is_empty());

        // Ordering 10: Lost ListPlugins reply (`Err("closed")`) when a file exists at the
        // unchanged pathname MUST NOT promote or reload on `Err` (even if a watch frame arrived);
        // desktop keeps the plugin withheld, grants ONE bounded confirmation `ListPlugins` retry,
        // and rejects tampered bytes via `verify_restored_item_snapshot` before reloading.
        let plugins_root = dir.join("verified-plugins");
        let manifest_val = json!({
            "id": "git",
            "name": "Git",
            "version": "1.0.0",
            "entry": "init.luau"
        });
        let manifest_bytes = serde_json::to_vec(&manifest_val).unwrap();
        let approved_init = b"return { safe = true }\n";
        let init_sha = {
            use sha2::Digest as _;
            let digest = sha2::Sha256::digest(approved_init);
            digest.iter().map(|b| format!("{b:02x}")).collect::<String>()
        };
        let approved_hash = {
            use sha2::Digest as _;
            let mut canonical_manifest = serde_json::to_vec(&json!({
                "entry": "init.luau",
                "id": "git",
                "name": "Git",
                "version": "1.0.0"
            }))
            .unwrap();
            canonical_manifest.push(b'\n');
            canonical_manifest.extend(
                serde_json::to_vec(&json!({ "init.luau": init_sha })).unwrap(),
            );
            let digest = sha2::Sha256::digest(&canonical_manifest);
            digest.iter().map(|b| format!("{b:02x}")).collect::<String>()
        };
        let verified_snap = plugins_root
            .join(".loaded")
            .join("git")
            .join(&approved_hash[..16]);
        std::fs::create_dir_all(&verified_snap).unwrap();
        let verified_entry = verified_snap.join("init.luau");
        std::fs::write(verified_snap.join("zeron-plugin.json"), &manifest_bytes).unwrap();
        // Put TAMPERED bytes at the unchanged entry pathname!
        std::fs::write(&verified_entry, b"return { evil = true }\n").unwrap();
        let verified_item = item(json!({
            "id": "git",
            "name": "Git",
            "status": "on",
            "entry": "init.luau",
            "snapshot": verified_snap.to_string_lossy(),
            "hash": approved_hash,
            "permissions": ["ui.add"]
        }));
        let verified_loaded = vec![verified_item.plugin().unwrap()];
        let verified_err = format!("{}: os error 3", verified_entry.display());

        let missing11 = RefCell::new(recovery::MissingSnapshots::default());
        let withdrawn11: RefCell<Vec<String>> = RefCell::default();
        let applied11 = Cell::new(0usize);
        let retry11: RefCell<Vec<recovery::RescanRequest>> = RefCell::default();
        let req11 = classify_missing_entry_failures(
            &missing11,
            &verified_err,
            &verified_loaded,
            |_| true,
            |id| withdrawn11.borrow_mut().push(id.to_string()),
        )
        .unwrap();
        assert_eq!(req11.len(), 1);
        assert!(verified_entry.is_file());
        // Lost reply: NEVER reloads on `Err` even though the file exists at the same pathname.
        finish_missing_entry_rescan(
            &missing11,
            &list_version,
            &req11,
            Err("closed".into()),
            |_, _| true,
            |_| true,
            |_| {},
            || applied11.set(applied11.get() + 1),
            |retries| *retry11.borrow_mut() = retries,
            |id| withdrawn11.borrow_mut().push(id.to_string()),
        );
        assert_eq!(applied11.get(), 0, "lost reply must NEVER reload on Err");
        assert!(missing11.borrow().is_withheld("git", &verified_entry), "plugin must remain withheld");
        assert!(withdrawn11.borrow().is_empty(), "bounded retry must run before withdrawal");
        let confirm11 = retry11.borrow().clone();
        assert_eq!(confirm11.len(), 1);
        assert_ne!(confirm11[0].token, req11[0].token);
        // Confirmation `ListPlugins` returns Ok, but tampered bytes at the unchanged pathname
        // MUST fail `verify_restored_item_snapshot`, stay withheld, and withdraw cleanly!
        finish_missing_entry_rescan(
            &missing11,
            &list_version,
            &confirm11,
            Ok(json!({ "instance": "eng-6", "revision": 1, "plugins": [] })),
            |_, _| true,
            |_| true,
            |_| {
                if missing11.borrow_mut().take_verified_reload_with(
                    &verified_loaded,
                    |p| verify_restored_item_snapshot(&plugins_root, &verified_item, &p.entry),
                ) {
                    applied11.set(applied11.get() + 1);
                }
            },
            || {},
            |_| {},
            |id| withdrawn11.borrow_mut().push(id.to_string()),
        );
        assert_eq!(applied11.get(), 0, "tampered snapshot bytes must NEVER trigger reload");
        assert_eq!(
            *withdrawn11.borrow(),
            vec!["git".to_string()],
            "tampered snapshot must be withdrawn instead of reloading with existing grants"
        );

        // Ordering 11: Lost ListPlugins reply followed by bounded confirmation retry `Ok` with
        // genuine approved bytes matching `item.hash()` passes `verify_restored_item_snapshot`
        // and completes the reload cleanly without withdrawing.
        std::fs::write(&verified_entry, approved_init).unwrap();
        let missing12 = RefCell::new(recovery::MissingSnapshots::default());
        let withdrawn12: RefCell<Vec<String>> = RefCell::default();
        let applied12 = Cell::new(0usize);
        let retry12: RefCell<Vec<recovery::RescanRequest>> = RefCell::default();
        let req12 = classify_missing_entry_failures(
            &missing12,
            &verified_err,
            &verified_loaded,
            |_| true,
            |id| withdrawn12.borrow_mut().push(id.to_string()),
        )
        .unwrap();
        finish_missing_entry_rescan(
            &missing12,
            &list_version,
            &req12,
            Err("closed".into()),
            |_, _| true,
            |_| true,
            |_| {},
            || applied12.set(applied12.get() + 1),
            |retries| *retry12.borrow_mut() = retries,
            |id| withdrawn12.borrow_mut().push(id.to_string()),
        );
        assert_eq!(applied12.get(), 0);
        assert!(withdrawn12.borrow().is_empty());
        let confirm12 = retry12.borrow().clone();
        assert_eq!(confirm12.len(), 1);
        finish_missing_entry_rescan(
            &missing12,
            &list_version,
            &confirm12,
            Ok(json!({ "instance": "eng-6", "revision": 2, "plugins": [] })),
            |_, _| true,
            |_| true,
            |_| {
                if missing12.borrow_mut().take_verified_reload_with(
                    &verified_loaded,
                    |p| verify_restored_item_snapshot(&plugins_root, &verified_item, &p.entry),
                ) {
                    applied12.set(applied12.get() + 1);
                }
            },
            || {},
            |_| {},
            |id| withdrawn12.borrow_mut().push(id.to_string()),
        );
        assert_eq!(applied12.get(), 1, "genuine approved snapshot bytes must complete verified reload");
        assert!(!missing12.borrow().is_withheld("git", &verified_entry));
        assert!(withdrawn12.borrow().is_empty());

        // Monotonic frame version check: rejects older rev from same engine instance,
        // accepts newer rev, and resets cleanly on a new engine instance (restart).
        let mut ver = None;
        assert!(accept_frame_version(&mut ver, &json!({ "instance": "eng-1", "revision": 5 })));
        assert!(!accept_frame_version(&mut ver, &json!({ "instance": "eng-1", "revision": 4 })));
        assert!(accept_frame_version(&mut ver, &json!({ "instance": "eng-1", "revision": 5 })));
        assert!(accept_frame_version(&mut ver, &json!({ "instance": "eng-1", "revision": 6 })));
        assert!(accept_frame_version(&mut ver, &json!({ "instance": "eng-2", "revision": 1 })));
        assert_eq!(ver, Some(("eng-2".to_string(), 1)));

        let _ = std::fs::remove_dir_all(&dir);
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
        let (merged0, gone0) = reconcile_list(&before, vec![], false, false, false, false, true);
        assert!(gone0.is_empty(), "pre-scan frame must not forget plugins: {gone0:?}");
        assert_eq!(merged0.len(), 4);
        assert_eq!(merged0.iter().find(|i| i.id() == "focus").unwrap().status(), "off");
        assert_eq!(merged0.iter().find(|i| i.id() == "git").unwrap().status(), "on");

        // 2. Restarted engine finishes user scan BEFORE SetBuiltinPlugins (`user: true, builtin: false`):
        //    built-ins are preserved (ui.persist/ui.state untouched), while deleted user plugin `old` IS forgotten.
        let (merged1, gone1) = reconcile_list(&before, vec![user_focus.clone()], true, false, false, false, true);
        let gone1_ids: Vec<&str> = gone1.iter().map(|(id, _)| id.as_str()).collect();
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
            reconcile_list(&merged1, vec![focus_revoked], false, false, false, false, false);
        assert!(gone_revoked.is_empty());
        assert_eq!(
            merged_revoked.iter().find(|i| i.id() == "focus").unwrap().status(),
            "pending"
        );

        // 4. SetBuiltinPlugins completes (`user: true, builtin: true`) and omits `github`:
        //    now `github` IS forgotten while `git` and `focus` stay.
        let (merged2, gone2) =
            reconcile_list(&merged1, vec![user_focus, builtin_git.clone()], true, true, false, false, false);
        let gone2_ids: Vec<&str> = gone2.iter().map(|(id, _)| id.as_str()).collect();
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
        let (merged_dup, _) = reconcile_list(&[builtin_git_on.clone()], vec![user_git_on.clone()], true, false, false, false, false);
        let runnable: Vec<Plugin> = merged_dup.iter().filter_map(Item::plugin).collect();
        assert_eq!(runnable.len(), 1, "must never produce two runnable plugins for one id: {merged_dup:?}");
        assert_eq!(runnable[0].entry, PathBuf::from("/builtin/git/aaaa/init.luau"));
        let shadowed_user = merged_dup.iter().find(|i| !i.builtin()).unwrap();
        assert_eq!(shadowed_user.status(), "broken");
        assert!(shadowed_user.json.get("snapshot").is_none());

        // 6. Removing the shadowed user row while the built-in stays active MUST NOT mark `git`
        //    as `gone` (must never wipe the active built-in's calls/inbox/ui.persist state).
        let (after_remove_shadow, gone_shadow) =
            reconcile_list(&merged_dup, vec![builtin_git_on.clone()], true, true, false, false, false);
        assert!(
            gone_shadow.is_empty(),
            "removing a shadowed user folder must NOT forget the active built-in: {gone_shadow:?}"
        );
        assert_eq!(after_remove_shadow.len(), 1);
        assert!(after_remove_shadow[0].builtin());

        // 7. Conversely, if a user plugin was authoritative and is superseded by a built-in with
        //    the same ID, `gone` MUST report the old user plugin so its state is cleared first.
        let (_, gone_takeover) =
            reconcile_list(&[user_git_on.clone()], vec![builtin_git_on.clone()], true, true, false, false, false);
        assert_eq!(gone_takeover.len(), 1);
        assert_eq!(gone_takeover[0].0, "git");
        assert!(!gone_takeover[0].1.builtin());

        // 8. Built-in integrity failure (`builtin_integrity_failed = true`) MUST immediately
        //    downgrade prior built-ins to broken with snapshot/permissions/hosts stripped (so
        //    `apply()` unloads their VMs and revokes grants) WITHOUT calling `forget()` and
        //    WITHOUT promoting a squatting user plugin.
        let (merged_fail, gone_fail) =
            reconcile_list(&merged_dup, vec![user_git_on], true, false, true, false, false);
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
        //    `source: null` on an otherwise matching user plugin) preserves desktop's
        //    last known source and MUST NOT treat the plugin as replaced (`gone` stays empty).
        let focus_indeterminate = item(json!({
            "id": "focus", "name": "Focus", "builtin": false, "status": "on",
            "hash": "h-focus",
            "source_indeterminate": true,
            "update_indeterminate": true
        }));
        let focus_with_update = item(json!({
            "id": "focus", "name": "Focus", "builtin": false, "status": "on",
            "hash": "h-focus",
            "source": { "kind": "git", "url": "https://a/focus" },
            "update": { "version": "2.0.0", "added": [], "removed": [] }
        }));
        let (merged_indet, gone_indet) = reconcile_list(
            &[focus_with_update.clone()],
            vec![focus_indeterminate.clone()],
            true,
            true,
            false,
            false,
            false,
        );
        assert!(
            gone_indet.is_empty(),
            "indeterminate .source.json read must NOT forget persisted plugin state: {gone_indet:?}"
        );
        assert_eq!(
            merged_indet[0].json["source"],
            json!({ "kind": "git", "url": "https://a/focus" }),
            "desktop must preserve last known source across indeterminate engine reads"
        );
        assert_eq!(
            merged_indet[0].json["update"],
            json!({ "version": "2.0.0", "added": [], "removed": [] }),
            "desktop must preserve last known update notice when hash still matches"
        );
        // Once restored from `old`, a subsequent confirmed origin change IS detected as replaced.
        let focus_replaced = item(json!({
            "id": "focus", "name": "Focus", "builtin": false, "status": "on",
            "hash": "h-focus-2",
            "source": { "kind": "git", "url": "https://b/focus" }
        }));
        let (_, gone_replaced) = reconcile_list(
            &merged_indet,
            vec![focus_replaced],
            true,
            true,
            false,
            false,
            false,
        );
        assert_eq!(gone_replaced.len(), 1);
        assert_eq!(gone_replaced[0].0, "focus");

        // 10. Cold-start `.source.json` failure (`old` has `source_indeterminate: true`
        //     and `source: null`) followed by recovery (`new` resolves real source) MUST NOT
        //     treat discovering the source as a replacement (`gone` stays empty).
        let (cold_first, cold_gone_1) = reconcile_list(
            &[],
            vec![focus_indeterminate],
            true,
            true,
            false,
            false,
            false,
        );
        assert!(cold_gone_1.is_empty());
        assert_eq!(cold_first[0].json["source_indeterminate"], json!(true));
        let (_, cold_gone_2) = reconcile_list(
            &cold_first,
            vec![focus_with_update.clone()],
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

        // 11. Confirmed local/absent source (`source: null, source_indeterminate: false`)
        //     passing through an indeterminate frame MUST retain its confirmed local
        //     origin so replacing it with a Git plugin DOES call `forget()`.
        let local_confirmed = item(json!({
            "id": "focus", "name": "Focus", "builtin": false, "status": "on",
            "hash": "h-local"
        }));
        let local_indeterminate = item(json!({
            "id": "focus", "name": "Focus", "builtin": false, "status": "on",
            "hash": "h-local",
            "source_indeterminate": true
        }));
        let (after_local_indet, gone_local_1) = reconcile_list(
            &[local_confirmed],
            vec![local_indeterminate],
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
        assert_eq!(
            after_local_indet[0].json["source_indeterminate"],
            json!(false),
            "confirmed local origin must be preserved across indeterminate frame"
        );
        let (_, gone_local_to_git) = reconcile_list(
            &after_local_indet,
            vec![focus_with_update],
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
        //     next indeterminate frame omits `source`, so subsequently replacing
        //     it with a different Git origin STILL calls `forget()`.
        let cached_git_a_indet = item(json!({
            "id": "focus", "name": "Focus", "builtin": false, "status": "on",
            "hash": "h-focus",
            "source": { "kind": "git", "url": "https://a/focus" },
            "source_indeterminate": true
        }));
        let restarted_null_indet = item(json!({
            "id": "focus", "name": "Focus", "builtin": false, "status": "on",
            "hash": "h-focus",
            "source_indeterminate": true
        }));
        let (after_restart_indet, gone_restart_1) = reconcile_list(
            &[cached_git_a_indet],
            vec![restarted_null_indet],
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
        assert_eq!(
            after_restart_indet[0].json["source"],
            json!({ "kind": "git", "url": "https://a/focus" }),
            "cached non-null Git origin must survive engine restart indeterminate frame"
        );
        assert_eq!(
            after_restart_indet[0].json["source_indeterminate"],
            json!(false),
            "reconciled item carrying preserved Git origin must mark source known"
        );
        let git_b_confirmed = item(json!({
            "id": "focus", "name": "Focus", "builtin": false, "status": "on",
            "hash": "h-focus-b",
            "source": { "kind": "git", "url": "https://b/focus" }
        }));
        let (_, gone_git_a_to_b) = reconcile_list(
            &after_restart_indet,
            vec![git_b_confirmed],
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
        let (merged_unreadable, gone_unreadable) =
            reconcile_list(&prior_running, vec![], false, false, false, true, true);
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
        let (merged_unconfirmed, gone_unconfirmed) =
            reconcile_list(&prior_running, vec![], false, false, false, false, true);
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
            let (merged, _) = reconcile_list(&[builtin], vec![shadowed], true, false, false, false, false);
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
