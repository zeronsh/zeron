#![allow(clippy::missing_safety_doc)]

use std::{
    any::Any,
    cell::Cell,
    collections::HashMap,
    ffi::{CStr, c_char, c_void},
    ptr,
    sync::{
        Condvar, Mutex, OnceLock, RwLock,
        atomic::{AtomicBool, Ordering},
    },
};

use wasmtime::{
    AsContextMut, Caller, Config, Engine, Func, Instance, Linker, Memory, Module, Store,
    StoreContextMut, TypedFunc, Val,
};

#[rustfmt::skip]
mod imports;
mod special;

pub type Runtime = c_void;
pub type View = c_void;

pub struct Plugin {
    gate: Gate,
    store: Store<Guest>,
    view: Option<TypedFunc<u32, u32>>,
    service: Option<TypedFunc<u32, u32>>,
    entries: u32,
    runtime: u32,
    index: u32,
}

type KeptAndRoomsMade = (Vec<Box<dyn Any>>, Vec<u32>);

type HostAddress = usize;
type GuestRoom = (u32, u32);

pub struct Guest {
    handles: Vec<usize>,
    held: HashMap<usize, u32>,
    memory: Option<Memory>,
    instance: Option<Instance>,
    exports: HashMap<&'static str, Func>,
    alloc: Option<TypedFunc<(u32, u32), u32>>,
    free: Option<TypedFunc<u32, ()>>,
    plugin: *mut Plugin,
    index: u32,
    mirrors_of_what_zgx_lent: HashMap<HostAddress, GuestRoom>,
    lent_until_called_again: HashMap<u64, KeptAndRoomsMade>,
    shared_calls_without_free: HashMap<([u32; 8], u32, u32), usize>,
    map_word: u32,
    resolver_of_the_plugin: u32,
    resolved_by_the_plugin: HashMap<&'static [u8], u32>,
    wasi: wasmtime_wasi::p1::WasiP1Ctx,
}

// SAFETY: a plugin runs on one thread at a time, its `Gate` says which.
unsafe impl Send for Guest {}

impl Guest {
    pub(crate) fn hold(&mut self, host: usize) -> u32 {
        if host == 0 {
            return 0;
        }
        if let Some(&h) = self.held.get(&host) {
            return h;
        }
        self.handles.push(host);
        let h = self.handles.len() as u32;
        self.held.insert(host, h);
        h
    }

    pub(crate) fn host(&self, handle: u32) -> usize {
        match handle {
            0 => 0,
            h => self.handles.get(h as usize - 1).copied().unwrap_or(0),
        }
    }
}

static PLUGINS_BY_INDEX: RwLock<Vec<usize>> = RwLock::new(Vec::new());

thread_local! {
    static INNERMOST_CALL_INTO_ZGX: Cell<*mut c_void> = const { Cell::new(ptr::null_mut()) };
}

pub(crate) struct Inside(*mut c_void);

