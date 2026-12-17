use crate::paths;

#[cfg(all(target_os = "linux", target_env = "gnu"))]
pub fn spawn_malloc_trimmer() {
    const PERIOD: std::time::Duration = std::time::Duration::from_secs(60);
    let spawned = std::thread::Builder::new()
        .name("malloc-trim".into())
        .spawn(|| {
            loop {
                std::thread::sleep(PERIOD);
                let started = std::time::Instant::now();
                let released = unsafe { libc::malloc_trim(0) } != 0;
                tracing::debug!(released, elapsed = ?started.elapsed(), "malloc_trim");
            }
        });
    if let Err(error) = spawned {
        tracing::warn!(%error, "malloc trimmer not started");
    }
}

use std::sync::OnceLock;

pub struct ErrorLogRecord<'a> {
    pub target: &'a str,
    pub file: Option<&'a str>,
    pub line: Option<u32>,
    pub message: &'a str,
}

pub type ErrorLogSink = fn(&ErrorLogRecord<'_>);

static ERROR_LOG_SINK: OnceLock<ErrorLogSink> = OnceLock::new();

pub fn set_error_log_sink(sink: ErrorLogSink) {
    let _ = ERROR_LOG_SINK.set(sink);
}

struct ErrorCaptureLayer;

struct ErrorFieldVisitor {
    is_log: bool,
    message: String,
    extra: String,
    log_target: Option<String>,
    log_module_path: Option<String>,
    log_file: Option<String>,
    log_line: Option<u32>,
}

impl ErrorFieldVisitor {
    fn push_extra(&mut self, name: &str, value: std::fmt::Arguments<'_>) {
        use std::fmt::Write as _;
        if self.extra.len() >= 512 {
            return;
        }
        if !self.extra.is_empty() {
            self.extra.push_str(", ");
        }
        let _ = write!(self.extra, "{name}={value}");
    }
}

impl tracing::field::Visit for ErrorFieldVisitor {
    fn record_u64(&mut self, field: &tracing::field::Field, value: u64) {
        if self.is_log && field.name() == "log.line" {
            self.log_line = u32::try_from(value).ok();
        } else {
            self.push_extra(field.name(), format_args!("{value}"));
        }
    }

    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        if field.name() == "message" {
            use std::fmt::Write as _;
            let _ = write!(self.message, "{value:?}");
        } else if self.is_log && matches!(field.name(), "log.target" | "log.module_path" | "log.file" | "log.line") {
            let formatted = format!("{value:?}");
            let unquoted = formatted.trim_matches('"').to_string();
            match field.name() {
                "log.target" => self.log_target = Some(unquoted),
                "log.module_path" => self.log_module_path = Some(unquoted),
                "log.file" => self.log_file = Some(unquoted),
                "log.line" => self.log_line = unquoted.parse().ok(),
                _ => {}
            }
        } else {
            self.push_extra(field.name(), format_args!("{value:?}"));
        }
    }

    fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
        if field.name() == "message" {
            self.message.push_str(value);
        } else if self.is_log && field.name() == "log.target" {
            self.log_target = Some(value.to_string());
        } else if self.is_log && field.name() == "log.module_path" {
            self.log_module_path = Some(value.to_string());
        } else if self.is_log && field.name() == "log.file" {
            self.log_file = Some(value.to_string());
        } else {
            self.push_extra(field.name(), format_args!("{value}"));
        }
    }

    fn record_error(
        &mut self,
        field: &tracing::field::Field,
        value: &(dyn std::error::Error + 'static),
    ) {
        self.push_extra(field.name(), format_args!("{value}"));
    }
}

fn matches_target_prefix(target: &str, prefix: &str) -> bool {
    target == prefix
        || target
            .strip_prefix(prefix)
            .is_some_and(|rest| rest.starts_with("::"))
}

pub fn should_capture_error_log(target: &str) -> bool {
    if matches_target_prefix(target, "zeron_cli::logging") {
        return false;
    }
    if matches_target_prefix(target, "webrtc::peer_connection")
        || matches_target_prefix(target, "rtc::peer_connection")
        || matches_target_prefix(target, "rtc_ice")
        || matches_target_prefix(target, "rtc_sctp")
        || matches_target_prefix(target, "rtc_mdns")
        || matches_target_prefix(target, "rtc_dtls")
        || matches_target_prefix(target, "rtc_stun")
        || matches_target_prefix(target, "rtc_turn")
    {
        return false;
    }
    true
}

