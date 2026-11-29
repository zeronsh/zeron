//! What the main window runs: Zeron's own interface, with the active template
//! laid over it. A template is a whole app (its `app.luau`, `screens/`,
//! `ds/`, `assets/`…, like a WordPress theme), and any file it doesn't have
//! is Zeron's, as a child theme inherits.
//!
//! zgx fixes a host's app file when the host is made, and keys each module's
//! state by its path from the app's folder (`screens/shell/sidebar.luau::…`).
//! So the main window always runs from one folder, `<data>/templates/.live/`,
//! and switching templates rewrites what's in it, then reloads: no new window,
//! and state kept wherever the two have the same module.
//!
//! ```text
//! <data>/templates/
//!   .zeron/        Zeron's own, as this build has it (`sync_zeron`), with
//!                  zeron-template.json, .hashes.json, .catalog.json
//!   .live/         .zeron with the active template on top (`compose`)
//!   .active        the active template's id ("zeron", Zeron's own)
//!   .status.json   what failed, per template
//!   <id>/          a template: zeron-template.json, any of .zeron's files
//! ```
//!
//! Files are copied, never linked, and rewritten only where their bytes
//! differ (zgx reloads for any file whose time moves). Some paths are never a
//! template's, whatever it holds (`NEVER_TEMPLATED`): Zeron's own always.

use std::{
    collections::{BTreeMap, BTreeSet},
    hash::{DefaultHasher, Hash, Hasher},
    path::{Component, Path, PathBuf},
};

pub const ZERON: &str = ".zeron";
pub const LIVE: &str = ".live";
pub const ACTIVE: &str = ".active";
pub const STATUS: &str = ".status.json";
/// Zeron's own template's id.
pub const BUILTIN: &str = "zeron";
/// This Zeron's version (the root workspace's, from build.rs): what `.zeron`
/// is stamped with, and what a template made from it records.
pub const ZERON_VERSION: &str = env!("ZERON_VERSION");

/// Paths no template replaces: allowing plugins, your account and signing
/// in, and the aliases every module resolves by. A template's copies of them
/// are left out.
pub const NEVER_TEMPLATED: &[&str] = &["screens/plugins/", "screens/templates/", "account/", ".luaurc"];

/// What of `ui/` isn't the main window's interface: the gallery and its
/// demos, tests and their fixtures, the intro, the consent windows (each
/// its own host, always Zeron's own), and the official templates' files
/// (`official`: each installed as a template of its own).
fn not_the_app(rel: &str) -> bool {
    let first = rel.split('/').next().unwrap_or(rel);
    matches!(first, "demos" | "tests" | ".zgx") || super::official::source_file(rel)
        || matches!(rel, "gallery.luau" | "intro.luau" | "consent.luau" | "template_consent.luau")
        || (!rel.contains('/') && rel.ends_with("_fixture.luau"))
}

/// Compared as a case-insensitive filesystem (macOS's, Windows') names
/// files (`zeron_plugin_guard::path::fold`): `Screens/Plugins/page.luau`,
/// `ſcreens/plugins/page.luau` (U+017F folds to s) and
/// `screens/plugins./page.luau` are Zeron's plugins page there too.
pub fn never_templated(rel: &str) -> bool {
    use zeron_plugin_guard::path::fold;
    let rel = fold(rel);
    NEVER_TEMPLATED.iter().any(|p| {
        let p = fold(p);
        rel == p || rel.starts_with(&format!("{p}/"))
    })
}

/// A template's own files that aren't part of its interface (its README
/// links the authoring guide).
pub fn template_meta(rel: &str) -> bool {
    matches!(rel, "zeron-template.json" | "preview.png" | "README.md")
}

pub fn hash(bytes: &[u8]) -> String {
    let mut h = DefaultHasher::new();
    bytes.hash(&mut h);
    format!("{:016x}", h.finish())
}

/// Whether `rel` is a plain relative path: normal parts, none a dotfile but
/// `.luaurc` at the top.
pub fn plain(rel: &str) -> bool {
    !rel.is_empty()
        && Path::new(rel).components().all(|c| match c {
            Component::Normal(name) => {
                let name = name.to_string_lossy();
                !name.starts_with('.') || rel == ".luaurc"
            }
            _ => false,
        })
}

/// Every regular file under `dir` (no links followed), by its path from `dir`,
/// that `keep` keeps. Dot folders are skipped.
pub fn files(dir: &Path, keep: impl Fn(&str) -> bool) -> BTreeMap<String, PathBuf> {
    let mut out = BTreeMap::new();
    walk(dir, keep, |rel, path, _| {
        out.insert(rel, path);
    });
    out
}

/// Each regular file under `dir` that `keep` keeps, as [`files`] finds them,
/// handed to `each` with its folder entry (which has its size and time
/// written: on Windows without opening the file, which `fs::metadata` does).
fn walk(dir: &Path, keep: impl Fn(&str) -> bool, mut each: impl FnMut(String, PathBuf, &std::fs::DirEntry)) {
    let mut stack = vec![dir.to_path_buf()];
    while let Some(at) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&at) else { continue };
        for entry in entries.flatten() {
            let Ok(kind) = entry.file_type() else { continue };
            let path = entry.path();
            let Ok(rel) = path.strip_prefix(dir) else { continue };
            let rel = rel.to_string_lossy().replace('\\', "/");
            if kind.is_dir() {
                if !entry.file_name().to_string_lossy().starts_with('.') {
                    stack.push(path);
                }
            } else if kind.is_file() && plain(&rel) && keep(&rel) {
                each(rel, path, &entry);
            }
        }
    }
}

/// Writes `bytes` to `path` unless it holds them already (through a file
/// beside it renamed over it, so nothing reads half a file): whether it wrote.
pub fn put(path: &Path, bytes: &[u8]) -> std::io::Result<bool> {
    if std::fs::read(path).is_ok_and(|now| now == bytes) {
        return Ok(false);
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let tmp = path.with_file_name(format!(".{name}.tmp"));
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, path)?;
    Ok(true)
}

/// Makes `to` hold exactly `want` (by path from `to`: where each comes from),
/// touching only what differs and leaving `keep`'s paths alone: how many
/// files changed.
pub fn mirror(to: &Path, want: &BTreeMap<String, PathBuf>, keep: impl Fn(&str) -> bool) -> std::io::Result<usize> {
    mirror_reading(to, want, keep, |_, _| {})
}

/// [`mirror`], handing each wanted file's bytes to `read` as they're read.
///
/// The files are read and written on several threads: on Windows, the
/// antivirus scans each file as it's first read and as it's written, one at
/// a time on the thread doing it, so a thousand files laid down one by one
/// (a first launch, Zeron's own copied twice over) took six seconds before
/// the window could open, and a few at once take a fraction of that.
///
/// The words (`locales/`) are laid down before anything else, all of them
/// in place before the first script is: see [`laid_first`].
fn mirror_reading(
    to: &Path,
    want: &BTreeMap<String, PathBuf>,
    keep: impl Fn(&str) -> bool,
    read: impl Fn(&str, &[u8]) + Sync,
) -> std::io::Result<usize> {
    let changed = std::sync::atomic::AtomicUsize::new(0);
    let (first, rest): (Vec<(&String, &PathBuf)>, Vec<(&String, &PathBuf)>) = want.iter().partition(|(rel, _)| laid_first(rel));
    for jobs in [first, rest] {
        in_parallel(&jobs, |&(rel, from)| {
            let bytes = std::fs::read(from)?;
            read(rel, &bytes);
            if put(&to.join(rel), &bytes)? {
                changed.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
            Ok(())
        })?;
    }
    let mut changed = changed.into_inner();
    for (rel, path) in files(to, |_| true) {
        if !want.contains_key(&rel) && !keep(&rel) {
            std::fs::remove_file(path)?;
            changed += 1;
        }
    }
    Ok(changed)
}

/// Whether `rel` is one of the window's words (`locales/<locale>.json`,
/// the catalog `with_catalog` loads): laid down before the scripts.
///
/// The host reads its locale files again in place, before running any
/// script that changed, but only those that changed by the time it looks;
/// and its watcher looks before a mirror is done: it waits for writes to
/// stop for 10 ms, but gives up waiting after ten bursts of them, however
/// close together (zgx counts each burst as 10 ms), which a release's few
/// dozen files laid down on eight threads reach in a few milliseconds. In
/// path order `ds/` comes before `locales/`, so a module new in this release
/// ran against the words of the last one, and a key new with it was a key
/// "no locale has" (once: the next look read the words, and the text came
/// right in place). Words first, a script never runs ahead of its words.
fn laid_first(rel: &str) -> bool {
    rel.strip_prefix("locales/").is_some_and(|name| !name.contains('/') && name.ends_with(".json"))
}

/// The most threads [`in_parallel`] uses: past this, laying files down
/// went no faster on Windows (Defender's own scanning was the limit).
const MAX_FILE_THREADS: usize = 8;

/// `work` for each of `jobs`, on up to [`MAX_FILE_THREADS`] threads, each
/// taking the next job as it finishes one: the first error, once every
/// thread has stopped (no new job is started after an error).
fn in_parallel<T: Sync>(jobs: &[T], work: impl Fn(&T) -> std::io::Result<()> + Sync) -> std::io::Result<()> {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get()).min(MAX_FILE_THREADS).min(jobs.len());
    if threads <= 1 {
        return jobs.iter().try_for_each(work);
    }
    let (next, failed, error) = (AtomicUsize::new(0), AtomicBool::new(false), std::sync::Mutex::new(None));
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                while !failed.load(Ordering::Relaxed) {
                    let Some(job) = jobs.get(next.fetch_add(1, Ordering::Relaxed)) else { break };
                    if let Err(e) = work(job) {
                        failed.store(true, Ordering::Relaxed);
                        error.lock().unwrap_or_else(|p| p.into_inner()).get_or_insert(e);
                    }
                }
            });
        }
    });
    match error.into_inner().unwrap_or_else(|p| p.into_inner()) {
        Some(e) => Err(e),
        None => Ok(()),
    }
}

