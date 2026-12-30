use std::{
    backtrace::Backtrace,
    borrow::Cow,
    cell::Cell,
    collections::{HashMap, VecDeque},
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use serde_json::{Value as Json, json};
use sha2::{Digest, Sha256};
use zgx::issues::IssueKind;
use zgx_script::ScriptHost;

const QUEUE_CAPACITY: usize = 32;
const MAX_BREADCRUMBS: usize = 20;
const DEDUP_WINDOW: Duration = Duration::from_secs(60);
const MAX_SPOOL_FILES: usize = 50;
const MAX_SPOOL_AGE: Duration = Duration::from_secs(7 * 24 * 60 * 60);
const UPLOAD_TIMEOUT: Duration = Duration::from_secs(6);
const MAX_BATCH: usize = 10;
const UPLOADER_STACK_BYTES: usize = 256 * 1024;
const MAX_IPS_PER_LAUNCH: usize = 5;
const MAX_IPS_BYTES: u64 = 2 * 1024 * 1024;
const INITIAL_IPS_LOOKBACK_MS: i64 = 60 * 60 * 1000;

#[derive(Clone)]
struct Breadcrumb {
    at: i64,
    category: String,
    message: String,
}

enum Delivery {
    Event(Json),
    SpoolFile(PathBuf),
    DrainSpool,
}

#[derive(Default)]
struct State {
    bearer: Option<String>,
    engine_version: Option<String>,
    screen: Option<String>,
    breadcrumbs: VecDeque<Breadcrumb>,
    dedup: HashMap<String, Instant>,
    queue: VecDeque<Delivery>,
    worker_running: bool,
}

struct Reporter {
    edge_url: String,
    data_dir: Option<PathBuf>,
    install_id: OnceLock<String>,
    spool_dir: Option<PathBuf>,
    state: Mutex<State>,
    seq: AtomicU64,
}

static REPORTER: OnceLock<Arc<Reporter>> = OnceLock::new();
static ENABLED: AtomicBool = AtomicBool::new(false);

thread_local! {
    static IN_PANIC_HOOK: Cell<bool> = const { Cell::new(false) };
}

fn disabled_by_env() -> bool {
    cfg!(test) || zeron_proto::error_reporting_disabled_by_env()
}

fn is_enabled() -> bool {
    ENABLED.load(Ordering::Acquire) && !disabled_by_env()
}

pub fn status() -> (bool, bool) {
    let env_disabled = zeron_proto::error_reporting_disabled_by_env();
    let pref = crate::engine::data_dir()
        .is_none_or(|dir| zeron_proto::error_reporting_preference(&dir));
    (pref && !env_disabled, env_disabled)
}

pub fn set_enabled(on: bool) -> Result<(bool, bool), String> {
    let dir = crate::engine::data_dir().ok_or_else(|| "offline".to_string())?;
    set_enabled_at(&dir, on)
}

fn set_enabled_at(data_dir: &Path, on: bool) -> Result<(bool, bool), String> {
    zeron_proto::set_error_reporting_enabled(data_dir, on).map_err(|err| err.to_string())?;
    let env_disabled = zeron_proto::error_reporting_disabled_by_env();
    let effective = on && !env_disabled;
    ENABLED.store(effective && !cfg!(test), Ordering::Release);
    if !effective {
        if let Some(reporter) = REPORTER.get()
            && let Ok(mut state) = reporter.state.lock()
        {
            state.queue.clear();
        }
        clear_spool_dir(&data_dir.join("crash-reports"));
    }
    Ok((effective, env_disabled))
}

fn clear_spool_dir(crash_dir: &Path) {
    let Ok(entries) = fs::read_dir(crash_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|s| s.to_str()) == Some("json") {
            let _ = fs::remove_file(path);
        }
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn mtime_ms(meta: &fs::Metadata) -> Option<i64> {
    meta.modified()
        .ok()?
        .duration_since(UNIX_EPOCH)
        .ok()
        .map(|d| d.as_millis() as i64)
}

fn load_or_create_install_id(data_dir: Option<&Path>) -> String {
    if let Some(dir) = data_dir {
        let path = dir.join("telemetry-install-id");
        if let Ok(existing) = fs::read_to_string(&path) {
            let trimmed = existing.trim();
            if !trimmed.is_empty() && trimmed.len() <= 64 {
                return trimmed.to_string();
            }
        }
        let generated = generate_id();
        if fs::create_dir_all(dir).is_ok() {
            let _ = fs::write(&path, &generated);
        }
        return generated;
    }
    generate_id()
}

fn generate_id() -> String {
    let mut hasher = Sha256::new();
    hasher.update(now_ms().to_le_bytes());
    hasher.update(std::process::id().to_le_bytes());
    let stack_addr = &hasher as *const _ as usize;
    hasher.update(stack_addr.to_le_bytes());
    if let Ok(exe) = std::env::current_exe() {
        hasher.update(exe.to_string_lossy().as_bytes());
    }
    let digest = hasher.finalize();
    digest[..16].iter().map(|b| format!("{b:02x}")).collect()
}

pub fn init() {
    if disabled_by_env() {
        ENABLED.store(false, Ordering::Release);
        return;
    }
    if REPORTER.get().is_some() {
        return;
    }
    let edge_url = crate::auth::endpoint().edge;
    let data_dir = crate::engine::data_dir();
    let enabled = data_dir
        .as_deref()
        .is_none_or(zeron_proto::error_reporting_preference);
    ENABLED.store(enabled, Ordering::Release);
    let spool_dir = data_dir.as_ref().map(|d| d.join("crash-reports"));

    let reporter = Arc::new(Reporter {
        edge_url,
        data_dir,
        install_id: OnceLock::new(),
        spool_dir,
        state: Mutex::new(State::default()),
        seq: AtomicU64::new(1),
    });

    if REPORTER.set(Arc::clone(&reporter)).is_err() {
        return;
    }

    install_panic_hook(Arc::clone(&reporter));

    if enabled && has_pending_crash_reports(&reporter) {
        reporter.enqueue(Delivery::DrainSpool, Some(Duration::from_secs(2)));
    }
}

fn install_panic_hook(reporter: Arc<Reporter>) {
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if is_enabled() {
            let already_in = IN_PANIC_HOOK.with(|flag| flag.replace(true));
            if !already_in {
                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    let message = panic_payload_message(info.payload());
                    let location = info
                        .location()
                        .map(|loc| format!("{}:{}:{}", loc.file(), loc.line(), loc.column()));
                    let thread_name = std::thread::current()
                        .name()
                        .map(String::from)
                        .unwrap_or_else(|| "unnamed".into());
                    let backtrace = Backtrace::force_capture().to_string();
                    let context = json!({ "thread": thread_name });
                    reporter.capture(
                        "panic",
                        "error",
                        &message,
                        location.as_deref(),
                        Some(&backtrace),
                        Some(context),
                        None,
                        true,
                    );
                }));
                IN_PANIC_HOOK.with(|flag| flag.set(false));
            }
        }
        prev(info);
    }));
}