impl Inside {
    pub fn of(caller: &mut Caller<'_, Guest>) -> Self {
        Inside(caller as *mut Caller<'_, Guest> as *mut c_void)
    }

    pub fn run<R>(&self, f: impl FnOnce() -> R) -> R {
        let caller = self.0 as *mut Caller<'_, Guest>;
        // SAFETY: the plugin calling, live and this thread's.
        unsafe {
            let gate = &*ptr::addr_of!((*(*caller).data().plugin).gate);
            if gate.told.load(Ordering::Acquire) {
                let told = std::mem::take(&mut gate.lock().told);
                gate.told.store(false, Ordering::Release);
                deliver((*caller).as_context_mut(), told);
            }
        }
        let before = INNERMOST_CALL_INTO_ZGX.replace(self.0);
        let r = f();
        INNERMOST_CALL_INTO_ZGX.set(before);
        r
    }
}

#[derive(Default)]
pub(crate) struct Gate {
    held: Mutex<Held>,
    free: Condvar,
    told: AtomicBool,
}

#[derive(Default)]
struct Held {
    by: usize,
    depth: u32,
    told: Vec<ToldFromAnotherThread>,
}

struct ToldFromAnotherThread(&'static str, Vec<Val>);

// SAFETY: only numbers.
unsafe impl Send for ToldFromAnotherThread {}

thread_local! {
    static THREAD: u8 = const { 0 };
}

fn this_thread() -> usize {
    THREAD.with(|t| t as *const u8 as usize)
}

impl Gate {
    fn lock(&self) -> std::sync::MutexGuard<'_, Held> {
        self.held.lock().unwrap_or_else(|e| e.into_inner())
    }
}

pub(crate) unsafe fn enter(
    plugin: *mut Plugin,
    told: Option<(&'static str, &[Val])>,
) -> Option<Entered> {
    if plugin.is_null() {
        return None;
    }
    // SAFETY: the caller's: live; the gate is shared between threads.
    let gate = unsafe { &*ptr::addr_of!((*plugin).gate) };
    let me = this_thread();
    let mut held = gate.lock();
    loop {
        if held.by == me {
            held.depth += 1;
            break;
        }
        if held.by == 0 {
            held.by = me;
            held.depth = 1;
            break;
        }
        if let Some((name, args)) = told {
            held.told.push(ToldFromAnotherThread(name, args.to_vec()));
            gate.told.store(true, Ordering::Release);
            return None;
        }
        held = gate.free.wait(held).unwrap_or_else(|e| e.into_inner());
    }
    Some(Entered(plugin))
}

pub(crate) struct Entered(*mut Plugin);

impl Drop for Entered {
    fn drop(&mut self) {
        // SAFETY: live while entered.
        let gate = unsafe { &*ptr::addr_of!((*self.0).gate) };
        loop {
            let mut held = gate.lock();
            if held.depth > 1 {
                held.depth -= 1;
                return;
            }
            let told = std::mem::take(&mut held.told);
            gate.told.store(false, Ordering::Release);
            if told.is_empty() {
                held.by = 0;
                held.depth = 0;
                drop(held);
                gate.free.notify_all();
                return;
            }
            drop(held);
            // SAFETY: still this thread's, nothing of it running.
            unsafe { deliver(store(self.0), told) };
        }
    }
}

fn deliver(cx: StoreContextMut<'_, Guest>, told: Vec<ToldFromAnotherThread>) {
    let mut e = Edge::new(cx);
    for ToldFromAnotherThread(name, args) in told {
        e.call(name, &args, 0);
    }
}

pub(crate) unsafe fn store<'a>(plugin: *mut Plugin) -> StoreContextMut<'a, Guest> {
    let caller = INNERMOST_CALL_INTO_ZGX.get() as *mut Caller<'a, Guest>;
    // SAFETY: the caller's: `plugin` is live, and any call the thread names is still running below this.
    unsafe {
        if caller.is_null() || (*caller).data().plugin != plugin {
            (*plugin).store.as_context_mut()
        } else {
            (*caller).as_context_mut()
        }
    }
}

pub(crate) struct Edge<'a> {
    pub cx: StoreContextMut<'a, Guest>,
    pub base: *mut u8,
    pub keep: Vec<Box<dyn Any>>,
    pub kept: bool,
    made: Vec<u32>,
}

impl<'a> Edge<'a> {
    pub fn new(mut cx: StoreContextMut<'a, Guest>) -> Self {
        let base = match cx.data().memory {
            Some(m) => m.data_ptr(&mut cx),
            None => ptr::null_mut(),
        };
        Edge {
            cx,
            base,
            keep: Vec::new(),
            kept: false,
            made: Vec::new(),
        }
    }

    pub fn plugin(&self) -> *mut Plugin {
        self.cx.data().plugin
    }

    pub fn index(&self) -> u32 {
        self.cx.data().index
    }

    pub fn ptr(&self, at: u32) -> *mut c_void {
        if at == 0 {
            ptr::null_mut()
        } else {
            self.base.wrapping_add(at as usize) as *mut c_void
        }
    }

    pub fn handle(&self, h: u32) -> *mut c_void {
        self.cx.data().host(h) as *mut c_void
    }

    pub fn hold(&mut self, p: *const c_void) -> u32 {
        self.cx.data_mut().hold(p as usize)
    }

