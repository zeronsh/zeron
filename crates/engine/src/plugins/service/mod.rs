pub mod commands;
pub mod vm;

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, Weak};
use std::time::{Duration, Instant};

use serde_json::{Value as Json, json};
use zeron_plugin_guard::net;

pub use vm::{Described, Failure, Kind, Limits};
use vm::{Done, MemoryPool, Ops, Spec, StartError, Vm};

pub mod reason {
    pub const NOT_INSTALLED: &str = "not_installed";
    pub const BROKEN: &str = "broken";
    pub const NOT_APPROVED: &str = "not_approved";
    pub const OFF: &str = "off";
    pub const NO_SERVICE: &str = "no_service";
    pub const VERSION_MISMATCH: &str = "version_mismatch";
    pub const OTHER_AUTHOR: &str = "other_author";
    pub const NOT_LOADED: &str = "not_loaded";
    pub const UNKNOWN_METHOD: &str = "unknown_method";
    pub const FAILED: &str = "failed";
    pub const INTERRUPTED: &str = "interrupted";
    pub const TIMEOUT: &str = "timeout";
    pub const OFFLINE: &str = "offline";
    pub const OLD_ENGINE: &str = "old_engine";
    pub const BAD_CALL: &str = "bad_call";
}

#[derive(Debug, Clone, PartialEq)]
pub struct Refusal {
    pub reason: &'static str,
    pub message: String,
}

impl Refusal {
    pub fn new(reason: &'static str, message: impl Into<String>) -> Self {
        Self {
            reason,
            message: message.into(),
        }
    }

    pub fn to_json(&self) -> Json {
        json!({ "ok": false, "reason": self.reason, "message": self.message })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Plan {
    pub plugin: String,
    pub name: String,
    pub version: String,
    pub hash: String,
    pub dir: PathBuf,
    pub entry: String,
    pub allowed: Vec<String>,
    pub commands: Vec<String>,
    pub hosts: Vec<String>,
}

impl Plan {
    fn allows(&self, permission: &str) -> bool {
        self.allowed.iter().any(|p| p == permission)
    }
}

pub trait Hooks: Send + Sync + 'static {
    fn emit(&self, plugin: &str, event: &str, data: Json);
    fn notify(&self, plugin: &str, title: &str, body: &str, session: Option<&str>) -> String;
    fn device(&self) -> Json;
    fn folders(&self) -> Vec<String> {
        Vec::new()
    }
    fn verify(&self, _plan: &Plan) -> Result<(), String> {
        Ok(())
    }
    fn agents(&self, _plugin: &str, _args: Json, done: Done) {
        done(Err("Usage, accounts and models aren't available here".into()));
    }
    fn listeners(&self, _plugin: &str, _listeners: &[(String, String, Json)]) {}
}

#[cfg(target_pointer_width = "64")]
const DEFAULT_MAX_TOTAL_MEMORY: usize = 1024 << 20;
#[cfg(not(target_pointer_width = "64"))]
const DEFAULT_MAX_TOTAL_MEMORY: usize = 512 << 20;

#[derive(Debug, Clone)]
pub struct Config {
    pub idle: Duration,
    pub tick: Duration,
    pub load_timeout: Duration,
    pub limits: Limits,
    pub max_total_memory: usize,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            idle: Duration::from_secs(5 * 60),
            tick: Duration::from_secs(5),
            load_timeout: Duration::from_secs(10),
            limits: Limits::default(),
            max_total_memory: DEFAULT_MAX_TOTAL_MEMORY,
        }
    }
}

pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);
pub const MAX_TIMEOUT: Duration = Duration::from_secs(300);
pub const MAX_EMIT_BYTES: usize = 64 * 1024;
const LOG_LINES: usize = 50;
const MAX_FETCH_BYTES: usize = 16 * 1024 * 1024;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Clone)]
pub struct Services {
    inner: Arc<Shared>,
}

struct Shared {
    config: Config,
    store_dir: PathBuf,
    hooks: OnceLock<Arc<dyn Hooks>>,
    slots: Mutex<HashMap<String, Arc<Slot>>>,
    retiring: Mutex<HashMap<String, Vec<Vm>>>,
    memory_pool: Arc<MemoryPool>,
    closed: AtomicBool,
}

impl Shared {
    fn record_retiring(&self, plugin: &str, vm: Vm) {
        let mut map = lock(&self.retiring);
        let list = map.entry(plugin.to_owned()).or_default();
        list.retain(|v| !v.status().ended());
        if !vm.status().ended() && !list.iter().any(|v| v.same(&vm)) {
            list.push(vm);
        }
        if list.is_empty() {
            map.remove(plugin);
        }
    }