fn panic_payload_message(payload: &(dyn std::any::Any + Send)) -> String {
    if let Some(s) = payload.downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else {
        "panic".into()
    }
}

#[allow(dead_code)]
pub fn capture_error(
    kind: &str,
    severity: &str,
    message: &str,
    location: Option<&str>,
    context: Option<Json>,
) {
    if let Some(reporter) = REPORTER.get() {
        reporter.capture(kind, severity, message, location, None, context, None, false);
    }
}

pub fn attach_host(host: &ScriptHost, entry: &str) {
    set_screen(entry);
    record_breadcrumb("nav", &format!("opened {entry}"));

    let entry_err = entry.to_string();
    host.on_error(move |message| {
        // ZGX dispatches framework issues to both `on_error` and `on_issue`.
        // Skip layout settle warnings here so they are reported once via
        // `on_issue` as `zgx_degraded` (warning) instead of double-reported as
        // `luau_error` (error).
        if is_layout_settle_warning(message) {
            return;
        }
        if let Some(reporter) = REPORTER.get() {
            let location = extract_luau_location(message);
            reporter.capture(
                "luau_error",
                "error",
                message,
                location.as_deref(),
                Some(message),
                Some(json!({ "entry": entry_err })),
                None,
                false,
            );
        }
    });

    let entry_issue = entry.to_string();
    host.on_issue(move |kind, message| {
        if let Some(reporter) = REPORTER.get() {
            let (err_kind, severity) = match kind {
                IssueKind::Degraded => ("zgx_degraded", "warning"),
                _ => ("zgx_issue", "error"),
            };
            let fingerprint = issue_fingerprint_for(message);
            reporter.capture(
                err_kind,
                severity,
                message,
                None,
                None,
                Some(json!({ "entry": entry_issue, "issueKind": kind.name() })),
                fingerprint.as_deref(),
                false,
            );
        }
    });
}

pub fn set_bearer(token: Option<String>) {
    let Some(reporter) = REPORTER.get() else {
        return;
    };
    let had_none = if let Ok(mut state) = reporter.state.lock() {
        let was_none = state.bearer.is_none();
        state.bearer = token.clone();
        was_none
    } else {
        false
    };
    if had_none && token.is_some() && is_enabled() && has_pending_crash_reports(reporter) {
        reporter.enqueue(Delivery::DrainSpool, None);
    }
}

pub fn set_engine_version(version: Option<String>) {
    if let Some(reporter) = REPORTER.get()
        && let Ok(mut state) = reporter.state.lock()
    {
        state.engine_version = version;
    }
}

pub fn set_screen(screen: &str) {
    if let Some(reporter) = REPORTER.get()
        && let Ok(mut state) = reporter.state.lock()
    {
        state.screen = Some(screen.to_string());
    }
}

pub fn record_breadcrumb(category: &str, message: &str) {
    if !is_enabled() {
        return;
    }
    if let Some(reporter) = REPORTER.get()
        && let Ok(mut state) = reporter.state.lock()
    {
        if state.breadcrumbs.len() >= MAX_BREADCRUMBS {
            state.breadcrumbs.pop_front();
        }
        state.breadcrumbs.push_back(Breadcrumb {
            at: now_ms(),
            category: category.to_string(),
            message: scrub_text(message),
        });
    }
}

impl Reporter {
    fn install_id(&self) -> &str {
        self.install_id
            .get_or_init(|| load_or_create_install_id(self.data_dir.as_deref()))
            .as_str()
    }

