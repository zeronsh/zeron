//! Mobile / thin-client Rust crash capture (`crates/client`, shared by iOS and
//! Android via `zeron-mobile`):
//! - Installs a process-wide Rust panic hook that spools scrubbed panic details
//!   (`kind: "mobile_crash"`, `severity: "fatal"`, `source: "ios"|"android"|"other"`)
//!   atomically into `<data_dir>/crash-reports/`.
//! - Provides a one-shot startup uploader (`maybe_spawn_startup_upload`) that
//!   checks synchronously for existing `.json` spool files and returns
//!   immediately with **zero tasks, zero HTTP clients, and zero idle memory**
//!   when no crashes are pending.
//!
//! Opt out with `ZERON_DISABLE_ERROR_REPORTING=1`. Disabled in `#[cfg(test)]`.

use std::{
    backtrace::Backtrace,
    cell::Cell,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use serde_json::{Value as Json, json};

const MAX_MESSAGE_BYTES: usize = 4 * 1024;
const MAX_STACK_BYTES: usize = 32 * 1024;
const MAX_SPOOL_FILES: usize = 32;
const MAX_SPOOL_AGE: Duration = Duration::from_secs(7 * 24 * 60 * 60);
const MAX_BATCH: usize = 10;
const UPLOAD_TIMEOUT: Duration = Duration::from_secs(6);

static INSTALLED: AtomicBool = AtomicBool::new(false);
static SPOOL_SEQ: AtomicU64 = AtomicU64::new(0);

thread_local! {
    static IN_PANIC_HOOK: Cell<bool> = const { Cell::new(false) };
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

fn client_source() -> &'static str {
    if cfg!(target_os = "ios") {
        "ios"
    } else if cfg!(target_os = "android") {
        "android"
    } else {
        "other"
    }
}

/// Install the process-wide Rust panic hook for the shared mobile/thin client
/// (idempotent). Spawns zero threads and allocates zero idle buffers.
pub(crate) fn install_panic_hook(data_dir: &Path, device_id: &str) {
    if reporting_disabled() {
        return;
    }
    if INSTALLED.swap(true, Ordering::SeqCst) {
        return;
    }
    let crash_dir = data_dir.join("crash-reports");
    let device_id = device_id.to_owned();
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
                let event = build_mobile_panic_event(
                    &message,
                    location.as_deref(),
                    Some(&backtrace),
                    &thread_name,
                    &device_id,
                    now_ms(),
                );
                spool_event(&crash_dir, &event);
            }));
            IN_PANIC_HOOK.with(|flag| flag.set(false));
        }
        prev(info);
    }));
}

/// One-shot startup drain for `<data_dir>/crash-reports/*.json`.
/// Returns immediately with zero tasks or allocations if no crash files exist.
pub(crate) fn maybe_spawn_startup_upload(
    data_dir: PathBuf,
    edge_base: String,
    bearer: Option<String>,
) {
    if reporting_disabled() {
        return;
    }
    let crash_dir = data_dir.join("crash-reports");
    if !has_spooled_json(&crash_dir) {
        return;
    }
    crate::runtime::shared().spawn(async move {
        tokio::time::sleep(Duration::from_secs(2)).await;
        drain_spool_async(&crash_dir, &edge_base, bearer.as_deref()).await;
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

async fn drain_spool_async(crash_dir: &Path, edge_base: &str, bearer: Option<&str>) {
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

    // Ephemeral client with 0 idle pooled sockets: drops cleanly when done.
    let Ok(client) = reqwest::Client::builder()
        .timeout(UPLOAD_TIMEOUT)
        .pool_max_idle_per_host(0)
        .build()
    else {
        return;
    };
    let url = format!("{}/telemetry/errors", edge_base.trim_end_matches('/'));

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
        if let Some(token) = bearer {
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
        "mobile core panic".into()
    }
}

fn build_mobile_panic_event(
    message: &str,
    location: Option<&str>,
    stack: Option<&str>,
    thread_name: &str,
    device_id: &str,
    created_at: i64,
) -> Json {
    json!({
        "kind": "mobile_crash",
        "severity": "fatal",
        "source": client_source(),
        "message": truncate_utf8(&scrub_text(message), MAX_MESSAGE_BYTES),
        "location": location.map(|l| truncate_utf8(&scrub_text(l), 512)),
        "stack": stack.map(|s| truncate_utf8(&scrub_text(s), MAX_STACK_BYTES)),
        "appVersion": env!("CARGO_PKG_VERSION"),
        "platform": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "deviceId": device_id,
        "context": {
            "thread": scrub_text(thread_name),
        },
        "createdAt": created_at,
    })
}

fn spool_event(crash_dir: &Path, event: &Json) -> Option<PathBuf> {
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
    let tmp = crash_dir.join(format!(".mobile-{ts}-{pid}-{seq}.tmp"));
    let final_path = crash_dir.join(format!("mobile-{ts}-{pid}-{seq}.json"));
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

pub(crate) fn scrub_text(input: &str) -> String {
    let mut out = scrub_path_segment(input, "/Users/", '/');
    out = scrub_path_segment(&out, "/home/", '/');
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
    fn spools_and_scrubs_mobile_panic_event() {
        let dir = tempfile::tempdir().unwrap();
        assert!(!has_spooled_json(dir.path()));

        let ev = build_mobile_panic_event(
            "slice index out of bounds for /Users/alice/app with Bearer eyJhbGciOiJIUzI1NiJ9.a.b",
            Some("crates/client/src/session/transcript.rs:112:9"),
            Some("0: zeron_client::session::apply"),
            "tokio-runtime-worker",
            "dev_mobile_1",
            1_700_000_000_000,
        );
        let path = spool_event(dir.path(), &ev).expect("should spool");
        assert!(has_spooled_json(dir.path()));
        let parsed: Json = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(parsed["kind"], "mobile_crash");
        assert_eq!(parsed["severity"], "fatal");
        assert_eq!(parsed["deviceId"], "dev_mobile_1");
        assert!(!parsed["message"].as_str().unwrap().contains("alice"));
        assert!(!parsed["message"].as_str().unwrap().contains("eyJhbGci"));
    }
}
