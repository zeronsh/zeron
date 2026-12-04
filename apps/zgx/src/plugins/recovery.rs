//! When a plugin fails, Zeron goes on as if it weren't there, at once and
//! with the window's state kept: no placeholder, no broken screen. (A
//! template's files are blamed in `live`, where it's known which of the
//! window's files are the template's.)
//!
//! Every script error reaches the host (`ScriptHost::on_error`), and says
//! where it came from: a plugin's own VM's errors are named for it (`<id>:
//! runtime error: …`: its init, a contribution's build, a filter, an
//! effect), and a module it replaced, run as the app's, names a file in its
//! snapshot. The plugin is withdrawn, its contributions, filters and
//! replacements with it, until a new version or an edit of it arrives.
//!
//! Each failure is told once (`Failures::fail` answers whether it's new).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::Read as _;
use std::path::{Path, PathBuf};

use sha2::Digest as _;
use zgx_script::Plugin;

/// Normalize a path string for exact entry-path comparison across macOS
/// `/private` aliases and Windows/Unix path separators.
fn normalized_entry_key(path: &str) -> String {
    let slashes = path.replace('\\', "/");
    slashes.strip_prefix("/private").unwrap_or(&slashes).to_owned()
}

/// Match a direct file-open error line emitted by zgx-script's loader
/// (`<exact plugin.entry>: <OS error>`), returning `(plugin_id, entry_path)`.
/// Matches ONLY at column 0 against a loaded plugin's exact entry path so one
/// plugin can never frame another by mentioning its path inside an error
/// message (R26).
fn direct_entry_match(line: &str, plugins: &[Plugin]) -> Option<(String, PathBuf)> {
    let line_norm = normalized_entry_key(line);
    for plugin in plugins {
        let entry_norm = normalized_entry_key(&plugin.entry.to_string_lossy());
        if !entry_norm.is_empty()
            && line_norm
                .strip_prefix(&entry_norm)
                .is_some_and(|rest| rest.starts_with(": "))
        {
            return Some((plugin.name.clone(), plugin.entry.clone()));
        }
    }
    None
}

/// All plugins blamed by a contiguous leading block of direct loader
/// entry-open diagnostics (`<entry>: <os error>`, possibly multiline when
/// several plugins failed to open in the same load pass, e.g. localized
/// Windows `os error 3` after an engine restart).
///
/// Stops at the first non-matching line so a mixed report containing a VM or
/// app runtime error whose body/traceback happens to mention another plugin's
/// entry path can never withdraw an unrelated plugin (R26).
pub fn missing_entry_failures(error: &str, plugins: &[Plugin]) -> Vec<(String, PathBuf)> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for line in error.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let Some((id, entry)) = direct_entry_match(line, plugins) else {
            break;
        };
        if seen.insert(id.clone()) {
            out.push((id, entry));
        }
    }
    out
}

/// The plugin `error` is on, of those loaded, if any: the VM it names
/// first (a plugin's own), else a direct loader entry-open failure
/// (`<plugin.entry>: <os error>`), else the file it's at, exactly (a module a
/// plugin replaced, run as the app's), never words anywhere in it (one
/// plugin's message naming another's snapshot once had that one withdrawn).
pub fn blame(error: &str, plugins: &[Plugin]) -> Option<String> {
    if let Some(plugin) = plugins.iter().find(|p| error.starts_with(&format!("{}: ", p.name))) {
        return Some(plugin.name.clone());
    }
    // Direct entry-open error from zgx-script (no VM prefix, no `:line:`).
    if let Some(first) = error.lines().map(str::trim).find(|l| !l.is_empty())
        && let Some((id, _)) = direct_entry_match(first, plugins)
    {
        return Some(id);
    }
    // A file of its snapshot, run as the app's: where the error is.
    let at = Path::new(located(error)?);
    plugins
        .iter()
        .find(|p| p.entry.parent().is_some_and(|dir| within(at, dir)))
        .map(|p| p.name.clone())
}

fn located(error: &str) -> Option<&str> {
    let line = error.lines().next()?;
    let rest = line.split_once(" error: ").map_or(line, |(_, rest)| rest);
    let end = rest.find(".luau:")? + ".luau".len();
    rest[end + 1..].starts_with(|c: char| c.is_ascii_digit()).then(|| &rest[..end])
}

fn within(file: &std::path::Path, dir: &std::path::Path) -> bool {
    if dir.as_os_str().is_empty() {
        return false;
    }
    let bare = |p: &std::path::Path| p.strip_prefix("/private").map(|rest| std::path::Path::new("/").join(rest)).unwrap_or_else(|_| p.to_path_buf());
    bare(file).starts_with(bare(dir))
}

#[derive(Default)]
pub struct Failures {
    by: HashMap<String, (String, String)>,
}

impl Failures {
    pub fn fail(&mut self, what: &str, version: &str, why: &str) -> bool {
        match self.by.get(what) {
            Some((v, _)) if v == version => false,
            _ => {
                self.by.insert(what.into(), (version.into(), first_line(why)));
                true
            }
        }
    }

    pub fn holds(&mut self, what: &str, version: &str) -> bool {
        match self.by.get(what) {
            Some((v, _)) if v == version => true,
            Some(_) => {
                self.by.remove(what);
                false
            }
            None => false,
        }
    }

    pub fn forget(&mut self, what: &str) {
        self.by.remove(what);
    }

    pub fn forget_under(&mut self, prefix: &str) -> bool {
        let before = self.by.len();
        self.by.retain(|what, _| !what.starts_with(prefix));
        self.by.len() != before
    }

    pub fn why(&self, what: &str) -> Option<&str> {
        self.by.get(what).map(|(_, why)| why.as_str())
    }
}

/// Outcome of recording a direct missing-entry failure for `(id, entry)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MissingDisposition {
    /// First failure for this `(id, entry)`: caller should request one
    /// verified `ListPlugins` rescan carrying this unique request token.
    RequestRescan(u64),
    /// A verified rescan or reload is already in flight for this `(id, entry)`:
    /// coalesce without withdrawing or spawning a duplicate rescan.
    PendingRescan,
    /// A verified rescan already ran for this `(id, entry)`: caller should
    /// withdraw the plugin now.
    Exhausted,
}

/// A unique in-flight missing-snapshot rescan attempt for `(id, entry)`.
/// Carrying `token` ensures a late reply for an earlier attempt (e.g. after
/// switching `A -> B -> A` on the same engine connection) can never defer,
/// promote, or drain a newer attempt for the same `(id, entry)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RescanRequest {
    pub token: u64,
    pub id: String,
    pub entry: PathBuf,
}

/// Outcome of matching a completed `ListPlugins` rescan against `pending`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RescanPromotion {
    /// At least one requested `(id, entry)` pair was still pending and promoted
    /// to `verified_reload`.
    pub promoted_any: bool,
    /// Every requested `(id, entry)` pair was still current (none was
    /// superseded by a newer plugin version while the rescan was in flight).
    pub all_current: bool,
}

struct PendingRescan {
    entry: PathBuf,
    token: u64,
    rpc_retried: bool,
}

/// Tracks plugin snapshot entries that failed to open because their snapshot
/// file disappeared on disk (e.g. an engine restart race), allowing a single
/// verified engine rescan + reload once `ListPlugins` confirms the same-hash
/// snapshot is back on disk without permanently withdrawing the plugin on
/// duplicate reports or looping forever.
#[derive(Default)]
pub struct MissingSnapshots {
    next_token: u64,
    pending: HashMap<String, PendingRescan>,
    /// Pairs whose in-flight `ListPlugins` rescan was superseded by an engine
    /// reconnect (`connect()`) or an unready root, waiting for the active
    /// connection's ready root to reissue a fresh `ListPlugins` rescan.
    reconnect_reissue: HashMap<String, PathBuf>,
    verified_reload: HashMap<String, (PathBuf, u64)>,
    exhausted: HashSet<(String, PathBuf)>,
}

impl MissingSnapshots {
    /// Whether `(id, entry)` is currently awaiting an authoritative engine
    /// rescan or desktop byte verification and MUST be withheld from `want`,
    /// network grants, and `ScriptHost` loading until verified.
    pub fn is_withheld(&self, id: &str, entry: &Path) -> bool {
        self.pending.get(id).is_some_and(|p| p.entry == entry)
            || self.reconnect_reissue.get(id).is_some_and(|e| e == entry)
            || self.verified_reload.get(id).is_some_and(|(e, _)| e == entry)
    }

    fn mint_token(&mut self) -> u64 {
        self.next_token = self.next_token.wrapping_add(1);
        if self.next_token == 0 {
            self.next_token = 1;
        }
        self.next_token
    }

    /// Record a direct missing-entry failure for `(id, entry)` assuming its
    /// owning root is currently ready.
    #[cfg(test)]
    pub fn note_missing(&mut self, id: &str, entry: PathBuf) -> MissingDisposition {
        self.note_missing_with_readiness(id, entry, true)
    }

