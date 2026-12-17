use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, HashMap},
    rc::Rc,
    time::{Duration, Instant},
};

use serde_json::{Value as Json, json};
use zgx_desktop::WindowContext;
use zgx_script::{ScriptHost, Shared, Value};

use crate::auth::text;
use crate::engine::{self, rpc::Watch};

const TERMINAL_COMMAND: &str = " Run it there: ";

const POLL: Duration = Duration::from_millis(1500);
const SIGN_IN_WAIT: Duration = Duration::from_secs(15 * 60);

type Outcome = &'static str;

#[derive(Clone, Copy, PartialEq)]
enum Look {
    Looking,
    Ready,
    Unavailable,
}

#[derive(Default)]
struct Login {
    generation: u64,
    failed: bool,
    waiting: bool,
    code: bool,
    login_id: Option<String>,
    target: Option<String>,
    note: Option<String>,
    command: Option<String>,
    page: Option<String>,
    pairing: Option<String>,
    provider: Option<String>,
}

#[derive(Default, Clone)]
struct SignIn {
    signed_in: bool,
    account: Option<String>,
    can_sign_out: bool,
    signing_out: bool,
    methods: Vec<Json>,
}

struct Agents {
    shared: RefCell<Vec<Shared>>,
    look: Cell<Look>,
    harnesses: RefCell<Vec<Json>>,
    accounts: RefCell<BTreeMap<String, Vec<Json>>>,
    versions: RefCell<HashMap<String, String>>,
    update_status: RefCell<HashMap<String, Update>>,
    target: RefCell<Option<String>>,
    device_accounts: RefCell<BTreeMap<String, DeviceAccounts>>,
    switch_locks: RefCell<HashMap<String, std::sync::Arc<tokio::sync::Semaphore>>>,
    device_shared: RefCell<Vec<Shared>>,
    installing: RefCell<Vec<String>>,
    logins: RefCell<HashMap<String, Login>>,
    sign_ins: RefCell<HashMap<String, SignIn>>,
    updates: RefCell<Option<Watch>>,
    wanted: Cell<bool>,
    loading: Cell<u64>,
    resets: RefCell<HashMap<String, Reset>>,
    reset_keys: RefCell<HashMap<(String, String), String>>,
    reset_generation: Cell<u64>,
    changes: RefCell<HashMap<String, u64>>,
}

const RESET_SHOWN: Duration = Duration::from_secs(5 * 60);

#[derive(Clone)]
struct Reset {
    state: &'static str,
    why: Option<&'static str>,
    credit: String,
    at: i64,
    generation: u64,
}

thread_local! {
    static REGISTRY_ICONS: RefCell<HashMap<String, String>> = RefCell::default();
    static ICONS_SHARED: RefCell<Vec<Shared>> = RefCell::default();
    static LOGINS_SHARED: RefCell<Vec<Shared>> = RefCell::default();
}

pub(crate) fn look_ahead_device(key: &str) {
    AGENTS.with(Rc::clone).watch_device(key.to_owned());
}

pub(crate) fn remember_icons(list: &[Json]) {
    remember(list.iter().filter_map(|h| Some((h["id"].as_str()?.to_owned(), h["icon"].as_str()?.to_owned()))));
}

pub(crate) fn remember_listing_icons(list: &[Json]) {
    remember(list.iter().filter_map(|a| Some((format!("acp.{}", a["id"].as_str()?), a["icon"].as_str()?.to_owned()))));
}

fn remember(found: impl Iterator<Item = (String, String)>) {
    let changed = REGISTRY_ICONS.with(|icons| {
        let mut icons = icons.borrow_mut();
        let mut changed = false;
        for (id, icon) in found {
            if id.starts_with("acp.") && !icon.is_empty() && icons.get(&id) != Some(&icon) {
                icons.insert(id, icon);
                changed = true;
            }
        }
        changed
    });
    if changed {
        ICONS_SEEN.with(|n| n.set(n.get() + 1));
        let value = icons_value();
        ICONS_SHARED.with(|shared| {
            for s in shared.borrow().iter() {
                s.set(value.clone());
            }
        });
    }
}

fn icons_value() -> Value {
    let map: serde_json::Map<String, Json> =
        REGISTRY_ICONS.with(|icons| icons.borrow().iter().map(|(k, v)| (k.clone(), json!(v))).collect());
    Value::from_json(&Json::Object(map).to_string()).unwrap_or(Value::Nil)
}

async fn learn_icons() {
    if let Ok(Json::Array(list)) = engine::get().call("ListHarnesses", json!({ "includeRegistry": true })).await {
        remember_icons(&list);
    }
    if let Ok(reply) = engine::get().call("ListAcpRegistry", json!({ "refresh": false })).await
        && let Some(list) = reply["agents"].as_array()
    {
        remember_listing_icons(list);
    }
}

thread_local! {
    static ICONS_SEEN: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

pub(crate) fn icons_generation() -> u64 {
    ICONS_SEEN.with(std::cell::Cell::get)
}

pub(crate) fn registry_icon(harness: &str) -> Option<String> {
    REGISTRY_ICONS.with(|icons| icons.borrow().get(harness).cloned())
}

thread_local! {
    static AGENTS: Rc<Agents> = Rc::new(Agents::new());
}

pub fn install(host: &ScriptHost) {
    let agents = AGENTS.with(Rc::clone);
    agents.shared.borrow_mut().push(host.shared("agents", agents.value()));
    agents.device_shared.borrow_mut().push(host.shared("agents.on_device", agents.device_value()));
    LOGINS_SHARED.with(|shared| shared.borrow_mut().push(host.shared("agents.logins", logins_value())));
    ICONS_SHARED.with(|shared| shared.borrow_mut().push(host.shared("agent_icons", icons_value())));
    if agents.shared.borrow().len() == 1 {
        let weak = Rc::downgrade(&agents);
        engine::get().spawn(async move {
            loop {
                zgx::timer::sleep(DEVICE_USAGE_POLL).await;
                let Some(agents) = weak.upgrade() else { return };
                let keys: Vec<String> = agents.device_accounts.borrow().keys().cloned().collect();
                for key in keys {
                    agents.load_device(key, true);
                }
            }
        });
        let weak = Rc::downgrade(&agents);
        engine::get().on_connect(move |rpc| {
            let closed = rpc.is_closed();
            engine::get().spawn(learn_icons());
            let Some(agents) = weak.upgrade() else { return };
            agents.watch_updates(rpc);
            if closed {
                return;
            }
            if agents.wanted.get() {
                let agents = agents.clone();
                engine::get().spawn(async move { agents.load().await });
            }
            agents.reload_watched_devices();
        });
    }

    let a = agents.clone();
    host.async_action("agents.update", move |id| {
        let params = a.addressed(json!({ "harness": text(&id) }));
        async move {
            engine::get()
                .call("ApplyHarnessUpdate", params)
                .await
                .map(|_| Value::Nil)
                .map_err(|error| engine::outcome(&error).to_string())
        }
    });
    let a = agents.clone();
    host.async_action("agents.set_update_policy", move |args| {
        let id = args.field("id").map(text).unwrap_or_default();
        let policy = args.field("policy").map(text).unwrap_or_default();
        let params = a.addressed(json!({ "harness": id, "policy": policy }));
        async move {
            if !matches!(policy.as_str(), "notify" | "auto-when-idle" | "off") {
                return Err("invalid".to_string());
            }
            engine::get()
                .call("SetHarnessUpdatePolicy", params)
                .await
                .map(|_| Value::Nil)
                .map_err(|error| engine::outcome(&error).to_string())
        }
    });
    let a = agents.clone();
    host.action("agents.target", move |id| {
        let id = text(&id);
        a.retarget(if id.is_empty() { None } else { Some(id) });
    });
    let a = agents.clone();
    host.action("agents.watch_device", move |key| a.watch_device(text(&key)));
    let a = agents.clone();
    host.action("agents.refresh_device", move |key| a.load_device(text(&key), true));
    let a = agents.clone();
    host.async_action("agents.switch_on", move |args| {
        let a = a.clone();
        let key = args.field("device").map(text).unwrap_or_default();
        let (id, account) = harness_and_account(&args);
        async move { a.switch_on(key, id, account).await.map_err(String::from) }
    });
    let a = agents.clone();
    host.action("agents.load", move |_| {
        a.wanted.set(true);
        let a = a.clone();
        engine::get().spawn(async move { a.load().await });
    });
    let a = agents.clone();
    host.async_action("agents.sign_in", move |args| {
        let a = a.clone();
        let field = |key: &str| args.field(key).map(text).filter(|m| !m.is_empty());
        let (id, method, provider) = match args.field("id") {
            Some(id) => (text(&id), field("method"), field("provider")),
            None => (text(&args), None, None),
        };
        { let allowed = crate::plugins::preview::refuse("agents.sign_in"); async move {
            allowed?;
            a.sign_in(id, method, provider).await.map_err(String::from)
        } }
    });
    let a = agents.clone();
    host.async_action("agents.add_key", move |args| {
        let a = a.clone();
        let id = args.field("id").map(text).unwrap_or_default();
        let provider = args.field("provider").map(text).unwrap_or_default();
        let key = args.field("key").map(text).unwrap_or_default();
        let name = args.field("name").map(text).filter(|n| !n.trim().is_empty());
        let base_url = args.field("baseUrl").map(text).filter(|url| !url.trim().is_empty());
        { let allowed = crate::plugins::preview::refuse("agents.add_key"); async move {
            allowed?;
            a.add_key(id, provider, key, name, base_url).await
        } }
    });
    let a = agents.clone();
    host.async_action("agents.rename", move |args| {
        let a = a.clone();
        let (id, account) = harness_and_account(&args);
        let name = args.field("name").map(text).unwrap_or_default();
        { let allowed = crate::plugins::preview::refuse("agents.rename"); async move {
            allowed?;
            a.rename(id, account, name).await
        } }
    });
    let a = agents.clone();
    host.async_action("agents.set_key", move |args| {
        let a = a.clone();
        let id = args.field("id").map(text).unwrap_or_default();
        let var = args.field("var").map(text).unwrap_or_default();
        let value = args.field("value").map(text).unwrap_or_default();
        { let allowed = crate::plugins::preview::refuse("agents.set_key"); async move { allowed?; a.set_key(id, var, value).await.map_err(String::from) } }
    });
    let a = agents.clone();
    host.action("agents.cancel", move |id| a.cancel(&text(&id)));
    let a = agents.clone();
    host.async_action("agents.sign_out", move |id| {
        let a = a.clone();
        { let allowed = crate::plugins::preview::refuse("agents.sign_out"); async move { allowed?; a.sign_out(text(&id)).await.map_err(String::from) } }
    });
    let a = agents.clone();
    host.action("agents.open_page", move |id| {
        let page = a.logins.borrow().get(&text(&id)).and_then(|l| l.page.clone());
        if let Some(page) = page.filter(|p| openable(p))
            && let Err(error) = crate::auth::open_sign_in(&page)
        {
            eprintln!("zeron-zgx: agents: the browser didn't open: {error}");
        }
    });
    let a = agents.clone();
    host.async_action("agents.complete", move |args| {
        let a = a.clone();
        let id = args.field("id").map(text).unwrap_or_default();
        let code = args.field("code").map(text).unwrap_or_default();
        async move { a.complete(id, code).await.map_err(String::from) }
    });
    let a = agents.clone();
    host.action("agents.dismiss", move |id| {
        if let Some(login) = a.logins.borrow_mut().get_mut(&text(&id)) {
            login.failed = false;
        }
        a.publish();
    });
    let a = agents.clone();
    host.async_action("agents.set_enabled", move |args| {
        let a = a.clone();
        let id = args.field("id").map(text).unwrap_or_default();
        let enabled = matches!(args.field("enabled"), Some(Value::Bool(true)));
        async move { a.set_enabled(id, enabled).await.map_err(String::from) }
    });
    let a = agents.clone();
    host.async_action("agents.switch", move |args| {
        let a = a.clone();
        let (id, account) = harness_and_account(&args);
        async move { a.account_call("ActivateAgentAccount", id, account).await.map_err(String::from) }
    });
    let a = agents.clone();
    host.async_action("agents.remove", move |args| {
        let a = a.clone();
        let (id, account) = harness_and_account(&args);
        { let allowed = crate::plugins::preview::refuse("agents.remove"); async move { allowed?; a.account_call("ForgetAgentAccount", id, account).await.map_err(String::from) } }
    });
    let a = agents.clone();
    host.async_action("agents.install", move |id| {
        let a = a.clone();
        { let allowed = crate::plugins::preview::refuse("agents.install"); async move { allowed?; a.install(text(&id)).await.map_err(String::from) } }
    });
    let a = agents.clone();
    host.action("agents.cancel_install", move |id| {
        let id = text(&id);
        a.spawn_call("CancelInstall", json!({ "harness": id }));
    });
    let a = agents.clone();
    host.async_action("agents.use_reset", move |args| {
        let a = a.clone();
        let account = args.field("account").map(text).unwrap_or_default();
        let credit = args.field("credit").map(text).unwrap_or_default();
        async move { a.use_reset(account, credit).await.map_err(String::from) }
    });
    let a = agents;
    host.action("agents.dismiss_reset", move |account| {
        let account = text(&account);
        let mut resets = a.resets.borrow_mut();
        if resets.get(&account).is_some_and(|r| r.state != "using") {
            resets.remove(&account);
            drop(resets);
            a.publish();
        }
    });
}

fn harness_and_account(args: &Value) -> (String, String) {
    (
        args.field("id").map(text).unwrap_or_default(),
        args.field("account").map(text).unwrap_or_default(),
    )
}

fn method_value(m: &Json) -> Value {
    let field = |key: &str| m[key].as_str().map_or(Value::Nil, Value::from);
    Value::record([
        ("id", field("id")),
        ("name", field("name")),
        ("description", field("description")),
        ("kind", field("kind")),
        ("var", m["vars"].get(0).and_then(Json::as_str).map_or(Value::Nil, Value::from)),
        ("link", field("link")),
    ])
}

pub(crate) fn mark(id: &str) -> Option<&'static str> {
    Some(match id {
        "claude-code" => "claude",
        "codex" => "openai",
        "cursor" => "cursor",
        "grok" => "grok",
        "devin" => "devin",
        "opencode" => "opencode",
        "pi" => "pi",
        "omp" => "omp",
        "hermes" => "hermes",
        "antigravity" => "antigravity",
        "muse" => "muse",
        _ => return None,
    })
}

