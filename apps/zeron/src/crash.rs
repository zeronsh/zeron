//! Engine crash & error capture:
//! - Installs a Rust panic hook that spools scrubbed panic details (message,
//!   `file:line:col`, thread name, forced backtrace, engine version,
//!   platform/arch) atomically into `<data_dir>/crash-reports/` as JSON.
//! - Registers a zero-hot-path-overhead `tracing::error!` sink (via
//!   `zeron_cli::set_error_log_sink`) that deduplicates and spools non-panicking
//!   engine errors (`kind: "engine_error"`) with a strict fixed-cap ring buffer
//!   and per-process cap.
//! - Provides a one-shot startup uploader (`maybe_spawn_startup_upload`) for
//!   headless / Cloud engines that runs **only** if spooled `.json` files
//!   already exist on disk (zero tasks, zero HTTP clients, zero idle memory
//!   when the spool directory is empty).
//!
//! Opt out with `ZERON_DISABLE_ERROR_REPORTING=1`.

use std::{
    backtrace::Backtrace,
    cell::Cell,
    path::{Path, PathBuf},
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use serde_json::{Value as Json, json};
use zeron_cli::ErrorLogRecord;

const MAX_MESSAGE_BYTES: usize = 4 * 1024;
const MAX_STACK_BYTES: usize = 32 * 1024;
const MAX_SPOOL_FILES: usize = 32;
const MAX_SPOOL_AGE: Duration = Duration::from_secs(7 * 24 * 60 * 60);
const MAX_BATCH: usize = 10;
const UPLOAD_TIMEOUT: Duration = Duration::from_secs(6);
/// Fixed-cap ring size for `tracing::error!` dedup (zero heap memory until first error).
const ERROR_DEDUP_SLOTS: usize = 16;
/// Cooldown before the same `(target, location, headline)` error can spool again.
const ERROR_DEDUP_WINDOW: Duration = Duration::from_secs(5 * 60);
/// Hard cap on spooled `engine_error` events per engine process lifetime.
const MAX_SESSION_ENGINE_ERRORS: usize = 20;

static INSTALLED: AtomicBool = AtomicBool::new(false);
static SPOOL_SEQ: AtomicU64 = AtomicU64::new(0);
static CRASH_DIR: OnceLock<PathBuf> = OnceLock::new();
static ENGINE_SOURCE: OnceLock<&'static str> = OnceLock::new();
static ERROR_DEDUP: Mutex<Option<ErrorDedupRing>> = Mutex::new(None);

thread_local! {
    static IN_PANIC_HOOK: Cell<bool> = const { Cell::new(false) };
    static IN_ERROR_SINK: Cell<bool> = const { Cell::new(false) };
}

struct ErrorDedupRing {
    entries: Vec<(u64, Instant)>,
    next_slot: usize,
    total_spooled: usize,
}

impl ErrorDedupRing {
    fn new() -> Self {
        Self {
            entries: Vec::new(),
            next_slot: 0,
            total_spooled: 0,
        }
    }

    fn should_record(&mut self, sig_hash: u64, now: Instant) -> bool {
        if self.total_spooled >= MAX_SESSION_ENGINE_ERRORS {
            return false;
        }
        for (hash, seen_at) in &mut self.entries {
            if *hash == sig_hash {
                if now.duration_since(*seen_at) < ERROR_DEDUP_WINDOW {
                    return false;
                }
                *seen_at = now;
                self.total_spooled += 1;
                return true;
            }
        }
        if self.entries.len() < ERROR_DEDUP_SLOTS {
            self.entries.push((sig_hash, now));
        } else {
            self.entries[self.next_slot] = (sig_hash, now);
            self.next_slot = (self.next_slot + 1) % ERROR_DEDUP_SLOTS;
        }
        self.total_spooled += 1;
        true
    }
}

fn reporting_disabled() -> bool {
    if cfg!(test) {
        return true;
    }
    matches!(
        std::env::var("ZERON_DISABLE_ERROR_REPORTING")
            .ok()
            .as_deref()
            .map(str::trim),
        Some("1" | "true" | "TRUE" | "yes" | "YES")
    )
}

fn detect_engine_source(data_dir: &Path) -> &'static str {
    if data_dir.join("runner.json").is_file() {
        "cloud"
    } else {
        "engine"
    }
}