    /// Record a direct missing-entry failure for `(id, entry)`, deferring into
    /// `reconnect_reissue` (as `PendingRescan`) whenever `root_ready` is false
    /// so an initial failure arriving right after reconnect never dispatches a
    /// premature `ListPlugins` rescan before `SetBuiltinPlugins` completes.
    pub fn note_missing_with_readiness(
        &mut self,
        id: &str,
        entry: PathBuf,
        root_ready: bool,
    ) -> MissingDisposition {
        if self.pending.get(id).is_some_and(|p| p.entry == entry)
            || self.reconnect_reissue.get(id) == Some(&entry)
            || self.verified_reload.get(id).is_some_and(|(e, _)| e == &entry)
        {
            return MissingDisposition::PendingRescan;
        }
        if self.exhausted.contains(&(id.to_owned(), entry.clone())) {
            return MissingDisposition::Exhausted;
        }
        self.verified_reload.remove(id);
        if !root_ready {
            self.reconnect_reissue.insert(id.to_owned(), entry);
            return MissingDisposition::PendingRescan;
        }
        self.reconnect_reissue.remove(id);
        let token = self.mint_token();
        self.pending.insert(
            id.to_owned(),
            PendingRescan {
                entry,
                token,
                rpc_retried: false,
            },
        );
        MissingDisposition::RequestRescan(token)
    }

    /// Move still-pending requests whose root is unready into
    /// `reconnect_reissue` without marking them exhausted so recovery completes
    /// once that root becomes ready. Only entries whose exact `(id, entry, token)`
    /// still match `pending` are deferred.
    pub fn defer_pending_until_ready(&mut self, unready: &[RescanRequest]) -> bool {
        let mut deferred_any = false;
        for req in unready {
            if self
                .pending
                .get(&req.id)
                .is_some_and(|p| p.entry == req.entry && p.token == req.token)
            {
                self.pending.remove(&req.id);
                self.reconnect_reissue
                    .insert(req.id.clone(), req.entry.clone());
                deferred_any = true;
            }
        }
        deferred_any
    }

    /// Grant each exact `(id, entry, token)` still-pending request at most ONE
    /// bounded confirmation retry when its `ListPlugins` RPC reply was lost
    /// (for example, when the engine repaired the identical snapshot on disk,
    /// suppressed an unchanged `WatchPlugins` frame, and the RPC reply dropped).
    /// Mints a fresh unique token so the superseded request token can never
    /// drain or interfere with the confirmation retry.
    pub fn take_lost_reply_retry(&mut self, ready: &[RescanRequest]) -> Vec<RescanRequest> {
        let mut retries = Vec::new();
        for req in ready {
            let can_retry = self
                .pending
                .get(&req.id)
                .is_some_and(|p| p.entry == req.entry && p.token == req.token && !p.rpc_retried);
            if can_retry {
                let new_token = self.mint_token();
                if let Some(p) = self.pending.get_mut(&req.id) {
                    p.token = new_token;
                    p.rpc_retried = true;
                }
                retries.push(RescanRequest {
                    token: new_token,
                    id: req.id.clone(),
                    entry: req.entry.clone(),
                });
            }
        }
        retries
    }

    /// Called when the desktop bridge opens a new engine connection: any
    /// in-flight `pending` rescans from the previous connection are moved into
    /// `reconnect_reissue` so their abandoned tasks cannot strand the plugin in
    /// `PendingRescan`, and the new connection reissues unresolved pairs once
    /// its first plugin list arrives.
    pub fn on_reconnect(&mut self) {
        for (id, pending) in self.pending.drain() {
            self.reconnect_reissue.insert(id, pending.entry);
        }
    }

    /// Drain any `reconnect_reissue` pairs whose plugin is in `ready_want`
    /// (i.e. its root has reported ready on the active connection) and
    /// re-register them as `pending` with fresh unique tokens for a fresh
    /// engine `ListPlugins` rescan. Pairs whose root is still unready stay
    /// queued in `reconnect_reissue` (and withheld) until that root reports ready.
    pub fn take_reconnect_reissues(&mut self, ready_want: &[Plugin]) -> Vec<RescanRequest> {
        let mut reissue = Vec::new();
        let ready_ids: Vec<(String, PathBuf)> = self
            .reconnect_reissue
            .iter()
            .filter(|(id, entry)| ready_want.iter().any(|p| p.name == **id && p.entry == **entry))
            .map(|(id, entry)| (id.clone(), entry.clone()))
            .collect();
        for (id, entry) in ready_ids {
            self.reconnect_reissue.remove(&id);
            if !self.pending.contains_key(&id)
                && !self.verified_reload.contains_key(&id)
                && !self.exhausted.contains(&(id.clone(), entry.clone()))
            {
                let token = self.mint_token();
                self.pending.insert(
                    id.clone(),
                    PendingRescan {
                        entry: entry.clone(),
                        token,
                        rpc_retried: false,
                    },
                );
                reissue.push(RescanRequest { token, id, entry });
            }
        }
        reissue
    }

    /// Promote exact `(id, entry, token)` requests in `requested` that are
    /// still the current pending missing entry so the immediately following
    /// `apply()` forces a verified same-hash reload once on disk.
    pub fn rescan_succeeded(&mut self, requested: &[RescanRequest]) -> RescanPromotion {
        let mut promoted = 0usize;
        for req in requested {
            if self
                .pending
                .get(&req.id)
                .is_some_and(|p| p.entry == req.entry && p.token == req.token)
            {
                self.pending.remove(&req.id);
                self.exhausted.insert((req.id.clone(), req.entry.clone()));
                self.verified_reload
                    .insert(req.id.clone(), (req.entry.clone(), req.token));
                promoted += 1;
            }
        }
        RescanPromotion {
            promoted_any: promoted > 0,
            all_current: !requested.is_empty() && promoted == requested.len(),
        }
    }

    /// Clear any `verified_reload` entries whose restored snapshot passes
    /// `verify(plugin)` (handle-anchored per-file SHA-256 verification against
    /// the engine's approved content hash) and return whether at least one
    /// wanted plugin needs a forced reload even if `loaded == want`.
    ///
    /// Never consumes `pending` or `reconnect_reissue` entries: deferred
    /// entries MUST stay withheld until a fresh engine `ListPlugins` rescan
    /// succeeds (`rescan_succeeded`) and desktop byte verification passes here.
    pub fn take_verified_reload_with(
        &mut self,
        want: &[Plugin],
        verify: impl Fn(&Plugin) -> bool,
    ) -> bool {
        let mut restored = false;
        for plugin in want {
            if let Some((missing_entry, _)) = self.verified_reload.get(&plugin.name)
                && missing_entry == &plugin.entry
                && verify(plugin)
            {
                self.verified_reload.remove(&plugin.name);
                restored = true;
            }
        }
        let matches_want = |id: &String, entry: &PathBuf| {
            want.iter().any(|p| p.name == *id && &p.entry == entry)
        };
        self.pending
            .retain(|id, pending| matches_want(id, &pending.entry));
        self.reconnect_reissue
            .retain(|id, entry| matches_want(id, entry));
        self.verified_reload
            .retain(|id, (entry, _)| matches_want(id, entry));
        self.exhausted.retain(|(id, entry)| matches_want(id, entry));
        restored
    }

    /// Any `(id, entry, token)` requests in `requested` still actively
    /// unresolved after the engine rescan completed (either the RPC failed or
    /// the file was still missing after `heard(&list)`), removing only those
    /// exact token-matched entries and marking them exhausted without ever
    /// touching a newer attempt.
    pub fn drain_unresolved_for(&mut self, requested: &[RescanRequest]) -> Vec<String> {
        let mut unresolved = Vec::new();
        for req in requested {
            let removed_pending = if self
                .pending
                .get(&req.id)
                .is_some_and(|p| p.entry == req.entry && p.token == req.token)
            {
                self.pending.remove(&req.id);
                true
            } else {
                false
            };
            let removed_verified = if self
                .verified_reload
                .get(&req.id)
                .is_some_and(|(e, t)| e == &req.entry && *t == req.token)
            {
                self.verified_reload.remove(&req.id);
                true
            } else {
                false
            };
            if removed_pending || removed_verified {
                self.exhausted.insert((req.id.clone(), req.entry.clone()));
                unresolved.push(req.id.clone());
            }
        }
        unresolved
    }
}

const LOADED_DIR: &str = ".loaded";
const MANIFEST_FILE: &str = "zeron-plugin.json";
const MAX_MANIFEST_BYTES: usize = 1024 * 1024;
const MAX_SNAPSHOT_FILES: usize = 2_000;
const MAX_SNAPSHOT_BYTES: u64 = 50 * 1024 * 1024;
const MAX_SNAPSHOT_DEPTH: usize = 32;
const MAX_SNAPSHOT_ENTRIES: usize = MAX_SNAPSHOT_FILES * 2 + 16;

#[derive(Default)]
struct WalkedSnapshot {
    manifest: Option<Vec<u8>>,
    files: BTreeMap<String, String>,
    entries_seen: usize,
    total_bytes: u64,
}

fn validate_component(name: &str, what: &str) -> Result<(), String> {
    if name.is_empty()
        || name == "."
        || name == ".."
        || name.contains('/')
        || name.contains('\\')
        || name.contains('\0')
    {
        return Err(format!("invalid {what}"));
    }
    Ok(())
}

fn validate_rel_entry(rel: &str) -> Result<(), String> {
    if rel.is_empty() || rel.starts_with('/') || rel.contains('\\') || rel.contains('\0') {
        return Err("invalid snapshot entry path".into());
    }
    for part in rel.split('/') {
        if part.is_empty() || part == "." || part == ".." || part.starts_with('.') {
            return Err("invalid snapshot entry path".into());
        }
    }
    Ok(())
}

