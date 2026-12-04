use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BinaryHeap, HashMap};
use std::panic::AssertUnwindSafe;
use std::path::{Component, Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use mlua::chunk::ChunkMode;
use mlua::{Function, Lua, LuaOptions, StdLib, Table, Value, VmState};
use serde_json::Value as Json;
use tokio::sync::oneshot;

const PRELUDE: &str = include_str!("prelude.luau");
const MAX_SCRIPT_BYTES: usize = 1 << 20;
pub const MAX_STORE_BYTES: usize = 1 << 20;
const MAX_DEPTH: usize = 64;
const OUT_OF_MEMORY: &str = "not enough memory";
const IDLE_GC_THRESHOLD: usize = 32 << 20;
const IDLE_GC_GROWTH: usize = 16 << 20;
const STOPPING_BUDGET: Duration = Duration::from_secs(2);

#[cfg(target_pointer_width = "64")]
const DEFAULT_MEMORY: usize = 256 << 20;
#[cfg(not(target_pointer_width = "64"))]
const DEFAULT_MEMORY: usize = 128 << 20;

#[derive(Debug, Clone)]
pub struct Limits {
    pub memory: usize,
    pub slice: Duration,
    pub drain: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            memory: DEFAULT_MEMORY,
            slice: Duration::from_secs(30),
            drain: Duration::from_secs(60),
        }
    }
}

pub struct Spec {
    pub plugin: String,
    pub dir: PathBuf,
    pub entry: String,
    pub device: Json,
    pub store: Option<PathBuf>,
    pub limits: Limits,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Method,
    Tool,
    Timer,
    Event,
}

impl Kind {
    fn as_str(self) -> &'static str {
        match self {
            Kind::Method => "method",
            Kind::Tool => "tool",
            Kind::Timer => "timer",
            Kind::Event => "event",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Failure {
    Error(String),
    Unknown,
}

pub type Reply = Result<Json, Failure>;

pub type Done = Box<dyn FnOnce(Result<Json, String>) + Send>;

pub trait Ops: Send + Sync + 'static {
    fn start(&self, kind: &str, args: Json, done: Done);
    fn emit(&self, event: &str, data: Json);
    fn log(&self, line: &str);
    fn watch(&self, folders: Vec<PathBuf>, heard: Heard) -> Result<Box<dyn Send>, String> {
        let _ = (folders, heard);
        Err("zeron.watch isn't something this service can do".into())
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Seen {
    Path(usize, String),
    All(usize),
}

pub type Heard = Box<dyn Fn(Seen) + Send + Sync>;

struct Watching {
    _handle: Box<dyn Send>,
    quiet: Duration,
    pending: BTreeMap<usize, Option<std::collections::BTreeSet<String>>>,
    due: Option<Instant>,
}

const MAX_WATCH_PATHS: usize = 256;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Described {
    pub methods: BTreeMap<String, bool>,
    pub tools: Vec<String>,
    pub timers: Vec<(String, f64)>,
    pub listeners: Vec<(String, String, Json)>,
}

#[derive(Debug)]
pub struct Status {
    in_flight: AtomicUsize,
    pending: AtomicUsize,
    used_memory: AtomicUsize,
    #[cfg(test)]
    peak_used_memory: AtomicUsize,
    #[cfg(test)]
    idle_gc_runs: AtomicUsize,
    last: Mutex<Instant>,
    stopped: AtomicBool,
    force_stop: AtomicBool,
    ended: AtomicBool,
    ended_notify: tokio::sync::Notify,
}

impl Status {
    fn new() -> Self {
        Self {
            in_flight: AtomicUsize::new(0),
            pending: AtomicUsize::new(0),
            used_memory: AtomicUsize::new(0),
            #[cfg(test)]
            peak_used_memory: AtomicUsize::new(0),
            #[cfg(test)]
            idle_gc_runs: AtomicUsize::new(0),
            last: Mutex::new(Instant::now()),
            stopped: AtomicBool::new(false),
            force_stop: AtomicBool::new(false),
            ended: AtomicBool::new(false),
            ended_notify: tokio::sync::Notify::new(),
        }
    }

    fn touch(&self) {
        *self.last.lock().unwrap_or_else(|e| e.into_inner()) = Instant::now();
    }

    pub fn busy(&self) -> bool {
        !self.ended.load(Ordering::SeqCst)
            && (self.in_flight.load(Ordering::SeqCst) > 0 || self.pending.load(Ordering::SeqCst) > 0)
    }

    pub fn used_memory(&self) -> usize {
        self.used_memory.load(Ordering::Acquire)
    }

    #[cfg(test)]
    pub(crate) fn peak_used_memory(&self) -> usize {
        self.peak_used_memory.load(Ordering::Acquire)
    }

    #[cfg(test)]
    pub(crate) fn idle_gc_runs(&self) -> usize {
        self.idle_gc_runs.load(Ordering::Acquire)
    }

    pub fn idle_for(&self) -> Duration {
        self.last.lock().unwrap_or_else(|e| e.into_inner()).elapsed()
    }

    pub fn ended(&self) -> bool {
        self.ended.load(Ordering::SeqCst)
    }

    pub async fn wait_ended(&self) {
        loop {
            let notified = self.ended_notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if self.ended.load(Ordering::SeqCst) {
                return;
            }
            notified.await;
        }
    }
}

pub(crate) struct MemoryPool {
    used: AtomicUsize,
    generation: AtomicU64,
    freed: tokio::sync::Notify,
}

impl MemoryPool {
    pub(crate) fn new() -> Arc<Self> {
        Arc::new(Self {
            used: AtomicUsize::new(0),
            generation: AtomicU64::new(0),
            freed: tokio::sync::Notify::new(),
        })
    }

    #[cfg(test)]
    pub(crate) fn used(&self) -> usize {
        self.used.load(Ordering::SeqCst)
    }

    pub(crate) fn generation(&self) -> u64 {
        self.generation.load(Ordering::SeqCst)
    }

    pub(crate) fn freed(&self) -> tokio::sync::futures::Notified<'_> {
        self.freed.notified()
    }

    pub(crate) fn try_acquire(self: &Arc<Self>, bytes: usize, max_total: usize) -> Option<MemoryPermit> {
        if max_total == 0 || bytes == 0 {
            return Some(MemoryPermit {
                pool: self.clone(),
                bytes: 0,
            });
        }
        let mut cur = self.used.load(Ordering::SeqCst);
        loop {
            let next = cur.checked_add(bytes)?;
            if next > max_total {
                return None;
            }
            match self.used.compare_exchange_weak(cur, next, Ordering::SeqCst, Ordering::SeqCst) {
                Ok(_) => {
                    return Some(MemoryPermit {
                        pool: self.clone(),
                        bytes,
                    });
                }
                Err(actual) => cur = actual,
            }
        }
    }
}

pub(crate) struct MemoryPermit {
    pool: Arc<MemoryPool>,
    bytes: usize,
}

impl Drop for MemoryPermit {
    fn drop(&mut self) {
        if self.bytes > 0 {
            self.pool.used.fetch_sub(self.bytes, Ordering::SeqCst);
            self.pool.generation.fetch_add(1, Ordering::SeqCst);
            self.pool.freed.notify_waiters();
        }
    }
}

struct InFlightGuard(Arc<Status>);

impl InFlightGuard {
    fn new(status: Arc<Status>) -> Self {
        status.in_flight.fetch_add(1, Ordering::SeqCst);
        Self(status)
    }
}

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        self.0.in_flight.fetch_sub(1, Ordering::SeqCst);
    }
}

