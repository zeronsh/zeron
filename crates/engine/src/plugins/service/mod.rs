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
use vm::{Done, MemoryPool, MemoryWaiter, Ops, Spec, Vm};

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
    memory: Arc<MemoryPool>,
    synced: AtomicBool,
    closed: AtomicBool,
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

impl Slot {
    fn new(plugin: &str) -> Self {
        Self {
            plugin: plugin.to_owned(),
            state: Mutex::new(SlotState::default()),
            start: tokio::sync::Mutex::new(()),
            log: Mutex::new(VecDeque::new()),
            wake: Arc::new(tokio::sync::Notify::new()),
            #[cfg(test)]
            looks: Default::default(),
        }
    }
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
    stopping: Option<Vm>,
    described: Option<(String, Described)>,
    failed: Option<(String, String)>,
    deferred_load: Option<(Plan, u64, MemoryWaiter)>,
    discovering: Option<Plan>,
    timers: Vec<Timer>,
    swapping: bool,
    retired: bool,
    supervisor: Option<tokio::task::JoinHandle<()>>,
    starts: u32,
}

enum EnsureError {
    Refusal(Refusal),
    BudgetFull(u64, MemoryWaiter),
}

struct StartingVm {
    slot: Arc<Slot>,
    vm: Option<Vm>,
}

impl StartingVm {
    fn new(slot: Arc<Slot>, vm: Vm) -> Self {
        Self { slot, vm: Some(vm) }
    }

    fn disarm(&mut self) -> Vm {
        self.vm.take().expect("starting vm already disarmed")
    }

    fn clear_without_lock(&mut self) {
        self.vm = None;
    }
}

impl Drop for StartingVm {
    fn drop(&mut self) {
        if let Some(vm) = self.vm.take() {
            let mut st = lock(&self.slot.state);
            vm.stop();
            if st.starting.as_ref().is_some_and(|s| s.same(&vm)) {
                st.starting = None;
            }
        }
    }
}

struct DiscoverGuard {
    slot: Arc<Slot>,
    plan: Plan,
}

impl Drop for DiscoverGuard {
    fn drop(&mut self) {
        let mut st = lock(&self.slot.state);
        if st.discovering.as_ref() == Some(&self.plan) {
            st.discovering = None;
        }
    }
}