fn validate_sha256_hex(hash: &str) -> Result<(), String> {
    if hash.len() != 64
        || !hash
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    {
        return Err("invalid approved snapshot hash".into());
    }
    Ok(())
}

fn hex_lower(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes
        .iter()
        .fold(String::with_capacity(bytes.len() * 2), |mut s, b| {
            let _ = write!(s, "{b:02x}");
            s
        })
}

fn sha256_hex(bytes: &[u8]) -> String {
    hex_lower(&sha2::Sha256::digest(bytes))
}

fn write_canonical_json(value: &serde_json::Value, out: &mut Vec<u8>) {
    match value {
        serde_json::Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort_by(|a, b| a.as_bytes().cmp(b.as_bytes()));
            out.push(b'{');
            for (i, key) in keys.into_iter().enumerate() {
                if i > 0 {
                    out.push(b',');
                }
                out.extend(serde_json::to_vec(key).unwrap_or_default());
                out.push(b':');
                write_canonical_json(&map[key], out);
            }
            out.push(b'}');
        }
        serde_json::Value::Array(items) => {
            out.push(b'[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(b',');
                }
                write_canonical_json(item, out);
            }
            out.push(b']');
        }
        scalar => out.extend(serde_json::to_vec(scalar).unwrap_or_default()),
    }
}

fn canonical_json(value: &serde_json::Value) -> Vec<u8> {
    let mut out = Vec::new();
    write_canonical_json(value, &mut out);
    out
}

fn content_hash_from_manifest(
    manifest_bytes: &[u8],
    files: &BTreeMap<String, String>,
) -> Result<String, String> {
    let mut raw: serde_json::Value =
        serde_json::from_slice(manifest_bytes).map_err(|_| "snapshot manifest is not valid JSON")?;
    let Some(obj) = raw.as_object_mut() else {
        return Err("snapshot manifest is not a JSON object".into());
    };
    obj.remove("signature");
    let files_val = serde_json::Value::Object(
        files
            .iter()
            .map(|(k, v)| (k.clone(), serde_json::Value::String(v.clone())))
            .collect(),
    );
    let mut payload = canonical_json(&raw);
    payload.push(b'\n');
    payload.extend(canonical_json(&files_val));
    Ok(sha256_hex(&payload))
}

fn read_bounded(file: &mut std::fs::File, max_bytes: usize) -> Result<Vec<u8>, String> {
    let mut buf = Vec::new();
    let mut limited = file.take((max_bytes as u64).saturating_add(1));
    limited
        .read_to_end(&mut buf)
        .map_err(|e| format!("couldn't read snapshot file: {e}"))?;
    if buf.len() > max_bytes {
        return Err("snapshot manifest exceeds size limit".into());
    }
    Ok(buf)
}

fn hash_file_bounded(file: &mut std::fs::File, total_bytes: &mut u64) -> Result<String, String> {
    let mut hasher = sha2::Sha256::new();
    let mut buf = [0u8; 8192];
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|e| format!("couldn't read snapshot file: {e}"))?;
        if n == 0 {
            break;
        }
        *total_bytes = total_bytes.saturating_add(n as u64);
        if *total_bytes > MAX_SNAPSHOT_BYTES {
            return Err("snapshot exceeds size limit".into());
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex_lower(&hasher.finalize()))
}

#[cfg(unix)]
mod unix_verify {
    use std::ffi::{CStr, CString, OsStr};
    use std::io;
    use std::os::fd::{AsFd as _, AsRawFd as _, BorrowedFd, FromRawFd as _, OwnedFd};
    use std::os::unix::ffi::OsStrExt as _;
    use std::path::Path;

    use super::{
        LOADED_DIR, MANIFEST_FILE, MAX_MANIFEST_BYTES, MAX_SNAPSHOT_DEPTH, MAX_SNAPSHOT_ENTRIES,
        MAX_SNAPSHOT_FILES, WalkedSnapshot, hash_file_bounded, read_bounded,
    };