struct PendingOpGuard(Arc<Status>);

impl PendingOpGuard {
    fn new(status: Arc<Status>) -> Self {
        status.pending.fetch_add(1, Ordering::SeqCst);
        Self(status)
    }
}

impl Drop for PendingOpGuard {
    fn drop(&mut self) {
        self.0.pending.fetch_sub(1, Ordering::SeqCst);
    }
}

struct Sleeper {
    at: Instant,
    op: u64,
    guard: PendingOpGuard,
}

impl PartialEq for Sleeper {
    fn eq(&self, other: &Self) -> bool {
        self.at == other.at && self.op == other.op
    }
}

impl Eq for Sleeper {}

impl PartialOrd for Sleeper {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Sleeper {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        other.at.cmp(&self.at).then_with(|| other.op.cmp(&self.op))
    }
}

enum ToVm {
    Call {
        guard: InFlightGuard,
        kind: Kind,
        name: String,
        args: Json,
        call: Json,
        reply: oneshot::Sender<Reply>,
    },
    Done {
        op: u64,
        result: Result<Json, String>,
        guard: PendingOpGuard,
    },
    Heard {
        watch: u64,
        seen: Seen,
    },
    Stop,
}

pub(crate) enum StartGate {
    Abort,
    Go(Option<Instant>),
}

#[derive(Clone)]
pub struct Vm {
    tx: mpsc::Sender<ToVm>,
    status: Arc<Status>,
}

impl Vm {
    pub fn start(spec: Spec, ops: Arc<dyn Ops>) -> (Vm, oneshot::Receiver<Result<Described, String>>) {
        Self::start_gated(spec, ops, None, None, None)
    }

    #[cfg(test)]
    pub(crate) fn start_with_permit(
        spec: Spec,
        ops: Arc<dyn Ops>,
        permit: Option<MemoryPermit>,
    ) -> (Vm, oneshot::Receiver<Result<Described, String>>) {
        Self::start_gated(spec, ops, permit, None, None)
    }

    pub(crate) fn start_gated(
        spec: Spec,
        ops: Arc<dyn Ops>,
        permit: Option<MemoryPermit>,
        auth: Option<Arc<AtomicBool>>,
        start_gate: Option<mpsc::Receiver<StartGate>>,
    ) -> (Vm, oneshot::Receiver<Result<Described, String>>) {
        let (tx, rx) = mpsc::channel();
        let (loaded_tx, loaded_rx) = oneshot::channel();
        let status = Arc::new(Status::new());
        let vm = Vm {
            tx: tx.clone(),
            status: status.clone(),
        };
        let name = format!("plugin-service:{}", spec.plugin);
        let exit_auth = auth.clone();
        let spawned = std::thread::Builder::new().name(name).spawn(move || {
            let plugin = spec.plugin.clone();
            let thread_status = status.clone();
            let gate_deadline = match start_gate {
                Some(gate) => match gate.recv() {
                    Ok(StartGate::Go(deadline)) => Some(deadline),
                    _ => None,
                },
                None => Some(None),
            };
            let allowed = gate_deadline.is_some_and(|deadline| {
                deadline.is_none_or(|d| Instant::now() < d)
                    && !status.stopped.load(Ordering::Acquire)
                    && exit_auth.as_ref().is_none_or(|a| a.load(Ordering::Acquire))
            });
            if allowed {
                let caller_deadline = gate_deadline.flatten();
                let run_auth = exit_auth.clone();
                let outcome = std::panic::catch_unwind(AssertUnwindSafe(move || {
                    run(spec, ops, rx, tx, thread_status, loaded_tx, run_auth, caller_deadline)
                }));
                if outcome.is_err() {
                    tracing::warn!(%plugin, "plugins: a service's VM crashed");
                }
            } else {
                let _ = loaded_tx.send(Err("the service is stopping".into()));
            }
            if let Some(auth) = exit_auth {
                auth.store(false, Ordering::SeqCst);
            }
            drop(permit);
            status.used_memory.store(0, Ordering::Release);
            status.ended.store(true, Ordering::SeqCst);
            status.ended_notify.notify_waiters();
        });
        if spawned.is_err() {
            if let Some(auth) = auth {
                auth.store(false, Ordering::SeqCst);
            }
            vm.status.ended.store(true, Ordering::SeqCst);
            vm.status.ended_notify.notify_waiters();
        }
        (vm, loaded_rx)
    }

