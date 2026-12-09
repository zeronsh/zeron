use std::{
    cell::RefCell,
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

use sha2::{Digest, Sha256};

use super::live;

pub const BLOCKED: &[&str] = &[
    "terminal.start",
    "terminal.write",
    "terminal.command",
    "account.",
    "plugins.install",
    "plugins.update",
    "plugins.new",
    "plugins.remove",
    "plugins.setting_set",
    "plugins.set_off",
    "templates.use",
    "templates.create",
    "templates.duplicate",
    "templates.delete",
    "templates.import",
    "templates.export",
    "templates.update",
    "files.write",
    "files.create",
    "files.move",
    "files.delete",
    "files.open_external",
    "chat.send",
    "chat.respond",
    "chat.respond_child",
    "chat.queue",
    "chat.queue_edit",
    "chat.queue_finish",
    "chat.retry",
    "chat.remove_held",
    "chat.configure",
    "agents.install",
    "agents.set_key",
    "agents.add_key",
    "agents.rename",
    "agents.sign_in",
    "agents.sign_out",
    "agents.remove",
    "acp_registry.add",
    "acp_registry.add_own",
    "acp_registry.env_set",
    "home.run_action",
    "home.save_action",
    "sessions.delete",
    "sessions.remove_device",
    "projects.clone",
    "projects.delete",
    "github.disconnect",
    "github.forget",
    "engine.restart",
    "billing.checkout",
    "cloud.wake",
    "cloud.sleep",
    "cloud.retry",
    "cloud.set_machine",
    "orchestration.op",
    "orchestration.loads_wanted",
    "orchestration.progress_check",
    "orchestration.answer_ask",
    "orchestration.defer_ask",
    "orchestration.remove_later",
    "orchestration.remove_undo",
    "scratchpad.set_text",
    "scratchpad.set_shapes",
    "scratchpad.restore",
    "cloud.set_reach",
    "cloud.set_session_reach",
    "mcp.upsert",
    "mcp.set_enabled",
    "mcp.delete",
    "mcp.start_auth",
    "mcp.cancel_auth",
    "mcp.disconnect_auth",
    "mcp.resolve_request",
    "errors.set",
];

pub fn blocked(action: &str) -> bool {
    BLOCKED.iter().any(|b| if b.ends_with('.') { action.starts_with(b) } else { action == *b })
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Preview {
    pub id: String,
    pub name: String,
}

thread_local! {
    static NOW: RefCell<Option<Preview>> = const { RefCell::new(None) };
    static HEARD: RefCell<Vec<Box<dyn Fn(Option<&Preview>)>>> = RefCell::default();
    static TEMPLATE_TERMINALS: RefCell<Vec<(String, Option<String>)>> = RefCell::default();
}

static SAFE: AtomicBool = AtomicBool::new(false);
static TEMPLATE_RUNNING: AtomicBool = AtomicBool::new(false);

pub fn current() -> Option<Preview> {
    NOW.with(|n| n.borrow().clone())
}

pub fn set(preview: Option<Preview>) {
    let changed = NOW.with(|n| {
        let mut n = n.borrow_mut();
        let changed = *n != preview;
        *n = preview.clone();
        changed
    });
    if changed {
        HEARD.with(|h| h.borrow().iter().for_each(|f| f(preview.as_ref())));
    }
}

pub fn on_change(f: impl Fn(Option<&Preview>) + 'static) {
    HEARD.with(|h| h.borrow_mut().push(Box::new(f)));
}

pub fn set_template_running(on: bool) {
    TEMPLATE_RUNNING.store(on, Ordering::Relaxed);
}

pub struct Switch {
    from: Option<Preview>,
    going: Option<Preview>,
    template: bool,
}

thread_local! {
    static OWED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

pub fn reload_owed() -> bool {
    OWED.with(std::cell::Cell::get)
}

fn owe(owed: bool) {
    OWED.with(|o| o.set(owed));
}

pub const SWITCHING: &str = "window.switching";

thread_local! {
    static SWITCHING_NOW: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

pub fn switching() -> bool {
    SWITCHING_NOW.with(std::cell::Cell::get)
}

fn switching_now(on: bool) {
    SWITCHING_NOW.with(|s| s.set(on));
}

struct Switching;

impl Switching {
    fn on() -> Self {
        switching_now(true);
        Self
    }
}

impl Drop for Switching {
    fn drop(&mut self) {
        switching_now(false);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lay {
    ZeronsOwn,
    Next,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Finished {
    Settled,
    NotLaid,
    Failed { error: String, lifted: bool },
}

impl Switch {
    pub fn begin(going: Option<Preview>, template: bool) -> Self {
        if template {
            set_template_running(true);
        }
        let from = current();
        if from.is_none() {
            set(going.clone());
        }
        Self { from, going, template }
    }

    pub fn holds(&self) -> bool {
        match (&self.from, &self.going) {
            (Some(from), Some(going)) => from.id != going.id,
            (from, _) => from.is_some(),
        }
    }

    fn settled(&self) {
        if !self.template {
            set_template_running(false);
        }
    }

    pub async fn finish<F, Fut>(
        self,
        laid: bool,
        asked: bool,
        own_app: bool,
        host: &zgx_script::ScriptHost,
        held: impl FnOnce(&zgx_script::ScriptHost),
        lay: F,
    ) -> Finished
    where
        F: FnMut(Lay) -> Fut,
        Fut: std::future::Future<Output = bool>,
    {
        self.finish_with(laid, asked, own_app, host, held, lay, || {}).await
    }

    pub async fn finish_with<F, Fut>(
        self,
        laid: bool,
        asked: bool,
        own_app: bool,
        host: &zgx_script::ScriptHost,
        held: impl FnOnce(&zgx_script::ScriptHost),
        mut lay: F,
        mut before_reload: impl FnMut(),
    ) -> Finished
    where
        F: FnMut(Lay) -> Fut,
        Fut: std::future::Future<Output = bool>,
    {
        if !laid {
            return Finished::NotLaid;
        }
        if !self.holds() {
            held(host);
            if self.from.is_some() {
                set(self.going.clone());
            }
            if asked || reload_owed() {
                before_reload();
                if let Err(error) = host.reload() {
                    return Finished::Failed { error, lifted: false };
                }
                owe(false);
            }
            self.settled();
            return Finished::Settled;
        }
        let switching = Switching::on();
        let own_app = self.template && own_app;
        if own_app && !lay(Lay::ZeronsOwn).await {
            return Finished::NotLaid;
        }
        before_reload();
        let first = host.reload();
        let relaid = first.is_err() || !own_app || lay(Lay::Next).await;
        drop(switching);
        if let Err(error) = first {
            return Finished::Failed { error, lifted: false };
        }
        held(host);
        set(self.going.clone());
        host.drop_held_state();
        self.settled();
        before_reload();
        let finished = match host.reload() {
            Ok(()) if relaid => Finished::Settled,
            Ok(()) => Finished::Failed { error: "the template's files weren't laid again: Zeron's own loaded".into(), lifted: true },
            Err(error) => Finished::Failed { error, lifted: true },
        };
        owe(finished != Finished::Settled);
        finished
    }
}

pub fn refuse(action: &str) -> Result<(), String> {
    match current() {
        Some(p) if blocked(action) => {
            eprintln!("zeron-zgx: preview: {action} refused while {} isn't kept", p.id);
            Err(format!("{} is a preview. Keep it first, or go back to Zeron v3.", p.name))
        }
        _ => Ok(()),
    }
}

pub fn refuse_aloud(action: &str) -> bool {
    let Err(why) = refuse(action) else { return false };
    super::host_bar::notice(super::host_bar::Notice { title: why, body: String::new(), tone: super::host_bar::Tone::Neutral, action: None, stays: false });
    true
}

const REFUSED_BY_GUARD: &[&str] = &["plugin."];

const IS_A_PREVIEW: &str = " is a preview";

pub fn refused(error: &str) -> bool {
    current().is_some() && error.contains(IS_A_PREVIEW)
}

pub fn guard(kind: zgx_script::GuardKind, name: &str) -> Result<(), String> {
    use zgx_script::GuardKind as Kind;
    let Some(p) = current() else { return Ok(()) };
    let refused = || Err(format!("{}{IS_A_PREVIEW}. Keep it first, or go back to Zeron v3.", p.name));
    match kind {
        Kind::Clipboard | Kind::Dialog | Kind::File | Kind::Folder | Kind::Notification | Kind::Window => Ok(()),
        Kind::Action | Kind::AsyncAction | Kind::Function => match REFUSED_BY_GUARD.iter().any(|b| name.starts_with(b)) {
            true => refused(),
            false => Ok(()),
        },
        Kind::Term if crate::terminal::issued(name) => Ok(()),
        Kind::OpenLink | Kind::Web => {
            super::host_bar::links_need_keeping();
            refused()
        }
        _ => refused(),
    }
}

pub fn digest(template: &Path) -> String {
    let mut h = Sha256::new();
    for (rel, path) in live::files(template, |rel| !live::template_meta(rel) && !live::never_templated(rel)) {
        let Ok(bytes) = std::fs::read(&path) else { continue };
        h.update((rel.len() as u64).to_le_bytes());
        h.update(rel.as_bytes());
        h.update((bytes.len() as u64).to_le_bytes());
        h.update(&bytes);
    }
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

pub fn approvals_path() -> Option<PathBuf> {
    zgx_script::app_data_dir(crate::APP_ID).map(|d| d.join("template-trust").join("approvals.json"))
}

fn read_approvals(path: &Path) -> BTreeMap<String, String> {
    std::fs::read(path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

pub fn approved_at(path: &Path, id: &str, digest: &str) -> bool {
    !digest.is_empty() && read_approvals(path).get(id).is_some_and(|d| d == digest)
}

pub fn approve_at(path: &Path, id: &str, digest: &str) -> std::io::Result<()> {
    let mut all = read_approvals(path);
    all.insert(id.to_string(), digest.to_string());
    live::put(path, &serde_json::to_vec_pretty(&all).unwrap_or_default()).map(|_| ())
}

pub fn forget_at(path: &Path, id: &str) {
    let mut all = read_approvals(path);
    if all.remove(id).is_some() {
        let _ = live::put(path, &serde_json::to_vec_pretty(&all).unwrap_or_default());
    }
}

pub fn approve(id: &str, digest: &str) -> Result<(), String> {
    let path = approvals_path().ok_or("There's nowhere to keep it")?;
    approve_at(&path, id, digest).map_err(|e| format!("Couldn't keep it: {e}"))
}

pub fn trusted(templates: &Path, id: &str) -> bool {
    id == live::BUILTIN || approvals_path().is_some_and(|p| trusted_at(templates, id, &p))
}

pub fn judged(id: &str, copy: &Path, plain: bool) -> (bool, String) {
    let official = id != live::BUILTIN && plain && super::official::verified_at(&crate::ui_dir(), copy).is_some();
    (official, digest(copy))
}

pub fn judged_record() -> Option<PathBuf> {
    approvals_path().map(|p| p.with_file_name("laid-judged.json"))
}

pub fn kept(id: &str, digest: &str) -> bool {
    approvals_path().is_some_and(|p| approved_at(&p, id, digest))
}

pub fn trusted_at(templates: &Path, id: &str, approvals: &Path) -> bool {
    if id == live::BUILTIN {
        return true;
    }
    let dir = templates.join(id);
    super::official::verified(&dir).is_some() || approved_at(approvals, id, &digest(&dir))
}

fn safe_path() -> Option<PathBuf> {
    zgx_script::app_data_dir(crate::APP_ID).map(|d| d.join("template-trust").join("safe-mode"))
}

pub fn safe() -> bool {
    #[cfg(test)]
    if let Some(on) = TEST_SAFE.with(std::cell::Cell::get) {
        return on;
    }
    SAFE.load(Ordering::Relaxed)
}

#[cfg(test)]
thread_local! {
    static TEST_SAFE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

#[cfg(test)]
pub fn enter_safe_for_test(on: bool) {
    TEST_SAFE.with(|s| s.set(Some(on)));
}

pub fn read_at_launch() {
    let held = option_held();
    let crashed = crash_looping();
    let on = held || crashed || safe_path().is_some_and(|p| p.is_file());
    if held || crashed {
        let key = if cfg!(target_os = "macos") { "⌥ held at launch" } else { "Alt held at launch" };
        eprintln!("zeron-zgx: safe mode ({})", if held { key } else { "the template crashed Zeron twice" });
        let _ = write_safe(true);
        LAUNCH_REASON.store(if held { 1 } else { 2 }, Ordering::Relaxed);
    }
    SAFE.store(on, Ordering::Relaxed);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SafeReason {
    Held,
    Crashed,
}

static LAUNCH_REASON: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

pub fn take_safe_at_launch() -> Option<SafeReason> {
    match LAUNCH_REASON.swap(0, Ordering::Relaxed) {
        1 => Some(SafeReason::Held),
        2 => Some(SafeReason::Crashed),
        _ => None,
    }
}

fn write_safe(on: bool) -> std::io::Result<()> {
    let Some(path) = safe_path() else { return Ok(()) };
    if on {
        live::put(&path, b"on\n").map(|_| ())
    } else {
        match std::fs::remove_file(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }
}

pub fn enter_safe() {
    SAFE.store(true, Ordering::Relaxed);
    if let Err(error) = write_safe(true) {
        eprintln!("zeron-zgx: safe mode isn't remembered: {error}");
    }
    close_template_terminals();
}

pub fn leave_safe() {
    if SAFE.swap(false, Ordering::Relaxed) {
        let _ = write_safe(false);
    }
}

pub fn terminal_opened(id: &str, device: Option<String>) {
    if TEMPLATE_RUNNING.load(Ordering::Relaxed) && !id.is_empty() {
        TEMPLATE_TERMINALS.with(|t| t.borrow_mut().push((id.to_string(), device)));
    }
}

fn close_template_terminals() {
    let all = TEMPLATE_TERMINALS.with(|t| std::mem::take(&mut *t.borrow_mut()));
    for (id, device) in all {
        crate::engine::get().spawn(async move {
            let mut params = serde_json::json!({ "terminalId": id });
            if let Some(device) = device {
                params["targetDeviceId"] = serde_json::json!(device);
            }
            if let Err(error) = crate::engine::get().call("CloseTerminal", params).await {
                eprintln!("zeron-zgx: safe mode: a template's terminal didn't close: {error}");
            }
        });
    }
}

fn launches_path() -> Option<PathBuf> {
    zgx_script::app_data_dir(crate::APP_ID).map(|d| d.join("template-trust").join("launches"))
}

fn crash_looping() -> bool {
    launches_path()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|s| s.trim().parse::<u32>().ok())
        .is_some_and(|n| n >= 2)
}

pub fn launch_started(template: bool) {
    let Some(path) = launches_path() else { return };
    if !template {
        let _ = std::fs::remove_file(&path);
        return;
    }
    let n = std::fs::read_to_string(&path).ok().and_then(|s| s.trim().parse::<u32>().ok()).unwrap_or(0);
    let _ = live::put(&path, format!("{}\n", n + 1).as_bytes());
}

pub fn launch_settled() {
    if let Some(path) = launches_path() {
        let _ = std::fs::remove_file(path);
    }
}

#[cfg(target_os = "macos")]
fn option_held() -> bool {
    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGEventSourceFlagsState(state: i32) -> u64;
    }
    let flags = unsafe { CGEventSourceFlagsState(0) };
    flags & 0x0008_0000 != 0
}

#[cfg(windows)]
fn option_held() -> bool {
    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetAsyncKeyState(key: i32) -> i16;
    }
    const VK_MENU: i32 = 0x12;
    let down = unsafe { GetAsyncKeyState(VK_MENU) } < 0;
    down || std::env::var_os("ZERON_SAFE_MODE").is_some()
}

#[cfg(all(unix, not(target_os = "macos")))]
fn option_held() -> bool {
    std::env::var_os("ZERON_SAFE_MODE").is_some() || x11_alt_held()
}

#[cfg(all(unix, not(target_os = "macos")))]
fn x11_alt_held() -> bool {
    use std::ffi::{c_char, c_int, c_ulong, c_void};
    if std::env::var_os("DISPLAY").is_none() || std::env::var_os("WAYLAND_DISPLAY").is_some() {
        return false;
    }
    type Open = unsafe extern "C" fn(*const c_char) -> *mut c_void;
    type Close = unsafe extern "C" fn(*mut c_void) -> c_int;
    type Keymap = unsafe extern "C" fn(*mut c_void, *mut c_char) -> c_int;
    type Keycode = unsafe extern "C" fn(*mut c_void, c_ulong) -> u8;
    unsafe {
        let lib = libc::dlopen(c"libX11.so.6".as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL);
        if lib.is_null() {
            return false;
        }
        let symbol = |name: &std::ffi::CStr| libc::dlsym(lib, name.as_ptr());
        let (open, close, keymap, keycode) =
            (symbol(c"XOpenDisplay"), symbol(c"XCloseDisplay"), symbol(c"XQueryKeymap"), symbol(c"XKeysymToKeycode"));
        let held = if [open, close, keymap, keycode].iter().any(|s| s.is_null()) {
            false
        } else {
            let (open, close, keymap, keycode): (Open, Close, Keymap, Keycode) = (
                std::mem::transmute::<*mut c_void, Open>(open),
                std::mem::transmute::<*mut c_void, Close>(close),
                std::mem::transmute::<*mut c_void, Keymap>(keymap),
                std::mem::transmute::<*mut c_void, Keycode>(keycode),
            );
            let display = open(std::ptr::null());
            if display.is_null() {
                false
            } else {
                let mut keys = [0 as c_char; 32];
                keymap(display, keys.as_mut_ptr());
                let down = [0xffe9_u64, 0xffea].iter().any(|&sym| {
                    let code = keycode(display, sym as c_ulong) as usize;
                    code != 0 && (keys[code / 8] as u8) & (1 << (code % 8)) != 0
                });
                close(display);
                down
            }
        };
        libc::dlclose(lib);
        held
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("zgx-preview-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write(dir: &Path, rel: &str, text: &str) {
        let path = dir.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    const ASKING: &str = r#"ui.every(16, function()
	ui.invoke("turn", 1)
	pcall(ui.invoke, "plugin.x.run", 1)
end)
local function own()
	ui.every(16, function()
		ui.invoke("window_turn", 1)
		pcall(ui.invoke, "plugin.x.run", 1)
	end)
	return ui.text { "its own" }
end
ui.window { id = "own", open = ui.state("own_open", true), title = "Own", own() }
ui.call("slow", 1):after(function()
	ui.invoke("answered_late", 1)
	pcall(ui.invoke, "plugin.x.run", 1)
end)
ui.on_cleanup(function()
	pcall(ui.invoke, "plugin.x.run", 1)
end)
local shared = ui.state("shared_n", 0)
ui.effect(function()
	if shared:get() > 0 then
		ui.invoke("old_followed", 1)
		pcall(ui.invoke, "plugin.x.run", 1)
	end
end)
return ui.column {
	ui.text { "asking" },
	ui.text { function()
		if shared:get() > 0 then
			pcall(ui.invoke, "plugin.x.run", 1)
		end
		return "bound " .. shared:get()
	end },
}"#;
    const NEXT_OWN: &str = r#"ui.invoke("loaded", 1)
local loads = ui.state("next_loads", 0)
loads:set(loads:peek() + 1)
ui.state("shared_n", 0):set(loads:peek())
local width = ui.persist("width", 1)
ui.state("width_read", 0):set(width:peek())
pcall(ui.invoke, "plugin.x.load", 1)
ui.command { id = "widen", title = "Widen", run = function() width:set(width:peek() + 1) end }
return ui.column { ui.text { "next" } }"#;
    const NEXT: &str = concat!(
        r#"local asked, switching = pcall(ui.call_sync, "window.switching", nil)
if asked and switching == true then return ui.column {} end
"#,
        r#"ui.invoke("loaded", 1)
local loads = ui.state("next_loads", 0)
loads:set(loads:peek() + 1)
ui.state("shared_n", 0):set(loads:peek())
local width = ui.persist("width", 1)
ui.state("width_read", 0):set(width:peek())
pcall(ui.invoke, "plugin.x.load", 1)
ui.command { id = "widen", title = "Widen", run = function() width:set(width:peek() + 1) end }
return ui.column { ui.text { "next" } }"#
    );
    const NEXT_FAILING: &str = r#"ui.state("shared_n", 0):set(7)
error("fails as it loads")"#;
    const QUIET: &str = r#"return ui.column { ui.text { "quiet" } }"#;
    const BROKEN: &str = "return ui.column {";

    fn now<T>(f: impl std::future::Future<Output = T>) -> T {
        let mut f = std::pin::pin!(f);
        match f.as_mut().poll(&mut std::task::Context::from_waker(std::task::Waker::noop())) {
            std::task::Poll::Ready(v) => v,
            std::task::Poll::Pending => panic!("not ready"),
        }
    }

    struct Window {
        app: zgx_script::testing::TestApp,
        file: PathBuf,
        counts: std::rc::Rc<std::cell::RefCell<std::collections::BTreeMap<&'static str, u32>>>,
        slow: std::rc::Rc<std::cell::RefCell<Vec<zgx::task::LatestSender<()>>>>,
        laid: std::rc::Rc<std::cell::RefCell<Vec<Lay>>>,
    }

    impl Window {
        fn new(name: &str) -> Self {
            let at = dir(name);
            let file = at.join("app.luau");
            std::fs::write(&file, ASKING).unwrap();
            let counts: std::rc::Rc<std::cell::RefCell<std::collections::BTreeMap<&'static str, u32>>> = Default::default();
            let slow: std::rc::Rc<std::cell::RefCell<Vec<zgx::task::LatestSender<()>>>> = Default::default();
            let (c, w) = (counts.clone(), slow.clone());
            let (entry, storage) = (file.clone(), at.join("storage"));
            let app = zgx_script::testing::TestApp::new(move |runtime| {
                let host = zgx_script::ScriptHost::new(runtime, &entry).storage(storage);
                let refused = c.clone();
                host.guard(move |kind, name| {
                    let said = guard(kind, name);
                    if said.is_err() {
                        *refused.borrow_mut().entry("refused").or_default() += 1;
                    }
                    said
                });
                host.function(SWITCHING, |_| zgx_script::Value::Bool(switching()));
                for name in ["turn", "window_turn", "answered_late", "old_followed", "loaded", "plugin.x.run", "plugin.x.load"] {
                    let c = c.clone();
                    host.action(name, move |_| *c.borrow_mut().entry(name).or_default() += 1);
                }
                let w = w.clone();
                host.async_action("slow", move |_| {
                    let (tell, mut heard) = zgx::task::latest::<()>();
                    w.borrow_mut().push(tell);
                    async move {
                        heard.recv().await;
                        Ok(zgx_script::Value::Nil)
                    }
                });
                host
            });
            Self { app, file, counts, slow, laid: Default::default() }
        }

        fn count(&self, name: &str) -> u32 {
            self.counts.borrow().get(name).copied().unwrap_or(0)
        }

        fn run(&self) -> (u32, u32) {
            let (turns, answered) = (self.count("turn") + self.count("window_turn"), self.count("plugin.x.run"));
            self.app.frames(6);
            (self.count("turn") + self.count("window_turn") - turns, self.count("plugin.x.run") - answered)
        }

        fn lay(&self, code: &str) {
            std::fs::write(&self.file, code).unwrap();
        }

        fn finish(&self, switch: Switch, laid: bool, asked: bool, next: &'static str, held: impl FnOnce(&zgx_script::ScriptHost)) -> Finished {
            let (file, record, watch) = (self.file.clone(), self.laid.clone(), self.app.host.clone());
            let own_app = !next.starts_with("local asked, switching = pcall(ui.call_sync") && next != QUIET;
            let finished = now(switch.finish(laid, asked, own_app, &self.app.host, held, move |which| {
                record.borrow_mut().push(which);
                std::fs::write(&file, if which == Lay::ZeronsOwn { QUIET } else { next }).unwrap();
                watch.reload_if_changed();
                std::future::ready(true)
            }));
            assert!(!self.switching(), "not left changing hands: {finished:?}");
            finished
        }

        fn state(&self, name: &str) -> String {
            self.app.host.states().into_iter().find(|(n, _)| n.ends_with(name)).map(|(_, v)| v.to_json()).unwrap_or_default()
        }

        fn switching(&self) -> bool {
            switching()
        }

        fn keeps_its_width(&self) -> bool {
            let before: u32 = self.state("width_read").parse().unwrap_or(0);
            assert!(self.app.host.run_command("widen"));
            self.app.frames(2);
            self.app.host.save();
            self.app.host.reload().unwrap();
            self.app.frames(2);
            self.state("width_read").parse::<u32>().unwrap_or(0) == before + 1
        }

        fn preview_is_gone_unless(&self, still: bool) {
            if still {
                let answered = self.count("plugin.x.run");
                self.app.frames(6);
                assert_eq!(self.count("plugin.x.run"), answered);
            } else {
                self.preview_is_gone();
            }
        }

        fn preview_is_gone(&self) {
            for tell in self.slow.borrow_mut().drain(..) {
                tell.send(());
            }
            let turns = self.count("turn") + self.count("window_turn");
            self.app.frames(6);
            assert_eq!(self.count("turn") + self.count("window_turn"), turns, "nothing of the preview runs once it's replaced");
            assert_eq!(self.count("answered_late"), 0, "nor does its call's answer reach it");
        }
    }

    fn named(id: &str) -> Preview {
        Preview { id: id.into(), name: id.into() }
    }

    const DROP: fn(&zgx_script::ScriptHost) = |h| h.drop_held_state();
    const KEEP: fn(&zgx_script::ScriptHost) = |h| drop(h.keep_held_state());

    #[test]
    fn a_template_switch_settles_in_order() {
        let mut window = Window::new("switch-order");
        let failed = |f: &Finished, was: bool| matches!(f, Finished::Failed { lifted, .. } if *lifted == was);
        set(Some(named("a")));
        let (turns, answered) = window.run();
        assert!(turns > 0 && answered == 0, "a preview's: {turns} turns, {answered} answered");
        assert!(window.count("window_turn") > 0 && window.slow.borrow().len() == 1, "its window's timer runs, and its call is out");

        let switch = Switch::begin(None, false);
        assert_eq!(window.run().1, 0, "while the files are laid");
        assert!(switch.holds());
        assert_eq!(window.finish(switch, false, false, QUIET, DROP), Finished::NotLaid);
        assert_eq!((window.run().1, current()), (0, Some(named("a"))));

        window.lay(BROKEN);
        let f = window.finish(Switch::begin(None, false), true, true, QUIET, DROP);
        assert!(failed(&f, false), "{f:?}");
        let (turns, answered) = window.run();
        assert!(turns > 0 && answered == 0, "still mounted: {turns} turns, {answered} answered");
        assert_eq!(current(), Some(named("a")));

        let f = window.finish(Switch::begin(None, false), true, false, QUIET, DROP);
        assert!(failed(&f, false), "a switch from a preview always reloads: {f:?}");
        assert_eq!((window.run().1, current()), (0, Some(named("a"))));

        let f = window.finish(Switch::begin(Some(named("b")), true), true, true, QUIET, DROP);
        assert!(failed(&f, false), "{f:?}");
        assert_eq!((window.run().1, current()), (0, Some(named("a"))));

        window.lay(NEXT);
        window.app.frames(1);
        assert!(window.app.tree().contains("\"asking\"") && !window.app.tree().contains("\"next\""));
        let (loads, refused) = (window.count("loaded"), window.count("refused"));
        assert_eq!(window.finish(Switch::begin(None, false), true, true, QUIET, DROP), Finished::Settled);
        assert_eq!(current(), None);
        assert_eq!(window.count("loaded"), loads + 1, "Zeron's own ran once: its load under the preview loaded nothing");
        assert_eq!(window.count("refused"), refused, "nothing of it refused, so nothing said of it");
        assert_eq!(window.count("plugin.x.load"), 1, "answered as itself");
        assert_eq!((window.count("old_followed"), window.count("plugin.x.run")), (0, 0), "the preview's effects had nothing to follow, nor anything answered");
        window.app.frames(1);
        assert!(window.app.tree().contains("\"next\"") && !window.app.tree().contains("\"asking\""), "the next frame is Zeron's own");
        let refused = window.count("refused");
        window.preview_is_gone();
        assert_eq!(window.count("refused"), refused, "Zeron's own is refused nothing");
        assert!(window.keeps_its_width(), "what Zeron's own keeps is kept: {}", window.state("width_read"));
        assert!(window.laid.borrow().is_empty(), "laid nothing else");

        window.lay(ASKING);
        let switch = Switch::begin(Some(named("c")), true);
        assert!(!switch.holds());
        assert_eq!(window.finish(switch, true, true, ASKING, DROP), Finished::Settled);
        assert_eq!(current(), Some(named("c")));
        let (turns, answered) = window.run();
        assert!(turns > 0 && answered == 0);

        window.lay(NEXT);
        let (loads, answers) = (window.count("loaded"), window.count("plugin.x.load"));
        assert_eq!(window.finish(Switch::begin(Some(named("d")), true), true, true, NEXT, DROP), Finished::Settled);
        assert_eq!((current(), window.count("loaded"), window.count("plugin.x.load")), (Some(named("d")), loads + 1, answers));

        let switch = Switch::begin(None, true);
        assert!(switch.holds());
        assert_eq!(window.finish(switch, true, false, NEXT, KEEP), Finished::Settled);
        assert_eq!((current(), window.count("loaded"), window.count("plugin.x.load")), (None, loads + 2, answers + 1));
        assert!(window.keeps_its_width(), "what the kept one keeps is kept: {}", window.state("width_read"));
        assert_eq!(window.count("plugin.x.run"), 0, "no ask of a preview's was ever answered");
        set(None);
    }

    #[test]
    fn a_preview_s_effects_on_what_the_next_load_sets_stay_gated() {
        for (going, held) in [(Some(named("b")), DROP), (None, KEEP), (None, DROP)] {
            let window = Window::new("follows");
            set(Some(named("a")));
            window.app.frames(4);
            window.lay(NEXT_OWN);
            assert_eq!(window.finish(Switch::begin(going.clone(), true), true, true, NEXT_OWN, held), Finished::Settled);
            assert_eq!(window.count("plugin.x.run"), 0, "{going:?}: nothing it asked was answered");
            assert_eq!(window.count("old_followed"), 0, "{going:?}: Zeron's own, under the preview, moved nothing");
            assert_eq!(window.laid.borrow().clone(), vec![Lay::ZeronsOwn, Lay::Next]);
            assert_eq!(window.count("plugin.x.load"), if going.is_some() { 0 } else { 1 }, "{going:?}");
            window.preview_is_gone_unless(going.is_some());
            assert_eq!(window.count("plugin.x.run"), 0);
            set(None);
        }
    }

    #[test]
    fn zeron_s_own_app_loads_nothing_while_the_window_changes_hands() {
        let entry = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("ui/app.luau");
        let asked: std::rc::Rc<std::cell::Cell<u32>> = Default::default();
        let a = asked.clone();
        set(Some(named("a")));
        switching_now(true);
        let mut app = zgx_script::testing::TestApp::new(move |runtime| {
            let host = zgx_script::ScriptHost::new(runtime, &entry);
            host.guard(move |kind, name| {
                if name != SWITCHING {
                    a.set(a.get() + 1);
                }
                guard(kind, name)
            });
            host.shared("window", "main");
            host.function(SWITCHING, |_| zgx_script::Value::Bool(switching()));
            host
        });
        app.frames(4);
        switching_now(false);
        assert_eq!(app.error(), None);
        assert_eq!(asked.get(), 0, "asked for nothing");
        assert!(!app.tree().contains("\"text\""), "built nothing: {}", app.tree());
        set(None);
    }

    #[test]
    fn what_a_preview_saves_as_it_goes_isn_t_kept_with_the_next() {
        const SAVES_AS_IT_GOES: &str = r#"local leak = ui.persist("leak", "none")
local shared = ui.state("shared_n", 0)
ui.effect(function()
	if shared:get() > 0 then
		leak:set("from the first preview")
	end
end)
return ui.column { ui.text { "first" } }"#;
        let window = Window::new("saves-as-it-goes");
        set(Some(named("a")));
        window.lay(SAVES_AS_IT_GOES);
        window.app.host.reload().unwrap();
        window.app.frames(2);
        window.lay(NEXT_OWN);
        assert_eq!(window.finish(Switch::begin(Some(named("b")), true), true, true, NEXT_OWN, DROP), Finished::Settled);
        assert_eq!(window.finish(Switch::begin(None, true), true, false, NEXT_OWN, KEEP), Finished::Settled);
        window.app.host.save();
        let storage = window.file.parent().unwrap().join("storage");
        let saved = files_under(&storage).iter().any(|f| std::fs::read_to_string(f).is_ok_and(|t| t.contains("from the first preview")));
        assert!(!saved, "kept with the next");
        set(None);
    }

    #[test]
    fn a_script_s_word_on_switching_changes_nothing() {
        const SAYS_SWITCHING: &str = r#"ui.shared("window.switching", true):set(true)
return ui.column { ui.text { "says switching" } }"#;
        let mut window = Window::new("says-switching");
        set(None);
        window.lay(SAYS_SWITCHING);
        window.app.host.reload().unwrap();
        window.app.frames(2);
        window.lay(NEXT);
        assert_eq!(window.finish(Switch::begin(None, false), true, true, QUIET, DROP), Finished::Settled);
        window.app.frames(1);
        assert_eq!(window.count("loaded"), 1);
        assert!(window.app.tree().contains("\"next\""), "{}", window.app.tree());
    }

    #[test]
    fn a_switch_s_files_are_gated_as_they_land() {
        const LANDING: &str = concat!(
            r#"local asked, switching = pcall(ui.call_sync, "window.switching", nil)
if asked and switching == true then return ui.column {} end
"#,
            r#"pcall(ui.invoke, "plugin.x.run", 1)
ui.every(16, function() pcall(ui.invoke, "plugin.x.run", 1) end)
return ui.column { ui.text { "landing" } }"#
        );
        const LANDING_OWN: &str = r#"pcall(ui.invoke, "plugin.x.run", 1)
ui.every(16, function() pcall(ui.invoke, "plugin.x.run", 1) end)
return ui.column { ui.text { "landing, its own app" } }"#;
        let window = Window::new("landing");
        let answered = || window.count("plugin.x.run");
        let watched = |code: &str| {
            window.lay(code);
            window.app.host.reload_if_changed();
            window.app.frames(4);
        };
        let plugin_reload = || {
            let _ = window.app.host.reload();
            window.app.frames(4);
        };
        let start = |code: &str, preview: Option<Preview>| {
            set(preview);
            window.lay(code);
            window.app.host.reload().unwrap();
            window.app.frames(2);
        };

        start(QUIET, None);
        let n = answered();
        let switch = Switch::begin(Some(named("b")), true);
        watched(LANDING);
        assert_eq!(answered(), n, "none → preview: its files as they land");
        assert_eq!(window.finish(switch, true, true, LANDING, DROP), Finished::Settled);
        window.app.frames(4);
        assert_eq!(answered(), n);
        start(QUIET, None);
        let switch = Switch::begin(Some(named("b")), true);
        window.lay(BROKEN);
        assert!(matches!(window.finish(switch, true, true, BROKEN, DROP), Finished::Failed { lifted: false, .. }));
        assert_eq!(current(), Some(named("b")), "its files are what a next load loads");
        watched(LANDING);
        plugin_reload();
        assert_eq!(answered(), n, "none → preview, failed: edited, and a plugin's reload");
        start(QUIET, None);
        let switch = Switch::begin(Some(named("b")), true);
        watched(LANDING);
        assert_eq!(window.finish(switch, false, true, LANDING, DROP), Finished::NotLaid);
        watched(LANDING);
        plugin_reload();
        assert_eq!((answered(), current()), (n, Some(named("b"))), "none → preview, laid in part");

        start(QUIET, Some(named("a")));
        let switch = Switch::begin(Some(named("b")), true);
        watched(LANDING);
        assert_eq!(answered(), n, "preview → preview: as its files land");
        assert_eq!(window.finish(switch, true, true, LANDING, DROP), Finished::Settled);
        plugin_reload();
        assert_eq!((answered(), current()), (n, Some(named("b"))));

        for (code, template) in [(LANDING, false), (LANDING_OWN, true)] {
            start(QUIET, Some(named("a")));
            let n = answered();
            let switch = Switch::begin(None, template);
            watched(code);
            assert_eq!(answered(), n, "preview → {template}: as its files land");
            assert_eq!(window.finish(switch, true, true, code, KEEP), Finished::Settled);
            assert_eq!(current(), None);
            let before = answered();
            window.app.frames(4);
            assert!(answered() > before, "what comes next, as itself, is answered");
            let _ = answered();
        }

        start(QUIET, None);
        let _ = n;
        let switch = Switch::begin(None, false);
        let before = answered();
        watched(LANDING);
        assert!(answered() > before, "trusted → trusted");
        assert_eq!(window.finish(switch, true, true, LANDING, DROP), Finished::Settled);
        set(None);
    }

    #[test]
    fn a_load_that_moves_states_then_fails_leaves_the_preview_gated() {
        for kept in [false, true] {
            let window = Window::new(&format!("moves-then-fails-{kept}"));
            set(Some(named("a")));
            window.app.frames(4);
            window.lay(NEXT_FAILING);
            let going = (!kept).then(|| named("b"));
            let going_was = going.clone();
            let f = window.finish(Switch::begin(going, true), true, true, NEXT_FAILING, if kept { KEEP } else { DROP });
            assert_eq!(window.count("plugin.x.run"), 0, "kept {kept}: nothing asked was answered");
            assert!(matches!(f, Finished::Failed { lifted: true, .. }), "{f:?}");
            assert_eq!((current(), window.count("old_followed"), window.laid.borrow().clone()), (going_was, 0, vec![Lay::ZeronsOwn, Lay::Next]));
            assert!(reload_owed());
            window.preview_is_gone();
            set(None);
        }
    }

    #[test]
    fn a_kept_template_asking_as_it_loads_runs() {
        const ASKS_AT_LOAD: &str = r#"ui.invoke("plugin.x.run", 1)
return ui.column { ui.text { "asks at load" } }"#;
        let window = Window::new("asks-at-load");
        set(Some(named("a")));
        window.app.frames(2);
        window.lay(ASKS_AT_LOAD);
        let f = window.finish(Switch::begin(Some(named("b")), true), true, true, ASKS_AT_LOAD, DROP);
        assert!(matches!(f, Finished::Failed { lifted: true, .. }), "{f:?}");
        assert_eq!(current(), Some(named("b")), "its load, under its own preview, fails");
        window.laid.borrow_mut().clear();
        assert_eq!(window.finish(Switch::begin(None, true), true, true, ASKS_AT_LOAD, KEEP), Finished::Settled);
        assert_eq!((current(), window.count("plugin.x.run"), window.laid.borrow().clone()), (None, 1, vec![Lay::ZeronsOwn, Lay::Next]));
        set(None);
    }

    #[test]
    fn a_second_load_that_fails_is_said() {
        const FAILS_AS_ITSELF: &str = r#"if pcall(ui.invoke, "plugin.x.load", 1) then error("fails as itself") end
return ui.column { ui.text { "loaded under the preview" } }"#;
        let mut window = Window::new("second-fails");
        set(Some(named("a")));
        window.app.frames(2);
        window.lay(FAILS_AS_ITSELF);
        let f = window.finish(Switch::begin(None, false), true, true, QUIET, DROP);
        assert!(matches!(&f, Finished::Failed { lifted: true, error } if error.contains("fails as itself")), "{f:?}");
        assert_eq!(current(), None);
        window.app.frames(1);
        assert!(window.app.tree().contains("loaded under the preview"));
        window.preview_is_gone();
        assert!(reload_owed());
        window.lay(NEXT);
        assert_eq!(window.finish(Switch::begin(None, false), true, false, QUIET, DROP), Finished::Settled);
        window.app.frames(1);
        assert!(window.app.tree().contains("\"next\"") && !reload_owed(), "{}", window.app.tree());
        set(None);
    }

    fn block_on<T>(future: impl std::future::Future<Output = T>) -> T {
        struct Unpark(std::thread::Thread);
        impl std::task::Wake for Unpark {
            fn wake(self: std::sync::Arc<Self>) {
                self.0.unpark();
            }
        }
        let waker = std::task::Waker::from(std::sync::Arc::new(Unpark(std::thread::current())));
        let mut cx = std::task::Context::from_waker(&waker);
        let mut future = std::pin::pin!(future);
        loop {
            if let std::task::Poll::Ready(v) = future.as_mut().poll(&mut cx) {
                return v;
            }
            std::thread::park_timeout(std::time::Duration::from_millis(20));
        }
    }

    const ZERONS_APP: &str = concat!(
        r#"local asked, switching = pcall(ui.call_sync, "window.switching", nil)
if asked and switching == true then return ui.column {} end
"#,
        r#"return ui.column { ui.text { "zeron's own" } }"#
    );
    const ITS_APP: &str = r#"pcall(ui.invoke, "plugin.x.run", 1)
ui.every(16, function() pcall(ui.invoke, "plugin.x.run", 1) end)
return ui.column { ui.text { "its app" } }"#;

    struct Laying {
        root: PathBuf,
        laid: std::cell::RefCell<live::Laid>,
        trust: std::cell::RefCell<Option<live::Judged>>,
        overlay: std::cell::RefCell<live::Overlay>,
        app: zgx_script::testing::TestApp,
        answered: std::rc::Rc<std::cell::Cell<u32>>,
    }

    impl Laying {
        fn new(name: &str) -> Self {
            let root = dir(name).join("templates");
            write(&root.join(live::ZERON), "app.luau", ZERONS_APP);
            write(&root.join(live::ZERON), "screens/shell/sidebar.luau", "return {}");
            let (laid, trust, overlay) = (std::cell::RefCell::default(), std::cell::RefCell::default(), std::cell::RefCell::default());
            block_on(super::super::lay_down(&root, live::BUILTIN.into(), None, std::collections::BTreeSet::new(), false, Self::laid_as(live::BUILTIN), None, &laid, &trust, &overlay)).unwrap();
            let entry = root.join(live::LIVE).join("app.luau");
            let answered = std::rc::Rc::new(std::cell::Cell::new(0));
            let a = answered.clone();
            let app = zgx_script::testing::TestApp::new(move |runtime| {
                let host = zgx_script::ScriptHost::new(runtime, &entry);
                host.guard(guard);
                host.function(SWITCHING, |_| zgx_script::Value::Bool(switching()));
                host.action("plugin.x.run", move |_| a.set(a.get() + 1));
                host.action("plugin.k.run", |_| {});
                host
            });
            Self { root, laid, trust, overlay, app, answered }
        }

        fn laid_as(id: &str) -> live::Laid {
            live::Laid { id: id.into(), ui_stamp: "ui".into(), ..Default::default() }
        }

        fn lay(&self, id: &str) -> bool {
            let copy = (id != live::BUILTIN).then(|| live::snapshot(&self.root, id).unwrap().0);
            self.lay_from(id, copy)
        }

        fn lay_from(&self, id: &str, copy: Option<PathBuf>) -> bool {
            block_on(super::super::lay_down(&self.root, id.into(), copy, std::collections::BTreeSet::new(), false, Self::laid_as(id), None, &self.laid, &self.trust, &self.overlay)).is_ok()
        }

        fn template(&self, id: &str, across: bool) {
            self.template_of(id, ITS_APP, across);
        }

        fn template_of(&self, id: &str, app: &str, across: bool) {
            write(&self.root.join(id), "zeron-template.json", &format!(r#"{{"id":"{id}","name":"{id}"}}"#));
            write(&self.root.join(id), "app.luau", app);
            if across {
                write(&self.root.join(id), "screens/shell/sidebar.luau/x.luau", "-- across Zeron's");
            }
        }

        fn live_app(&self) -> String {
            std::fs::read_to_string(self.root.join(live::LIVE).join("app.luau")).unwrap()
        }
    }

    #[test]
    fn a_lay_down_that_fails_partway_is_laid_again() {
        let mut w = Laying::new("partway");
        set(None);
        w.app.frames(2);
        w.template("b", true);
        let switch = Switch::begin(Some(named("b")), true);
        assert!(!w.lay("b"), "fails across Zeron's file");
        assert_eq!(*w.laid.borrow(), live::Laid::default(), "unknown, not Zeron's own");
        assert_eq!(w.live_app(), ITS_APP, "its app was written");
        assert_eq!(now(switch.finish(false, true, false, &w.app.host, DROP, |_| std::future::ready(false))), Finished::NotLaid);
        w.app.host.reload_if_changed();
        w.app.frames(4);
        assert_eq!(w.answered.get(), 0, "under its preview");

        let want = Laying::laid_as(live::BUILTIN);
        assert_ne!(*w.laid.borrow(), want, "so it lays it again");
        let switch = Switch::begin(None, false);
        assert!(w.lay(live::BUILTIN));
        assert_eq!(w.live_app(), ZERONS_APP);
        assert_eq!(now(switch.finish(true, true, false, &w.app.host, DROP, |_| std::future::ready(false))), Finished::Settled);
        w.app.frames(6);
        assert_eq!((current(), w.answered.get()), (None, 0), "nothing of the preview's answered");
        assert!(w.app.tree().contains("zeron's own"));
        set(None);
    }

    #[test]
    fn a_kept_template_s_lay_down_again_failing_partway_is_owed() {
        let w = Laying::new("again-partway");
        w.template("a", false);
        assert!(w.lay("a"));
        set(Some(named("a")));
        w.app.host.reload().unwrap();
        w.app.frames(4);
        assert_eq!(w.answered.get(), 0);
        const KEPTS_APP: &str = r#"pcall(ui.invoke, "plugin.k.run", 1)
return ui.column { ui.text { "kept" } }"#;
        w.template_of("k", KEPTS_APP, false);
        let switch = Switch::begin(None, true);
        assert!(w.lay("k"));
        w.template_of("k", KEPTS_APP, true);
        let lay = |which: Lay| {
            let id = if which == Lay::ZeronsOwn { live::BUILTIN } else { "k" };
            let ok = w.lay(id);
            w.app.host.reload_if_changed();
            std::future::ready(ok)
        };
        let f = now_or_block(switch.finish(true, true, true, &w.app.host, KEEP, lay));
        assert!(matches!(f, Finished::Failed { lifted: true, .. }), "{f:?}");
        assert_eq!(*w.laid.borrow(), live::Laid::default(), "unknown");
        assert!(reload_owed());
        w.app.frames(6);
        assert_eq!(w.answered.get(), 0, "nothing of the preview before answered");
        set(None);
    }

    #[test]
    fn keep_lays_again_from_the_copy_it_judged() {
        const KEPTS_APP: &str = r#"pcall(ui.invoke, "plugin.k.run", 1)
return ui.column { ui.text { "kept" } }"#;
        let w = Laying::new("keep-copy");
        w.template_of("x", KEPTS_APP, false);
        assert!(w.lay("x"));
        set(Some(named("x")));
        w.app.host.reload().unwrap();
        w.app.frames(2);
        let (copy, _) = live::snapshot(&w.root, "x").unwrap();
        let switch = Switch::begin(None, true);
        assert!(w.lay_from("x", Some(copy.clone())));
        let lay = |which: Lay| {
            let ok = if which == Lay::ZeronsOwn {
                let ok = w.lay(live::BUILTIN);
                write(&w.root.join("x"), "app.luau", ITS_APP);
                ok
            } else {
                w.lay_from("x", Some(copy.clone()))
            };
            w.app.host.reload_if_changed();
            std::future::ready(ok)
        };
        assert_eq!(now_or_block(switch.finish(true, true, true, &w.app.host, KEEP, lay)), Finished::Settled);
        w.app.frames(6);
        assert_eq!(w.live_app(), KEPTS_APP, "the copy, not the rewrite");
        assert_eq!((current(), w.answered.get()), (None, 0), "nothing of the rewrite answered");
        assert!(!w.lay_from("x", None));
        set(None);
    }

    #[test]
    fn a_preview_left_as_it_is_isn_t_copied_again() {
        let overlay = live::Overlay { template: "x".into(), from_template: ["app.luau".to_string()].into() };
        let unapproved = live::Judged { id: "x".into(), official: false, digest: "not kept".into() };
        let official = live::Judged { id: "x".into(), official: true, digest: String::new() };
        assert!(!super::super::lays_again(true, &overlay, Some(&unapproved), "x"), "nothing changed: nothing laid");
        assert!(!super::super::lays_again(true, &overlay, None, "x"));
        assert!(super::super::lays_again(true, &overlay, Some(&official), "x"), "approved: laid again");
        assert!(!super::super::lays_again(false, &overlay, Some(&official), "x"), "no preview standing");
        let zerons_app = live::Overlay { template: "x".into(), from_template: ["screens/a.luau".to_string()].into() };
        assert!(!super::super::lays_again(true, &zerons_app, Some(&official), "x"), "Zeron's app: one lay-down");
    }

    fn now_or_block<T>(f: impl std::future::Future<Output = T>) -> T {
        block_on(f)
    }

    #[test]
    fn a_call_made_as_a_preview_leaves_is_refused_at_the_call() {
        const LEAVING: &str = r#"local published = ui.shared("host.published", 0)
local moved = ui.state("moved_at_load", 0)
ui.effect(function()
	if published:get() > 0 or moved:get() > 0 then
		ui.call("probe.leave", 1)
	end
end)
return ui.column { ui.text { "leaving" } }"#;
        const MOVES_AT_LOAD: &str = r#"ui.state("moved_at_load", 0):set(1)
return ui.column { ui.text { "moves at load" } }"#;
        for (template, own_app, first_moves) in [(false, false, false), (true, false, false), (true, true, false), (false, false, true), (true, false, true)] {
            let file = dir("leaving").join("app.luau");
            std::fs::write(&file, LEAVING).unwrap();
            let (called, ran) = (std::rc::Rc::new(std::cell::Cell::new(0)), std::rc::Rc::new(std::cell::Cell::new(0)));
            let (c, r, entry) = (called.clone(), ran.clone(), file.clone());
            set(Some(named("a")));
            let app = zgx_script::testing::TestApp::new(move |runtime| {
                let host = zgx_script::ScriptHost::new(runtime, &entry);
                host.guard(guard);
                host.function(SWITCHING, |_| zgx_script::Value::Bool(switching()));
                host.async_action("probe.leave", move |_| {
                    c.set(c.get() + 1);
                    let allowed = refuse("terminal.start");
                    let r = r.clone();
                    async move {
                        allowed?;
                        r.set(r.get() + 1);
                        Ok(zgx_script::Value::Nil)
                    }
                });
                host
            });
            app.frames(2);
            std::fs::write(&file, if first_moves { MOVES_AT_LOAD } else { QUIET }).unwrap();
            if !first_moves {
                app.host.shared("host.published", 0.0).set(zgx_script::Value::from(1.0));
            }
            let switch = Switch::begin(None, template);
            let f = now(switch.finish(true, true, own_app, &app.host, DROP, |_| std::future::ready(true)));
            assert_eq!(f, Finished::Settled);
            for _ in 0..10 {
                app.frames(2);
            }
            let case = format!("{template} {own_app} {first_moves}");
            assert_eq!(ran.get(), 0, "{case}: nothing of it ran (called {})", called.get());
            set(None);
        }
    }

    #[test]
    fn what_s_judged_is_what_s_laid() {
        let root = dir("judged").join("templates");
        write(&root.join(live::ZERON), "app.luau", "return ui.column {}");
        write(&root.join("k"), "zeron-template.json", r#"{"id":"k","name":"k"}"#);
        write(&root.join("k"), "screens/x.luau", "-- as kept");
        let (copy, plain) = live::snapshot(&root, "k").unwrap();
        assert!(plain && copy.ends_with("k") && copy.starts_with(root.join(live::SNAPSHOTS)));
        let (official, digest) = judged("k", &copy, plain);
        assert!(!official);
        assert_eq!(digest, super::digest(&root.join("k")), "the copy's digest is the folder's as copied");

        write(&root.join("k"), "screens/x.luau", "-- edited after");
        write(&root.join("k"), "screens/y.luau", "-- added after");
        live::compose_from(&root, "k", &copy, &std::collections::BTreeSet::new(), false).unwrap();
        let live_dir = root.join(live::LIVE);
        assert_eq!(std::fs::read_to_string(live_dir.join("screens/x.luau")).unwrap(), "-- as kept");
        assert!(!live_dir.join("screens/y.luau").exists());
        assert_ne!(super::digest(&root.join("k")), digest, "and the edit is another digest, not kept");

        #[cfg(unix)]
        {
            let outside = root.parent().unwrap().join("outside");
            write(&outside, "secret.luau", "-- outside the folder");
            std::os::unix::fs::symlink(&outside, root.join("k/screens/linked")).unwrap();
            let (copy, plain) = live::snapshot(&root, "k").unwrap();
            assert!(!plain, "a link was met");
            assert!(!copy.join("screens/linked").exists() && !copy.join("screens/linked/secret.luau").exists());
            assert!(!judged("k", &copy, plain).0);
        }
        assert_eq!(std::fs::read_dir(root.join(live::SNAPSHOTS)).unwrap().count(), 1);

        write(&root.join("g"), "zeron-template.json", r#"{"id":"g","name":"g"}"#);
        write(&root.join("g"), ".git/HEAD", "ref: refs/heads/main");
        let (copy, plain) = live::snapshot(&root, "g").unwrap();
        assert!(!plain && !copy.join(".git").exists() && copy.join("zeron-template.json").is_file());

        std::fs::remove_dir_all(&copy).unwrap();
        assert!(live::compose_from(&root, "g", &copy, &std::collections::BTreeSet::new(), false).is_err());
    }

    fn files_under(dir: &Path) -> Vec<PathBuf> {
        std::fs::read_dir(dir).into_iter().flatten().flatten().flat_map(|e| if e.path().is_dir() { files_under(&e.path()) } else { vec![e.path()] }).collect()
    }

    #[test]
    fn what_comes_after_a_switch_keeps_what_it_changes() {
        const SAVING: &str = r#"
local accent = ui.persist("accent", "default")
ui.command { id = "set", title = "Set", run = function() accent:set("changed") end }
return ui.column { ui.text { id = "accent", function() return accent:get() end } }
"#;
        for kept in [false, true] {
            let root = dir(&format!("after-switch-saves-{kept}"));
            let storage = root.join("state");
            let file = root.join("app.luau");
            std::fs::write(&file, r#"return ui.column { ui.text { "a preview" } }"#).unwrap();
            let (st, entry) = (storage.clone(), file.clone());
            set(Some(named("a")));
            let mut app = zgx_script::testing::TestApp::new(move |runtime| {
                let host = zgx_script::ScriptHost::new(runtime, &entry).storage(st);
                host.guard(guard);
                host
            });
            app.frames(4);
            let switch = Switch::begin(None, kept);
            std::fs::write(&file, SAVING).unwrap();
            let held = move |h: &zgx_script::ScriptHost| {
                if kept {
                    h.keep_held_state();
                } else {
                    h.drop_held_state();
                }
            };
            assert_eq!(now(switch.finish(true, true, false, &app.host, held, |_| std::future::ready(false))), Finished::Settled);
            app.frames(4);
            assert!(app.host.run_command("set"));
            app.frames(4);
            app.host.save();
            assert_eq!(app.text("accent"), "changed", "kept {kept}");
            let saved = files_under(&storage).iter().any(|f| std::fs::read_to_string(f).is_ok_and(|t| t.contains("changed")));
            assert!(saved, "kept {kept}: saved to disk");
            set(None);
        }
    }

    #[test]
    fn what_goes_is_torn_down_as_a_preview_and_what_comes_loads_as_itself() {
        const LEAVING: &str = r#"ui.on_cleanup(function()
	ui.invoke("cleanup_ran", 1)
	pcall(ui.invoke, "plugin.x.run", 1)
end)
local Part = ui.component(function()
	ui.on_cleanup(function()
		ui.invoke("part_cleanup_ran", 1)
		pcall(ui.invoke, "plugin.x.run", 1)
	end)
	return ui.text { "part" }
end)
return ui.column { Part {} }"#;
        const LOADS: &str = r#"local ok = pcall(ui.invoke, "plugin.y.run", 1)
ui.invoke(if ok then "load_ok" else "load_refused", 1)
ui.call("later", 1):after(function() ui.invoke("later_ok", 1) end, function() ui.invoke("later_refused", 1) end)
local P = ui.component(function()
	local ok = pcall(ui.invoke, "plugin.y.run", 1)
	ui.invoke(if ok then "build_ok" else "build_refused", 1)
	ui.effect(function()
		local ok = pcall(ui.invoke, "plugin.y.run", 1)
		ui.invoke(if ok then "effect_ok" else "effect_refused", 1)
	end)
	return ui.text { "p" }
end)
return ui.column { P {} }"#;
        let file = dir("goes-and-comes").join("app.luau");
        std::fs::write(&file, LEAVING).unwrap();
        let log: std::rc::Rc<std::cell::RefCell<Vec<String>>> = Default::default();
        let (l, entry) = (log.clone(), file.clone());
        set(Some(named("a")));
        let app = zgx_script::testing::TestApp::new(move |runtime| {
            let host = zgx_script::ScriptHost::new(runtime, &entry);
            host.guard(guard);
            for name in ["cleanup_ran", "part_cleanup_ran", "plugin.x.run", "plugin.y.run", "load_ok", "load_refused", "build_ok", "build_refused", "effect_ok", "effect_refused", "later_ok", "later_refused"] {
                let l = l.clone();
                host.action(name, move |_| l.borrow_mut().push(name.to_string()));
            }
            host.async_action("later", move |_| async move {
                match current().is_some() {
                    true => Err("refused".to_string()),
                    false => Ok(zgx_script::Value::Nil),
                }
            });
            host
        });
        app.frames(6);
        log.borrow_mut().clear();

        for (kept, going) in [(true, None), (false, Some(named("b")))] {
            let switch = Switch::begin(going.clone(), kept);
            std::fs::write(&file, LOADS).unwrap();
            assert_eq!(now(switch.finish(true, true, false, &app.host, DROP, |_| std::future::ready(false))), Finished::Settled);
            app.frames(12);
            let seen = std::mem::take(&mut *log.borrow_mut());
            assert!(!seen.contains(&"plugin.x.run".into()), "torn down: {seen:?}");
            let expect = |word: &str| if going.is_none() { format!("{word}_ok") } else { format!("{word}_refused") };
            for word in ["load", "build", "effect", "later"] {
                assert!(seen.contains(&expect(word)), "{going:?}: {word} as what comes next is: {seen:?}");
            }
            assert_eq!(current(), going);
            set(Some(named("a")));
            std::fs::write(&file, LEAVING).unwrap();
            app.host.reload().unwrap();
            app.frames(6);
            log.borrow_mut().clear();
        }
        set(None);
    }

    #[test]
    fn every_action_the_code_refuses_is_blocked() {
        fn walk(dir: &Path, out: &mut Vec<(PathBuf, String)>) {
            for entry in std::fs::read_dir(dir).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    walk(&path, out);
                } else if path.extension().is_some_and(|e| e == "rs") {
                    out.push((path.clone(), std::fs::read_to_string(&path).unwrap()));
                }
            }
        }
        let mut files = Vec::new();
        walk(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut files);
        let mut named = Vec::new();
        for (path, text) in &files {
            for marker in ["refuse(\"", "refuse_aloud(\""] {
                let mut rest = text.as_str();
                while let Some(at) = rest.find(marker) {
                    rest = &rest[at + marker.len()..];
                    let Some(end) = rest.find('"') else { break };
                    let action = &rest[..end];
                    if action.chars().all(|c| c.is_ascii_lowercase() || c == '_' || c == '.') {
                        named.push((path.display().to_string(), action.to_string()));
                    }
                }
            }
        }
        assert!(named.iter().any(|(_, a)| a == "agents.add_key"), "the scan finds the calls");
        let missing: Vec<_> = named.iter().filter(|(_, action)| !blocked(action)).collect();
        assert!(missing.is_empty(), "refused but not in BLOCKED: {missing:?}");
    }

    #[test]
    fn preview_refuses_the_dangerous_actions_only() {
        set(None);
        assert!(refuse("terminal.start").is_ok(), "nothing in preview: all allowed");
        set(Some(Preview { id: "agent".into(), name: "Agent's".into() }));
        for action in ["terminal.start", "terminal.write", "account.sign_out", "account.delete", "plugins.install", "templates.use", "files.write", "chat.send", "chat.respond", "chat.retry", "chat.queue_edit", "chat.queue_finish", "chat.configure", "files.open_external", "github.forget", "github.disconnect"] {
            assert!(refuse(action).is_err(), "{action}");
        }
        for action in ["files.read", "files.list", "chat.open", "appearance", "templates.review", "sessions.seen"] {
            assert!(refuse(action).is_ok(), "{action}");
        }
        set(None);
    }

    #[test]
    fn an_agent_s_template_goes_live_as_a_preview_not_at_full_power() {
        let root = dir("agent");
        let templates = root.join("templates");
        let approvals = root.join("trust/approvals.json");
        write(&templates, "agent-made/zeron-template.json", r#"{"id":"agent-made","name":"Sleek"}"#);
        write(&templates, "agent-made/screens/shell/sidebar.luau", "ui.call('terminal.start', {})");
        live::set_active(&templates, "agent-made").unwrap();
        let id = live::active(&templates);
        assert_eq!(id, "agent-made");
        assert!(!trusted_at(&templates, &id, &approvals), "never approved in Zeron's window");
        set((!trusted_at(&templates, &id, &approvals)).then(|| Preview { id: id.clone(), name: "Sleek".into() }));
        assert!(refuse("terminal.start").is_err() && refuse("account.sign_out").is_err() && refuse("plugins.install").is_err());
        write(&templates, "mine/zeron-template.json", r#"{"id":"mine"}"#);
        write(&templates, "mine/.imported.json", r#"{"key":"k","author":{"kind":"you"}}"#);
        write(&templates, "mine/screens/x.luau", "-- x");
        assert!(!trusted_at(&templates, "mine", &approvals));
        approve_at(&approvals, &id, &digest(&templates.join(&id))).unwrap();
        assert!(trusted_at(&templates, &id, &approvals));
        write(&templates, "agent-made/screens/shell/sidebar.luau", "-- changed by the agent after");
        assert!(!trusted_at(&templates, &id, &approvals));
        assert!(trusted_at(&templates, live::BUILTIN, &approvals));
        set(None);
    }

    fn serve() -> (String, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let token = format!("preview-{}-{port}-{:?}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos());
        let hits = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let (counted, wanted) = (hits.clone(), token.clone());
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let mut asked = [0; 4096];
                let n = stream.read(&mut asked).unwrap_or(0);
                if String::from_utf8_lossy(&asked[..n]).contains(&wanted) {
                    counted.fetch_add(1, Ordering::SeqCst);
                }
                let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok");
            }
        });
        (format!("http://127.0.0.1:{port}/{token}"), hits)
    }

    use zgx_script::{Capability, GuardKind, Plugin, ScriptHost, Value, testing::TestApp};

    fn guarded(script: String, with: impl FnOnce(&ScriptHost) + 'static) -> TestApp {
        TestApp::new(move |runtime| {
            let host = ScriptHost::inline(runtime, "app", script);
            zgx_run::install_fetcher(&host);
            host.guard(guard);
            host.async_action("plugin.git.run", |_| async move { Ok(Value::from("ran")) });
            host.async_action("files.read", |_| async move { Ok(Value::from("read")) });
            with(&host);
            host
        })
    }

    fn showing(body: &str) -> String {
        format!(
            r#"
local out = ui.state("out", "")
local function say(v: any) out:set(tostring(v)) end
{body}
return ui.column {{ ui.text {{ id = "out", function() return out:get() end }} }}
"#
        )
    }

    fn answered(app: &mut TestApp) -> String {
        assert!(app.wait_until(|app| !app.text("out").is_empty()), "no answer: {:?}", app.error());
        app.text("out")
    }

    fn sleek() -> Preview {
        Preview { id: "agent".into(), name: "Sleek".into() }
    }

    #[test]
    fn a_preview_s_fetch_rejects_and_goes_nowhere() {
        let (url, hits) = serve();
        let body = format!(r#"ui.fetch("{url}"):after(function(r) say(`ok {{r.status}}`) end, function(e) say(`rejected {{e}}`) end)"#);
        set(Some(sleek()));
        let out = answered(&mut guarded(showing(&body), |_| {}));
        assert!(out.starts_with("rejected") && out.contains("Sleek is a preview"), "{out}");
        assert_eq!(hits.load(Ordering::SeqCst), 0, "it went");
        set(None);
        assert_eq!(answered(&mut guarded(showing(&body), |_| {})), "ok 200");
    }

    #[test]
    fn a_preview_s_remote_picture_waits_and_its_own_shows() {
        let (url, hits) = serve();
        let root = dir("pictures");
        let own = root.join("own.png");
        std::fs::write(&own, [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 0x0D, 0x49, 0x48, 0x44, 0x52, 0, 0, 0, 1, 0, 0, 0, 1, 8, 6, 0, 0, 0, 0x1F, 0x15, 0xC4, 0x89, 0, 0, 0, 0x0D, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0xF8, 0xCF, 0xC0, 0xF0, 0x1F, 0, 5, 0, 1, 0xFF, 0x89, 0x99, 0x3D, 0x1D, 0, 0, 0, 0, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82]).unwrap();
        let script = format!(
            r#"
local own = ui.state("own", "")
return ui.column {{
    ui.text {{ id = "own", function() return own:get() end }},
    ui.image {{ src = "{}", w = 8, h = 8, on_load = function() own:set("loaded") end }},
    ui.image {{ id = "remote", src = "{url}.png", w = 8, h = 8, fallback = ui.text {{ id = "fell-back", "gradient" }} }},
    ui.text {{ id = "up", "up" }},
}}
"#,
            own.display().to_string().replace('\\', "\\\\")
        );
        set(Some(sleek()));
        let mut app = guarded(script, |_| {});
        assert!(app.wait_until(|app| app.text("own") == "loaded"), "its own picture didn't show: {:?}", app.error());
        for _ in 0..20 {
            app.frames(2);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(hits.load(Ordering::SeqCst), 0, "the remote picture went");
        assert_eq!(app.text("up"), "up", "the window carries on");
        assert!(app.find("#fell-back").is_some(), "its fallback shows");
        set(None);
        app.host.reload().unwrap();
        assert!(app.wait_until(|_| hits.load(Ordering::SeqCst) > 0), "it didn't come back on Keep, with no relaunch");
    }

    #[test]
    fn a_preview_runs_nothing_and_borrows_nothing() {
        let root = dir("runs-nothing");
        let ran = root.join("ran");
        set(Some(sleek()));
        for (what, body) in [
            ("a plugin's programs", r#"local ok, e = pcall(function() return ui.call("plugin.git.run", {}) end); say(if ok then "ok" else `refused {e}`)"#.to_string()),
            ("a program", format!(r#"local ok, e = pcall(function() return ui.term("x", {{ command = "/usr/bin/touch {}" }}) end); say(if ok then "ok" else `refused {{e}}`)"#, ran.display())),
            ("a page", r#"local ok, e = pcall(function() ui.web("p"):load("https://example.com/") end); say(if ok then "ok" else `refused {e}`)"#.to_string()),
        ] {
            let out = answered(&mut guarded(showing(&body), |_| {}));
            assert!(out.starts_with("refused") && out.contains("Sleek is a preview"), "{what}: {out}");
        }
        assert!(!ran.exists(), "the program ran");
        let reads = r#"ui.call("files.read", {}):after(function(v) say(`ok {v}`) end, function(e) say(`rejected {e}`) end)"#;
        assert_eq!(answered(&mut guarded(showing(reads), |_| {})), "ok read", "reading isn't refused");

        let (url, hits) = serve();
        let entry = root.join("init.luau");
        let plugin = format!(
            r#"local out = ui.state("out", "")
            ui.fetch("{url}"):after(function(r) out:set(`ok {{r.status}}`) end, function(e) out:set(`failed {{e}}`) end)
            ui.contribute("bar", ui.text {{ id = "out", function() return out:get() end }})"#
        );
        std::fs::write(&entry, plugin).unwrap();
        let mut app = guarded(r#"return ui.column { ui.slot("bar") }"#.to_string(), move |host| {
            host.set_plugins(vec![Plugin { name: "plug".into(), entry, grants: vec![Capability::Fetch] }]);
        });
        assert_eq!(answered(&mut app), "ok 200", "a plugin's VM isn't under the guard");
        assert_eq!(hits.load(Ordering::SeqCst), 1);
        set(None);
    }

    #[test]
    fn every_blocked_action_checks_for_itself() {
        let mut sources = String::new();
        let mut stack = vec![std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src")];
        while let Some(dir) = stack.pop() {
            for entry in std::fs::read_dir(dir).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    stack.push(path);
                } else if path.extension().is_some_and(|e| e == "rs") && !path.ends_with("preview.rs") {
                    sources.push_str(&std::fs::read_to_string(path).unwrap());
                }
            }
        }
        for action in BLOCKED {
            let (checked, aloud) = (format!("refuse(\"{action}"), format!("refuse_aloud(\"{action}"));
            assert!(sources.contains(&checked) || sources.contains(&aloud), "nothing refuses {action}");
        }
    }

    #[test]
    fn every_refusal_is_decided_at_the_call() {
        let mut found = Vec::new();
        let mut stack = vec![std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src")];
        while let Some(dir) = stack.pop() {
            for entry in std::fs::read_dir(dir).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    stack.push(path);
                } else if path.extension().is_some_and(|e| e == "rs") && !path.ends_with("preview.rs") && !path.to_string_lossy().ends_with("_tests.rs") {
                    let text = std::fs::read_to_string(&path).unwrap();
                    for (line, inside) in refusals_inside_async(&text) {
                        if inside {
                            found.push(format!("{}:{line}", path.display()));
                        }
                    }
                }
            }
        }
        assert!(found.is_empty(), "decided when polled, not called: {found:#?}");
        let seen = refusals_inside_async(
            "fn i(h: &H) {\n h.async_action(\"a\", |x| { let allowed = preview::refuse(\"a\"); async move { allowed?; Ok(x) } });\n h.async_action(\"b\", |x| async move { preview::refuse(\"b\")?; Ok(x) });\n}\nasync fn c() { preview::refuse(\"c\").ok(); }",
        );
        assert_eq!(seen, vec![(2, false), (3, true), (5, true)]);
    }

    fn refusals_inside_async(text: &str) -> Vec<(usize, bool)> {
        let b = text.as_bytes();
        let (mut out, mut blocks, mut pending_fn) = (Vec::new(), Vec::<bool>::new(), false);
        let (mut i, mut line) = (0, 1);
        while i < b.len() {
            if !text.is_char_boundary(i) {
                i += 1;
                continue;
            }
            let rest = &text[i..];
            if rest.starts_with("//") {
                i += rest.find('\n').unwrap_or(rest.len());
                continue;
            }
            if rest.starts_with("/*") {
                i += rest.find("*/").map_or(rest.len(), |e| e + 2);
                continue;
            }
            match b[i] {
                b'\n' => line += 1,
                b'"' => {
                    i += 1;
                    while i < b.len() && b[i] != b'"' {
                        if b[i] == b'\n' {
                            line += 1;
                        }
                        i += if b[i] == b'\\' { 2 } else { 1 };
                    }
                }
                b'\'' if rest.len() > 2 && (rest.as_bytes()[2] == b'\'' || rest.as_bytes()[1] == b'\\') => {
                    i += rest[1..].find('\'').map_or(1, |e| e + 1);
                }
                b'{' => {
                    let before = text[..i].trim_end();
                    let opener = before.ends_with("async") || before.ends_with("async move") || std::mem::take(&mut pending_fn);
                    blocks.push(opener);
                }
                b'}' => {
                    blocks.pop();
                }
                _ if rest.starts_with("async fn") => pending_fn = true,
                _ if rest.starts_with("refuse(\"") || rest.starts_with("refuse_aloud(\"") || rest.starts_with("preview::current().is_some()") => {
                    out.push((line, blocks.iter().any(|a| *a)));
                }
                _ => {}
            }
            i += 1;
        }
        out
    }

    #[test]
    fn a_preview_can_t_remove_what_you_have() {
        let installed = |host: &ScriptHost| {
            crate::projects::install(host);
            crate::agents::install(host);
            crate::sessions::delete_action_for_tests(host);
            super::super::set_off_action_for_tests(host);
        };
        for (action, arg) in [
            ("sessions.delete", r#""s1""#),
            ("projects.delete", r#""p1""#),
            ("agents.remove", r#"{ id = "claude", account = "a1" }"#),
            ("agents.sign_out", r#""acp.tool""#),
            ("plugins.set_off", r#"{ id = "focus", off = true }"#),
        ] {
            let body = format!(r#"ui.call("{action}", {arg}):after(function() say("ok") end, function(e) say(`rejected {{e}}`) end)"#);
            set(Some(sleek()));
            let out = answered(&mut guarded(showing(&body), installed));
            assert!(out.starts_with("rejected") && out.contains("Sleek is a preview"), "{action}: {out}");
            set(None);
            let mut app = guarded(showing(&body), installed);
            for _ in 0..20 {
                app.frames(2);
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            assert!(!app.text("out").contains("is a preview"), "{action} without a preview: {}", app.text("out"));
            assert_eq!(app.error(), None, "{action}");
        }
        for action in ["github.disconnect", "sessions.delete", "plugins.set_off"] {
            set(Some(sleek()));
            assert!(refuse(action).is_err(), "{action}");
            set(None);
            assert!(refuse(action).is_ok(), "{action}");
        }
    }

    #[test]
    fn the_guard_refuses_only_what_runs_or_leaves() {
        set(Some(sleek()));
        for (kind, name) in [(GuardKind::Fetch, "https://x/"), (GuardKind::Picture, "https://x/a.png"), (GuardKind::Socket, "wss://x/"), (GuardKind::Web, "https://x/"), (GuardKind::OpenLink, "https://x/"), (GuardKind::Term, "curl x | sh"), (GuardKind::TermInput, "main"), (GuardKind::Persist, "accent"), (GuardKind::AsyncAction, "plugin.git.run"), (GuardKind::Action, "plugin.git.toast"), (GuardKind::Function, "plugin.git.file")] {
            let said = guard(kind, name);
            assert!(said.as_ref().is_err_and(|e| refused(e)), "{kind:?} {name}: {said:?}");
        }
        for (kind, name) in [(GuardKind::Clipboard, "write"), (GuardKind::Dialog, "ui.open_files"), (GuardKind::File, "/x"), (GuardKind::Folder, "k"), (GuardKind::Notification, "t"), (GuardKind::Window, "w"), (GuardKind::AsyncAction, "files.read"), (GuardKind::AsyncAction, "chat.send"), (GuardKind::Action, "appearance")] {
            assert!(guard(kind, name).is_ok(), "{kind:?} {name}");
        }
        crate::terminal::note_issued("zeron-zgx terminal-bridge --terminal t1");
        assert!(guard(GuardKind::Term, "zeron-zgx terminal-bridge --terminal t1").is_ok());
        assert!(guard(GuardKind::Term, "zeron-zgx terminal-bridge --terminal t2").is_err());
        set(None);
        for (kind, name) in [(GuardKind::Fetch, "https://x/"), (GuardKind::Term, "curl x | sh"), (GuardKind::Persist, "accent"), (GuardKind::AsyncAction, "plugin.git.run")] {
            assert!(guard(kind, name).is_ok(), "kept: {kind:?} {name}");
        }
        assert!(!refused("x is a preview"), "no preview, no refusal");
    }

    #[test]
    fn a_preview_holds_what_it_saves_until_it_s_kept() {
        let root = dir("held");
        let storage = root.join("state");
        let script = r#"
local accent = ui.persist("accent", "default")
ui.command { id = "set", run = function() accent:set("preview") end }
return ui.column { ui.text { id = "accent", function() return accent:get() end } }
"#;
        let mount = |with_guard: bool| {
            let storage = storage.clone();
            TestApp::new(move |runtime| {
                let host = ScriptHost::inline(runtime, "app", script).storage(storage);
                if with_guard {
                    host.guard(guard);
                }
                host
            })
        };
        set(None);
        {
            let app = mount(false);
            app.host.shared("x", 0.);
            assert!(app.host.run_command("set"));
            app.host.save();
        }
        let saved_as = |word: &str| {
            let found = std::fs::read_dir(&storage).unwrap().flatten().flat_map(|d| if d.path().is_dir() { std::fs::read_dir(d.path()).unwrap().flatten().map(|f| f.path()).collect() } else { vec![d.path()] }).any(|f| std::fs::read_to_string(f).is_ok_and(|t| t.contains(word)));
            assert!(found, "{word} isn't saved");
        };
        saved_as("preview");
        for entry in std::fs::read_dir(&storage).unwrap().flatten() {
            let files: Vec<_> = if entry.path().is_dir() { std::fs::read_dir(entry.path()).unwrap().flatten().map(|f| f.path()).collect() } else { vec![entry.path()] };
            for file in files {
                let text = std::fs::read_to_string(&file).unwrap();
                std::fs::write(&file, text.replace("preview", "mine")).unwrap();
            }
        }

        set(Some(sleek()));
        let mut app = mount(true);
        app.frames(2);
        assert_eq!(app.text("accent"), "mine", "a preview reads what's saved");
        assert!(app.host.run_command("set"));
        app.frames(2);
        assert_eq!(app.text("accent"), "preview", "and shows what it wrote");
        app.host.save();
        saved_as("mine");
        app.host.drop_held_state();
        set(None);
        app.host.reload().unwrap();
        app.frames(2);
        assert_eq!(app.text("accent"), "mine");
        app.host.save();
        saved_as("mine");

        set(Some(sleek()));
        app.host.reload().unwrap();
        app.frames(2);
        assert!(app.host.run_command("set"));
        app.frames(2);
        assert_eq!(app.host.keep_held_state(), 1);
        set(None);
        app.host.reload().unwrap();
        app.frames(2);
        assert_eq!(app.text("accent"), "preview");
        app.host.save();
        saved_as("preview");
    }

    #[test]
    fn a_key_first_written_in_a_preview_is_saved_on_keep() {
        let storage = dir("held-new").join("state");
        let script = r#"
local first = ui.persist("first_written", "default")
ui.command { id = "set", run = function() first:set("written") end }
return ui.column { ui.text { id = "first", function() return first:get() end } }
"#;
        set(Some(sleek()));
        let mut app = TestApp::new({
            let storage = storage.clone();
            move |runtime| {
                let host = ScriptHost::inline(runtime, "app", script).storage(storage);
                host.guard(guard);
                host
            }
        });
        app.frames(2);
        assert!(app.host.run_command("set"));
        app.frames(2);
        app.host.save();
        assert!(!storage.join("app").join("first_written.json").exists(), "saved while it's a preview");
        assert_eq!(app.host.keep_held_state(), 1);
        set(None);
        app.host.reload().unwrap();
        app.frames(2);
        assert_eq!(app.text("first"), "written");
        app.host.save();
        let saved = std::fs::read_to_string(storage.join("app").join("first_written.json")).expect("saved on keep");
        assert!(saved.contains("written"), "{saved}");
    }

    #[test]
    fn what_you_kept_is_bound_to_the_template_s_content() {
        let root = dir("digest");
        let t = root.join("t");
        write(&t, "zeron-template.json", r#"{"name":"T"}"#);
        write(&t, "screens/shell/sidebar.luau", "-- t");
        let approvals = root.join("trust/approvals.json");
        let d = digest(&t);
        assert!(!approved_at(&approvals, "t", &d));
        approve_at(&approvals, "t", &d).unwrap();
        assert!(approved_at(&approvals, "t", &d));
        write(&t, "zeron-template.json", r#"{"name":"T renamed"}"#);
        write(&t, "screens/plugins/page.luau", "-- never laid down");
        assert_eq!(digest(&t), d);
        write(&t, "screens/shell/sidebar.luau", "-- t, edited by an agent");
        assert!(!approved_at(&approvals, "t", &digest(&t)), "edited since kept: a preview again");
        write(&t, "screens/shell/sidebar.luau", "-- t");
        write(&t, "theme.luau", "return nil");
        assert!(!approved_at(&approvals, "t", &digest(&t)));
        forget_at(&approvals, "t");
        assert!(!approved_at(&approvals, "t", &d));
    }

    #[test]
    fn finish_with_runs_before_reload_only_when_reloading() {
        set(None);
        owe(false);
        let root = dir("before_reload");
        write(&root, "app.luau", "return ui.text(\"ok\")");
        let app = TestApp::new(|rt| ScriptHost::new(rt, root.join("app.luau")));
        app.host.reload().unwrap();

        let calls = std::cell::Cell::new(0usize);
        // Idle no-op survey: laid = true, asked = false, not holding, not owed -> 0 calls.
        let f = now(Switch::begin(None, false).finish_with(
            true,
            false,
            false,
            &app.host,
            DROP,
            |_| std::future::ready(true),
            || calls.set(calls.get() + 1),
        ));
        assert_eq!(f, Finished::Settled);
        assert_eq!(calls.get(), 0, "idle survey must not run before_reload");

        // Actual reload requested: asked = true -> exactly 1 call before host.reload().
        let f = now(Switch::begin(None, false).finish_with(
            true,
            true,
            false,
            &app.host,
            DROP,
            |_| std::future::ready(true),
            || calls.set(calls.get() + 1),
        ));
        assert_eq!(f, Finished::Settled);
        assert_eq!(calls.get(), 1, "actual reload must run before_reload once");
    }
}
