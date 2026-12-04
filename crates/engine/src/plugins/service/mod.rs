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
use vm::{Done, MemoryPool, Ops, Spec, Vm};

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

    fn narrows_permissions(&self, previous: &Plan) -> bool {
        let missing_allowed = previous.allowed.iter().any(|p| !self.allowed.contains(p));
        let missing_command = previous.allows("commands")
            && previous.commands.iter().any(|c| !self.commands.contains(c));
        let narrowed_hosts = previous.allows("network")
            && if previous.hosts.is_empty() {
                !self.hosts.is_empty()
            } else {
                self.hosts.is_empty()
                    || previous
                        .hosts
                        .iter()
                        .any(|h| !self.hosts.iter().any(|n| n.trim().eq_ignore_ascii_case(h.trim())))
            };
        missing_allowed || missing_command || narrowed_hosts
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
    state_changed: tokio::sync::Notify,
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
            state_changed: tokio::sync::Notify::new(),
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

struct Draining {
    plan: Plan,
    vm: Vm,
    auth: Arc<AtomicBool>,
    compatible: bool,
}

#[derive(Default)]
struct SlotState {
    epoch: u64,
    plan: Option<Plan>,
    running: Option<Running>,
    starting: Option<(u64, Vm, Arc<AtomicBool>)>,
    draining: Vec<Draining>,
    described: Option<(String, Described)>,
    failed: Option<(String, String)>,
    deferred_load: Option<(u64, Plan, u64)>,
    swapping_epoch: Option<u64>,
    timers: Vec<Timer>,
    retired: bool,
    supervisor: Option<tokio::task::JoinHandle<()>>,
    starts: u32,
}

struct StartingVm {
    slot: Arc<Slot>,
    vm: Option<(Vm, Arc<AtomicBool>)>,
}

impl StartingVm {
    fn new(slot: Arc<Slot>, vm: Vm, auth: Arc<AtomicBool>) -> Self {
        Self {
            slot,
            vm: Some((vm, auth)),
        }
    }

    fn disarm(&mut self) -> (Vm, Arc<AtomicBool>) {
        self.vm.take().expect("starting vm already disarmed")
    }

    fn stop_now(&mut self) {
        if let Some((vm, auth)) = self.vm.take() {
            auth.store(false, Ordering::SeqCst);
            vm.stop();
        }
    }
}

impl Drop for StartingVm {
    fn drop(&mut self) {
        if let Some((vm, auth)) = self.vm.take() {
            auth.store(false, Ordering::SeqCst);
            vm.stop();
            let mut st = lock(&self.slot.state);
            if st.starting.as_ref().is_some_and(|(_, s, _)| s.same(&vm)) {
                st.starting = None;
            }
        }
    }
}

enum EnsureError {
    Refusal(Refusal),
    BudgetFull(u64),
    Timeout,
}

#[derive(Clone)]
struct Running {
    plan: Plan,
    vm: Vm,
    auth: Arc<AtomicBool>,
    described: Described,
}

impl Running {
    fn revoke(&self) {
        self.auth.store(false, Ordering::SeqCst);
    }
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

    fn try_slot(&self, plugin: &str) -> Option<Arc<Slot>> {
        let mut slots = lock(&self.inner.slots);
        if self.inner.closed.load(Ordering::SeqCst) {
            return None;
        }
        Some(
            slots
                .entry(plugin.to_owned())
                .or_insert_with(|| Arc::new(Slot::new(plugin)))
                .clone(),
        )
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
        {
            let mut st = lock(&slot.state);
            st.plan = Some(plan.clone());
        }
        slots.insert(plan.plugin.clone(), slot.clone());
        Ok(slot)
    }

    #[cfg(test)]
    fn slot(&self, plugin: &str) -> Arc<Slot> {
        self.try_slot(plugin).expect("services closed")
    }

    fn current(&self, slot: &Arc<Slot>) -> bool {
        lock(&self.inner.slots)
            .get(&slot.plugin)
            .is_some_and(|s| Arc::ptr_eq(s, slot))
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

    pub fn sync(&self, plans: Vec<Plan>) {
        let gone: Vec<Arc<Slot>> = {
            let mut slots = lock(&self.inner.slots);
            if self.inner.closed.load(Ordering::SeqCst) {
                return;
            }
            self.inner.synced.store(true, Ordering::SeqCst);
            let wanted: Vec<&str> = plans.iter().map(|p| p.plugin.as_str()).collect();
            let gone: Vec<String> = slots
                .keys()
                .filter(|id| !wanted.contains(&id.as_str()))
                .cloned()
                .collect();
            let gone: Vec<Arc<Slot>> = gone.iter().filter_map(|id| slots.remove(id)).collect();
            for slot in &gone {
                lock(&slot.state).retired = true;
            }
            gone
        };
        for slot in gone {
            retire(&slot, "it's off, removed or no longer allowed here");
        }
        for plan in plans {
            let Some(slot) = self.try_slot(&plan.plugin) else {
                return;
            };
            let (load, stop_vms) = {
                let mut st = lock(&slot.state);
                if st.retired {
                    continue;
                }
                if st.plan.as_ref() == Some(&plan) {
                    let needs_discover = st.running.is_none()
                        && st.starting.is_none()
                        && st.deferred_load.is_none()
                        && st.described.is_none()
                        && st.failed.is_none();
                    (needs_discover.then_some(st.epoch), Vec::new())
                } else {
                    st.epoch += 1;
                    let epoch = st.epoch;
                    if st.failed.as_ref().is_some_and(|(hash, _)| *hash != plan.hash) {
                        st.failed = None;
                    }
                    st.deferred_load = None;
                    st.swapping_epoch = None;
                    st.draining.retain(|d| !d.vm.status().ended());
                    let mut stop_vms: Vec<(Vm, Option<Arc<AtomicBool>>, Option<&'static str>)> = Vec::new();
                    if let Some((_, starting, auth)) = st.starting.take() {
                        stop_vms.push((starting, Some(auth), None));
                    }
                    if let Some(old) = st
                        .running
                        .take_if(|running| plan.narrows_permissions(&running.plan))
                    {
                        stop_vms.push((old.vm, Some(old.auth), Some("stopped: permissions narrowed")));
                    }
                    for draining in &mut st.draining {
                        if plan.narrows_permissions(&draining.plan) {
                            draining.compatible = false;
                            stop_vms.push((draining.vm.clone(), Some(draining.auth.clone()), None));
                        }
                    }
                    st.plan = Some(plan.clone());
                    let should_load = match &st.running {
                        Some(running) => running.plan != plan,
                        None => st.described.as_ref().is_none_or(|(hash, _)| *hash != plan.hash),
                    };
                    slot.state_changed.notify_waiters();
                    (should_load.then_some(epoch), stop_vms)
                }
            };
            for (vm, auth, note) in stop_vms {
                if let Some(auth) = auth {
                    auth.store(false, Ordering::SeqCst);
                }
                vm.stop();
                if let Some(note) = note {
                    slot.note(note.into());
                }
            }
            self.supervise(&slot);
            if let Some(epoch) = load {
                self.load_beside(slot, plan, epoch);
            }
        }
    }

    fn load_beside(&self, slot: Arc<Slot>, plan: Plan, epoch: u64) {
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let this = self.clone();
        runtime.spawn(async move {
            let swap = {
                let mut st = lock(&slot.state);
                if st.retired || st.epoch != epoch || st.plan.as_ref() != Some(&plan) {
                    return;
                }
                let swap = st.running.is_some();
                if swap {
                    st.swapping_epoch = Some(epoch);
                }
                swap
            };
            let loaded = this
                .ensure_inner(&slot, &plan, Some(epoch), false, None, None)
                .await;
            let defer = {
                let mut st = lock(&slot.state);
                if st.swapping_epoch == Some(epoch) {
                    st.swapping_epoch = None;
                }
                match loaded {
                    Ok(running) => {
                        if !swap
                            && running.described.timers.is_empty()
                            && !running.vm.status().busy()
                            && st.running.as_ref().is_some_and(|r| r.vm.same(&running.vm))
                            && let Some(old) = st.running.take()
                        {
                            st.draining.retain(|d| !d.vm.status().ended());
                            st.draining.push(Draining {
                                plan: old.plan,
                                vm: old.vm.clone(),
                                auth: old.auth,
                                compatible: false,
                            });
                            old.vm.stop();
                        }
                        false
                    }
                    Err(EnsureError::BudgetFull(gen_before)) => {
                        let fits = this.inner.config.max_total_memory == 0
                            || this.inner.config.limits.memory <= this.inner.config.max_total_memory;
                        if fits
                            && !st.retired
                            && !this.inner.closed.load(Ordering::SeqCst)
                            && st.epoch == epoch
                            && st.plan.as_ref() == Some(&plan)
                            && st.running.as_ref().is_none_or(|r| r.plan != plan)
                        {
                            st.deferred_load = Some((epoch, plan, gen_before));
                            true
                        } else {
                            false
                        }
                    }
                    Err(EnsureError::Refusal(_)) | Err(EnsureError::Timeout) => false,
                }
            };
            if defer {
                this.supervise(&slot);
            }
        });
    }

    async fn ensure_inner(
        &self,
        slot: &Arc<Slot>,
        plan: &Plan,
        expected_epoch: Option<u64>,
        serve_old: bool,
        wait_for: Option<Arc<vm::Status>>,
        call_deadline: Option<Instant>,
    ) -> Result<Running, EnsureError> {
        let usable = |st: &SlotState, swapping_ok: bool| -> Option<Running> {
            st.running
                .as_ref()
                .filter(|r| {
                    !r.vm.status().ended()
                        && (r.plan == *plan
                            || (swapping_ok
                                && st.plan.as_ref() == Some(plan)
                                && st.swapping_epoch == Some(st.epoch)
                                && !plan.narrows_permissions(&r.plan)))
                })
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
                return Err(EnsureError::Refusal(off()));
            }
            if expected_epoch.is_some_and(|e| st.epoch != e) {
                return Err(EnsureError::Refusal(superseded()));
            }
            if let Some(running) = usable(&st, serve_old) {
                return Ok(running);
            }
            if st.plan.as_ref() != Some(plan) {
                return Err(EnsureError::Refusal(superseded()));
            }
            if let Some((_, why)) = st.failed.as_ref().filter(|(hash, _)| *hash == plan.hash) {
                return Err(EnsureError::Refusal(not_loaded(why)));
            }
        }
        let _one = match call_deadline {
            Some(deadline) => {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    return Err(EnsureError::Timeout);
                }
                tokio::time::timeout(remaining, slot.start.lock())
                    .await
                    .map_err(|_| EnsureError::Timeout)?
            }
            None => slot.start.lock().await,
        };
        let (start_epoch, narrowed_old) = {
            let mut st = lock(&slot.state);
            if st.retired || self.inner.closed.load(Ordering::SeqCst) {
                return Err(EnsureError::Refusal(off()));
            }
            if expected_epoch.is_some_and(|e| st.epoch != e) {
                return Err(EnsureError::Refusal(superseded()));
            }
            if let Some(running) = usable(&st, false) {
                return Ok(running);
            }
            if st.plan.as_ref() != Some(plan) {
                return Err(EnsureError::Refusal(superseded()));
            }
            if let Some((_, why)) = st.failed.as_ref().filter(|(hash, _)| *hash == plan.hash) {
                return Err(EnsureError::Refusal(not_loaded(why)));
            }
            let narrowed = st.running.take_if(|r| plan.narrows_permissions(&r.plan));
            if narrowed.is_some() {
                st.swapping_epoch = None;
            }
            (st.epoch, narrowed)
        };
        if let Some(old) = narrowed_old {
            old.revoke();
            old.vm.stop();
            slot.note("stopped: permissions narrowed".into());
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
        let auth = Arc::new(AtomicBool::new(true));
        let ops = Arc::new(PluginOps {
            plan: plan.clone(),
            auth: auth.clone(),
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
        let mut tearing_down = wait_for;
        let mut waited_for_teardown = false;
        let permit = loop {
            {
                let st = lock(&slot.state);
                if st.retired || self.inner.closed.load(Ordering::SeqCst) {
                    return Err(EnsureError::Refusal(off()));
                }
                if st.epoch != start_epoch || st.plan.as_ref() != Some(plan) {
                    return Err(EnsureError::Refusal(superseded()));
                }
            }
            let gen_before = self.inner.memory.generation();
            if let Some(permit) = self.inner.memory.try_acquire(
                spec.limits.memory,
                self.inner.config.max_total_memory,
            ) {
                break permit;
            }
            if tearing_down.is_none() {
                let (outgoing, existing_draining) = {
                    let mut st = lock(&slot.state);
                    if st.retired || self.inner.closed.load(Ordering::SeqCst) {
                        return Err(EnsureError::Refusal(off()));
                    }
                    if st.epoch != start_epoch || st.plan.as_ref() != Some(plan) {
                        return Err(EnsureError::Refusal(superseded()));
                    }
                    st.draining.retain(|d| !d.vm.status().ended());
                    let outgoing = st.running.take_if(|r| r.plan != *plan);
                    if let Some(old) = &outgoing {
                        st.swapping_epoch = None;
                        st.draining.push(Draining {
                            plan: old.plan.clone(),
                            vm: old.vm.clone(),
                            auth: old.auth.clone(),
                            compatible: !plan.narrows_permissions(&old.plan),
                        });
                    }
                    let existing_draining = if outgoing.is_none() && call_deadline.is_some() {
                        st.draining
                            .iter()
                            .find(|d| d.compatible)
                            .map(|d| d.vm.status_handle())
                    } else {
                        None
                    };
                    (outgoing, existing_draining)
                };
                if let Some(old) = outgoing {
                    if plan.narrows_permissions(&old.plan) {
                        old.revoke();
                        old.vm.stop();
                    } else {
                        old.vm.drain();
                    }
                    if call_deadline.is_some() {
                        tearing_down = Some(old.vm.status_handle());
                        waited_for_teardown = false;
                        continue;
                    }
                    let why = format!(
                        "engine plugin memory budget ({} MiB) is full while other services are running or draining",
                        self.inner.config.max_total_memory >> 20
                    );
                    slot.note(format!("not loaded: {why}"));
                    return Err(EnsureError::BudgetFull(gen_before));
                }
                if let Some(draining) = existing_draining {
                    tearing_down = Some(draining);
                    waited_for_teardown = false;
                }
            }
            let (Some(tearing_down_status), Some(wait_deadline)) = (tearing_down.as_ref(), call_deadline) else {
                let why = format!(
                    "engine plugin memory budget ({} MiB) is full while other services are running or draining",
                    self.inner.config.max_total_memory >> 20
                );
                slot.note(format!("not loaded: {why}"));
                return Err(EnsureError::BudgetFull(gen_before));
            };
            let state_changed = slot.state_changed.notified();
            tokio::pin!(state_changed);
            state_changed.as_mut().enable();
            let freed = self.inner.memory.freed();
            tokio::pin!(freed);
            freed.as_mut().enable();
            {
                let st = lock(&slot.state);
                if st.retired || self.inner.closed.load(Ordering::SeqCst) {
                    return Err(EnsureError::Refusal(off()));
                }
                if st.epoch != start_epoch || st.plan.as_ref() != Some(plan) {
                    return Err(EnsureError::Refusal(superseded()));
                }
            }
            if self.inner.memory.generation() != gen_before {
                continue;
            }
            if tearing_down_status.ended() {
                if waited_for_teardown {
                    let why = format!(
                        "engine plugin memory budget ({} MiB) is full while other services are running or draining",
                        self.inner.config.max_total_memory >> 20
                    );
                    slot.note(format!("not loaded: {why}"));
                    return Err(EnsureError::BudgetFull(self.inner.memory.generation()));
                }
                waited_for_teardown = true;
                continue;
            }
            let remaining = wait_deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(EnsureError::Timeout);
            }
            tokio::select! {
                () = &mut freed => {}
                () = &mut state_changed => {}
                () = tearing_down_status.wait_ended() => {
                    waited_for_teardown = true;
                }
                () = tokio::time::sleep(remaining) => {
                    return Err(EnsureError::Timeout);
                }
            }
        };
        let (gate_tx, gate_rx) = std::sync::mpsc::channel();
        let (vm, loaded) = Vm::start_gated(spec, ops, Some(permit), Some(gate_rx));
        let mut starting = StartingVm::new(slot.clone(), vm.clone(), auth.clone());
        let abort = {
            let mut st = lock(&slot.state);
            if st.retired || self.inner.closed.load(Ordering::SeqCst) {
                Some(EnsureError::Refusal(off()))
            } else if st.epoch != start_epoch || st.plan.as_ref() != Some(plan) {
                Some(EnsureError::Refusal(superseded()))
            } else {
                st.starting = Some((start_epoch, vm.clone(), auth));
                None
            }
        };
        if let Some(err) = abort {
            let _ = gate_tx.send(false);
            drop(starting);
            return Err(err);
        }
        let _ = gate_tx.send(true);
        let (load_wait, caller_bounded) = match call_deadline {
            Some(deadline) => {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    drop(starting);
                    return Err(EnsureError::Timeout);
                }
                if remaining < self.inner.config.load_timeout {
                    (remaining, true)
                } else {
                    (self.inner.config.load_timeout, false)
                }
            }
            None => (self.inner.config.load_timeout, false),
        };
        let outcome = match tokio::time::timeout(load_wait, loaded).await {
            Ok(Ok(Ok(described))) => Ok(described),
            Ok(Ok(Err(why))) => Err(Some(why)),
            Ok(Err(_)) => Err(Some("it crashed while loading".to_owned())),
            Err(_) if caller_bounded => {
                drop(starting);
                return Err(EnsureError::Timeout);
            }
            Err(_) => Err(None),
        };
        let described = match outcome {
            Ok(described) => described,
            Err(why) => {
                starting.stop_now();
                let mut st = lock(&slot.state);
                if st.starting.as_ref().is_some_and(|(_, s, _)| s.same(&vm)) {
                    st.starting = None;
                }
                if st.retired || self.inner.closed.load(Ordering::SeqCst) {
                    return Err(EnsureError::Refusal(off()));
                }
                if st.epoch != start_epoch || st.plan.as_ref() != Some(plan) {
                    return Err(EnsureError::Refusal(superseded()));
                }
                if let Some(old) = st.running.take_if(|r| r.plan != *plan) {
                    let narrowed = plan.narrows_permissions(&old.plan);
                    st.draining.retain(|d| !d.vm.status().ended());
                    st.draining.push(Draining {
                        plan: old.plan.clone(),
                        vm: old.vm.clone(),
                        auth: old.auth.clone(),
                        compatible: false,
                    });
                    if narrowed {
                        old.revoke();
                        old.vm.stop();
                    } else {
                        old.vm.drain();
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
            if st.starting.as_ref().is_some_and(|(_, s, _)| s.same(&vm)) {
                st.starting = None;
            }
            if st.retired || self.inner.closed.load(Ordering::SeqCst) {
                Err(EnsureError::Refusal(off()))
            } else if st.epoch != start_epoch || st.plan.as_ref() != Some(plan) {
                Err(EnsureError::Refusal(superseded()))
            } else {
                let (vm, auth) = starting.disarm();
                let running = Running {
                    plan: plan.clone(),
                    vm,
                    auth,
                    described: described.clone(),
                };
                st.starts += 1;
                st.failed = None;
                st.deferred_load = None;
                st.swapping_epoch = None;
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
                let old = st.running.replace(running.clone());
                st.draining.retain(|d| !d.vm.status().ended());
                if let Some(prev) = &old {
                    st.draining.push(Draining {
                        plan: prev.plan.clone(),
                        vm: prev.vm.clone(),
                        auth: prev.auth.clone(),
                        compatible: !plan.narrows_permissions(&prev.plan),
                    });
                }
                Ok((running, old))
            }
        };
        let (running, old) = match published {
            Ok(pair) => pair,
            Err(err) => {
                drop(starting);
                return Err(err);
            }
        };
        slot.note(format!("started ({} {})", plan.name, plan.version));
        if !lock(&slot.state).retired {
            hooks.listeners(&plan.plugin, &described.listeners);
        }
        if let Some(old) = old {
            if plan.narrows_permissions(&old.plan) {
                old.revoke();
                old.vm.stop();
            } else {
                old.vm.drain();
            }
        }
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
        self.call_slot(slot, plan, None, kind, name, args, call, timeout).await
    }

    #[allow(clippy::too_many_arguments)]
    async fn call_slot(
        &self,
        slot: Arc<Slot>,
        plan: &Plan,
        expected_epoch: Option<u64>,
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
            if expected_epoch.is_some_and(|e| st.epoch != e) || st.plan.as_ref() != Some(plan) {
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
        let mut retry_after: Option<Arc<vm::Status>> = None;
        for attempt in 0..2 {
            let running = match self
                .ensure_inner(&slot, plan, expected_epoch, true, retry_after.take(), Some(deadline))
                .await
            {
                Ok(running) => running,
                Err(EnsureError::Refusal(refusal)) => return Err(refusal),
                Err(EnsureError::BudgetFull(_)) => return Err(self.budget_refusal(plan)),
                Err(EnsureError::Timeout) => return Err(timeout_refusal()),
            };
            let safe = match kind {
                Kind::Method => *running.described.methods.get(name).ok_or_else(unknown)?,
                Kind::Tool if !running.described.tools.iter().any(|t| t == name) => return Err(unknown()),
                Kind::Event if !running.described.listeners.iter().any(|l| l.0 == name) => return Err(unknown()),
                Kind::Tool | Kind::Timer | Kind::Event => false,
            };
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(timeout_refusal());
            }
            let reply = running.vm.call(kind, name, args.clone(), call.clone());
            match tokio::time::timeout(remaining, reply).await {
                Ok(Ok(Ok(value))) => return Ok(value),
                Ok(Ok(Err(Failure::Error(why)))) => return Err(Refusal::new(reason::FAILED, why)),
                Ok(Ok(Err(Failure::Unknown))) => return Err(unknown()),
                Ok(Err(_)) => {
                    let still_current = {
                        let mut st = lock(&slot.state);
                        if let Some(dead) = st.running.take_if(|r| r.vm.same(&running.vm)) {
                            st.draining.retain(|d| !d.vm.status().ended());
                            st.draining.push(Draining {
                                plan: dead.plan,
                                vm: dead.vm.clone(),
                                auth: dead.auth,
                                compatible: false,
                            });
                            dead.vm.stop();
                        }
                        !st.retired
                            && !self.inner.closed.load(Ordering::SeqCst)
                            && expected_epoch.is_none_or(|e| st.epoch == e)
                            && st.plan.as_ref() == Some(plan)
                    };
                    if safe && still_current && attempt == 0 {
                        slot.note(format!("stopped during {name}; running it again (it's safe)"));
                        retry_after = Some(running.vm.status_handle());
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
        match self.ensure_inner(&slot, plan, None, true, None, None).await {
            Ok(running) => Ok(running.described.tools),
            Err(EnsureError::Refusal(refusal)) => Err(refusal),
            Err(EnsureError::BudgetFull(_)) => Err(self.budget_refusal(plan)),
            Err(EnsureError::Timeout) => Err(Refusal::new(reason::TIMEOUT, "Timed out loading service tools")),
        }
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
                lock(&slot.state).retired = true;
            }
            drained
        };
        for slot in slots {
            retire(&slot, "Zeron is stopping");
        }
    }
}

fn retire(slot: &Arc<Slot>, why: &str) {
    let (starting, running, draining, task) = {
        let mut st = lock(&slot.state);
        st.epoch += 1;
        st.retired = true;
        st.deferred_load = None;
        st.swapping_epoch = None;
        let starting = st.starting.take().map(|(_, vm, auth)| (vm, auth));
        let running = st.running.take();
        let draining = std::mem::take(&mut st.draining);
        let task = st.supervisor.take();
        slot.state_changed.notify_waiters();
        (starting, running, draining, task)
    };
    if let Some((vm, auth)) = starting {
        auth.store(false, Ordering::SeqCst);
        vm.stop();
    }
    if let Some(running) = running {
        running.revoke();
        running.vm.stop();
        slot.note(format!("stopped: {why}"));
    }
    for old in draining {
        old.auth.store(false, Ordering::SeqCst);
        old.vm.stop();
    }
    if let Some(task) = task {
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
        let (fire, plan, epoch, next, retry_load, wait_for_memory) = {
            let mut st = lock(&slot.state);
            if st.retired {
                return;
            }
            st.draining.retain(|d| !d.vm.status().ended());
            let mut look_at = None;
            if let Some(running) = &st.running {
                let status = running.vm.status();
                if status.ended() {
                    st.running = None;
                } else if status.busy() {
                    look_at = Some(now + config.tick);
                } else {
                    let idle_for = status.idle_for();
                    if idle_for >= config.idle {
                        if let Some(old) = st.running.take() {
                            st.draining.push(Draining {
                                plan: old.plan,
                                vm: old.vm.clone(),
                                auth: old.auth,
                                compatible: false,
                            });
                            old.vm.stop();
                            slot.note("stopped (idle)".into());
                        }
                    } else {
                        look_at = Some(now + (config.idle - idle_for));
                    }
                }
            }
            let mut retry_load = None;
            let mut wait_for_memory = None;
            if let Some((deferred_epoch, deferred_plan, seen_gen)) = st.deferred_load.clone() {
                if st.epoch != deferred_epoch
                    || st.plan.as_ref() != Some(&deferred_plan)
                    || st.running.as_ref().is_some_and(|r| r.plan == deferred_plan)
                {
                    st.deferred_load = None;
                } else if services.inner.memory.generation() != seen_gen {
                    st.deferred_load = None;
                    retry_load = Some((deferred_plan, deferred_epoch));
                } else {
                    wait_for_memory = Some(seen_gen);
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
            (fire, st.plan.clone(), st.epoch, next, retry_load, wait_for_memory)
        };
        if let Some((retry_plan, retry_epoch)) = retry_load {
            services.load_beside(slot.clone(), retry_plan, retry_epoch);
        }
        if let Some(plan) = plan {
            for key in fire {
                let (services, plan, slot) = (services.clone(), plan.clone(), slot.clone());
                tokio::spawn(async move {
                    let call = json!({ "kind": "timer", "from": services.hooks().map(|h| h.device()) });
                    if let Err(refusal) = services
                        .call_slot(
                            slot.clone(),
                            &plan,
                            Some(epoch),
                            Kind::Timer,
                            &key,
                            Json::Null,
                            call,
                            MAX_TIMEOUT,
                        )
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
    auth: Arc<AtomicBool>,
    hooks: Arc<dyn Hooks>,
    http: reqwest::Client,
    runtime: tokio::runtime::Handle,
    slot: Weak<Slot>,
}

impl Ops for PluginOps {
    fn start(&self, kind: &str, args: Json, done: Done) {
        let name = &self.plan.name;
        if !self.auth.load(Ordering::Acquire) {
            return done(Err(format!("{name}'s permissions changed while stopping")));
        }
        match kind {
            "run" => {
                if !self.plan.allows("commands") {
                    return done(Err(format!("{name} wasn't allowed to run programs on this device")));
                }
                let (allowed, hooks, auth, name) = (
                    self.plan.commands.clone(),
                    self.hooks.clone(),
                    self.auth.clone(),
                    self.plan.name.clone(),
                );
                self.runtime.spawn_blocking(move || {
                    if !auth.load(Ordering::Acquire) {
                        return done(Err(format!("{name}'s permissions changed while stopping")));
                    }
                    let trusted = |dir: &Path| hooks.folders().iter().any(|f| dir.starts_with(f));
                    done(commands::run_trusting(&args, &allowed, &trusted))
                });
            }
            "fetch" => {
                if !self.plan.allows("network") {
                    return done(Err(format!("{name} wasn't allowed to connect to the internet")));
                }
                let (http, policy, auth, name) = (
                    self.http.clone(),
                    self.policy(),
                    self.auth.clone(),
                    self.plan.name.clone(),
                );
                self.runtime.spawn(async move {
                    if !auth.load(Ordering::Acquire) {
                        return done(Err(format!("{name}'s permissions changed while stopping")));
                    }
                    done(fetch(&http, &policy, &args).await)
                });
            }
            "folders" => {
                if !self.plan.allows("sessions.read") {
                    return done(Err(format!("{name} wasn't allowed to see your chats")));
                }
                let (hooks, auth, name) = (self.hooks.clone(), self.auth.clone(), self.plan.name.clone());
                self.runtime.spawn_blocking(move || {
                    if !auth.load(Ordering::Acquire) {
                        return done(Err(format!("{name}'s permissions changed while stopping")));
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
                let (hooks, plugin, auth, name) = (
                    self.hooks.clone(),
                    self.plan.plugin.clone(),
                    self.auth.clone(),
                    self.plan.name.clone(),
                );
                let title = format!("{name}: {title}");
                self.runtime.spawn_blocking(move || {
                    if !auth.load(Ordering::Acquire) {
                        return done(Err(format!("{name}'s permissions changed while stopping")));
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
        if !self.auth.load(Ordering::Acquire) {
            return Err(format!("{}'s permissions changed while stopping", self.plan.name));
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
            let auth = self.auth.clone();
            handles.push(crate::fs_watch::FsWatchHub::global().watch(
                &folder,
                notify::RecursiveMode::Recursive,
                move |event: &notify::Event| {
                    if !auth.load(Ordering::Acquire) || !crate::plugins::is_change(event) {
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
        if !self.auth.load(Ordering::Acquire) {
            return Err(format!("{}'s permissions changed while stopping", self.plan.name));
        }
        Ok(Box::new(handles))
    }

    fn emit(&self, event: &str, data: Json) {
        if !self.auth.load(Ordering::Acquire) {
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