    fn next_retiring(&self, plugin: &str) -> Option<Vm> {
        let mut map = lock(&self.retiring);
        let list = map.get_mut(plugin)?;
        list.retain(|v| !v.status().ended());
        let next = list.first().cloned();
        if list.is_empty() {
            map.remove(plugin);
        }
        next
    }
}

struct Slot {
    plugin: String,
    state: Mutex<SlotState>,
    start: tokio::sync::Mutex<()>,
    log: Mutex<VecDeque<String>>,
    wake: Arc<tokio::sync::Notify>,
    #[cfg(test)]
    looks: std::sync::atomic::AtomicUsize,
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.wake.notify_one();
    }
}

#[derive(Default)]
struct SlotState {
    plan: Option<Plan>,
    running: Option<Running>,
    starting: Option<Vm>,
    draining: Vec<Vm>,
    described: Option<(String, Described)>,
    failed: Option<(String, String)>,
    timers: Vec<Timer>,
    swapping: bool,
    retired: bool,
    supervisor: Option<tokio::task::JoinHandle<()>>,
    starts: u32,
}

impl SlotState {
    fn track_draining(&mut self, vm: Vm) {
        self.draining.retain(|v| !v.status().ended());
        if !vm.status().ended() {
            self.draining.push(vm);
        }
    }
}

struct StartingGuard {
    shared: Arc<Shared>,
    slot: Arc<Slot>,
    vm: Option<Vm>,
}

impl StartingGuard {
    fn new(shared: Arc<Shared>, slot: Arc<Slot>, vm: Vm) -> Self {
        Self {
            shared,
            slot,
            vm: Some(vm),
        }
    }

    fn disarm(&mut self) -> Vm {
        self.vm.take().expect("starting vm already disarmed")
    }

    fn clear_without_lock(&mut self) {
        self.vm = None;
    }
}

impl Drop for StartingGuard {
    fn drop(&mut self) {
        if let Some(vm) = self.vm.take() {
            let mut st = lock(&self.slot.state);
            vm.stop();
            if st.starting.as_ref().is_some_and(|s| s.same(&vm)) {
                st.starting = None;
            }
            self.shared.record_retiring(&self.slot.plugin, vm);
        }
    }
}

#[derive(Clone)]
struct Running {
    plan: Plan,
    vm: Vm,
    described: Described,
}

struct Timer {
    key: String,
    period: Duration,
    due: Instant,
}

impl Slot {
    fn note(&self, line: String) {
        let mut log = lock(&self.log);
        if log.len() >= LOG_LINES {
            log.pop_front();
        }
        log.push_back(line);
    }
}

impl Services {
    pub fn new(store_dir: &Path, config: Config) -> Self {
        let memory_pool = MemoryPool::new(config.max_total_memory);
        Self {
            inner: Arc::new(Shared {
                config,
                store_dir: store_dir.to_path_buf(),
                hooks: OnceLock::new(),
                slots: Mutex::new(HashMap::new()),
                retiring: Mutex::new(HashMap::new()),
                memory_pool,
                closed: AtomicBool::new(false),
            }),
        }
    }

    pub fn set_hooks(&self, hooks: Arc<dyn Hooks>) {
        let _ = self.inner.hooks.set(hooks);
    }

    fn hooks(&self) -> Option<Arc<dyn Hooks>> {
        self.inner.hooks.get().cloned()
    }

    pub fn store_path(store_dir: &Path, plugin: &str) -> PathBuf {
        store_dir.join(format!("{plugin}.service.json"))
    }

    fn slot(&self, plugin: &str) -> Arc<Slot> {
        lock(&self.inner.slots)
            .entry(plugin.to_owned())
            .or_insert_with(|| {
                Arc::new(Slot {
                    plugin: plugin.to_owned(),
                    state: Mutex::new(SlotState::default()),
                    start: tokio::sync::Mutex::new(()),
                    log: Mutex::new(VecDeque::new()),
                    wake: Arc::new(tokio::sync::Notify::new()),
                    #[cfg(test)]
                    looks: Default::default(),
                })
            })
            .clone()
    }

    fn current(&self, slot: &Arc<Slot>) -> bool {
        lock(&self.inner.slots)
            .get(&slot.plugin)
            .is_some_and(|s| Arc::ptr_eq(s, slot))
    }