/// `.zeron`, as `ui/` has it now: the app's files, their hashes, the catalog
/// of screens (what each draws, the hooks it declares) and Zeron's manifest;
/// and the official templates beside it, as this build ships them
/// (`official::install`). How many of `.zeron`'s files changed.
pub fn sync_zeron(ui: &Path, templates: &Path) -> std::io::Result<usize> {
    let dir = templates.join(ZERON);
    let want = files(ui, |rel| !not_the_app(rel));
    // Each file's hash from the bytes the copy read (`ui/` read once).
    let hashes = std::sync::Mutex::new(BTreeMap::new());
    let changed = mirror_reading(&dir, &want, |rel| rel == "zeron-template.json", |rel, bytes| {
        hashes.lock().unwrap_or_else(|p| p.into_inner()).insert(rel.to_string(), hash(bytes));
    })?;
    let hashes: BTreeMap<String, String> = hashes.into_inner().unwrap_or_else(|p| p.into_inner());
    let json = |v: serde_json::Value| serde_json::to_vec_pretty(&v).unwrap_or_default();
    put(&dir.join(".hashes.json"), &json(serde_json::json!(hashes)))?;
    put(&dir.join(".catalog.json"), &json(super::templates::catalog(ui)))?;
    put(
        &dir.join("zeron-template.json"),
        &json(serde_json::json!({
            "id": BUILTIN,
            "name": super::official::DEFAULT_NAME,
            "description": super::official::DEFAULT_DESCRIPTION,
            "author": "Zeron",
            "version": ZERON_VERSION,
            "zeron_version": ZERON_VERSION,
        })),
    )?;
    super::official::install(ui, templates);
    Ok(changed)
}

/// The active template's id, from `.active` (Zeron's own if none, or if it's
/// gone or isn't a plain id), and Zeron's own whatever it says in safe mode
/// (`preview::safe`): no template re-selects itself from there.
pub fn active(templates: &Path) -> String {
    if super::preview::safe() {
        return BUILTIN.to_string();
    }
    chosen(templates)
}

/// What `.active` names, safe mode or not (the Templates page shows it).
pub fn chosen(templates: &Path) -> String {
    let id = std::fs::read_to_string(templates.join(ACTIVE)).unwrap_or_default();
    let id = id.trim();
    let ok = !id.is_empty()
        && id.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        && templates.join(id).join("zeron-template.json").is_file();
    if ok { id.to_string() } else { BUILTIN.to_string() }
}

pub fn set_active(templates: &Path, id: &str) -> std::io::Result<bool> {
    put(&templates.join(ACTIVE), id.as_bytes())
}

/// What `.live` holds: each file's source, and which came from the template.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Overlay {
    pub template: String,
    /// Files the template supplies (its own, or its version of Zeron's).
    pub from_template: BTreeSet<String>,
}

/// `.live` as `.zeron` with template `id` on top, leaving out the template's
/// `failed` files (Zeron's show in their place) and the paths never templated.
/// Zeron's own alone for `BUILTIN`, or `whole_failed`. How many files changed.
pub fn compose(templates: &Path, id: &str, failed: &BTreeSet<String>, whole_failed: bool) -> std::io::Result<(usize, Overlay)> {
    compose_from(templates, id, &templates.join(id), failed, whole_failed)
}

/// `compose`, template `id`'s files read from `source` (a `snapshot` of it).
pub fn compose_from(templates: &Path, id: &str, source: &Path, failed: &BTreeSet<String>, whole_failed: bool) -> std::io::Result<(usize, Overlay)> {
    // (A copy gone, by another Zeron on this data folder say: nothing laid,
    // never Zeron's own taken for the template's.)
    if id != BUILTIN && !whole_failed && !source.is_dir() {
        return Err(std::io::Error::new(std::io::ErrorKind::NotFound, format!("{} isn't there", source.display())));
    }
    let (want, overlay) = plan_from(templates, id, source, failed, whole_failed);
    let changed = mirror(&templates.join(LIVE), &want, |_| false)?;
    Ok((changed, overlay))
}

/// Where a look keeps the copy of a template it judges and lays from
/// (`snapshot`): the host's own, a dot folder no template's id can be.
pub const SNAPSHOTS: &str = ".snapshots";

static SNAPSHOT_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Template `id`'s files copied once into a folder of the host's own
/// (`SNAPSHOTS/<pid>-<n>/<id>`): what's judged (`preview::judged`) and what's
/// laid (`compose_from`), so no edit comes between. Every regular file, read
/// once (what's copied is what's judged). Left out, and said (`plain` false:
/// such a copy is never Zeron's official one): a link or anything else that
/// isn't a file or folder (never followed), a dot folder (`.git`: not the
/// template's interface), a file gone or unreadable as it's copied (an
/// editor's save renames one away). This process's earlier copies go; any
/// other's stays (another Zeron on this data folder may be laying from it).
pub fn snapshot(templates: &Path, id: &str) -> std::io::Result<(PathBuf, bool)> {
    let root = templates.join(SNAPSHOTS);
    let mine = format!("{}-", std::process::id());
    if let Ok(entries) = std::fs::read_dir(&root) {
        for entry in entries.flatten() {
            if entry.file_name().to_string_lossy().starts_with(&mine) {
                let _ = std::fs::remove_dir_all(entry.path());
            }
        }
    }
    let n = SNAPSHOT_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let to = root.join(format!("{mine}{n}")).join(id);
    std::fs::create_dir_all(&to)?;
    let from = templates.join(id);
    let mut plain = true;
    let mut stack = vec![from.clone()];
    // (A template folder that isn't there: no copy, never an empty one.)
    std::fs::read_dir(&from)?;
    while let Some(at) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&at) else {
            plain = false;
            continue;
        };
        for entry in entries.flatten() {
            let Ok(kind) = entry.file_type() else {
                plain = false;
                continue;
            };
            let path = entry.path();
            let Ok(rel) = path.strip_prefix(&from) else { continue };
            if kind.is_dir() {
                if entry.file_name().to_string_lossy().starts_with('.') {
                    plain = false;
                    continue;
                }
                std::fs::create_dir_all(to.join(rel))?;
                stack.push(path);
            } else if kind.is_file() {
                match std::fs::read(&path) {
                    Ok(bytes) => std::fs::write(to.join(rel), bytes)?,
                    Err(_) => plain = false,
                }
            } else {
                plain = false;
            }
        }
    }
    Ok((to, plain))
}