fn capture_error_event(event: &tracing::Event<'_>, sink: impl FnOnce(&ErrorLogRecord<'_>)) {
    let meta = event.metadata();
    if *meta.level() != tracing::Level::ERROR {
        return;
    }
    let is_log = meta.target() == "log";
    if !is_log && !should_capture_error_log(meta.target()) {
        return;
    }
    let mut visitor = ErrorFieldVisitor {
        is_log,
        message: String::new(),
        extra: String::new(),
        log_target: None,
        log_module_path: None,
        log_file: None,
        log_line: None,
    };
    event.record(&mut visitor);
    let target = visitor
        .log_target
        .as_deref()
        .or(visitor.log_module_path.as_deref())
        .unwrap_or_else(|| meta.target());
    if !should_capture_error_log(target) {
        return;
    }
    let combined = match (visitor.message.trim(), visitor.extra.trim()) {
        ("", "") => return,
        (msg, "") => msg.to_string(),
        ("", extra) => extra.to_string(),
        (msg, extra) => format!("{msg} ({extra})"),
    };
    sink(&ErrorLogRecord {
        target,
        file: visitor.log_file.as_deref().or_else(|| meta.file()),
        line: visitor.log_line.or_else(|| meta.line()),
        message: &combined,
    });
}

impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for ErrorCaptureLayer {
    fn on_event(
        &self,
        event: &tracing::Event<'_>,
        _ctx: tracing_subscriber::layer::Context<'_, S>,
    ) {
        let Some(sink) = ERROR_LOG_SINK.get() else {
            return;
        };
        capture_error_event(event, sink);
    }
}

fn log_filter(long_running: bool, rust_log: Option<&str>) -> tracing_subscriber::EnvFilter {
    const QUIET_LORO: [&str; 2] = ["loro_internal=warn", "loro=warn"];
    let default_filter = if long_running { "info" } else { "warn" };
    let mut filter = rust_log
        .filter(|v| !v.trim().is_empty())
        .and_then(|v| tracing_subscriber::EnvFilter::try_new(v).ok())
        .unwrap_or_else(|| default_filter.into());
    if !rust_log.is_some_and(|v| v.contains("loro")) {
        for directive in QUIET_LORO {
            if let Ok(directive) = directive.parse() {
                filter = filter.add_directive(directive);
            }
        }
    }
    filter
}

pub fn init_logging(long_running: bool, mode: &str, stderr_only: bool) {
    use tracing_subscriber::layer::SubscriberExt;
    use tracing_subscriber::util::SubscriberInitExt;
    let filter = log_filter(long_running, std::env::var("RUST_LOG").ok().as_deref());
    if stderr_only {
        tracing_subscriber::registry()
            .with(filter)
            .with(
                tracing_subscriber::fmt::layer()
                    .with_ansi(false)
                    .with_writer(std::io::stderr),
            )
            .init();
        return;
    }
    let log_file = long_running
        .then(|| open_log_file(mode))
        .flatten()
        .map(|(file, path)| RotatingLog::new(file, path, LOG_LIMIT));
    let registry = tracing_subscriber::registry()
        .with(filter)
        .with(tracing_subscriber::fmt::layer())
        .with(long_running.then_some(ErrorCaptureLayer));
    match log_file {
        Some(file) => registry
            .with(
                tracing_subscriber::fmt::layer()
                    .with_ansi(false)
                    .with_writer(std::sync::Arc::new(file)),
            )
            .init(),
        None => registry.init(),
    }
}

pub fn long_running_setup() {
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        tracing::error!(panic = %info,
            backtrace = %std::backtrace::Backtrace::force_capture(),
            "application panic");
        zeron_update::transaction::note_trial_panicked(&info.to_string());
        default_hook(info);
    }));
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    spawn_malloc_trimmer();
}

pub fn open_log_file(mode: &str) -> Option<(std::fs::File, std::path::PathBuf)> {
    let dir = paths::data_dir().join("logs");
    open_log_file_in(&dir, mode)
}

const LOG_LIMIT: u64 = 64 * 1024 * 1024;

const KEEP_PREVIOUS: usize = 10;

const HISTORY_LIMIT: u64 = LOG_LIMIT;

fn previous_log(path: &std::path::Path, generation: usize) -> std::path::PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".old");
    if generation > 1 {
        name.push(format!(".{generation}"));
    }
    name.into()
}