    pub fn sync(&self, plans: Vec<Plan>) {
        {
            let mut slots = lock(&self.inner.slots);
            if self.inner.closed.load(Ordering::SeqCst) {
                return;
            }
            let wanted: Vec<&str> = plans.iter().map(|p| p.plugin.as_str()).collect();
            let gone: Vec<String> = slots
                .keys()
                .filter(|id| !wanted.contains(&id.as_str()))
                .cloned()
                .collect();
            for id in gone {
                if let Some(slot) = slots.remove(&id) {
                    retire(&self.inner, &slot, "it's off, removed or no longer allowed here");
                }
            }
        }
        for plan in plans {
            let slot = self.slot(&plan.plugin);
            let load = {
                let mut st = lock(&slot.state);
                if st.retired {
                    continue;
                }
                if st.plan.as_ref() == Some(&plan) {
                    None
                } else {
                    if st.failed.as_ref().is_some_and(|(hash, _)| *hash != plan.hash) {
                        st.failed = None;
                    }
                    st.plan = Some(plan.clone());
                    let swap = st.running.is_some();
                    let needed = match &st.running {
                        Some(running) => running.plan != plan,
                        None => st.described.as_ref().is_none_or(|(hash, _)| *hash != plan.hash),
                    };
                    if needed && swap {
                        st.swapping = true;
                    }
                    needed.then_some(swap)
                }
            };
            self.supervise(&slot);
            if let Some(swap) = load {
                self.load_beside(slot, plan, swap);
            }
        }
    }