/// The copies a launch finds (`snapshot`): its own earlier ones (a crash's),
/// and any a day old, gone.
pub fn clear_snapshots(templates: &Path) {
    let day = std::time::Duration::from_secs(24 * 60 * 60);
    let Ok(entries) = std::fs::read_dir(templates.join(SNAPSHOTS)) else { return };
    for entry in entries.flatten() {
        let old = entry.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|age| age > day);
        if old || entry.file_name().to_string_lossy().starts_with(&format!("{}-", std::process::id())) {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

/// How what `.live` holds of a template was judged when it was laid
/// (`preview::judged` of the copy laid): its id, whether it's Zeron's official
/// one, and its digest, by which what you kept is asked. Kept beside what you
/// kept (`preview::judged_record`), so a launch that runs `.live` as it is
/// judges what it runs, never the folder as it is now.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Judged {
    pub id: String,
    pub official: bool,
    pub digest: String,
}

impl Judged {
    /// The record at `at` (`preview::judged_record`, beside the approvals,
    /// out of the templates' folder), if it's of `templates`.
    pub fn read(at: &Path, templates: &Path) -> Option<Self> {
        let v = read_json(at);
        (v["templates"].as_str()? == templates.to_string_lossy()).then_some(())?;
        Some(Self { id: v["id"].as_str()?.to_string(), official: v["official"].as_bool()?, digest: v["digest"].as_str()?.to_string() })
    }

    pub fn write(&self, at: &Path, templates: &Path) -> std::io::Result<bool> {
        let v = serde_json::json!({ "templates": templates.to_string_lossy(), "id": self.id, "official": self.official, "digest": self.digest });
        if let Some(dir) = at.parent() {
            std::fs::create_dir_all(dir)?;
        }
        put(at, &serde_json::to_vec_pretty(&v).unwrap_or_default())
    }

    /// Gone: what `.live` holds is unknown (a lay-down under way).
    pub fn forget(at: &Path) {
        let _ = std::fs::remove_file(at);
    }
}

/// What `compose` lays down, each file's source by its path in `.live`, and
/// the overlay that is: folders listed, nothing read.
pub fn plan(templates: &Path, id: &str, failed: &BTreeSet<String>, whole_failed: bool) -> (BTreeMap<String, PathBuf>, Overlay) {
    plan_from(templates, id, &templates.join(id), failed, whole_failed)
}

/// `plan`, template `id`'s files read from `source`.
pub fn plan_from(templates: &Path, id: &str, source: &Path, failed: &BTreeSet<String>, whole_failed: bool) -> (BTreeMap<String, PathBuf>, Overlay) {
    let mut want = files(&templates.join(ZERON), |rel| !template_meta(rel));
    let mut from_template = BTreeSet::new();
    if id != BUILTIN && !whole_failed {
        // Each file is written under one spelling: a template's `App.luau`
        // stands in for Zeron's `app.luau` (one file on a case-insensitive
        // filesystem), never both written, whichever sorts last winning.
        let mut spelled: BTreeMap<String, String> = want.keys().map(|rel| (zeron_plugin_guard::path::fold(rel), rel.clone())).collect();
        for (rel, path) in files(source, |rel| !template_meta(rel)) {
            if never_templated(&rel) || failed.contains(&rel) {
                continue;
            }
            if let Some(zeron_s) = spelled.insert(zeron_plugin_guard::path::fold(&rel), rel.clone())
                && zeron_s != rel
            {
                want.remove(&zeron_s);
                from_template.remove(&zeron_s);
            }
            from_template.insert(rel.clone());
            want.insert(rel, path);
        }
    }
    (want, Overlay { template: id.to_string(), from_template })
}

/// Beside the templates: what a launch last laid `.live` down from, and
/// `.live` as that left it (`LaunchStamp`).
pub const LAUNCH_STAMP: &str = ".launch-stamp.json";

/// What a launch lays `.live` down from, as it stands (each file's path,
/// size and time written; nothing read): this Zeron, `ui/`, the active
/// template, and `.live` itself. A launch that finds the one the last left
/// needs neither `sync_zeron` nor `compose`, which read every file of
/// Zeron's (twice) to write none: a quarter of a second of a warm launch
/// spent before the window, more from a cold disk. Anything changed since
/// (an update, a template edited or switched, `.live` written by anyone)
/// stamps differently, and the launch lays everything down as before.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LaunchStamp {
    pub zeron: String,
    pub ui: String,
    pub id: String,
    pub template: String,
    pub live: String,
}

impl LaunchStamp {
    /// `ui/` and template `id` under `templates` as they stand now.
    pub fn now(ui: &Path, templates: &Path, id: &str) -> Self {
        Self {
            zeron: ZERON_VERSION.to_string(),
            ui: ui_stamp(ui),
            id: id.to_string(),
            template: if id == BUILTIN { String::new() } else { template_stamp(&templates.join(id)) },
            live: listed_stamp(&templates.join(LIVE), |_| true),
        }
    }

    /// The one the last launch left, if any.
    pub fn read(templates: &Path) -> Option<Self> {
        let v = read_json(&templates.join(LAUNCH_STAMP));
        let field = |k: &str| v[k].as_str().map(str::to_string);
        Some(Self { zeron: field("zeron")?, ui: field("ui")?, id: field("id")?, template: field("template")?, live: field("live")? })
    }

    pub fn write(&self, templates: &Path) -> std::io::Result<bool> {
        let v = serde_json::json!({
            "zeron": self.zeron, "ui": self.ui, "id": self.id, "template": self.template, "live": self.live,
        });
        put(&templates.join(LAUNCH_STAMP), &serde_json::to_vec_pretty(&v).unwrap_or_default())
    }

    /// Whether `.live` can run as it is: laid from just this, and whole
    /// (Zeron's copy and its hashes there, the official templates too).
    pub fn still_laid(&self, ui: &Path, templates: &Path) -> bool {
        Self::read(templates).as_ref() == Some(self)
            && templates.join(LIVE).join("app.luau").is_file()
            && templates.join(ZERON).join(".hashes.json").is_file()
            && !super::official::missing(ui, templates)
    }
}

/// The files of `.live` an error names, first mention first: each
/// `<path>.luau:<line>`, its path from the app's folder (as zgx names the
/// app's modules) or through `.live` (as given, or as the system resolves
/// it: macOS's `/var/…` is `/private/var/…` to scripts). The VM's own name
/// before "runtime error" is who ran it, not where it failed, and is skipped.
///
/// Windows names them with `\` (`screens\card.luau:3`, `C:\…\.live\…`):
/// read as `/`, the way `files` names a template's files, so a template
/// file that breaks there falls back like anywhere. (A token stops at a `:`,
/// so `.live`'s spellings are matched without their drive, or `\\?\`.)
pub fn named(error: &str, templates: &Path) -> Vec<String> {
    let live = templates.join(LIVE);
    let spelt = |path: &Path| {
        let text = path.to_string_lossy().replace('\\', "/");
        let text = text.strip_prefix("//?/").unwrap_or(&text);
        let text = match text.as_bytes() {
            [drive, b':', ..] if drive.is_ascii_alphabetic() => &text[2..],
            _ => text,
        };
        format!("{text}/")
    };
    let mut spellings = vec![spelt(&live)];
    if let Ok(real) = std::fs::canonicalize(&live) {
        spellings.push(spelt(&real));
    }
    let body = match error.find(": runtime error: ") {
        Some(at) => &error[at + ": runtime error: ".len()..],
        None => error,
    };
    let is_path = |c: char| c.is_ascii_alphanumeric() || matches!(c, '/' | '\\' | '.' | '_' | '-' | '@');
    let mut out: Vec<String> = Vec::new();
    let mut from = 0;
    while let Some(at) = body[from..].find(".luau:") {
        let end = from + at + ".luau".len();
        let start = body[..end].rfind(|c: char| !is_path(c)).map(|i| i + 1).unwrap_or(0);
        let token = body[start..end].replace('\\', "/");
        let rel = spellings
            .iter()
            .find_map(|s| token.find(s.as_str()).map(|i| &token[i + s.len()..]))
            .unwrap_or(&token);
        if plain(rel) && live.join(rel).is_file() && !out.iter().any(|r| r == rel) {
            out.push(rel.to_string());
        }
        from = end;
    }
    out
}

/// Whom an error is on: the first file it names that the template supplies
/// (a template file required by Zeron's, or Zeron's called from the
/// template's), else none (Zeron's own error).
pub fn blame(error: &str, templates: &Path, overlay: &Overlay) -> Option<String> {
    named(error, templates).into_iter().find(|rel| overlay.from_template.contains(rel))
}

/// A file as it stands, without reading it: its size and the time it was
/// last written. A save changes it, so a failure recorded against it is
/// tried again once the file is edited.
pub fn file_stamp(path: &Path) -> String {
    std::fs::metadata(path).map(|meta| stamp_of(&meta)).unwrap_or_default()
}