    pub fn call(&self, kind: Kind, name: &str, args: Json, call: Json) -> oneshot::Receiver<Reply> {
        let (reply, rx) = oneshot::channel();
        if self.status.stopped.load(Ordering::Acquire) {
            return rx;
        }
        let guard = InFlightGuard::new(self.status.clone());
        self.status.touch();
        let _ = self.tx.send(ToVm::Call {
            kind,
            name: name.to_owned(),
            args,
            call,
            reply,
            guard,
        });
        rx
    }

    pub fn stop(&self) {
        self.status.force_stop.store(true, Ordering::Release);
        self.status.stopped.store(true, Ordering::Release);
        let _ = self.tx.send(ToVm::Stop);
    }

    pub(crate) fn drain(&self) {
        self.status.stopped.store(true, Ordering::Release);
        let _ = self.tx.send(ToVm::Stop);
    }

    pub fn status(&self) -> &Status {
        &self.status
    }

    pub(crate) fn status_handle(&self) -> Arc<Status> {
        self.status.clone()
    }

    pub fn same(&self, other: &Vm) -> bool {
        Arc::ptr_eq(&self.status, &other.status)
    }
}

struct PendingReply {
    guard: InFlightGuard,
    tx: oneshot::Sender<Reply>,
}

struct State {
    replies: RefCell<HashMap<u64, PendingReply>>,
    ready_replies: RefCell<Vec<(PendingReply, Reply)>>,
    next_reply: Cell<u64>,
    next_op: Cell<u64>,
    sleepers: RefCell<BinaryHeap<Sleeper>>,
    store_path: Option<PathBuf>,
    store: RefCell<Option<serde_json::Map<String, Json>>>,
    auth: Option<Arc<AtomicBool>>,
    dead: Cell<bool>,
    status: Arc<Status>,
    watches: RefCell<HashMap<u64, Watching>>,
    next_watch: Cell<u64>,
}

impl State {
    fn heard(&self, watch: u64, seen: Seen) {
        let mut watches = self.watches.borrow_mut();
        let Some(w) = watches.get_mut(&watch) else { return };
        let (place, path) = match seen {
            Seen::Path(place, path) => (place, Some(path)),
            Seen::All(place) => (place, None),
        };
        let entry = w.pending.entry(place).or_insert_with(|| Some(Default::default()));
        match (entry.as_mut(), path) {
            (Some(paths), Some(path)) if paths.len() < MAX_WATCH_PATHS || paths.contains(&path) => {
                paths.insert(path);
            }
            (Some(_), _) => *entry = None,
            (None, _) => {}
        }
        w.due = Some(Instant::now() + w.quiet);
    }

    fn watch_due(&self) -> Option<Instant> {
        self.watches.borrow().values().filter_map(|w| w.due).min()
    }

    fn watches_due(&self) -> Vec<(u64, BTreeMap<usize, Option<std::collections::BTreeSet<String>>>)> {
        let now = Instant::now();
        let mut out = Vec::new();
        for (id, w) in self.watches.borrow_mut().iter_mut() {
            if w.due.is_some_and(|at| at <= now) {
                w.due = None;
                out.push((*id, std::mem::take(&mut w.pending)));
            }
        }
        out
    }

    fn answer(&self, id: u64, reply: Reply) {
        if let Some(pending) = self.replies.borrow_mut().remove(&id) {
            self.ready_replies.borrow_mut().push((pending, reply));
        }
    }

    fn flush_replies(&self) {
        let ready: Vec<(PendingReply, Reply)> = self.ready_replies.borrow_mut().drain(..).collect();
        for (PendingReply { guard, tx }, reply) in ready {
            drop(guard);
            let _ = tx.send(reply);
        }
    }

    fn store(&self) -> std::cell::RefMut<'_, Option<serde_json::Map<String, Json>>> {
        let mut store = self.store.borrow_mut();
        if store.is_none() {
            let read = self
                .store_path
                .as_ref()
                .and_then(|path| std::fs::read(path).ok())
                .and_then(|bytes| serde_json::from_slice::<Json>(&bytes).ok());
            *store = Some(match read {
                Some(Json::Object(map)) => map,
                _ => serde_json::Map::new(),
            });
        }
        store
    }
}