    fn load_beside(&self, slot: Arc<Slot>, plan: Plan, swap: bool) {
        struct SwapGuard {
            slot: Arc<Slot>,
            plan: Plan,
        }
        impl Drop for SwapGuard {
            fn drop(&mut self) {
                let mut st = lock(&self.slot.state);
                if st.plan.as_ref() == Some(&self.plan) {
                    st.swapping = false;
                }
            }
        }
        let guard = swap.then(|| SwapGuard {
            slot: slot.clone(),
            plan: plan.clone(),
        });
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            drop(guard);
            return;
        };
        let this = self.clone();
        runtime.spawn(async move {
            let _guard = guard;
            let loaded = this.ensure(&slot, &plan, false).await;
            let mut st = lock(&slot.state);
            if st.plan.as_ref() == Some(&plan) {
                st.swapping = false;
            }
            if let Ok(running) = loaded
                && !swap
                && running.described.timers.is_empty()
                && !running.vm.status().busy()
                && !running.vm.status().called()
                && st.running.as_ref().is_some_and(|r| r.vm.same(&running.vm))
            {
                st.running = None;
                running.vm.stop();
                this.inner.record_retiring(&plan.plugin, running.vm);
            }
        });
    }

    async fn ensure(&self, slot: &Arc<Slot>, plan: &Plan, serve_old: bool) -> Result<Running, Refusal> {
        let usable = |st: &SlotState, swapping_ok: bool| -> Option<Running> {
            st.running
                .as_ref()
                .filter(|r| !r.vm.status().ended() && (r.plan == *plan || (swapping_ok && st.swapping)))
                .cloned()
        };
        let off = || Refusal::new(reason::OFF, format!("{} was turned off here", plan.name));
        let not_loaded = |why: &str| {
            Refusal::new(reason::NOT_LOADED, format!("{}'s service didn't load: {why}", plan.name))
        };
        let superseded = || {
            Refusal::new(
                reason::INTERRUPTED,
                format!("{}'s service was updated before this call could run", plan.name),
            )
        };
        {
            let st = lock(&slot.state);
            if st.retired || self.inner.closed.load(Ordering::SeqCst) {
                return Err(off());
            }
            if st.plan.as_ref().is_some_and(|p| p != plan) {
                return Err(superseded());
            }
            if let Some(running) = usable(&st, serve_old) {
                return Ok(running);
            }
            if let Some((_, why)) = st.failed.as_ref().filter(|(hash, _)| *hash == plan.hash) {
                return Err(not_loaded(why));
            }
        }
        let _one = slot.start.lock().await;
        let wait_deadline = Instant::now() + self.inner.config.load_timeout;
        loop {
            {
                let st = lock(&slot.state);
                if st.retired || self.inner.closed.load(Ordering::SeqCst) {
                    return Err(off());
                }
                if st.plan.as_ref().is_some_and(|p| p != plan) {
                    return Err(superseded());
                }
                if let Some(running) = usable(&st, false) {
                    return Ok(running);
                }
                if let Some((_, why)) = st.failed.as_ref().filter(|(hash, _)| *hash == plan.hash) {
                    return Err(not_loaded(why));
                }
            }
            let Some(retiring_vm) = self.inner.next_retiring(&plan.plugin) else {
                break;
            };
            let remaining = wait_deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero()
                || tokio::time::timeout(remaining, retiring_vm.status().wait_ended())
                    .await
                    .is_err()
            {
                return Err(not_loaded(&format!(
                    "it took over {} s",
                    self.inner.config.load_timeout.as_secs()
                )));
            }
        }
        let Some(hooks) = self.hooks() else {
            return Err(Refusal::new(reason::NOT_LOADED, "Plugin services aren't ready yet"));
        };
        if let Err(why) = hooks.verify(plan) {
            slot.note(format!("not loaded: {why}"));
            return Err(not_loaded(&why));
        }
        let ops = Arc::new(PluginOps {
            plan: plan.clone(),
            hooks: hooks.clone(),
            http: match guarded_client(&plan.hosts) {
                Ok(http) => http,
                Err(why) => return Err(not_loaded(&why)),
            },
            runtime: tokio::runtime::Handle::current(),
            slot: Arc::downgrade(slot),
        });
        let spec = Spec {
            plugin: plan.plugin.clone(),
            dir: plan.dir.clone(),
            entry: plan.entry.clone(),
            device: hooks.device(),
            store: Some(Self::store_path(&self.inner.store_dir, &plan.plugin)),
            limits: self.inner.config.limits.clone(),
            memory_pool: Some(self.inner.memory_pool.clone()),
        };
        {
            let st = lock(&slot.state);
            if st.retired || self.inner.closed.load(Ordering::SeqCst) {
                return Err(off());
            }
            if st.plan.as_ref().is_some_and(|p| p != plan) {
                return Err(superseded());
            }
        }
        let load_remaining = wait_deadline.saturating_duration_since(Instant::now());
        if load_remaining.is_zero() {
            return Err(not_loaded(&format!(
                "it took over {} s",
                self.inner.config.load_timeout.as_secs()
            )));
        }
        let (vm, loaded) = Vm::start_checked(spec, ops);
        let mut starting = StartingGuard::new(self.inner.clone(), slot.clone(), vm.clone());
        {
            let mut st = lock(&slot.state);
            if st.retired || self.inner.closed.load(Ordering::SeqCst) {
                drop(st);
                drop(starting);
                return Err(off());
            }
            if st.plan.as_ref().is_some_and(|p| p != plan) {
                drop(st);
                drop(starting);
                return Err(superseded());
            }
            st.starting = Some(vm.clone());
        }
        enum LoadFailure {
            Permanent(String),
            BudgetFull(String),
            Timeout,
        }
        let outcome = match tokio::time::timeout(load_remaining, loaded).await {
            Ok(Ok(Ok(described))) => Ok(described),
            Ok(Ok(Err(StartError::Failed(why)))) => Err(LoadFailure::Permanent(why)),
            Ok(Ok(Err(StartError::BudgetFull(why)))) => Err(LoadFailure::BudgetFull(why)),
            Ok(Err(_)) => Err(LoadFailure::Permanent("it crashed while loading".to_owned())),
            Err(_) => Err(LoadFailure::Timeout),
        };
        let described = match outcome {
            Ok(described) => described,
            Err(failure) => {
                let mut st = lock(&slot.state);
                if st.starting.as_ref().is_some_and(|s| s.same(&vm)) {
                    st.starting = None;
                }
                vm.stop();
                starting.clear_without_lock();
                self.inner.record_retiring(&plan.plugin, vm);
                if st.retired || self.inner.closed.load(Ordering::SeqCst) {
                    return Err(off());
                }
                if st.plan.as_ref().is_some_and(|p| p != plan) {
                    return Err(superseded());
                }
                return Err(match failure {
                    LoadFailure::BudgetFull(why) => {
                        slot.note(format!("didn't load: {why}"));
                        not_loaded(&why)
                    }
                    LoadFailure::Permanent(why) => {
                        if let Some(old) = st.running.take_if(|r| r.plan != *plan) {
                            old.vm.stop();
                            self.inner.record_retiring(&plan.plugin, old.vm);
                        }
                        slot.note(format!("didn't load: {why}"));
                        st.failed = Some((plan.hash.clone(), why.clone()));
                        not_loaded(&why)
                    }
                    LoadFailure::Timeout => {
                        if let Some(old) = st.running.take_if(|r| r.plan != *plan) {
                            old.vm.stop();
                            self.inner.record_retiring(&plan.plugin, old.vm);
                        }
                        not_loaded(&format!(
                            "it took over {} s",
                            self.inner.config.load_timeout.as_secs()
                        ))
                    }
                });
            }
        };
        let running = {
            let mut st = lock(&slot.state);
            if st.starting.as_ref().is_some_and(|s| s.same(&vm)) {
                st.starting = None;
            }
            if st.retired || self.inner.closed.load(Ordering::SeqCst) {
                vm.stop();
                self.inner.record_retiring(&plan.plugin, vm);
                starting.clear_without_lock();
                return Err(off());
            }
            if st.plan.as_ref().is_some_and(|p| p != plan) {
                vm.stop();
                self.inner.record_retiring(&plan.plugin, vm);
                starting.clear_without_lock();
                return Err(superseded());
            }
            let vm = starting.disarm();
            let running = Running {
                plan: plan.clone(),
                vm,
                described: described.clone(),
            };
            st.starts += 1;
            st.failed = None;
            st.described = Some((plan.hash.clone(), described.clone()));
            let now = Instant::now();
            let timers = described
                .timers
                .iter()
                .map(|(key, seconds)| {
                    let period = Duration::from_secs_f64(seconds.max(30.0));
                    let due = st
                        .timers
                        .iter()
                        .find(|t| t.key == *key && t.period == period)
                        .map_or(now + period, |t| t.due);
                    Timer {
                        key: key.clone(),
                        period,
                        due,
                    }
                })
                .collect();
            st.timers = timers;
            running.vm.publish();
            if let Some(old) = st.running.replace(running.clone()) {
                old.vm.drain();
                st.track_draining(old.vm);
            }
            running
        };
        slot.note(format!("started ({} {})", plan.name, plan.version));
        hooks.listeners(&plan.plugin, &described.listeners);
        self.supervise(slot);
        Ok(running)
    }

    pub async fn call(
        &self,
        plan: &Plan,
        kind: Kind,
        name: &str,
        args: Json,
        call: Json,
        timeout: Duration,
    ) -> Result<Json, Refusal> {
        if self.inner.closed.load(Ordering::SeqCst) {
            return Err(Refusal::new(reason::OFF, "Zeron is stopping"));
        }
        let slot = self.slot(&plan.plugin);
        {
            let mut st = lock(&slot.state);
            if st.plan.is_none() {
                st.plan = Some(plan.clone());
            }
        }
        self.supervise(&slot);
        let unknown = || {
            let what = if kind == Kind::Tool { "tool" } else { "method" };
            Refusal::new(reason::UNKNOWN_METHOD, format!("{}'s service has no {what} {name}", plan.name))
        };
        for attempt in 0..2 {
            let running = self.ensure(&slot, plan, true).await?;
            let safe = match kind {
                Kind::Method => *running.described.methods.get(name).ok_or_else(unknown)?,
                Kind::Tool if !running.described.tools.iter().any(|t| t == name) => return Err(unknown()),
                Kind::Event if !running.described.listeners.iter().any(|l| l.0 == name) => return Err(unknown()),
                Kind::Tool | Kind::Timer | Kind::Event => false,
            };
            let reply = running.vm.call(kind, name, args.clone(), call.clone());
            match tokio::time::timeout(timeout, reply).await {
                Ok(Ok(Ok(value))) => return Ok(value),
                Ok(Ok(Err(Failure::Error(why)))) => return Err(Refusal::new(reason::FAILED, why)),
                Ok(Ok(Err(Failure::Unknown))) => return Err(unknown()),
                Ok(Ok(Err(Failure::Stopping))) => {
                    let still_current = {
                        let mut st = lock(&slot.state);
                        if let Some(dead) = st.running.take_if(|r| r.vm.same(&running.vm)) {
                            dead.vm.stop();
                            self.inner.record_retiring(&plan.plugin, dead.vm);
                        }
                        !st.retired
                            && !self.inner.closed.load(Ordering::SeqCst)
                            && st.plan.as_ref().is_none_or(|p| p == plan)
                    } && self.current(&slot);
                    if still_current && attempt == 0 {
                        continue;
                    }
                    return Err(Refusal::new(
                        reason::INTERRUPTED,
                        format!("{}'s service stopped before {name} could run", plan.name),
                    ));
                }
                Ok(Err(_)) => {
                    let still_current = {
                        let mut st = lock(&slot.state);
                        if let Some(dead) = st.running.take_if(|r| r.vm.same(&running.vm)) {
                            dead.vm.stop();
                            self.inner.record_retiring(&plan.plugin, dead.vm);
                        }
                        !st.retired
                            && !self.inner.closed.load(Ordering::SeqCst)
                            && st.plan.as_ref().is_none_or(|p| p == plan)
                    } && self.current(&slot);
                    if safe && still_current && attempt == 0 {
                        slot.note(format!("stopped during {name}; running it again (it's safe)"));
                        continue;
                    }
                    return Err(Refusal::new(
                        reason::INTERRUPTED,
                        if safe {
                            format!("{}'s service stopped during {name}, twice", plan.name)
                        } else {
                            format!(
                                "{}'s service stopped during {name}. It isn't marked safe, so it wasn't run again: it may or may not have done its work",
                                plan.name
                            )
                        },
                    ));
                }
                Err(_) => {
                    return Err(Refusal::new(
                        reason::TIMEOUT,
                        format!("{}'s service didn't answer {name} within {} s", plan.name, timeout.as_secs()),
                    ));
                }
            }
        }
        unreachable!("the loop returns")
    }

    pub async fn tools(&self, plan: &Plan) -> Result<Vec<String>, Refusal> {
        let slot = self.slot(&plan.plugin);
        Ok(self.ensure(&slot, plan, true).await?.described.tools)
    }

    fn supervise(&self, slot: &Arc<Slot>) {
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let mut st = lock(&slot.state);
        if st.retired || self.inner.closed.load(Ordering::SeqCst) {
            return;
        }
        if st
            .supervisor
            .as_ref()
            .is_some_and(|task| !task.is_finished())
        {
            slot.wake.notify_one();
            return;
        }
        let (weak_slot, weak_shared) = (Arc::downgrade(slot), Arc::downgrade(&self.inner));
        st.supervisor = Some(runtime.spawn(supervisor(weak_slot, weak_shared)));
    }

    pub fn status(&self, plugin: &str) -> Json {
        let Some(slot) = lock(&self.inner.slots).get(plugin).cloned() else {
            return Json::Null;
        };
        let st = lock(&slot.state);
        let running = st.running.as_ref().filter(|r| !r.vm.status().ended());
        let described = running.map(|r| &r.described).or(st.described.as_ref().map(|(_, d)| d));
        let mut out = json!({
            "running": running.is_some(),
            "starts": st.starts,
            "log": lock(&slot.log).iter().collect::<Vec<_>>(),
        });
        if let Some(running) = running {
            out["version"] = json!(running.plan.version);
            out["busy"] = json!(running.vm.status().busy());
        }
        if let Some(described) = described {
            out["methods"] = json!(described.methods);
            out["tools"] = json!(described.tools);
            out["timers"] = json!(
                described
                    .timers
                    .iter()
                    .map(|(key, seconds)| json!({ "key": key, "seconds": seconds }))
                    .collect::<Vec<_>>()
            );
            if !described.listeners.is_empty() {
                out["listeners"] = json!(
                    described
                        .listeners
                        .iter()
                        .map(|(key, event, opts)| json!({ "key": key, "event": event, "opts": opts }))
                        .collect::<Vec<_>>()
                );
            }
        }
        if let Some((_, why)) = &st.failed {
            out["error"] = json!(why);
        }
        out
    }

    pub fn shutdown(&self) {
        let mut slots = lock(&self.inner.slots);
        self.inner.closed.store(true, Ordering::SeqCst);
        for (_, slot) in slots.drain() {
            retire(&self.inner, &slot, "Zeron is stopping");
        }
    }
}