fn shift_logs(path: &std::path::Path, keep: usize, limit: u64) -> std::io::Result<()> {
    let _ = std::fs::remove_file(previous_log(path, keep));
    for generation in (1..keep).rev() {
        let _ = std::fs::rename(
            previous_log(path, generation),
            previous_log(path, generation + 1),
        );
    }
    let moved = if keep == 0 {
        std::fs::remove_file(path)
    } else {
        std::fs::rename(path, previous_log(path, 1))
    };
    let mut total = 0u64;
    let mut over = false;
    for generation in 1..=keep {
        let previous = previous_log(path, generation);
        if over {
            let _ = std::fs::remove_file(&previous);
            continue;
        }
        let Ok(meta) = std::fs::metadata(&previous) else {
            continue;
        };
        total = total.saturating_add(meta.len());
        if generation > 1 && total > limit {
            let _ = std::fs::remove_file(&previous);
            over = true;
        }
    }
    moved
}

pub struct RotatingLog {
    state: std::sync::Mutex<LogState>,
    path: std::path::PathBuf,
    limit: u64,
}

struct LogState {
    file: std::fs::File,
    written: u64,
}

impl RotatingLog {
    pub fn new(file: std::fs::File, path: std::path::PathBuf, limit: u64) -> Self {
        let written = file.metadata().map(|meta| meta.len()).unwrap_or(0);
        Self {
            state: std::sync::Mutex::new(LogState { file, written }),
            path,
            limit,
        }
    }

    fn rotate(&self, state: &mut LogState) {
        use std::io::Write as _;
        let _ = state.file.flush();
        state.written = 0;
        if shift_logs(&self.path, KEEP_PREVIOUS, HISTORY_LIMIT).is_err() {
            return;
        }
        if let Ok(file) = std::fs::File::create(&self.path) {
            #[cfg(unix)]
            {
                use std::os::unix::io::AsRawFd;
                unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
            }
            state.file = file;
        }
    }
}

impl std::io::Write for &RotatingLog {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if state.written >= self.limit {
            self.rotate(&mut state);
        }
        let written = state.file.write(buf)?;
        state.written += written as u64;
        Ok(written)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .file
            .flush()
    }
}

fn open_log_file_in(
    dir: &std::path::Path,
    mode: &str,
) -> Option<(std::fs::File, std::path::PathBuf)> {
    std::fs::create_dir_all(dir).ok()?;
    let path = dir.join(format!("zeron-{mode}.log"));
    #[cfg(unix)]
    {
        use std::os::unix::io::AsRawFd;
        let preexisting = path.exists();
        let existing = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)
            .ok()?;
        let rc = unsafe { libc::flock(existing.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
        if rc != 0 {
            let overflow = dir.join(format!("zeron-{mode}.{}.log", std::process::id()));
            return std::fs::File::create(&overflow)
                .ok()
                .map(|file| (file, overflow));
        }
        drop(existing);
        if preexisting {
            let _ = shift_logs(&path, KEEP_PREVIOUS, HISTORY_LIMIT);
        }
        let file = std::fs::File::create(&path).ok()?;
        unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
        sweep_stale_pid_logs(dir, mode);
        Some((file, path))
    }
    #[cfg(not(unix))]
    {
        let _ = shift_logs(&path, KEEP_PREVIOUS, HISTORY_LIMIT);
        std::fs::File::create(&path).ok().map(|file| (file, path))
    }
}

#[cfg(test)]
mod rotating_log_tests {
    use super::{RotatingLog, log_filter};
    use std::io::Write as _;

    #[test]
    fn loro_diagnostics_stay_quiet_whatever_rust_log_says() {
        for (long_running, rust_log) in [(true, None), (true, Some("info")), (false, Some("debug,perf=debug"))] {
            let filter = log_filter(long_running, rust_log).to_string();
            assert!(filter.contains("loro_internal=warn"), "{rust_log:?}: {filter}");
        }
        let chosen = log_filter(true, Some("info,loro_internal=debug")).to_string();
        assert!(chosen.contains("loro_internal=debug") && !chosen.contains("loro_internal=warn"), "{chosen}");
    }

    #[test]
    fn a_log_past_its_limit_moves_to_old_and_starts_over() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("zeron-engine.log");
        let file = std::fs::File::create(&path).unwrap();
        let log = RotatingLog::new(file, path.clone(), 100);
        let mut writer = &log;
        writer.write_all(&[b'a'; 120]).unwrap();
        writer.write_all(b"fresh\n").unwrap();
        writer.flush().unwrap();
        let old = dir.path().join("zeron-engine.log.old");
        assert_eq!(std::fs::metadata(&old).unwrap().len(), 120);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "fresh\n");
    }

    #[test]
    fn rotating_again_keeps_the_log_before_too() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("zeron-headless.log");
        let file = std::fs::File::create(&path).unwrap();
        let log = RotatingLog::new(file, path.clone(), 10);
        let mut writer = &log;
        writer.write_all(b"first-----\n").unwrap();
        writer.write_all(b"second----\n").unwrap();
        writer.write_all(b"third\n").unwrap();
        writer.flush().unwrap();
        let read = |name: &str| std::fs::read_to_string(dir.path().join(name)).unwrap();
        assert_eq!(read("zeron-headless.log"), "third\n");
        assert_eq!(read("zeron-headless.log.old"), "second----\n");
        assert_eq!(read("zeron-headless.log.old.2"), "first-----\n");
    }
}