    pub unsafe fn rd<T: Copy>(&self, at: u32) -> T {
        // SAFETY: the caller's: `at` is in the plugin's memory, `size_of::<T>()` bytes on.
        unsafe { ptr::read_unaligned(self.base.add(at as usize) as *const T) }
    }

    pub unsafe fn wr<T: Copy>(&self, at: u32, v: T) {
        // SAFETY: as `rd`'s.
        unsafe { ptr::write_unaligned(self.base.add(at as usize) as *mut T, v) }
    }

    fn alloc(&mut self, size: usize, align: usize) -> u32 {
        let Some(alloc) = self.cx.data().alloc.clone() else {
            return 0;
        };
        let at = alloc
            .call(&mut self.cx, (size.max(1) as u32, align.max(1) as u32))
            .unwrap_or(0);
        if at != 0 {
            // SAFETY: `size` bytes the plugin just gave.
            unsafe { ptr::write_bytes(self.base.add(at as usize), 0, size) };
        }
        at
    }

    pub fn room(&mut self, key: *const c_void, size: usize, align: usize) -> u32 {
        if !self.kept {
            let at = self.alloc(size, align);
            if at != 0 {
                self.made.push(at);
            }
            return at;
        }
        if !key.is_null()
            && let Some(&(at, cap)) = self.cx.data().mirrors_of_what_zgx_lent.get(&(key as usize))
            && cap as usize >= size
        {
            // SAFETY: `cap` bytes the plugin gave.
            unsafe { ptr::write_bytes(self.base.add(at as usize), 0, size) };
            return at;
        }
        let at = self.alloc(size, align);
        if !key.is_null() && at != 0 {
            self.cx
                .data_mut()
                .mirrors_of_what_zgx_lent
                .insert(key as usize, (at, size as u32));
        }
        at
    }

    pub fn out(&mut self, p: *const c_void, len: usize, align: usize) -> u32 {
        if p.is_null() {
            return 0;
        }
        let at = self.room(p, len, align);
        if at != 0 && len > 0 {
            // SAFETY: `len` bytes each side.
            unsafe { ptr::copy_nonoverlapping(p as *const u8, self.base.add(at as usize), len) };
        }
        at
    }

    pub fn out_with<T>(
        &mut self,
        p: *const c_void,
        n: usize,
        size: u32,
        align: usize,
        f: impl Fn(&mut Edge<'a>, &T, u32),
    ) -> u32 {
        if p.is_null() {
            return 0;
        }
        let at = self.room(p, n * size as usize, align);
        if at == 0 {
            return 0;
        }
        for k in 0..n {
            // SAFETY: `n` `T`s at `p`, as the caller says.
            let v = unsafe { &*(p as *const T).add(k) };
            f(self, v, at + k as u32 * size);
        }
        at
    }

    pub fn array<T: 'static>(
        &mut self,
        g: u32,
        n: usize,
        size: u32,
        f: impl Fn(&mut Edge<'a>, u32) -> T,
    ) -> *mut c_void {
        if g == 0 {
            return ptr::null_mut();
        }
        let v: Vec<T> = (0..n).map(|k| f(self, g + k as u32 * size)).collect();
        self.keep_vec(v)
    }

    pub fn copy_out(&self, at: u32, to: *mut c_void, len: usize) {
        if at != 0 && !to.is_null() && len > 0 {
            // SAFETY: `len` bytes each side.
            unsafe { ptr::copy_nonoverlapping(self.base.add(at as usize), to as *mut u8, len) };
        }
    }

    pub fn keep<T: 'static>(&mut self, v: T) -> *mut c_void {
        let mut b = Box::new(v);
        let p = &mut *b as *mut T as *mut c_void;
        self.keep.push(b);
        p
    }

    pub fn keep_vec<T: 'static>(&mut self, mut v: Vec<T>) -> *mut c_void {
        if v.is_empty() {
            return ptr::NonNull::<T>::dangling().as_ptr() as *mut c_void;
        }
        let p = v.as_mut_ptr() as *mut c_void;
        self.keep.push(Box::new(v));
        p
    }