pub(crate) fn glyph(id: &str) -> Option<String> {
    match mark(id) {
        Some(mark) => Some(mark.to_owned()),
        None if id.starts_with("acp.") => Some(id.to_owned()),
        None => None,
    }
}

fn harness_id(id: &str) -> Option<zeron_proto::HarnessId> {
    serde_json::from_value(json!(id)).ok()
}

#[derive(Debug, PartialEq)]
struct Group {
    provider: String,
    name: String,
    rows: Vec<usize>,
    login: Option<String>,
    key: Option<String>,
}

fn provider_groups(harness: zeron_proto::HarnessId, accounts: &[Json]) -> Vec<Group> {
    provider_groups_on(harness, accounts, false)
}

fn provider_groups_on(harness: zeron_proto::HarnessId, accounts: &[Json], cloud: bool) -> Vec<Group> {
    use zeron_proto::providers::{
        account_group_label, api_key_option, api_key_options, cloud_credentials, cloud_login_options, login_option,
        login_options,
    };
    let cloud_login = |provider: &str| {
        cloud_login_options(harness).into_iter().find(|o| o.provider == Some(provider)).map(|o| o.label.to_owned())
    };
    let mut order: Vec<String> = Vec::new();
    if cloud {
        for credential in cloud_credentials(harness) {
            if !order.iter().any(|p| p == credential.group) {
                order.push(credential.group.to_owned());
            }
        }
    } else {
        order.extend(login_options(harness).into_iter().filter_map(|o| o.provider.map(String::from)));
        for option in api_key_options(harness) {
            if !order.iter().any(|p| p == option.provider) {
                order.push(option.provider.to_owned());
            }
        }
    }
    let first = order.first().cloned().unwrap_or_default();
    let providers: Vec<String> =
        accounts.iter().map(|a| a["provider"].as_str().map(String::from).unwrap_or_else(|| first.clone())).collect();
    for provider in &providers {
        if !order.contains(provider) {
            order.push(provider.clone());
        }
    }
    order
        .into_iter()
        .map(|provider| {
            let rows: Vec<usize> = (0..accounts.len()).filter(|&i| providers[i] == provider).collect();
            let (login, key) = if cloud {
                let held: Vec<_> = cloud_credentials(harness).iter().filter(|c| c.group == provider).collect();
                let keys: Vec<_> = held.iter().filter(|c| c.vault.is_api_key()).collect();
                let signed_into = zeron_proto::providers::cloud_login_vault(harness, None);
                let only = cloud_login_options(harness)
                    .into_iter()
                    .find(|o| o.provider.is_none() && held.iter().any(|c| Some(c.vault) == signed_into))
                    .map(|o| o.label.to_owned());
                (cloud_login(&provider).or(only), keys.first().and_then(|c| c.vault.key_vendor()).map(String::from))
            } else {
                (
                    login_option(harness, &provider).or_else(|| (harness == zeron_proto::HarnessId::ClaudeCode).then(|| login_options(harness)[0])).map(|o| o.label.to_owned()),
                    api_key_option(harness, &provider).map(|o| o.label.to_owned()),
                )
            };
            Group { name: account_group_label(harness, &provider), login, key, rows, provider }
        })
        .filter(|g| !g.rows.is_empty() || g.login.is_some() || g.key.is_some())
        .collect()
}

fn logins_value() -> Value {
    use zeron_proto::providers::{groups_by_provider, PROVIDERS};
    let by = PROVIDERS.iter().filter(|(h, _, _)| groups_by_provider(*h)).filter_map(|(harness, _, _)| {
        let id = serde_json::to_value(harness).ok()?.as_str()?.to_owned();
        let groups: Vec<(String, Value)> = provider_groups(*harness, &[])
            .into_iter()
            .map(|g| {
                let value = Value::record([
                    ("name", Value::from(g.name.as_str())),
                    ("login", g.login.as_deref().map_or(Value::Nil, Value::from)),
                    ("key", g.key.as_deref().map_or(Value::Nil, Value::from)),
                ]);
                (g.provider, value)
            })
            .collect();
        Some((id, Value::record(groups.iter().map(|(k, v)| (k.as_str(), v.clone())))))
    });
    let by: Vec<(String, Value)> = by.collect();
    Value::record(by.iter().map(|(k, v)| (k.as_str(), v.clone())))
}

fn login_provider(id: &str) -> Option<&'static str> {
    match id {
        "opencode" => Some("openai"),
        "pi" | "hermes" => Some("openai-codex"),
        _ => None,
    }
}

fn is_retryable_paste_error(error: &str) -> bool {
    let lower = error.to_ascii_lowercase();
    if lower.contains("start again")
        || lower.contains("expired")
        || lower.contains("already completed")
        || lower.contains("cancelled")
        || lower.contains("canceled")
        || lower.contains("saved no ")
        || lower.contains("can't read")
        || lower.contains("did not complete within")
        || lower.contains("sign-in failed")
        || lower.contains("sign-in process failed")
        || lower.contains("failed sending authorization code")
    {
        return false;
    }
    lower.contains("that code looks empty")
        || lower.contains("single-line")
        || lower.contains("sign-in link, not")
        || lower.contains("already finishing")
        || lower.contains("try again")
        || lower.contains("token exchange")
        || lower.contains("could not identify the signed-in account")
        || lower.contains("temporarily unavailable")
}

fn openable(url: &str) -> bool {
    !url.chars().any(char::is_control)
        && (url.starts_with("https://")
            || url.starts_with("http://127.0.0.1:")
            || url.starts_with("http://localhost:"))
}

fn fraction(window: Option<&Json>) -> f64 {
    window
        .and_then(|w| w["usedFraction"].as_f64())
        .unwrap_or(0.)
        .clamp(0., 1.)
}

impl Agents {
    fn new() -> Self {
        Self {
            shared: RefCell::default(),
            look: Cell::new(Look::Looking),
            harnesses: RefCell::default(),
            accounts: RefCell::default(),
            versions: RefCell::default(),
            update_status: RefCell::default(),
            target: RefCell::default(),
            device_accounts: RefCell::default(),
            switch_locks: RefCell::default(),
            device_shared: RefCell::default(),
            installing: RefCell::default(),
            logins: RefCell::default(),
            sign_ins: RefCell::default(),
            updates: RefCell::default(),
            wanted: Cell::new(false),
            loading: Cell::new(0),
            resets: RefCell::default(),
            reset_keys: RefCell::default(),
            reset_generation: Cell::new(0),
            changes: RefCell::default(),
        }
    }

    fn value(&self) -> Value {
        let state = match self.look.get() {
            Look::Looking => "looking",
            Look::Ready => "ready",
            Look::Unavailable => "unavailable",
        };
        let versions = self.versions.borrow();
        let updates = self.update_status.borrow();
        let installing = self.installing.borrow();
        let accounts = self.accounts.borrow();
        let logins = self.logins.borrow();
        let sign_ins = self.sign_ins.borrow();
        let resets = self.resets.borrow();
        let cloud = self.target.borrow().as_deref() == Some(zeron_proto::CLOUD_ACCOUNTS_DEVICE);
        let account_value = |account: &Json| {
            let reset = account["id"].as_str().and_then(|id| resets.get(id));
            account_value(account, reset, cloud)
        };
        let list: Vec<Value> = self
            .harnesses
            .borrow()
            .iter()
            .filter(|h| h["id"].as_str().is_some_and(|id| id != "mock"))
            .map(|h| {
                let id = h["id"].as_str().unwrap_or_default();
                let rows: Vec<Value> = accounts
                    .get(id)
                    .map(|list| list.iter().map(account_value).collect())
                    .unwrap_or_default();
                let login = match logins.get(id) {
                    Some(login) if login.waiting && login.code => "code",
                    Some(login) if login.waiting => "waiting",
                    Some(login) if login.failed => "failed",
                    _ => "idle",
                };
                let groups = harness_id(id).filter(|h| cloud || *h == zeron_proto::HarnessId::ClaudeCode || zeron_proto::providers::groups_by_provider(*h)).map(|harness| {
                    let list = accounts.get(id).map(Vec::as_slice).unwrap_or_default();
                    let read_only = !cloud && !zeron_proto::providers::switches_accounts(harness);
                    let groups: Vec<Value> = provider_groups_on(harness, list, cloud)
                        .into_iter()
                        .map(|g| {
                            let rows: Vec<Value> = g.rows.iter().map(|&i| account_value(&list[i])).collect();
                            Value::record([
                                ("id", Value::from(g.provider.as_str())),
                                ("name", Value::from(g.name.as_str())),
                                ("login", g.login.as_deref().map_or(Value::Nil, Value::from)),
                                ("key", g.key.as_deref().map_or(Value::Nil, Value::from)),
                                ("read_only", Value::Bool(read_only)),
                                ("accounts", Value::List(rows.into())),
                            ])
                        })
                        .collect();
                    Value::List(groups.into())
                });
                let harness = harness_id(id);
                Value::record([
                    ("id", Value::from(id)),
                    ("name", Value::from(h["name"].as_str().unwrap_or(id))),
                    ("groups", groups.unwrap_or(Value::Nil)),
                    (
                        "can_add",
                        Value::Bool(!cloud || harness.is_some_and(|h| !zeron_proto::providers::cloud_credentials(h).is_empty())),
                    ),
                    (
                        "cloud_note",
                        harness
                            .filter(|_| cloud)
                            .and_then(zeron_proto::providers::cloud_note)
                            .map_or(Value::Nil, Value::from),
                    ),
                    (
                        "login_for",
                        logins
                            .get(id)
                            .and_then(|l| l.provider.as_deref())
                            .filter(|_| login != "idle")
                            .map_or(Value::Nil, Value::from),
                    ),
                    ("mark", mark(id).map_or(Value::Nil, Value::from)),
                    ("registry", Value::Bool(id.starts_with("acp."))),
                    ("icon", h["icon"].as_str().map_or(Value::Nil, Value::from)),
                    ("installed", Value::Bool(h["installed"].as_bool().unwrap_or(true))),
                    ("can_install", Value::Bool(h["canInstall"].as_bool().unwrap_or(false))),
                    ("enabled", Value::Bool(h["enabled"].as_bool().unwrap_or(true))),
                    ("version", versions.get(id).map_or(Value::Nil, |v| Value::from(v.as_str()))),
                    (
                        "latest",
                        updates.get(id).and_then(|u| u.latest.as_deref()).map_or(Value::Nil, Value::from),
                    ),
                    (
                        "update_policy",
                        Value::from(updates.get(id).map_or("notify", |u| u.policy.as_str())),
                    ),
                    ("updating", Value::Bool(updates.get(id).is_some_and(|u| u.updating))),
                    ("installing", Value::Bool(installing.iter().any(|i| i == id))),
                    ("login", Value::from(login)),
                    (
                        "login_page",
                        logins
                            .get(id)
                            .and_then(|l| l.page.as_deref())
                            .filter(|_| login == "waiting")
                            .map_or(Value::Nil, Value::from),
                    ),
                    (
                        "login_command",
                        logins
                            .get(id)
                            .and_then(|l| l.command.as_deref())
                            .filter(|_| login == "failed")
                            .map_or(Value::Nil, Value::from),
                    ),
                    (
                        "login_note",
                        logins
                            .get(id)
                            .and_then(|l| l.note.as_deref())
                            .filter(|_| login != "idle")
                            .map_or(Value::Nil, Value::from),
                    ),
                    (
                        "login_code",
                        logins
                            .get(id)
                            .and_then(|l| l.pairing.as_deref())
                            .filter(|_| login == "waiting")
                            .map_or(Value::Nil, Value::from),
                    ),
                    (
                        "signed_in",
                        sign_ins.get(id).map_or(Value::Nil, |s| Value::Bool(s.signed_in)),
                    ),
                    (
                        "signed_in_as",
                        sign_ins.get(id).and_then(|s| s.account.as_deref()).map_or(Value::Nil, Value::from),
                    ),
                    ("can_sign_out", Value::Bool(sign_ins.get(id).is_some_and(|s| s.can_sign_out))),
                    ("signing_out", Value::Bool(sign_ins.get(id).is_some_and(|s| s.signing_out))),
                    (
                        "login_methods",
                        Value::List(
                            sign_ins
                                .get(id)
                                .map(|s| s.methods.iter().map(method_value).collect::<Vec<_>>())
                                .unwrap_or_default()
                                .into(),
                        ),
                    ),
                    ("accounts", Value::List(rows.into())),
                ])
            })
            .collect();
        let target = self.target.borrow().as_deref().map_or(Value::Nil, Value::from);
        Value::record([
            ("state", Value::from(state)),
            ("list", Value::List(list.into())),
            ("target", target),
        ])
    }

    fn publish(&self) {
        let value = self.value();
        for shared in self.shared.borrow().iter() {
            shared.set(value.clone());
        }
    }

    fn addressed(&self, params: Json) -> Json {
        addressed_to(self.target.borrow().as_deref(), params)
    }

    fn spawn_call_to(&self, target: Option<&str>, method: &'static str, params: Json) {
        let params = addressed_to(target, params);
        engine::get().spawn(async move {
            if let Err(error) = engine::get().call(method, params).await {
                eprintln!("zeron-zgx: agents: {method} failed: {error}");
            }
        });
    }

    fn watch_updates(self: &Rc<Self>, rpc: &crate::engine::rpc::Rpc) {
        let heard = Rc::downgrade(self);
        let watch = rpc.watch("WatchHarnessUpdates", self.addressed(json!({})), move |item| {
            if let Some(agents) = heard.upgrade() {
                agents.heard_versions(&item);
            }
        });
        *self.updates.borrow_mut() = Some(watch);
    }