/// Install the process-wide engine panic spool hook and `tracing::error!` sink
/// (idempotent). Spawns zero threads and allocates zero buffers at idle.
pub fn install_panic_hook() {
    if reporting_disabled() {
        return;
    }
    if INSTALLED.swap(true, Ordering::SeqCst) {
        return;
    }
    let data_dir = crate::paths::data_dir();
    let source = detect_engine_source(&data_dir);
    let crash_dir = data_dir.join("crash-reports");
    let _ = CRASH_DIR.set(crash_dir.clone());
    let _ = ENGINE_SOURCE.set(source);

    zeron_cli::set_error_log_sink(on_tracing_error);

    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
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
                let event = build_engine_panic_event(
                    source,
                    &message,
                    location.as_deref(),
                    Some(&backtrace),
                    &thread_name,
                    now_ms(),
                );
                spool_event(&crash_dir, "engine", &event);
            }));
            IN_PANIC_HOOK.with(|flag| flag.set(false));
        }
        prev(info);
    }));
}

fn on_tracing_error(record: &ErrorLogRecord<'_>) {
    if IN_PANIC_HOOK.with(Cell::get) {
        return;
    }
    let already_in = IN_ERROR_SINK.with(|flag| flag.replace(true));
    if already_in {
        return;
    }
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let Some(crash_dir) = CRASH_DIR.get() else {
            return;
        };
        let source = ENGINE_SOURCE.get().copied().unwrap_or("engine");
        let location = match (record.file, record.line) {
            (Some(f), Some(l)) => Some(format!("{f}:{l}")),
            (Some(f), None) => Some(f.to_string()),
            _ => Some(record.target.to_string()),
        };
        let sig = hash_error_signature(record.target, location.as_deref(), record.message);
        let allow = {
            let mut guard = ERROR_DEDUP
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let ring = guard.get_or_insert_with(ErrorDedupRing::new);
            ring.should_record(sig, Instant::now())
        };
        if !allow {
            return;
        }
        let event = build_engine_error_event(
            source,
            record.target,
            record.message,
            location.as_deref(),
            now_ms(),
        );
        spool_event(crash_dir, "engine-err", &event);
    }));
    IN_ERROR_SINK.with(|flag| flag.set(false));
}

fn hash_error_signature(target: &str, location: Option<&str>, message: &str) -> u64 {
    // Compact FNV-1a 64-bit hash over target + location + first line of message.
    const OFFSET: u64 = 0xcbf29ce484222325;
    const PRIME: u64 = 0x100000001b3;
    let mut h = OFFSET;
    let feed = |h: &mut u64, bytes: &[u8]| {
        for &b in bytes {
            *h ^= u64::from(b);
            *h = h.wrapping_mul(PRIME);
        }
        *h ^= 0xff;
        *h = h.wrapping_mul(PRIME);
    };
    feed(&mut h, target.as_bytes());
    if let Some(loc) = location {
        feed(&mut h, loc.as_bytes());
    }
    let head = message.lines().next().unwrap_or(message);
    let prefix_len = head.len().min(120);
    feed(&mut h, &head.as_bytes()[..prefix_len]);
    h
}

/// One-shot startup crash spool drain for headless / Cloud engines.
/// Checks synchronously whether `<data_dir>/crash-reports/` contains any `.json`
/// files; if empty (the 99.99% case), returns immediately with zero tasks,
/// zero HTTP clients, and zero memory overhead.
pub fn maybe_spawn_startup_upload(data_dir: PathBuf, edge_url: String) {
    if reporting_disabled() {
        return;
    }
    let crash_dir = data_dir.join("crash-reports");
    if !has_spooled_json(&crash_dir) {
        return;
    }
    tokio::spawn(async move {
        // Brief settle delay so Cloud sandbox networking/DNS is ready after wake.
        tokio::time::sleep(Duration::from_secs(3)).await;
        drain_spool_async(&data_dir, &crash_dir, &edge_url).await;
    });
}