    pub fn call(&mut self, name: &'static str, args: &[Val], results: usize) -> Option<Val> {
        let f = match self.cx.data().exports.get(name) {
            Some(f) => *f,
            None => {
                let instance = self.cx.data().instance?;
                let Some(f) = instance.get_func(&mut self.cx, name) else {
                    eprintln!("zeron plugin: a plugin has no {name}");
                    return None;
                };
                self.cx.data_mut().exports.insert(name, f);
                f
            }
        };
        let mut out = [Val::I32(0)];
        match f.call(&mut self.cx, args, &mut out[..results]) {
            Ok(()) => Some(out[0]),
            Err(e) => {
                eprintln!("zeron plugin: a plugin's function failed: {e:?}");
                None
            }
        }
    }

    pub fn lend(&mut self, key: u64) {
        let kept = (
            std::mem::take(&mut self.keep),
            std::mem::take(&mut self.made),
        );
        if let Some((_, rooms)) = self.cx.data_mut().lent_until_called_again.insert(key, kept) {
            self.made = rooms;
        }
    }
}

impl Drop for Edge<'_> {
    fn drop(&mut self) {
        let Some(free) = self.cx.data().free.clone() else {
            return;
        };
        for at in std::mem::take(&mut self.made) {
            let _ = free.call(&mut self.cx, at);
        }
    }
}

pub(crate) struct Calls {
    pub plugin: *mut Plugin,
    pub fns: [u32; 8],
    pub data: u32,
    pub user: u32,
    pub free: u32,
}

impl Calls {
    pub fn make(
        plugin: *mut Plugin,
        fns: [u32; 8],
        data: u32,
        user: u32,
        free: u32,
    ) -> *mut c_void {
        Box::into_raw(Box::new(Calls {
            plugin,
            fns,
            data,
            user,
            free,
        })) as *mut c_void
    }

    pub fn shared(plugin: *mut Plugin, fns: [u32; 8], data: u32, user: u32) -> *mut c_void {
        if fns.iter().all(|f| *f == 0) {
            return ptr::null_mut();
        }
        // SAFETY: a live plugin's.
        let guest = unsafe { (*plugin).store.data_mut() };
        *guest
            .shared_calls_without_free
            .entry((fns, data, user))
            .or_insert_with(|| {
                Box::into_raw(Box::new(Calls {
                    plugin,
                    fns,
                    data,
                    user,
                    free: 0,
                })) as usize
            }) as *mut c_void
    }
}

pub(crate) unsafe extern "C" fn free_calls(data: *mut c_void, _: *mut c_void) {
    if data.is_null() {
        return;
    }
    // SAFETY: made by `Calls::make`, freed once (zgx's promise).
    let calls = unsafe { Box::from_raw(data as *mut Calls) };
    if calls.free != 0 {
        let args = [
            Val::I32(calls.free as i32),
            Val::I32(calls.data as i32),
            Val::I32(calls.user as i32),
        ];
        // SAFETY: the plugin is live while zgx holds its functions.
        let Some(_entered) = (unsafe { enter(calls.plugin, Some(("zgx_guest_zgx_free", &args))) })
        else {
            return;
        };
        // SAFETY: as above.
        let mut e = Edge::new(unsafe { store(calls.plugin) });
        e.call("zgx_guest_zgx_free", &args, 0);
    }
}

pub(crate) const PACKED: usize = 8;

pub(crate) fn packed(index: u32, f: u32, data: u32, user: u32) -> (u64, u64, u64) {
    (
        imports::ZGX_FN_RESOLVED,
        (index as u64) << 32 | f as u64,
        (data as u64) << 32 | user as u64,
    )
}

pub(crate) unsafe fn target<const K: usize>(
    data: *mut c_void,
    user: *mut c_void,
) -> (*mut Plugin, u32, u32, u32, u64) {
    if K == PACKED {
        let (d, u) = (data as u64, user as u64);
        let plugin = PLUGINS_BY_INDEX
            .read()
            .map_or(0, |p| p.get((d >> 32) as usize).copied().unwrap_or(0));
        return (
            plugin as *mut Plugin,
            d as u32,
            (u >> 32) as u32,
            u as u32,
            d,
        );
    }
    // SAFETY: made by `Calls`, as the caller says.
    let calls = unsafe { &*(data as *const Calls) };
    (
        calls.plugin,
        calls.fns[K],
        calls.data,
        calls.user,
        data as u64 ^ (K as u64) << 56,
    )
}