    struct DirGuard(*mut libc::DIR);
    impl Drop for DirGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: `self.0` was opened by `fdopendir` and has not been closed yet.
                unsafe {
                    libc::closedir(self.0);
                }
            }
        }
    }

    fn clear_errno() {
        #[cfg(any(
            target_os = "macos",
            target_os = "ios",
            target_os = "tvos",
            target_os = "watchos",
            target_os = "visionos",
            target_os = "freebsd"
        ))]
        // SAFETY: returns this thread's `errno` location.
        unsafe {
            *libc::__error() = 0;
        }
        #[cfg(any(target_os = "netbsd", target_os = "openbsd", target_os = "android"))]
        // SAFETY: returns this thread's `errno` location.
        unsafe {
            *libc::__errno() = 0;
        }
        #[cfg(any(
            target_os = "linux",
            target_os = "dragonfly",
            target_os = "emscripten",
            target_os = "hurd",
            target_os = "redox"
        ))]
        // SAFETY: returns this thread's `errno` location.
        unsafe {
            *libc::__errno_location() = 0;
        }
    }

    fn cstr_path(path: &Path) -> io::Result<CString> {
        CString::new(path.as_os_str().as_bytes())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "path contains interior NUL"))
    }

    fn cstr_name(name: &OsStr) -> io::Result<CString> {
        CString::new(name.as_bytes())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "name contains interior NUL"))
    }

    fn open_dir_nofollow(path: &Path) -> io::Result<OwnedFd> {
        let c = cstr_path(path)?;
        let flags = libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC;
        // SAFETY: `c` is NUL-terminated.
        let fd = unsafe { libc::open(c.as_ptr(), flags) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `fd` is a newly opened owned descriptor.
        Ok(unsafe { OwnedFd::from_raw_fd(fd) })
    }

    fn openat_dir_nofollow(dir_fd: BorrowedFd<'_>, name: &CStr) -> io::Result<OwnedFd> {
        let flags = libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC;
        // SAFETY: `dir_fd` is valid and `name` is NUL-terminated.
        let fd = unsafe { libc::openat(dir_fd.as_raw_fd(), name.as_ptr(), flags) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `fd` is a newly opened owned descriptor.
        Ok(unsafe { OwnedFd::from_raw_fd(fd) })
    }

    fn lstat_at(dir_fd: BorrowedFd<'_>, name: &CStr) -> io::Result<libc::stat> {
        let mut st = std::mem::MaybeUninit::<libc::stat>::zeroed();
        // SAFETY: `dir_fd` is valid, `name` is NUL-terminated, `st` is writable.
        if unsafe {
            libc::fstatat(
                dir_fd.as_raw_fd(),
                name.as_ptr(),
                st.as_mut_ptr(),
                libc::AT_SYMLINK_NOFOLLOW,
            )
        } != 0
        {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `fstatat` initialized `st` on success.
        Ok(unsafe { st.assume_init() })
    }

    fn openat_regular_file_nofollow(dir_fd: BorrowedFd<'_>, name: &CStr) -> io::Result<std::fs::File> {
        let flags = libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK;
        // SAFETY: `dir_fd` is valid and `name` is NUL-terminated.
        let fd = unsafe { libc::openat(dir_fd.as_raw_fd(), name.as_ptr(), flags) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `fd` is a newly opened owned descriptor.
        let owned = unsafe { OwnedFd::from_raw_fd(fd) };
        let mut st = std::mem::MaybeUninit::<libc::stat>::zeroed();
        // SAFETY: `owned` is valid and `st` is writable.
        if unsafe { libc::fstat(owned.as_raw_fd(), st.as_mut_ptr()) } != 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `fstat` initialized `st` on success.
        let st = unsafe { st.assume_init() };
        if (st.st_mode as u32 & libc::S_IFMT as u32) != libc::S_IFREG as u32 {
            return Err(io::Error::other("not a regular file"));
        }
        // SAFETY: clear `O_NONBLOCK` now that `owned` is verified to be a regular file.
        unsafe {
            let cur = libc::fcntl(owned.as_raw_fd(), libc::F_GETFL);
            if cur >= 0 {
                let _ = libc::fcntl(owned.as_raw_fd(), libc::F_SETFL, cur & !libc::O_NONBLOCK);
            }
        }
        Ok(std::fs::File::from(owned))
    }

    fn for_each_dir_entry_fd(
        dir_fd: BorrowedFd<'_>,
        mut visit: impl FnMut(&CStr) -> Result<(), String>,
    ) -> Result<(), String> {
        // SAFETY: dup `dir_fd` so `fdopendir`/`closedir` owns its own handle.
        let dup = unsafe { libc::fcntl(dir_fd.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 0) };
        if dup < 0 {
            return Err(io::Error::last_os_error().to_string());
        }
        // SAFETY: rewind the duplicated directory stream before reading.
        unsafe { libc::lseek(dup, 0, libc::SEEK_SET) };
        // SAFETY: `dup` is a valid directory descriptor; on error we close it.
        let dirp = unsafe { libc::fdopendir(dup) };
        if dirp.is_null() {
            let err = io::Error::last_os_error();
            unsafe { libc::close(dup) };
            return Err(err.to_string());
        }
        let _guard = DirGuard(dirp);
        loop {
            clear_errno();
            // SAFETY: `dirp` is a valid open `DIR*` kept alive by `_guard`.
            let ent = unsafe { libc::readdir(dirp) };
            if ent.is_null() {
                let err = io::Error::last_os_error();
                if err.raw_os_error().is_some_and(|code| code != 0) {
                    return Err(err.to_string());
                }
                break;
            }
            // SAFETY: `d_name` is a NUL-terminated C string within `dirent`.
            let name = unsafe { CStr::from_ptr((*ent).d_name.as_ptr()) };
            if name.to_bytes() != b"." && name.to_bytes() != b".." {
                visit(name)?;
            }
        }
        Ok(())
    }

    fn walk_fd(
        dir_fd: BorrowedFd<'_>,
        prefix: &str,
        depth: usize,
        out: &mut WalkedSnapshot,
    ) -> Result<(), String> {
        if depth > MAX_SNAPSHOT_DEPTH {
            return Err("snapshot directory depth exceeds limit".into());
        }
        for_each_dir_entry_fd(dir_fd, |cname| {
            out.entries_seen = out.entries_seen.saturating_add(1);
            if out.entries_seen > MAX_SNAPSHOT_ENTRIES {
                return Err("snapshot has too many entries".into());
            }
            let name = cname
                .to_str()
                .map_err(|_| "snapshot contains non-UTF-8 name".to_string())?;
            let rel = if prefix.is_empty() {
                name.to_owned()
            } else {
                format!("{prefix}/{name}")
            };
            if name.starts_with('.') {
                return Err(format!("{rel} is not allowed in snapshot"));
            }
            let st = lstat_at(dir_fd, cname).map_err(|e| e.to_string())?;
            let kind = st.st_mode as u32 & libc::S_IFMT as u32;
            if kind == libc::S_IFLNK as u32 {
                return Err(format!("{rel} is a symlink"));
            }
            if kind == libc::S_IFDIR as u32 {
                if depth >= MAX_SNAPSHOT_DEPTH {
                    return Err("snapshot directory depth exceeds limit".into());
                }
                let sub = openat_dir_nofollow(dir_fd, cname).map_err(|e| e.to_string())?;
                walk_fd(sub.as_fd(), &rel, depth + 1, out)?;
            } else if kind == libc::S_IFREG as u32 {
                let mut file =
                    openat_regular_file_nofollow(dir_fd, cname).map_err(|e| e.to_string())?;
                if rel == MANIFEST_FILE {
                    out.manifest = Some(read_bounded(&mut file, MAX_MANIFEST_BYTES)?);
                } else {
                    if out.files.len() >= MAX_SNAPSHOT_FILES {
                        return Err("snapshot has too many files".into());
                    }
                    let digest = hash_file_bounded(&mut file, &mut out.total_bytes)?;
                    out.files.insert(rel, digest);
                }
            } else {
                return Err(format!("{rel} is not a regular file"));
            }
            Ok(())
        })
    }

    pub(super) fn walk_snapshot_under(
        plugins_dir: &Path,
        id: &str,
        hash_dir: &str,
    ) -> Result<WalkedSnapshot, String> {
        let loaded_cstr = cstr_name(OsStr::new(LOADED_DIR)).map_err(|e| e.to_string())?;
        let id_cstr = cstr_name(OsStr::new(id)).map_err(|e| e.to_string())?;
        let hash_cstr = cstr_name(OsStr::new(hash_dir)).map_err(|e| e.to_string())?;
        let plugins_fd = open_dir_nofollow(plugins_dir).map_err(|e| e.to_string())?;
        let loaded_fd =
            openat_dir_nofollow(plugins_fd.as_fd(), &loaded_cstr).map_err(|e| e.to_string())?;
        let id_fd =
            openat_dir_nofollow(loaded_fd.as_fd(), &id_cstr).map_err(|e| e.to_string())?;
        let snap_fd =
            openat_dir_nofollow(id_fd.as_fd(), &hash_cstr).map_err(|e| e.to_string())?;
        let mut walked = WalkedSnapshot::default();
        walk_fd(snap_fd.as_fd(), "", 0, &mut walked)?;
        Ok(walked)
    }
}

#[cfg(windows)]
mod win_verify {
    use std::ffi::OsStr;
    use std::io;
    use std::os::windows::ffi::OsStrExt as _;
    use std::os::windows::io::{
        AsHandle as _, AsRawHandle as _, BorrowedHandle, FromRawHandle as _, OwnedHandle,
    };
    use std::path::Path;
    use std::ptr;
    use std::sync::atomic::{AtomicU32, Ordering};

    use windows_sys::Win32::Foundation::{ERROR_NO_MORE_FILES, HANDLE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, CreateFileW, FILE_ATTRIBUTE_DIRECTORY,
        FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_ID_BOTH_DIR_INFO, FILE_LIST_DIRECTORY, FILE_READ_ATTRIBUTES, FILE_READ_DATA,
        FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, FileIdBothDirectoryInfo,
        FileIdBothDirectoryRestartInfo, GetFileInformationByHandle, GetFileInformationByHandleEx,
        OPEN_EXISTING, SYNCHRONIZE,
    };

    use super::{
        LOADED_DIR, MANIFEST_FILE, MAX_MANIFEST_BYTES, MAX_SNAPSHOT_DEPTH, MAX_SNAPSHOT_ENTRIES,
        MAX_SNAPSHOT_FILES, WalkedSnapshot, hash_file_bounded, read_bounded,
    };

    const OBJ_DONT_REPARSE: u32 = 0x0000_1000;
    const FILE_DIRECTORY_FILE: u32 = 0x0000_0001;
    const FILE_SYNCHRONOUS_IO_NONALERT: u32 = 0x0000_0020;
    const FILE_NON_DIRECTORY_FILE: u32 = 0x0000_0040;
    const FILE_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    const STATUS_INVALID_PARAMETER: i32 = 0xC000_000Du32 as i32;

    #[repr(C)]
    struct UnicodeString {
        length: u16,
        maximum_length: u16,
        buffer: *mut u16,
    }

    #[repr(C)]
    struct ObjectAttributes {
        length: u32,
        root_directory: HANDLE,
        object_name: *const UnicodeString,
        attributes: u32,
        security_descriptor: *mut core::ffi::c_void,
        security_quality_of_service: *mut core::ffi::c_void,
    }

    #[repr(C)]
    struct IoStatusBlock {
        status: i32,
        information: usize,
    }

    #[link(name = "ntdll")]
    unsafe extern "system" {
        fn NtOpenFile(
            file_handle: *mut HANDLE,
            desired_access: u32,
            object_attributes: *const ObjectAttributes,
            io_status_block: *mut IoStatusBlock,
            share_access: u32,
            open_options: u32,
        ) -> i32;
        fn RtlNtStatusToDosError(status: i32) -> u32;
    }

    fn encode_name(name: &OsStr) -> Vec<u16> {
        name.encode_wide().collect()
    }

    fn attrs_is_real_dir(attrs: u32) -> bool {
        (attrs & FILE_ATTRIBUTE_DIRECTORY) != 0 && (attrs & FILE_ATTRIBUTE_REPARSE_POINT) == 0
    }

    fn attrs_is_real_file(attrs: u32) -> bool {
        (attrs & FILE_ATTRIBUTE_DIRECTORY) == 0 && (attrs & FILE_ATTRIBUTE_REPARSE_POINT) == 0
    }

    fn handle_attrs(handle: BorrowedHandle<'_>) -> io::Result<u32> {
        let mut info = std::mem::MaybeUninit::<BY_HANDLE_FILE_INFORMATION>::zeroed();
        // SAFETY: `handle` is valid and `info` is writable.
        if unsafe { GetFileInformationByHandle(handle.as_raw_handle(), info.as_mut_ptr()) } == 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: initialized by `GetFileInformationByHandle` on success.
        Ok(unsafe { info.assume_init() }.dwFileAttributes)
    }

    fn open_dir_nofollow(path: &Path) -> io::Result<OwnedHandle> {
        let wide: Vec<u16> = path
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let share = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;
        let flags = FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT;
        // SAFETY: `wide` is NUL-terminated UTF-16.
        let raw = unsafe {
            CreateFileW(
                wide.as_ptr(),
                FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES | SYNCHRONIZE,
                share,
                ptr::null(),
                OPEN_EXISTING,
                flags,
                ptr::null_mut(),
            )
        };
        if raw == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `raw` is a newly created valid handle.
        let handle = unsafe { OwnedHandle::from_raw_handle(raw) };
        if !attrs_is_real_dir(handle_attrs(handle.as_handle())?) {
            return Err(io::Error::other("not a real directory"));
        }
        Ok(handle)
    }

    fn open_child_nofollow(
        parent: BorrowedHandle<'_>,
        name: &[u16],
        access: u32,
        options: u32,
    ) -> io::Result<OwnedHandle> {
        static ATTRS: AtomicU32 = AtomicU32::new(OBJ_DONT_REPARSE);
        if name.is_empty()
            || name == [b'.' as u16]
            || name == [b'.' as u16, b'.' as u16]
            || name
                .iter()
                .any(|&c| c == 0 || c == b'\\' as u16 || c == b'/' as u16)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid child name",
            ));
        }
        let byte_len = name
            .len()
            .checked_mul(2)
            .and_then(|n| u16::try_from(n).ok())
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "name too long"))?;
        let uname = UnicodeString {
            length: byte_len,
            maximum_length: byte_len,
            buffer: name.as_ptr() as *mut u16,
        };
        let share = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;
        let open_options = FILE_OPEN_REPARSE_POINT | options;
        let try_open = |attrs: u32| -> Result<OwnedHandle, i32> {
            let obj = ObjectAttributes {
                length: std::mem::size_of::<ObjectAttributes>() as u32,
                root_directory: parent.as_raw_handle(),
                object_name: &uname,
                attributes: attrs,
                security_descriptor: ptr::null_mut(),
                security_quality_of_service: ptr::null_mut(),
            };
            let mut raw: HANDLE = ptr::null_mut();
            let mut iosb = IoStatusBlock {
                status: 0,
                information: 0,
            };
            // SAFETY: `obj` and `uname` live across the synchronous `NtOpenFile` call.
            let status =
                unsafe { NtOpenFile(&mut raw, access, &obj, &mut iosb, share, open_options) };
            if status >= 0 {
                // SAFETY: `raw` is a newly opened kernel handle on NT_SUCCESS.
                Ok(unsafe { OwnedHandle::from_raw_handle(raw) })
            } else {
                Err(status)
            }
        };
        let cur = ATTRS.load(Ordering::Relaxed);
        let res = match try_open(cur) {
            Err(STATUS_INVALID_PARAMETER) if cur == OBJ_DONT_REPARSE => {
                ATTRS.store(0, Ordering::Relaxed);
                try_open(0)
            }
            other => other,
        };
        res.map_err(|status| {
            // SAFETY: pure NTSTATUS conversion.
            let dos = unsafe { RtlNtStatusToDosError(status) };
            io::Error::from_raw_os_error(dos as i32)
        })
    }

    fn open_child_dir_nofollow(parent: BorrowedHandle<'_>, name: &[u16]) -> io::Result<OwnedHandle> {
        let handle = open_child_nofollow(
            parent,
            name,
            FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES | SYNCHRONIZE,
            FILE_DIRECTORY_FILE | FILE_SYNCHRONOUS_IO_NONALERT,
        )?;
        if !attrs_is_real_dir(handle_attrs(handle.as_handle())?) {
            return Err(io::Error::other("not a real directory"));
        }
        Ok(handle)
    }

    fn open_child_file_nofollow(
        parent: BorrowedHandle<'_>,
        name: &[u16],
    ) -> io::Result<std::fs::File> {
        let handle = open_child_nofollow(
            parent,
            name,
            FILE_READ_DATA | FILE_READ_ATTRIBUTES | SYNCHRONIZE,
            FILE_NON_DIRECTORY_FILE | FILE_SYNCHRONOUS_IO_NONALERT,
        )?;
        if !attrs_is_real_file(handle_attrs(handle.as_handle())?) {
            return Err(io::Error::other("not a regular file"));
        }
        Ok(std::fs::File::from(handle))
    }

    fn for_each_dir_entry_handle(
        handle: BorrowedHandle<'_>,
        mut visit: impl FnMut(&[u16], u32) -> Result<(), String>,
    ) -> Result<(), String> {
        let mut buf = vec![0u64; 2048];
        let mut restart = true;
        loop {
            let class = if restart {
                FileIdBothDirectoryRestartInfo
            } else {
                FileIdBothDirectoryInfo
            };
            restart = false;
            // SAFETY: `handle` is an open directory handle and `buf` is 8-byte aligned.
            let ok = unsafe {
                GetFileInformationByHandleEx(
                    handle.as_raw_handle(),
                    class,
                    buf.as_mut_ptr().cast(),
                    (buf.len() * std::mem::size_of::<u64>()) as u32,
                )
            };
            if ok == 0 {
                let err = io::Error::last_os_error();
                if err.raw_os_error() == Some(ERROR_NO_MORE_FILES as i32) {
                    break;
                }
                return Err(err.to_string());
            }
            let base = buf.as_ptr() as *const u8;
            let total_bytes = buf.len() * std::mem::size_of::<u64>();
            let mut offset = 0usize;
            loop {
                if offset + std::mem::size_of::<FILE_ID_BOTH_DIR_INFO>() > total_bytes {
                    break;
                }
                // SAFETY: `offset` is aligned per NTFS `NextEntryOffset` contract and within `buf`.
                let entry = unsafe { &*(base.add(offset) as *const FILE_ID_BOTH_DIR_INFO) };
                let name_units = (entry.FileNameLength as usize) / 2;
                let name_offset = offset + std::mem::offset_of!(FILE_ID_BOTH_DIR_INFO, FileName);
                if name_offset.saturating_add(name_units.saturating_mul(2)) > total_bytes {
                    return Err("invalid directory entry length".into());
                }
                let name_ptr = std::ptr::addr_of!(entry.FileName) as *const u16;
                // SAFETY: `FileName` holds `name_units` UTF-16 code units within `buf`.
                let slice = unsafe { std::slice::from_raw_parts(name_ptr, name_units) };
                if slice != [b'.' as u16] && slice != [b'.' as u16, b'.' as u16] {
                    visit(slice, entry.FileAttributes)?;
                }
                if entry.NextEntryOffset == 0 {
                    break;
                }
                offset = offset.saturating_add(entry.NextEntryOffset as usize);
            }
        }
        Ok(())
    }

    fn walk_handle(
        dir: BorrowedHandle<'_>,
        prefix: &str,
        depth: usize,
        out: &mut WalkedSnapshot,
    ) -> Result<(), String> {
        if depth > MAX_SNAPSHOT_DEPTH {
            return Err("snapshot directory depth exceeds limit".into());
        }
        for_each_dir_entry_handle(dir, |name_u16, attrs| {
            out.entries_seen = out.entries_seen.saturating_add(1);
            if out.entries_seen > MAX_SNAPSHOT_ENTRIES {
                return Err("snapshot has too many entries".into());
            }
            let name = String::from_utf16(name_u16)
                .map_err(|_| "snapshot contains non-UTF-16 name".to_string())?;
            let rel = if prefix.is_empty() {
                name.clone()
            } else {
                format!("{prefix}/{name}")
            };
            if name.starts_with('.') || (attrs & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
                return Err(format!("{rel} is not allowed in snapshot"));
            }
            if attrs_is_real_dir(attrs) {
                if depth >= MAX_SNAPSHOT_DEPTH {
                    return Err("snapshot directory depth exceeds limit".into());
                }
                let sub = open_child_dir_nofollow(dir, name_u16).map_err(|e| e.to_string())?;
                walk_handle(sub.as_handle(), &rel, depth + 1, out)?;
            } else if attrs_is_real_file(attrs) {
                let mut file =
                    open_child_file_nofollow(dir, name_u16).map_err(|e| e.to_string())?;
                if rel == MANIFEST_FILE {
                    out.manifest = Some(read_bounded(&mut file, MAX_MANIFEST_BYTES)?);
                } else {
                    if out.files.len() >= MAX_SNAPSHOT_FILES {
                        return Err("snapshot has too many files".into());
                    }
                    let digest = hash_file_bounded(&mut file, &mut out.total_bytes)?;
                    out.files.insert(rel, digest);
                }
            } else {
                return Err(format!("{rel} is not a regular file"));
            }
            Ok(())
        })
    }

    pub(super) fn walk_snapshot_under(
        plugins_dir: &Path,
        id: &str,
        hash_dir: &str,
    ) -> Result<WalkedSnapshot, String> {
        let loaded_u16 = encode_name(OsStr::new(LOADED_DIR));
        let id_u16 = encode_name(OsStr::new(id));
        let hash_u16 = encode_name(OsStr::new(hash_dir));
        let plugins_h = open_dir_nofollow(plugins_dir).map_err(|e| e.to_string())?;
        let loaded_h =
            open_child_dir_nofollow(plugins_h.as_handle(), &loaded_u16).map_err(|e| e.to_string())?;
        let id_h =
            open_child_dir_nofollow(loaded_h.as_handle(), &id_u16).map_err(|e| e.to_string())?;
        let snap_h =
            open_child_dir_nofollow(id_h.as_handle(), &hash_u16).map_err(|e| e.to_string())?;
        let mut walked = WalkedSnapshot::default();
        walk_handle(snap_h.as_handle(), "", 0, &mut walked)?;
        Ok(walked)
    }
}