    fn retarget(self: &Rc<Self>, target: Option<String>) {
        if *self.target.borrow() == target {
            return;
        }
        *self.target.borrow_mut() = target;
        let leaving: Vec<(Option<String>, String)> = self
            .logins
            .borrow()
            .values()
            .filter(|login| login.waiting)
            .filter_map(|login| Some((login.target.clone(), login.login_id.clone()?)))
            .collect();
        for (device, login_id) in leaving {
            self.spawn_call_to(device.as_deref(), "CancelAgentLogin", json!({ "loginId": login_id }));
        }
        self.harnesses.borrow_mut().clear();
        self.accounts.borrow_mut().clear();
        self.versions.borrow_mut().clear();
        self.update_status.borrow_mut().clear();
        self.installing.borrow_mut().clear();
        self.logins.borrow_mut().clear();
        self.sign_ins.borrow_mut().clear();
        self.resets.borrow_mut().clear();
        self.reset_generation.set(self.reset_generation.get() + 1);
        self.updates.borrow_mut().take();
        self.look.set(Look::Looking);
        self.publish();
        if let Some(rpc) = engine::get().current() {
            self.watch_updates(&rpc);
        }
        let agents = self.clone();
        engine::get().spawn(async move { agents.load().await });
    }

    fn spawn_call(&self, method: &'static str, params: Json) {
        let params = self.addressed(params);
        engine::get().spawn(async move {
            if let Err(error) = engine::get().call(method, params).await {
                eprintln!("zeron-zgx: agents: {method} failed: {error}");
            }
        });
    }

    async fn load(self: Rc<Self>) {
        let run = self.loading.get() + 1;
        self.loading.set(run);
        if self.look.get() != Look::Ready {
            self.look.set(Look::Looking);
            self.publish();
        }
        match engine::get()
            .call(
                "ListHarnesses",
                self.addressed(json!({ "includeRegistry": true, "refresh": true })),
            )
            .await
        {
            Ok(Json::Array(list)) if self.loading.get() == run => {
                remember_icons(&list);
                *self.harnesses.borrow_mut() = list;
                self.look.set(Look::Ready);
                self.publish();
            }
            Ok(_) if self.loading.get() != run => return,
            Ok(_) | Err(_) => {
                if self.loading.get() == run && self.look.get() != Look::Ready {
                    self.look.set(Look::Unavailable);
                    self.publish();
                }
                return;
            }
        }
        self.load_accounts(false).await;
        self.load_accounts(true).await;
        let registry: Vec<String> = self
            .harnesses
            .borrow()
            .iter()
            .filter(|h| h["enabled"].as_bool().unwrap_or(true) && h["installed"].as_bool().unwrap_or(true))
            .filter_map(|h| h["id"].as_str().filter(|id| id.starts_with("acp.")).map(str::to_owned))
            .collect();
        for id in registry {
            let agents = self.clone();
            engine::get().spawn(async move { agents.load_sign_in(id, false).await });
        }
    }

    async fn load_sign_in(self: Rc<Self>, id: String, refresh: bool) {
        let Some(registry_id) = id.strip_prefix("acp.") else { return };
        let asked_of = self.target.borrow().clone();
        let said = engine::get()
            .call("GetAcpAgentSignIn", self.addressed(json!({ "id": registry_id, "refresh": refresh })))
            .await;
        if *self.target.borrow() != asked_of {
            return;
        }
        match said {
            Ok(state) => {
                let signing_out = self.sign_ins.borrow().get(&id).is_some_and(|s| s.signing_out);
                self.sign_ins.borrow_mut().insert(
                    id,
                    SignIn {
                        signed_in: state["signedIn"].as_bool().unwrap_or(false),
                        account: state["account"].as_str().map(str::to_owned),
                        can_sign_out: state["canSignOut"].as_bool().unwrap_or(false),
                        signing_out,
                        methods: state["methods"].as_array().cloned().unwrap_or_default(),
                    },
                );
                self.publish();
            }
            Err(error) => eprintln!("zeron-zgx: agents: {id} didn't say whether it's signed in: {error}"),
        }
    }

    async fn set_key(self: Rc<Self>, id: String, var: String, value: String) -> Result<Value, Outcome> {
        let Some(registry_id) = id.strip_prefix("acp.").map(str::to_owned) else { return Err("failed") };
        let params = json!({ "id": registry_id, "var": var, "value": value.trim() });
        match engine::get().call("SetAcpAgentKey", self.addressed(params)).await {
            Ok(_) => {
                self.clone().load_sign_in(id, true).await;
                Ok(Value::Nil)
            }
            Err(error) => {
                eprintln!("zeron-zgx: agents: {id}'s key wasn't kept: {error}");
                Err(fail(&error))
            }
        }
    }

    async fn sign_out(self: Rc<Self>, id: String) -> Result<Value, Outcome> {
        let Some(registry_id) = id.strip_prefix("acp.").map(str::to_owned) else { return Err("failed") };
        if let Some(state) = self.sign_ins.borrow_mut().get_mut(&id) {
            state.signing_out = true;
        }
        self.publish();
        let outcome = engine::get().call("SignOutAcpAgent", self.addressed(json!({ "id": registry_id }))).await;
        if let Some(state) = self.sign_ins.borrow_mut().get_mut(&id) {
            state.signing_out = false;
        }
        self.publish();
        match outcome {
            Ok(_) => {
                self.clone().load_sign_in(id, true).await;
                Ok(Value::Nil)
            }
            Err(error) => {
                eprintln!("zeron-zgx: agents: {id} didn't sign out: {error}");
                Err(fail(&error))
            }
        }
    }

    async fn load_accounts(&self, fresh_usage: bool) {
        let params = self.addressed(json!({ "forceUsage": fresh_usage }));
        let key = self.target.borrow().clone().unwrap_or_default();
        let generation = self.start_device_load(&key);
        match engine::get().call("ListAgentAccounts", params).await {
            Ok(snapshot) => {
                self.keep_device_if_current(key, generation, &snapshot);
            }
            Err(error) => eprintln!("zeron-zgx: agents: accounts unavailable: {error}"),
        }
    }

    fn take_accounts_for(&self, key: String, snapshot: &Json) {
        self.changed(&key);
        self.invalidate_device_loads(&key);
        if self.target.borrow().as_deref().unwrap_or_default() == key {
            self.apply_accounts_snapshot(key, snapshot);
        } else {
            self.keep_device(key, snapshot);
        }
    }

    fn apply_accounts_snapshot(&self, key: String, snapshot: &Json) {
        let Some(accounts) = snapshot["accounts"].as_array() else { return };
        let mut by: BTreeMap<String, Vec<Json>> = BTreeMap::new();
        for account in accounts {
            if let Some(harness) = account["harness"].as_str() {
                by.entry(harness.into()).or_default().push(account.clone());
            }
        }
        *self.accounts.borrow_mut() = by;
        self.publish();
        self.keep_device(key, snapshot);
    }

    fn displayed_device_accounts(device: &DeviceAccounts) -> Vec<Json> {
        let mut rows = device.accounts.clone();
        for pending in &device.pending_switches {
            if pending.base_version == device.rows_version {
                mark_switched(&mut rows, &pending.harness, &pending.account);
            }
        }
        rows
    }

    fn device_value(&self) -> Value {
        let devices = self.device_accounts.borrow();
        Value::record(devices.iter().map(|(key, device)| {
            let cloud = key == zeron_proto::CLOUD_ACCOUNTS_DEVICE;
            let rows = Self::displayed_device_accounts(device);
            (key.as_str(), device_accounts_value(&rows, cloud))
        }))
    }

    fn publish_devices(&self) {
        let value = self.device_value();
        for shared in self.device_shared.borrow().iter() {
            shared.set(value.clone());
        }
    }

    fn start_device_load(&self, key: &str) -> u64 {
        let mut devices = self.device_accounts.borrow_mut();
        let device = devices.entry(key.to_owned()).or_default();
        device.next_load = device.next_load.wrapping_add(1);
        device.next_load
    }

    fn invalidate_device_loads(&self, key: &str) {
        let mut devices = self.device_accounts.borrow_mut();
        let device = devices.entry(key.to_owned()).or_default();
        device.next_load = device.next_load.wrapping_add(1);
        device.applied_load = device.next_load;
    }

    fn is_current_device_load(&self, key: &str, generation: u64) -> bool {
        self.device_accounts
            .borrow()
            .get(key)
            .is_some_and(|device| generation > device.applied_load)
    }

    fn keep_device_if_current(&self, key: String, generation: u64, snapshot: &Json) -> bool {
        if snapshot["accounts"].as_array().is_none() || !self.is_current_device_load(&key, generation) {
            return false;
        }
        if let Some(device) = self.device_accounts.borrow_mut().get_mut(&key) {
            device.applied_load = generation;
        }
        if self.target.borrow().as_deref().unwrap_or_default() == key {
            self.apply_accounts_snapshot(key, snapshot);
        } else {
            self.keep_device(key, snapshot);
        }
        true
    }

    fn keep_device(&self, key: String, snapshot: &Json) {
        let Some(accounts) = snapshot["accounts"].as_array() else { return };
        let changed = {
            let mut devices = self.device_accounts.borrow_mut();
            let device = devices.entry(key.clone()).or_default();
            let changed = if device.seen { changed_logins(&device.accounts, accounts) } else { Vec::new() };
            device.seen = true;
            device.accounts = accounts.clone();
            device.rows_version = device.rows_version.wrapping_add(1);
            let version = device.rows_version;
            device.pending_switches.retain_mut(|pending| {
                let exists = accounts.iter().any(|row| {
                    row["harness"].as_str() == Some(pending.harness.as_str())
                        && row["id"].as_str() == Some(pending.account.as_str())
                });
                if pending.queued && exists {
                    pending.base_version = version;
                    true
                } else {
                    false
                }
            });
            changed
        };
        self.publish_devices();
        for harness in changed {
            crate::chat::accounts_changed(&key, &harness);
        }
        // (A key replaced in place, or the same account signed in to again,
        // changes no login: an agent signed in whose models failed or came
        // empty is asked again all the same.)
        let signed_in: std::collections::BTreeSet<String> =
            accounts.iter().filter_map(|a| a["harness"].as_str().map(str::to_owned)).collect();
        crate::chat::accounts_seen(&key, &signed_in.into_iter().collect::<Vec<_>>());
    }

    fn watch_device(self: &Rc<Self>, key: String) {
        let first = {
            let mut devices = self.device_accounts.borrow_mut();
            let device = devices.entry(key.clone()).or_default();
            !std::mem::replace(&mut device.asked, true)
        };
        if first {
            self.load_device(key, true);
        }
    }

    fn reload_watched_devices(self: &Rc<Self>) {
        let keys = self.take_watched_device_keys();
        for key in keys {
            self.load_device(key, true);
        }
    }

    fn take_watched_device_keys(&self) -> Vec<String> {
        let mut devices = self.device_accounts.borrow_mut();
        devices
            .iter_mut()
            .filter(|(_, device)| device.asked)
            .map(|(key, device)| {
                device.last_forced = None;
                device.next_load = device.next_load.wrapping_add(1);
                device.applied_load = device.next_load;
                key.clone()
            })
            .collect()
    }

    fn reserve_device_load(&self, key: &str, force: bool) -> Option<(Option<u64>, Option<u64>, u64)> {
        let mut devices = self.device_accounts.borrow_mut();
        let device = devices.entry(key.to_owned()).or_default();
        let force_token = if force {
            if device.last_forced.is_some_and(|(at, _)| at.elapsed() < DEVICE_USAGE_MIN) {
                return None;
            }
            device.force_token = device.force_token.wrapping_add(1);
            let token = device.force_token;
            device.last_forced = Some((Instant::now(), token));
            Some(token)
        } else {
            None
        };
        let paint_generation = if force && device.accounts.is_empty() {
            device.next_load = device.next_load.wrapping_add(1);
            Some(device.next_load)
        } else {
            None
        };
        device.next_load = device.next_load.wrapping_add(1);
        Some((paint_generation, force_token, device.next_load))
    }

    fn clear_failed_force(&self, key: &str, token: u64) {
        if let Some(device) = self.device_accounts.borrow_mut().get_mut(key)
            && device.last_forced.is_some_and(|(_, current)| current == token)
        {
            device.last_forced = None;
        }
    }

    fn load_device(self: &Rc<Self>, key: String, force: bool) {
        let Some((paint_generation, force_token, generation)) = self.reserve_device_load(&key, force) else {
            return;
        };
        let me = self.clone();
        let mut reservation = ForceReservation {
            agents: self.clone(),
            key: key.clone(),
            token: force_token,
        };
        engine::get().spawn(async move {
            let target = (!key.is_empty()).then_some(key.as_str());
            let params = |force: bool| addressed_to(target, json!({ "forceUsage": force }));
            if let Some(paint_gen) = paint_generation {
                if !me.is_current_device_load(&key, paint_gen) {
                    return;
                }
                if let Ok(snapshot) = engine::get().call("ListAgentAccounts", params(false)).await
                    && !me.keep_device_if_current(key.clone(), paint_gen, &snapshot)
                {
                    return;
                }
            }
            if !me.is_current_device_load(&key, generation) {
                return;
            }
            if let Ok(snapshot) = engine::get().call("ListAgentAccounts", params(force)).await
                && me.keep_device_if_current(key.clone(), generation, &snapshot)
            {
                reservation.keep();
            }
        });
    }

    fn begin_optimistic_switch(&self, key: &str, id: &str, account: &str) -> Option<u64> {
        let mut devices = self.device_accounts.borrow_mut();
        let device = devices.get_mut(key)?;
        device.next_load = device.next_load.wrapping_add(1);
        device.applied_load = device.next_load;
        device.switch_seq = device.switch_seq.wrapping_add(1);
        let switch_id = device.switch_seq;
        device.pending_switches.push(PendingSwitch {
            id: switch_id,
            harness: id.to_owned(),
            account: account.to_owned(),
            base_version: device.rows_version,
            queued: true,
        });
        Some(switch_id)
    }

    fn remove_pending_switch(&self, key: &str, switch_id: u64) -> bool {
        let mut devices = self.device_accounts.borrow_mut();
        let Some(device) = devices.get_mut(key) else {
            return false;
        };
        let before = device.pending_switches.len();
        device.pending_switches.retain(|p| p.id != switch_id);
        device.pending_switches.len() != before
    }

    fn rollback_optimistic_switch(&self, key: &str, switch_id: Option<u64>) -> bool {
        let Some(switch_id) = switch_id else {
            return false;
        };
        let removed = self.remove_pending_switch(key, switch_id);
        if removed {
            self.publish_devices();
        }
        removed
    }