pub(crate) const RESOLVED_BY_THE_PLUGIN: u32 = u32::MAX;

pub(crate) fn set_resolver_of_the_plugin(guest: &mut Guest, resolve: u32) -> bool {
    if resolve == 0 || guest.resolver_of_the_plugin != 0 {
        return false;
    }
    guest.resolver_of_the_plugin = resolve;
    true
}

pub(crate) unsafe fn resolved<const K: usize>(
    plugin: *mut Plugin,
    f: u32,
    kind: &'static [u8],
) -> Option<u32> {
    if K != PACKED || f != RESOLVED_BY_THE_PLUGIN {
        return Some(f);
    }
    // SAFETY: the caller's: `plugin` is live while zgx holds its functions.
    let _entered = unsafe { enter(plugin, None) }?;
    // SAFETY: entered.
    let mut e = Edge::new(unsafe { store(plugin) });
    if let Some(&f) = e.cx.data().resolved_by_the_plugin.get(kind) {
        return (f != 0).then_some(f);
    }
    let resolver = e.cx.data().resolver_of_the_plugin;
    if resolver == 0 {
        e.cx.data_mut().resolved_by_the_plugin.insert(kind, 0);
        eprintln!(
            "zeron plugin: the plugin gave a resolved property function of kind {} but set no resolver",
            String::from_utf8_lossy(kind)
        );
        return None;
    }
    let name = e.out(kind.as_ptr() as *const c_void, kind.len(), 1);
    let f = e
        .call(
            "zgx_guest_zgx_fn_resolve",
            &[Val::I32(resolver as i32), Val::I32(name as i32)],
            1,
        )
        .and_then(|v| v.i32())
        .map_or(0, |f| f as u32);
    e.cx.data_mut().resolved_by_the_plugin.insert(kind, f);
    if f == 0 {
        eprintln!(
            "zeron plugin: the plugin's resolver gives no function of kind {}",
            String::from_utf8_lossy(kind)
        );
    }
    (f != 0).then_some(f)
}

unsafe extern "C" fn resolve_kind(kind: *const c_char) -> *const c_void {
    if kind.is_null() {
        return ptr::null();
    }
    // SAFETY: zgx's: a kind's name, a C string.
    imports::resolve(unsafe { CStr::from_ptr(kind) }.to_bytes())
}

fn resolve_property_functions_through_plugins() -> wasmtime::Result<()> {
    static REGISTERED: OnceLock<bool> = OnceLock::new();
    // SAFETY: a function zgx calls with a kind's name.
    let registered = *REGISTERED
        .get_or_init(|| unsafe { imports::ffi::zgx_fn_resolver(resolve_kind as *mut c_void) });
    if registered {
        Ok(())
    } else {
        Err(wasmtime::Error::msg(
            "zgx already had a resolver for property functions (zgx_fn_resolver keeps the first), so a plugin's handlers could never be called: load plugins in a process where nothing else sets one",
        ))
    }
}

fn engine() -> &'static Engine {
    static ENGINE: std::sync::OnceLock<Engine> = std::sync::OnceLock::new();
    ENGINE.get_or_init(|| {
        let mut config = Config::new();
        config.memory_may_move(false);
        Engine::new(&config).expect("Wasmtime's configuration")
    })
}

