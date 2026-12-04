use std::cell::{Cell, RefCell};
use std::cmp::Ordering as CmpOrdering;
use std::collections::{BTreeMap, BinaryHeap, HashMap};
use std::panic::AssertUnwindSafe;
use std::path::{Component, Path, PathBuf};
use std::rc::{Rc, Weak as RcWeak};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use mlua::chunk::ChunkMode;
use mlua::{Function, Lua, LuaOptions, StdLib, Table, Value, VmState};
use serde_json::Value as Json;
use tokio::sync::oneshot;

const PRELUDE: &str = include_str!("prelude.luau");
const MAX_SCRIPT_BYTES: usize = 1 << 20;
pub const MAX_STORE_BYTES: usize = 1 << 20;
pub(crate) const MAX_TIMERS: usize = 64;
const MAX_DEPTH: usize = 64;
const OUT_OF_MEMORY: &str = "not enough memory";
const IDLE_GC_THRESHOLD: usize = 32 << 20;
const IDLE_GC_GROWTH: usize = 16 << 20;
const LEASE_STARTUP: usize = 8 << 20;
const LEASE_BURST: usize = 32 << 20;
const LEASE_GROW_MARGIN: usize = 8 << 20;
const MIN_LEASE: usize = 1 << 20;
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
    Stopping,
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

pub(crate) struct MemoryPool {
    limit: usize,
    used: AtomicUsize,
    vms: AtomicUsize,
    released: tokio::sync::Notify,
}

impl MemoryPool {
    pub(crate) fn new(limit: usize) -> Arc<Self> {
        Arc::new(Self {
            limit,
            used: AtomicUsize::new(0),
            vms: AtomicUsize::new(0),
            released: tokio::sync::Notify::new(),
        })
    }

    pub(crate) fn limit(&self) -> usize {
        self.limit
    }

    pub(crate) fn released(&self) -> tokio::sync::futures::Notified<'_> {
        self.released.notified()
    }

    pub(crate) fn available(&self) -> usize {
        if self.limit == 0 {
            return usize::MAX;
        }
        self.limit.saturating_sub(self.used.load(Ordering::Acquire))
    }

    pub(crate) fn has_startup_headroom(&self, per_vm: usize) -> bool {
        if self.limit == 0 {
            return true;
        }
        let effective = if per_vm == 0 { self.limit } else { per_vm.min(self.limit) };
        let min_needed = MIN_LEASE.min(effective);
        self.available() >= min_needed
    }

    fn acquire_up_to(&self, want: usize, share_pool: bool) -> usize {
        if self.limit == 0 || want == 0 {
            return want;
        }
        let mut current = self.used.load(Ordering::Acquire);
        loop {
            let avail = self.limit.saturating_sub(current);
            let cap = if share_pool && self.vms.load(Ordering::Acquire) > 1 {
                (avail / 2).max(MIN_LEASE.min(avail))
            } else {
                avail
            };
            let take = want.min(cap);
            if take == 0 {
                return 0;
            }
            match self
                .used
                .compare_exchange_weak(current, current + take, Ordering::AcqRel, Ordering::Acquire)
            {
                Ok(_) => return take,
                Err(actual) => current = actual,
            }
        }
    }

    fn charge_exact(&self, bytes: usize) {
        if self.limit > 0 && bytes > 0 {
            self.used.fetch_add(bytes, Ordering::AcqRel);
        }
    }

    fn release(&self, bytes: usize) {
        if self.limit > 0 && bytes > 0 {
            self.used.fetch_sub(bytes, Ordering::AcqRel);
            self.released.notify_waiters();
        }
    }

    #[cfg(test)]
    pub(crate) fn used(&self) -> usize {
        self.used.load(Ordering::Acquire)
    }
}

struct MemoryLease {
    pool: Option<Arc<MemoryPool>>,
    per_vm: usize,
    leased: Cell<usize>,
    last_oom_headroom: Cell<Option<usize>>,
}

impl MemoryLease {
    fn new(pool: Option<Arc<MemoryPool>>, per_vm: usize) -> Self {
        let effective_per_vm = match &pool {
            Some(p) if p.limit() > 0 && per_vm == 0 => p.limit(),
            Some(p) if p.limit() > 0 => per_vm.min(p.limit()),
            _ => per_vm,
        };
        if let Some(p) = &pool {
            p.vms.fetch_add(1, Ordering::AcqRel);
        }
        Self {
            pool,
            per_vm: effective_per_vm,
            leased: Cell::new(0),
            last_oom_headroom: Cell::new(None),
        }
    }