    fn prune_switch_lock(&self, key: &str) {
        let mut locks = self.switch_locks.borrow_mut();
        if locks
            .get(key)
            .is_some_and(|lock| std::sync::Arc::strong_count(lock) == 1)
        {
            locks.remove(key);
        }
    }

    async fn lock_device_switch(self: &Rc<Self>, key: &str) -> SwitchLockGuard {
        let lock = self
            .switch_locks
            .borrow_mut()
            .entry(key.to_owned())
            .or_insert_with(|| std::sync::Arc::new(tokio::sync::Semaphore::new(1)))
            .clone();
        let mut guard = SwitchLockGuard {
            agents: self.clone(),
            key: key.to_owned(),
            permit: None,
            lock: Some(lock.clone()),
        };
        let permit = lock
            .acquire_owned()
            .await
            .expect("device switch semaphore is never closed");
        guard.permit = Some(permit);
        guard
    }

    fn reapply_pending_switch(
        &self,
        key: &str,
        switch_id: Option<u64>,
        id: &str,
        account: &str,
    ) -> Option<u64> {
        let mut devices = self.device_accounts.borrow_mut();
        let device = devices.get_mut(key)?;
        device.next_load = device.next_load.wrapping_add(1);
        device.applied_load = device.next_load;
        let version = device.rows_version;
        if let Some(existing_id) = switch_id
            && let Some(entry) = device
                .pending_switches
                .iter_mut()
                .find(|p| p.id == existing_id)
        {
            entry.base_version = version;
            entry.queued = false;
            return Some(existing_id);
        }
        let next_id = switch_id.unwrap_or_else(|| {
            device.switch_seq = device.switch_seq.wrapping_add(1);
            device.switch_seq
        });
        device.pending_switches.push(PendingSwitch {
            id: next_id,
            harness: id.to_owned(),
            account: account.to_owned(),
            base_version: version,
            queued: false,
        });
        Some(next_id)
    }

    async fn switch_on(self: Rc<Self>, key: String, id: String, account: String) -> Result<Value, &'static str> {
        self.switch_on_with(key, id, account, |params| async move {
            engine::get()
                .call("ActivateAgentAccount", params)
                .await
                .map_err(|error| {
                    eprintln!("zeron-zgx: agents: ActivateAgentAccount failed: {error}");
                    fail(&error)
                })
        })
        .await
    }

    async fn switch_on_with<F, Fut>(
        self: Rc<Self>,
        key: String,
        id: String,
        account: String,
        call: F,
    ) -> Result<Value, &'static str>
    where
        F: FnOnce(Json) -> Fut,
        Fut: std::future::Future<Output = Result<Json, &'static str>>,
    {
        let switch_id = self.begin_optimistic_switch(&key, &id, &account);
        let mut guard = PendingSwitchGuard {
            agents: self.clone(),
            key: key.clone(),
            switch_id,
        };
        self.publish_devices();
        let _lock = self.lock_device_switch(&key).await;
        guard.switch_id = self.reapply_pending_switch(&key, guard.switch_id, &id, &account);
        self.publish_devices();
        let target = (!key.is_empty()).then_some(key.as_str());
        let params = addressed_to(target, json!({ "harness": id, "accountId": account }));
        match call(params).await {
            Ok(snapshot) => {
                if snapshot["accounts"].as_array().is_some() {
                    guard.clear();
                    self.take_accounts_for(key, &snapshot);
                } else {
                    drop(guard);
                }
                Ok(Value::Nil)
            }
            Err(error) => {
                drop(guard);
                Err(error)
            }
        }
    }

    fn heard_versions(&self, item: &Json) {
        let mut versions = HashMap::new();
        let mut updates = HashMap::new();
        for status in item.as_array().into_iter().flatten() {
            if let (Some(id), Some(version)) = (status["harness"].as_str(), status["installedVersion"].as_str()) {
                versions.insert(id.to_string(), version.to_string());
            }
            if let Some(id) = status["harness"].as_str() {
                updates.insert(id.to_string(), Update::from(status));
            }
        }
        if *self.versions.borrow() != versions || *self.update_status.borrow() != updates {
            *self.versions.borrow_mut() = versions;
            *self.update_status.borrow_mut() = updates;
            self.publish();
        }
    }

    fn login_generation(&self, id: &str) -> u64 {
        self.logins.borrow().get(id).map_or(0, |l| l.generation)
    }

    fn settle(&self, id: &str, generation: u64, failed: bool) {
        if let Some(login) = self.logins.borrow_mut().get_mut(id)
            && login.generation == generation
        {
            login.waiting = false;
            login.failed = failed;
            login.code = false;
        }
        self.publish();
    }

    async fn complete(self: Rc<Self>, id: String, code: String) -> Result<Value, Outcome> {
        let (generation, login_id, device) = match self.logins.borrow().get(&id) {
            Some(login) if login.waiting && login.code => {
                (login.generation, login.login_id.clone().unwrap_or_default(), login.target.clone())
            }
            _ => return Err("cancelled"),
        };
        let params = addressed_to(device.as_deref(), json!({ "loginId": login_id, "code": code.trim() }));
        let key = device.unwrap_or_default();
        match engine::get().call("CompleteAgentLogin", params).await {
            Ok(snapshot) => {
                if self.login_generation(&id) != generation {
                    return Err("cancelled");
                }
                self.take_accounts_for(key, &snapshot);
                self.settle(&id, generation, false);
                self.load_accounts(true).await;
                Ok(Value::Nil)
            }
            Err(error) => {
                eprintln!("zeron-zgx: agents: {id}'s code didn't finish the sign-in: {error}");
                self.note(&id, generation, Some(&error));
                if !is_retryable_paste_error(&error) {
                    self.settle(&id, generation, true);
                }
                Err(fail(&error))
            }
        }
    }

    async fn sign_in(self: Rc<Self>, id: String, method: Option<String>, provider: Option<String>) -> Result<Value, Outcome> {
        let provider = provider.or_else(|| login_provider(&id).map(String::from));
        let device = self.target.borrow().clone();
        let device = device.as_deref();
        let generation = {
            let mut logins = self.logins.borrow_mut();
            let login = logins.entry(id.clone()).or_default();
            login.generation += 1;
            login.waiting = true;
            login.failed = false;
            login.code = false;
            login.note = None;
            login.command = None;
            login.page = None;
            login.pairing = None;
            login.target = device.map(Into::into);
            login.provider = provider.clone();
            login.generation
        };
        self.publish();
        let mut params = json!({ "harness": id });
        if let Some(provider) = &provider {
            params["provider"] = json!(provider);
        }
        if let Some(method) = method.filter(|_| id.starts_with("acp.")) {
            params["provider"] = json!(method);
        }
        let start = match engine::get().call("StartAgentLogin", addressed_to(device, params)).await {
            Ok(start) => start,
            Err(error) => {
                eprintln!("zeron-zgx: agents: {id}'s sign-in didn't start: {error}");
                self.settle(&id, generation, true);
                return Err(fail(&error));
            }
        };
        let login_id = start["loginId"].as_str().unwrap_or_default().to_string();
        match self.logins.borrow_mut().get_mut(&id) {
            Some(login) if login.generation == generation => login.login_id = Some(login_id.clone()),
            _ => {
                self.spawn_call_to(device, "CancelAgentLogin", json!({ "loginId": login_id }));
                return Err("cancelled");
            }
        }
        if start["mode"].as_str() == Some("paste-code") {
            let page = start["url"]
                .as_str()
                .filter(|u| !u.is_empty() && openable(u));
            if let Some(url) = page
                && let Err(error) = crate::auth::open_sign_in(url)
            {
                eprintln!("zeron-zgx: agents: the browser didn't open: {error}");
            }
            if let Some(login) = self.logins.borrow_mut().get_mut(&id)
                && login.generation == generation
            {
                login.code = true;
                login.page = page.map(str::to_owned);
            }
            self.publish();
            return Ok(Value::Nil);
        }
        let mut opened = None::<String>;
        let this = self.clone();
        let open_id = id.clone();
        let mut open = |url: Option<&str>| {
            if let Some(url) = url.filter(|u| !u.is_empty() && openable(u))
                && opened.as_deref() != Some(url)
            {
                if let Err(error) = crate::auth::open_sign_in(url) {
                    eprintln!("zeron-zgx: agents: the browser didn't open: {error}");
                }
                opened = Some(url.to_string());
                if let Some(login) = this.logins.borrow_mut().get_mut(&open_id)
                    && login.generation == generation
                {
                    login.page = Some(url.to_string());
                }
                this.publish();
            }
        };
        open(start["url"].as_str());
        let until = Instant::now() + SIGN_IN_WAIT;
        loop {
            zgx::timer::sleep(POLL).await;
            if self.login_generation(&id) != generation {
                return Err("cancelled");
            }
            if Instant::now() >= until {
                self.spawn_call_to(device, "CancelAgentLogin", json!({ "loginId": login_id }));
                self.settle(&id, generation, true);
                return Err("failed");
            }
            let poll = match engine::get().call("PollAgentLogin", addressed_to(device, json!({ "loginId": login_id }))).await {
                Ok(poll) => poll,
                Err(error) => {
                    eprintln!("zeron-zgx: agents: lost {id}'s sign-in: {error}");
                    self.settle(&id, generation, true);
                    return Err(fail(&error));
                }
            };
            if self.login_generation(&id) != generation {
                return Err("cancelled");
            }
            match poll["status"].as_str() {
                Some("done") => {
                    self.load_accounts(false).await;
                    if id.starts_with("acp.") {
                        self.clone().load_sign_in(id.clone(), true).await;
                    }
                    self.settle(&id, generation, false);
                    self.load_accounts(true).await;
                    return Ok(Value::Nil);
                }
                Some("error") => {
                    eprintln!(
                        "zeron-zgx: agents: {id}'s sign-in failed: {}",
                        poll["message"].as_str().unwrap_or("no reason given")
                    );
                    if id.starts_with("acp.") {
                        self.note(&id, generation, poll["message"].as_str());
                    }
                    self.settle(&id, generation, true);
                    return Err("failed");
                }
                _ => {
                    open(poll["url"].as_str());
                    let code = poll["code"].as_str().map(str::to_owned);
                    let changed = match self.logins.borrow_mut().get_mut(&id) {
                        Some(login) if login.generation == generation && login.pairing != code => {
                            login.pairing = code;
                            true
                        }
                        _ => false,
                    };
                    if changed {
                        self.publish();
                    }
                    self.note(&id, generation, poll["message"].as_str());
                }
            }
        }
    }

    fn note(&self, id: &str, generation: u64, note: Option<&str>) {
        let (note, command) = match note.and_then(|n| n.split_once(TERMINAL_COMMAND)) {
            Some((said, command)) => (Some(said.trim()), Some(command.trim())),
            None => (note, None),
        };
        let changed = match self.logins.borrow_mut().get_mut(id) {
            Some(login)
                if login.generation == generation
                    && (login.note.as_deref() != note || login.command.as_deref() != command) =>
            {
                login.note = note.map(Into::into);
                login.command = command.map(Into::into);
                true
            }
            _ => false,
        };
        if changed {
            self.publish();
        }
    }

    fn cancel(&self, id: &str) {
        let mut logins = self.logins.borrow_mut();
        let Some(login) = logins.get_mut(id) else { return };
        login.generation += 1;
        let was_waiting = login.waiting;
        login.waiting = false;
        login.failed = false;
        login.code = false;
        let login_id = login.login_id.take();
        let device = login.target.clone();
        drop(logins);
        self.publish();
        if let (true, Some(login_id)) = (was_waiting, login_id) {
            self.spawn_call_to(device.as_deref(), "CancelAgentLogin", json!({ "loginId": login_id }));
        }
    }

    fn apply_harness_mutation(&self, target: Option<&str>, list: Vec<Json>) -> bool {
        remember_icons(&list);
        if self.target.borrow().as_deref() == target {
            *self.harnesses.borrow_mut() = list;
            true
        } else {
            false
        }
    }

    async fn set_enabled(&self, id: String, enabled: bool) -> Result<Value, Outcome> {
        let target = self.target.borrow().clone();
        match engine::get()
            .call(
                "SetHarnessEnabled",
                addressed_to(
                    target.as_deref(),
                    json!({ "harness": id, "enabled": enabled, "includeRegistry": true }),
                ),
            )
            .await
        {
            Ok(Json::Array(list)) => {
                if self.apply_harness_mutation(target.as_deref(), list) {
                    self.publish();
                }
                crate::chat::harnesses_changed(target.as_deref());
                Ok(Value::Nil)
            }
            Ok(_) => Ok(Value::Nil),
            Err(error) => {
                eprintln!("zeron-zgx: agents: {id} couldn't be turned {}: {error}", if enabled { "on" } else { "off" });
                self.publish();
                Err(fail(&error))
            }
        }
    }

    async fn add_key(&self, id: String, provider: String, key: String, name: Option<String>, base_url: Option<String>) -> Result<Value, String> {
        if self.target.borrow().as_deref() == Some(zeron_proto::CLOUD_ACCOUNTS_DEVICE) {
            return self.add_cloud_key(&id, &provider, key.trim(), name, base_url).await;
        }
        let mut params = json!({ "harness": id, "provider": provider, "name": name, "baseUrl": base_url });
        params[if base_url.is_some() { "endpointKey" } else { "key" }] = json!(key);
        let asked_of = self.target.borrow().clone();
        let before = self.change_of(asked_of.as_deref().unwrap_or_default());
        match engine::get().call("AddAgentApiKey", addressed_to(asked_of.as_deref(), params)).await {
            Ok(snapshot) => {
                self.apply_change(asked_of.as_deref(), before, &snapshot).await;
                Ok(Value::Nil)
            }
            Err(error) if engine::outcome(&error) == "offline" => Err("offline".into()),
            Err(error) => Err(error),
        }
    }

    async fn add_cloud_key(
        &self,
        id: &str,
        group: &str,
        key: &str,
        name: Option<String>,
        base_url: Option<String>,
    ) -> Result<Value, String> {
        let provider = cloud_key_provider(id, group).ok_or("Cloud doesn't take that kind of key")?;
        if key.is_empty() || key.len() > 4096 || key.chars().any(char::is_control) {
            return Err("That isn't an API key".into());
        }
        let mut params = json!({ "provider": provider.as_str(), "name": name, "baseUrl": base_url });
        params[if base_url.is_some() { "endpointKey" } else { "key" }] = json!(key);
        engine::get()
            .call("VaultPutApiKey", params)
            .await
            .map_err(|error| if engine::outcome(&error) == "offline" { "offline".into() } else { error })?;
        self.changed(zeron_proto::CLOUD_ACCOUNTS_DEVICE);
        self.invalidate_device_loads(zeron_proto::CLOUD_ACCOUNTS_DEVICE);
        self.reconcile(zeron_proto::CLOUD_ACCOUNTS_DEVICE, true).await;
        Ok(Value::Nil)
    }

    async fn rename(&self, id: String, account: String, name: String) -> Result<Value, String> {
        let asked_of = self.target.borrow().clone();
        let before = self.change_of(asked_of.as_deref().unwrap_or_default());
        let params = addressed_to(asked_of.as_deref(), json!({ "harness": id, "accountId": account, "name": name }));
        match engine::get().call("RenameAgentAccount", params).await {
            Ok(snapshot) => {
                self.apply_change(asked_of.as_deref(), before, &snapshot).await;
                Ok(Value::Nil)
            }
            Err(error) if engine::outcome(&error) == "offline" => Err("offline".into()),
            Err(error) => Err(error),
        }
    }

    fn change_of(&self, device: &str) -> u64 {
        self.changes.borrow().get(device).copied().unwrap_or_default()
    }

    fn changed(&self, device: &str) {
        *self.changes.borrow_mut().entry(device.to_owned()).or_default() += 1;
    }

    async fn apply_change(&self, device: Option<&str>, before: u64, snapshot: &Json) {
        let key = device.unwrap_or_default();
        let fresh = self.change_of(key) == before && snapshot["accounts"].is_array();
        if fresh {
            self.take_accounts_for(key.to_owned(), snapshot);
        } else {
            self.changed(key);
            self.invalidate_device_loads(key);
            self.reconcile(key, false).await;
        }
    }

    async fn reconcile(&self, key: &str, fresh_usage: bool) {
        if self.target.borrow().as_deref().unwrap_or_default() == key {
            return self.load_accounts(fresh_usage).await;
        }
        let generation = self.start_device_load(key);
        let target = (!key.is_empty()).then_some(key);
        let params = addressed_to(target, json!({ "forceUsage": fresh_usage }));
        if let Ok(snapshot) = engine::get().call("ListAgentAccounts", params).await {
            self.keep_device_if_current(key.to_owned(), generation, &snapshot);
        }
    }

    async fn account_call(self: Rc<Self>, method: &'static str, id: String, account: String) -> Result<Value, String> {
        let asked_of = self.target.borrow().clone();
        let key = asked_of.clone().unwrap_or_default();
        let _lock = self.lock_device_switch(&key).await;
        let before = self.change_of(&key);
        match engine::get()
            .call(method, addressed_to(asked_of.as_deref(), json!({ "harness": id, "accountId": account })))
            .await
        {
            Ok(snapshot) => {
                self.apply_change(asked_of.as_deref(), before, &snapshot).await;
                Ok(Value::Nil)
            }
            Err(error) => {
                eprintln!("zeron-zgx: agents: {method} failed: {error}");
                Err(if fail(&error) == "offline" { "offline".into() } else { error })
            }
        }
    }

    async fn use_reset(self: Rc<Self>, account: String, credit: String) -> Result<Value, Outcome> {
        if account.is_empty() || credit.is_empty() {
            return Err("failed");
        }
        if self.resets.borrow().get(&account).is_some_and(|r| r.state == "using") {
            return Err("busy");
        }
        let device = self.target.borrow().clone();
        let key = self
            .reset_keys
            .borrow_mut()
            .entry((account.clone(), credit.clone()))
            .or_insert_with(idempotency_key)
            .clone();
        let generation = self.reset_generation.get() + 1;
        self.reset_generation.set(generation);
        self.resets.borrow_mut().insert(
            account.clone(),
            Reset { state: "using", why: None, credit: credit.clone(), at: now_ms(), generation },
        );
        self.publish();
        let params = addressed_to(
            device.as_deref(),
            json!({ "accountId": account, "creditId": credit, "idempotencyKey": key }),
        );
        let reply = engine::get().call("ConsumeCodexResetCredit", params).await;
        if *self.target.borrow() != device
            || self.resets.borrow().get(&account).is_none_or(|r| r.generation != generation)
        {
            return Err("cancelled");
        }
        let (state, why) = match &reply {
            Ok(outcome) => reset_state(outcome["outcome"].as_str()),
            Err(error) => {
                eprintln!("zeron-zgx: agents: the reset wasn't used: {error}");
                ("failed", Some(reset_failure(error)))
            }
        };
        if state != "failed" {
            self.reset_keys.borrow_mut().remove(&(account.clone(), credit.clone()));
        }
        self.resets
            .borrow_mut()
            .insert(account.clone(), Reset { state, why, credit, at: now_ms(), generation });
        self.publish();
        if state == "reset" {
            let weak = Rc::downgrade(&self);
            let account = account.clone();
            engine::get().spawn(async move {
                zgx::timer::sleep(RESET_SHOWN).await;
                let Some(agents) = weak.upgrade() else { return };
                let mut resets = agents.resets.borrow_mut();
                if resets.get(&account).is_some_and(|r| r.generation == generation) {
                    resets.remove(&account);
                    drop(resets);
                    agents.publish();
                }
            });
        }
        if state != "failed" {
            self.load_accounts(true).await;
        }
        match why {
            Some(why) => Err(why),
            None => Ok(Value::from(state)),
        }
    }

    async fn install(&self, id: String) -> Result<Value, Outcome> {
        if self.installing.borrow().contains(&id) {
            return Err("failed");
        }
        let target = self.target.borrow().clone();
        self.installing.borrow_mut().push(id.clone());
        self.publish();
        let result = engine::get()
            .call("InstallHarness", addressed_to(target.as_deref(), json!({ "harness": id })))
            .await;
        self.installing.borrow_mut().retain(|i| *i != id);
        match result {
            Ok(Json::Array(list)) => {
                self.apply_harness_mutation(target.as_deref(), list);
                self.publish();
                crate::chat::harnesses_changed(target.as_deref());
                Ok(Value::Nil)
            }
            Ok(_) => {
                self.publish();
                Ok(Value::Nil)
            }
            Err(error) => {
                eprintln!("zeron-zgx: agents: {id} didn't install: {error}");
                self.publish();
                Err(fail(&error))
            }
        }
    }
}