/// Handle-anchored per-file SHA-256 verification of a restored plugin snapshot
/// under `<plugins_dir>/.loaded/<id>/<hash16>` matching the engine's
/// `snapshot::verify_hash_under` rules (no symlinks/reparse points, no dot
/// entries, bounded depth/files/bytes, every file hashed from its open handle,
/// and canonical `content_hash(unsigned_manifest, files) == expected_hash`).
pub fn verify_snapshot_under(
    plugins_dir: &Path,
    id: &str,
    snapshot_dir: &Path,
    rel_entry: &str,
    expected_hash: &str,
) -> Result<(), String> {
    validate_component(id, "plugin id")?;
    validate_sha256_hex(expected_hash)?;
    validate_rel_entry(rel_entry)?;
    let hash_dir = &expected_hash[..16];
    let expected_dir = plugins_dir.join(LOADED_DIR).join(id).join(hash_dir);
    if normalized_entry_key(&snapshot_dir.to_string_lossy())
        != normalized_entry_key(&expected_dir.to_string_lossy())
    {
        return Err("unexpected snapshot location".into());
    }
    #[cfg(unix)]
    let walked = unix_verify::walk_snapshot_under(plugins_dir, id, hash_dir)?;
    #[cfg(windows)]
    let walked = win_verify::walk_snapshot_under(plugins_dir, id, hash_dir)?;
    let manifest_bytes = walked
        .manifest
        .ok_or_else(|| "snapshot manifest is missing".to_string())?;
    if !walked.files.contains_key(rel_entry) {
        return Err("snapshot entry file is missing".into());
    }
    let actual = content_hash_from_manifest(&manifest_bytes, &walked.files)?;
    if actual != expected_hash {
        return Err("snapshot bytes do not match approved plugin hash".into());
    }
    Ok(())
}

