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

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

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
    /// connection's ready root to either confirm the file is back on disk or
    /// reissue a fresh rescan.
    reconnect_reissue: HashMap<String, PathBuf>,
    verified_reload: HashMap<String, (PathBuf, u64)>,
    exhausted: HashSet<(String, PathBuf)>,
}

impl MissingSnapshots {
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
    /// (i.e. its root has reported ready on the new connection, and it was not
    /// already restored on disk by `take_verified_reload`) and re-register them
    /// as `pending` with fresh unique tokens for a rescan on the active
    /// connection. Pairs whose root is still unready stay queued in
    /// `reconnect_reissue` until that root becomes ready.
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

    /// Clear any verified restorations that are now back on disk and return
    /// whether at least one wanted plugin needs a forced reload even if
    /// `loaded == want`. Never consumes `pending` rescans before `ListPlugins`
    /// has answered, and only consumes `reconnect_reissue` entries once their
    /// root has reported ready (`ready_ids`).
    pub fn take_verified_reload(&mut self, want: &[Plugin], ready_ids: &HashSet<&str>) -> bool {
        self.take_verified_reload_with(want, ready_ids, |path| path.is_file())
    }

    pub(crate) fn take_verified_reload_with(
        &mut self,
        want: &[Plugin],
        ready_ids: &HashSet<&str>,
        exists: impl Fn(&Path) -> bool,
    ) -> bool {
        let mut restored = false;
        for plugin in want {
            if let Some((missing_entry, _)) = self.verified_reload.get(&plugin.name)
                && missing_entry == &plugin.entry
                && exists(&plugin.entry)
            {
                self.verified_reload.remove(&plugin.name);
                restored = true;
            } else if let Some(missing_entry) = self.reconnect_reissue.get(&plugin.name)
                && missing_entry == &plugin.entry
                && ready_ids.contains(plugin.name.as_str())
                && exists(&plugin.entry)
            {
                self.reconnect_reissue.remove(&plugin.name);
                self.exhausted
                    .insert((plugin.name.clone(), plugin.entry.clone()));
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
        let ready_git: HashSet<&str> = ["git"].into_iter().collect();

        let mut tracker = MissingSnapshots::default();
        // First failure triggers one verified rescan request with a unique token.
        let MissingDisposition::RequestRescan(tok1) = tracker.note_missing("git", entry.clone()) else {
            panic!("expected RequestRescan");
        };
        // Duplicate report while rescan is pending coalesces (never exhausted / never withdraws).
        assert_eq!(tracker.note_missing("git", entry.clone()), MissingDisposition::PendingRescan);
        // An unrelated apply() before ListPlugins answers does NOT consume pending,
        // even if the file has already reappeared on disk.
        assert!(!tracker.take_verified_reload_with(&want, &ready_git, |p| p == entry));
        assert_eq!(tracker.note_missing("git", entry.clone()), MissingDisposition::PendingRescan);
        let req = vec![RescanRequest { token: tok1, id: "git".to_string(), entry: entry.clone() }];
        // Once ListPlugins succeeds, take_verified_reload signals a forced same-hash reload.
        assert_eq!(
            tracker.rescan_succeeded(&req),
            RescanPromotion { promoted_any: true, all_current: true }
        );
        assert!(tracker.take_verified_reload_with(&want, &ready_git, |p| p == entry));
        assert!(tracker.drain_unresolved_for(&req).is_empty());
        // Subsequent apply with no new failure does not trigger another reload.
        assert!(!tracker.take_verified_reload_with(&want, &ready_git, |p| p == entry));
        // If the reloaded exact same entry STILL fails again, it is now Exhausted.
        assert_eq!(tracker.note_missing("git", entry.clone()), MissingDisposition::Exhausted);

        // Unresolved drain (e.g. ListPlugins failed or file still missing) marks exhausted
        // and can be iterated while re-borrowing the RefCell (as Bridge::plugin_failed -> apply() does).
        let cell = std::cell::RefCell::new(MissingSnapshots::default());
        let MissingDisposition::RequestRescan(tok2) = cell.borrow_mut().note_missing("git", entry.clone()) else {
            panic!("expected RequestRescan");
        };
        let req2 = vec![RescanRequest { token: tok2, id: "git".to_string(), entry: entry.clone() }];
        let unresolved = cell.borrow_mut().drain_unresolved_for(&req2);
        assert_eq!(unresolved, vec!["git".to_string()]);
        for _id in unresolved {
            assert!(!cell.borrow_mut().take_verified_reload_with(&want, &ready_git, |_| false));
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
        let ready_git: HashSet<&str> = ["git"].into_iter().collect();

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
        assert!(tracker.take_verified_reload_with(&want_v2, &ready_git, |p| p == v2));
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
        assert!(!aba.take_verified_reload_with(&want_v2, &ready_git, |_| false));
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
        assert!(aba.take_verified_reload_with(&want_v1, &ready_git, |p| p == v1));
        assert!(aba.drain_unresolved_for(&req_a2).is_empty());

        // Partial supersession: A and B both request rescan; B advances to v2 while A stays pending.
        let a_v1 = dir.join("alpha/1111111111111111/init.luau");
        let b_v1 = dir.join("beta/1111111111111111/init.luau");
        let b_v2 = dir.join("beta/2222222222222222/init.luau");
        let ready_ab: HashSet<&str> = ["alpha", "beta"].into_iter().collect();
        let ready_none: HashSet<&str> = HashSet::new();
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
        assert!(!two.take_verified_reload_with(&want_b2, &ready_ab, |_| false));
        // Old rescan for (A, B v1) promotes only A and signals all_current = false!
        assert_eq!(
            two.rescan_succeeded(&req_ab),
            RescanPromotion { promoted_any: true, all_current: false }
        );
        assert!(two.take_verified_reload_with(&want_b2, &ready_ab, |p| p == a_v1));
        assert!(two.drain_unresolved_for(&req_ab).is_empty());

        // Reconnect while rescan is in flight must NEVER strand the plugin in PendingRescan,
        // nor consume its single retry before the new engine's root reports ready.
        let mut recon = MissingSnapshots::default();
        assert!(matches!(recon.note_missing("alpha", a_v1.clone()), MissingDisposition::RequestRescan(_)));
        recon.on_reconnect();
        let want_a1 = vec![Plugin { name: "alpha".into(), entry: a_v1.clone(), grants: vec![] }];
        let ready_alpha: HashSet<&str> = ["alpha"].into_iter().collect();
        // Duplicate missing-entry report while waiting for gen-2 root coalesces as PendingRescan
        // instead of launching a premature ListPlugins RPC before SetBuiltinPlugins finishes.
        assert_eq!(recon.note_missing("alpha", a_v1.clone()), MissingDisposition::PendingRescan);
        // Case A: while the plugin's root is still unready (`ready_ids` empty), neither
        // take_verified_reload nor take_reconnect_reissues consumes it; once its root reports
        // ready and the file is still missing -> reissued on gen 2!
        assert!(!recon.take_verified_reload_with(&want_a1, &ready_none, |_| false));
        assert!(recon.take_reconnect_reissues(&[]).is_empty());
        let reissued = recon.take_reconnect_reissues(&want_a1);
        assert_eq!(reissued.len(), 1);
        assert_eq!(reissued[0].id, "alpha");
        assert_eq!(reissued[0].entry, a_v1);
        // Now gen-2 rescan succeeds and restores alpha.
        assert_eq!(
            recon.rescan_succeeded(&reissued),
            RescanPromotion { promoted_any: true, all_current: true }
        );
        assert!(recon.take_verified_reload_with(&want_a1, &ready_alpha, |p| p == a_v1));

        // Case B: file exists on disk while gen-2 root is STILL unready -> must NOT consume
        // reconnect_reissue yet; once gen-2 root reports ready -> reloads directly!
        let mut recon2 = MissingSnapshots::default();
        assert!(matches!(recon2.note_missing("alpha", a_v1.clone()), MissingDisposition::RequestRescan(_)));
        recon2.on_reconnect();
        assert!(
            !recon2.take_verified_reload_with(&want_a1, &ready_none, |p| p == a_v1),
            "must not consume reconnect_reissue before new root is ready"
        );
        assert!(recon2.take_verified_reload_with(&want_a1, &ready_alpha, |p| p == a_v1));
        assert!(recon2.take_reconnect_reissues(&want_a1).is_empty());

        // Case C: a NEWER superseded entry failing during reconnect still requests a fresh rescan
        // when its root is ready, while a FIRST failure observed while its root is unready is
        // deferred into `reconnect_reissue` (never exhausting before registration).
        let a_v2 = dir.join("alpha/2222222222222222/init.luau");
        let mut recon3 = MissingSnapshots::default();
        assert!(matches!(recon3.note_missing("alpha", a_v1.clone()), MissingDisposition::RequestRescan(_)));
        recon3.on_reconnect();
        assert_eq!(recon3.note_missing("alpha", a_v1.clone()), MissingDisposition::PendingRescan);
        assert!(matches!(recon3.note_missing("alpha", a_v2), MissingDisposition::RequestRescan(_)));
        assert!(recon3.take_reconnect_reissues(&want_a1).is_empty());

        // Case D: first missing-entry report observed right after reconnect while root is unready
        // defers cleanly into reconnect_reissue until the root reports ready.
        let mut recon4 = MissingSnapshots::default();
        assert_eq!(
            recon4.note_missing_with_readiness("alpha", a_v1.clone(), false),
            MissingDisposition::PendingRescan
        );
        assert!(!recon4.take_verified_reload_with(&want_a1, &ready_none, |p| p == a_v1));
        assert!(recon4.take_verified_reload_with(&want_a1, &ready_alpha, |p| p == a_v1));
        assert!(recon4.take_reconnect_reissues(&want_a1).is_empty());

        // Case E: lost-reply confirmation retry is granted at most once with a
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
}