fn has_spooled_json(crash_dir: &Path) -> bool {
    let Ok(entries) = std::fs::read_dir(crash_dir) else {
        return false;
    };
    entries
        .flatten()
        .any(|e| e.path().extension().and_then(|s| s.to_str()) == Some("json"))
}

fn resolve_upload_edge_url(data_dir: &Path, default_edge_url: &str) -> String {
    // Cloud runners store their enrolled edge URL in `runner.json`.
    if let Ok(raw) = std::fs::read_to_string(data_dir.join("runner.json"))
        && let Ok(parsed) = serde_json::from_str::<Json>(&raw)
        && let Some(url) = parsed
            .get("edge_url")
            .or_else(|| parsed.get("edgeUrl"))
            .and_then(|v| v.as_str())
        && !url.trim().is_empty()
    {
        return url.trim().to_string();
    }
    default_edge_url.to_string()
}

fn read_optional_session_bearer(data_dir: &Path) -> Option<String> {
    // Read-only best-effort bearer for user attribution; never rotates tokens.
    let raw = std::fs::read_to_string(data_dir.join("session.json")).ok()?;
    let parsed: Json = serde_json::from_str(&raw).ok()?;
    parsed
        .get("access_token")
        .or_else(|| parsed.get("accessToken"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
}

async fn drain_spool_async(data_dir: &Path, crash_dir: &Path, default_edge_url: &str) {
    let Ok(entries) = std::fs::read_dir(crash_dir) else {
        return;
    };
    let now = SystemTime::now();
    let mut files: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("json"))
        .collect();
    if files.is_empty() {
        return;
    }
    files.sort();
    if files.len() > MAX_SPOOL_FILES {
        let excess = files.len() - MAX_SPOOL_FILES;
        for old in files.drain(..excess) {
            let _ = std::fs::remove_file(old);
        }
    }

    let mut fresh = Vec::new();
    for path in files {
        let expired = std::fs::metadata(&path)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|m| now.duration_since(m).ok())
            .is_some_and(|age| age > MAX_SPOOL_AGE);
        if expired {
            let _ = std::fs::remove_file(&path);
        } else {
            fresh.push(path);
        }
    }
    if fresh.is_empty() {
        return;
    }

    // Ephemeral HTTP client dropped immediately when this one-shot task exits.
    let Ok(client) = reqwest::Client::builder()
        .timeout(UPLOAD_TIMEOUT)
        .pool_max_idle_per_host(0)
        .build()
    else {
        return;
    };
    let edge_url = resolve_upload_edge_url(data_dir, default_edge_url);
    let url = format!("{}/telemetry/errors", edge_url.trim_end_matches('/'));
    let bearer = read_optional_session_bearer(data_dir);

    for chunk in fresh.chunks(MAX_BATCH) {
        let mut events = Vec::with_capacity(chunk.len());
        let mut valid_paths = Vec::with_capacity(chunk.len());
        for path in chunk {
            let Ok(bytes) = std::fs::read(path) else {
                continue;
            };
            match serde_json::from_slice::<Json>(&bytes) {
                Ok(ev) => {
                    events.push(ev);
                    valid_paths.push(path.clone());
                }
                Err(_) => {
                    let _ = std::fs::remove_file(path);
                }
            }
        }
        if events.is_empty() {
            continue;
        }
        let payload = if events.len() == 1 {
            events[0].clone()
        } else {
            json!({ "events": events })
        };
        let mut req = client.post(&url).json(&payload);
        if let Some(token) = &bearer {
            req = req.bearer_auth(token);
        }
        match req.send().await {
            Ok(resp) => {
                let code = resp.status().as_u16();
                if (200..300).contains(&code) || ((400..500).contains(&code) && code != 429) {
                    for path in valid_paths {
                        let _ = std::fs::remove_file(path);
                    }
                } else {
                    break;
                }
            }
            Err(_) => break,
        }
    }
}

fn panic_payload_message(payload: &(dyn std::any::Any + Send)) -> String {
    if let Some(s) = payload.downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else {
        "engine panic".into()
    }
}