fn run(
    spec: Spec,
    ops: Arc<dyn Ops>,
    rx: mpsc::Receiver<ToVm>,
    tx: mpsc::Sender<ToVm>,
    status: Arc<Status>,
    loaded: oneshot::Sender<Result<Described, String>>,
    auth: Option<Arc<AtomicBool>>,
    caller_deadline: Option<Instant>,
) {
    let limits = spec.limits.clone();
    let state = Rc::new(State {
        replies: RefCell::default(),
        ready_replies: RefCell::default(),
        next_reply: Cell::new(1),
        next_op: Cell::new(1),
        sleepers: RefCell::default(),
        store_path: spec.store.clone(),
        store: RefCell::default(),
        auth: auth.clone(),
        dead: Cell::new(false),
        status: status.clone(),
        watches: RefCell::default(),
        next_watch: Cell::new(1),
    });
    let deadline: Rc<Cell<Option<Instant>>> = Rc::default();
    let in_on_stop: Rc<Cell<bool>> = Rc::default();
    let ticks: Rc<Cell<u32>> = Rc::default();
    let (lua, entry) = match setup(&spec, &ops, &tx, &state, &deadline, &in_on_stop, &ticks) {
        Ok(vm) => vm,
        Err(error) => {
            let _ = loaded.send(Err(error));
            return;
        }
    };
    let needs_gc = Cell::new(false);
    let mut idle_gc_at = IDLE_GC_THRESHOLD;
    let enter_with = |budget: Duration, f: &dyn Fn() -> mlua::Result<()>| -> mlua::Result<()> {
        let next_deadline = (budget != Duration::MAX)
            .then(|| Instant::now().checked_add(budget))
            .flatten();
        ticks.set(0);
        deadline.set(next_deadline);
        let result = f();
        deadline.set(None);
        status.touch();
        let used = lua.used_memory();
        status.used_memory.store(used, Ordering::Release);
        #[cfg(test)]
        status.peak_used_memory.fetch_max(used, Ordering::AcqRel);
        needs_gc.set(true);
        if let Err(mlua::Error::MemoryError(_)) = &result {
            state.dead.set(true);
        }
        result
    };
    let enter = |stopping: Option<Instant>, f: &dyn Fn() -> mlua::Result<()>| -> mlua::Result<()> {
        let budget = match stopping {
            Some(until) => limits.slice.min(until.saturating_duration_since(Instant::now())),
            None => limits.slice,
        };
        enter_with(budget, f)
    };

    let source = match read_source(&spec.dir, &spec.entry) {
        Ok(source) => source,
        Err(error) => {
            let _ = loaded.send(Err(error));
            return;
        }
    };
    if status.stopped.load(Ordering::Acquire)
        || auth.as_ref().is_some_and(|a| !a.load(Ordering::Acquire))
        || caller_deadline.is_some_and(|d| Instant::now() >= d)
    {
        let _ = loaded.send(Err("the service is stopping".into()));
        return;
    }
    let chunk_name = format!("@{}", spec.entry);
    let entry_budget = match caller_deadline {
        Some(d) => limits.slice.min(d.saturating_duration_since(Instant::now())),
        None => limits.slice,
    };
    if let Err(error) = enter_with(entry_budget, &|| lua.load(source.as_str()).set_name(chunk_name.as_str()).set_mode(ChunkMode::Text).exec()) {
        let _ = loaded.send(Err(lua_message(&error)));
        return;
    }
    let described = match entry.describe.call::<Table>(()).map_err(|e| lua_message(&e)).and_then(|t| describe(&t)) {
        Ok(described) => described,
        Err(error) => {
            let _ = loaded.send(Err(error));
            return;
        }
    };
    if loaded.send(Ok(described)).is_err() {
        return;
    }

    let mut stopping: Option<Instant> = None;
    let begin_stop = |stopping: &mut Option<Instant>| {
        if stopping.is_none() {
            *stopping = Some(Instant::now() + limits.drain);
            state.watches.borrow_mut().clear();
        }
    };
    let drain_done = |stopping: Option<Instant>| -> bool {
        stopping.is_some_and(|until| state.replies.borrow().is_empty() || Instant::now() >= until)
    };
    loop {
        if state.dead.get() {
            break;
        }
        if stopping.is_none() && status.stopped.load(Ordering::Acquire) {
            begin_stop(&mut stopping);
        }
        if drain_done(stopping) {
            in_on_stop.set(true);
            let _ = enter_with(limits.slice.min(STOPPING_BUDGET), &|| entry.stopping.call::<()>(()));
            break;
        }
        let mut wake = state.sleepers.borrow().peek().map(|s| s.at);
        if stopping.is_none()
            && let Some(at) = state.watch_due()
        {
            wake = Some(wake.map_or(at, |w| w.min(at)));
        }
        if let Some(until) = stopping {
            wake = Some(wake.map_or(until, |at| at.min(until)));
        }
        let message = match rx.try_recv() {
            Ok(message) => Some(message),
            Err(mpsc::TryRecvError::Disconnected) => break,
            Err(mpsc::TryRecvError::Empty) => {
                let due_now = wake.is_some_and(|at| at <= Instant::now());
                if !due_now && stopping.is_none() && needs_gc.get() {
                    needs_gc.set(false);
                    let before = lua.used_memory();
                    if before > idle_gc_at {
                        #[cfg(test)]
                        status.peak_used_memory.fetch_max(before, Ordering::AcqRel);
                        let _ = lua.gc_collect();
                        let live = lua.used_memory();
                        status.used_memory.store(live, Ordering::Release);
                        #[cfg(test)]
                        status.idle_gc_runs.fetch_add(1, Ordering::Release);
                        idle_gc_at = IDLE_GC_THRESHOLD.max(live.saturating_add((live / 2).max(IDLE_GC_GROWTH)));
                    }
                }
                match wake {
                    Some(at) => match rx.recv_timeout(at.saturating_duration_since(Instant::now())) {
                        Ok(message) => Some(message),
                        Err(mpsc::RecvTimeoutError::Timeout) => None,
                        Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    },
                    None => match rx.recv() {
                        Ok(message) => Some(message),
                        Err(_) => break,
                    },
                }
            }
        };
        if stopping.is_none() && status.stopped.load(Ordering::Acquire) {
            begin_stop(&mut stopping);
        }
        if drain_done(stopping) {
            drop(message);
            in_on_stop.set(true);
            let _ = enter_with(limits.slice.min(STOPPING_BUDGET), &|| entry.stopping.call::<()>(()));
            break;
        }
        match message {
            Some(ToVm::Call {
                kind,
                name,
                args,
                call,
                reply,
                guard,
            }) => {
                if stopping.is_some() {
                    drop(guard);
                    drop(reply);
                } else {
                    let id = state.next_reply.get();
                    state.next_reply.set(id + 1);
                    state.replies.borrow_mut().insert(id, PendingReply { guard, tx: reply });
                    let result = enter(stopping, &|| {
                        let args = to_lua(&lua, &args, 0)?;
                        let call = to_lua(&lua, &call, 0)?;
                        entry.dispatch.call::<()>((kind.as_str(), name.as_str(), args, call, id))
                    });
                    if let Err(error) = result
                        && !state.dead.get()
                    {
                        state.answer(id, Err(Failure::Error(lua_message(&error))));
                    }
                    state.flush_replies();
                }
            }
            Some(ToVm::Done { op, result, guard }) => {
                {
                    let _pending = guard;
                    let outcome = enter(stopping, &|| {
                        let (ok, value) = match &result {
                            Ok(value) => (true, to_lua(&lua, value, 0)?),
                            Err(why) => (false, Value::String(lua.create_string(why)?)),
                        };
                        entry.done.call::<()>((op, ok, value))
                    });
                    if let Err(error) = outcome {
                        ops.log(&format!("a task failed: {}", lua_message(&error)));
                    }
                }
                state.flush_replies();
            }
            Some(ToVm::Heard { watch, seen }) if stopping.is_none() => state.heard(watch, seen),
            Some(ToVm::Heard { .. }) => {}
            Some(ToVm::Stop) => begin_stop(&mut stopping),
            None => {}
        }
        if stopping.is_none() && status.stopped.load(Ordering::Acquire) {
            begin_stop(&mut stopping);
        }
        if stopping.is_none() {
            for (watch, pending) in state.watches_due() {
                if stopping.is_none() && status.stopped.load(Ordering::Acquire) {
                    begin_stop(&mut stopping);
                    break;
                }
                {
                    let _active = PendingOpGuard::new(status.clone());
                    let outcome = enter(stopping, &|| {
                        let changed = lua.create_table()?;
                        for (place, paths) in &pending {
                            let value = match paths {
                                Some(paths) => Value::Table(lua.create_sequence_from(paths.iter().map(String::as_str))?),
                                None => Value::Boolean(true),
                            };
                            changed.raw_set(place + 1, value)?;
                        }
                        entry.heard.call::<()>((watch, changed))
                    });
                    if let Err(error) = outcome {
                        ops.log(&format!("a watch failed: {}", lua_message(&error)));
                    }
                }
                state.flush_replies();
            }
        }
        loop {
            if stopping.is_none() && status.stopped.load(Ordering::Acquire) {
                begin_stop(&mut stopping);
            }
            if drain_done(stopping) {
                break;
            }
            let due = {
                let mut sleepers = state.sleepers.borrow_mut();
                match sleepers.peek() {
                    Some(sleeper) if sleeper.at <= Instant::now() => sleepers.pop(),
                    _ => None,
                }
            };
            let Some(Sleeper { op, guard, .. }) = due else { break };
            {
                let _pending = guard;
                if let Err(error) = enter(stopping, &|| entry.done.call::<()>((op, true, Value::Nil))) {
                    ops.log(&format!("a task failed: {}", lua_message(&error)));
                }
            }
            state.flush_replies();
        }
    }
    state.sleepers.borrow_mut().clear();
    state.flush_replies();
    state.replies.borrow_mut().clear();
    drop(rx);
}