    fn enqueue(self: &Arc<Self>, item: Delivery, initial_delay: Option<Duration>) {
        if !is_enabled() {
            return;
        }
        let should_spawn = {
            let Ok(mut state) = self.state.lock() else {
                return;
            };
            if state.queue.len() >= QUEUE_CAPACITY {
                return;
            }
            state.queue.push_back(item);
            if state.worker_running {
                false
            } else {
                state.worker_running = true;
                true
            }
        };

        if should_spawn {
            let worker = Arc::clone(self);
            let spawned = std::thread::Builder::new()
                .name("zeron-errors".into())
                .stack_size(UPLOADER_STACK_BYTES)
                .spawn(move || drain_queue_and_exit(worker, initial_delay));
            if spawned.is_err()
                && let Ok(mut state) = self.state.lock()
            {
                state.worker_running = false;
                state.queue = VecDeque::new();
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn capture(
        self: &Arc<Self>,
        kind: &str,
        severity: &str,
        message: &str,
        location: Option<&str>,
        stack: Option<&str>,
        context: Option<Json>,
        fingerprint: Option<&str>,
        spool_to_disk: bool,
    ) {
        if !is_enabled() {
            return;
        }
        let scrubbed_msg = scrub_text(message);
        let scrubbed_loc = location.map(scrub_text);
        let scrubbed_stack = stack.map(scrub_text);
        let dedup_key = dedup_key_for(kind, scrubbed_loc.as_deref(), &scrubbed_msg);

        let (engine_version, screen, breadcrumbs) = {
            let Ok(mut state) = self.state.lock() else {
                return;
            };
            let now = Instant::now();
            if let Some(last) = state.dedup.get(&dedup_key)
                && now.duration_since(*last) < DEDUP_WINDOW
            {
                return;
            }
            if state.dedup.len() > 128 {
                state.dedup.retain(|_, at| now.duration_since(*at) < DEDUP_WINDOW);
            }
            state.dedup.insert(dedup_key, now);

            let crumbs: Vec<Json> = state
                .breadcrumbs
                .iter()
                .map(|c| json!({ "at": c.at, "category": c.category, "message": c.message }))
                .collect();
            (state.engine_version.clone(), state.screen.clone(), crumbs)
        };

        let mut event = json!({
            "kind": kind,
            "severity": severity,
            "source": "desktop",
            "message": truncate(&scrubbed_msg, 4000),
            "location": scrubbed_loc.as_deref().map(|s| truncate(s, 500)),
            "stack": scrubbed_stack.as_deref().map(|s| truncate(s, 16000)),
            "appVersion": crate::about::APP_VERSION,
            "engineVersion": engine_version,
            "platform": std::env::consts::OS,
            "arch": std::env::consts::ARCH,
            "screen": screen,
            "installId": self.install_id(),
            "breadcrumbs": breadcrumbs,
            "context": context,
            "createdAt": now_ms(),
        });
        if let Some(fp) = fingerprint
            && let Some(obj) = event.as_object_mut()
        {
            obj.insert("fingerprint".into(), Json::String(truncate(fp, 256).into()));
        }

        if spool_to_disk
            && let Some(dir) = &self.spool_dir
            && let Some(path) = self.write_spool_file(dir, &event)
        {
            self.enqueue(Delivery::SpoolFile(path), None);
            return;
        }
        self.enqueue(Delivery::Event(event), None);
    }

    fn write_spool_file(&self, dir: &Path, event: &Json) -> Option<PathBuf> {
        fs::create_dir_all(dir).ok()?;
        let seq = self.seq.fetch_add(1, Ordering::Relaxed);
        let name = format!("desktop-{}-{}-{seq}.json", now_ms(), std::process::id());
        let tmp = dir.join(format!(".{name}.tmp"));
        let final_path = dir.join(name);
        let bytes = serde_json::to_vec(event).ok()?;
        fs::write(&tmp, bytes).ok()?;
        fs::rename(&tmp, &final_path).ok()?;
        Some(final_path)
    }

    fn bearer(&self) -> Option<String> {
        self.state.lock().ok().and_then(|s| s.bearer.clone())
    }
}

fn drain_queue_and_exit(reporter: Arc<Reporter>, initial_delay: Option<Duration>) {
    if let Some(delay) = initial_delay {
        std::thread::sleep(delay);
    }
    loop {
        let next = {
            let Ok(mut state) = reporter.state.lock() else {
                return;
            };
            match state.queue.pop_front() {
                Some(item) => Some(item),
                None => {
                    state.queue = VecDeque::new();
                    let now = Instant::now();
                    state
                        .dedup
                        .retain(|_, at| now.duration_since(*at) < DEDUP_WINDOW);
                    if state.dedup.is_empty() {
                        state.dedup = HashMap::new();
                    }
                    state.worker_running = false;
                    None
                }
            }
        };
        let Some(item) = next else {
            return;
        };
        if !is_enabled() {
            continue;
        }
        match item {
            Delivery::Event(event) => {
                let _ = post_events(&reporter.edge_url, reporter.bearer().as_deref(), &[event]);
            }
            Delivery::SpoolFile(path) => {
                upload_spool_files(&reporter, &[path]);
            }
            Delivery::DrainSpool => {
                drain_spool_dir(&reporter);
                #[cfg(target_os = "macos")]
                drain_macos_ips_reports(&reporter);
            }
        }
    }
}

fn has_pending_crash_reports(reporter: &Reporter) -> bool {
    if let Some(dir) = &reporter.spool_dir
        && let Ok(entries) = fs::read_dir(dir)
    {
        for entry in entries.flatten() {
            if entry.path().extension().and_then(|s| s.to_str()) == Some("json") {
                return true;
            }
        }
    }
    #[cfg(target_os = "macos")]
    {
        if let Some(dir) = &reporter.spool_dir
            && let Some(reports_dir) = macos_diagnostic_reports_dir()
        {
            let watermark = read_or_init_ips_watermark(dir, now_ms());
            if has_unseen_ips_in(&reports_dir, watermark) {
                return true;
            }
        }
    }
    false
}

fn drain_spool_dir(reporter: &Reporter) {
    let Some(dir) = &reporter.spool_dir else {
        return;
    };
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let now = SystemTime::now();
    let mut files: Vec<PathBuf> = entries
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("json"))
        .collect();
    files.sort();

    if files.len() > MAX_SPOOL_FILES {
        let excess = files.len() - MAX_SPOOL_FILES;
        for old in files.drain(..excess) {
            let _ = fs::remove_file(old);
        }
    }

    let mut fresh = Vec::new();
    for path in files {
        let expired = fs::metadata(&path)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|m| now.duration_since(m).ok())
            .is_some_and(|age| age > MAX_SPOOL_AGE);
        if expired {
            let _ = fs::remove_file(&path);
        } else {
            fresh.push(path);
        }
    }

    for chunk in fresh.chunks(MAX_BATCH) {
        if !is_enabled() || !upload_spool_files(reporter, chunk) {
            break;
        }
    }
}

fn upload_spool_files(reporter: &Reporter, paths: &[PathBuf]) -> bool {
    let mut events = Vec::with_capacity(paths.len());
    let mut valid_paths = Vec::with_capacity(paths.len());
    for path in paths {
        let Ok(bytes) = fs::read(path) else {
            continue;
        };
        match serde_json::from_slice::<Json>(&bytes) {
            Ok(mut ev) => {
                if let Some(obj) = ev.as_object_mut() {
                    obj.entry("installId".to_string())
                        .or_insert_with(|| Json::String(reporter.install_id().to_string()));
                }
                events.push(ev);
                valid_paths.push(path.clone());
            }
            Err(_) => {
                let _ = fs::remove_file(path);
            }
        }
    }
    if events.is_empty() {
        return true;
    }
    match post_events(&reporter.edge_url, reporter.bearer().as_deref(), &events) {
        UploadOutcome::Accepted | UploadOutcome::Drop => {
            for path in valid_paths {
                let _ = fs::remove_file(path);
            }
            true
        }
        UploadOutcome::RetryLater => false,
    }
}

#[cfg(target_os = "macos")]
fn macos_diagnostic_reports_dir() -> Option<PathBuf> {
    let home = std::env::var_os("HOME")?;
    Some(PathBuf::from(home).join("Library/Logs/DiagnosticReports"))
}

#[allow(dead_code)]
fn ips_watermark_path(spool_dir: &Path) -> PathBuf {
    spool_dir.join(".ips-watermark")
}

#[allow(dead_code)]
fn read_or_init_ips_watermark(spool_dir: &Path, current_ms: i64) -> i64 {
    let path = ips_watermark_path(spool_dir);
    if let Ok(raw) = fs::read_to_string(&path)
        && let Ok(ts) = raw.trim().parse::<i64>()
    {
        return ts;
    }
    let initial = current_ms.saturating_sub(INITIAL_IPS_LOOKBACK_MS);
    if fs::create_dir_all(spool_dir).is_ok() {
        let _ = fs::write(&path, initial.to_string());
    }
    initial
}

#[allow(dead_code)]
fn write_ips_watermark(spool_dir: &Path, watermark_ms: i64) {
    if fs::create_dir_all(spool_dir).is_ok() {
        let _ = fs::write(ips_watermark_path(spool_dir), watermark_ms.to_string());
    }
}

#[allow(dead_code)]
fn is_cargo_hash(seg: &str) -> bool {
    seg.len() == 16 && seg.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

#[allow(dead_code)]
fn is_cargo_test_binary_name(proc_name: &str) -> bool {
    proc_name.starts_with("zeron_")
        || proc_name
            .rsplit_once('-')
            .is_some_and(|(prefix, suffix)| !prefix.is_empty() && is_cargo_hash(suffix))
}

/// Extract the process name prefix from a macOS `.ips` filename
/// (`<procName>-YYYY-MM-DD-HHMMSS[...].ips`), or the full stem without `.ips`.
#[allow(dead_code)]
fn ips_filename_process(name: &str) -> Option<&str> {
    let stem = name.strip_suffix(".ips")?;
    let bytes = stem.as_bytes();
    for i in 0..bytes.len().saturating_sub(11) {
        if bytes[i] == b'-'
            && bytes[i + 1..i + 5].iter().all(u8::is_ascii_digit)
            && bytes[i + 5] == b'-'
            && bytes[i + 6..i + 8].iter().all(u8::is_ascii_digit)
            && bytes[i + 8] == b'-'
            && bytes[i + 9..i + 11].iter().all(u8::is_ascii_digit)
            && bytes[i + 11] == b'-'
        {
            return Some(&stem[..i]);
        }
    }
    Some(stem)
}

#[allow(dead_code)]
fn is_zeron_ips_filename(name: &str) -> bool {
    let Some(proc_name) = ips_filename_process(name) else {
        return false;
    };
    (proc_name.starts_with("Zeron") || proc_name.starts_with("zeron"))
        && !is_cargo_test_binary_name(proc_name)
}

#[allow(dead_code)]
fn is_cargo_test_ips(
    proc_name: &str,
    app_name: Option<&str>,
    proc_path: Option<&str>,
    thread_name: Option<&str>,
) -> bool {
    if is_cargo_test_binary_name(proc_name) {
        return true;
    }
    if app_name.is_some_and(is_cargo_test_binary_name) {
        return true;
    }
    if let Some(path) = proc_path {
        let norm = path.replace('\\', "/");
        if norm.contains("/target/") && norm.contains("/deps/") {
            return true;
        }
        if let Some(file) = norm.rsplit('/').next()
            && is_cargo_test_binary_name(file)
        {
            return true;
        }
    }
    if thread_name.is_some_and(|t| {
        t.contains("::tests::")
            || t.contains("::test::")
            || t == "delta_abort_child"
            || t.ends_with("::delta_abort_child")
    }) {
        return true;
    }
    false
}

#[allow(dead_code)]
fn has_unseen_ips_in(reports_dir: &Path, watermark_ms: i64) -> bool {
    let Ok(entries) = fs::read_dir(reports_dir) else {
        return false;
    };
    for entry in entries.flatten() {
        let file_name = entry.file_name();
        let Some(name) = file_name.to_str() else {
            continue;
        };
        if !is_zeron_ips_filename(name) {
            continue;
        }
        if let Ok(meta) = entry.metadata()
            && meta.len() <= MAX_IPS_BYTES
            && mtime_ms(&meta).is_some_and(|ts| ts > watermark_ms)
        {
            return true;
        }
    }
    false
}

#[allow(dead_code)]
fn collect_unseen_ips_in(reports_dir: &Path, watermark_ms: i64) -> Vec<(i64, PathBuf)> {
    let Ok(entries) = fs::read_dir(reports_dir) else {
        return Vec::new();
    };
    let mut found: Vec<(i64, PathBuf)> = Vec::new();
    for entry in entries.flatten() {
        let file_name = entry.file_name();
        let Some(name) = file_name.to_str() else {
            continue;
        };
        if !is_zeron_ips_filename(name) {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if meta.len() == 0 || meta.len() > MAX_IPS_BYTES {
            continue;
        }
        if let Some(ts) = mtime_ms(&meta)
            && ts > watermark_ms
        {
            found.push((ts, entry.path()));
        }
    }
    found.sort_by_key(|(ts, _)| *ts);
    if found.len() > MAX_IPS_PER_LAUNCH {
        let excess = found.len() - MAX_IPS_PER_LAUNCH;
        found.drain(..excess);
    }
    found
}

#[cfg(target_os = "macos")]
fn drain_macos_ips_reports(reporter: &Reporter) {
    if !is_enabled() {
        return;
    }
    let Some(spool_dir) = &reporter.spool_dir else {
        return;
    };
    let Some(reports_dir) = macos_diagnostic_reports_dir() else {
        return;
    };
    let watermark = read_or_init_ips_watermark(spool_dir, now_ms());
    let unseen = collect_unseen_ips_in(&reports_dir, watermark);
    if unseen.is_empty() {
        return;
    }

    let mut events = Vec::new();
    let mut max_ts = watermark;
    for (ts, path) in &unseen {
        max_ts = max_ts.max(*ts);
        let Ok(raw) = fs::read_to_string(path) else {
            continue;
        };
        if let Some(ev) = parse_macos_ips(&raw, reporter.install_id(), *ts) {
            events.push(ev);
        }
    }

    if events.is_empty() {
        write_ips_watermark(spool_dir, max_ts);
        return;
    }
    if !is_enabled() {
        return;
    }

    match post_events(&reporter.edge_url, reporter.bearer().as_deref(), &events) {
        UploadOutcome::Accepted | UploadOutcome::Drop => {
            write_ips_watermark(spool_dir, max_ts);
        }
        UploadOutcome::RetryLater => {}
    }
}

pub(crate) fn parse_macos_ips(raw: &str, install_id: &str, fallback_ts_ms: i64) -> Option<Json> {
    let (header_line, body_str) = raw.split_once('\n')?;
    let header: Json = serde_json::from_str(header_line.trim()).ok()?;
    let body: Json = serde_json::from_str(body_str.trim()).ok()?;

    let bug_type = header.get("bug_type").and_then(|v| v.as_str()).unwrap_or("");
    let exception = body.get("exception");
    if bug_type != "309" && exception.is_none() {
        return None;
    }

    let header_app_name = header.get("app_name").and_then(|v| v.as_str());
    let proc_name = body
        .get("procName")
        .and_then(|v| v.as_str())
        .or(header_app_name)
        .unwrap_or("Zeron");
    let proc_path = body.get("procPath").and_then(|v| v.as_str());
    if is_cargo_test_ips(proc_name, header_app_name, proc_path, None) {
        return None;
    }
    let app_version = header
        .get("app_version")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty());
    let os_version = header
        .get("os_version")
        .and_then(|v| v.as_str())
        .map(String::from)
        .or_else(|| {
            let train = body.pointer("/osVersion/train")?.as_str()?;
            let build = body
                .pointer("/osVersion/build")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            Some(if build.is_empty() {
                train.to_string()
            } else {
                format!("{train} ({build})")
            })
        });
    let arch = match body.get("cpuType").and_then(|v| v.as_str()) {
        Some(c) if c.contains("ARM-64") || c.contains("arm64") => "aarch64",
        Some(c) if c.contains("X86-64") || c.contains("x86_64") => "x86_64",
        _ => std::env::consts::ARCH,
    };

    let exc_type = exception
        .and_then(|e| e.get("type"))
        .and_then(|v| v.as_str())
        .unwrap_or("NATIVE_CRASH");
    let exc_signal = exception
        .and_then(|e| e.get("signal"))
        .and_then(|v| v.as_str());
    let exc_subtype = exception
        .and_then(|e| e.get("subtype"))
        .and_then(|v| v.as_str());
    let term_indicator = body
        .pointer("/termination/indicator")
        .and_then(|v| v.as_str());

    let mut message = match exc_signal {
        Some(sig) => format!("{exc_type} ({sig})"),
        None => exc_type.to_string(),
    };
    if let Some(sub) = exc_subtype
        && !sub.is_empty()
    {
        message.push_str(": ");
        message.push_str(sub);
    } else if let Some(ind) = term_indicator
        && !ind.is_empty()
    {
        message.push_str(": ");
        message.push_str(ind);
    }

    let images = body.get("usedImages").and_then(|v| v.as_array());
    let threads = body.get("threads").and_then(|v| v.as_array());
    let faulting_idx = body
        .get("faultingThread")
        .and_then(|v| v.as_u64())
        .map(|i| i as usize);
    let faulting_thread = threads.and_then(|list| {
        faulting_idx
            .and_then(|i| list.get(i))
            .or_else(|| list.iter().find(|t| t.get("triggered") == Some(&Json::Bool(true))))
    });

    let thread_name = faulting_thread.and_then(|t| {
        t.get("name")
            .and_then(|v| v.as_str())
            .or_else(|| t.get("queue").and_then(|v| v.as_str()))
    });
    if is_cargo_test_ips(proc_name, header_app_name, proc_path, thread_name) {
        return None;
    }

    let mut stack_lines = Vec::new();
    let mut app_location: Option<String> = None;
    let mut first_location: Option<String> = None;

    if let Some(frames) = faulting_thread
        .and_then(|t| t.get("frames"))
        .and_then(|v| v.as_array())
    {
        for (idx, frame) in frames.iter().take(40).enumerate() {
            let img_idx = frame
                .get("imageIndex")
                .and_then(|v| v.as_u64())
                .map(|i| i as usize);
            let img_name = img_idx
                .and_then(|i| images.and_then(|arr| arr.get(i)))
                .and_then(|img| img.get("name").and_then(|v| v.as_str()))
                .unwrap_or("unknown");
            let symbol = frame.get("symbol").and_then(|v| v.as_str());
            let sym_loc = frame.get("symbolLocation").and_then(|v| v.as_u64());
            let offset = frame.get("imageOffset").and_then(|v| v.as_u64());

            let frame_label = match (symbol, sym_loc, offset) {
                (Some(sym), Some(loc), _) => format!("{sym} + {loc}"),
                (Some(sym), None, _) => sym.to_string(),
                (None, _, Some(off)) => format!("0x{off:x}"),
                _ => "unknown".to_string(),
            };
            stack_lines.push(format!("{idx:<2} {img_name}  {frame_label}"));

            let loc_str = match (symbol, offset) {
                (Some(sym), _) => format!("{img_name}!{sym}"),
                (None, Some(off)) => format!("{img_name}+0x{off:x}"),
                _ => img_name.to_string(),
            };
            if first_location.is_none() {
                first_location = Some(loc_str.clone());
            }
            if app_location.is_none()
                && (img_name.starts_with("Zeron") || img_name.starts_with("zeron"))
            {
                app_location = Some(loc_str);
            }
        }
    }

    let source = if proc_name == "zeron-engine" || proc_name == "zeron" || proc_name == "Zeron Engine" {
        "engine"
    } else {
        "desktop"
    };

    let stack = (!stack_lines.is_empty()).then(|| scrub_text(&stack_lines.join("\n")));
    let location = app_location.or(first_location).map(|l| scrub_text(&l));
    let scrubbed_msg = scrub_text(&message);

    Some(json!({
        "kind": "native_crash",
        "severity": "fatal",
        "source": source,
        "message": truncate(&scrubbed_msg, 4000),
        "location": location.as_deref().map(|s| truncate(s, 500)),
        "stack": stack.as_deref().map(|s| truncate(s, 16000)),
        "appVersion": app_version.unwrap_or(crate::about::APP_VERSION),
        "platform": "macos",
        "arch": arch,
        "osVersion": os_version,
        "installId": install_id,
        "context": {
            "process": proc_name,
            "exceptionType": exc_type,
            "signal": exc_signal,
            "termination": term_indicator,
            "thread": thread_name,
            "bugType": bug_type,
        },
        "createdAt": fallback_ts_ms,
    }))
}

enum UploadOutcome {
    Accepted,
    Drop,
    RetryLater,
}

fn post_events(edge_url: &str, bearer: Option<&str>, events: &[Json]) -> UploadOutcome {
    let url = format!("{}/telemetry/errors", edge_url.trim_end_matches('/'));
    let payload = if events.len() == 1 {
        events[0].clone()
    } else {
        json!({ "events": events })
    };
    let agent = ureq::AgentBuilder::new().timeout(UPLOAD_TIMEOUT).build();
    let mut req = agent
        .post(&url)
        .set("content-type", "application/json");
    if let Some(token) = bearer {
        req = req.set("authorization", &format!("Bearer {token}"));
    }
    match req.send_json(payload) {
        Ok(_) => UploadOutcome::Accepted,
        Err(ureq::Error::Status(code, _)) if (400..500).contains(&code) && code != 429 => {
            UploadOutcome::Drop
        }
        Err(_) => UploadOutcome::RetryLater,
    }
}

fn is_layout_settle_warning(message: &str) -> bool {
    message.starts_with("layout allocation did not settle after ")
}

fn is_ident_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Consume a standalone `@<digits>` ephemeral ZGX node ID starting at `start`
/// in `s`, returning the byte index immediately past the digits if matched.
fn match_node_id_at(s: &str, start: usize) -> Option<usize> {
    let bytes = s.as_bytes();
    if bytes.get(start) != Some(&b'@') {
        return None;
    }
    if start > 0 && s[..start].chars().next_back().is_some_and(is_ident_char) {
        return None;
    }
    let mut end = start + 1;
    while end < bytes.len() && bytes[end].is_ascii_digit() {
        end += 1;
    }
    if end == start + 1 {
        return None;
    }
    if s[end..].chars().next().is_some_and(is_ident_char) {
        return None;
    }
    Some(end)
}

/// Normalize ephemeral ZGX scene node IDs (`@163`, `@163 @256 @298`, …) into
/// a single `@<node>` placeholder so layout-settle and container warnings group
/// stably regardless of which frame-specific node numbers moved.
pub(crate) fn normalize_ephemeral_node_ids(input: &str) -> Cow<'_, str> {
    if !input.contains('@') {
        return Cow::Borrowed(input);
    }
    let bytes = input.as_bytes();
    let mut out: Option<String> = None;
    let mut copied = 0;
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'@'
            && let Some(mut end) = match_node_id_at(input, i)
        {
            // Collapse space-separated runs like `@163 @256 @298` into one
            // placeholder so differing moving-node counts share one issue.
            loop {
                let mut sp = end;
                while sp < bytes.len() && bytes[sp] == b' ' {
                    sp += 1;
                }
                if sp > end
                    && let Some(next_end) = match_node_id_at(input, sp)
                {
                    end = next_end;
                } else {
                    break;
                }
            }
            let buf = out.get_or_insert_with(|| String::with_capacity(input.len()));
            buf.push_str(&input[copied..i]);
            buf.push_str("@<node>");
            copied = end;
            i = end;
            continue;
        }
        i += 1;
    }
    match out {
        Some(mut buf) => {
            buf.push_str(&input[copied..]);
            Cow::Owned(buf)
        }
        None => Cow::Borrowed(input),
    }
}