fn build_engine_panic_event(
    source: &str,
    message: &str,
    location: Option<&str>,
    stack: Option<&str>,
    thread_name: &str,
    created_at: i64,
) -> Json {
    json!({
        "kind": "engine_panic",
        "severity": "fatal",
        "source": source,
        "message": truncate_utf8(&scrub_text(message), MAX_MESSAGE_BYTES),
        "location": location.map(|l| truncate_utf8(&scrub_text(l), 512)),
        "stack": stack.map(|s| truncate_utf8(&scrub_text(s), MAX_STACK_BYTES)),
        "engineVersion": zeron_update::current_version(),
        "platform": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "context": {
            "thread": scrub_text(thread_name),
            "pid": std::process::id(),
            "buildId": zeron_engine::build_id(),
        },
        "createdAt": created_at,
    })
}

fn build_engine_error_event(
    source: &str,
    target: &str,
    message: &str,
    location: Option<&str>,
    created_at: i64,
) -> Json {
    json!({
        "kind": "engine_error",
        "severity": "error",
        "source": source,
        "message": truncate_utf8(&scrub_text(message), MAX_MESSAGE_BYTES),
        "location": location.map(|l| truncate_utf8(&scrub_text(l), 512)),
        "engineVersion": zeron_update::current_version(),
        "platform": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "context": {
            "target": scrub_text(target),
            "pid": std::process::id(),
            "buildId": zeron_engine::build_id(),
        },
        "createdAt": created_at,
    })
}

fn spool_event(crash_dir: &Path, prefix: &str, event: &Json) -> Option<PathBuf> {
    if std::fs::create_dir_all(crash_dir).is_err() {
        return None;
    }
    let existing = std::fs::read_dir(crash_dir)
        .ok()
        .map(|it| it.flatten().count())
        .unwrap_or(0);
    if existing >= MAX_SPOOL_FILES {
        return None;
    }
    let bytes = serde_json::to_vec(event).ok()?;
    let seq = SPOOL_SEQ.fetch_add(1, Ordering::Relaxed);
    let ts = now_ms();
    let pid = std::process::id();
    let tmp = crash_dir.join(format!(".{prefix}-{ts}-{pid}-{seq}.tmp"));
    let final_path = crash_dir.join(format!("{prefix}-{ts}-{pid}-{seq}.json"));
    if std::fs::write(&tmp, &bytes).is_ok() && std::fs::rename(&tmp, &final_path).is_ok() {
        Some(final_path)
    } else {
        let _ = std::fs::remove_file(&tmp);
        None
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn truncate_utf8(input: &str, max_bytes: usize) -> String {
    if input.len() <= max_bytes {
        return input.to_string();
    }
    let mut end = max_bytes;
    while end > 0 && !input.is_char_boundary(end) {
        end -= 1;
    }
    input[..end].to_string()
}

/// Scrub local usernames in filesystem paths and common bearer/API secrets.
pub fn scrub_text(input: &str) -> String {
    let mut out = scrub_path_segment(input, "/Users/", '/');
    out = scrub_path_segment(&out, "/home/", '/');
    out = scrub_path_segment(&out, "\\Users\\", '\\');
    out = scrub_prefixed_token(&out, "Bearer ");
    out = scrub_prefixed_token(&out, "bearer ");
    for prefix in ["sk_", "ghp_", "gho_", "github_pat_", "workos_"] {
        out = scrub_secret_prefix(&out, prefix);
    }
    out
}

fn scrub_path_segment(input: &str, marker: &str, sep: char) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(idx) = rest.find(marker) {
        out.push_str(&rest[..idx + marker.len()]);
        rest = &rest[idx + marker.len()..];
        let seg_end = rest
            .find(|c: char| {
                c == sep || c.is_whitespace() || matches!(c, '"' | '\'' | ')' | ']' | ':' | ',')
            })
            .unwrap_or(rest.len());
        if seg_end > 0 {
            out.push_str("<redacted>");
            rest = &rest[seg_end..];
        }
    }
    out.push_str(rest);
    out
}

fn scrub_prefixed_token(input: &str, prefix: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(idx) = rest.find(prefix) {
        out.push_str(&rest[..idx + prefix.len()]);
        rest = &rest[idx + prefix.len()..];
        let tok_end = rest
            .find(|c: char| {
                !(c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '+' | '/' | '='))
            })
            .unwrap_or(rest.len());
        if tok_end >= 8 {
            out.push_str("<redacted>");
            rest = &rest[tok_end..];
        } else {
            out.push_str(&rest[..tok_end]);
            rest = &rest[tok_end..];
        }
    }
    out.push_str(rest);
    out
}