struct Entry {
    dispatch: Function,
    describe: Function,
    done: Function,
    stopping: Function,
    heard: Function,
}

fn setup(
    spec: &Spec,
    ops: &Arc<dyn Ops>,
    tx: &mpsc::Sender<ToVm>,
    state: &Rc<State>,
    deadline: &Rc<Cell<Option<Instant>>>,
    in_on_stop: &Rc<Cell<bool>>,
    ticks: &Rc<Cell<u32>>,
) -> Result<(Lua, Entry), String> {
    let fail = |e: mlua::Error| lua_message(&e);
    let lua = Lua::new_with(
        StdLib::TABLE | StdLib::STRING | StdLib::MATH | StdLib::UTF8 | StdLib::BIT | StdLib::COROUTINE | StdLib::OS,
        LuaOptions::default(),
    )
    .map_err(fail)?;
    lua.set_memory_limit(spec.limits.memory).map_err(fail)?;
    let ticks = ticks.clone();
    let watched = deadline.clone();
    let in_on_stop = in_on_stop.clone();
    let cancel = state.status.clone();
    lua.set_interrupt(move |_| {
        let tick = ticks.get().wrapping_add(1);
        ticks.set(tick);
        if tick.is_multiple_of(256) {
            if !in_on_stop.get() && cancel.force_stop.load(Ordering::Acquire) {
                return Err(mlua::Error::RuntimeError("the service is stopping".into()));
            }
            if let Some(deadline) = watched.get()
                && Instant::now() > deadline
            {
                return Err(mlua::Error::RuntimeError(
                    "the service ran past its time budget (an endless loop, or too much work at once: await between parts)"
                        .into(),
                ));
            }
        }
        Ok(VmState::Continue)
    });

    let globals = lua.globals();
    for name in ["loadstring", "require"] {
        globals.raw_set(name, Value::Nil).map_err(fail)?;
    }
    let log_ops = ops.clone();
    globals
        .raw_set(
            "print",
            lua.create_function(move |_, args: mlua::Variadic<Value>| {
                let line: Vec<String> = args.iter().map(display).collect();
                log_ops.log(&line.join("\t"));
                Ok(())
            })
            .map_err(fail)?,
        )
        .map_err(fail)?;
    install_require(&lua, &spec.dir).map_err(fail)?;

    let host = natives(&lua, spec, ops, tx, state).map_err(fail)?;
    let (service, dispatch, describe, done, stopping, heard): (Function, Function, Function, Function, Function, Function) =
        lua.load(PRELUDE).set_name("=zeron").set_mode(ChunkMode::Text).call(host).map_err(fail)?;
    globals.raw_set("zeron_service", service).map_err(fail)?;
    lua.sandbox(true).map_err(fail)?;
    Ok((
        lua,
        Entry {
            dispatch,
            describe,
            done,
            stopping,
            heard,
        },
    ))
}