fn load(runtime: *const Runtime, wasm: &[u8]) -> wasmtime::Result<Box<Plugin>> {
    resolve_property_functions_through_plugins()?;
    let module = Module::new(engine(), wasm)?;
    let mut linker = Linker::new(engine());
    imports::link(&mut linker)?;
    odin_env(&mut linker)?;
    wasmtime_wasi::p1::add_to_linker_sync(&mut linker, |g: &mut Guest| &mut g.wasi)?;
    libm(&mut linker)?;
    linker.define_unknown_imports_as_traps(&module)?;
    let guest = Guest {
        handles: Vec::new(),
        held: HashMap::new(),
        memory: None,
        instance: None,
        exports: HashMap::new(),
        alloc: None,
        free: None,
        plugin: ptr::null_mut(),
        index: 0,
        mirrors_of_what_zgx_lent: HashMap::new(),
        lent_until_called_again: HashMap::new(),
        shared_calls_without_free: HashMap::new(),
        map_word: 0,
        resolver_of_the_plugin: 0,
        resolved_by_the_plugin: HashMap::new(),
        wasi: system()?,
    };
    let mut plugin = Box::new(Plugin {
        gate: Gate::default(),
        store: Store::new(engine(), guest),
        view: None,
        service: None,
        entries: 0,
        runtime: 0,
        index: 0,
    });
    let raw: *mut Plugin = &mut *plugin;
    let index = {
        let mut all = PLUGINS_BY_INDEX.write().unwrap_or_else(|e| e.into_inner());
        all.push(raw as usize);
        all.len() as u32 - 1
    };
    plugin.index = index;
    plugin.store.data_mut().plugin = raw;
    plugin.store.data_mut().index = index;
    let instance = linker.instantiate(&mut plugin.store, &module)?;
    let memory = instance
        .get_memory(&mut plugin.store, "memory")
        .ok_or_else(|| wasmtime::Error::msg("a plugin exports its memory"))?;
    let alloc = instance.get_typed_func::<(u32, u32), u32>(&mut plugin.store, "zgx_guest_alloc")?;
    let free = instance.get_typed_func::<u32, ()>(&mut plugin.store, "zgx_guest_free")?;
    let view = instance
        .get_typed_func::<u32, u32>(&mut plugin.store, "zgx_guest_view")
        .ok();
    let service = instance
        .get_typed_func::<u32, u32>(&mut plugin.store, "zgx_guest_service")
        .ok();
    let entries = instance
        .get_typed_func::<(), u32>(&mut plugin.store, "zgx_guest_entries")
        .ok();
    let g = plugin.store.data_mut();
    g.memory = Some(memory);
    g.instance = Some(instance);
    g.alloc = Some(alloc);
    g.free = Some(free);
    plugin.view = view;
    plugin.service = service;
    plugin.runtime = plugin.store.data_mut().hold(runtime as usize);
    let start = instance
        .get_func(&mut plugin.store, "_start")
        .ok_or_else(|| wasmtime::Error::msg("a plugin has a `main`"))?;
    let mut code = [Val::I32(0)];
    let returns = start.ty(&plugin.store).results().len().min(1);
    {
        // SAFETY: live, in its box.
        let _entered = unsafe { enter(raw, None) };
        // SAFETY: entered.
        match start.call(unsafe { &mut (*raw).store }, &[], &mut code[..returns]) {
            Ok(()) => {}
            Err(e)
                if e.downcast_ref::<wasmtime_wasi::I32Exit>()
                    .is_some_and(|exit| exit.0 == 0) => {}
            Err(e) => return Err(e),
        }
    }
    plugin.entries = match entries {
        Some(entries) => {
            // SAFETY: live, in its box.
            let _entered = unsafe { enter(raw, None) };
            // SAFETY: entered.
            entries.call(unsafe { &mut (*raw).store }, ())?
        }
        None => u32::from(plugin.view.is_some()),
    };
    match code[0].i32() {
        Some(0) | None => Ok(plugin),
        Some(n) => Err(wasmtime::Error::msg(format!(
            "the plugin's `main` ended with {n}"
        ))),
    }
}

fn system() -> wasmtime::Result<wasmtime_wasi::p1::WasiP1Ctx> {
    use wasmtime_wasi::{FsPerms, WasiCtxBuilder};
    let mut b = WasiCtxBuilder::new();
    b.inherit_stdio()
        .inherit_env()
        .arg("plugin")
        .inherit_network()
        .allow_ip_name_lookup(true);
    if cfg!(windows) {
        for drive in b'A'..=b'Z' {
            let root = format!("{}:\\", drive as char);
            if std::path::Path::new(&root).exists() {
                b.preopened_dir(&root, format!("{}:/", drive as char), FsPerms::ReadWrite)?;
            }
        }
    } else {
        b.preopened_dir("/", "/", FsPerms::ReadWrite)?;
    }
    Ok(b.build_p1())
}