fn scrub_secret_prefix(input: &str, prefix: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(idx) = rest.find(prefix) {
        out.push_str(&rest[..idx]);
        rest = &rest[idx..];
        let tok_end = rest
            .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '_' | '-')))
            .unwrap_or(rest.len());
        if tok_end >= prefix.len() + 8 {
            out.push_str("<redacted>");
            rest = &rest[tok_end..];
        } else {
            out.push_str(&rest[..tok_end]);
            rest = &rest[tok_end..];
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scrubs_paths_and_tokens() {
        let raw = "panic at /Users/alice/.zeron/db and /home/bob/work with Bearer eyJhbGciOiJIUzI1NiJ9.payload.sig and sk_live_1234567890abcdef";
        let clean = scrub_text(raw);
        assert!(!clean.contains("alice"));
        assert!(!clean.contains("bob"));
        assert!(!clean.contains("eyJhbGci"));
        assert!(!clean.contains("sk_live_"));
        assert!(clean.contains("/Users/<redacted>/.zeron/db"));
        assert!(clean.contains("/home/<redacted>/work"));
        assert!(clean.contains("Bearer <redacted>"));
    }

    #[test]
    fn spools_engine_panic_json_atomically() {
        let dir = tempfile::tempdir().unwrap();
        let event = build_engine_panic_event(
            "engine",
            "database locked at /Users/alice/zeron.db",
            Some("crates/engine/src/store.rs:88:12"),
            Some("0: zeron_engine::store::open"),
            "tokio-runtime-worker",
            1_700_000_000_000,
        );
        let written = spool_event(dir.path(), "engine", &event).expect("should spool");
        assert!(written.extension().and_then(|e| e.to_str()) == Some("json"));
        let parsed: Json = serde_json::from_slice(&std::fs::read(&written).unwrap()).unwrap();
        assert_eq!(parsed["kind"], "engine_panic");
        assert_eq!(parsed["severity"], "fatal");
        assert_eq!(parsed["source"], "engine");
        assert_eq!(
            parsed["message"],
            "database locked at /Users/<redacted>/zeron.db"
        );
        assert_eq!(parsed["location"], "crates/engine/src/store.rs:88:12");
        assert_eq!(parsed["context"]["thread"], "tokio-runtime-worker");
    }

    #[test]
    fn dedup_ring_suppresses_repeats_and_caps_session_volume() {
        let mut ring = ErrorDedupRing::new();
        let t0 = Instant::now();
        let sig = hash_error_signature("zeron_engine::sync", Some("sync.rs:42"), "failed to flush");
        assert!(ring.should_record(sig, t0));
        assert!(!ring.should_record(sig, t0 + Duration::from_secs(30)));
        assert!(ring.should_record(sig, t0 + ERROR_DEDUP_WINDOW + Duration::from_secs(1)));

        // Different errors up to the session cap are bounded.
        let mut accepted = 2;
        for i in 0..50u64 {
            if ring.should_record(1000 + i, t0) {
                accepted += 1;
            }
        }
        assert_eq!(accepted, MAX_SESSION_ENGINE_ERRORS);
        assert!(ring.entries.len() <= ERROR_DEDUP_SLOTS);
    }

    #[test]
    fn detects_cloud_runner_source_and_edge_url() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(detect_engine_source(dir.path()), "engine");
        assert!(!has_spooled_json(dir.path()));

        std::fs::write(
            dir.path().join("runner.json"),
            r#"{"edge_url":"https://edge-staging.zeron.sh"}"#,
        )
        .unwrap();
        assert_eq!(detect_engine_source(dir.path()), "cloud");
        assert_eq!(
            resolve_upload_edge_url(dir.path(), "https://edge.zeron.sh"),
            "https://edge-staging.zeron.sh"
        );
    }
}