fn retire(shared: &Shared, slot: &Arc<Slot>, why: &str) {
    let mut st = lock(&slot.state);
    st.retired = true;
    if let Some(vm) = st.starting.take() {
        vm.stop();
        shared.record_retiring(&slot.plugin, vm);
    }
    if let Some(running) = st.running.take() {
        running.vm.stop();
        shared.record_retiring(&slot.plugin, running.vm);
        slot.note(format!("stopped: {why}"));
    }
    for vm in st.draining.drain(..) {
        vm.stop();
        shared.record_retiring(&slot.plugin, vm);
    }
    if let Some(task) = st.supervisor.take() {
        task.abort();
    }
}

async fn supervisor(slot: Weak<Slot>, shared: Weak<Shared>) {
    let Some(wake) = slot.upgrade().map(|slot| slot.wake.clone()) else {
        return;
    };
    loop {
        let (Some(slot), Some(shared)) = (slot.upgrade(), shared.upgrade()) else {
            return;
        };
        let services = Services { inner: shared };
        if !services.current(&slot) {
            return;
        }
        let config = services.inner.config.clone();
        let now = Instant::now();
        #[cfg(test)]
        slot.looks.fetch_add(1, Ordering::SeqCst);
        let (fire, plan, next) = {
            let mut st = lock(&slot.state);
            let mut look_at = None;
            if let Some(running) = &st.running {
                let status = running.vm.status();
                let idle_for = status.idle_for();
                if status.ended() {
                    st.running = None;
                } else if !status.busy() && idle_for >= config.idle {
                    if let Some(old) = st.running.take() {
                        old.vm.stop();
                        services.inner.record_retiring(&slot.plugin, old.vm);
                    }
                    slot.note("stopped (idle)".into());
                } else if status.busy() {
                    look_at = Some(now + config.tick);
                } else {
                    look_at = Some(now + (config.idle - idle_for));
                }
            }
            let mut fire = Vec::new();
            for timer in st.timers.iter_mut() {
                if timer.due <= now {
                    fire.push(timer.key.clone());
                    timer.due = now + timer.period;
                }
            }
            let next = st.timers.iter().map(|t| t.due).chain(look_at).min();
            (fire, st.plan.clone(), next)
        };
        if let Some(plan) = plan {
            for key in fire {
                let (services, plan, slot) = (services.clone(), plan.clone(), slot.clone());
                tokio::spawn(async move {
                    let call = json!({ "kind": "timer", "from": services.hooks().map(|h| h.device()) });
                    if let Err(refusal) = services
                        .call(&plan, Kind::Timer, &key, Json::Null, call, MAX_TIMEOUT)
                        .await
                    {
                        slot.note(format!("timer {key} failed: {}", refusal.message));
                    }
                });
            }
        }
        drop(slot);
        drop(services);
        match next {
            Some(at) => {
                let wait = at
                    .saturating_duration_since(now)
                    .max(Duration::from_millis(10));
                tokio::select! {
                    () = tokio::time::sleep(wait) => {}
                    () = wake.notified() => {}
                }
            }
            None => wake.notified().await,
        }
    }
}