fn libm(linker: &mut Linker<Guest>) -> wasmtime::Result<()> {
    macro_rules! one {
        ($($name:ident: $f:expr),* $(,)?) => {$(
            linker.func_wrap("env", stringify!($name), |x: f64| -> f64 { $f(x) })?;
            linker.func_wrap("env", concat!(stringify!($name), "f"), |x: f32| -> f32 { $f(x as f64) as f32 })?;
        )*};
    }
    macro_rules! two {
        ($($name:ident: $f:expr),* $(,)?) => {$(
            linker.func_wrap("env", stringify!($name), |x: f64, y: f64| -> f64 { $f(x, y) })?;
            linker.func_wrap("env", concat!(stringify!($name), "f"), |x: f32, y: f32| -> f32 { $f(x as f64, y as f64) as f32 })?;
        )*};
    }
    one!(
        sin: f64::sin, cos: f64::cos, tan: f64::tan, asin: f64::asin, acos: f64::acos, atan: f64::atan,
        sinh: f64::sinh, cosh: f64::cosh, tanh: f64::tanh, asinh: f64::asinh, acosh: f64::acosh, atanh: f64::atanh,
        exp: f64::exp, exp2: f64::exp2, expm1: f64::exp_m1, log: f64::ln, log2: f64::log2, log10: f64::log10,
        log1p: f64::ln_1p, sqrt: f64::sqrt, cbrt: f64::cbrt, floor: f64::floor, ceil: f64::ceil,
        trunc: f64::trunc, round: f64::round, fabs: f64::abs,
    );
    two!(pow: f64::powf, atan2: f64::atan2, fmod: |x: f64, y: f64| x % y, hypot: f64::hypot, fmin: f64::min, fmax: f64::max, copysign: f64::copysign);
    linker.func_wrap("env", "fma", |x: f64, y: f64, z: f64| x.mul_add(y, z))?;
    linker.func_wrap("env", "fmaf", |x: f32, y: f32, z: f32| x.mul_add(y, z))?;
    linker.func_wrap("env", "ldexp", |x: f64, e: i32| x * 2f64.powi(e))?;
    linker.func_wrap("env", "ldexpf", |x: f32, e: i32| x * 2f32.powi(e))?;
    Ok(())
}