fn fail(error: &str) -> Outcome {
    match engine::outcome(error) {
        "offline" => "offline",
        _ => "failed",
    }
}

fn reset_state(outcome: Option<&str>) -> (&'static str, Option<&'static str>) {
    match outcome {
        Some("reset" | "already_redeemed") => ("reset", None),
        Some("nothing_to_reset") => ("nothing", None),
        Some("no_credit") => ("gone", None),
        _ => ("failed", Some("failed")),
    }
}

fn reset_failure(error: &str) -> &'static str {
    let lower = error.to_ascii_lowercase();
    if engine::outcome(error) == "offline" {
        "offline"
    } else if lower.contains("different account") {
        "mismatch"
    } else if lower.contains("could not be verified") || lower.contains("needs to be refreshed") {
        "signed_out"
    } else if lower.contains("no longer saved") {
        "missing"
    } else {
        "failed"
    }
}

fn idempotency_key() -> String {
    use std::hash::{BuildHasher, Hasher};
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let mut bytes = [0u8; 16];
    for half in bytes.chunks_mut(8) {
        let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
        hasher.write_u128(nanos);
        half.copy_from_slice(&hasher.finish().to_le_bytes());
    }
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    format!("{}-{}-{}-{}-{}", &hex[0..8], &hex[8..12], &hex[12..16], &hex[16..20], &hex[20..32])
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

fn banked(summary: &Json, spent: Option<&str>) -> (u64, Vec<Value>) {
    let mut credits: Vec<&Json> = summary["credits"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|c| c["id"].as_str().is_some_and(|id| Some(id) != spent))
        .collect();
    let expires = |c: &Json| c["expiresAt"].as_str().and_then(epoch_secs);
    credits.sort_by_key(|c| expires(c).unwrap_or(i64::MAX));
    let mut count = summary["availableCount"].as_u64().unwrap_or(credits.len() as u64);
    if spent.is_some() {
        count = count.saturating_sub(1);
    }
    let list = credits
        .into_iter()
        .map(|c| {
            let mut fields = vec![
                ("id", Value::from(c["id"].as_str().unwrap_or_default())),
                ("title", Value::from(c["title"].as_str().unwrap_or("Full reset"))),
            ];
            if let Some(scope) = c["description"].as_str().filter(|s| !s.is_empty()) {
                fields.push(("scope", Value::from(scope)));
            }
            if let Some(at) = expires(c) {
                fields.push(("expires", Value::from(at as f64)));
            }
            Value::record(fields)
        })
        .collect();
    (count, list)
}

fn account_value(account: &Json, reset: Option<&Reset>, cloud: bool) -> Value {
    let windows = account["usageWindows"].as_array().cloned().unwrap_or_default();
    let week = windows
        .iter()
        .position(|w| {
            w["label"]
                .as_str()
                .is_some_and(|l| l.to_ascii_lowercase().contains("week") || l.contains('7'))
        })
        .or((windows.len() > 1).then_some(1));
    let who = account_name(account);
    let stale = |r: &Reset| account["usageFetchedAt"].as_i64().is_none_or(|at| at <= r.at);
    let started_over = reset.is_some_and(|r| r.state == "reset" && stale(r));
    let spent = reset.filter(|r| matches!(r.state, "reset" | "gone") && stale(r)).map(|r| r.credit.as_str());
    let (session, week_used) = if started_over {
        (0., 0.)
    } else {
        (fraction(windows.first()), fraction(week.and_then(|i| windows.get(i))))
    };
    let mut fields = vec![
        ("id", Value::from(account["id"].as_str().unwrap_or_default())),
        ("email", Value::from(who)),
        ("plan", Value::from(account["planLabel"].as_str().unwrap_or(""))),
        ("credit_meter", Value::Bool(account["authKind"].as_str() == Some("api-key")
            && windows.first().and_then(|w| w["label"].as_str()) == Some("Credit used"))),
        ("session", Value::from(session)),
        ("week", Value::from(week_used)),
        ("active", Value::Bool(account["active"].as_bool().unwrap_or(false))),
        ("switchable", Value::Bool(can_switch(account, cloud))),
        ("provider", account["provider"].as_str().map_or(Value::Nil, Value::from)),
        ("key", Value::Bool(account["authKind"].as_str() == Some("api-key"))),
        (
            "named",
            Value::Bool(account["authKind"].as_str() == Some("api-key") && account["displayName"].as_str().is_some()),
        ),
    ];
    if invalid(account) {
        fields.push(("invalid", Value::Bool(true)));
        if let Some(why) = account["invalidReason"].as_str() {
            fields.push(("invalid_reason", Value::from(why)));
        }
    }
    if account["codexResetCredits"].is_object() {
        let (count, list) = banked(&account["codexResetCredits"], spent);
        fields.push(("banked", Value::from(count as f64)));
        fields.push(("resets", Value::List(list.into())));
    }
    if let Some(r) = reset {
        let mut word = vec![("state", Value::from(r.state))];
        if let Some(why) = r.why {
            word.push(("why", Value::from(why)));
        }
        fields.push(("reset", Value::record(word)));
    }
    for (name, window) in [("session_resets", windows.first()), ("week_resets", week.and_then(|i| windows.get(i)))] {
        if let Some(at) = window.and_then(|w| w["resetsAt"].as_str()).and_then(epoch_secs) {
            fields.push((name, Value::from(at as f64)));
        }
    }
    Value::record(fields)
}

struct PendingSwitch {
    id: u64,
    harness: String,
    account: String,
    base_version: u64,
    queued: bool,
}

#[derive(Default)]
struct DeviceAccounts {
    accounts: Vec<Json>,
    seen: bool,
    asked: bool,
    last_forced: Option<(Instant, u64)>,
    force_token: u64,
    next_load: u64,
    applied_load: u64,
    rows_version: u64,
    switch_seq: u64,
    pending_switches: Vec<PendingSwitch>,
}

struct PendingSwitchGuard {
    agents: Rc<Agents>,
    key: String,
    switch_id: Option<u64>,
}

impl PendingSwitchGuard {
    fn clear(&mut self) {
        if let Some(id) = self.switch_id.take() {
            self.agents.remove_pending_switch(&self.key, id);
        }
    }
}

impl Drop for PendingSwitchGuard {
    fn drop(&mut self) {
        if let Some(id) = self.switch_id.take() {
            self.agents.rollback_optimistic_switch(&self.key, Some(id));
        }
    }
}

struct SwitchLockGuard {
    agents: Rc<Agents>,
    key: String,
    permit: Option<tokio::sync::OwnedSemaphorePermit>,
    lock: Option<std::sync::Arc<tokio::sync::Semaphore>>,
}

impl Drop for SwitchLockGuard {
    fn drop(&mut self) {
        self.permit.take();
        self.lock.take();
        self.agents.prune_switch_lock(&self.key);
    }
}

struct ForceReservation {
    agents: Rc<Agents>,
    key: String,
    token: Option<u64>,
}

impl ForceReservation {
    fn keep(&mut self) {
        self.token = None;
    }
}

impl Drop for ForceReservation {
    fn drop(&mut self) {
        if let Some(token) = self.token.take() {
            self.agents.clear_failed_force(&self.key, token);
        }
    }
}

fn changed_logins(before: &[Json], after: &[Json]) -> Vec<String> {
    fn logins(accounts: &[Json]) -> BTreeMap<String, Vec<(String, bool)>> {
        let mut by: BTreeMap<String, Vec<(String, bool)>> = BTreeMap::new();
        for a in accounts {
            if let (Some(harness), Some(id)) = (a["harness"].as_str(), a["id"].as_str()) {
                by.entry(harness.into()).or_default().push((id.into(), a["active"].as_bool() == Some(true)));
            }
        }
        for list in by.values_mut() {
            list.sort();
        }
        by
    }
    let (before, after) = (logins(before), logins(after));
    let changed: std::collections::BTreeSet<String> = before
        .keys()
        .chain(after.keys())
        .filter(|h| before.get(*h) != after.get(*h))
        .cloned()
        .collect();
    changed.into_iter().collect()
}

const DEVICE_USAGE_MIN: Duration = Duration::from_secs(30);
const DEVICE_USAGE_POLL: Duration = Duration::from_secs(5 * 60);

fn mark_switched(accounts: &mut [Json], harness: &str, account: &str) {
    let provider = accounts
        .iter()
        .find(|a| a["harness"] == harness && a["id"] == account)
        .map(|a| a["provider"].clone());
    let Some(provider) = provider else { return };
    for row in accounts.iter_mut() {
        if row["harness"] == harness && row["provider"] == provider {
            row["active"] = Json::Bool(row["id"] == account);
        }
    }
}

fn device_accounts_value(accounts: &[Json], cloud: bool) -> Value {
    let mut by: BTreeMap<&str, Vec<Value>> = BTreeMap::new();
    for account in accounts {
        let Some(harness) = account["harness"].as_str() else { continue };
        let Ok(id) = serde_json::from_value::<zeron_proto::HarnessId>(account["harness"].clone()) else {
            continue;
        };
        if !zeron_proto::providers::signs_in(id) {
            continue;
        }
        let windows: Vec<Value> = account["usageWindows"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|w| {
                Value::record([
                    ("label", Value::from(w["label"].as_str().unwrap_or_default())),
                    ("used", Value::from(w["usedFraction"].as_f64().unwrap_or(0.).clamp(0., 1.))),
                ])
            })
            .collect();
        let mut fields = vec![
            ("id", Value::from(account["id"].as_str().unwrap_or_default())),
            ("email", Value::from(account_name(account))),
            ("plan", Value::from(account["planLabel"].as_str().unwrap_or(""))),
            ("active", Value::Bool(account["active"].as_bool().unwrap_or(false))),
            // (Never to a key its provider rejected: the engine refuses that
            // switch anyway.)
            ("can_switch", Value::Bool(can_switch(account, cloud) && !invalid(account))),
            ("windows", Value::List(windows.into())),
        ];
        if let Some(provider) = account["provider"].as_str().filter(|_| zeron_proto::providers::groups_by_provider(id)) {
            fields.push(("provider", Value::from(provider)));
            fields.push(("group", Value::from(zeron_proto::providers::account_group_label(id, provider).as_str())));
        }
        if let Some(error) = account["invalidReason"].as_str().filter(|_| invalid(account)).or(account["usageError"].as_str()) {
            fields.push(("error", Value::from(error)));
        }
        if invalid(account) {
            fields.push(("invalid", Value::Bool(true)));
        }
        by.entry(harness).or_default().push(Value::record(fields));
    }
    Value::record(by.into_iter().map(|(harness, rows)| (harness, Value::List(rows.into()))))
}

fn invalid(account: &Json) -> bool {
    account["invalid"].as_bool().unwrap_or(false)
}

fn can_switch(account: &Json, cloud: bool) -> bool {
    account["switchable"].as_bool().unwrap_or(false)
        && (cloud || account["harness"].as_str().and_then(harness_id).is_some_and(zeron_proto::providers::switches_accounts))
}

fn account_name(account: &Json) -> &str {
    account["email"].as_str().or_else(|| account["displayName"].as_str()).unwrap_or("Signed in")
}

fn epoch_secs(s: &str) -> Option<i64> {
    let num = |r: std::ops::Range<usize>| s.get(r)?.parse::<i64>().ok();
    let (y, mo, d) = (num(0..4)?, num(5..7)?, num(8..10)?);
    let (h, mi, sec) = (num(11..13)?, num(14..16)?, num(17..19)?);
    if s.get(4..5) != Some("-") || !matches!(s.get(10..11), Some("T" | "t" | " ")) {
        return None;
    }
    let rest = s.get(19..)?;
    let rest = rest.trim_start_matches(|c: char| c == '.' || c.is_ascii_digit());
    let offset = match rest {
        "Z" | "z" => 0,
        _ => {
            let sign = match rest.get(0..1)? {
                "+" => 1,
                "-" => -1,
                _ => return None,
            };
            let oh: i64 = rest.get(1..3)?.parse().ok()?;
            let om: i64 = rest.get(4..6)?.parse().ok()?;
            sign * (oh * 3600 + om * 60)
        }
    };
    let y = if mo <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if mo > 2 { mo - 3 } else { mo + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(days * 86_400 + h * 3600 + mi * 60 + sec - offset)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cloud_groups_follow_what_cloud_runs() {
        let named = |groups: &[Group]| -> Vec<(String, Option<String>, Option<String>)> {
            groups.iter().map(|g| (g.provider.clone(), g.login.clone(), g.key.clone())).collect()
        };
        let row = |group: &str, login: Option<&str>, key: Option<&str>| {
            (group.to_string(), login.map(String::from), key.map(String::from))
        };
        let pi = provider_groups_on(
            zeron_proto::HarnessId::Pi,
            &[json!({ "id": "codex:a", "harness": "pi", "provider": "openai-codex" })],
            true,
        );
        assert_eq!(
            named(&pi)[..4],
            [
                row("openai-codex", Some("ChatGPT"), None),
                row("anthropic", Some("Claude"), Some("Anthropic")),
                row("github-copilot", Some("GitHub Copilot"), None),
                row("openai", None, Some("OpenAI")),
            ]
        );
        assert_eq!(pi[0].rows, [0]);
        let hermes = provider_groups_on(zeron_proto::HarnessId::Hermes, &[], true);
        let logins: Vec<_> = hermes.iter().filter_map(|g| g.login.clone()).collect();
        assert_eq!(logins, ["ChatGPT", "Nous Portal", "xAI"]);
        let claude = provider_groups_on(zeron_proto::HarnessId::ClaudeCode, &[], true);
        assert_eq!(named(&claude), [row("anthropic", Some("Claude Code"), Some("Anthropic"))]);
        let muse = provider_groups_on(zeron_proto::HarnessId::Muse, &[], true);
        assert_eq!(named(&muse), [row("meta", Some("Muse Code"), Some("Meta"))]);
        let cursor = provider_groups_on(zeron_proto::HarnessId::Cursor, &[], true);
        assert_eq!(named(&cursor), [row("cursor", Some("Cursor"), Some("Cursor"))]);
    }

    #[test]
    fn a_cloud_cards_key_is_the_vendor_key_its_group_takes() {
        use zeron_proto::VaultProvider as V;
        assert_eq!(cloud_key_provider("claude-code", "anthropic"), Some(V::AnthropicKey));
        assert_eq!(cloud_key_provider("pi", "openrouter"), Some(V::OpenrouterKey));
        assert_eq!(cloud_key_provider("hermes", "gemini"), Some(V::GeminiKey));
        assert_eq!(cloud_key_provider("opencode", "vercel"), Some(V::AiGatewayKey));
        assert_eq!(cloud_key_provider("antigravity", "gemini"), Some(V::GeminiKey));
        assert_eq!(cloud_key_provider("grok", "xai-key"), Some(V::XaiKey));
        assert_eq!(cloud_key_provider("pi", "openai-codex"), None, "a sign-in's group takes no key");
        assert_eq!(cloud_key_provider("devin", "devin"), None);
        assert_eq!(cloud_key_provider("nope", "anthropic"), None);
    }

    #[test]
    fn only_an_agent_whose_logins_changed_has_its_models_looked_up_again() {
        let row = |harness: &str, id: &str, active: bool, used: f64| {
            json!({ "id": id, "harness": harness, "active": active, "usageWindows": [{ "used": used }] })
        };
        let before = vec![row("pi", "chatgpt-a", true, 0.1), row("codex", "c1", true, 0.2)];
        let after = vec![row("pi", "chatgpt-a", true, 0.5), row("codex", "c1", true, 0.9)];
        assert!(changed_logins(&before, &after).is_empty());
        let signed_in = vec![
            row("pi", "chatgpt-a", true, 0.1),
            row("pi", "claude-b", true, 0.0),
            row("codex", "c1", true, 0.2),
        ];
        assert_eq!(changed_logins(&before, &signed_in), ["pi"]);
        let switched = vec![
            row("pi", "chatgpt-a", true, 0.1),
            row("codex", "c1", false, 0.2),
            row("codex", "c2", true, 0.0),
        ];
        assert_eq!(changed_logins(&before, &switched), ["codex"]);
        assert_eq!(changed_logins(&before, &[row("codex", "c1", true, 0.2)]), ["pi"]);
        let both = vec![row("pi", "chatgpt-b", true, 0.1), row("codex", "c2", true, 0.2)];
        assert_eq!(changed_logins(&before, &both), ["codex", "pi"]);
        let mut optimistic = before.clone();
        optimistic.push(row("pi", "chatgpt-c", false, 0.0));
        let mut engine_said = optimistic.clone();
        mark_switched(&mut engine_said, "pi", "chatgpt-c");
        assert_eq!(changed_logins(&optimistic, &engine_said), ["pi"]);
    }

    #[test]
    fn a_switch_moves_only_its_own_login_group() {
        let mut accounts = vec![
            json!({ "id": "a", "harness": "claude-code", "provider": null, "active": true }),
            json!({ "id": "b", "harness": "claude-code", "provider": null, "active": false }),
            json!({ "id": "c", "harness": "codex", "provider": null, "active": true }),
            json!({ "id": "d", "harness": "cursor", "provider": "x", "active": true }),
            json!({ "id": "e", "harness": "cursor", "provider": "y", "active": false }),
            json!({ "id": "f", "harness": "cursor", "provider": "y", "active": true }),
        ];
        mark_switched(&mut accounts, "claude-code", "b");
        mark_switched(&mut accounts, "cursor", "e");
        let active: Vec<&str> =
            accounts.iter().filter(|a| a["active"] == true).map(|a| a["id"].as_str().unwrap()).collect();
        assert_eq!(active, ["b", "c", "d", "e"]);
        mark_switched(&mut accounts, "claude-code", "nobody");
        assert_eq!(accounts[1]["active"], true);
    }

    #[test]
    fn a_device_lists_only_agents_that_sign_in_and_report_usage() {
        let value = device_accounts_value(&[
            json!({ "id": "a", "harness": "claude-code", "email": "a@example.test", "active": true, "switchable": true,
                "planLabel": "Max", "usageWindows": [{ "label": "Week", "usedFraction": 1.4 }] }),
            json!({ "id": "b", "harness": "antigravity", "active": true, "switchable": true }),
            json!({ "id": "c", "harness": "hermes", "active": true, "switchable": true, "usageError": "no" }),
            json!({ "id": "d", "harness": "acp.someone", "active": true }),
        ], false);
        let Value::Map(_) = &value else { panic!("a record") };
        let rows = value.field("claude-code").expect("claude").list().to_vec();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].field("email").map(text).as_deref(), Some("a@example.test"));
        assert!(rows[0].field("can_switch").is_some_and(Value::truthy));
        let windows = rows[0].field("windows").unwrap().list().to_vec();
        assert_eq!(windows[0].field("used").and_then(Value::as_f64), Some(1.0));
        let antigravity = value.field("antigravity").expect("antigravity").list().to_vec();
        assert!(antigravity[0].field("windows").unwrap().list().is_empty());
        assert!(value.field("acp.someone").is_none());
        let hermes = value.field("hermes").expect("hermes").list().to_vec();
        assert!(!hermes[0].field("can_switch").is_some_and(Value::truthy));
        assert_eq!(hermes[0].field("error").map(text).as_deref(), Some("no"));
        let cloud = device_accounts_value(&[json!({ "id": "c", "harness": "hermes", "active": false, "switchable": true })], true);
        assert!(cloud.field("hermes").unwrap().list()[0].field("can_switch").is_some_and(Value::truthy));
    }

    #[test]
    fn a_per_provider_agents_accounts_group_by_provider() {
        let pi = harness_id("pi").unwrap();
        let accounts = [
            json!({ "id": "c1", "harness": "pi", "provider": "anthropic", "active": true }),
            json!({ "id": "o1", "harness": "pi", "provider": "openai-codex", "active": false }),
            json!({ "id": "o2", "harness": "pi", "provider": "openai-codex", "active": true }),
            json!({ "id": "k1", "harness": "pi", "provider": "kimi-coding", "active": true }),
        ];
        let groups = provider_groups(pi, &accounts);
        let shape: Vec<(&str, &str, Vec<usize>, Option<&str>, Option<&str>)> = groups
            .iter()
            .map(|g| (g.provider.as_str(), g.name.as_str(), g.rows.clone(), g.login.as_deref(), g.key.as_deref()))
            .collect();
        assert_eq!(&shape[..3], &[
            ("openai-codex", "ChatGPT", vec![1, 2], Some("ChatGPT"), None),
            ("anthropic", "Anthropic", vec![0], Some("Claude"), Some("Anthropic")),
            ("github-copilot", "GitHub Copilot", vec![], Some("GitHub Copilot"), None),
        ]);
        assert!(shape.iter().any(|g| g.0 == "openrouter" && g.4 == Some("OpenRouter") && g.2.is_empty()));
        let kimi = shape.last().unwrap();
        assert_eq!((kimi.0, kimi.2.clone(), kimi.3, kimi.4), ("kimi-coding", vec![3], None, None));
        let old = provider_groups(pi, &[json!({ "id": "x", "harness": "pi" })]);
        assert_eq!(old[0].rows, [0]);
    }

    #[test]
    fn a_device_says_each_accounts_provider_where_its_agent_keeps_one_per_provider() {
        let value = device_accounts_value(&[
            json!({ "id": "o1", "harness": "pi", "provider": "openai-codex", "active": true, "switchable": true }),
            json!({ "id": "g1", "harness": "pi", "provider": "github-copilot", "active": true, "switchable": true }),
            json!({ "id": "x1", "harness": "grok", "provider": "issuer", "active": true, "switchable": true }),
        ], false);
        let pi = value.field("pi").expect("pi").list().to_vec();
        assert_eq!(pi[0].field("provider").map(text).as_deref(), Some("openai-codex"));
        assert_eq!(pi[0].field("group").map(text).as_deref(), Some("ChatGPT"));
        assert_eq!(pi[1].field("group").map(text).as_deref(), Some("GitHub Copilot"));
        let grok = value.field("grok").expect("grok").list().to_vec();
        assert!(grok[0].field("provider").is_none());
        let logins = logins_value();
        let pi_logins = logins.field("pi").expect("pi");
        let copilot = pi_logins.field("github-copilot").expect("copilot");
        assert_eq!(copilot.field("login").map(text).as_deref(), Some("GitHub Copilot"));
        let openrouter = pi_logins.field("openrouter").expect("openrouter");
        assert_eq!(openrouter.field("key").map(text).as_deref(), Some("OpenRouter"));
        assert!(!openrouter.field("login").is_some_and(|v| v.truthy()));
        assert!(logins.field("claude-code").is_none());
    }

    #[test]
    fn accounts_read_their_two_windows() {
        let account = json!({
            "id": "a1", "harness": "codex", "email": "a@example.com", "planLabel": "Pro",
            "active": true,
            "usageWindows": [
                { "label": "5h", "usedFraction": 0.25 },
                { "label": "Weekly", "usedFraction": 1.4 }
            ]
        });
        let value = account_value(&account, None, false);
        assert_eq!(value.field("session").and_then(Value::as_f64), Some(0.25));
        assert_eq!(value.field("week").and_then(Value::as_f64), Some(1.0));
        assert_eq!(value.field("plan").map(text).as_deref(), Some("Pro"));
        assert_eq!(value.field("session_resets"), None);
        let timed = account_value(&json!({
            "id": "a3", "usageWindows": [{ "label": "5h", "usedFraction": 1.0, "resetsAt": "2026-11-01T15:45:00Z" }]
        }), None, false);
        assert_eq!(timed.field("session_resets").and_then(Value::as_f64), Some(1_793_547_900.0));
        assert_eq!(epoch_secs("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(epoch_secs("2026-11-01T16:45:00.250+01:00"), Some(1_793_547_900));
        assert_eq!(epoch_secs("2000-02-29T12:00:00-05:30"), Some(951_845_400));
        assert_eq!(epoch_secs("soon"), None);
        let bare = account_value(&json!({ "id": "a2", "active": false }), None, false);
        assert_eq!(bare.field("email").map(text).as_deref(), Some("Signed in"));
        assert_eq!(bare.field("week").and_then(Value::as_f64), Some(0.));
        assert_eq!(bare.field("banked"), None);
        assert_eq!(bare.field("resets"), None);
    }

    #[test]
    fn a_rejected_key_is_shown_to_remove_never_to_switch_to() {
        let dead = json!({
            "id": "c1", "harness": "cursor", "email": "a@example.com", "active": false,
            "switchable": true, "invalid": true, "invalidReason": "Key rejected — sign in again",
            "usageError": "Key rejected — sign in again"
        });
        let value = account_value(&dead, None, false);
        assert!(value.field("invalid").is_some_and(Value::truthy));
        assert_eq!(value.field("invalid_reason").map(text).as_deref(), Some("Key rejected — sign in again"));
        let live = json!({ "id": "c2", "harness": "cursor", "email": "b@example.com", "active": true, "switchable": true });
        let value = account_value(&live, None, false);
        assert_eq!(value.field("invalid"), None);
        // The composer's rows alike: no switch to it.
        let composer = device_accounts_value(&[dead, live], false);
        let rows = composer.field("cursor").expect("cursor").list().to_vec();
        assert!(!rows[0].field("can_switch").is_some_and(Value::truthy));
        assert!(rows[0].field("invalid").is_some_and(Value::truthy));
        assert_eq!(rows[0].field("error").map(text).as_deref(), Some("Key rejected — sign in again"));
        assert!(rows[1].field("can_switch").is_some_and(Value::truthy));
    }

    fn ids(value: &Value) -> Vec<String> {
        match value.field("resets") {
            Some(Value::List(list)) => list.iter().filter_map(|c| c.field("id").map(text)).collect(),
            _ => Vec::new(),
        }
    }

    fn codex(fetched_at: i64) -> Json {
        json!({
            "id": "codex:a", "harness": "codex", "email": "ada@example.com", "planLabel": "Plus",
            "active": true, "usageFetchedAt": fetched_at,
            "usageWindows": [
                { "label": "5h", "usedFraction": 1.0 },
                { "label": "Weekly", "usedFraction": 0.64 }
            ],
            "codexResetCredits": {
                "availableCount": 3,
                "credits": [
                    { "id": "late", "title": "Full reset (Weekly + 5 hr)", "description": null, "expiresAt": "2026-11-12T00:00:00Z" },
                    { "id": "undated", "title": "Full reset", "description": "Week and session", "expiresAt": null },
                    { "id": "soon", "title": "Full reset (Weekly + 5 hr)", "description": "Week and session", "expiresAt": "2026-11-04T00:00:00Z" }
                ]
            }
        })
    }

    #[test]
    fn codex_accounts_bank_resets_soonest_first() {
        let value = account_value(&codex(1000), None, false);
        assert_eq!(value.field("banked").and_then(Value::as_f64), Some(3.));
        assert_eq!(ids(&value), ["soon", "late", "undated"]);
        let Some(Value::List(list)) = value.field("resets") else { panic!("no resets") };
        assert_eq!(list[0].field("scope").map(text).as_deref(), Some("Week and session"));
        assert_eq!(list[0].field("expires").and_then(Value::as_f64), Some(1_793_750_400.));
        assert_eq!(list[1].field("scope"), None);
        assert_eq!(list[2].field("expires"), None);
        assert_eq!(value.field("reset"), None);
        let none = account_value(&json!({ "id": "x", "codexResetCredits": { "availableCount": 0, "credits": [] } }), None, false);
        assert_eq!(none.field("banked").and_then(Value::as_f64), Some(0.));
        assert!(ids(&none).is_empty());
    }

    #[test]
    fn a_reset_shows_what_it_did_until_fresh_usage_lands() {
        let used = Reset { state: "reset", why: None, credit: "soon".into(), at: 2000, generation: 1 };
        let value = account_value(&codex(1000), Some(&used), false);
        assert_eq!(value.field("session").and_then(Value::as_f64), Some(0.));
        assert_eq!(value.field("week").and_then(Value::as_f64), Some(0.));
        assert_eq!(value.field("banked").and_then(Value::as_f64), Some(2.));
        assert_eq!(ids(&value), ["late", "undated"]);
        assert_eq!(value.field("reset").and_then(|r| r.field("state")).map(text).as_deref(), Some("reset"));
        let fresh = account_value(&codex(3000), Some(&used), false);
        assert_eq!(fresh.field("session").and_then(Value::as_f64), Some(1.));
        assert_eq!(fresh.field("banked").and_then(Value::as_f64), Some(3.));
        let failed = Reset { state: "failed", why: Some("mismatch"), credit: "soon".into(), at: 2000, generation: 2 };
        let value = account_value(&codex(1000), Some(&failed), false);
        assert_eq!(value.field("session").and_then(Value::as_f64), Some(1.));
        assert_eq!(value.field("banked").and_then(Value::as_f64), Some(3.));
        assert_eq!(value.field("reset").and_then(|r| r.field("why")).map(text).as_deref(), Some("mismatch"));
    }

    #[test]
    fn reset_outcomes_and_refusals_read_as_words() {
        assert_eq!(reset_state(Some("reset")), ("reset", None));
        assert_eq!(reset_state(Some("already_redeemed")), ("reset", None));
        assert_eq!(reset_state(Some("nothing_to_reset")), ("nothing", None));
        assert_eq!(reset_state(Some("no_credit")), ("gone", None));
        assert_eq!(reset_state(Some("something_new")), ("failed", Some("failed")));
        assert_eq!(reset_state(None), ("failed", Some("failed")));
        assert_eq!(reset_failure("Codex returned a different account. Refresh Accounts and try again."), "mismatch");
        assert_eq!(reset_failure("This Codex login could not be verified for reset redemption."), "signed_out");
        assert_eq!(reset_failure("This Codex login needs to be refreshed."), "signed_out");
        assert_eq!(reset_failure("This Codex account is no longer saved."), "missing");
        assert_eq!(reset_failure("offline"), "offline");
        assert_eq!(reset_failure("Could not use Codex reset: 500"), "failed");
    }

    #[test]
    fn paste_code_errors_distinguish_retryable_from_terminal() {
        // Retryable errors where the engine kept the login flow open: keep paste form open.
        assert!(is_retryable_paste_error("That code looks empty — paste the authorization code or callback URL."));
        assert!(is_retryable_paste_error("That code looks empty — paste the whole code."));
        assert!(is_retryable_paste_error("Paste a single-line authorization code or callback URL."));
        assert!(is_retryable_paste_error("That's the sign-in link, not the callback URL or code from Google — finish signing in and paste the code shown."));
        assert!(is_retryable_paste_error("This sign-in is already finishing — wait a moment."));
        assert!(is_retryable_paste_error("vault temporarily unavailable"));
        assert!(is_retryable_paste_error("Save credential failed: 503 — try again."));
        assert!(is_retryable_paste_error("Anthropic rejected the code (400) — try again."));
        assert!(is_retryable_paste_error("token exchange failed: connection reset"));
        assert!(is_retryable_paste_error("Could not identify the signed-in account."));

        // Terminal failures where the CLI/engine consumed or removed the flow: close paste form.
        assert!(!is_retryable_paste_error("This sign-in attempt expired — start again."));
        assert!(!is_retryable_paste_error("This sign-in attempt already completed — start again."));
        assert!(!is_retryable_paste_error("Antigravity reported a successful sign-in, but saved no Google login."));
        assert!(!is_retryable_paste_error("Antigravity saved a Google login zeron can't read."));
        assert!(!is_retryable_paste_error("Sign-in cancelled."));
        assert!(!is_retryable_paste_error("protocol error: Antigravity sign-in failed: invalid_grant"));
        assert!(!is_retryable_paste_error("protocol error: Antigravity sign-in did not complete within 60s"));
        assert!(!is_retryable_paste_error("protocol error: Antigravity sign-in process failed: broken pipe"));
        assert!(!is_retryable_paste_error("protocol error: failed sending authorization code to Antigravity: epipe"));
        assert!(!is_retryable_paste_error("unexpected fatal save failure"));
    }

    #[test]
    fn idempotency_keys_are_fresh_uuids() {
        let (a, b) = (idempotency_key(), idempotency_key());
        assert_ne!(a, b);
        assert_eq!(a.len(), 36);
        assert_eq!(&a[14..15], "4");
        assert!(matches!(&a[19..20], "8" | "9" | "a" | "b"));
    }

    #[test]
    fn only_web_and_loopback_pages_open() {
        assert!(openable("https://claude.ai/oauth/authorize?x=1"));
        assert!(openable("http://localhost:1455/auth"));
        assert!(!openable("file:///etc/passwd"));
        assert!(!openable("javascript:alert(1)"));
    }

    #[test]
    fn busy_paste_error_is_not_terminal() {
        assert!(is_retryable_paste_error(
            "This sign-in is already finishing — wait a moment."
        ));
        assert!(!is_retryable_paste_error(
            "This sign-in attempt expired — start again."
        ));
        assert!(!is_retryable_paste_error("Sign-in cancelled."));
    }

    #[test]
    fn watched_devices_clear_throttle_on_reconnect_and_failed_load() {
        let agents = Rc::new(Agents::new());
        let started = Instant::now();
        {
            let mut devices = agents.device_accounts.borrow_mut();
            devices.insert(
                String::new(),
                DeviceAccounts {
                    asked: true,
                    ..DeviceAccounts::default()
                },
            );
            devices.insert(
                "cloud".into(),
                DeviceAccounts {
                    last_forced: Some((started, 1)),
                    force_token: 1,
                    ..DeviceAccounts::default()
                },
            );
        }

        let fresh_snapshot = json!({
            "accounts": [{ "harness": "claude-code", "id": "new-acct", "active": true }]
        });
        let stale_snapshot = json!({
            "accounts": [{ "harness": "claude-code", "id": "old-acct", "active": true }]
        });

        let (paint_gen, token1, gen1) = agents.reserve_device_load("", true).unwrap();
        let paint_gen = paint_gen.unwrap();
        let token1 = token1.unwrap();
        assert!(agents.reserve_device_load("", true).is_none());
        let failed_settings_gen = agents.start_device_load("");
        assert!(
            agents.is_current_device_load("", paint_gen) && agents.is_current_device_load("", gen1),
            "starting a newer Settings load must not invalidate an in-flight watched load before Settings succeeds"
        );
        assert!(agents.keep_device_if_current("".into(), paint_gen, &stale_snapshot));
        assert!(
            agents.keep_device_if_current("".into(), gen1, &fresh_snapshot),
            "when the newer Settings load fails, the earlier watched load must still apply both paint and forced snapshots"
        );
        assert_eq!(agents.device_accounts.borrow()[""].accounts[0]["id"], "new-acct");
        assert_eq!(agents.accounts.borrow()["claude-code"][0]["id"], "new-acct");
        assert!(agents.is_current_device_load("", failed_settings_gen));
        drop(ForceReservation {
            agents: agents.clone(),
            key: String::new(),
            token: Some(token1),
        });
        assert!(agents.device_accounts.borrow()[""].last_forced.is_none());

        let (_, token2, gen2) = agents.reserve_device_load("", true).unwrap();
        let token2 = token2.unwrap();
        assert_ne!(token1, token2);
        drop(ForceReservation {
            agents: agents.clone(),
            key: String::new(),
            token: Some(token1),
        });
        assert!(
            agents.device_accounts.borrow()[""].last_forced.is_some(),
            "stale reservation token must not clear a newer force reservation"
        );
        let mut kept = ForceReservation {
            agents: agents.clone(),
            key: String::new(),
            token: Some(token2),
        };
        kept.keep();
        drop(kept);
        assert!(agents.device_accounts.borrow()[""].last_forced.is_some());

        let keys = agents.take_watched_device_keys();
        assert_eq!(keys, vec![String::new()]);
        assert!(agents.device_accounts.borrow()[""].last_forced.is_none());
        assert!(agents.device_accounts.borrow()["cloud"].last_forced.is_some());
        assert!(
            !agents.is_current_device_load("", gen2),
            "reconnect must invalidate pre-reconnect in-flight loads"
        );
        assert!(!agents.keep_device_if_current("".into(), gen2, &stale_snapshot));

        let (_, discarded_token, discarded_gen) = agents.reserve_device_load("", true).unwrap();
        let discarded_token = discarded_token.unwrap();
        let newer_settings_gen = agents.start_device_load("");
        assert!(agents.keep_device_if_current("".into(), newer_settings_gen, &fresh_snapshot));
        let discarded_reservation = ForceReservation {
            agents: agents.clone(),
            key: String::new(),
            token: Some(discarded_token),
        };
        assert!(
            !agents.keep_device_if_current("".into(), discarded_gen, &stale_snapshot),
            "once a newer Settings snapshot succeeds, an older watched snapshot must be discarded"
        );
        drop(discarded_reservation);
        assert!(
            agents.device_accounts.borrow()[""].last_forced.is_none(),
            "discarded stale watched snapshot must release its force throttle"
        );

        let before_mutation_gen = agents.start_device_load("");
        agents.invalidate_device_loads("");
        assert!(
            !agents.keep_device_if_current("".into(), before_mutation_gen, &stale_snapshot),
            "account mutations must invalidate prior in-flight reads"
        );

        let settings_for_a_gen = agents.start_device_load("");
        *agents.target.borrow_mut() = Some("device-b".into());
        assert!(
            agents.keep_device_if_current("".into(), settings_for_a_gen, &stale_snapshot),
            "Settings reply for device A arriving after navigating to B must still update device A's cache"
        );
        assert_eq!(
            agents.device_accounts.borrow()[""].accounts[0]["id"],
            "old-acct"
        );
        assert_eq!(
            agents.accounts.borrow()["claude-code"][0]["id"],
            "new-acct",
            "reply for a non-selected device must not overwrite Settings target accounts"
        );

        let three_accounts = json!({
            "accounts": [
                { "harness": "claude-code", "id": "acct-1", "active": true },
                { "harness": "claude-code", "id": "acct-2", "active": false },
                { "harness": "claude-code", "id": "acct-3", "active": false }
            ]
        });
        let post_reconnect = json!({
            "accounts": [
                { "harness": "claude-code", "id": "acct-4", "active": true }
            ]
        });
        let shown = |agents: &Agents| {
            let devices = agents.device_accounts.borrow();
            Agents::displayed_device_accounts(&devices[""])
        };
        let active_id = |agents: &Agents| {
            shown(agents)
                .into_iter()
                .find(|a| a["active"].as_bool() == Some(true))
                .and_then(|a| a["id"].as_str().map(str::to_owned))
        };

        let seed_gen = agents.start_device_load("");
        assert!(agents.keep_device_if_current("".into(), seed_gen, &three_accounts));
        assert_eq!(active_id(&agents).as_deref(), Some("acct-1"));

        let opt_v1 = agents.begin_optimistic_switch("", "claude-code", "acct-2");
        assert_eq!(active_id(&agents).as_deref(), Some("acct-2"));
        let _ = agents.take_watched_device_keys();
        assert!(
            agents.rollback_optimistic_switch("", opt_v1),
            "failed switch must still roll back if reconnect has not yet applied replacement rows"
        );
        assert_eq!(active_id(&agents).as_deref(), Some("acct-1"));

        let sw_b = agents.begin_optimistic_switch("", "claude-code", "acct-2");
        assert_eq!(active_id(&agents).as_deref(), Some("acct-2"));
        let sw_c = agents.begin_optimistic_switch("", "claude-code", "acct-3");
        assert_eq!(active_id(&agents).as_deref(), Some("acct-3"));
        assert!(agents.rollback_optimistic_switch("", sw_c));
        assert_eq!(
            active_id(&agents).as_deref(),
            Some("acct-2"),
            "while the first switch is still in flight, second failure falls back to the first pending switch"
        );
        assert!(agents.rollback_optimistic_switch("", sw_b));
        assert_eq!(
            active_id(&agents).as_deref(),
            Some("acct-1"),
            "when both overlapping switches fail and the second fails first, authoritative acct-1 must be restored"
        );

        let guard_sw = PendingSwitchGuard {
            agents: agents.clone(),
            key: String::new(),
            switch_id: agents.begin_optimistic_switch("", "claude-code", "acct-3"),
        };
        assert_eq!(active_id(&agents).as_deref(), Some("acct-3"));
        drop(guard_sw);
        assert_eq!(
            active_id(&agents).as_deref(),
            Some("acct-1"),
            "dropping an in-flight switch future must roll back its optimistic state"
        );

        let opt_v2 = agents.begin_optimistic_switch("", "claude-code", "acct-2");
        let _ = agents.take_watched_device_keys();
        let reconnect_gen = agents.start_device_load("");
        assert!(agents.keep_device_if_current("".into(), reconnect_gen, &post_reconnect));
        assert!(
            !agents.rollback_optimistic_switch("", opt_v2),
            "failed switch must not roll back over a newer applied reconnect snapshot"
        );
        assert_eq!(active_id(&agents).as_deref(), Some("acct-4"));

        *agents.harnesses.borrow_mut() = vec![json!({ "id": "codex" })];
        assert!(!agents.apply_harness_mutation(
            Some("device-a"),
            vec![json!({ "id": "claude-code" })],
        ));
        assert_eq!(agents.harnesses.borrow()[0]["id"], "codex");
        assert!(agents.apply_harness_mutation(
            Some("device-b"),
            vec![json!({ "id": "claude-code" })],
        ));
        assert_eq!(agents.harnesses.borrow()[0]["id"], "claude-code");

        *agents.target.borrow_mut() = Some("device-b".into());
        let device_a_load = agents.start_device_load("device-a");
        let device_b_load = agents.start_device_load("device-b");
        let device_a_renamed = json!({
            "accounts": [{ "harness": "claude-code", "id": "renamed-on-a", "active": true }]
        });
        let device_b_fresh = json!({
            "accounts": [{ "harness": "claude-code", "id": "fresh-on-b", "active": true }]
        });
        agents.take_accounts_for("device-a".into(), &device_a_renamed);
        assert!(
            !agents.is_current_device_load("device-a", device_a_load),
            "mutation reply for device A must invalidate device A's older load"
        );
        assert!(
            agents.is_current_device_load("device-b", device_b_load),
            "mutation reply for device A arriving after switching to device B must not invalidate device B's load"
        );
        assert_eq!(
            agents.device_accounts.borrow()["device-a"].accounts[0]["id"],
            "renamed-on-a"
        );
        assert!(
            agents.keep_device_if_current("device-b".into(), device_b_load, &device_b_fresh),
            "device B's in-flight load must still apply cleanly"
        );
        assert_eq!(agents.accounts.borrow()["claude-code"][0]["id"], "fresh-on-b");
    }

    #[test]
    fn same_device_switches_serialize_replies_and_prune_lock() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let local = tokio::task::LocalSet::new();
        local.block_on(&rt, async {
            let agents = Rc::new(Agents::new());
            let snapshot_for = |active: &str| {
                json!({
                    "accounts": [
                        { "harness": "claude-code", "id": "acct-1", "active": active == "acct-1" },
                        { "harness": "claude-code", "id": "acct-2", "active": active == "acct-2" },
                        { "harness": "claude-code", "id": "acct-3", "active": active == "acct-3" }
                    ]
                })
            };
            let active_id = |agents: &Agents| {
                let devices = agents.device_accounts.borrow();
                Agents::displayed_device_accounts(&devices["mac"])
                    .into_iter()
                    .find(|a| a["active"].as_bool() == Some(true))
                    .and_then(|a| a["id"].as_str().map(str::to_owned))
            };
            let seed = agents.start_device_load("mac");
            assert!(agents.keep_device_if_current("mac".into(), seed, &snapshot_for("acct-1")));

            let log = Rc::new(RefCell::new(Vec::<String>::new()));
            let (b_started_tx, b_started_rx) = tokio::sync::oneshot::channel();
            let (release_b_tx, release_b_rx) = tokio::sync::oneshot::channel();
            let b_task = tokio::task::spawn_local({
                let agents = agents.clone();
                let log = log.clone();
                let snap = snapshot_for("acct-2");
                async move {
                    agents
                        .switch_on_with("mac".into(), "claude-code".into(), "acct-2".into(), |_| async move {
                            log.borrow_mut().push("start:acct-2".into());
                            let _ = b_started_tx.send(());
                            let _ = release_b_rx.await;
                            log.borrow_mut().push("end:acct-2".into());
                            Ok(snap)
                        })
                        .await
                }
            });
            b_started_rx.await.unwrap();
            assert_eq!(active_id(&agents).as_deref(), Some("acct-2"));

            let mut c_fut = Box::pin(agents.clone().switch_on_with(
                "mac".into(),
                "claude-code".into(),
                "acct-3".into(),
                {
                    let log = log.clone();
                    let snap = snapshot_for("acct-3");
                    move |_| async move {
                        log.borrow_mut().push("start:acct-3".into());
                        log.borrow_mut().push("end:acct-3".into());
                        Ok(snap)
                    }
                },
            ));
            let waker = std::task::Waker::noop();
            let mut cx = std::task::Context::from_waker(waker);
            assert!(
                matches!(c_fut.as_mut().poll(&mut cx), std::task::Poll::Pending),
                "second switch on the same device must wait until the first finishes"
            );
            assert_eq!(
                *log.borrow(),
                vec!["start:acct-2".to_owned()],
                "second switch on the same device must wait until the first finishes"
            );
            assert_eq!(active_id(&agents).as_deref(), Some("acct-3"));

            release_b_tx.send(()).unwrap();
            b_task.await.unwrap().unwrap();
            assert_eq!(
                *log.borrow(),
                vec!["start:acct-2".to_owned(), "end:acct-2".to_owned()],
                "queued switch has not resumed yet right after the first reply commits"
            );
            assert_eq!(
                active_id(&agents).as_deref(),
                Some("acct-3"),
                "committing the first reply must preserve and rebase the queued selection without flickering back"
            );
            c_fut.await.unwrap();
            assert_eq!(
                *log.borrow(),
                vec![
                    "start:acct-2".to_owned(),
                    "end:acct-2".to_owned(),
                    "start:acct-3".to_owned(),
                    "end:acct-3".to_owned(),
                ]
            );
            assert_eq!(
                active_id(&agents).as_deref(),
                Some("acct-3"),
                "serialized same-device switches must end on the newer account"
            );
            assert_eq!(
                agents.device_accounts.borrow()["mac"].accounts[2]["active"],
                true
            );
            assert!(
                agents.switch_locks.borrow().is_empty(),
                "device switch locks must be pruned when idle"
            );

            let queued_removed = agents.begin_optimistic_switch("mac", "claude-code", "acct-1");
            assert_eq!(active_id(&agents).as_deref(), Some("acct-1"));
            let without_acct_1 = json!({
                "accounts": [
                    { "harness": "claude-code", "id": "acct-2", "active": true },
                    { "harness": "claude-code", "id": "acct-3", "active": false }
                ]
            });
            agents.keep_device("mac".into(), &without_acct_1);
            assert_eq!(
                active_id(&agents).as_deref(),
                Some("acct-2"),
                "queued selection for an account absent from the new snapshot must be dropped"
            );
            assert!(!agents.rollback_optimistic_switch("mac", queued_removed));
            let restore_all = agents.start_device_load("mac");
            assert!(agents.keep_device_if_current("mac".into(), restore_all, &snapshot_for("acct-3")));

            let (b2_started_tx, b2_started_rx) = tokio::sync::oneshot::channel();
            let (release_b2_tx, release_b2_rx) = tokio::sync::oneshot::channel();
            let ok_first = tokio::task::spawn_local({
                let agents = agents.clone();
                let snap = snapshot_for("acct-2");
                async move {
                    agents
                        .switch_on_with("mac".into(), "claude-code".into(), "acct-2".into(), |_| async move {
                            let _ = b2_started_tx.send(());
                            let _ = release_b2_rx.await;
                            Ok(snap)
                        })
                        .await
                }
            });
            b2_started_rx.await.unwrap();
            let err_second = tokio::task::spawn_local({
                let agents = agents.clone();
                async move {
                    agents
                        .switch_on_with("mac".into(), "claude-code".into(), "acct-1".into(), |_| async move {
                            Err("failed")
                        })
                        .await
                }
            });
            tokio::task::yield_now().await;
            assert_eq!(active_id(&agents).as_deref(), Some("acct-1"));
            release_b2_tx.send(()).unwrap();
            ok_first.await.unwrap().unwrap();
            assert!(err_second.await.unwrap().is_err());
            assert_eq!(
                active_id(&agents).as_deref(),
                Some("acct-2"),
                "when the first serialized switch succeeds and the second fails, the first switch remains active"
            );
            assert!(agents.switch_locks.borrow().is_empty());
        });
    }
}

pub(crate) fn shown_target() -> Option<String> {
    AGENTS.with(|a| a.target.borrow().clone())
}

fn cloud_key_provider(id: &str, group: &str) -> Option<zeron_proto::VaultProvider> {
    let harness = harness_id(id)?;
    let credentials = zeron_proto::providers::cloud_credentials(harness);
    credentials
        .iter()
        .find(|c| c.vault.is_api_key() && (c.group == group || c.vault.as_str() == group))
        .map(|c| c.vault)
}

pub(crate) fn addressed_to_shown(params: Json) -> Json {
    addressed_to(shown_target().as_deref(), params)
}

pub(crate) fn reload() {
    let agents = AGENTS.with(Rc::clone);
    engine::get().spawn(async move { agents.load().await });
}

fn addressed_to(target: Option<&str>, mut params: Json) -> Json {
    if let (Some(target), Some(object)) = (target, params.as_object_mut()) {
        object.insert("targetDeviceId".into(), json!(target));
    }
    params
}

#[derive(Clone, PartialEq)]
struct Update {
    latest: Option<String>,
    policy: String,
    updating: bool,
}

impl Update {
    fn from(status: &Json) -> Self {
        let phase = status["phase"].as_str().unwrap_or_default();
        let ready = phase == "available" && status["canApply"].as_bool() != Some(false);
        Self {
            latest: if ready { status["latestVersion"].as_str().map(Into::into) } else { None },
            policy: status["policy"].as_str().unwrap_or("notify").into(),
            updating: matches!(phase, "waiting-for-idle" | "preparing" | "downloading" | "installing" | "verifying"),
        }
    }
}