struct PluginOps {
    plan: Plan,
    hooks: Arc<dyn Hooks>,
    http: reqwest::Client,
    runtime: tokio::runtime::Handle,
    slot: Weak<Slot>,
}

impl Ops for PluginOps {
    fn start(&self, kind: &str, args: Json, done: Done) {
        let name = &self.plan.name;
        match kind {
            "run" => {
                if !self.plan.allows("commands") {
                    return done(Err(format!("{name} wasn't allowed to run programs on this device")));
                }
                let (allowed, hooks) = (self.plan.commands.clone(), self.hooks.clone());
                self.runtime.spawn_blocking(move || {
                    let trusted = |dir: &Path| hooks.folders().iter().any(|f| dir.starts_with(f));
                    done(commands::run_trusting(&args, &allowed, &trusted))
                });
            }
            "fetch" => {
                if !self.plan.allows("network") {
                    return done(Err(format!("{name} wasn't allowed to connect to the internet")));
                }
                let (http, policy) = (self.http.clone(), self.policy());
                self.runtime.spawn(async move { done(fetch(&http, &policy, &args).await) });
            }
            "folders" => {
                if !self.plan.allows("sessions.read") {
                    return done(Err(format!("{name} wasn't allowed to see your chats")));
                }
                let hooks = self.hooks.clone();
                self.runtime.spawn_blocking(move || done(Ok(json!(hooks.folders()))));
            }
            "notify" => {
                if !self.plan.allows("notifications") {
                    return done(Err(format!("{name} wasn't allowed to send you notifications")));
                }
                let title = args["title"].as_str().unwrap_or_default().trim().to_owned();
                if title.is_empty() {
                    return done(Err("A notification needs a title".into()));
                }
                let (hooks, plugin) = (self.hooks.clone(), self.plan.plugin.clone());
                let title = format!("{name}: {title}");
                self.runtime.spawn_blocking(move || {
                    let body = args["body"].as_str().unwrap_or_default();
                    let session = args["session"].as_str().filter(|s| !s.is_empty());
                    done(Ok(json!(hooks.notify(&plugin, &title, body, session))))
                });
            }
            "agents" => {
                let (hooks, plugin) = (self.hooks.clone(), self.plan.plugin.clone());
                let _runtime = self.runtime.enter();
                hooks.agents(&plugin, args, done);
            }
            other => done(Err(format!("zeron.{other} isn't something a service can do"))),
        }
    }