    fn is_below_per_vm(&self) -> bool {
        self.pool.as_ref().is_some_and(|p| p.limit() > 0) && self.leased.get() < self.per_vm
    }

    fn headroom_without_self(&self) -> usize {
        let Some(pool) = self.pool.as_ref().filter(|p| p.limit() > 0) else {
            return usize::MAX;
        };
        let peer_used = pool.used.load(Ordering::Acquire).saturating_sub(self.leased.get());
        pool.limit().saturating_sub(peer_used)
    }

    fn ensure_startup(&self) -> Result<usize, (String, usize)> {
        let Some(pool) = self.pool.as_ref().filter(|p| p.limit() > 0) else {
            return Ok(self.per_vm);
        };
        let want = LEASE_STARTUP.min(self.per_vm);
        let got = pool.acquire_up_to(want, true);
        let min_needed = MIN_LEASE.min(self.per_vm);
        if got < min_needed {
            if got > 0 {
                pool.used.fetch_sub(got, Ordering::AcqRel);
            }
            return Err((
                format!("engine plugin memory budget ({} MiB) is full", pool.limit() >> 20),
                self.headroom_without_self(),
            ));
        }
        self.leased.set(got);
        Ok(got)
    }

    fn prepare_enter(&self, lua: &Lua) {
        let Some(pool) = self.pool.as_ref().filter(|p| p.limit() > 0) else {
            return;
        };
        self.last_oom_headroom.set(None);
        let live = lua.used_memory().max(1);
        let mut leased = self.leased.get();
        if live > leased {
            pool.charge_exact(live - leased);
            leased = live;
            self.leased.set(leased);
        }
        let target = self.per_vm;
        if target > leased {
            let got = pool.acquire_up_to(target - leased, true);
            if got > 0 {
                leased += got;
                self.leased.set(leased);
            }
        }
        let _ = lua.set_memory_limit(leased.max(1));
    }

    fn maybe_grow(&self, lua: &Lua) {
        let Some(pool) = self.pool.as_ref().filter(|p| p.limit() > 0) else {
            return;
        };
        let leased = self.leased.get();
        if leased >= self.per_vm {
            return;
        }
        let live = lua.used_memory();
        if live.saturating_add(LEASE_GROW_MARGIN) < leased {
            return;
        }
        let target = live.saturating_add(LEASE_BURST).min(self.per_vm);
        if target > leased {
            let got = pool.acquire_up_to(target - leased, false);
            if got > 0 {
                let next = leased + got;
                self.leased.set(next);
                let _ = lua.set_memory_limit(next.max(1));
            }
        }
    }

    fn shrink(&self, lua: &Lua) {
        let Some(pool) = self.pool.as_ref().filter(|p| p.limit() > 0) else {
            return;
        };
        let live = lua.used_memory().max(1);
        let leased = self.leased.get();
        if live < leased {
            let _ = lua.set_memory_limit(live);
            pool.release(leased - live);
            self.leased.set(live);
        } else if live > leased {
            pool.charge_exact(live - leased);
            self.leased.set(live);
            let _ = lua.set_memory_limit(live);
        }
    }
}

impl Drop for MemoryLease {
    fn drop(&mut self) {
        let leased = self.leased.replace(0);
        if let Some(pool) = &self.pool {
            pool.release(leased);
            pool.vms.fetch_sub(1, Ordering::AcqRel);
        }
    }
}

pub struct Status {
    in_flight: AtomicUsize,
    pending: AtomicUsize,
    last: Mutex<Instant>,
    stopped: AtomicBool,
    ended: AtomicBool,
    ended_notify: tokio::sync::Notify,
    #[cfg(test)]
    used_memory: AtomicUsize,
    #[cfg(test)]
    peak_used_memory: AtomicUsize,
    #[cfg(test)]
    idle_gc_runs: AtomicUsize,
}

impl std::fmt::Debug for Status {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Status")
            .field("in_flight", &self.in_flight)
            .field("pending", &self.pending)
            .field("stopped", &self.stopped)
            .field("ended", &self.ended)
            .finish()
    }
}

impl Status {
    fn new() -> Self {
        Self {
            in_flight: AtomicUsize::new(0),
            pending: AtomicUsize::new(0),
            last: Mutex::new(Instant::now()),
            stopped: AtomicBool::new(false),
            ended: AtomicBool::new(false),
            ended_notify: tokio::sync::Notify::new(),
            #[cfg(test)]
            used_memory: AtomicUsize::new(0),
            #[cfg(test)]
            peak_used_memory: AtomicUsize::new(0),
            #[cfg(test)]
            idle_gc_runs: AtomicUsize::new(0),
        }
    }

