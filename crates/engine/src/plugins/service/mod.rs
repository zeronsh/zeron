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
use vm::{Done, LoadError, MAX_TIMERS, MemoryPool, Ops, Spec, Vm};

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
        self.wake.notify_waiters();
    }
}

#[derive(Clone)]
struct LiveVm {
    vm: Vm,
    revoked: Arc<AtomicBool>,
}

impl LiveVm {
    fn new(vm: Vm, revoked: Arc<AtomicBool>) -> Self {
        Self { vm, revoked }
    }

    fn stop(&self) {
        self.vm.stop();
    }

    fn revoke_and_stop(&self) {
        self.revoked.store(true, Ordering::SeqCst);
        self.vm.stop();
    }
}

struct TeardownVm {
    live: LiveVm,
    block_start: bool,
}

#[derive(Default)]
struct SlotState {
    plan: Option<Plan>,
    running: Option<Running>,
    starting: Option<LiveVm>,
    teardown: Vec<TeardownVm>,
    described: Option<(String, Described)>,
    failed: Option<(String, String)>,
    discovering: Option<u64>,
    next_discover: u64,
    timers: Vec<Timer>,
    timer_gen: u64,
    swapping: bool,
    retired: bool,
    supervisor: Option<tokio::task::JoinHandle<()>>,
    starts: u32,
}

impl SlotState {
    fn record_teardown(&mut self, live: LiveVm, block_start: bool) {
        self.teardown.retain(|e| !e.live.vm.status().ended());
        if live.vm.status().ended() {
            return;
        }
        if let Some(existing) = self.teardown.iter_mut().find(|e| e.live.vm.same(&live.vm)) {
            existing.block_start |= block_start;
        } else {
            self.teardown.push(TeardownVm { live, block_start });
        }
    }

    fn revoke_all(&mut self) {
        if let Some(live) = self.starting.take() {
            live.revoke_and_stop();
            self.record_teardown(live, true);
        }
        if let Some(running) = self.running.take() {
            running.live.revoke_and_stop();
            self.record_teardown(running.live, true);
        }
        for entry in &mut self.teardown {
            entry.live.revoke_and_stop();
            entry.block_start = true;
        }
        self.teardown.retain(|e| !e.live.vm.status().ended());
    }
}

struct StartingVm {
    slot: Arc<Slot>,
    live: Option<LiveVm>,
}

impl StartingVm {
    fn new(slot: Arc<Slot>, live: LiveVm) -> Self {
        Self { slot, live: Some(live) }
    }

    fn disarm(&mut self) -> LiveVm {
        self.live.take().expect("starting vm already disarmed")
    }

    fn clear_without_lock(&mut self) {
        self.live = None;
    }
}

impl Drop for StartingVm {
    fn drop(&mut self) {
        if let Some(live) = self.live.take() {
            let mut st = lock(&self.slot.state);
            live.stop();
            if st.starting.as_ref().is_some_and(|s| s.vm.same(&live.vm)) {
                st.starting = None;
            }
            st.record_teardown(live, true);
        }
    }
}

struct DiscoverGuard {
    slot: Arc<Slot>,
    id: u64,
}

impl Drop for DiscoverGuard {
    fn drop(&mut self) {
        let mut st = lock(&self.slot.state);
        if st.discovering == Some(self.id) {
            st.discovering = None;
            st.swapping = false;
        }
    }
}

enum EnsureOutcome {
    Ready(Running),
    BudgetFull {
        refusal: Refusal,
        failed_vm: Vm,
        headroom: usize,
    },
    Refused(Refusal),
}

#[derive(Clone)]
struct Running {
    plan: Plan,
    live: LiveVm,
    described: Described,
    used: bool,
}