    fn watch(&self, folders: Vec<PathBuf>, heard: vm::Heard) -> Result<Box<dyn Send>, String> {
        if !self.plan.allows("files.read") {
            return Err(format!("{} wasn't allowed to read files on this device", self.plan.name));
        }
        let heard = Arc::new(heard);
        let mut handles = Vec::new();
        for (place, folder) in folders.into_iter().enumerate() {
            if !folder.is_absolute() {
                return Err(format!("zeron.watch: \"{}\" isn't a whole path", folder.display()));
            }
            if !folder.is_dir() {
                return Err(format!("zeron.watch: there's no folder at \"{}\"", folder.display()));
            }
            let root = std::fs::canonicalize(&folder).unwrap_or(folder.clone());
            let heard = heard.clone();
            handles.push(crate::fs_watch::FsWatchHub::global().watch(
                &folder,
                notify::RecursiveMode::Recursive,
                move |event: &notify::Event| {
                    if !crate::plugins::is_change(event) {
                        return;
                    }
                    if event.need_rescan() || event.paths.is_empty() {
                        return heard(vm::Seen::All(place));
                    }
                    for path in &event.paths {
                        match path.strip_prefix(&root) {
                            Ok(rest) => {
                                let parts: Vec<String> =
                                    rest.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
                                heard(vm::Seen::Path(place, parts.join("/")));
                            }
                            Err(_) => heard(vm::Seen::All(place)),
                        }
                    }
                },
            ));
        }
        Ok(Box::new(handles))
    }

    fn emit(&self, event: &str, data: Json) {
        let size = serde_json::to_vec(&data).map(|b| b.len()).unwrap_or(usize::MAX);
        if event.is_empty() || size > MAX_EMIT_BYTES {
            self.log(&format!("zeron.emit(\"{event}\") dropped: an event's name, and 64 KB of data at most"));
            return;
        }
        let _runtime = self.runtime.enter();
        self.hooks.emit(&self.plan.plugin, event, data);
    }