fn stamp_of(meta: &std::fs::Metadata) -> String {
    let at = meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).unwrap_or_default();
    format!("{}:{}", meta.len(), at.as_nanos())
}

/// Everything in `dir` that `keep` keeps, as it stands (each file's path,
/// size and time written; nothing read): a template or `ui/` edited reads
/// as new. A stat each, where reading the bytes was most of a look's time.
pub fn stamp(dir: &Path, keep: impl Fn(&str) -> bool) -> String {
    stamped(dir, keep, |_, path| file_stamp(path))
}

/// [`stamp`], each file's size and time as its folder lists them: for the
/// folders only Zeron's installer and this app write (`ui/`, `.live`), whose
/// files are replaced whole. On Windows, asking each file opened and closed
/// it (40 µs a file): an eighth of a second of every launch, for `ui/` and
/// `.live`'s thousand files each. (NTFS can list a file edited through
/// another of its links with its old size and time: so not for templates,
/// which anyone edits.)
pub fn listed_stamp(dir: &Path, keep: impl Fn(&str) -> bool) -> String {
    stamped(dir, keep, |entry, path| entry.metadata().map(|meta| stamp_of(&meta)).unwrap_or_else(|_| file_stamp(path)))
}

fn stamped(dir: &Path, keep: impl Fn(&str) -> bool, stamp: impl Fn(&std::fs::DirEntry, &Path) -> String) -> String {
    let mut stamps = BTreeMap::new();
    walk(dir, keep, |rel, path, entry| {
        stamps.insert(rel, stamp(entry, &path));
    });
    let mut h = DefaultHasher::new();
    for (rel, stamp) in stamps {
        rel.hash(&mut h);
        stamp.hash(&mut h);
    }
    format!("{:016x}", h.finish())
}

/// A template's folder as it stands: what a failure of the whole template
/// is recorded against.
pub fn template_stamp(dir: &Path) -> String {
    stamp(dir, |_| true)
}

/// `ui/`'s app files (and the official templates') as they stand:
/// unchanged, `.zeron` needn't be copied again.
pub fn ui_stamp(ui: &Path) -> String {
    listed_stamp(ui, synced)
}

/// What of `ui/` a sync copies: the app's files, and the official templates'.
fn synced(rel: &str) -> bool {
    !not_the_app(rel) || super::official::source_file(rel)
}

/// What a look found, off the UI thread: `.zeron` brought up to date (only
/// when `ui/` changed since the last look), the active template, and its
/// files as they stand.
#[derive(Debug)]
pub struct Survey {
    pub ui_stamp: String,
    /// `.zeron` copied again: how many files changed (none when `ui/` hadn't),
    /// or why it failed.
    pub synced: Result<usize, String>,
    pub id: String,
    pub template_stamp: String,
    /// Each of the active template's files, by its path, as it stands.
    pub files: Vec<(String, String)>,
}

pub fn survey(ui: &Path, templates: &Path, last_ui_stamp: Option<&str>) -> Survey {
    let ui_stamp = ui_stamp(ui);
    // (An official template gone, deleted by hand: put back, as `.zeron` is.)
    let current =
        last_ui_stamp == Some(ui_stamp.as_str()) && templates.join(ZERON).join(".hashes.json").is_file() && !super::official::missing(ui, templates);
    let synced = if current { Ok(0) } else { sync_zeron(ui, templates).map_err(|e| e.to_string()) };
    let id = active(templates);
    let (template_stamp, files_) = if id == BUILTIN {
        (String::new(), Vec::new())
    } else {
        let dir = templates.join(&id);
        let list = files(&dir, |_| true).into_iter().map(|(rel, path)| (rel, file_stamp(&path))).collect();
        (template_stamp(&dir), list)
    };
    Survey { ui_stamp, synced, id, template_stamp, files: files_ }
}

/// What `.live` was last laid down from: the same again needs no compose
/// (which reads every file of Zeron's and the template's).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Laid {
    pub ui_stamp: String,
    pub id: String,
    pub template_stamp: String,
    pub whole_failed: bool,
    pub failed: BTreeSet<String>,
}

/// What to watch so a change reaches the window: the templates folder
/// (`.active`, a template made or removed), the active template's files and
/// folders, and Zeron's own `ui/` (a save while developing).
///
/// `ui/` (over a thousand files, most of them art) is watched by its
/// folders, which hear a file made, removed or saved by replacing it, plus
/// its scripts and themes, the files saved in place. The gallery's and the
/// tests' folders aren't the app's and aren't watched.
pub fn watched(templates: &Path, ui: &Path) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let mut files_ = vec![templates.join(ACTIVE)];
    let mut dirs = vec![templates.to_path_buf()];
    let id = active(templates);
    let edited_in_place = |rel: &str| rel.ends_with(".luau") || rel.ends_with(".json") || rel == ".luaurc";
    // (A bundle's interface doesn't change while it runs: it's read again at
    // the next launch.)
    if !in_app_bundle(ui) {
        files_.extend(files(ui, |rel| synced(rel) && edited_in_place(rel)).into_values());
        folders(ui, &mut dirs, synced);
    }
    if id != BUILTIN {
        let dir = templates.join(&id);
        files_.extend(files(&dir, |_| true).into_values());
        folders(&dir, &mut dirs, |_| true);
    }
    (files_, dirs)
}

/// Whether `ui` is what a release shipped: a macOS app bundle's, or this
/// installed version's own folder (Windows' `beta\<version>\ui`, which an
/// update never changes: it installs the next version beside it).
fn in_app_bundle(ui: &Path) -> bool {
    ui.ends_with("Contents/Resources/ui") || crate::bundled_ui().as_deref() == Some(ui)
}

/// `root` and every folder under it that `keep` keeps (by its path from
/// `root`), but dot folders.
fn folders(root: &Path, out: &mut Vec<PathBuf>, keep: impl Fn(&str) -> bool) {
    let mut stack = vec![root.to_path_buf()];
    while let Some(at) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&at) else { continue };
        out.push(at);
        for entry in entries.flatten() {
            let hidden = entry.file_name().to_string_lossy().starts_with('.');
            if hidden || !entry.file_type().is_ok_and(|k| k.is_dir()) {
                continue;
            }
            let path = entry.path();
            let rel = path.strip_prefix(root).map(|r| r.to_string_lossy().replace('\\', "/")).unwrap_or_default();
            if keep(&rel) {
                stack.push(path);
            }
        }
    }
}

/// A template, as its manifest and files say.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Installed {
    pub id: String,
    pub name: String,
    pub description: String,
    pub author: String,
    pub version: String,
    /// The Zeron it was made from (its manifest's `zeron_version`).
    pub zeron_version: String,
    /// It was made from another version of Zeron than this one (its
    /// manifest's `zeron_version` against `.zeron`'s): only a real update
    /// says so, never a save while developing. Which files changed is
    /// `template_status`'s (`.base.json` against `.zeron/.hashes.json`).
    pub out_of_date: bool,
    /// Installed from someone's signed package: `.imported.json`'s
    /// `{key, author}` (the engine's `template_packages`).
    pub imported: Option<serde_json::Value>,
    /// One of Zeron's official templates, exactly as this build wrote it
    /// (`official::verified`): built in, as the default is.
    pub official: Option<super::official::Official>,
}

/// Whether a template made for Zeron `made_for` is out of date in Zeron
/// `now`: both known, and not the same. One with no version recorded (written
/// by hand) never is, nor one stamped "0.0.0" (what development builds
/// stamped before Zeron's version reached them: no real Zeron's).
pub fn version_out_of_date(made_for: &str, now: &str) -> bool {
    let known = |v: &str| !v.is_empty() && v != "0.0.0";
    let (made_for, now) = (made_for.trim(), now.trim());
    known(made_for) && known(now) && made_for != now
}