#[cfg(test)]
mod log_history_tests {
    use super::{previous_log, shift_logs};

    fn launch(path: &std::path::Path, text: &str, keep: usize, limit: u64) {
        if path.exists() {
            shift_logs(path, keep, limit).unwrap();
        }
        std::fs::write(path, text).unwrap();
    }

    fn read(path: &std::path::Path) -> Option<String> {
        std::fs::read_to_string(path).ok()
    }

    #[test]
    fn several_launches_back_are_kept_newest_first() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("zeron-headless.log");
        for n in 1..=5 {
            launch(&path, &format!("launch {n}\n"), 10, 1 << 20);
        }
        assert_eq!(read(&path).as_deref(), Some("launch 5\n"));
        assert_eq!(
            dir.path().join("zeron-headless.log.old"),
            previous_log(&path, 1)
        );
        for (generation, n) in [(1, 4), (2, 3), (3, 2), (4, 1)] {
            assert_eq!(
                read(&previous_log(&path, generation)),
                Some(format!("launch {n}\n")),
                "generation {generation}"
            );
        }
        assert!(!previous_log(&path, 5).exists());
    }

    #[test]
    fn only_so_many_are_kept() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("zeron-headless.log");
        for n in 1..=7 {
            launch(&path, &format!("launch {n}\n"), 3, 1 << 20);
        }
        assert_eq!(read(&previous_log(&path, 1)).as_deref(), Some("launch 6\n"));
        assert_eq!(read(&previous_log(&path, 3)).as_deref(), Some("launch 4\n"));
        assert!(!previous_log(&path, 4).exists());
        let files = std::fs::read_dir(dir.path()).unwrap().count();
        assert_eq!(files, 4, "the log and three before it");
    }

    #[test]
    fn the_oldest_go_once_they_weigh_too_much_but_the_last_one_stays() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("zeron-headless.log");
        launch(&path, &"a".repeat(40), 10, 100);
        launch(&path, &"b".repeat(40), 10, 100);
        launch(&path, &"c".repeat(40), 10, 100);
        launch(&path, &"d".repeat(40), 10, 100);
        assert_eq!(read(&previous_log(&path, 1)), Some("c".repeat(40)));
        assert_eq!(read(&previous_log(&path, 2)), Some("b".repeat(40)));
        assert!(!previous_log(&path, 3).exists());
        launch(&path, &"e".repeat(500), 10, 100);
        launch(&path, "f", 10, 100);
        assert_eq!(read(&previous_log(&path, 1)), Some("e".repeat(500)));
        assert!(!previous_log(&path, 2).exists());
    }
}

#[cfg(all(test, unix))]
mod log_file_tests {
    use super::open_log_file_in;

    #[test]
    fn second_launch_never_rotates_a_live_processes_log() {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        let first = open_log_file_in(dir, "headed").expect("first log");
        assert!(dir.join("zeron-headed.log").is_file());
        let second = open_log_file_in(dir, "headed").expect("second log");
        let pid_path = dir.join(format!("zeron-headed.{}.log", std::process::id()));
        assert!(pid_path.is_file(), "expected pid-suffixed overflow log");
        assert!(
            !dir.join("zeron-headed.log.old").exists(),
            "live canonical log must not be rotated away"
        );
        drop(second);
        drop(first);
        let third = open_log_file_in(dir, "headed").expect("third log");
        assert!(
            dir.join("zeron-headed.log.old").is_file(),
            "rotation resumes"
        );
        drop(third);
    }

    #[test]
    fn each_launch_keeps_the_ones_before() {
        use std::io::Write as _;
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        for n in 1..=3 {
            let (mut file, _) = open_log_file_in(dir, "headless").expect("log");
            writeln!(file, "launch {n}").unwrap();
        }
        let read = |name: &str| std::fs::read_to_string(dir.join(name)).unwrap();
        assert_eq!(read("zeron-headless.log"), "launch 3\n");
        assert_eq!(read("zeron-headless.log.old"), "launch 2\n");
        assert_eq!(read("zeron-headless.log.old.2"), "launch 1\n");
    }
}