    fn log(&self, line: &str) {
        tracing::info!(plugin = %self.plan.plugin, "plugins: service: {line}");
        if let Some(slot) = self.slot.upgrade() {
            slot.note(line.to_owned());
        }
    }
}

impl PluginOps {
    fn policy(&self) -> net::Policy {
        net::Policy::new(&self.plan.hosts).unwrap_or_default()
    }
}

fn check_url(policy: &net::Policy, url: &reqwest::Url) -> Result<(), String> {
    if !matches!(url.scheme(), "http" | "https") {
        return Err("zeron.fetch reaches http and https addresses only".into());
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("zeron.fetch doesn't take credentials in an address".into());
    }
    let port = url.port_or_known_default().unwrap_or(0);
    let name = url.host_str().ok_or("That address has no host")?.to_owned();
    let ip = name.trim_start_matches('[').trim_end_matches(']').parse::<std::net::IpAddr>().ok();
    policy.host(&name, port)?;
    if let Some(ip) = ip {
        policy.address(&name, port, ip)?;
    }
    Ok(())
}

struct GuardedResolver {
    policy: net::Policy,
}

impl reqwest::dns::Resolve for GuardedResolver {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let policy = self.policy.clone();
        Box::pin(async move {
            let host = name.as_str().to_owned();
            let found: Vec<std::net::SocketAddr> = tokio::net::lookup_host((host.as_str(), 0)).await?.collect();
            let mut refused = None;
            let allowed: Vec<std::net::SocketAddr> = found
                .into_iter()
                .filter(|addr| match policy.resolved(&host, addr.ip()) {
                    Ok(()) => true,
                    Err(why) => {
                        refused = Some(why);
                        false
                    }
                })
                .collect();
            if allowed.is_empty() {
                let why = refused.unwrap_or_else(|| format!("{host} has no address"));
                return Err(why.into());
            }
            Ok(Box::new(allowed.into_iter()) as reqwest::dns::Addrs)
        })
    }
}

fn guarded_client(hosts: &[String]) -> Result<reqwest::Client, String> {
    let policy = net::Policy::new(hosts)?;
    let redirects = policy.clone();
    reqwest::Client::builder()
        .no_proxy()
        .dns_resolver(Arc::new(GuardedResolver { policy }))
        .redirect(reqwest::redirect::Policy::custom(move |attempt| {
            if attempt.previous().len() >= 10 {
                return attempt.error("too many redirects");
            }
            match check_url(&redirects, attempt.url()) {
                Ok(()) => attempt.follow(),
                Err(why) => attempt.error(why),
            }
        }))
        .build()
        .map_err(|e| format!("The network isn't available: {e}"))
}

async fn fetch(http: &reqwest::Client, policy: &net::Policy, args: &Json) -> Result<Json, String> {
    let url = args["url"].as_str().unwrap_or_default();
    let parsed = reqwest::Url::parse(url).map_err(|_| format!("\"{url}\" isn't a web address"))?;
    check_url(policy, &parsed)?;
    let (host, port) = (parsed.host_str().unwrap_or_default().to_owned(), parsed.port_or_known_default().unwrap_or(0));
    let method = args["method"].as_str().unwrap_or("GET").to_ascii_uppercase();
    let method = reqwest::Method::from_bytes(method.as_bytes()).map_err(|_| format!("\"{method}\" isn't an HTTP method"))?;
    let timeout = args["timeout"]
        .as_f64()
        .filter(|s| *s > 0.0)
        .map_or(DEFAULT_TIMEOUT, |s| Duration::from_secs_f64(s).min(MAX_TIMEOUT));
    let mut request = http.request(method, parsed).timeout(timeout);
    for (key, value) in args["headers"].as_object().into_iter().flatten() {
        if let Some(value) = value.as_str() {
            policy.header(&host, port, key)?;
            request = request.header(key.as_str(), value);
        }
    }
    if let Some(body) = args["body"].as_str() {
        request = request.body(body.to_owned());
    }
    let mut response = request.send().await.map_err(|e| {
        let mut source: Option<&dyn std::error::Error> = Some(&e);
        let mut deepest = e.to_string();
        while let Some(s) = source {
            deepest = s.to_string();
            source = s.source();
        }
        format!("The request failed: {deepest}")
    })?;
    let status = response.status().as_u16();
    let headers: serde_json::Map<String, Json> = response
        .headers()
        .iter()
        .filter_map(|(k, v)| v.to_str().ok().map(|v| (k.as_str().to_owned(), json!(v))))
        .collect();
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|e| format!("The response broke off: {e}"))? {
        if body.len() + chunk.len() > MAX_FETCH_BYTES {
            return Err("The response is over 16 MB".into());
        }
        body.extend_from_slice(&chunk);
    }
    Ok(json!({ "status": status, "headers": headers, "body": String::from_utf8_lossy(&body) }))
}

#[cfg(test)]
mod tests;