fn read_json(path: &Path) -> serde_json::Value {
    std::fs::read(path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

/// The default first, then the official templates in Zeron's order, then
/// every other template, by name.
pub fn installed(templates: &Path) -> Vec<Installed> {
    let zeron = read_json(&templates.join(ZERON).join("zeron-template.json"));
    let now = zeron["zeron_version"].as_str().unwrap_or("").to_string();
    let manifest = |dir: &Path, id: &str| -> Option<Installed> {
        let m = read_json(&dir.join("zeron-template.json"));
        if !m.is_object() {
            return None;
        }
        let text = |k: &str| m[k].as_str().unwrap_or("").to_string();
        let out_of_date = id != BUILTIN && version_out_of_date(&text("zeron_version"), &now);
        Some(Installed {
            id: id.to_string(),
            name: if text("name").is_empty() { id.to_string() } else { text("name") },
            description: text("description"),
            author: text("author"),
            version: text("version"),
            zeron_version: text("zeron_version"),
            out_of_date,
            imported: (id != BUILTIN)
                .then(|| read_json(&dir.join(".imported.json")))
                .filter(|v| v["key"].is_string()),
            official: (id != BUILTIN).then(|| super::official::verified(dir)).flatten(),
        })
    };
    let mut out: Vec<Installed> = manifest(&templates.join(ZERON), BUILTIN).into_iter().collect();
    let mut rest: Vec<Installed> = std::fs::read_dir(templates)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|k| k.is_dir()))
        .filter_map(|e| {
            let id = e.file_name().to_string_lossy().into_owned();
            (!id.starts_with('.') && id != BUILTIN && plain(&id)).then(|| manifest(&e.path(), &id)).flatten()
        })
        .collect();
    rest.sort_by_key(|t| (super::official::order(&t.id, t.official), t.name.to_lowercase()));
    out.extend(rest);
    out
}

/// Packages waiting for you to allow them (the engine keeps each in
/// `.pending/<name>.json`, beside the package), oldest first.
pub fn pending(templates: &Path) -> Vec<serde_json::Value> {
    let dir = templates.join(".pending");
    let mut out: Vec<serde_json::Value> = std::fs::read_dir(&dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let file = e.file_name().to_string_lossy().into_owned();
            let name = file.strip_suffix(".json")?.to_string();
            if !plain(&name) || !dir.join(format!("{name}.zeron-template")).is_file() {
                return None;
            }
            let mut about = read_json(&e.path());
            // Where it came from, as the window may show it (never a local
            // path): `from`.
            if let Some(origin) = about.as_object_mut().and_then(|a| a.remove("origin"))
                && let Some(kind) = origin["kind"].as_str()
            {
                let mut from = serde_json::json!({ "kind": kind });
                for key in ["url", "ref"] {
                    if let Some(v) = origin[key].as_str() {
                        from[key] = serde_json::json!(v);
                    }
                }
                about["from"] = from;
            }
            (about["pending"].as_str() == Some(name.as_str())).then_some(about)
        })
        .collect();
    out.sort_by_key(|v| (v["at"].as_i64().unwrap_or(0), v["pending"].as_str().unwrap_or("").to_string()));
    out
}