fn issue_fingerprint_for(message: &str) -> Option<String> {
    let scrubbed = scrub_text(message);
    let head = scrubbed.lines().next().unwrap_or(&scrubbed).trim();
    let normalized = normalize_ephemeral_node_ids(head);
    (normalized != head).then(|| format!("|{}", truncate(&normalized, 240)))
}

fn dedup_key_for(kind: &str, location: Option<&str>, message: &str) -> String {
    let head = message.lines().next().unwrap_or(message);
    let normalized = normalize_ephemeral_node_ids(head);
    format!("{kind}|{}|{}", location.unwrap_or(""), truncate(&normalized, 160))
}

fn truncate(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

pub(crate) fn extract_luau_location(text: &str) -> Option<String> {
    let idx = text.find(".luau:")?;
    let after = &text[idx + ".luau:".len()..];
    let digits_len = after.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digits_len == 0 {
        return None;
    }
    let start = text[..idx]
        .rfind(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '[' | '('))
        .map_or(0, |i| i + 1);
    Some(text[start..idx + ".luau:".len() + digits_len].to_string())
}

pub(crate) fn scrub_text(input: &str) -> String {
    let mut out = scrub_path_prefix(input, "/Users/", '/');
    out = scrub_path_prefix(&out, "/home/", '/');
    out = scrub_path_prefix(&out, "\\Users\\", '\\');
    out = scrub_token_prefix(&out, "Bearer ");
    out = scrub_token_prefix(&out, "bearer ");
    out = scrub_prefixed_secret(&out, "sk_live_");
    out = scrub_prefixed_secret(&out, "sk_test_");
    out = scrub_prefixed_secret(&out, "ghp_");
    out = scrub_prefixed_secret(&out, "gho_");
    out
}