#[cfg(test)]
mod error_capture_filter_tests {
    use std::sync::{Arc, Mutex};
    use tracing_subscriber::layer::SubscriberExt;

    use super::{capture_error_event, should_capture_error_log};

    #[derive(Debug, PartialEq, Eq)]
    struct Captured {
        target: String,
        file: Option<String>,
        line: Option<u32>,
        message: String,
    }

    struct RecordingLayer(Arc<Mutex<Vec<Captured>>>);

    impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for RecordingLayer {
        fn on_event(
            &self,
            event: &tracing::Event<'_>,
            _ctx: tracing_subscriber::layer::Context<'_, S>,
        ) {
            capture_error_event(event, |record| {
                self.0.lock().unwrap().push(Captured {
                    target: record.target.to_string(),
                    file: record.file.map(str::to_string),
                    line: record.line,
                    message: record.message.to_string(),
                });
            });
        }
    }

    #[test]
    fn suppresses_transient_webrtc_and_rtc_transport_targets() {
        for target in [
            "webrtc::peer_connection::driver",
            "webrtc::peer_connection::transports::stun_gatherer",
            "webrtc::peer_connection::transports::turn_relayer",
            "webrtc::peer_connection::transports::tcp_transport",
            "rtc::peer_connection::handler::demuxer",
            "rtc_ice::agent::agent_selector",
            "rtc_sctp::association::stream",
            "rtc_mdns::proto",
            "rtc_dtls::handshake",
            "rtc_stun::client",
            "rtc_turn::client",
            "zeron_cli::logging",
        ] {
            assert!(
                !should_capture_error_log(target),
                "expected {target} to be filtered from engine_error telemetry"
            );
        }
    }

    #[test]
    fn preserves_real_zeron_engine_and_preview_error_targets() {
        for target in [
            "zeron_engine::doc_host",
            "zeron_sync::chat_client",
            "zeron_preview::peer",
            "zeron_preview::service",
            "zeron_engine::workspace_search",
            "webrtc::runtime::tokio",
            "webrtc_other::module",
        ] {
            assert!(
                should_capture_error_log(target),
                "expected {target} to remain captured in engine_error telemetry"
            );
        }
    }

    #[test]
    fn captures_real_errors_and_filters_bridged_log_webrtc_events() {
        let recorded = Arc::new(Mutex::new(Vec::new()));
        let subscriber = tracing_subscriber::registry().with(RecordingLayer(recorded.clone()));
        tracing::subscriber::with_default(subscriber, || {
            tracing::event!(
                target: "log",
                tracing::Level::ERROR,
                { "log.target" } = "webrtc::peer_connection::driver",
                { "log.module_path" } = "webrtc::peer_connection::driver",
                { "log.file" } = "driver.rs",
                { "log.line" } = 1476u64,
                "Failed to send UDP: No route to host"
            );
            tracing::event!(
                target: "log",
                tracing::Level::ERROR,
                { "log.target" } = "webrtc::peer_connection::transports::stun_gatherer",
                { "log.file" } = "stun_gatherer.rs",
                { "log.line" } = 112u64,
                "STUN transaction failed: TransactionTimeOut"
            );
            tracing::event!(
                target: "log",
                tracing::Level::ERROR,
                { "log.target" } = "some_real_crate::storage",
                { "log.file" } = "storage.rs",
                { "log.line" } = 42u64,
                "disk quota exceeded"
            );
            tracing::error!(target: "zeron_engine::doc_host", "real engine error");
        });
        let captured = recorded.lock().unwrap();
        assert_eq!(captured.len(), 2);
        assert_eq!(
            captured[0],
            Captured {
                target: "some_real_crate::storage".into(),
                file: Some("storage.rs".into()),
                line: Some(42),
                message: "disk quota exceeded".into(),
            }
        );
        assert_eq!(captured[1].target, "zeron_engine::doc_host");
        assert_eq!(captured[1].message, "real engine error");
    }
}

#[cfg(unix)]
fn sweep_stale_pid_logs(dir: &std::path::Path, mode: &str) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let prefix = format!("zeron-{mode}.");
    let week = std::time::Duration::from_secs(7 * 24 * 60 * 60);
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        let Some(middle) = name
            .strip_prefix(&prefix)
            .and_then(|rest| rest.strip_suffix(".log"))
        else {
            continue;
        };
        if !middle.chars().all(|c| c.is_ascii_digit()) {
            continue;
        }
        let stale = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age > week);
        if stale {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}
