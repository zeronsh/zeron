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

const MAX_BREADCRUMBS: usize = 20;
const DEDUP_WINDOW: Duration = Duration::from_secs(60);
const MAX_SPOOL_FILES: usize = 50;
const MAX_SPOOL_AGE: Duration = Duration::from_secs(7 * 24 * 60 * 60);

#[derive(Clone)]
struct Breadcrumb {
    at: i64,
    category: String,
    message: String,
}

#[derive(Default)]
struct State {
    engine_version: Option<String>,
    screen: Option<String>,
    breadcrumbs: VecDeque<Breadcrumb>,
    dedup: HashMap<String, Instant>,
}

struct Reporter {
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
    let data_dir = crate::engine::data_dir();
    let enabled = data_dir
        .as_deref()
        .is_none_or(zeron_proto::error_reporting_preference);
    ENABLED.store(enabled, Ordering::Release);
    let spool_dir = data_dir.as_ref().map(|d| d.join("crash-reports"));

    let reporter = Arc::new(Reporter {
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

        if spool_to_disk && let Some(dir) = &self.spool_dir {
            if self.write_spool_file(dir, &event).is_some() {
                prune_spool(dir);
            }
        } else {
            eprintln!("zeron-zgx: {kind}: {scrubbed_msg}");
        }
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

}

fn prune_spool(dir: &Path) {
    let Ok(entries) = fs::read_dir(dir) else { return };
    let mut files: Vec<_> = entries.flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
        .map(|entry| entry.path())
        .filter(|path| path.file_name().and_then(|name| name.to_str()).is_some_and(|name| {
            name.starts_with("desktop-") && name.ends_with(".json")
        }))
        .collect();
    files.sort();
    let extra = files.len().saturating_sub(MAX_SPOOL_FILES);
    for (index, path) in files.into_iter().enumerate() {
        let old = fs::metadata(&path).and_then(|meta| meta.modified()).ok()
            .and_then(|modified| SystemTime::now().duration_since(modified).ok())
            .is_some_and(|age| age > MAX_SPOOL_AGE);
        if old || index < extra {
            let _ = fs::remove_file(path);
        }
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