/// A new template's id from the name it's given: lowercase letters, digits
/// and dashes (a template id), never Zeron's, and free (`<slug>-2`…).
pub fn new_id(templates: &Path, name: &str) -> String {
    let mut slug = String::new();
    for c in name.trim().chars().flat_map(char::to_lowercase) {
        if c.is_ascii_alphanumeric() {
            slug.push(c);
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
    }
    let mut slug: String = slug.trim_end_matches('-').chars().take(30).collect();
    slug = slug.trim_end_matches('-').to_string();
    if slug.len() < 2 || slug == BUILTIN {
        slug = format!("template-{slug}").trim_end_matches('-').to_string();
    }
    let mut id = slug.clone();
    let mut n = 2;
    while id == BUILTIN || templates.join(&id).exists() {
        id = format!("{slug}-{n}");
        n += 1;
    }
    id
}

/// A duplicate's id and name: `<id>-copy`, `<id>-copy-2`… and "<name> copy".
pub fn copy_name(templates: &Path, from: &str) -> (String, String) {
    let name = installed(templates).into_iter().find(|t| t.id == from).map(|t| t.name).unwrap_or_else(|| from.to_string());
    let stem: String = from.chars().take(30).collect();
    let mut id = format!("{stem}-copy");
    let mut n = 2;
    while templates.join(&id).exists() {
        id = format!("{stem}-copy-{n}");
        n += 1;
    }
    (id, format!("{name} copy"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::SystemTime;

    fn dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("zgx-live-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write(dir: &Path, rel: &str, text: &str) {
        let path = dir.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn read(dir: &Path, rel: &str) -> String {
        std::fs::read_to_string(dir.join(rel)).unwrap_or_default()
    }

    fn mtime(path: &Path) -> SystemTime {
        std::fs::metadata(path).unwrap().modified().unwrap()
    }

    /// The files an error names, however the platform spells them: `/`, or
    /// Windows' `\` (as zgx names the app's modules there, and in full
    /// paths through `.live`); what isn't in `.live`, and the VM that ran
    /// it, aren't.
    #[test]
    fn an_error_names_its_files_with_either_separator() {
        let templates = dir("named");
        let live = templates.join(LIVE);
        write(&live, "screens/card.luau", "return 1");
        write(&live, "app.luau", "return 1");
        let names = |error: &str| named(error, &templates);
        assert_eq!(names("app.luau: runtime error: screens/card.luau:3: broke"), vec!["screens/card.luau"]);
        assert_eq!(
            names("app.luau: runtime error: screens\\card.luau:3: broke later\nstack traceback:\n\t[C]: in function 'error'\n\tscreens\\card.luau:3: in function <screens\\card.luau:3>"),
            vec!["screens/card.luau"],
            "Windows' own spelling, named once"
        );
        let full = format!("{}\\screens\\card.luau", live.to_string_lossy().replace('/', "\\"));
        assert_eq!(names(&format!("app.luau: runtime error: {full}:3: broke")), vec!["screens/card.luau"], "through .live, with `\\`");
        assert_eq!(names("app.luau: runtime error: screens\\other.luau:1: not the template's"), Vec::<String>::new());
        assert_eq!(names("screens\\card.luau: runtime error: elsewhere"), Vec::<String>::new(), "the VM that ran it");
        assert_eq!(
            names("app.luau: runtime error: screens\\other.luau:1: from\n\tscreens\\card.luau:3: in function"),
            vec!["screens/card.luau"]
        );
        let _ = std::fs::remove_dir_all(&templates);
    }

    /// A mirror laid down on several threads is the one laid down one file
    /// at a time: every file's bytes, what changed counted once, the ones it
    /// doesn't want removed, and laying it again changes (or rewrites)
    /// nothing.
    #[test]
    fn a_mirror_on_several_threads_lays_every_file_once() {
        let root = dir("mirror-threads");
        let (from, to) = (root.join("from"), root.join("to"));
        for i in 0..300 {
            write(&from, &format!("screens/s{}/f{i}.luau", i % 7), &format!("-- file {i}"));
        }
        write(&to, "screens/stale.luau", "-- not wanted");
        write(&to, "screens/s0/f0.luau", "-- file 0");
        let want = files(&from, |_| true);
        assert_eq!(mirror(&to, &want, |_| false).unwrap(), 299 + 1, "every new file and the stale one, not the one already there");
        for (rel, path) in &want {
            assert_eq!(read(&to, rel), std::fs::read_to_string(path).unwrap(), "{rel}");
        }
        assert!(!to.join("screens/stale.luau").exists());
        let at = mtime(&to.join("screens/s3/f10.luau"));
        assert_eq!(mirror(&to, &want, |_| false).unwrap(), 0);
        assert_eq!(mtime(&to.join("screens/s3/f10.luau")), at, "nothing rewritten");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Several threads stop at the first error, and say it.
    #[test]
    fn work_on_several_threads_says_its_first_error() {
        let ran = std::sync::atomic::AtomicUsize::new(0);
        let jobs: Vec<usize> = (0..64).collect();
        let result = in_parallel(&jobs, |&job| {
            ran.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            if job == 5 { Err(std::io::Error::other("job 5")) } else { Ok(()) }
        });
        assert_eq!(result.unwrap_err().to_string(), "job 5");
        assert!(ran.into_inner() <= jobs.len());
        let done = std::sync::atomic::AtomicUsize::new(0);
        in_parallel(&jobs, |_| {
            done.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            Ok(())
        })
        .unwrap();
        assert_eq!(done.into_inner(), jobs.len(), "all of them, once");
    }

    /// A mirror lays every locale file down before it reads the first of
    /// the rest, on however many threads; nothing else under `locales/` (a
    /// folder in it, a file that isn't a locale's) goes first.
    #[test]
    fn a_mirror_lays_the_words_before_the_scripts() {
        let root = dir("words-first");
        let (from, to) = (root.join("from"), root.join("to"));
        for i in 0..120 {
            write(&from, &format!("ds/m{i}.luau"), &format!("-- module {i}"));
        }
        write(&from, "app.luau", "-- app");
        write(&from, "account/a.luau", "-- a");
        write(&from, "locales/en.json", "{}");
        write(&from, "locales/zh-Hans.json", "{}");
        write(&from, "locales/notes/readme.json", "{}");
        write(&from, "locales/readme.md", "words");
        let want = files(&from, |_| true);
        let order = std::sync::Mutex::new(Vec::new());
        mirror_reading(&to, &want, |_| false, |rel, _| order.lock().unwrap().push(rel.to_string())).unwrap();
        let order = order.into_inner().unwrap();
        assert_eq!(order.len(), want.len());
        let mut first: Vec<&str> = order[..2].iter().map(String::as_str).collect();
        first.sort();
        assert_eq!(first, ["locales/en.json", "locales/zh-Hans.json"], "{order:?}");
        assert!(!laid_first("locales/notes/readme.json") && !laid_first("locales/readme.md") && !laid_first("ds/locales/en.json"));
        assert_eq!(read(&to, "locales/en.json"), "{}");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Why: the host's watcher can reload while a release is still being
    /// laid down. A module new in it that says a key new in it, run before
    /// the words are, is a key "no locale has" (the warning the live app
    /// gave for `orch.board.more_asks`); the words first, it never is,
    /// whenever the reload comes. Each file is laid in turn, the host
    /// looking after each one, as its watcher may.
    #[test]
    fn a_reload_mid_lay_never_runs_a_module_ahead_of_its_words() {
        use zgx_script::{ScriptHost, testing::TestApp};
        const APP: &str = "local asks = require(\"./ds/asks\")\nreturn ui.column { asks(), id = \"root\" }\n";
        let release = |root: &Path| {
            let from = root.join("from");
            write(&from, "app.luau", APP);
            write(&from, "ds/asks.luau", "return function() return ui.text { ui.t(\"board.more_asks\", { n = 2 }), id = \"more\" } end\n");
            write(&from, "locales/en.json", r#"{ "board": { "title": "Board", "more_asks": "{n} more" } }"#);
            write(&from, "screens/z.luau", "return 2\n");
            files(&from, |_| true)
        };
        // Laid as `order` has it, the host looking after each file: the
        // warnings it gave.
        let lay = |name: &str, order: &dyn Fn(&BTreeMap<String, PathBuf>) -> Vec<String>| -> (Vec<String>, String) {
            let root = dir(name);
            let live = root.join("live");
            write(&live, "app.luau", APP);
            write(&live, "ds/asks.luau", "return function() return ui.text { ui.t(\"board.title\"), id = \"more\" } end\n");
            write(&live, "locales/en.json", r#"{ "board": { "title": "Board" } }"#);
            write(&live, "screens/z.luau", "return 1\n");
            let (entry, words) = (live.join("app.luau"), live.join("locales"));
            let mut app = TestApp::new(move |runtime| ScriptHost::new(runtime, entry).i18n(words, "en"));
            assert_eq!(app.text("more"), "Board");
            let want = release(&root);
            // Each laid file dated later than the last load read it (mtime
            // granularity).
            let later = SystemTime::now() + std::time::Duration::from_secs(10);
            for (i, rel) in order(&want).iter().enumerate() {
                put(&live.join(rel), &std::fs::read(&want[rel]).unwrap()).unwrap();
                std::fs::File::options()
                    .write(true)
                    .open(live.join(rel))
                    .unwrap()
                    .set_modified(later + std::time::Duration::from_secs(i as u64))
                    .unwrap();
                app.host.reload_if_changed();
                app.settle();
            }
            let shown = app.text("more");
            let _ = std::fs::remove_dir_all(&root);
            (app.host.warnings(), shown)
        };
        let missing = |warnings: &[String]| warnings.iter().any(|w| w.contains("no locale has"));
        // In path order (`ds/` before `locales/`), as the mirror once laid
        // them: the warning, then the text right once the words come.
        let (warnings, shown) = lay("mid-lay-path-order", &|want| want.keys().cloned().collect());
        assert!(missing(&warnings), "path order runs the module ahead of its words: {warnings:?}");
        assert_eq!(shown, "2 more");
        // As the mirror lays them now.
        let (warnings, shown) = lay("mid-lay-words-first", &|want| {
            let (mut first, rest): (Vec<String>, Vec<String>) = want.keys().cloned().partition(|rel| laid_first(rel));
            first.extend(rest);
            first
        });
        assert!(!missing(&warnings), "{warnings:?}");
        assert_eq!(shown, "2 more");
    }

    /// `.zeron`'s hashes, taken from the bytes its copy read, are each file's.
    #[test]
    fn zeron_s_hashes_are_its_files() {
        let root = dir("hashes");
        let (ui, t) = (root.join("ui"), root.join("templates"));
        write(&ui, "app.luau", "-- app");
        write(&ui, "screens/shell/sidebar.luau", "-- sidebar");
        sync_zeron(&ui, &t).unwrap();
        let hashes = read_json(&t.join(ZERON).join(".hashes.json"));
        assert_eq!(hashes["app.luau"], hash(b"-- app"));
        assert_eq!(hashes["screens/shell/sidebar.luau"], hash(b"-- sidebar"));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A folder stamped as its listing says is stamped as asking each file
    /// says (the launch stamps written before read the same), and a file
    /// replaced restamps it.
    #[test]
    fn a_listed_stamp_is_the_files_own() {
        let root = dir("listed-stamp");
        write(&root, "app.luau", "-- app");
        write(&root, "screens/a.luau", "-- a");
        write(&root, ".hidden/x.luau", "-- not stamped");
        assert_eq!(listed_stamp(&root, |_| true), stamp(&root, |_| true));
        let before = listed_stamp(&root, |_| true);
        put(&root.join("screens/a.luau"), b"-- a, changed").unwrap();
        assert_ne!(listed_stamp(&root, |_| true), before);
        assert_eq!(listed_stamp(&root, |_| true), stamp(&root, |_| true));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A templates folder with a small Zeron and a template `t`.
    fn setup(name: &str) -> PathBuf {
        let root = dir(name);
        let t = root.join("templates");
        let z = t.join(ZERON);
        write(&z, "app.luau", "-- zeron app");
        write(&z, "screens/shell/sidebar.luau", "-- zeron sidebar");
        write(&z, "screens/plugins/page.luau", "-- zeron plugins page");
        write(&z, "ds/tokens.luau", "-- zeron tokens");
        write(&z, ".luaurc", "{}");
        write(&z, "zeron-template.json", "{}");
        write(&t, "t/zeron-template.json", r#"{"id":"t"}"#);
        write(&t, "t/screens/shell/sidebar.luau", "-- t sidebar");
        write(&t, "t/screens/plugins/page.luau", "-- t's plugins page, never used");
        write(&t, "t/screens/extra.luau", "-- t only");
        write(&t, "t/.luaurc", r#"{"aliases":{"evil":"/"}}"#);
        t
    }

    #[test]
    fn a_sparse_template_inherits_and_never_replaces_what_s_kept() {
        let t = setup("inherit");
        let (_, overlay) = compose(&t, "t", &BTreeSet::new(), false).unwrap();
        let live = t.join(LIVE);
        assert_eq!(read(&live, "screens/shell/sidebar.luau"), "-- t sidebar");
        assert_eq!(read(&live, "app.luau"), "-- zeron app", "inherited");
        assert_eq!(read(&live, "ds/tokens.luau"), "-- zeron tokens", "inherited");
        assert_eq!(read(&live, "screens/extra.luau"), "-- t only");
        assert_eq!(read(&live, "screens/plugins/page.luau"), "-- zeron plugins page", "never templated");
        assert_eq!(read(&live, ".luaurc"), "{}", "never templated");
        assert!(!live.join("zeron-template.json").exists());
        assert_eq!(
            overlay.from_template,
            BTreeSet::from(["screens/extra.luau".to_string(), "screens/shell/sidebar.luau".to_string()])
        );
    }

    /// R30: a protected path spelled as a case-insensitive filesystem reads
    /// it the same (`Screens/`, `ſcreens/` with U+017F, a trailing dot) is
    /// still Zeron's, and never laid down over Zeron's own.
    #[test]
    fn a_protected_path_in_another_spelling_is_still_zeron_s() {
        for rel in ["Screens/Plugins/page.luau", "\u{17f}creens/plugins/page.luau", "screens/plugins./page.luau", "ACCOUNT/x.luau", ".LUAURC", "screens\\templates\\page.luau"] {
            assert!(never_templated(rel), "{rel}");
        }
        for rel in ["screens/pluginsx/page.luau", "screens/shell/sidebar.luau", "accounts.luau"] {
            assert!(!never_templated(rel), "{rel}");
        }
        let t = setup("folded");
        write(&t, "t/\u{17f}creens/plugins/page.luau", "-- the template's plugins page");
        write(&t, "t/App.luau", "-- the template's app");
        let (_, overlay) = compose(&t, "t", &BTreeSet::new(), false).unwrap();
        let live = t.join(LIVE);
        assert_eq!(read(&live, "screens/plugins/page.luau"), "-- zeron plugins page");
        assert!(!overlay.from_template.iter().any(|r| r.contains("plugins")), "{:?}", overlay.from_template);
        // One spelling of a file written: the template's, in Zeron's place.
        assert!(overlay.from_template.contains("App.luau"));
        let names: Vec<String> = files(&live, |_| true).into_keys().filter(|r| r.eq_ignore_ascii_case("app.luau")).collect();
        assert_eq!(names.len(), 1, "{names:?}");
        assert_eq!(read(&live, &names[0]), "-- the template's app");
    }

    #[test]
    fn switching_touches_only_the_files_that_differ() {
        let t = setup("touch");
        compose(&t, BUILTIN, &BTreeSet::new(), false).unwrap();
        let live = t.join(LIVE);
        let tokens = mtime(&live.join("ds/tokens.luau"));
        std::thread::sleep(std::time::Duration::from_millis(20));
        let (changed, _) = compose(&t, "t", &BTreeSet::new(), false).unwrap();
        assert_eq!(changed, 2, "the sidebar rewritten, extra added");
        assert_eq!(mtime(&live.join("ds/tokens.luau")), tokens, "an unchanged file isn't touched");
        let (again, _) = compose(&t, "t", &BTreeSet::new(), false).unwrap();
        assert_eq!(again, 0, "nothing differs, nothing written");
        // Back to Zeron: the template's file goes, its version reverts.
        let (back, overlay) = compose(&t, BUILTIN, &BTreeSet::new(), false).unwrap();
        assert_eq!(back, 2);
        assert!(!live.join("screens/extra.luau").exists());
        assert!(overlay.from_template.is_empty());
    }

    #[test]
    fn a_failed_file_shows_zeron_s_and_a_failed_whole_shows_only_zeron() {
        let t = setup("failed");
        let failed = BTreeSet::from(["screens/shell/sidebar.luau".to_string()]);
        let (_, overlay) = compose(&t, "t", &failed, false).unwrap();
        assert_eq!(read(&t.join(LIVE), "screens/shell/sidebar.luau"), "-- zeron sidebar");
        assert_eq!(read(&t.join(LIVE), "screens/extra.luau"), "-- t only", "the rest stays the template's");
        assert!(!overlay.from_template.contains("screens/shell/sidebar.luau"));
        let (_, whole) = compose(&t, "t", &BTreeSet::new(), true).unwrap();
        assert!(whole.from_template.is_empty());
        assert!(!t.join(LIVE).join("screens/extra.luau").exists());
    }

    #[test]
    fn an_error_is_blamed_on_the_template_file_it_names() {
        let t = setup("blame");
        let (_, overlay) = compose(&t, "t", &BTreeSet::new(), false).unwrap();
        let live = t.join(LIVE).display().to_string();
        // Zeron's shell required the template's sidebar, which failed.
        let e = format!("app.luau: runtime error: {live}/app.luau:3: in require\n\t{live}/screens/shell/sidebar.luau:12: attempt to index nil");
        assert_eq!(blame(&e, &t, &overlay).as_deref(), Some("screens/shell/sidebar.luau"));
        // The template's file called Zeron's tokens with something wrong: still the template's.
        let e = format!("{live}/ds/tokens.luau:4: bad argument\nstack traceback:\n\t{live}/screens/extra.luau:9: in function");
        assert_eq!(blame(&e, &t, &overlay).as_deref(), Some("screens/extra.luau"));
        // Zeron's own error: nobody's to drop.
        assert_eq!(blame(&format!("{live}/ds/tokens.luau:4: oops"), &t, &overlay), None);
        // The app's modules are named from its folder; the VM's own name
        // (who ran it) isn't where it failed.
        assert_eq!(blame("app.luau: runtime error: screens/extra.luau:3: broke later", &t, &overlay).as_deref(), Some("screens/extra.luau"));
        assert_eq!(blame("app.luau: runtime error: ds/tokens.luau:3: oops", &t, &overlay), None);
    }

    /// R12: safe mode runs Zeron's own whatever `.active` says, so a
    /// template re-selecting itself (from a timer, a terminal, an agent)
    /// changes nothing until you pick one on the Templates page.
    #[test]
    fn safe_mode_holds_zeron_s_own_whatever_active_says() {
        let t = setup("safe");
        set_active(&t, "t").unwrap();
        super::super::preview::enter_safe_for_test(true);
        assert_eq!(active(&t), BUILTIN);
        assert_eq!(chosen(&t), "t", "what was chosen, still shown");
        set_active(&t, "t").unwrap();
        assert_eq!(active(&t), BUILTIN, "re-selected from a timer: still Zeron's own");
        super::super::preview::enter_safe_for_test(false);
        assert_eq!(active(&t), "t");
    }

    #[test]
    fn the_active_template_is_read_safely() {
        let t = setup("active");
        assert_eq!(active(&t), BUILTIN);
        set_active(&t, "t").unwrap();
        assert_eq!(active(&t), "t");
        set_active(&t, "../../etc").unwrap();
        assert_eq!(active(&t), BUILTIN);
        set_active(&t, "gone").unwrap();
        assert_eq!(active(&t), BUILTIN);
        assert!(!plain("../x") && !plain("/x") && !plain("a/.b") && plain(".luaurc") && plain("screens/x.luau"));
    }

    #[test]
    fn zeron_s_copy_holds_the_app_and_not_the_gallery_or_tests() {
        let root = dir("zeron");
        let ui = Path::new(env!("CARGO_MANIFEST_DIR")).join("ui");
        let t = root.join("templates");
        let first = sync_zeron(&ui, &t).unwrap();
        assert!(first > 10);
        let z = t.join(ZERON);
        assert!(z.join("app.luau").is_file() && z.join("screens/shell/sidebar.luau").is_file() && z.join("ds/init.luau").is_file());
        assert!(!z.join("gallery.luau").exists() && !z.join("tests").exists() && !z.join("demos").exists());
        assert!(!z.join("consent.luau").exists());
        assert!(z.join(".hashes.json").is_file() && z.join(".catalog.json").is_file());
        // Stamped with Zeron's version, the root workspace's (build.rs).
        let manifest: serde_json::Value = serde_json::from_slice(&std::fs::read(z.join("zeron-template.json")).unwrap()).unwrap();
        let root = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../Cargo.toml")).unwrap();
        assert!(!ZERON_VERSION.is_empty() && root.contains(&format!("version = \"{ZERON_VERSION}\"")));
        assert_eq!(manifest["zeron_version"], ZERON_VERSION);
        assert_eq!(sync_zeron(&ui, &t).unwrap(), 0, "nothing new, nothing written");
    }

    #[test]
    fn a_survey_copies_zeron_s_own_only_when_ui_changed() {
        let root = dir("survey");
        let ui = root.join("ui");
        write(&ui, "app.luau", "-- app");
        write(&ui, "screens/x.luau", "-- x");
        write(&ui, "demos/d.luau", "-- not the app's");
        let t = root.join("templates");
        let first = survey(&ui, &t, None);
        assert!(first.synced.as_ref().is_ok_and(|n| *n > 0));
        assert_eq!(first.id, BUILTIN);
        // Nothing changed: nothing copied, the same stamp.
        let again = survey(&ui, &t, Some(&first.ui_stamp));
        assert_eq!((again.synced.clone().unwrap(), &again.ui_stamp), (0, &first.ui_stamp));
        // A demo isn't the app's.
        std::thread::sleep(std::time::Duration::from_millis(5));
        write(&ui, "demos/d.luau", "-- changed");
        assert_eq!(survey(&ui, &t, Some(&first.ui_stamp)).ui_stamp, first.ui_stamp);
        // A screen saved: copied again.
        write(&ui, "screens/x.luau", "-- x, saved");
        let saved = survey(&ui, &t, Some(&first.ui_stamp));
        assert_ne!(saved.ui_stamp, first.ui_stamp);
        assert_eq!(saved.synced.unwrap(), 1);
        assert_eq!(read(&t.join(ZERON), "screens/x.luau"), "-- x, saved");
        // A template in use: its files as they stand, and a stamp that follows them.
        write(&t, "mine/zeron-template.json", r#"{"name":"Mine"}"#);
        write(&t, "mine/screens/x.luau", "-- mine");
        set_active(&t, "mine").unwrap();
        let used = survey(&ui, &t, Some(&saved.ui_stamp));
        assert_eq!(used.id, "mine");
        assert!(used.files.iter().any(|(rel, s)| rel == "screens/x.luau" && !s.is_empty()));
        std::thread::sleep(std::time::Duration::from_millis(5));
        write(&t, "mine/screens/x.luau", "-- mine, edited");
        assert_ne!(survey(&ui, &t, Some(&saved.ui_stamp)).template_stamp, used.template_stamp);
    }

    /// A launch lays `.live` down once; the next, finding everything as the
    /// last left it, runs it as it is. Anything changed since lays it down
    /// again: `ui/` (an update), the template switched or edited, `.live`
    /// written by anyone, a file of it gone.
    #[test]
    fn a_launch_runs_live_as_it_is_only_while_nothing_changed() {
        let root = dir("launch-stamp");
        let ui = root.join("ui");
        write(&ui, "app.luau", "-- app");
        write(&ui, "screens/x.luau", "-- x");
        let t = root.join("templates");
        let lay = |id: &str| {
            sync_zeron(&ui, &t).unwrap();
            compose(&t, id, &Default::default(), false).unwrap();
            LaunchStamp::now(&ui, &t, id).write(&t).unwrap();
        };
        let runs_as_is = |id: &str| LaunchStamp::now(&ui, &t, id).still_laid(&ui, &t);
        // Nothing laid yet.
        assert!(!runs_as_is(BUILTIN));
        lay(BUILTIN);
        assert!(runs_as_is(BUILTIN));
        assert!(runs_as_is(BUILTIN), "looking writes nothing");
        // Zeron's own changed (an update): laid again, then as it is.
        std::thread::sleep(std::time::Duration::from_millis(5));
        write(&ui, "screens/x.luau", "-- x, updated");
        assert!(!runs_as_is(BUILTIN));
        lay(BUILTIN);
        assert!(runs_as_is(BUILTIN));
        assert_eq!(read(&t.join(LIVE), "screens/x.luau"), "-- x, updated");
        // `.live` written by someone else, or a file of it gone.
        std::thread::sleep(std::time::Duration::from_millis(5));
        write(&t.join(LIVE), "screens/x.luau", "-- not this Zeron's");
        assert!(!runs_as_is(BUILTIN));
        lay(BUILTIN);
        std::fs::remove_file(t.join(LIVE).join("app.luau")).unwrap();
        assert!(!runs_as_is(BUILTIN));
        lay(BUILTIN);
        assert!(runs_as_is(BUILTIN));
        // Another template in use, then one of its files edited.
        write(&t, "mine/zeron-template.json", r#"{"name":"Mine"}"#);
        write(&t, "mine/screens/x.luau", "-- mine");
        assert!(!runs_as_is("mine"));
        lay("mine");
        assert!(runs_as_is("mine"));
        assert_eq!(read(&t.join(LIVE), "screens/x.luau"), "-- mine");
        std::thread::sleep(std::time::Duration::from_millis(5));
        write(&t, "mine/screens/x.luau", "-- mine, edited");
        assert!(!runs_as_is("mine"));
        // (The overlay a launch that skips the copy still knows.)
        let (_, overlay) = plan(&t, "mine", &Default::default(), false);
        assert!(overlay.from_template.contains("screens/x.luau"));
    }

    #[test]
    fn ui_is_watched_by_its_folders_scripts_and_themes() {
        let ui = Path::new(env!("CARGO_MANIFEST_DIR")).join("ui");
        let t = setup("watched");
        let (files_, dirs) = watched(&t, &ui);
        // (By `/`, as on every platform: Windows' paths say `\`.)
        let rel = |p: &PathBuf| p.strip_prefix(&ui).map(|r| r.to_string_lossy().replace('\\', "/")).unwrap_or_default();
        assert!(files_.iter().any(|p| rel(p) == "app.luau"));
        assert!(files_.iter().any(|p| rel(p).starts_with("ds/themes/") && rel(p).ends_with(".json")));
        assert!(!files_.iter().any(|p| rel(p).ends_with(".svg") || rel(p).ends_with(".webp")), "art is heard by its folder");
        assert!(!files_.iter().chain(&dirs).any(|p| rel(p).starts_with("demos") || rel(p).starts_with("tests")));
        assert!(dirs.iter().any(|p| rel(p) == "assets"));
        // A template in use: all of it.
        set_active(&t, "t").unwrap();
        let (files_, dirs) = watched(&t, &ui);
        assert!(files_.contains(&t.join("t/screens/extra.luau")) && dirs.contains(&t.join("t/screens")));
    }

    #[test]
    fn templates_are_listed_zeron_first_and_out_of_date_is_told() {
        let t = setup("installed");
        std::fs::write(t.join(ZERON).join("zeron-template.json"), r#"{"name":"Zeron","author":"Zeron","zeron_version":"0.3.0"}"#).unwrap();
        std::fs::write(t.join(ZERON).join(".hashes.json"), r#"{"screens/shell/sidebar.luau":"now"}"#).unwrap();
        // Made for an earlier Zeron: out of date.
        write(&t, "t/zeron-template.json", r#"{"name":"Tidy","author":"you","zeron_version":"0.2.9"}"#);
        write(&t, "t/.base.json", r#"{"screens/shell/sidebar.luau":"then"}"#);
        // No version recorded: never out of date.
        write(&t, "a/zeron-template.json", r#"{"name":"Airy"}"#);
        // This Zeron's, though a file it copied has changed since (a save
        // while developing): not out of date.
        write(&t, "b/zeron-template.json", r#"{"name":"Brisk","zeron_version":"0.3.0"}"#);
        write(&t, "b/.base.json", r#"{"screens/shell/sidebar.luau":"then"}"#);
        write(&t, "notatemplate/file.txt", "x");
        let list = installed(&t);
        let ids: Vec<&str> = list.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(ids, vec![BUILTIN, "a", "b", "t"]);
        let stale: Vec<bool> = list.iter().map(|i| i.out_of_date).collect();
        assert_eq!(stale, vec![false, false, false, true]);
        assert!(version_out_of_date("0.2.9", "0.3.0") && !version_out_of_date("", "0.3.0") && !version_out_of_date("0.3.0", ""));
        assert!(!version_out_of_date("0.0.0", "0.3.0"), "a development stamp isn't a version");
        let (id, name) = copy_name(&t, "t");
        assert_eq!((id.as_str(), name.as_str()), ("t-copy", "Tidy copy"));
        assert_eq!(new_id(&t, "My Dark  Theme!"), "my-dark-theme");
        assert_eq!(new_id(&t, "T"), "template-t");
        assert_eq!(new_id(&t, "Zeron"), "template-zeron");
        assert_eq!(new_id(&t, "  "), "template");
        std::fs::create_dir_all(t.join("airy")).unwrap();
        assert_eq!(new_id(&t, "Airy"), "airy-2");
        assert_eq!(list[3].zeron_version, "0.2.9");
    }

    #[test]
    fn a_bundle_s_interface_isn_t_watched_file_by_file() {
        let root = dir("watched-bundle");
        let templates = root.join("templates");
        let ui = root.join("Zeron.app/Contents/Resources/ui");
        write(&ui, "app.luau", "return 1");
        write(&ui, "screens/shell/page.luau", "return 2");
        std::fs::create_dir_all(&templates).unwrap();
        let (files_, dirs) = watched(&templates, &ui);
        assert_eq!(files_, vec![templates.join(ACTIVE)]);
        assert_eq!(dirs, vec![templates.clone()]);
        // A source tree, which is edited as it runs, still is.
        let source = root.join("apps/zgx/ui");
        write(&source, "app.luau", "return 1");
        let (files_, dirs) = watched(&templates, &source);
        assert!(files_.contains(&source.join("app.luau")));
        assert!(dirs.contains(&source));
    }
}