fn grants_preserved(old: &Plan, new: &Plan) -> bool {
    let allowed_ok = old.allowed.iter().all(|p| new.allowed.iter().any(|q| q == p));
    let commands_ok = !old.allows("commands")
        || old.commands.iter().all(|c| new.commands.iter().any(|q| q == c));
    let hosts_ok = !old.allows("network")
        || (old.hosts.iter().all(|h| new.hosts.iter().any(|q| q == h))
            && new.hosts.iter().all(|h| old.hosts.iter().any(|q| q == h)));
    allowed_ok && commands_ok && hosts_ok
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
        let memory = MemoryPool::new(config.max_total_memory);
        Self {
            inner: Arc::new(Shared {
                config,
                store_dir: store_dir.to_path_buf(),
                hooks: OnceLock::new(),
                slots: Mutex::new(HashMap::new()),
                memory,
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
                st.swapping = false;
                st.discovering = None;
                st.revoke_all();
            }
            let mut active = Vec::with_capacity(plans.len());
            for plan in plans {
                if let Some(slot) = slots.get(&plan.plugin).cloned() {
                    let discover_id = {
                        let mut st = lock(&slot.state);
                        if st.retired {
                            continue;
                        }
                        if st.plan.as_ref() == Some(&plan) {
                            let needs = st.running.is_none()
                                && st.described.is_none()
                                && st.failed.is_none()
                                && st.discovering.is_none();
                            if needs {
                                st.next_discover += 1;
                                let id = st.next_discover;
                                st.discovering = Some(id);
                                Some(id)
                            } else {
                                None
                            }
                        } else {
                            if st.failed.as_ref().is_some_and(|(hash, _)| *hash != plan.hash) {
                                st.failed = None;
                            }
                            let preserved = st
                                .plan
                                .as_ref()
                                .is_none_or(|old| grants_preserved(old, &plan))
                                && st
                                    .running
                                    .as_ref()
                                    .is_none_or(|r| grants_preserved(&r.plan, &plan));
                            if preserved {
                                if let Some(live) = st.starting.take() {
                                    live.stop();
                                    st.record_teardown(live, true);
                                }
                            } else {
                                st.revoke_all();
                            }
                            st.swapping = false;
                            st.discovering = None;
                            st.plan = Some(plan.clone());
                            let needs = match &st.running {
                                Some(running) => running.plan != plan,
                                None => st.described.as_ref().is_none_or(|(hash, _)| *hash != plan.hash),
                            };
                            if needs {
                                st.next_discover += 1;
                                let id = st.next_discover;
                                st.discovering = Some(id);
                                Some(id)
                            } else {
                                None
                            }
                        }
                    };
                    active.push((slot, plan, discover_id));
                } else {
                    let slot = Arc::new(Slot::new(&plan.plugin));
                    {
                        let mut st = lock(&slot.state);
                        st.plan = Some(plan.clone());
                        st.next_discover = 1;
                        st.discovering = Some(1);
                    }
                    slots.insert(plan.plugin.clone(), slot.clone());
                    active.push((slot, plan, Some(1)));
                }
            }
            self.inner.synced.store(true, Ordering::SeqCst);
            (gone, active)
        };
        for slot in gone {
            retire(&slot, "it's off, removed or no longer allowed here");
        }
        for (slot, plan, discover_id) in active {
            self.supervise(&slot);
            if let Some(id) = discover_id {
                self.load_beside(slot, plan, id);
            }
        }
    }

    fn load_beside(&self, slot: Arc<Slot>, plan: Plan, discover_id: u64) {
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            let mut st = lock(&slot.state);
            if st.discovering == Some(discover_id) {
                st.discovering = None;
                st.swapping = false;
            }
            return;
        };
        let this = self.clone();
        runtime.spawn(async move {
            let _discover = DiscoverGuard {
                slot: slot.clone(),
                id: discover_id,
            };
            loop {
                let swap = {
                    let mut st = lock(&slot.state);
                    if st.retired
                        || this.inner.closed.load(Ordering::SeqCst)
                        || st.plan.as_ref() != Some(&plan)
                        || st.discovering != Some(discover_id)
                    {
                        return;
                    }
                    let swap = st.running.is_some();
                    if !swap && st.described.as_ref().is_some_and(|(hash, _)| *hash == plan.hash) {
                        return;
                    }
                    st.swapping = swap;
                    swap
                };
                match this
                    .ensure_inner(&slot, &plan, false, Some(discover_id), None)
                    .await
                {
                    EnsureOutcome::Ready(running) => {
                        let mut st = lock(&slot.state);
                        if st.discovering == Some(discover_id) {
                            st.swapping = false;
                        }
                        if !swap
                            && running.described.timers.is_empty()
                            && !running.live.vm.status().busy()
                            && st
                                .running
                                .as_ref()
                                .is_some_and(|r| r.live.vm.same(&running.live.vm) && !r.used)
                        {
                            st.running = None;
                            running.live.stop();
                            st.record_teardown(running.live, true);
                        }
                        return;
                    }
                    EnsureOutcome::BudgetFull {
                        failed_vm,
                        headroom,
                        ..
                    } => {
                        failed_vm.status().wait_ended().await;
                        loop {
                            let released = this.inner.memory.released();
                            tokio::pin!(released);
                            released.as_mut().enable();
                            let wake = slot.wake.notified();
                            tokio::pin!(wake);
                            wake.as_mut().enable();
                            {
                                let st = lock(&slot.state);
                                if st.retired
                                    || this.inner.closed.load(Ordering::SeqCst)
                                    || st.plan.as_ref() != Some(&plan)
                                    || st.discovering != Some(discover_id)
                                {
                                    return;
                                }
                            }
                            if this.inner.memory.available() > headroom
                                && this
                                    .inner
                                    .memory
                                    .has_startup_headroom(this.inner.config.limits.memory)
                            {
                                break;
                            }
                            tokio::select! {
                                () = &mut released => {}
                                () = &mut wake => {}
                            }
                        }
                    }
                    EnsureOutcome::Refused(_) => return,
                }
            }
        });
    }

    async fn ensure(
        &self,
        slot: &Arc<Slot>,
        plan: &Plan,
        serve_old: bool,
        deadline: Option<Instant>,
    ) -> Result<Running, Refusal> {
        match self.ensure_inner(slot, plan, serve_old, None, deadline).await {
            EnsureOutcome::Ready(running) => Ok(running),
            EnsureOutcome::BudgetFull { refusal, .. } | EnsureOutcome::Refused(refusal) => Err(refusal),
        }
    }

    async fn ensure_inner(
        &self,
        slot: &Arc<Slot>,
        plan: &Plan,
        serve_old: bool,
        discover_id: Option<u64>,
        caller_deadline: Option<Instant>,
    ) -> EnsureOutcome {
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
        let timeout_err = || match caller_deadline {
            Some(_) => Refusal::new(
                reason::TIMEOUT,
                format!("{}'s service didn't finish loading in time", plan.name),
            ),
            None => not_loaded(&format!(
                "it took over {} s",
                self.inner.config.load_timeout.as_secs()
            )),
        };
        let check_ready = |st: &mut SlotState, swapping_ok: bool| -> Option<EnsureOutcome> {
            if st.retired || self.inner.closed.load(Ordering::SeqCst) {
                return Some(EnsureOutcome::Refused(off()));
            }
            if st.plan.as_ref() != Some(plan) {
                return Some(EnsureOutcome::Refused(superseded()));
            }
            if discover_id.is_some_and(|id| st.discovering != Some(id)) {
                return Some(EnsureOutcome::Refused(superseded()));
            }
            let swapping = st.swapping;
            if let Some(running) = st
                .running
                .as_mut()
                .filter(|r| !r.live.vm.status().ended() && (r.plan == *plan || (swapping_ok && swapping)))
            {
                if discover_id.is_none() {
                    running.used = true;
                }
                return Some(EnsureOutcome::Ready(running.clone()));
            }
            if discover_id.is_some()
                && !swapping
                && st.running.is_none()
                && st.described.as_ref().is_some_and(|(hash, _)| *hash == plan.hash)
            {
                return Some(EnsureOutcome::Refused(superseded()));
            }
            if let Some((_, why)) = st.failed.as_ref().filter(|(hash, _)| *hash == plan.hash) {
                return Some(EnsureOutcome::Refused(not_loaded(why)));
            }
            None
        };
        {
            let mut st = lock(&slot.state);
            if let Some(result) = check_ready(&mut st, serve_old) {
                return result;
            }
        }
        let _one = slot.start.lock().await;
        let wait_deadline = caller_deadline
            .unwrap_or_else(|| Instant::now() + self.inner.config.load_timeout);
        loop {
            let wait_vm = {
                let mut st = lock(&slot.state);
                st.teardown.retain(|e| !e.live.vm.status().ended());
                if let Some(result) = check_ready(&mut st, false) {
                    return result;
                }
                st.teardown
                    .iter()
                    .find(|e| e.block_start && !e.live.vm.status().ended())
                    .map(|e| e.live.vm.clone())
            };
            let Some(wait_vm) = wait_vm else {
                break;
            };
            let remaining = wait_deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero()
                || tokio::time::timeout(remaining, wait_vm.status().wait_ended())
                    .await
                    .is_err()
            {
                return EnsureOutcome::Refused(timeout_err());
            }
        }
        let Some(hooks) = self.hooks() else {
            return EnsureOutcome::Refused(Refusal::new(
                reason::NOT_LOADED,
                "Plugin services aren't ready yet",
            ));
        };
        if let Err(why) = hooks.verify(plan) {
            slot.note(format!("not loaded: {why}"));
            return EnsureOutcome::Refused(not_loaded(&why));
        }
        let revoked = Arc::new(AtomicBool::new(false));
        let ops = Arc::new(PluginOps {
            plan: plan.clone(),
            hooks: hooks.clone(),
            http: match guarded_client(&plan.hosts) {
                Ok(http) => http,
                Err(why) => return EnsureOutcome::Refused(not_loaded(&why)),
            },
            runtime: tokio::runtime::Handle::current(),
            slot: Arc::downgrade(slot),
            revoked: revoked.clone(),
        });
        let spec = Spec {
            plugin: plan.plugin.clone(),
            dir: plan.dir.clone(),
            entry: plan.entry.clone(),
            device: hooks.device(),
            store: Some(Self::store_path(&self.inner.store_dir, &plan.plugin)),
            limits: self.inner.config.limits.clone(),
        };
        let (gate_tx, gate_rx) = std::sync::mpsc::channel();
        let (vm, loaded) = Vm::start_gated(spec, ops, Some(self.inner.memory.clone()), Some(gate_rx));
        let live = LiveVm::new(vm, revoked);
        let mut starting = StartingVm::new(slot.clone(), live.clone());
        let gate_err = {
            let mut st = lock(&slot.state);
            if st.retired || self.inner.closed.load(Ordering::SeqCst) {
                let _ = gate_tx.send(false);
                Some(off())
            } else if st.plan.as_ref() != Some(plan)
                || discover_id.is_some_and(|id| st.discovering != Some(id))
            {
                let _ = gate_tx.send(false);
                Some(superseded())
            } else {
                st.starting = Some(live.clone());
                let _ = gate_tx.send(true);
                None
            }
        };
        if let Some(err) = gate_err {
            drop(starting);
            return EnsureOutcome::Refused(err);
        }
        enum LoadFailure {
            Permanent(String),
            BudgetFull { message: String, headroom: usize },
            Timeout,
        }
        let load_wait = self
            .inner
            .config
            .load_timeout
            .min(wait_deadline.saturating_duration_since(Instant::now()));
        let outcome = if load_wait.is_zero() {
            Err(LoadFailure::Timeout)
        } else {
            match tokio::time::timeout(load_wait, loaded).await {
                Ok(Ok(Ok(described))) => match parse_timers(&described.timers, Instant::now()) {
                    Ok(parsed_timers) => Ok((described, parsed_timers)),
                    Err(why) => Err(LoadFailure::Permanent(why.to_owned())),
                },
                Ok(Ok(Err(LoadError::Failed(why)))) => Err(LoadFailure::Permanent(why)),
                Ok(Ok(Err(LoadError::BudgetFull { message, headroom }))) => {
                    Err(LoadFailure::BudgetFull { message, headroom })
                }
                Ok(Err(_)) => Err(LoadFailure::Permanent("it crashed while loading".to_owned())),
                Err(_) => Err(LoadFailure::Timeout),
            }
        };
        let (described, parsed_timers) = match outcome {
            Ok(parsed) => parsed,
            Err(failure) => {
                let mut st = lock(&slot.state);
                let is_current_attempt = st.starting.as_ref().is_some_and(|s| s.vm.same(&live.vm));
                if is_current_attempt {
                    st.starting = None;
                }
                live.stop();
                st.record_teardown(live.clone(), true);
                starting.clear_without_lock();
                if st.retired || self.inner.closed.load(Ordering::SeqCst) {
                    return EnsureOutcome::Refused(off());
                }
                if !is_current_attempt
                    || st.plan.as_ref() != Some(plan)
                    || discover_id.is_some_and(|id| st.discovering != Some(id))
                {
                    return EnsureOutcome::Refused(superseded());
                }
                return match failure {
                    LoadFailure::BudgetFull { message, headroom } => {
                        slot.note(format!("didn't load: {message}"));
                        EnsureOutcome::BudgetFull {
                            refusal: not_loaded(&message),
                            failed_vm: live.vm,
                            headroom,
                        }
                    }
                    LoadFailure::Permanent(why) => {
                        if let Some(old) = st.running.take_if(|r| r.plan != *plan) {
                            old.live.stop();
                            st.record_teardown(old.live, true);
                        }
                        slot.note(format!("didn't load: {why}"));
                        st.failed = Some((plan.hash.clone(), why.clone()));
                        EnsureOutcome::Refused(not_loaded(&why))
                    }
                    LoadFailure::Timeout => {
                        if let Some(old) = st.running.take_if(|r| r.plan != *plan) {
                            old.live.stop();
                            st.record_teardown(old.live, true);
                        }
                        EnsureOutcome::Refused(timeout_err())
                    }
                };
            }
        };
        let published = {
            let mut st = lock(&slot.state);
            let is_current_attempt = st.starting.as_ref().is_some_and(|s| s.vm.same(&live.vm));
            if is_current_attempt {
                st.starting = None;
            }
            if st.retired || self.inner.closed.load(Ordering::SeqCst) {
                Err(off())
            } else if !is_current_attempt
                || st.plan.as_ref() != Some(plan)
                || discover_id.is_some_and(|id| st.discovering != Some(id))
            {
                Err(superseded())
            } else {
                let live = starting.disarm();
                let running = Running {
                    plan: plan.clone(),
                    live,
                    described: described.clone(),
                    used: discover_id.is_none(),
                };
                let same_plan_hash = st
                    .described
                    .as_ref()
                    .is_some_and(|(hash, _)| *hash == plan.hash);
                let existing_due: HashMap<(&str, Duration), Instant> = st
                    .timers
                    .iter()
                    .map(|t| ((t.key.as_str(), t.period), t.due))
                    .collect();
                let next_timers: Vec<Timer> = parsed_timers
                    .into_iter()
                    .map(|(key, period, default_due)| {
                        let due = existing_due
                            .get(&(key.as_str(), period))
                            .copied()
                            .unwrap_or(default_due);
                        Timer { key, period, due }
                    })
                    .collect();
                let schedule_changed = st.timers.len() != next_timers.len()
                    || st
                        .timers
                        .iter()
                        .zip(&next_timers)
                        .any(|(old, new)| old.key != new.key || old.period != new.period);
                if !same_plan_hash || schedule_changed {
                    st.timer_gen += 1;
                }
                st.starts += 1;
                st.failed = None;
                st.described = Some((plan.hash.clone(), described.clone()));
                st.timers = next_timers;
                if let Some(old) = st.running.replace(running.clone()) {
                    old.live.stop();
                    st.record_teardown(old.live, false);
                }
                Ok(running)
            }
        };
        let running = match published {
            Ok(running) => running,
            Err(err) => {
                drop(starting);
                return EnsureOutcome::Refused(err);
            }
        };
        slot.note(format!("started ({} {})", plan.name, plan.version));
        hooks.listeners(&plan.plugin, &described.listeners);
        self.supervise(slot);
        EnsureOutcome::Ready(running)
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
        self.call_slot(slot, plan, kind, name, args, call, timeout, None).await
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
        expected_timer_gen: Option<u64>,
    ) -> Result<Json, Refusal> {
        {
            let st = lock(&slot.state);
            if st.retired || self.inner.closed.load(Ordering::SeqCst) {
                return Err(Refusal::new(reason::OFF, format!("{} was turned off here", plan.name)));
            }
            if st.plan.as_ref() != Some(plan)
                || expected_timer_gen.is_some_and(|g| st.timer_gen != g)
            {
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
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(timeout_refusal());
            }
            if attempt > 0 {
                let st = lock(&slot.state);
                if st.retired || self.inner.closed.load(Ordering::SeqCst) {
                    return Err(Refusal::new(reason::OFF, format!("{} was turned off here", plan.name)));
                }
                if st.plan.as_ref() != Some(plan)
                    || expected_timer_gen.is_some_and(|g| st.timer_gen != g)
                {
                    return Err(Refusal::new(
                        reason::INTERRUPTED,
                        format!("{}'s service was updated before this call could run", plan.name),
                    ));
                }
            }
            let _ensured = match tokio::time::timeout(
                remaining,
                self.ensure(&slot, plan, true, Some(deadline)),
            )
            .await
            {
                Ok(result) => result?,
                Err(_) => return Err(timeout_refusal()),
            };
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(timeout_refusal());
            }
            let dispatched = {
                let mut st = lock(&slot.state);
                if st.retired || self.inner.closed.load(Ordering::SeqCst) {
                    return Err(Refusal::new(reason::OFF, format!("{} was turned off here", plan.name)));
                }
                if st.plan.as_ref() != Some(plan)
                    || expected_timer_gen.is_some_and(|g| st.timer_gen != g)
                {
                    return Err(Refusal::new(
                        reason::INTERRUPTED,
                        format!("{}'s service was updated before this call could run", plan.name),
                    ));
                }
                let swapping = st.swapping;
                st.running
                    .as_mut()
                    .filter(|r| !r.live.vm.status().ended() && (r.plan == *plan || swapping))
                    .map(|current| {
                        let safe = match kind {
                            Kind::Method => current.described.methods.get(name).copied().ok_or_else(unknown),
                            Kind::Tool if !current.described.tools.iter().any(|t| t == name) => Err(unknown()),
                            Kind::Event if !current.described.listeners.iter().any(|l| l.0 == name) => {
                                Err(unknown())
                            }
                            Kind::Tool | Kind::Timer | Kind::Event => Ok(false),
                        }?;
                        current.used = true;
                        let reply = current.live.vm.call(kind, name, args.clone(), call.clone());
                        Ok((current.live.vm.clone(), safe, reply))
                    })
                    .transpose()?
            };
            let Some((dispatched_vm, safe, reply)) = dispatched else {
                if attempt == 0 {
                    continue;
                }
                return Err(Refusal::new(
                    reason::INTERRUPTED,
                    format!("{}'s service stopped before {name} could run", plan.name),
                ));
            };
            match tokio::time::timeout(remaining, reply).await {
                Ok(Ok(Ok(value))) => return Ok(value),
                Ok(Ok(Err(Failure::Error(why)))) => return Err(Refusal::new(reason::FAILED, why)),
                Ok(Ok(Err(Failure::Unknown))) => return Err(unknown()),
                Ok(Ok(Err(Failure::Stopping))) => {
                    let (still_current, has_replacement) = {
                        let mut st = lock(&slot.state);
                        if let Some(dead) = st.running.take_if(|r| r.live.vm.same(&dispatched_vm)) {
                            dead.live.stop();
                            st.record_teardown(dead.live, true);
                        }
                        let current = !st.retired
                            && !self.inner.closed.load(Ordering::SeqCst)
                            && st.plan.as_ref() == Some(plan)
                            && expected_timer_gen.is_none_or(|g| st.timer_gen == g);
                        let replacement = st
                            .running
                            .as_ref()
                            .is_some_and(|r| !r.live.vm.status().ended() && r.plan == *plan);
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
                        if let Some(dead) = st.running.take_if(|r| r.live.vm.same(&dispatched_vm)) {
                            dead.live.stop();
                            st.record_teardown(dead.live, true);
                        }
                        !st.retired
                            && !self.inner.closed.load(Ordering::SeqCst)
                            && st.plan.as_ref() == Some(plan)
                            && expected_timer_gen.is_none_or(|g| st.timer_gen == g)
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
        Ok(self.ensure(&slot, plan, true, None).await?.described.tools)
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
            slot.wake.notify_waiters();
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
        let running = st.running.as_ref().filter(|r| !r.live.vm.status().ended());
        let described = running.map(|r| &r.described).or(st.described.as_ref().map(|(_, d)| d));
        let mut out = json!({
            "running": running.is_some(),
            "starts": st.starts,
            "log": lock(&slot.log).iter().collect::<Vec<_>>(),
        });
        if let Some(running) = running {
            out["version"] = json!(running.plan.version);
            out["busy"] = json!(running.live.vm.status().busy());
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
                st.swapping = false;
                st.discovering = None;
                st.revoke_all();
            }
            drained
        };
        for slot in slots {
            retire(&slot, "Zeron is stopping");
        }
    }
}

fn parse_timers(timers: &[(String, f64)], now: Instant) -> Result<Vec<(String, Duration, Instant)>, &'static str> {
    if timers.len() > MAX_TIMERS {
        return Err("too many timers registered");
    }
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
    {
        let mut st = lock(&slot.state);
        let had_running = st.running.is_some();
        st.retired = true;
        st.swapping = false;
        st.discovering = None;
        st.timer_gen += 1;
        st.timers.clear();
        st.revoke_all();
        if had_running {
            slot.note(format!("stopped: {why}"));
        }
        if let Some(task) = st.supervisor.take() {
            task.abort();
        }
    }
    slot.wake.notify_waiters();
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
        let (fire, plan, timer_gen, next) = {
            let mut st = lock(&slot.state);
            if st.retired {
                return;
            }
            st.teardown.retain(|e| !e.live.vm.status().ended());
            let mut look_at = None;
            if let Some(running) = &st.running {
                let status = running.live.vm.status();
                let idle_for = status.idle_for();
                if status.ended() {
                    st.running = None;
                } else if !status.busy() && idle_for >= config.idle {
                    if let Some(idle_running) = st.running.take() {
                        idle_running.live.stop();
                        st.record_teardown(idle_running.live, true);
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
                    timer.due = now.checked_add(timer.period).unwrap_or(now);
                }
            }
            let next = st.timers.iter().map(|t| t.due).chain(look_at).min();
            (fire, st.plan.clone(), st.timer_gen, next)
        };
        if let Some(plan) = plan {
            for key in fire {
                let (services, plan, slot) = (services.clone(), plan.clone(), slot.clone());
                tokio::spawn(async move {
                    let call = json!({ "kind": "timer", "from": services.hooks().map(|h| h.device()) });
                    if let Err(refusal) = services
                        .call_slot(
                            slot.clone(),
                            &plan,
                            Kind::Timer,
                            &key,
                            Json::Null,
                            call,
                            MAX_TIMEOUT,
                            Some(timer_gen),
                        )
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
    revoked: Arc<AtomicBool>,
}

impl PluginOps {
    fn revoked_error(&self) -> String {
        format!("{}'s permissions were revoked", self.plan.name)
    }
}

impl Ops for PluginOps {
    fn start(&self, kind: &str, args: Json, done: Done) {
        if self.revoked.load(Ordering::Acquire) {
            return done(Err(self.revoked_error()));
        }
        let name = &self.plan.name;
        match kind {
            "run" => {
                if !self.plan.allows("commands") {
                    return done(Err(format!("{name} wasn't allowed to run programs on this device")));
                }
                let (allowed, hooks, revoked, revoked_msg) = (
                    self.plan.commands.clone(),
                    self.hooks.clone(),
                    self.revoked.clone(),
                    self.revoked_error(),
                );
                self.runtime.spawn_blocking(move || {
                    if revoked.load(Ordering::Acquire) {
                        return done(Err(revoked_msg));
                    }
                    let trusted = |dir: &Path| hooks.folders().iter().any(|f| dir.starts_with(f));
                    done(commands::run_trusting(&args, &allowed, &trusted))
                });
            }
            "fetch" => {
                if !self.plan.allows("network") {
                    return done(Err(format!("{name} wasn't allowed to connect to the internet")));
                }
                let (http, policy, revoked, revoked_msg) = (
                    self.http.clone(),
                    self.policy(),
                    self.revoked.clone(),
                    self.revoked_error(),
                );
                self.runtime.spawn(async move {
                    if revoked.load(Ordering::Acquire) {
                        return done(Err(revoked_msg));
                    }
                    done(fetch(&http, &policy, &args).await)
                });
            }
            "folders" => {
                if !self.plan.allows("sessions.read") {
                    return done(Err(format!("{name} wasn't allowed to see your chats")));
                }
                let (hooks, revoked, revoked_msg) = (
                    self.hooks.clone(),
                    self.revoked.clone(),
                    self.revoked_error(),
                );
                self.runtime.spawn_blocking(move || {
                    if revoked.load(Ordering::Acquire) {
                        return done(Err(revoked_msg));
                    }
                    done(Ok(json!(hooks.folders())))
                });
            }
            "notify" => {
                if !self.plan.allows("notifications") {
                    return done(Err(format!("{name} wasn't allowed to send you notifications")));
                }
                let title = args["title"].as_str().unwrap_or_default().trim().to_owned();
                if title.is_empty() {
                    return done(Err("A notification needs a title".into()));
                }
                let (hooks, plugin, revoked, revoked_msg) = (
                    self.hooks.clone(),
                    self.plan.plugin.clone(),
                    self.revoked.clone(),
                    self.revoked_error(),
                );
                let title = format!("{name}: {title}");
                self.runtime.spawn_blocking(move || {
                    if revoked.load(Ordering::Acquire) {
                        return done(Err(revoked_msg));
                    }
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
        if self.revoked.load(Ordering::Acquire) {
            return Err(self.revoked_error());
        }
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
        if self.revoked.load(Ordering::Acquire) {
            return;
        }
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