    fn touch(&self) {
        *self.last.lock().unwrap_or_else(|e| e.into_inner()) = Instant::now();
    }

    pub fn busy(&self) -> bool {
        self.in_flight.load(Ordering::SeqCst) > 0 || self.pending.load(Ordering::SeqCst) > 0
    }

    pub fn idle_for(&self) -> Duration {
        self.last.lock().unwrap_or_else(|e| e.into_inner()).elapsed()
    }

    pub fn ended(&self) -> bool {
        self.ended.load(Ordering::SeqCst)
    }

    pub(crate) async fn wait_ended(&self) {
        if self.ended() {
            return;
        }
        let notified = self.ended_notify.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        if self.ended() {
            return;
        }
        notified.await;
    }

    #[cfg(test)]
    pub(crate) fn used_memory(&self) -> usize {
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

struct PendingReply {
    tx: oneshot::Sender<Reply>,
    _guard: InFlightGuard,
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
    fn partial_cmp(&self, other: &Self) -> Option<CmpOrdering> {
        Some(self.cmp(other))
    }
}

impl Ord for Sleeper {
    fn cmp(&self, other: &Self) -> CmpOrdering {
        other.at.cmp(&self.at).then_with(|| other.op.cmp(&self.op))
    }
}

enum ToVm {
    Call {
        kind: Kind,
        name: String,
        args: Json,
        call: Json,
        reply: oneshot::Sender<Reply>,
        guard: InFlightGuard,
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

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum LoadError {
    Failed(String),
    BudgetFull { message: String, headroom: usize },
}

impl LoadError {
    fn into_message(self) -> String {
        match self {
            LoadError::Failed(msg) | LoadError::BudgetFull { message: msg, .. } => msg,
        }
    }
}

enum LoadedTx {
    Plain(oneshot::Sender<Result<Described, String>>),
    Gated(oneshot::Sender<Result<Described, LoadError>>),
}

impl LoadedTx {
    fn send(self, result: Result<Described, LoadError>) -> bool {
        match self {
            LoadedTx::Plain(tx) => tx.send(result.map_err(LoadError::into_message)).is_ok(),
            LoadedTx::Gated(tx) => tx.send(result).is_ok(),
        }
    }
}

#[derive(Clone)]
pub struct Vm {
    mailbox: Arc<Mutex<Option<mpsc::Sender<ToVm>>>>,
    status: Arc<Status>,
}

impl Vm {
    pub fn start(spec: Spec, ops: Arc<dyn Ops>) -> (Vm, oneshot::Receiver<Result<Described, String>>) {
        let (loaded_tx, loaded_rx) = oneshot::channel();
        let vm = Self::spawn(spec, ops, None, None, LoadedTx::Plain(loaded_tx));
        (vm, loaded_rx)
    }

    pub(crate) fn start_gated(
        spec: Spec,
        ops: Arc<dyn Ops>,
        pool: Option<Arc<MemoryPool>>,
        start_gate: Option<mpsc::Receiver<bool>>,
    ) -> (Vm, oneshot::Receiver<Result<Described, LoadError>>) {
        let (loaded_tx, loaded_rx) = oneshot::channel();
        let vm = Self::spawn(spec, ops, pool, start_gate, LoadedTx::Gated(loaded_tx));
        (vm, loaded_rx)
    }

    fn spawn(
        spec: Spec,
        ops: Arc<dyn Ops>,
        pool: Option<Arc<MemoryPool>>,
        start_gate: Option<mpsc::Receiver<bool>>,
        loaded_tx: LoadedTx,
    ) -> Vm {
        let (tx, rx) = mpsc::channel();
        let status = Arc::new(Status::new());
        let mailbox = Arc::new(Mutex::new(Some(tx.clone())));
        let vm = Vm {
            mailbox: mailbox.clone(),
            status: status.clone(),
        };
        let name = format!("plugin-service:{}", spec.plugin);
        let spawned = std::thread::Builder::new().name(name).spawn(move || {
            let plugin = spec.plugin.clone();
            let thread_status = status.clone();
            let thread_mailbox = mailbox.clone();
            let allowed = start_gate.is_none_or(|gate| gate.recv() == Ok(true))
                && !status.stopped.load(Ordering::Acquire);
            if allowed {
                let outcome = std::panic::catch_unwind(AssertUnwindSafe(move || {
                    run(spec, ops, rx, tx, thread_mailbox, thread_status, pool, loaded_tx)
                }));
                if outcome.is_err() {
                    tracing::warn!(%plugin, "plugins: a service's VM crashed");
                }
            } else {
                loaded_tx.send(Err(LoadError::Failed("the service is stopping".into())));
            }
            status.stopped.store(true, Ordering::SeqCst);
            mailbox.lock().unwrap_or_else(|e| e.into_inner()).take();
            #[cfg(test)]
            status.used_memory.store(0, Ordering::Release);
            status.ended.store(true, Ordering::SeqCst);
            status.ended_notify.notify_waiters();
        });
        if spawned.is_err() {
            vm.status.stopped.store(true, Ordering::SeqCst);
            vm.mailbox.lock().unwrap_or_else(|e| e.into_inner()).take();
            vm.status.ended.store(true, Ordering::SeqCst);
            vm.status.ended_notify.notify_waiters();
        }
        vm
    }

    pub fn call(&self, kind: Kind, name: &str, args: Json, call: Json) -> oneshot::Receiver<Reply> {
        let (reply, rx) = oneshot::channel();
        if self.status.stopped.load(Ordering::Acquire) {
            let _ = reply.send(Err(Failure::Stopping));
            return rx;
        }
        let mailbox = self.mailbox.lock().unwrap_or_else(|e| e.into_inner());
        let Some(tx) = mailbox.as_ref() else {
            let _ = reply.send(Err(Failure::Stopping));
            return rx;
        };
        if self.status.stopped.load(Ordering::Acquire) {
            let _ = reply.send(Err(Failure::Stopping));
            return rx;
        }
        let guard = InFlightGuard::new(self.status.clone());
        self.status.touch();
        if let Err(mpsc::SendError(ToVm::Call { reply, .. })) = tx.send(ToVm::Call {
            kind,
            name: name.to_owned(),
            args,
            call,
            reply,
            guard,
        }) {
            let _ = reply.send(Err(Failure::Stopping));
        }
        rx
    }

    pub fn stop(&self) {
        self.status.stopped.store(true, Ordering::Release);
        let mailbox = self.mailbox.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(tx) = mailbox.as_ref() {
            let _ = tx.send(ToVm::Stop);
        }
    }

    pub fn status(&self) -> &Status {
        &self.status
    }

    pub fn same(&self, other: &Vm) -> bool {
        Arc::ptr_eq(&self.status, &other.status)
    }
}

struct State {
    replies: RefCell<HashMap<u64, PendingReply>>,
    ready_replies: RefCell<Vec<(oneshot::Sender<Reply>, Reply)>>,
    next_reply: Cell<u64>,
    next_op: Cell<u64>,
    sleepers: RefCell<BinaryHeap<Sleeper>>,
    store_path: Option<PathBuf>,
    store: RefCell<Option<serde_json::Map<String, Json>>>,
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
        if let Some(PendingReply { tx, _guard }) = self.replies.borrow_mut().remove(&id) {
            drop(_guard);
            self.ready_replies.borrow_mut().push((tx, reply));
        }
    }

    fn flush_replies(&self) {
        let ready: Vec<_> = self.ready_replies.borrow_mut().drain(..).collect();
        for (tx, reply) in ready {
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
    mailbox: Arc<Mutex<Option<mpsc::Sender<ToVm>>>>,
    status: Arc<Status>,
    pool: Option<Arc<MemoryPool>>,
    loaded: LoadedTx,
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
        dead: Cell::new(false),
        status: status.clone(),
        watches: RefCell::default(),
        next_watch: Cell::new(1),
    });
    let lease = Rc::new(MemoryLease::new(pool, limits.memory));
    let initial_limit = match lease.ensure_startup() {
        Ok(limit) => limit,
        Err((message, headroom)) => {
            loaded.send(Err(LoadError::BudgetFull { message, headroom }));
            return;
        }
    };
    let deadline: Rc<Cell<Option<Instant>>> = Rc::default();
    let draining: Rc<Cell<bool>> = Rc::default();
    let (lua, entry) = match setup(&spec, initial_limit, &ops, &tx, &state, &deadline, &draining, Rc::downgrade(&lease)) {
        Ok(vm) => vm,
        Err(error) => {
            let msg = lua_message(&error);
            let err = if is_memory_error(&error) && lease.is_below_per_vm() {
                LoadError::BudgetFull {
                    message: msg,
                    headroom: lease.headroom_without_self(),
                }
            } else {
                LoadError::Failed(msg)
            };
            loaded.send(Err(err));
            return;
        }
    };
    let needs_gc = Cell::new(false);
    let mut idle_gc_at = IDLE_GC_THRESHOLD;
    let enter_with = |budget: Duration, f: &dyn Fn() -> mlua::Result<()>| -> mlua::Result<()> {
        lease.prepare_enter(&lua);
        let next_deadline = (budget != Duration::MAX)
            .then(|| Instant::now().checked_add(budget))
            .flatten();
        deadline.set(next_deadline);
        let result = f();
        deadline.set(None);
        if let Err(error) = &result
            && is_memory_error(error)
        {
            if lease.is_below_per_vm() {
                lease.last_oom_headroom.set(Some(lease.headroom_without_self()));
            }
            state.dead.set(true);
        }
        lease.shrink(&lua);
        status.touch();
        #[cfg(test)]
        {
            let used = lua.used_memory();
            status.used_memory.store(used, Ordering::Release);
            status.peak_used_memory.fetch_max(used, Ordering::AcqRel);
        }
        needs_gc.set(true);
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
            loaded.send(Err(LoadError::Failed(error)));
            return;
        }
    };
    if status.stopped.load(Ordering::Acquire) {
        loaded.send(Err(LoadError::Failed("the service is stopping".into())));
        return;
    }
    let chunk_name = format!("@{}", spec.entry);
    if let Err(error) = enter(None, &|| lua.load(source.as_str()).set_name(chunk_name.as_str()).set_mode(ChunkMode::Text).exec()) {
        let msg = lua_message(&error);
        let err = match lease.last_oom_headroom.get() {
            Some(headroom) => LoadError::BudgetFull { message: msg, headroom },
            None => LoadError::Failed(msg),
        };
        loaded.send(Err(err));
        return;
    }
    lease.prepare_enter(&lua);
    let described = entry.describe.call::<Table>(()).and_then(|t| describe(&t));
    let oom_headroom = (described.as_ref().is_err_and(is_memory_error) && lease.is_below_per_vm())
        .then(|| lease.headroom_without_self());
    lease.shrink(&lua);
    let described = match described {
        Ok(described) => described,
        Err(error) => {
            let msg = lua_message(&error);
            let err = match oom_headroom {
                Some(headroom) => LoadError::BudgetFull { message: msg, headroom },
                None => LoadError::Failed(msg),
            };
            loaded.send(Err(err));
            return;
        }
    };
    if !loaded.send(Ok(described)) {
        return;
    }

    let mut stopping: Option<Instant> = None;
    let begin_stop = |stopping: &mut Option<Instant>| {
        if stopping.is_none() {
            *stopping = Some(Instant::now() + limits.drain);
            draining.set(true);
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
            draining.set(true);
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
                        lease.shrink(&lua);
                        let live = lua.used_memory();
                        #[cfg(test)]
                        {
                            status.used_memory.store(live, Ordering::Release);
                            status.idle_gc_runs.fetch_add(1, Ordering::Release);
                        }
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
            if let Some(ToVm::Call { reply, guard, .. }) = message {
                drop(guard);
                let _ = reply.send(Err(Failure::Stopping));
            }
            draining.set(true);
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
                    let _ = reply.send(Err(Failure::Stopping));
                } else {
                    let id = state.next_reply.get();
                    state.next_reply.set(id + 1);
                    state.replies.borrow_mut().insert(id, PendingReply { tx: reply, _guard: guard });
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
    state.flush_replies();
    status.stopped.store(true, Ordering::SeqCst);
    mailbox.lock().unwrap_or_else(|e| e.into_inner()).take();
    state.watches.borrow_mut().clear();
    state.sleepers.borrow_mut().clear();
    drop(entry);
    drop(lua);
    drop(lease);
    state.replies.borrow_mut().clear();
    drop(tx);
    while let Ok(msg) = rx.try_recv() {
        if let ToVm::Call { reply, guard, .. } = msg {
            drop(guard);
            let _ = reply.send(Err(Failure::Stopping));
        }
    }
    drop(rx);
}

struct Entry {
    dispatch: Function,
    describe: Function,
    done: Function,
    stopping: Function,
    heard: Function,
}

#[allow(clippy::too_many_arguments)]
fn setup(
    spec: &Spec,
    initial_limit: usize,
    ops: &Arc<dyn Ops>,
    tx: &mpsc::Sender<ToVm>,
    state: &Rc<State>,
    deadline: &Rc<Cell<Option<Instant>>>,
    draining: &Rc<Cell<bool>>,
    lease: RcWeak<MemoryLease>,
) -> mlua::Result<(Lua, Entry)> {
    let lua = Lua::new_with(
        StdLib::TABLE | StdLib::STRING | StdLib::MATH | StdLib::UTF8 | StdLib::BIT | StdLib::COROUTINE | StdLib::OS,
        LuaOptions::default(),
    )?;
    lua.set_memory_limit(initial_limit)?;
    let ticks = Cell::new(0u32);
    let watched = deadline.clone();
    let in_drain = draining.clone();
    let cancel = state.status.clone();
    lua.set_interrupt(move |lua| {
        let tick = ticks.get().wrapping_add(1);
        ticks.set(tick);
        if tick.is_multiple_of(16)
            && let Some(lease) = lease.upgrade()
        {
            lease.maybe_grow(lua);
        }
        if tick.is_multiple_of(256) {
            if !in_drain.get() && cancel.stopped.load(Ordering::Acquire) {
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
        globals.raw_set(name, Value::Nil)?;
    }
    let log_ops = ops.clone();
    globals.raw_set(
        "print",
        lua.create_function(move |_, args: mlua::Variadic<Value>| {
            let line: Vec<String> = args.iter().map(display).collect();
            log_ops.log(&line.join("\t"));
            Ok(())
        })?,
    )?;
    install_require(&lua, &spec.dir)?;

    let host = natives(&lua, spec, ops, tx, state)?;
    let (service, dispatch, describe, done, stopping, heard): (Function, Function, Function, Function, Function, Function) =
        lua.load(PRELUDE).set_name("=zeron").set_mode(ChunkMode::Text).call(host)?;
    globals.raw_set("zeron_service", service)?;
    lua.sandbox(true)?;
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
            let id = op_state.next_op.get();
            op_state.next_op.set(id + 1);
            if kind == "sleep" {
                let seconds = match &args {
                    Value::Table(t) => t.get::<Option<f64>>("seconds")?.unwrap_or(0.0),
                    _ => 0.0,
                };
                let at = Instant::now() + Duration::from_secs_f64(seconds.clamp(0.0, 24.0 * 3600.0));
                let guard = PendingOpGuard::new(op_state.status.clone());
                op_state.sleepers.borrow_mut().push(Sleeper { at, op: id, guard });
                return Ok(id);
            }
            let args = to_json(&args, 0).map_err(mlua::Error::runtime)?;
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
                return Err(mlua::Error::runtime("zeron.watch: the service is stopping"));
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

fn describe(table: &Table) -> mlua::Result<Described> {
    let mut described = Described::default();
    let methods: Table = table.get("methods")?;
    for pair in methods.pairs::<String, bool>() {
        let (name, safe) = pair?;
        described.methods.insert(name, safe);
    }
    let tools: Table = table.get("tools")?;
    for name in tools.sequence_values::<String>() {
        described.tools.push(name?);
    }
    described.tools.sort();
    let timers: Table = table.get("timers")?;
    for timer in timers.sequence_values::<Table>() {
        if described.timers.len() >= MAX_TIMERS {
            return Err(mlua::Error::runtime(format!(
                "zeron.every: a service can register at most {MAX_TIMERS} timers"
            )));
        }
        let timer = timer?;
        let seconds: f64 = timer.get("seconds")?;
        if !seconds.is_finite() || seconds < 0.0 {
            return Err(mlua::Error::runtime(
                "zeron.every: timer interval must be a finite non-negative number",
            ));
        }
        described.timers.push((timer.get("key")?, seconds));
    }
    if let Ok(listeners) = table.get::<Table>("listeners") {
        for listener in listeners.sequence_values::<Table>() {
            let listener = listener?;
            let opts: Value = listener.get("opts")?;
            described.listeners.push((
                listener.get("key")?,
                listener.get("event")?,
                to_json(&opts, 0).unwrap_or(Json::Null),
            ));
        }
    }
    Ok(described)
}

fn is_memory_error(error: &mlua::Error) -> bool {
    match error {
        mlua::Error::MemoryError(_) => true,
        mlua::Error::CallbackError { cause, .. }
        | mlua::Error::WithContext { cause, .. }
        | mlua::Error::BadArgument { cause, .. } => is_memory_error(cause),
        _ => false,
    }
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