fn odin_env(linker: &mut Linker<Guest>) -> wasmtime::Result<()> {
    let m = "odin_env";
    linker.func_wrap(m, "sin", |x: f64| x.sin())?;
    linker.func_wrap(m, "cos", |x: f64| x.cos())?;
    linker.func_wrap(m, "pow", |x: f64, p: f64| x.powf(p))?;
    linker.func_wrap(m, "fmuladd", |a: f64, b: f64, c: f64| a.mul_add(b, c))?;
    linker.func_wrap(m, "ln", |x: f64| x.ln())?;
    linker.func_wrap(m, "exp", |x: f64| x.exp())?;
    linker.func_wrap(m, "time_now", || {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos() as i64)
    })?;
    linker.func_wrap(m, "tick_now", || {
        static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
        START
            .get_or_init(std::time::Instant::now)
            .elapsed()
            .as_secs_f64()
            * 1000.0
    })?;
    linker.func_wrap(m, "time_sleep", |ms: u32| {
        std::thread::sleep(std::time::Duration::from_millis(ms as u64))
    })?;
    linker.func_wrap(m, "abort", || -> wasmtime::Result<()> {
        Err(wasmtime::Error::msg("the plugin aborted"))
    })?;
    linker.func_wrap(m, "trap", || -> wasmtime::Result<()> {
        Err(wasmtime::Error::msg("the plugin trapped"))
    })?;
    linker.func_wrap(m, "exit", |code: u32| -> wasmtime::Result<()> {
        Err(wasmtime::Error::msg(format!(
            "the plugin exited ({})",
            code as i32
        )))
    })?;
    linker.func_wrap(
        m,
        "write",
        |mut caller: Caller<'_, Guest>, _fd: u32, at: u32, len: u64| {
            let e = Edge::new(caller.as_context_mut());
            if at != 0 {
                // SAFETY: `len` bytes of the plugin's memory, as it says.
                let bytes =
                    unsafe { std::slice::from_raw_parts(e.base.add(at as usize), len as usize) };
                eprint!("{}", String::from_utf8_lossy(bytes));
            }
        },
    )?;
    linker.func_wrap(
        m,
        "rand_bytes",
        |mut caller: Caller<'_, Guest>, at: u32, len: u64| {
            let e = Edge::new(caller.as_context_mut());
            let mut seed = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0x9E37_79B9_7F4A_7C15, |d| d.as_nanos() as u64);
            for i in 0..len as u32 {
                seed = seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
                let mut z = seed;
                z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
                z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
                // SAFETY: `len` bytes of the plugin's memory, as it says.
                unsafe { e.wr(at + i, (z ^ (z >> 31)) as u8) };
            }
        },
    )?;
    Ok(())
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeron_plugin_load(
    runtime: *const Runtime,
    wasm: *const u8,
    len: usize,
) -> *mut Plugin {
    if wasm.is_null() {
        return ptr::null_mut();
    }
    // SAFETY: the caller's: `wasm` holds `len` bytes.
    let bytes = unsafe { std::slice::from_raw_parts(wasm, len) };
    match load(runtime, bytes) {
        Ok(plugin) => Box::into_raw(plugin),
        Err(e) => {
            eprintln!("zeron plugin: the plugin didn't load: {e:?}");
            ptr::null_mut()
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeron_plugin_view(plugin: *mut Plugin) -> *mut View {
    // SAFETY: the caller's.
    unsafe { entry(plugin, |p| p.view.clone(), "zgx_guest_view", "view") }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeron_plugin_service(plugin: *mut Plugin) -> *mut View {
    // SAFETY: the caller's.
    unsafe { entry(plugin, |p| p.service.clone(), "zgx_guest_service", "service") }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeron_plugin_entries(plugin: *mut Plugin) -> u32 {
    if plugin.is_null() {
        return 0;
    }
    // SAFETY: the caller's: `plugin` came from `zeron_plugin_load`; set once, at load.
    unsafe { (*plugin).entries }
}

unsafe fn entry(
    plugin: *mut Plugin,
    of: impl Fn(&Plugin) -> Option<TypedFunc<u32, u32>>,
    export: &str,
    what: &str,
) -> *mut View {
    // SAFETY: the caller's: `plugin` came from `zeron_plugin_load`.
    let Some(_entered) = (unsafe { enter(plugin, None) }) else {
        return ptr::null_mut();
    };
    // SAFETY: the caller's, and entered.
    let (f, runtime, store) = unsafe { (of(&*plugin), (*plugin).runtime, &mut (*plugin).store) };
    let Some(f) = f else {
        eprintln!("zeron plugin: the plugin exports no {export} (it imports no plugin/guest)");
        return ptr::null_mut();
    };
    match f.call(&mut *store, runtime) {
        Ok(h) => store.data().host(h) as *mut View,
        Err(e) => {
            eprintln!("zeron plugin: the plugin's {what} failed: {e:?}");
            ptr::null_mut()
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeron_plugin_free(plugin: *mut Plugin) {
    if plugin.is_null() {
        return;
    }
    // SAFETY: the caller's: once no other thread runs it; what it was told meanwhile goes unsaid.
    std::mem::forget(unsafe { enter(plugin, None) });
    // SAFETY: the caller's: it came from `zeron_plugin_load`, and nothing it gave zgx is still to be called.
    let plugin = unsafe { Box::from_raw(plugin) };
    if let Ok(mut all) = PLUGINS_BY_INDEX.write()
        && let Some(p) = all.get_mut(plugin.index as usize)
    {
        *p = 0;
    }
    for calls in plugin.store.data().shared_calls_without_free.values() {
        // SAFETY: made by `Calls::shared`, the plugin's alone.
        drop(unsafe { Box::from_raw(*calls as *mut Calls) });
    }
}