fn natives(
    lua: &Lua,
    spec: &Spec,
    ops: &Arc<dyn Ops>,
    tx: &mpsc::Sender<ToVm>,
    state: &Rc<State>,
) -> mlua::Result<Table> {
    let host = lua.create_table()?;
    host.set("plugin", spec.plugin.as_str())?;
    host.set("device", to_lua(lua, &spec.device, 0)?)?;

    let json = lua.create_table()?;
    json.set(
        "encode",
        lua.create_function(|_, value: Value| {
            let json = to_json(&value, 0).map_err(mlua::Error::runtime)?;
            Ok(json.to_string())
        })?,
    )?;
    json.set(
        "decode",
        lua.create_function(|lua, text: mlua::LuaString| {
            let json: Json = serde_json::from_slice(&text.as_bytes())
                .map_err(|e| mlua::Error::runtime(format!("that isn't JSON: {e}")))?;
            to_lua(lua, &json, 0)
        })?,
    )?;
    json.set_readonly(true);
    host.set("json", json)?;

    let log_ops = ops.clone();
    host.set(
        "log",
        lua.create_function(move |_, line: String| {
            log_ops.log(&line);
            Ok(())
        })?,
    )?;

    let (op_state, op_ops, op_tx) = (state.clone(), ops.clone(), tx.clone());
    host.set(
        "op",
        lua.create_function(move |_, (kind, args): (String, Value)| {
            if kind == "sleep" {
                let seconds = match &args {
                    Value::Table(t) => t.get::<Option<f64>>("seconds")?.unwrap_or(0.0),
                    _ => 0.0,
                };
                let id = op_state.next_op.get();
                op_state.next_op.set(id + 1);
                let at = Instant::now() + Duration::from_secs_f64(seconds.clamp(0.0, 24.0 * 3600.0));
                let guard = PendingOpGuard::new(op_state.status.clone());
                op_state.sleepers.borrow_mut().push(Sleeper { at, op: id, guard });
                return Ok(id);
            }
            let args = to_json(&args, 0).map_err(mlua::Error::runtime)?;
            let id = op_state.next_op.get();
            op_state.next_op.set(id + 1);
            let guard = PendingOpGuard::new(op_state.status.clone());
            let tx = op_tx.clone();
            op_ops.start(
                &kind,
                args,
                Box::new(move |result| {
                    let _ = tx.send(ToVm::Done { op: id, result, guard });
                }),
            );
            Ok(id)
        })?,
    )?;

    let reply_state = state.clone();
    host.set(
        "reply",
        lua.create_function(move |_, (id, ok, value): (u64, bool, Value)| {
            let reply = if ok {
                to_json(&value, 0).map_err(|why| Failure::Error(format!("its answer can't be sent: {why}")))
            } else {
                let why = display(&value);
                if why.contains(OUT_OF_MEMORY) {
                    reply_state.dead.set(true);
                    return Ok(());
                }
                Err(Failure::Error(why))
            };
            reply_state.answer(id, reply);
            Ok(())
        })?,
    )?;
    let unknown_state = state.clone();
    host.set(
        "unknown",
        lua.create_function(move |_, id: u64| {
            unknown_state.answer(id, Err(Failure::Unknown));
            Ok(())
        })?,
    )?;

    let emit_ops = ops.clone();
    host.set(
        "emit",
        lua.create_function(move |_, (event, data): (String, Value)| {
            let data = to_json(&data, 0).map_err(mlua::Error::runtime)?;
            emit_ops.emit(&event, data);
            Ok(())
        })?,
    )?;

    let (watch_state, watch_ops, watch_tx) = (state.clone(), ops.clone(), tx.clone());
    host.set(
        "watch",
        lua.create_function(move |_, (folders, quiet): (Vec<String>, Option<f64>)| {
            if watch_state.status.stopped.load(Ordering::Acquire) {
                return Err(mlua::Error::runtime("the service is stopping"));
            }
            if folders.is_empty() || folders.iter().any(|f| f.trim().is_empty()) {
                return Err(mlua::Error::runtime("zeron.watch: the folders to watch"));
            }
            let id = watch_state.next_watch.get();
            watch_state.next_watch.set(id + 1);
            let tx = watch_tx.clone();
            let heard: Heard = Box::new(move |seen| {
                let _ = tx.send(ToVm::Heard { watch: id, seen });
            });
            let handle = watch_ops
                .watch(folders.into_iter().map(PathBuf::from).collect(), heard)
                .map_err(mlua::Error::runtime)?;
            if watch_state.status.stopped.load(Ordering::Acquire) {
                drop(handle);
                return Err(mlua::Error::runtime("the service is stopping"));
            }
            let quiet = Duration::from_secs_f64(quiet.unwrap_or(250.0).clamp(0.0, 60_000.0) / 1000.0);
            watch_state.watches.borrow_mut().insert(
                id,
                Watching {
                    _handle: handle,
                    quiet,
                    pending: BTreeMap::new(),
                    due: None,
                },
            );
            Ok(id)
        })?,
    )?;
    let unwatch_state = state.clone();
    host.set(
        "unwatch",
        lua.create_function(move |_, id: u64| {
            unwatch_state.watches.borrow_mut().remove(&id);
            Ok(())
        })?,
    )?;

    let get_state = state.clone();
    host.set(
        "store_get",
        lua.create_function(move |lua, key: String| {
            let store = get_state.store();
            match store.as_ref().and_then(|m| m.get(&key)) {
                Some(value) => to_lua(lua, value, 0),
                None => Ok(Value::Nil),
            }
        })?,
    )?;
    let set_state = state.clone();
    host.set(
        "store_set",
        lua.create_function(move |_, (key, value): (String, Value)| {
            if set_state.auth.as_ref().is_some_and(|a| !a.load(Ordering::Acquire)) {
                return Err(mlua::Error::runtime("zeron.store: the service is stopping"));
            }
            let value = to_json(&value, 0).map_err(mlua::Error::runtime)?;
            let mut store = set_state.store();
            let map = store.get_or_insert_with(serde_json::Map::new);
            let was = if value.is_null() { map.remove(&key) } else { map.insert(key.clone(), value) };
            let bytes = serde_json::to_vec(&*map).unwrap_or_default();
            if bytes.len() > MAX_STORE_BYTES {
                match was {
                    Some(was) => map.insert(key, was),
                    None => map.remove(&key),
                };
                return Err(mlua::Error::runtime("zeron.store: that's more than 1 MB to keep"));
            }
            if let Some(path) = &set_state.store_path {
                write_replace(path, &bytes).map_err(|e| mlua::Error::runtime(format!("zeron.store: couldn't save: {e}")))?;
            }
            Ok(())
        })?,
    )?;
    Ok(host)
}