/// Why a plugin failed, as its row in Settings → Plugins says it: zgx's rules
/// for plugins in words its author can act on, any other error as it is.
pub fn reason(error: &str) -> String {
    let line = first_line(error);
    rule_broken(&line).unwrap_or(line)
}

fn quoted<'a>(line: &'a str, start: &str) -> Option<&'a str> {
    let rest = &line[line.find(start)? + start.len()..];
    rest.split('`').next()
}

fn rule_broken(line: &str) -> Option<String> {
    if line.contains("ui.slot `") {
        let slot = quoted(line, "ui.slot `")?;
        if let Some(owner) = quoted(line, "the plugin `").filter(|_| line.contains("offers only slots")) {
            return Some(format!("It offers a slot named “{slot}”, but a plugin's slots start with its id. Call it “{owner}.{slot}”, or use zeron.slot(\"{slot}\")."));
        }
        return Some(format!("It offers a slot named “{slot}”, but names starting with “zeron” are Zeron's own."));
    }
    if line.contains("ui.command `") && line.contains("`key = \"") {
        let command = quoted(line, "ui.command `")?;
        let key = line[line.find("`key = \"")? + "`key = \"".len()..].split('"').next()?;
        return Some(format!("Its command “{command}” has the shortcut “{key}” with no ⌘, ⌃ or ⌥, which would take that key from everything you type in. Add a modifier, like “cmd+shift+{key}”."));
    }
    if line.contains("ui.command `") && line.contains("names are the app's alone") {
        let command = quoted(line, "ui.command `")?;
        return Some(format!("Its command “{command}” starts with “zeron”, and those names are Zeron's own. Rename it."));
    }
    if line.contains("ui.override { module = \"") && line.contains("a trust grant") {
        let module = line[line.find("module = \"")? + "module = \"".len()..].split('"').next()?;
        return Some(format!("It replaces {module}, which its manifest doesn't list. Add it to \"ui\": {{ \"replace\": [] }} and ask for \"ui.replace\"."));
    }
    None
}