fn scrub_path_prefix(input: &str, marker: &str, sep: char) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(idx) = rest.find(marker) {
        out.push_str(&rest[..idx + marker.len()]);
        let after = &rest[idx + marker.len()..];
        let seg_len = after
            .find(|c: char| {
                c == sep || c.is_whitespace() || matches!(c, '"' | '\'' | ')' | '>' | ':' | ',')
            })
            .unwrap_or(after.len());
        if seg_len > 0 {
            out.push_str("<redacted>");
            rest = &after[seg_len..];
        } else {
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

fn scrub_token_prefix(input: &str, marker: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(idx) = rest.find(marker) {
        out.push_str(&rest[..idx + marker.len()]);
        let after = &rest[idx + marker.len()..];
        let tok_len = after
            .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | ')' | ',' | ';'))
            .unwrap_or(after.len());
        if tok_len >= 12 {
            out.push_str("<redacted>");
            rest = &after[tok_len..];
        } else {
            out.push_str(&after[..tok_len]);
            rest = &after[tok_len..];
        }
    }
    out.push_str(rest);
    out
}

fn scrub_prefixed_secret(input: &str, prefix: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(idx) = rest.find(prefix) {
        out.push_str(&rest[..idx]);
        let after = &rest[idx..];
        let tok_len = after
            .find(|c: char| !c.is_ascii_alphanumeric() && c != '_')
            .unwrap_or(after.len());
        if tok_len >= prefix.len() + 8 {
            out.push_str("<redacted>");
            rest = &after[tok_len..];
        } else {
            out.push_str(&after[..tok_len]);
            rest = &after[tok_len..];
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scrubs_user_paths_and_tokens() {
        let raw = "panic at /Users/alice/dev/zeron/a.rs and /home/bob/.zeron and C:\\Users\\carol\\AppData with Bearer supersecrettoken12345 and ghp_abcdefghij12345";
        let cleaned = scrub_text(raw);
        assert!(!cleaned.contains("alice"), "{cleaned}");
        assert!(!cleaned.contains("bob"), "{cleaned}");
        assert!(!cleaned.contains("carol"), "{cleaned}");
        assert!(!cleaned.contains("supersecrettoken12345"), "{cleaned}");
        assert!(!cleaned.contains("ghp_abcdefghij12345"), "{cleaned}");
        assert!(cleaned.contains("/Users/<redacted>/dev/zeron/a.rs"), "{cleaned}");
        assert!(cleaned.contains("/home/<redacted>/.zeron"), "{cleaned}");
        assert!(cleaned.contains("C:\\Users\\<redacted>\\AppData"), "{cleaned}");
        assert!(cleaned.contains("Bearer <redacted>"), "{cleaned}");
    }

    #[test]
    fn extracts_luau_location() {
        assert_eq!(
            extract_luau_location("ui/screens/chat/transcript.luau:412: attempt to index nil"),
            Some("ui/screens/chat/transcript.luau:412".into())
        );
        assert_eq!(extract_luau_location("no file here"), None);
    }

    #[test]
    fn dedup_key_groups_same_error_location_and_headline() {
        let a = dedup_key_for(
            "panic",
            Some("compose.rs:4715"),
            "duplicate virtual list child key\nstack 1",
        );
        let b = dedup_key_for(
            "panic",
            Some("compose.rs:4715"),
            "duplicate virtual list child key\nstack 2",
        );
        assert_eq!(a, b);
    }

    #[test]
    fn parses_macos_ips_crash_report() {
        let ips = concat!(
            "{\"app_name\":\"Zeron\",\"app_version\":\"0.3.16\",\"bug_type\":\"309\",\"os_version\":\"macOS 15.3 (24D60)\"}\n",
            "{\n",
            "  \"procName\": \"Zeron\",\n",
            "  \"cpuType\": \"ARM-64\",\n",
            "  \"exception\": {\"type\": \"EXC_BAD_ACCESS\", \"signal\": \"SIGSEGV\", \"subtype\": \"KERN_INVALID_ADDRESS at 0x0000000000000018\"},\n",
            "  \"termination\": {\"indicator\": \"Segmentation fault: 11\", \"namespace\": \"SIGNAL\", \"code\": 11},\n",
            "  \"faultingThread\": 0,\n",
            "  \"usedImages\": [\n",
            "    {\"name\": \"libsystem_platform.dylib\"},\n",
            "    {\"name\": \"Zeron\"}\n",
            "  ],\n",
            "  \"threads\": [\n",
            "    {\n",
            "      \"triggered\": true,\n",
            "      \"queue\": \"com.apple.main-thread\",\n",
            "      \"frames\": [\n",
            "        {\"imageIndex\": 0, \"symbol\": \"_sigtramp\", \"symbolLocation\": 56},\n",
            "        {\"imageIndex\": 1, \"symbol\": \"zgx::gpu::submit_frame\", \"symbolLocation\": 144}\n",
            "      ]\n",
            "    }\n",
            "  ]\n",
            "}\n"
        );
        let ev = parse_macos_ips(ips, "install_abc", 1_700_000_000_000).expect("should parse .ips");
        assert_eq!(ev["kind"], "native_crash");
        assert_eq!(ev["severity"], "fatal");
        assert_eq!(ev["source"], "desktop");
        assert_eq!(ev["platform"], "macos");
        assert_eq!(ev["arch"], "aarch64");
        assert_eq!(ev["osVersion"], "macOS 15.3 (24D60)");
        assert_eq!(ev["location"], "Zeron!zgx::gpu::submit_frame");
        assert!(ev["message"].as_str().unwrap().contains("EXC_BAD_ACCESS (SIGSEGV)"));
        assert!(ev["stack"].as_str().unwrap().contains("zgx::gpu::submit_frame + 144"));
    }

    #[test]
    fn skips_non_crash_ips_reports() {
        let ips = "{\"app_name\":\"Zeron\",\"bug_type\":\"210\"}\n{\"procName\":\"Zeron\"}\n";
        assert!(parse_macos_ips(ips, "install_abc", 1_700_000_000_000).is_none());
    }

    #[test]
    fn disabling_error_reporting_writes_marker_and_clears_spooled_json() {
        let dir = std::env::temp_dir().join(format!(
            "zeron-zgx-errors-toggle-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        let crash_dir = dir.join("crash-reports");
        fs::create_dir_all(&crash_dir).unwrap();
        let spooled = crash_dir.join("desktop-1-1-1.json");
        let watermark = crash_dir.join(".ips-watermark");
        fs::write(&spooled, b"{\"message\":\"boom\"}").unwrap();
        fs::write(&watermark, b"123").unwrap();

        let (enabled, env_disabled) = set_enabled_at(&dir, false).unwrap();
        assert!(!enabled);
        assert!(!env_disabled);
        assert!(!zeron_proto::error_reporting_preference(&dir));
        assert!(!spooled.exists());
        assert!(watermark.exists());

        let (enabled, _) = set_enabled_at(&dir, true).unwrap();
        assert!(enabled);
        assert!(zeron_proto::error_reporting_preference(&dir));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn filters_cargo_test_binaries_from_macos_ips_filenames() {
        for real in [
            "Zeron-2026-12-08-142310.ips",
            "Zeron-2026-12-08-142310.0001.ips",
            "Zeron Engine-2026-12-08-142310.ips",
            "zeron-2026-12-08-142310.ips",
            "zeron-zgx-2026-12-08-142310.ips",
            "zeron-engine-2026-12-08-142310.ips",
            "zeron-cli-2026-12-08-142310.ips",
        ] {
            assert!(is_zeron_ips_filename(real), "real binary must match: {real}");
        }
        for ignored in [
            "zeron_engine-2dfe404747a0a20d-2026-12-08-142310.ips",
            "zeron_engine-f50230cf502c6356-2026-12-08-142310.ips",
            "zeron_zgx-0123456789abcdef-2026-12-08-142310.ips",
            "zeron-2dfe404747a0a20d-2026-12-08-142310.ips",
            "zeron-engine-2dfe404747a0a20d-2026-12-08-142310.ips",
            "zeron_engine-2026-12-08-142310.ips",
            "Safari-2026-12-08-142310.ips",
            "Zeron-2026-12-08-142310.txt",
        ] {
            assert!(
                !is_zeron_ips_filename(ignored),
                "cargo test / unrelated file must be excluded: {ignored}"
            );
        }
    }

    #[test]
    fn skips_cargo_test_binary_and_test_thread_ips_reports() {
        let cargo_test_ips = concat!(
            "{\"app_name\":\"zeron_engine-2dfe404747a0a20d\",\"bug_type\":\"309\",\"os_version\":\"macOS 27.2.1 (26B131)\"}\n",
            "{\n",
            "  \"procName\": \"zeron_engine-2dfe404747a0a20d\",\n",
            "  \"procPath\": \"/Users/dev/zeron/target/debug/deps/zeron_engine-2dfe404747a0a20d\",\n",
            "  \"cpuType\": \"ARM-64\",\n",
            "  \"exception\": {\"type\": \"EXC_CRASH\", \"signal\": \"SIGABRT\"},\n",
            "  \"termination\": {\"indicator\": \"Abort trap: 6\"},\n",
            "  \"faultingThread\": 0,\n",
            "  \"threads\": [{\"triggered\": true, \"name\": \"chat_persistence::tests::delta_abort_child\", \"frames\": []}]\n",
            "}\n"
        );
        assert!(
            parse_macos_ips(cargo_test_ips, "install_abc", 1_700_000_000_000).is_none(),
            "cargo test binary crash report must be ignored"
        );

        // Defense-in-depth: even if procName were plain `zeron`, a Rust test
        // thread name (`::tests::` / `delta_abort_child`) or `/target/debug/deps/`
        // path must still be filtered out.
        let test_thread_ips = concat!(
            "{\"app_name\":\"zeron\",\"bug_type\":\"309\"}\n",
            "{\n",
            "  \"procName\": \"zeron\",\n",
            "  \"exception\": {\"type\": \"EXC_CRASH\", \"signal\": \"SIGABRT\"},\n",
            "  \"faultingThread\": 0,\n",
            "  \"threads\": [{\"triggered\": true, \"name\": \"chat_persistence::tests::delta_abort_child\", \"frames\": []}]\n",
            "}\n"
        );
        assert!(parse_macos_ips(test_thread_ips, "install_abc", 1_700_000_000_000).is_none());

        let deps_path_ips = concat!(
            "{\"app_name\":\"zeron\",\"bug_type\":\"309\"}\n",
            "{\n",
            "  \"procName\": \"zeron\",\n",
            "  \"procPath\": \"/Users/dev/zeron/target/aarch64-apple-darwin/release/deps/zeron-engine-abcd\",\n",
            "  \"exception\": {\"type\": \"EXC_CRASH\", \"signal\": \"SIGABRT\"},\n",
            "  \"faultingThread\": 0,\n",
            "  \"threads\": [{\"triggered\": true, \"queue\": \"com.apple.main-thread\", \"frames\": []}]\n",
            "}\n"
        );
        assert!(parse_macos_ips(deps_path_ips, "install_abc", 1_700_000_000_000).is_none());

        // Real production `Zeron Engine` report still parses and maps to `engine`.
        let prod_engine_ips = concat!(
            "{\"app_name\":\"Zeron Engine\",\"app_version\":\"0.3.27\",\"bug_type\":\"309\"}\n",
            "{\n",
            "  \"procName\": \"Zeron Engine\",\n",
            "  \"procPath\": \"/Applications/Zeron.app/Contents/MacOS/Zeron Engine\",\n",
            "  \"cpuType\": \"ARM-64\",\n",
            "  \"exception\": {\"type\": \"EXC_BAD_ACCESS\", \"signal\": \"SIGSEGV\"},\n",
            "  \"faultingThread\": 0,\n",
            "  \"threads\": [{\"triggered\": true, \"queue\": \"com.apple.main-thread\", \"frames\": []}]\n",
            "}\n"
        );
        let ev = parse_macos_ips(prod_engine_ips, "install_abc", 1_700_000_000_000)
            .expect("real Zeron Engine crash must parse");
        assert_eq!(ev["source"], "engine");
    }

    #[test]
    fn normalizes_ephemeral_node_ids_and_detects_layout_settle_warnings() {
        let a = "layout allocation did not settle after 64 passes; check size-dependent view mutations (still moving: @163 @256 @298 @433 @441 @575 @859 @968); the layout stays as it is until something changes it";
        let b = "layout allocation did not settle after 64 passes; check size-dependent view mutations (still moving: @3651 @3664 @3678); the layout stays as it is until something changes it";
        let c = "layout allocation did not settle after 64 passes; check size-dependent view mutations (layout callbacks kept asking for another pass); the layout stays as it is until something changes it";

        assert!(is_layout_settle_warning(a));
        assert!(is_layout_settle_warning(c));
        assert!(!is_layout_settle_warning("app.luau: runtime error: layout allocation did not settle after 64 passes"));

        assert_eq!(
            normalize_ephemeral_node_ids(a),
            "layout allocation did not settle after 64 passes; check size-dependent view mutations (still moving: @<node>); the layout stays as it is until something changes it"
        );
        assert_eq!(normalize_ephemeral_node_ids(a), normalize_ephemeral_node_ids(b));
        assert_ne!(normalize_ephemeral_node_ids(a), normalize_ephemeral_node_ids(c));

        assert_eq!(
            dedup_key_for("zgx_degraded", None, a),
            dedup_key_for("zgx_degraded", None, b)
        );
        assert_eq!(issue_fingerprint_for(a), issue_fingerprint_for(b));
        assert!(issue_fingerprint_for(a).as_deref().unwrap().starts_with('|'));
        assert_eq!(issue_fingerprint_for(c), None);

        assert_eq!(
            normalize_ephemeral_node_ids("container @42 is 0 wide: give it a width"),
            normalize_ephemeral_node_ids("container @999 is 0 wide: give it a width")
        );
        assert_eq!(
            normalize_ephemeral_node_ids("email alice@123.example and @app/chat and @123abc"),
            "email alice@123.example and @app/chat and @123abc"
        );
    }
}
