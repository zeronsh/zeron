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

/// All plugins blamed by a direct loader entry-open diagnostic (`<entry>: <os error>`,
/// possibly multiline when several plugins failed to open in the same load pass,
/// e.g. localized Windows `os error 3` after an engine restart).
///
/// Only triggers when the very first non-empty line is itself a direct
/// `<plugin.entry>: ` failure — never when line 1 is a plugin VM or app runtime
/// error whose body/traceback happens to contain another plugin's path (R26).
pub fn missing_entry_failures(error: &str, plugins: &[Plugin]) -> Vec<(String, PathBuf)> {
    let mut lines = error.lines().map(str::trim).filter(|l| !l.is_empty());
    let Some(first) = lines.next() else {
        return Vec::new();
    };
    let Some(first_hit) = direct_entry_match(first, plugins) else {
        return Vec::new();
    };
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    seen.insert(first_hit.0.clone());
    out.push(first_hit);
    for line in lines {
        if let Some((id, entry)) = direct_entry_match(line, plugins)
            && seen.insert(id.clone())
        {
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
    // Its own VM's error: named for it, first thing.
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

/// The file an app's error is at: after its VM's preamble (`app.luau:
/// runtime error: `), up to `.luau:<line>`.
fn located(error: &str) -> Option<&str> {
    let line = error.lines().next()?;
    let rest = line.split_once(" error: ").map_or(line, |(_, rest)| rest);
    let end = rest.find(".luau:")? + ".luau".len();
    rest[end + 1..].starts_with(|c: char| c.is_ascii_digit()).then(|| &rest[..end])
}

/// Whether `file` is in `dir`, by whole parts (`/var` and `/private/var`
/// are one folder on macOS).
fn within(file: &std::path::Path, dir: &std::path::Path) -> bool {
    if dir.as_os_str().is_empty() {
        return false;
    }
    let bare = |p: &std::path::Path| p.strip_prefix("/private").map(|rest| std::path::Path::new("/").join(rest)).unwrap_or_else(|_| p.to_path_buf());
    bare(file).starts_with(bare(dir))
}

/// What failed, by name, with what it was when it failed (its file's print,
/// a plugin's hash) and why: told once, tried again once it changes.
#[derive(Default)]
pub struct Failures {
    by: HashMap<String, (String, String)>,
}

impl Failures {
    /// `what` failed as of `version`: whether that's news (to be told).
    pub fn fail(&mut self, what: &str, version: &str, why: &str) -> bool {
        match self.by.get(what) {
            Some((v, _)) if v == version => false,
            _ => {
                self.by.insert(what.into(), (version.into(), first_line(why)));
                true
            }
        }
    }

    /// Whether `what`, as of `version`, stays out. One that has changed
    /// since it failed is forgotten, to be tried again.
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

    /// `what` is gone (removed): a new one of that name starts afresh.
    pub fn forget(&mut self, what: &str) {
        self.by.remove(what);
    }

    /// Everything named under `prefix` is forgotten, to be tried again:
    /// whether any was.
    pub fn forget_under(&mut self, prefix: &str) -> bool {
        let before = self.by.len();
        self.by.retain(|what, _| !what.starts_with(prefix));
        self.by.len() != before
    }

    pub fn why(&self, what: &str) -> Option<&str> {
        self.by.get(what).map(|(_, why)| why.as_str())
    }
}

/// Tracks plugin snapshot entries that failed to open because their snapshot
/// file disappeared on disk (e.g. an engine restart race), allowing a single
/// verified engine rescan + reload once the same-hash snapshot reappears on
/// disk without permanently withdrawing the plugin or looping forever.
#[derive(Default)]
pub struct MissingSnapshots {
    pending: HashMap<String, PathBuf>,
    attempted: HashSet<(String, PathBuf)>,
}

impl MissingSnapshots {
    /// Record a missing snapshot entry for `id`. Returns `true` on the first
    /// attempt for this `(id, entry)` (caller should request an engine rescan),
    /// or `false` if recovery was already tried for this exact entry.
    pub fn note_missing(&mut self, id: &str, entry: PathBuf) -> bool {
        let key = (id.to_owned(), entry.clone());
        if !self.attempted.insert(key) {
            return false;
        }
        self.pending.insert(id.to_owned(), entry);
        true
    }

    /// Clear any pending missing entries that are now back on disk and return
    /// whether at least one wanted plugin was restored and needs a reload even
    /// if the plugin list (`loaded == want`) did not change.
    pub fn take_restored(&mut self, want: &[Plugin]) -> bool {
        self.take_restored_with(want, |path| path.is_file())
    }

    pub(crate) fn take_restored_with(
        &mut self,
        want: &[Plugin],
        exists: impl Fn(&Path) -> bool,
    ) -> bool {
        let mut restored = false;
        for plugin in want {
            if let Some(missing_entry) = self.pending.get(&plugin.name)
                && missing_entry == &plugin.entry
                && exists(&plugin.entry)
            {
                self.pending.remove(&plugin.name);
                restored = true;
            }
        }
        self.pending
            .retain(|id, entry| want.iter().any(|p| p.name == *id && &p.entry == entry));
        self.attempted
            .retain(|(id, entry)| want.iter().any(|p| p.name == *id && &p.entry == entry));
        restored
    }

    /// Any plugin ids in `ids` whose missing snapshot was still not restored
    /// after an engine rescan completed, removing them from `pending` so the
    /// caller can withdraw them cleanly instead of leaving them stuck.
    pub fn drain_unresolved_for(&mut self, ids: &[String]) -> Vec<String> {
        let mut unresolved = Vec::new();
        for id in ids {
            if self.pending.remove(id).is_some() {
                unresolved.push(id.clone());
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

/// What's between the first pair of backticks after `start`.
fn quoted<'a>(line: &'a str, start: &str) -> Option<&'a str> {
    let rest = &line[line.find(start)? + start.len()..];
    rest.split('`').next()
}

/// `line` (zgx's words) in plain ones, if it's a rule a plugin broke.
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

/// An error's first line, without the VM's preamble and the copy's path: what
/// a person reads ("sidebar.luau:12: attempt to index nil").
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
        // The app's own, or a plugin whose name only starts another's: nobody's.
        assert_eq!(blame("app.luau: runtime error: screens/card.luau:3: oops", &plugins), None);
        assert_eq!(blame("focused: runtime error: x", &plugins), None);
        let private = "app.luau: runtime error: /private/d/plugins/.loaded/focus/0123/a.luau:2: x";
        assert_eq!(blame(private, &plugins).as_deref(), Some("focus"));
    }

    /// R26: one plugin can't get another withdrawn by naming its snapshot
    /// in an error of its own (or of a module it replaced).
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
        // (A folder whose name only starts another's isn't in it.)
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
        // A new version: tried again, and told again if it fails again.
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

    /// zgx's words for its rules, as a plugin's row says them; anything else
    /// as it is. (`loading_tests` holds these to what zgx really says.)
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

        // App error mentioning a plugin path does not trigger missing_entry_failures either.
        let app_msg = concat!(
            "app.luau: runtime error: screens/x.luau:3: failed\n",
            r"C:\Users\Alice\AppData\Local\Zeron\plugins\.loaded\git\c93beb96069425cf\init.luau: os error 3",
        );
        assert!(missing_entry_failures(app_msg, &plugins).is_empty());
        assert_eq!(blame(app_msg, &plugins), None);
    }

    #[test]
    fn missing_snapshots_reloads_on_same_hash_restoration_and_caps_retries() {
        let dir = std::env::temp_dir().join(format!("zeron-missing-snap-{}", std::process::id()));
        let entry = dir.join("git/c93beb96069425cf/init.luau");
        let want = vec![Plugin { name: "git".into(), entry: entry.clone(), grants: vec![] }];

        let mut tracker = MissingSnapshots::default();
        // First failure triggers one recovery attempt.
        assert!(tracker.note_missing("git", entry.clone()));
        // While file is still missing, unchanged list does not trigger a reload.
        assert!(!tracker.take_restored_with(&want, |_| false));
        // Duplicate failure for the same missing entry does not loop.
        assert!(!tracker.note_missing("git", entry.clone()));
        // Once the engine restores the exact same snapshot path/hash on disk,
        // take_restored signals a forced reload even though `want` is unchanged.
        assert!(tracker.take_restored_with(&want, |p| p == entry));
        // Subsequent apply with no missing entries does not trigger another reload.
        assert!(!tracker.take_restored_with(&want, |p| p == entry));

        // Unresolved drain can be iterated while re-borrowing the RefCell
        // (as Bridge::plugin_failed -> apply() does).
        let cell = std::cell::RefCell::new(MissingSnapshots::default());
        assert!(cell.borrow_mut().note_missing("git", entry.clone()));
        let unresolved = cell.borrow_mut().drain_unresolved_for(&["git".to_string()]);
        assert_eq!(unresolved, vec!["git".to_string()]);
        for _id in unresolved {
            assert!(!cell.borrow_mut().take_restored_with(&want, |_| false));
        }
    }
}