fn install_require(lua: &Lua, root: &Path) -> mlua::Result<()> {
    let root = root.to_path_buf();
    let loaded: Rc<RefCell<HashMap<String, Value>>> = Rc::default();
    let require = lua.create_function(move |lua, path: String| {
        let from = lua
            .inspect_stack(1, |debug| debug.source().source.map(|s| s.into_owned()))
            .flatten()
            .and_then(|s| s.strip_prefix('@').map(str::to_owned))
            .unwrap_or_default();
        let rel = resolve(&from, &path).ok_or_else(|| {
            mlua::Error::runtime(format!(
                "require(\"{path}\"): a service requires its plugin's own files, by a relative path (\"./x\")"
            ))
        })?;
        if let Some(value) = loaded.borrow().get(&rel) {
            return Ok(value.clone());
        }
        let source = read_source(&root, &rel).map_err(mlua::Error::runtime)?;
        let value: Value = lua.load(source.as_str()).set_name(format!("@{rel}")).set_mode(ChunkMode::Text).call(())?;
        let value = if value.is_nil() { Value::Boolean(true) } else { value };
        loaded.borrow_mut().insert(rel, value.clone());
        Ok(value)
    })?;
    lua.globals().raw_set("require", require)
}

fn resolve(from: &str, path: &str) -> Option<String> {
    if !(path.starts_with("./") || path.starts_with("../")) {
        return None;
    }
    let mut parts: Vec<String> = Path::new(from)
        .parent()
        .map(|p| {
            p.components()
                .filter_map(|c| match c {
                    Component::Normal(n) => Some(n.to_string_lossy().into_owned()),
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default();
    for component in Path::new(path).components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                parts.pop()?;
            }
            Component::Normal(name) => {
                let name = name.to_string_lossy();
                if name.starts_with('.') {
                    return None;
                }
                parts.push(name.into_owned());
            }
            _ => return None,
        }
    }
    let mut rel = parts.join("/");
    if rel.is_empty() {
        return None;
    }
    if !rel.ends_with(".luau") {
        rel.push_str(".luau");
    }
    Some(rel)
}

fn read_source(root: &Path, rel: &str) -> Result<String, String> {
    let path = root.join(rel);
    let canonical = std::fs::canonicalize(&path).map_err(|_| format!("{rel} isn't in the plugin"))?;
    let root = std::fs::canonicalize(root).map_err(|_| format!("{rel} isn't in the plugin"))?;
    if !canonical.starts_with(&root) {
        return Err(format!("{rel} isn't in the plugin"));
    }
    let bytes = std::fs::read(&canonical).map_err(|_| format!("{rel} can't be read"))?;
    if bytes.len() > MAX_SCRIPT_BYTES {
        return Err(format!("{rel} is over 1 MB"));
    }
    String::from_utf8(bytes).map_err(|_| format!("{rel} isn't UTF-8 text"))
}

fn describe(table: &Table) -> Result<Described, String> {
    let fail = |e: mlua::Error| lua_message(&e);
    let mut described = Described::default();
    let methods: Table = table.get("methods").map_err(fail)?;
    for pair in methods.pairs::<String, bool>() {
        let (name, safe) = pair.map_err(fail)?;
        described.methods.insert(name, safe);
    }
    let tools: Table = table.get("tools").map_err(fail)?;
    for name in tools.sequence_values::<String>() {
        described.tools.push(name.map_err(fail)?);
    }
    described.tools.sort();
    let timers: Table = table.get("timers").map_err(fail)?;
    for timer in timers.sequence_values::<Table>() {
        let timer = timer.map_err(fail)?;
        let seconds: f64 = timer.get("seconds").map_err(fail)?;
        if !seconds.is_finite() || seconds < 0.0 {
            return Err("zeron.every: timer interval must be a finite non-negative number".into());
        }
        described
            .timers
            .push((timer.get("key").map_err(fail)?, seconds));
    }
    if let Ok(listeners) = table.get::<Table>("listeners") {
        for listener in listeners.sequence_values::<Table>() {
            let listener = listener.map_err(fail)?;
            let opts: Value = listener.get("opts").map_err(fail)?;
            described.listeners.push((
                listener.get("key").map_err(fail)?,
                listener.get("event").map_err(fail)?,
                to_json(&opts, 0).unwrap_or(Json::Null),
            ));
        }
    }
    Ok(described)
}

pub fn lua_message(error: &mlua::Error) -> String {
    let message = match error {
        mlua::Error::CallbackError { cause, .. } => lua_message(cause),
        mlua::Error::MemoryError(_) => OUT_OF_MEMORY.to_owned(),
        mlua::Error::SyntaxError { message, .. } => message.clone(),
        mlua::Error::RuntimeError(message) => message.clone(),
        other => other.to_string(),
    };
    match message.split_once("\nstack traceback:") {
        Some((head, _)) => head.to_owned(),
        None => message,
    }
}

fn display(value: &Value) -> String {
    match value {
        Value::Nil => "nil".into(),
        Value::Boolean(b) => b.to_string(),
        Value::Integer(i) => i.to_string(),
        Value::Number(n) => {
            if n.fract() == 0.0 && n.abs() < 1e15 {
                format!("{}", *n as i64)
            } else {
                n.to_string()
            }
        }
        Value::String(s) => s.to_string_lossy(),
        Value::Table(_) => to_json(value, 0).map(|j| j.to_string()).unwrap_or_else(|_| "table".into()),
        Value::Error(e) => lua_message(e),
        other => other.type_name().to_owned(),
    }
}

pub fn to_lua(lua: &Lua, json: &Json, depth: usize) -> mlua::Result<Value> {
    if depth > MAX_DEPTH {
        return Err(mlua::Error::runtime("that's nested too deep"));
    }
    Ok(match json {
        Json::Null => Value::Nil,
        Json::Bool(b) => Value::Boolean(*b),
        Json::Number(n) => Value::Number(n.as_f64().unwrap_or(0.0)),
        Json::String(s) => Value::String(lua.create_string(s)?),
        Json::Array(items) => {
            let table = lua.create_table_with_capacity(items.len(), 0)?;
            for (i, item) in items.iter().enumerate() {
                table.raw_set(i + 1, to_lua(lua, item, depth + 1)?)?;
            }
            Value::Table(table)
        }
        Json::Object(map) => {
            let table = lua.create_table_with_capacity(0, map.len())?;
            for (key, item) in map {
                table.raw_set(key.as_str(), to_lua(lua, item, depth + 1)?)?;
            }
            Value::Table(table)
        }
    })
}

pub fn to_json(value: &Value, depth: usize) -> Result<Json, String> {
    if depth > MAX_DEPTH {
        return Err("it's nested too deep (or refers to itself)".into());
    }
    Ok(match value {
        Value::Nil => Json::Null,
        Value::Boolean(b) => Json::Bool(*b),
        Value::Integer(i) => Json::from(*i),
        Value::Number(n) => number(*n),
        Value::String(s) => Json::String(s.to_string_lossy()),
        Value::Table(table) => {
            let len = table.raw_len();
            let mut pairs: Vec<(Value, Value)> = Vec::new();
            for pair in table.pairs::<Value, Value>() {
                pairs.push(pair.map_err(|e| lua_message(&e))?);
            }
            let index = |key: &Value| match key {
                Value::Integer(i) => usize::try_from(*i).ok(),
                Value::Number(n) if n.fract() == 0.0 && *n >= 1.0 => Some(*n as usize),
                _ => None,
            };
            let is_array = len > 0 && pairs.len() == len && pairs.iter().all(|(k, _)| index(k).is_some_and(|i| (1..=len).contains(&i)));
            if is_array {
                let mut items = vec![Json::Null; len];
                for (key, item) in &pairs {
                    if let Some(i) = index(key) {
                        items[i - 1] = to_json(item, depth + 1)?;
                    }
                }
                Json::Array(items)
            } else {
                let mut object = serde_json::Map::new();
                for (key, item) in &pairs {
                    let key = match key {
                        Value::String(s) => s.to_string_lossy(),
                        Value::Integer(_) | Value::Number(_) => display(key),
                        other => return Err(format!("a table's key can't be a {}", other.type_name())),
                    };
                    object.insert(key, to_json(item, depth + 1)?);
                }
                Json::Object(object)
            }
        }
        other => return Err(format!("a {} can't be sent", other.type_name())),
    })
}

fn number(n: f64) -> Json {
    if !n.is_finite() {
        Json::Null
    } else if n.fract() == 0.0 && n.abs() < 9.0e15 {
        Json::from(n as i64)
    } else {
        Json::from(n)
    }
}

fn write_replace(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("store");
    let temp = path.with_file_name(format!(".{name}.tmp-{}", std::process::id()));
    std::fs::write(&temp, bytes).and_then(|()| std::fs::rename(&temp, path))
}

#[cfg(test)]
mod tests;