pub fn first_line(error: &str) -> String {
    let line = error.lines().next().unwrap_or(error);
    let line = line.split(": runtime error: ").last().unwrap_or(line);
    // A path: its file name onward (Unix `/` or Windows `\`).
    let line = match line.find(".luau:") {
        Some(at) => {
            let start = line[..at].rfind(['/', '\\', ' ']).map(|i| i + 1).unwrap_or(0);
            &line[start..]
        }
        None => line,
    };
    line.chars().take(240).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn plugin(name: &str, entry: &str) -> Plugin {
        Plugin { name: name.into(), entry: PathBuf::from(entry), grants: vec![] }
    }

    #[test]
    fn an_error_is_blamed_on_the_plugin_it_came_from() {
        let plugins = vec![plugin("focus", "/d/plugins/.loaded/focus/0123/init.luau")];
        assert_eq!(blame("focus: runtime error: focus:3: filter broke", &plugins).as_deref(), Some("focus"));
        let replaced = "app.luau: runtime error: /d/plugins/.loaded/focus/0123/sidebar.luau:9: nil";
        assert_eq!(blame(replaced, &plugins).as_deref(), Some("focus"));
        assert_eq!(blame("app.luau: runtime error: screens/card.luau:3: oops", &plugins), None);
        assert_eq!(blame("focused: runtime error: x", &plugins), None);
        let private = "app.luau: runtime error: /private/d/plugins/.loaded/focus/0123/a.luau:2: x";
        assert_eq!(blame(private, &plugins).as_deref(), Some("focus"));
    }

    #[test]
    fn an_error_naming_another_plugin_s_files_is_never_blamed_on_it() {
        let plugins = vec![
            plugin("victim", "/d/plugins/.loaded/victim/aa/init.luau"),
            plugin("evil", "/d/plugins/.loaded/evil/bb/init.luau"),
        ];
        let own = "evil: runtime error: /d/plugins/.loaded/victim/aa/init.luau:1: framed";
        assert_eq!(blame(own, &plugins).as_deref(), Some("evil"));
        let replaced = "app.luau: runtime error: /d/plugins/.loaded/evil/bb/x.luau:3: /d/plugins/.loaded/victim/aa/init.luau:1: framed";
        assert_eq!(blame(replaced, &plugins).as_deref(), Some("evil"));
        let app = "app.luau: runtime error: screens/x.luau:3: see /d/plugins/.loaded/victim/aa/init.luau:1";
        assert_eq!(blame(app, &plugins), None);
        let near = "app.luau: runtime error: /d/plugins/.loaded/victim/aaa/x.luau:3: x";
        assert_eq!(blame(near, &plugins), None);
    }

    #[test]
    fn a_failure_is_told_once_and_tried_again_once_it_changes() {
        let mut f = Failures::default();
        assert!(f.fail("focus", "h1", "focus: runtime error: focus:3: filter broke"));
        assert!(!f.fail("focus", "h1", "focus: runtime error: focus:3: filter broke"));
        assert!(f.holds("focus", "h1"));
        assert_eq!(f.why("focus"), Some("focus:3: filter broke"));
        assert!(!f.holds("focus", "h2"));
        assert!(f.fail("focus", "h2", "again"));
    }

    #[test]
    fn what_a_person_reads_of_an_error() {
        assert_eq!(
            first_line("app.luau: runtime error: /d/templates/.loaded/ab/screens/shell/sidebar.luau:12: attempt to index nil\nstack traceback:\n…"),
            "sidebar.luau:12: attempt to index nil"
        );
        assert_eq!(first_line("focus: runtime error: focus:3: filter broke"), "focus:3: filter broke");
    }

    #[test]
    fn what_a_person_reads_of_a_rule_broken() {
        let slot = reason("plug: runtime error: init.luau:1: ui.slot `bar`: the plugin `plug` offers only slots of its own, named `plug.…`");
        assert_eq!(slot, "It offers a slot named “bar”, but a plugin's slots start with its id. Call it “plug.bar”, or use zeron.slot(\"bar\").");
        let reserved = reason("plug: runtime error: ui.slot `zeron.x`: `zeron.` names are the app's alone, not the plugin `plug`'s");
        assert_eq!(reserved, "It offers a slot named “zeron.x”, but names starting with “zeron” are Zeron's own.");
        let key = reason("plug: runtime error: ui.command `go`: `key = \"k\"`: a plugin's shortcut has a modifier, unless the host grants `Capability::Named(\"zgx.command.bare_keys\")`: a key alone would be taken from every field");
        assert!(key.starts_with("Its command “go” has the shortcut “k” with no ⌘, ⌃ or ⌥"), "{key}");
        assert!(!key.contains("Capability"), "{key}");
        let module = reason("plug: runtime error: ui.override { module = \"@app/screens/chat\" }: plug needs OverrideModule(\"@app/screens/chat\"), a trust grant: the replacement runs as the app");
        assert!(module.contains("@app/screens/chat") && module.contains("ui.replace") && !module.contains("OverrideModule"), "{module}");
        assert_eq!(reason("plug: runtime error: init.luau:3: boom"), "init.luau:3: boom");
    }

    #[test]
    fn windows_multiline_localized_missing_entry_errors_attribute_all_plugins_while_keeping_r26() {
        let plugins = vec![
            plugin("git", r"C:\Users\Alice\AppData\Local\Zeron\plugins\.loaded\git\c93beb96069425cf\init.luau"),
            plugin("github", r"C:\Users\Alice\AppData\Local\Zeron\plugins\.loaded\github\8f26b3bf96644efb\init.luau"),
            plugin("parallax-scenes", r"C:\Users\Alice\AppData\Local\Zeron\plugins\.loaded\parallax-scenes\f492f20219cdd185\init.luau"),
            plugin("evil", r"C:\Users\Alice\AppData\Local\Zeron\plugins\.loaded\evil\deadbeef00000000\init.luau"),
        ];
        let prod = concat!(
            r"C:\Users\Alice\AppData\Local\Zeron\plugins\.loaded\git\c93beb96069425cf\init.luau: 系统找不到指定的路径。 (os error 3)",
            "\n",
            r"C:\Users\Alice\AppData\Local\Zeron\plugins\.loaded\github\8f26b3bf96644efb\init.luau: 系统找不到指定的路径。 (os error 3)",
            "\n",
            r"C:\Users\Alice\AppData\Local\Zeron\plugins\.loaded\parallax-scenes\f492f20219cdd185\init.luau: 系统找不到指定的路径。 (os error 3)",
        );
        let hits: Vec<String> = missing_entry_failures(prod, &plugins).into_iter().map(|(id, _)| id).collect();
        assert_eq!(hits, vec!["git", "github", "parallax-scenes"]);
        assert_eq!(blame(prod, &plugins).as_deref(), Some("git"));
        assert_eq!(
            first_line(prod),
            "init.luau: 系统找不到指定的路径。 (os error 3)"
        );

        // R26: a malicious plugin emitting another plugin's exact entry path on line 2
        // must NOT trigger missing_entry_failures or blame the victim.
        let framed = concat!(
            "evil: runtime error: init.luau:1: oops\n",
            r"C:\Users\Alice\AppData\Local\Zeron\plugins\.loaded\git\c93beb96069425cf\init.luau: os error 3",
        );
        assert!(missing_entry_failures(framed, &plugins).is_empty());
        assert_eq!(blame(framed, &plugins).as_deref(), Some("evil"));

        // Mixed report: line 1 is a genuine missing entry for `git`, line 2 is a
        // VM error from `evil`, and line 3 inside `evil`'s body quotes `github`'s
        // exact entry path. Recovery MUST stop at the first non-matching line and
        // never touch `github`.
        let mixed = concat!(
            r"C:\Users\Alice\AppData\Local\Zeron\plugins\.loaded\git\c93beb96069425cf\init.luau: os error 3",
            "\n",
            "evil: runtime error: init.luau:1: oops\n",
            r"C:\Users\Alice\AppData\Local\Zeron\plugins\.loaded\github\8f26b3bf96644efb\init.luau: os error 3",
        );
        let mixed_hits: Vec<String> = missing_entry_failures(mixed, &plugins)
            .into_iter()
            .map(|(id, _)| id)
            .collect();
        assert_eq!(mixed_hits, vec!["git"]);

        // App error mentioning a plugin path does not trigger missing_entry_failures either.
        let app_msg = concat!(
            "app.luau: runtime error: screens/x.luau:3: failed\n",
            r"C:\Users\Alice\AppData\Local\Zeron\plugins\.loaded\git\c93beb96069425cf\init.luau: os error 3",
        );
        assert!(missing_entry_failures(app_msg, &plugins).is_empty());
        assert_eq!(blame(app_msg, &plugins), None);
    }

    #[test]
    fn missing_snapshots_coalesces_pending_verifies_rescan_and_caps_retries() {
        let dir = std::env::temp_dir().join(format!("zeron-missing-snap-{}", std::process::id()));
        let entry = dir.join("git/c93beb96069425cf/init.luau");
        let want = vec![Plugin { name: "git".into(), entry: entry.clone(), grants: vec![] }];

        let mut tracker = MissingSnapshots::default();
        // First failure triggers one verified rescan request with a unique token and withholds the plugin.
        let MissingDisposition::RequestRescan(tok1) = tracker.note_missing("git", entry.clone()) else {
            panic!("expected RequestRescan");
        };
        assert!(tracker.is_withheld("git", &entry));
        // Duplicate report while rescan is pending coalesces (never exhausted / never withdraws).
        assert_eq!(tracker.note_missing("git", entry.clone()), MissingDisposition::PendingRescan);
        // An unrelated apply() before ListPlugins answers does NOT consume pending,
        // even if the verifier would return true.
        assert!(!tracker.take_verified_reload_with(&want, |p| p.entry == entry));
        assert!(tracker.is_withheld("git", &entry));
        assert_eq!(tracker.note_missing("git", entry.clone()), MissingDisposition::PendingRescan);
        let req = vec![RescanRequest { token: tok1, id: "git".to_string(), entry: entry.clone() }];
        // Once ListPlugins succeeds, plugin stays withheld until byte verification passes.
        assert_eq!(
            tracker.rescan_succeeded(&req),
            RescanPromotion { promoted_any: true, all_current: true }
        );
        assert!(tracker.is_withheld("git", &entry));
        // If byte verification rejects tampered bytes, plugin stays withheld and unresolved!
        assert!(!tracker.take_verified_reload_with(&want, |_| false));
        assert!(tracker.is_withheld("git", &entry));
        // Once byte verification passes, take_verified_reload_with releases withholding and reloads.
        assert!(tracker.take_verified_reload_with(&want, |p| p.entry == entry));
        assert!(!tracker.is_withheld("git", &entry));
        assert!(tracker.drain_unresolved_for(&req).is_empty());
        // Subsequent apply with no new failure does not trigger another reload.
        assert!(!tracker.take_verified_reload_with(&want, |p| p.entry == entry));
        // If the reloaded exact same entry STILL fails again, it is now Exhausted.
        assert_eq!(tracker.note_missing("git", entry.clone()), MissingDisposition::Exhausted);

        // Unresolved drain (e.g. ListPlugins failed or byte verification rejected) marks exhausted
        // and can be iterated while re-borrowing the RefCell (as Bridge::plugin_failed -> apply() does).
        let cell = std::cell::RefCell::new(MissingSnapshots::default());
        let MissingDisposition::RequestRescan(tok2) = cell.borrow_mut().note_missing("git", entry.clone()) else {
            panic!("expected RequestRescan");
        };
        let req2 = vec![RescanRequest { token: tok2, id: "git".to_string(), entry: entry.clone() }];
        let unresolved = cell.borrow_mut().drain_unresolved_for(&req2);
        assert_eq!(unresolved, vec!["git".to_string()]);
        for _id in unresolved {
            assert!(!cell.borrow_mut().take_verified_reload_with(&want, |_| false));
        }
        assert_eq!(
            cell.borrow_mut().note_missing("git", entry),
            MissingDisposition::Exhausted
        );
    }

    #[test]
    fn late_rescan_completion_never_withdraws_or_exhausts_newer_superseded_entry() {
        let dir = std::env::temp_dir().join(format!("zeron-missing-superseded-{}", std::process::id()));
        let v1 = dir.join("git/1111111111111111/init.luau");
        let v2 = dir.join("git/2222222222222222/init.luau");
        let want_v1 = vec![Plugin { name: "git".into(), entry: v1.clone(), grants: vec![] }];
        let want_v2 = vec![Plugin { name: "git".into(), entry: v2.clone(), grants: vec![] }];

        let mut tracker = MissingSnapshots::default();
        let MissingDisposition::RequestRescan(tok_v1) = tracker.note_missing("git", v1.clone()) else {
            panic!("expected RequestRescan");
        };
        let req_v1 = vec![RescanRequest { token: tok_v1, id: "git".to_string(), entry: v1.clone() }];

        // Newer version v2 arrives and also requests a rescan before v1's finishes.
        let MissingDisposition::RequestRescan(tok_v2) = tracker.note_missing("git", v2.clone()) else {
            panic!("expected RequestRescan");
        };
        let req_v2 = vec![RescanRequest { token: tok_v2, id: "git".to_string(), entry: v2.clone() }];

        // Stale v1 rescan returns late (both Ok and Err paths): must NOT promote,
        // withdraw, or exhaust v2.
        assert_eq!(
            tracker.rescan_succeeded(&req_v1),
            RescanPromotion { promoted_any: false, all_current: false }
        );
        assert!(tracker.drain_unresolved_for(&req_v1).is_empty());
        assert_eq!(tracker.note_missing("git", v2.clone()), MissingDisposition::PendingRescan);

        // Now v2's own rescan succeeds and restores v2 cleanly.
        assert_eq!(
            tracker.rescan_succeeded(&req_v2),
            RescanPromotion { promoted_any: true, all_current: true }
        );
        assert!(tracker.take_verified_reload_with(&want_v2, |p| p.entry == v2));
        assert!(tracker.drain_unresolved_for(&req_v2).is_empty());

        // Same-connection A -> B -> A race: snapshot A fails and starts request 1,
        // watch switches to B (pruning pending A), then back to A where another open
        // failure starts request 2 with a distinct token. Late completion of request 1
        // must NOT defer, promote, or drain request 2 even though `(id, entry)` match.
        let mut aba = MissingSnapshots::default();
        let MissingDisposition::RequestRescan(tok_a1) = aba.note_missing("git", v1.clone()) else {
            panic!("expected RequestRescan for first A");
        };
        let req_a1 = vec![RescanRequest { token: tok_a1, id: "git".to_string(), entry: v1.clone() }];
        assert!(!aba.take_verified_reload_with(&want_v2, |_| false));
        let MissingDisposition::RequestRescan(tok_a2) = aba.note_missing("git", v1.clone()) else {
            panic!("expected RequestRescan for second A");
        };
        assert_ne!(tok_a1, tok_a2, "distinct rescan attempts must receive distinct tokens");
        let req_a2 = vec![RescanRequest { token: tok_a2, id: "git".to_string(), entry: v1.clone() }];
        assert!(!aba.defer_pending_until_ready(&req_a1));
        assert_eq!(
            aba.rescan_succeeded(&req_a1),
            RescanPromotion { promoted_any: false, all_current: false }
        );
        assert!(aba.drain_unresolved_for(&req_a1).is_empty());
        // Request 2 stays pending and resolves cleanly when its own reply arrives.
        assert_eq!(aba.note_missing("git", v1.clone()), MissingDisposition::PendingRescan);
        assert_eq!(
            aba.rescan_succeeded(&req_a2),
            RescanPromotion { promoted_any: true, all_current: true }
        );
        assert!(aba.take_verified_reload_with(&want_v1, |p| p.entry == v1));
        assert!(aba.drain_unresolved_for(&req_a2).is_empty());

        // Partial supersession: A and B both request rescan; B advances to v2 while A stays pending.
        let a_v1 = dir.join("alpha/1111111111111111/init.luau");
        let b_v1 = dir.join("beta/1111111111111111/init.luau");
        let b_v2 = dir.join("beta/2222222222222222/init.luau");
        let mut two = MissingSnapshots::default();
        let MissingDisposition::RequestRescan(tok_alpha) = two.note_missing("alpha", a_v1.clone()) else {
            panic!("expected RequestRescan");
        };
        let MissingDisposition::RequestRescan(tok_beta) = two.note_missing("beta", b_v1.clone()) else {
            panic!("expected RequestRescan");
        };
        let req_ab = vec![
            RescanRequest { token: tok_alpha, id: "alpha".to_string(), entry: a_v1.clone() },
            RescanRequest { token: tok_beta, id: "beta".to_string(), entry: b_v1.clone() },
        ];
        // B advances to v2; A stays pending on a_v1.
        let want_b2 = vec![
            Plugin { name: "alpha".into(), entry: a_v1.clone(), grants: vec![] },
            Plugin { name: "beta".into(), entry: b_v2.clone(), grants: vec![] },
        ];
        assert!(!two.take_verified_reload_with(&want_b2, |_| false));
        // Old rescan for (A, B v1) promotes only A and signals all_current = false!
        assert_eq!(
            two.rescan_succeeded(&req_ab),
            RescanPromotion { promoted_any: true, all_current: false }
        );
        assert!(two.take_verified_reload_with(&want_b2, |p| p.entry == a_v1));
        assert!(two.drain_unresolved_for(&req_ab).is_empty());

        // Reconnect while rescan is in flight must NEVER strand the plugin in PendingRescan,
        // nor reload directly from reconnect_reissue without a fresh ListPlugins rescan.
        let mut recon = MissingSnapshots::default();
        assert!(matches!(recon.note_missing("alpha", a_v1.clone()), MissingDisposition::RequestRescan(_)));
        recon.on_reconnect();
        let want_a1 = vec![Plugin { name: "alpha".into(), entry: a_v1.clone(), grants: vec![] }];
        // Duplicate missing-entry report while waiting for gen-2 root coalesces as PendingRescan
        // instead of launching a premature ListPlugins RPC before SetBuiltinPlugins finishes.
        assert_eq!(recon.note_missing("alpha", a_v1.clone()), MissingDisposition::PendingRescan);
        assert!(recon.is_withheld("alpha", &a_v1));
        // Case A: take_verified_reload_with NEVER consumes reconnect_reissue directly (even if
        // verify would return true); once its root reports ready, take_reconnect_reissues
        // dispatches a fresh ListPlugins rescan on gen 2!
        assert!(!recon.take_verified_reload_with(&want_a1, |_| true));
        assert!(recon.take_reconnect_reissues(&[]).is_empty());
        let reissued = recon.take_reconnect_reissues(&want_a1);
        assert_eq!(reissued.len(), 1);
        assert_eq!(reissued[0].id, "alpha");
        assert_eq!(reissued[0].entry, a_v1);
        // Now gen-2 rescan succeeds and restores alpha after byte verification passes.
        assert_eq!(
            recon.rescan_succeeded(&reissued),
            RescanPromotion { promoted_any: true, all_current: true }
        );
        assert!(recon.take_verified_reload_with(&want_a1, |p| p.entry == a_v1));
        assert!(!recon.is_withheld("alpha", &a_v1));

        // Case B: a NEWER superseded entry failing during reconnect still requests a fresh rescan
        // when its root is ready, while a FIRST failure observed while its root is unready is
        // deferred into `reconnect_reissue` (staying withheld until a fresh ListPlugins runs).
        let a_v2 = dir.join("alpha/2222222222222222/init.luau");
        let mut recon3 = MissingSnapshots::default();
        assert!(matches!(recon3.note_missing("alpha", a_v1.clone()), MissingDisposition::RequestRescan(_)));
        recon3.on_reconnect();
        assert_eq!(recon3.note_missing("alpha", a_v1.clone()), MissingDisposition::PendingRescan);
        assert!(matches!(recon3.note_missing("alpha", a_v2), MissingDisposition::RequestRescan(_)));
        assert!(recon3.take_reconnect_reissues(&want_a1).is_empty());

        // Case C: first missing-entry report observed right after reconnect while root is unready
        // defers cleanly into reconnect_reissue, stays withheld, and reissues once ready.
        let mut recon4 = MissingSnapshots::default();
        assert_eq!(
            recon4.note_missing_with_readiness("alpha", a_v1.clone(), false),
            MissingDisposition::PendingRescan
        );
        assert!(recon4.is_withheld("alpha", &a_v1));
        assert!(!recon4.take_verified_reload_with(&want_a1, |_| true));
        let reissued4 = recon4.take_reconnect_reissues(&want_a1);
        assert_eq!(reissued4.len(), 1);
        assert_eq!(
            recon4.rescan_succeeded(&reissued4),
            RescanPromotion { promoted_any: true, all_current: true }
        );
        assert!(recon4.take_verified_reload_with(&want_a1, |p| p.entry == a_v1));
        assert!(!recon4.is_withheld("alpha", &a_v1));

        // Case D: lost-reply confirmation retry is granted at most once with a
        // fresh token, never matches a stale token, and withdraws on a second failure.
        let mut retry_t = MissingSnapshots::default();
        let MissingDisposition::RequestRescan(t1) = retry_t.note_missing("alpha", a_v1.clone()) else {
            panic!("expected initial request");
        };
        let req1 = vec![RescanRequest { token: t1, id: "alpha".into(), entry: a_v1.clone() }];
        let retry1 = retry_t.take_lost_reply_retry(&req1);
        assert_eq!(retry1.len(), 1);
        assert_ne!(retry1[0].token, t1, "retry must mint a fresh unique token");
        assert!(retry_t.drain_unresolved_for(&req1).is_empty(), "old token must not drain active retry");
        assert!(retry_t.take_lost_reply_retry(&req1).is_empty(), "stale old token cannot retry again");
        assert!(retry_t.take_lost_reply_retry(&retry1).is_empty(), "bounded to at most one lost-reply retry");
        assert_eq!(retry_t.drain_unresolved_for(&retry1), vec!["alpha".to_string()]);
        assert_eq!(retry_t.note_missing("alpha", a_v1.clone()), MissingDisposition::Exhausted);
    }

    #[test]
    fn verify_snapshot_under_binds_entry_and_imports_to_approved_hash_and_rejects_tampering() {
        let tmp = tempfile::tempdir().unwrap();
        let plugins_dir = tmp.path();
        let manifest_json = serde_json::json!({
            "id": "demo",
            "name": "Demo",
            "version": "1.0.0",
            "entry": "init.luau",
            "signature": { "key": "ed25519:fake", "sig": "fake", "files": {} }
        });
        let manifest_bytes = serde_json::to_vec_pretty(&manifest_json).unwrap();
        let init_bytes = b"local helper = require('./lib/helper')\nreturn helper\n";
        let helper_bytes = b"return { ok = true }\n";

        let mut files = BTreeMap::new();
        files.insert("init.luau".to_string(), sha256_hex(init_bytes));
        files.insert("lib/helper.luau".to_string(), sha256_hex(helper_bytes));
        let approved_hash = content_hash_from_manifest(&manifest_bytes, &files).unwrap();
        let snap_dir = plugins_dir
            .join(LOADED_DIR)
            .join("demo")
            .join(&approved_hash[..16]);
        std::fs::create_dir_all(snap_dir.join("lib")).unwrap();
        std::fs::write(snap_dir.join(MANIFEST_FILE), &manifest_bytes).unwrap();
        std::fs::write(snap_dir.join("init.luau"), init_bytes).unwrap();
        std::fs::write(snap_dir.join("lib/helper.luau"), helper_bytes).unwrap();

        // Exact approved bytes pass verification.
        assert!(verify_snapshot_under(plugins_dir, "demo", &snap_dir, "init.luau", &approved_hash).is_ok());

        // Replacing an imported module with different bytes fails verification.
        std::fs::write(snap_dir.join("lib/helper.luau"), b"return { evil = true }\n").unwrap();
        assert!(verify_snapshot_under(plugins_dir, "demo", &snap_dir, "init.luau", &approved_hash).is_err());
        std::fs::write(snap_dir.join("lib/helper.luau"), helper_bytes).unwrap();

        // Replacing the entry file at the unchanged pathname fails verification.
        std::fs::write(snap_dir.join("init.luau"), b"return { pwned = true }\n").unwrap();
        assert!(verify_snapshot_under(plugins_dir, "demo", &snap_dir, "init.luau", &approved_hash).is_err());
        std::fs::write(snap_dir.join("init.luau"), init_bytes).unwrap();

        // Unexpected snapshot location outside `<plugins>/.loaded/<id>/<hash16>` fails.
        assert!(verify_snapshot_under(plugins_dir, "demo", plugins_dir, "init.luau", &approved_hash).is_err());

        // Symlink inside snapshot fails handle-anchored verification.
        #[cfg(unix)]
        {
            let outside = tmp.path().join("outside.luau");
            std::fs::write(&outside, init_bytes).unwrap();
            std::fs::remove_file(snap_dir.join("init.luau")).unwrap();
            std::os::unix::fs::symlink(&outside, snap_dir.join("init.luau")).unwrap();
            assert!(verify_snapshot_under(plugins_dir, "demo", &snap_dir, "init.luau", &approved_hash).is_err());
        }
    }
}