#[derive(Clone)]
struct Running {
    plan: Plan,
    vm: Vm,
    described: Described,
    used: bool,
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
    pub fn new(store_dir: &Path, mut config: Config) -> Self {
        if config.max_total_memory > 0 && config.limits.memory == 0 {
            config.limits.memory = config.max_total_memory;
        }
        Self {
            inner: Arc::new(Shared {
                config,
                store_dir: store_dir.to_path_buf(),
                hooks: OnceLock::new(),
                slots: Mutex::new(HashMap::new()),
                memory: MemoryPool::new(),
                synced: AtomicBool::new(false),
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

    fn lookup_or_init_slot(&self, plan: &Plan) -> Result<Arc<Slot>, Refusal> {
        let mut slots = lock(&self.inner.slots);
        if self.inner.closed.load(Ordering::SeqCst) {
            return Err(Refusal::new(reason::OFF, "Zeron is stopping"));
        }
        if let Some(slot) = slots.get(&plan.plugin).cloned() {
            return Ok(slot);
        }
        if self.inner.synced.load(Ordering::SeqCst) {
            return Err(Refusal::new(
                reason::OFF,
                format!("{} was turned off here", plan.name),
            ));
        }
        let slot = Arc::new(Slot::new(&plan.plugin));
        lock(&slot.state).plan = Some(plan.clone());
        slots.insert(plan.plugin.clone(), slot.clone());
        Ok(slot)
    }

    #[cfg(test)]
    fn slot(&self, plugin: &str) -> Arc<Slot> {
        let mut slots = lock(&self.inner.slots);
        slots
            .entry(plugin.to_owned())
            .or_insert_with(|| Arc::new(Slot::new(plugin)))
            .clone()
    }

    fn reclaim_idle_vm(&self, except: &str) -> Option<Vm> {
        let slots: Vec<Arc<Slot>> = lock(&self.inner.slots)
            .values()
            .filter(|s| s.plugin != except)
            .cloned()
            .collect();
        let mut candidates: Vec<(Duration, Arc<Slot>)> = Vec::new();
        for slot in slots {
            let st = lock(&slot.state);
            if st.retired {
                continue;
            }
            if let Some(running) = &st.running {
                let status = running.vm.status();
                if !status.ended() && !status.busy() {
                    candidates.push((status.idle_for(), slot.clone()));
                }
            }
        }
        candidates.sort_by(|a, b| b.0.cmp(&a.0));
        for (_, victim) in candidates {
            let mut st = lock(&victim.state);
            if st.retired {
                continue;
            }
            let idle = st
                .running
                .as_ref()
                .is_some_and(|r| !r.vm.status().ended() && !r.vm.status().busy());
            if !idle {
                continue;
            }
            if let Some(old) = st.running.take() {
                old.vm.stop();
                if !old.vm.status().ended() {
                    st.stopping = Some(old.vm.clone());
                }
                victim.note("stopped (memory pressure)".into());
                return Some(old.vm);
            }
        }
        None
    }

    fn budget_refusal(&self, plan: &Plan) -> Refusal {
        Refusal::new(
            reason::NOT_LOADED,
            format!(
                "{}'s service didn't load: engine plugin memory budget ({} MiB) is full while other services are running or draining",
                plan.name,
                self.inner.config.max_total_memory >> 20
            ),
        )
    }

    fn current(&self, slot: &Arc<Slot>) -> bool {
        lock(&self.inner.slots)
            .get(&slot.plugin)
            .is_some_and(|s| Arc::ptr_eq(s, slot))
    }

    pub fn sync(&self, plans: Vec<Plan>) {
        let (gone, active) = {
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
            let gone: Vec<Arc<Slot>> = gone.iter().filter_map(|id| slots.remove(id)).collect();
            for slot in &gone {
                let mut st = lock(&slot.state);
                st.retired = true;
                if let Some(vm) = st.starting.take() {
                    vm.stop();
                }
                if let Some(running) = &st.running {
                    running.vm.stop();
                }
            }
            let mut active = Vec::with_capacity(plans.len());
            for plan in plans {
                if let Some(slot) = slots.get(&plan.plugin).cloned() {
                    let load = {
                        let mut st = lock(&slot.state);
                        if st.retired {
                            continue;
                        }
                        if st.plan.as_ref() == Some(&plan) {
                            let needs = st.running.is_none()
                                && st.described.is_none()
                                && st.failed.is_none()
                                && st.deferred_load.is_none()
                                && st.discovering.as_ref() != Some(&plan);
                            if needs {
                                st.discovering = Some(plan.clone());
                            }
                            needs
                        } else {
                            if st.failed.as_ref().is_some_and(|(hash, _)| *hash != plan.hash) {
                                st.failed = None;
                            }
                            if let Some(vm) = st.starting.take() {
                                vm.stop();
                            }
                            st.deferred_load = None;
                            st.discovering = None;
                            st.plan = Some(plan.clone());
                            let needs = match &st.running {
                                Some(running) => running.plan != plan,
                                None => st.described.as_ref().is_none_or(|(hash, _)| *hash != plan.hash),
                            };
                            if needs {
                                st.discovering = Some(plan.clone());
                            }
                            needs
                        }
                    };
                    active.push((slot, plan, load));
                } else {
                    let slot = Arc::new(Slot::new(&plan.plugin));
                    {
                        let mut st = lock(&slot.state);
                        st.plan = Some(plan.clone());
                        st.discovering = Some(plan.clone());
                    }
                    slots.insert(plan.plugin.clone(), slot.clone());
                    active.push((slot, plan, true));
                }
            }
            self.inner.synced.store(true, Ordering::SeqCst);
            (gone, active)
        };
        for slot in gone {
            retire(&slot, "it's off, removed or no longer allowed here");
        }
        for (slot, plan, load) in active {
            self.supervise(&slot);
            if load {
                self.load_beside(slot, plan);
            }
        }
    }

    fn load_beside(&self, slot: Arc<Slot>, plan: Plan) {
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            let mut st = lock(&slot.state);
            if st.discovering.as_ref() == Some(&plan) {
                st.discovering = None;
            }
            return;
        };
        let this = self.clone();
        runtime.spawn(async move {
            let _discover = DiscoverGuard {
                slot: slot.clone(),
                plan: plan.clone(),
            };
            let swap = {
                let mut st = lock(&slot.state);
                if st.retired || st.plan.as_ref() != Some(&plan) {
                    return;
                }
                let swap = st.running.is_some();
                if !swap && st.described.as_ref().is_some_and(|(hash, _)| *hash == plan.hash) {
                    return;
                }
                st.swapping = swap;
                swap
            };
            let loaded = this.ensure_inner(&slot, &plan, false).await;
            let defer = {
                let mut st = lock(&slot.state);
                if st.plan.as_ref() == Some(&plan) {
                    st.swapping = false;
                }
                match loaded {
                    Ok(running) => {
                        if !swap
                            && running.described.timers.is_empty()
                            && !running.vm.status().busy()
                            && st.running.as_ref().is_some_and(|r| r.vm.same(&running.vm) && !r.used)
                        {
                            st.running = None;
                            running.vm.stop();
                            if !running.vm.status().ended() {
                                st.stopping = Some(running.vm);
                            }
                        }
                        false
                    }
                    Err(EnsureError::BudgetFull(seen_gen, waiter)) => {
                        let fits = this.inner.config.max_total_memory == 0
                            || this.inner.config.limits.memory <= this.inner.config.max_total_memory;
                        if fits
                            && !st.retired
                            && !this.inner.closed.load(Ordering::SeqCst)
                            && st.plan.as_ref() == Some(&plan)
                            && st.running.as_ref().is_none_or(|r| r.plan != plan)
                        {
                            st.deferred_load = Some((plan, seen_gen, waiter));
                            true
                        } else {
                            false
                        }
                    }
                    Err(EnsureError::Refusal(_)) => false,
                }
            };
            if defer {
                this.supervise(&slot);
            }
        });
    }

    async fn ensure(&self, slot: &Arc<Slot>, plan: &Plan, serve_old: bool) -> Result<Running, Refusal> {
        match self.ensure_inner(slot, plan, serve_old).await {
            Ok(running) => Ok(running),
            Err(EnsureError::Refusal(refusal)) => Err(refusal),
            Err(EnsureError::BudgetFull(_, _)) => Err(self.budget_refusal(plan)),
        }
    }

    async fn ensure_inner(&self, slot: &Arc<Slot>, plan: &Plan, serve_old: bool) -> Result<Running, EnsureError> {
        let usable = |st: &SlotState, swapping_ok: bool| -> Option<Running> {
            st.running
                .as_ref()
                .filter(|r| !r.vm.status().ended() && (r.plan == *plan || (swapping_ok && st.swapping)))
                .cloned()
        };
        let off = || Refusal::new(reason::OFF, format!("{} was turned off here", plan.name));
        let superseded = || {
            Refusal::new(
                reason::INTERRUPTED,
                format!("{}'s service was updated before this call could run", plan.name),
            )
        };
        let not_loaded = |why: &str| {
            Refusal::new(reason::NOT_LOADED, format!("{}'s service didn't load: {why}", plan.name))
        };
        {
            let st = lock(&slot.state);
            if st.retired || self.inner.closed.load(Ordering::SeqCst) {
                return Err(EnsureError::Refusal(off()));
            }
            if st.plan.as_ref() != Some(plan) {
                return Err(EnsureError::Refusal(superseded()));
            }
            if let Some(running) = usable(&st, serve_old) {
                return Ok(running);
            }
            if let Some((_, why)) = st.failed.as_ref().filter(|(hash, _)| *hash == plan.hash) {
                return Err(EnsureError::Refusal(not_loaded(why)));
            }
        }
        let _one = slot.start.lock().await;
        {
            let st = lock(&slot.state);
            if st.retired || self.inner.closed.load(Ordering::SeqCst) {
                return Err(EnsureError::Refusal(off()));
            }
            if st.plan.as_ref() != Some(plan) {
                return Err(EnsureError::Refusal(superseded()));
            }
            if let Some(running) = usable(&st, false) {
                return Ok(running);
            }
            if let Some((_, why)) = st.failed.as_ref().filter(|(hash, _)| *hash == plan.hash) {
                return Err(EnsureError::Refusal(not_loaded(why)));
            }
        }
        let Some(hooks) = self.hooks() else {
            return Err(EnsureError::Refusal(Refusal::new(
                reason::NOT_LOADED,
                "Plugin services aren't ready yet",
            )));
        };
        if let Err(why) = hooks.verify(plan) {
            slot.note(format!("not loaded: {why}"));
            return Err(EnsureError::Refusal(not_loaded(&why)));
        }
        let ops = Arc::new(PluginOps {
            plan: plan.clone(),
            hooks: hooks.clone(),
            http: match guarded_client(&plan.hosts) {
                Ok(http) => http,
                Err(why) => return Err(EnsureError::Refusal(not_loaded(&why))),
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
        };
        let acquire_deadline = Instant::now() + self.inner.config.load_timeout;
        let waiter = self.inner.memory.waiter();
        let mut gen_before = self.inner.memory.generation();
        let mut permit = self
            .inner
            .memory
            .try_acquire(spec.limits.memory, self.inner.config.max_total_memory);
        if permit.is_none() {
            let (wait_vm, freed_during_check) = {
                let mut st = lock(&slot.state);
                let mut freed = false;
                if st.stopping.as_ref().is_some_and(|v| v.status().ended()) {
                    st.stopping = None;
                    freed = true;
                }
                if st.plan.as_ref() == Some(plan)
                    && let Some(old) = st.running.take_if(|r| r.plan != *plan)
                {
                    old.vm.stop();
                    if old.vm.status().ended() {
                        freed = true;
                    } else {
                        st.stopping = Some(old.vm.clone());
                    }
                }
                (st.stopping.clone(), freed)
            };
            if let Some(wait_vm) = wait_vm {
                let wait = acquire_deadline.saturating_duration_since(Instant::now());
                if !wait.is_zero() {
                    let _ = tokio::time::timeout(wait, wait_vm.status().wait_ended()).await;
                }
                let mut st = lock(&slot.state);
                if st.stopping.as_ref().is_some_and(|v| v.same(&wait_vm) && v.status().ended()) {
                    st.stopping = None;
                }
                if st.retired || self.inner.closed.load(Ordering::SeqCst) {
                    return Err(EnsureError::Refusal(off()));
                }
                if st.plan.as_ref() != Some(plan) {
                    return Err(EnsureError::Refusal(superseded()));
                }
                drop(st);
                gen_before = self.inner.memory.generation();
                permit = self
                    .inner
                    .memory
                    .try_acquire(spec.limits.memory, self.inner.config.max_total_memory);
            } else if freed_during_check || self.inner.memory.generation() != gen_before {
                gen_before = self.inner.memory.generation();
                permit = self
                    .inner
                    .memory
                    .try_acquire(spec.limits.memory, self.inner.config.max_total_memory);
            }
        }
        while permit.is_none() {
            let wait = acquire_deadline.saturating_duration_since(Instant::now());
            if wait.is_zero() {
                break;
            }
            let Some(reclaimed) = self.reclaim_idle_vm(&plan.plugin) else {
                break;
            };
            let _ = tokio::time::timeout(wait, reclaimed.status().wait_ended()).await;
            {
                let st = lock(&slot.state);
                if st.retired || self.inner.closed.load(Ordering::SeqCst) {
                    return Err(EnsureError::Refusal(off()));
                }
                if st.plan.as_ref() != Some(plan) {
                    return Err(EnsureError::Refusal(superseded()));
                }
            }
            gen_before = self.inner.memory.generation();
            permit = self
                .inner
                .memory
                .try_acquire(spec.limits.memory, self.inner.config.max_total_memory);
        }
        let Some(permit) = permit else {
            let why = format!(
                "engine plugin memory budget ({} MiB) is full while other services are running or draining",
                self.inner.config.max_total_memory >> 20
            );
            slot.note(format!("not loaded: {why}"));
            return Err(EnsureError::BudgetFull(gen_before, waiter));
        };
        drop(waiter);
        let (gate_tx, gate_rx) = std::sync::mpsc::channel();
        let (vm, loaded) = Vm::start_gated(spec, ops, Some(permit), Some(gate_rx));
        let mut starting = StartingVm::new(slot.clone(), vm.clone());
        let gate_err = {
            let mut st = lock(&slot.state);
            if st.retired || self.inner.closed.load(Ordering::SeqCst) {
                let _ = gate_tx.send(false);
                Some(EnsureError::Refusal(off()))
            } else if st.plan.as_ref() != Some(plan) {
                let _ = gate_tx.send(false);
                Some(EnsureError::Refusal(superseded()))
            } else {
                st.starting = Some(vm.clone());
                let _ = gate_tx.send(true);
                None
            }
        };
        if let Some(err) = gate_err {
            drop(starting);
            return Err(err);
        }
        let outcome = match tokio::time::timeout(self.inner.config.load_timeout, loaded).await {
            Ok(Ok(Ok(described))) => match parse_timers(&described.timers, Instant::now()) {
                Ok(parsed_timers) => Ok((described, parsed_timers)),
                Err(why) => Err(Some(why.to_owned())),
            },
            Ok(Ok(Err(why))) => Err(Some(why)),
            Ok(Err(_)) => Err(Some("it crashed while loading".to_owned())),
            Err(_) => Err(None),
        };
        let (described, parsed_timers) = match outcome {
            Ok(parsed) => parsed,
            Err(why) => {
                let mut st = lock(&slot.state);
                let is_current_attempt = st.starting.as_ref().is_some_and(|s| s.same(&vm));
                if is_current_attempt {
                    st.starting = None;
                }
                vm.stop();
                starting.clear_without_lock();
                if st.retired || self.inner.closed.load(Ordering::SeqCst) {
                    return Err(EnsureError::Refusal(off()));
                }
                if !is_current_attempt || st.plan.as_ref() != Some(plan) {
                    return Err(EnsureError::Refusal(superseded()));
                }
                if let Some(old) = st.running.take_if(|r| r.plan != *plan) {
                    old.vm.stop();
                    if !old.vm.status().ended() {
                        st.stopping = Some(old.vm);
                    }
                }
                return Err(EnsureError::Refusal(match why {
                    Some(why) => {
                        slot.note(format!("didn't load: {why}"));
                        st.failed = Some((plan.hash.clone(), why.clone()));
                        not_loaded(&why)
                    }
                    None => not_loaded(&format!(
                        "it took over {} s",
                        self.inner.config.load_timeout.as_secs()
                    )),
                }));
            }
        };
        let published = {
            let mut st = lock(&slot.state);
            let is_current_attempt = st.starting.as_ref().is_some_and(|s| s.same(&vm));
            if is_current_attempt {
                st.starting = None;
            }
            if st.retired || self.inner.closed.load(Ordering::SeqCst) {
                Err(EnsureError::Refusal(off()))
            } else if !is_current_attempt || st.plan.as_ref() != Some(plan) {
                Err(EnsureError::Refusal(superseded()))
            } else {
                let vm = starting.disarm();
                let running = Running {
                    plan: plan.clone(),
                    vm,
                    described: described.clone(),
                    used: false,
                };
                st.starts += 1;
                st.failed = None;
                st.deferred_load = None;
                st.described = Some((plan.hash.clone(), described.clone()));
                st.timers = parsed_timers
                    .into_iter()
                    .map(|(key, period, default_due)| {
                        let due = st
                            .timers
                            .iter()
                            .find(|t| t.key == key && t.period == period)
                            .map_or(default_due, |t| t.due);
                        Timer { key, period, due }
                    })
                    .collect();
                if let Some(old) = st.running.replace(running.clone()) {
                    old.vm.stop();
                    if !old.vm.status().ended() {
                        st.stopping = Some(old.vm);
                    }
                }
                Ok(running)
            }
        };
        let running = match published {
            Ok(running) => running,
            Err(err) => {
                drop(starting);
                return Err(err);
            }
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
        let slot = self.lookup_or_init_slot(plan)?;
        self.call_slot(slot, plan, kind, name, args, call, timeout).await
    }

    #[allow(clippy::too_many_arguments)]
    async fn call_slot(
        &self,
        slot: Arc<Slot>,
        plan: &Plan,
        kind: Kind,
        name: &str,
        args: Json,
        call: Json,
        timeout: Duration,
    ) -> Result<Json, Refusal> {
        {
            let st = lock(&slot.state);
            if st.retired || self.inner.closed.load(Ordering::SeqCst) {
                return Err(Refusal::new(reason::OFF, format!("{} was turned off here", plan.name)));
            }
            if st.plan.as_ref() != Some(plan) {
                return Err(Refusal::new(
                    reason::INTERRUPTED,
                    format!("{}'s service was updated before this call could run", plan.name),
                ));
            }
        }
        self.supervise(&slot);
        let unknown = || {
            let what = if kind == Kind::Tool { "tool" } else { "method" };
            Refusal::new(reason::UNKNOWN_METHOD, format!("{}'s service has no {what} {name}", plan.name))
        };
        let timeout_refusal = || {
            Refusal::new(
                reason::TIMEOUT,
                format!("{}'s service didn't answer {name} within {} s", plan.name, timeout.as_secs()),
            )
        };
        let deadline = Instant::now() + timeout;
        for attempt in 0..2 {
            let _ensured = self.ensure(&slot, plan, true).await?;
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(timeout_refusal());
            }
            let dispatched = {
                let mut st = lock(&slot.state);
                if st.retired || self.inner.closed.load(Ordering::SeqCst) {
                    return Err(Refusal::new(reason::OFF, format!("{} was turned off here", plan.name)));
                }
                if st.plan.as_ref() != Some(plan) {
                    return Err(Refusal::new(
                        reason::INTERRUPTED,
                        format!("{}'s service was updated before this call could run", plan.name),
                    ));
                }
                let swapping = st.swapping;
                match st
                    .running
                    .as_mut()
                    .filter(|r| !r.vm.status().ended() && (r.plan == *plan || swapping))
                {
                    Some(current) => {
                        let safe = match kind {
                            Kind::Method => *current.described.methods.get(name).ok_or_else(unknown)?,
                            Kind::Tool if !current.described.tools.iter().any(|t| t == name) => {
                                return Err(unknown());
                            }
                            Kind::Event if !current.described.listeners.iter().any(|l| l.0 == name) => {
                                return Err(unknown());
                            }
                            Kind::Tool | Kind::Timer | Kind::Event => false,
                        };
                        current.used = true;
                        let reply = current.vm.call(kind, name, args.clone(), call.clone());
                        Ok((current.vm.clone(), safe, reply))
                    }
                    None => Err(st.stopping.clone()),
                }
            };
            let (dispatched_vm, safe, reply) = match dispatched {
                Ok(triple) => triple,
                Err(wait_vm) => {
                    if attempt == 0 {
                        if let Some(wait_vm) = wait_vm {
                            let remaining = deadline.saturating_duration_since(Instant::now());
                            if remaining.is_zero()
                                || tokio::time::timeout(remaining, wait_vm.status().wait_ended())
                                    .await
                                    .is_err()
                            {
                                return Err(timeout_refusal());
                            }
                        }
                        continue;
                    }
                    return Err(Refusal::new(
                        reason::INTERRUPTED,
                        format!("{}'s service stopped before {name} could run", plan.name),
                    ));
                }
            };
            match tokio::time::timeout(remaining, reply).await {
                Ok(Ok(Ok(value))) => return Ok(value),
                Ok(Ok(Err(Failure::Error(why)))) => return Err(Refusal::new(reason::FAILED, why)),
                Ok(Ok(Err(Failure::Unknown))) => return Err(unknown()),
                Ok(Ok(Err(Failure::Stopping))) => {
                    let (still_current, has_replacement) = {
                        let mut st = lock(&slot.state);
                        if let Some(dead) = st.running.take_if(|r| r.vm.same(&dispatched_vm)) {
                            dead.vm.stop();
                            if !dead.vm.status().ended() {
                                st.stopping = Some(dead.vm);
                            }
                        }
                        let current = !st.retired
                            && !self.inner.closed.load(Ordering::SeqCst)
                            && st.plan.as_ref() == Some(plan);
                        let replacement = st
                            .running
                            .as_ref()
                            .is_some_and(|r| !r.vm.status().ended() && r.plan == *plan);
                        (current, replacement)
                    };
                    if still_current && attempt == 0 {
                        if !has_replacement {
                            let remaining = deadline.saturating_duration_since(Instant::now());
                            if remaining.is_zero()
                                || tokio::time::timeout(remaining, dispatched_vm.status().wait_ended())
                                    .await
                                    .is_err()
                            {
                                return Err(timeout_refusal());
                            }
                        }
                        continue;
                    }
                    return Err(Refusal::new(
                        reason::INTERRUPTED,
                        format!("{}'s service was updated or stopped before {name} could run", plan.name),
                    ));
                }
                Ok(Err(_)) => {
                    let still_current = {
                        let mut st = lock(&slot.state);
                        if let Some(dead) = st.running.take_if(|r| r.vm.same(&dispatched_vm)) {
                            dead.vm.stop();
                            if !dead.vm.status().ended() {
                                st.stopping = Some(dead.vm);
                            }
                        }
                        !st.retired
                            && !self.inner.closed.load(Ordering::SeqCst)
                            && st.plan.as_ref() == Some(plan)
                    };
                    if safe && still_current && attempt == 0 {
                        let remaining = deadline.saturating_duration_since(Instant::now());
                        if remaining.is_zero()
                            || tokio::time::timeout(remaining, dispatched_vm.status().wait_ended())
                                .await
                                .is_err()
                        {
                            return Err(timeout_refusal());
                        }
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
                Err(_) => return Err(timeout_refusal()),
            }
        }
        unreachable!("the loop returns")
    }

    pub async fn tools(&self, plan: &Plan) -> Result<Vec<String>, Refusal> {
        let slot = self.lookup_or_init_slot(plan)?;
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
        let slots: Vec<Arc<Slot>> = {
            let mut slots = lock(&self.inner.slots);
            self.inner.closed.store(true, Ordering::SeqCst);
            let drained: Vec<Arc<Slot>> = slots.drain().map(|(_, s)| s).collect();
            for slot in &drained {
                let mut st = lock(&slot.state);
                st.retired = true;
                if let Some(vm) = st.starting.take() {
                    vm.stop();
                }
                if let Some(running) = &st.running {
                    running.vm.stop();
                }
            }
            drained
        };
        for slot in slots {
            retire(&slot, "Zeron is stopping");
        }
    }
}

fn parse_timers(timers: &[(String, f64)], now: Instant) -> Result<Vec<(String, Duration, Instant)>, &'static str> {
    let mut parsed = Vec::with_capacity(timers.len());
    for (key, seconds) in timers {
        if !seconds.is_finite() || *seconds < 0.0 {
            return Err("invalid timer interval");
        }
        let clamped = seconds.clamp(30.0, 365.0 * 24.0 * 3600.0);
        let period = Duration::try_from_secs_f64(clamped).map_err(|_| "invalid timer interval")?;
        let due = now.checked_add(period).ok_or("timer deadline overflow")?;
        parsed.push((key.clone(), period, due));
    }
    Ok(parsed)
}

fn retire(slot: &Arc<Slot>, why: &str) {
    let mut st = lock(&slot.state);
    st.retired = true;
    st.swapping = false;
    st.deferred_load = None;
    st.discovering = None;
    if let Some(vm) = st.starting.take() {
        vm.stop();
    }
    if let Some(vm) = st.stopping.take() {
        vm.stop();
    }
    if let Some(running) = st.running.take() {
        running.vm.stop();
        slot.note(format!("stopped: {why}"));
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
        let (fire, plan, next, retry_load, wait_for_memory) = {
            let mut st = lock(&slot.state);
            if st.retired {
                return;
            }
            if st.stopping.as_ref().is_some_and(|v| v.status().ended()) {
                st.stopping = None;
            }
            let mut look_at = None;
            if let Some(running) = &st.running {
                let status = running.vm.status();
                let idle_for = status.idle_for();
                if status.ended() {
                    st.running = None;
                } else if !status.busy() && idle_for >= config.idle {
                    running.vm.stop();
                    let vm = running.vm.clone();
                    st.running = None;
                    st.stopping = Some(vm);
                    slot.note("stopped (idle)".into());
                } else if status.busy() {
                    look_at = Some(now + config.tick);
                } else {
                    look_at = Some(now + (config.idle - idle_for));
                }
            }
            let mut retry_load = None;
            let mut wait_for_memory = None;
            if let Some((deferred_plan, seen_gen, _)) = &st.deferred_load {
                let deferred_plan = deferred_plan.clone();
                let seen_gen = *seen_gen;
                if st.plan.as_ref() != Some(&deferred_plan)
                    || st.running.as_ref().is_some_and(|r| r.plan == deferred_plan)
                {
                    st.deferred_load = None;
                } else if services.inner.memory.generation() != seen_gen {
                    st.deferred_load = None;
                    st.discovering = Some(deferred_plan.clone());
                    retry_load = Some(deferred_plan);
                } else {
                    wait_for_memory = Some(seen_gen);
                }
            }
            let mut fire = Vec::new();
            for timer in st.timers.iter_mut() {
                if timer.due <= now {
                    fire.push(timer.key.clone());
                    timer.due = now.checked_add(timer.period).unwrap_or(now);
                }
            }
            let next = st.timers.iter().map(|t| t.due).chain(look_at).min();
            (fire, st.plan.clone(), next, retry_load, wait_for_memory)
        };
        if let Some(retry_plan) = retry_load {
            services.load_beside(slot.clone(), retry_plan);
        }
        if let Some(plan) = plan {
            for key in fire {
                let (services, plan, slot) = (services.clone(), plan.clone(), slot.clone());
                tokio::spawn(async move {
                    let call = json!({ "kind": "timer", "from": services.hooks().map(|h| h.device()) });
                    if let Err(refusal) = services
                        .call_slot(slot.clone(), &plan, Kind::Timer, &key, Json::Null, call, MAX_TIMEOUT)
                        .await
                    {
                        slot.note(format!("timer {key} failed: {}", refusal.message));
                    }
                });
            }
        }
        let memory = wait_for_memory.map(|seen_gen| (services.inner.memory.clone(), seen_gen));
        drop(slot);
        drop(services);
        match (next, memory) {
            (Some(at), Some((pool, seen_gen))) => {
                let freed = pool.freed();
                tokio::pin!(freed);
                freed.as_mut().enable();
                if pool.generation() != seen_gen {
                    continue;
                }
                let wait = at
                    .saturating_duration_since(now)
                    .max(Duration::from_millis(10));
                tokio::select! {
                    () = tokio::time::sleep(wait) => {}
                    () = wake.notified() => {}
                    () = &mut freed => {}
                }
            }
            (None, Some((pool, seen_gen))) => {
                let freed = pool.freed();
                tokio::pin!(freed);
                freed.as_mut().enable();
                if pool.generation() != seen_gen {
                    continue;
                }
                tokio::select! {
                    () = wake.notified() => {}
                    () = &mut freed => {}
                }
            }
            (Some(at), None) => {
                let wait = at
                    .saturating_duration_since(now)
                    .max(Duration::from_millis(10));
                tokio::select! {
                    () = tokio::time::sleep(wait) => {}
                    () = wake.notified() => {}
                }
            }
            (None, None) => wake.notified().await,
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
