//! `InstallPlugin`, `CheckPluginUpdates`, `UpdatePlugin`, `ExportPlugin`:
//! the IO around `install.rs`. Uninstalling is `RemovePlugin` (mod.rs): its
//! folder, its decision, what it stored, and the update kept for it.
//!
//! Consent stays the app's. Installing records a decision only for a plugin
//! signed by this device's own key, and even then only for what runs inside
//! the plugin's sandbox (`capability::inside_sandbox`): native, commands,
//! service, devices, ui.replace, the agent controls (accounts.switch,
//! models.set) and messages.send are always asked. Anyone else's (another of your
//! devices' included) is listed `pending`, and the app's consent window
//! asks. An update signed by the same key keeps what you allowed; one that
//! grows its capability record waits for you again (`status::decide`). An
//! Unknown author's update always waits: its decision was for the content.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Deserialize;
use serde_json::{Value, json};
use zeron_rpc::{RpcError, RpcReply, methods, parse_params};

use super::capability;
use super::install::{self, Package, Source};
use super::package;
use super::template_packages;
use super::status::{Author, Decision, Status};
use super::{Plugins, failed, lock, now_secs};

/// The first check after the engine starts, then how often.
pub(super) const FIRST_CHECK: Duration = Duration::from_secs(90);
const CHECK_EVERY: Duration = Duration::from_secs(6 * 60 * 60);

#[derive(Deserialize)]
struct InstallParams {
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    url: Option<String>,
    #[serde(default, rename = "ref")]
    git_ref: Option<String>,
    #[serde(default)]
    folder: Option<String>,
    /// An installed plugin's id: it again, fetched fresh from where it came
    /// from, in place of what's there (a tampered one's way back).
    #[serde(default)]
    reinstall: Option<String>,
    /// A file sent from another of your devices (`StagePluginPackage`), and
    /// its name there (what its source says).
    #[serde(default)]
    upload: Option<String>,
    #[serde(default)]
    name: Option<String>,
}

#[derive(Deserialize)]
struct StageParams {
    #[serde(default)]
    upload: Option<String>,
    data: String,
}

#[derive(Deserialize)]
struct CheckParams {
    #[serde(default)]
    id: Option<String>,
}

#[derive(Deserialize)]
struct UpdateParams {
    id: String,
}

#[derive(Deserialize)]
struct ExportParams {
    id: String,
    #[serde(default)]
    to: Option<String>,
}

pub fn handles(method: &str) -> bool {
    matches!(
        method,
        methods::INSTALL_PLUGIN
            | methods::STAGE_PLUGIN_PACKAGE
            | methods::CHECK_PLUGIN_UPDATES
            | methods::UPDATE_PLUGIN
            | methods::EXPORT_PLUGIN
    )
}

/// Who may send a plugin file here: this device's app, or another of your
/// devices as the edge verified the link (an agent installs by `path`).
fn uploads_origin() -> Result<super::reviews::Origin, RpcError> {
    super::reviews::Origin::of(&zeron_rpc::caller())
        .ok_or_else(|| failed("Only Zeron on one of your devices can send a plugin file here"))
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T, String> + Send + 'static) -> Result<T, RpcError> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|_| failed("It stopped part way"))?
        .map_err(failed)
}

impl Plugins {
    pub(super) async fn lifecycle(&self, method: &str, params: Value) -> Result<RpcReply, RpcError> {
        match method {
            methods::INSTALL_PLUGIN => {
                let p: InstallParams = parse_params(params)?;
                self.ensure_state_readable()?;
                if let Some(id) = p.reinstall.filter(|s| !s.trim().is_empty()) {
                    return self.reinstall(id.trim()).await;
                }
                let path = p.path.filter(|s| !s.trim().is_empty());
                let url = p.url.filter(|s| !s.trim().is_empty());
                if let Some(upload) = p.upload.filter(|s| !s.trim().is_empty()) {
                    if path.is_some() || url.is_some() {
                        return Err(failed("Give a package file (`path`), a link (`url`) or a file sent here (`upload`)"));
                    }
                    let origin = uploads_origin()?;
                    self.ensure_plugins_root_available_for_write(true)?;
                    let upload_id = upload.trim().to_owned();
                    let raw = lock(&self.inner.uploads).take(&origin, &upload_id)?;
                    let backup = raw.clone();
                    let package = blocking(move || install::parse(raw)).await?;
                    let name = p.name.as_deref().map(str::trim).filter(|n| !n.is_empty()).map(|n| {
                        // Only the file's name: its folder is the other device's.
                        n.rsplit(['/', '\\']).next().unwrap_or(n).chars().take(200).collect::<String>()
                    });
                    let source = Source {
                        kind: "file".into(),
                        url: None,
                        path: name,
                        git_ref: None,
                        commit: None,
                        version: String::new(),
                        installed_at: 0,
                    };
                    let result = self.install_package(package, source).await;
                    if let Err(ref err) = result {
                        let root_or_state_error = matches!(
                            err,
                            RpcError::Failed(msg)
                                if msg == super::PLUGINS_ROOT_UNAVAILABLE_ERROR
                                    || msg == super::STATE_UNREADABLE_ERROR
                        );
                        if root_or_state_error
                            || !zeron_update::is_real_dir(&self.inner.plugins_dir)
                            || self
                                .inner
                                .state_unreadable
                                .load(std::sync::atomic::Ordering::SeqCst)
                        {
                            lock(&self.inner.uploads).restore(upload_id, origin, backup);
                        }
                    }
                    return result;
                }
                let (package, source) = match (path, url) {
                    (Some(path), None) => {
                        let path = PathBuf::from(path.trim());
                        if !path.is_absolute() {
                            return Err(failed("Give the package file's full path"));
                        }
                        let read = path.clone();
                        let package = blocking(move || package::read(&read, &install::WORDS).and_then(install::parse)).await?;
                        let shown = std::fs::canonicalize(&path).unwrap_or(path);
                        let source = Source {
                            kind: "file".into(),
                            url: None,
                            path: Some(shown.display().to_string()),
                            git_ref: None,
                            commit: None,
                            version: String::new(),
                            installed_at: 0,
                        };
                        (package, source)
                    }
                    (None, Some(url)) => {
                        let origin = install::origin(&url, p.git_ref.as_deref(), p.folder.as_deref()).map_err(failed)?;
                        self.ensure_plugins_root_available_for_write(true)?;
                        let scratch = Self::fetch_scratch()?;
                        install::fetch(&origin, scratch.path()).await.map_err(failed)?
                    }
                    _ => return Err(failed("Give a package file (`path`) or a link (`url`)")),
                };
                self.install_package(package, source).await
            }
            methods::STAGE_PLUGIN_PACKAGE => {
                let p: StageParams = parse_params(params)?;
                let origin = uploads_origin()?;
                let (upload, bytes) = lock(&self.inner.uploads).stage(origin, p.upload.as_deref(), &p.data)?;
                RpcReply::value(&json!({ "upload": upload, "bytes": bytes }))
            }
            methods::CHECK_PLUGIN_UPDATES => {
                let p: CheckParams = parse_params(params)?;
                RpcReply::value(&self.check_updates(p.id.as_deref()).await)
            }
            methods::UPDATE_PLUGIN => {
                let p: UpdateParams = parse_params(params)?;
                self.ensure_state_readable()?;
                self.update(&p.id).await
            }
            methods::EXPORT_PLUGIN => {
                let p: ExportParams = parse_params(params)?;
                // R29: an agent exports to Zeron's plugin-exports folder
                // only; a path of its choosing is the person's (`zeron
                // plugin export --to`, their save dialog).
                if !zeron_rpc::caller().is_local() && p.to.as_deref().is_some_and(|to| !to.trim().is_empty()) {
                    return Err(failed(
                        "Agents export to Zeron's plugin-exports folder: leave out `to` (the reply says where it went)",
                    ));
                }
                self.rescan().await;
                let entry = self.entry(&p.id).ok_or_else(|| failed(format!("There's no plugin {}", p.id)))?;
                let name = format!(
                    "{}-{}.{}",
                    entry.item.id,
                    if entry.item.version.is_empty() { "1" } else { entry.item.version.as_str() },
                    install::EXTENSION
                );
                let out = match p.to.filter(|s| !s.trim().is_empty()).map(|s| PathBuf::from(s.trim())) {
                    Some(to) if !to.is_absolute() => return Err(failed("Give a full path to save it to")),
                    Some(to) if to.extension().is_some_and(|e| e == install::EXTENSION) => to,
                    Some(to) => to.join(name),
                    None => self.inner.data_dir.join("plugin-exports").join(name),
                };
                if out.starts_with(&self.inner.plugins_dir) {
                    return Err(failed("Save it outside the plugins folder"));
                }
                let this = self.clone();
                let id = p.id.clone();
                let dir = PathBuf::from(&entry.item.dir);
                let own = entry.item.own;
                let written = out.clone();
                let bytes = blocking(move || {
                    if own {
                        this.auto_resign(&id);
                    }
                    let raw = install::pack_folder(&dir)?;
                    if let Some(parent) = written.parent() {
                        std::fs::create_dir_all(parent).map_err(|_| "Couldn't make that folder".to_string())?;
                    }
                    std::fs::write(&written, &raw).map_err(|_| "Couldn't save it there".to_string())?;
                    Ok(raw.len())
                })
                .await?;
                RpcReply::value(&json!({ "path": out.display().to_string(), "bytes": bytes }))
            }
            _ => Err(RpcError::UnknownMethod(method.to_owned())),
        }
    }

    /// Temporary directory outside `<data>/plugins` for cloning remote git
    /// repositories while fetching/checking updates, so an in-flight `git clone`
    /// can never recreate a moved-aside `<data>/plugins` root.
    fn fetch_scratch() -> Result<tempfile::TempDir, RpcError> {
        tempfile::Builder::new()
            .prefix("zeron-plugin-fetch-")
            .tempdir()
            .map_err(|_| failed("Couldn't make room for it"))
    }

    /// Ensure `<data>/plugins/.incoming` exists inside an existing real plugins
    /// root without ever recreating a temporarily missing initialized root.
    fn ensure_incoming_dir(&self, allow_create_fresh: bool) -> Result<PathBuf, RpcError> {
        self.ensure_plugins_root_for_write(allow_create_fresh)?;
        let dir = self.inner.plugins_dir.join(install::INCOMING_DIR);
        match std::fs::create_dir(&dir) {
            Ok(()) => Ok(dir),
            Err(err)
                if err.kind() == std::io::ErrorKind::AlreadyExists
                    && zeron_update::is_real_dir(&dir) =>
            {
                Ok(dir)
            }
            Err(_) => Err(failed("Couldn't make room for it")),
        }
    }

    /// Install a verified package, keep the decisions right, and say what
    /// changed.
    async fn install_package(&self, package: Package, source: Source) -> Result<RpcReply, RpcError> {
        self.install_package_keeping(package, source, false).await
    }

    /// `install_package`; `keep_storage`: what it stored stays even though
    /// its folder is new here (it's the same plugin, installed again).
    async fn install_package_keeping(&self, package: Package, mut source: Source, keep_storage: bool) -> Result<RpcReply, RpcError> {
        self.rescan().await;
        self.ensure_state_readable()?;
        let id = package.id().to_owned();
        // Signed by another key than the installed one: only its author's
        // own (a new machine), which asks you again.
        let mut rotated_from = None;
        if let Some(entry) = self.entry(&id) {
            if let Some(key) = entry.key().filter(|k| *k != package.key)
                && self.same_account(key, &package.key).await
            {
                rotated_from = Some(key.to_owned());
            }
            if entry.item.builtin {
                return Err(failed(super::manifest::RESERVED_ID_ERROR));
            }
            if entry.item.own {
                return Err(failed(format!(
                    "You're making a plugin called {id} on this device. Remove or rename it first to install this one."
                )));
            }
        }
        source.version = package.manifest.version.clone();
        source.installed_at = now_secs();
        let local = zeron_rpc::caller().is_local();
        let author = self.resolve_now(&package.key).await;
        let plugins_dir = self.inner.plugins_dir.clone();
        let staged = package.clone();
        // Held while the folder is swapped: a scan in between would see it
        // gone and forget its decision.
        let scan_guard = self.inner.scan_lock.lock().await;
        self.ensure_plugins_root_for_write(true)?;
        let replaced = blocking(move || install::install(&plugins_dir, &staged, &source, rotated_from.as_deref())).await?;
        let record = capability::record(&package.manifest);
        if replaced.is_none() && !keep_storage {
            // New here: nothing a plugin once under this id kept is its.
            super::forget_storage(&self.inner.plugins_dir, &id);
        }
        self.update_state(|state| match &replaced {
            None => {
                state.decisions.remove(&id);
                // Signed on this device: what runs inside its sandbox is
                // allowed; anything outside it waits for you.
                // (Only when this device's own app installs it: an agent's
                // or another device's install always waits.)
                if author == Author::You && local {
                    let granted = capability::inside_sandbox(&record);
                    let permissions = granted["permissions"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|p| p.as_str().map(str::to_owned))
                        .collect();
                    state.decisions.insert(
                        id.clone(),
                        Decision {
                            allowed: true,
                            author_key: Some(package.key.clone()),
                            permissions,
                            content_hash: None,
                            off: false,
                            grants: Some(granted),
                            reask: false,
                        },
                    );
                }
            }
            // Signed by its author's new key: what you allowed stands
            // against that key now, and asks you again.
            Some(old) if old.key != package.key => {
                if let Some(d) = state.decisions.get_mut(&id)
                    && d.allowed
                {
                    d.author_key = Some(package.key.clone());
                    d.content_hash = None;
                    d.reask = true;
                }
            }
            Some(old) => {
                // Allowed by its content (an author not known): the update
                // is signed by the same key, but nobody knows whose that is,
                // so it waits for you again.
                if let Some(d) = state.decisions.get_mut(&id)
                    && d.allowed
                    && d.author_key.is_none()
                    && d.content_hash.as_deref() == Some(old.hash.as_str())
                    && old.hash != package.hash
                {
                    d.content_hash = Some(package.hash.clone());
                    d.reask = true;
                }
            }
        })?;
        drop(scan_guard);
        install::forget_found(&self.inner.plugins_dir, &id);
        self.rescan().await;
        let entry = self.entry(&id).ok_or_else(|| failed(format!("There's no plugin {id}")))?;
        let change = install::grant_change(
            replaced.as_ref().map(|r| r.permissions.as_slice()).unwrap_or_default(),
            &package.manifest.permissions,
        );
        let mut reply = json!({
            "plugin": entry.item,
            "update": replaced.is_some(),
            "added": change.added,
            "removed": change.removed,
            "waiting": matches!(entry.item.status, Status::Pending | Status::Tampered),
        });
        if let Some(diff) = &entry.item.digest_diff {
            reply["digest_diff"] = diff.clone();
        }
        if let Some(old) = &replaced {
            reply["from"] = json!(old.version);
        }
        RpcReply::value(&reply)
    }

    /// Check every installed plugin's source (or `only`'s) for a new version.
    pub(super) async fn check_updates(&self, only: Option<&str>) -> Value {
        self.rescan().await;
        if self.inner.state_unreadable.load(std::sync::atomic::Ordering::SeqCst) {
            return json!({ "updates": [], "errors": [] });
        }
        struct Candidate {
            id: String,
            name: String,
            dir: PathBuf,
            key: String,
            version: String,
            permissions: Vec<String>,
            hash: String,
            allowed: Value,
        }
        let decisions = lock(&self.inner.state).decisions.clone();
        let candidates: Vec<Candidate> = lock(&self.inner.snapshot)
            .entries
            .iter()
            .filter(|e| !e.item.builtin && !e.item.own && only.is_none_or(|id| id == e.item.id))
            .filter_map(|e| {
                let key = e.key()?.to_owned();
                // Compared with what you allowed it, or what it is when
                // you haven't yet.
                let allowed = decisions
                    .get(&e.item.id)
                    .filter(|d| d.allowed)
                    .map_or_else(|| e.record.clone(), |d| d.allowed_record());
                Some(Candidate {
                    id: e.item.id.clone(),
                    name: e.item.name.clone(),
                    dir: e.inspected.dir.clone(),
                    key,
                    version: e.item.version.clone(),
                    permissions: e.item.permissions.clone(),
                    hash: e.item.hash.clone(),
                    allowed,
                })
            })
            .collect();
        if candidates.is_empty() {
            return json!({ "updates": [], "errors": [] });
        }
        let mut updates = Vec::new();
        let mut errors = Vec::new();
        if self.ensure_plugins_root_available_for_write(false).is_err() {
            return json!({ "updates": [], "errors": [{ "error": "Couldn't make room to check" }] });
        }
        let Ok(scratch) = Self::fetch_scratch() else {
            return json!({ "updates": [], "errors": [{ "error": "Couldn't make room to check" }] });
        };
        for c in candidates {
            let (id, name) = (c.id.clone(), c.name.clone());
            let Some(source) = Source::load(&c.dir) else { continue };
            let plugins_dir = self.inner.plugins_dir.clone();
            let installed = install::Installed {
                id: &c.id,
                key: &c.key,
                version: &c.version,
                permissions: &c.permissions,
                hash: &c.hash,
                allowed: &c.allowed,
            };
            match install::fetch_again(&source, scratch.path()).await {
                Ok(Some((fetched, source))) => match install::compare(
                    &installed,
                    &fetched,
                    source,
                    fetched.key != c.key && self.same_account(&c.key, &fetched.key).await,
                ) {
                    Some(found) => {
                        let keep = found.refused.is_none().then_some(&fetched);
                        if let Err(error) = install::keep_found(&plugins_dir, &id, &found, keep) {
                            errors.push(json!({ "id": id, "name": name, "error": error }));
                            continue;
                        }
                        let mut shown = found.shown();
                        shown["id"] = json!(id);
                        shown["name"] = json!(name);
                        updates.push(shown);
                    }
                    None => install::forget_found(&plugins_dir, &id),
                },
                Ok(None) => install::forget_found(&plugins_dir, &id),
                // A tampered or unsigned new version is refused here: never kept.
                Err(error) => errors.push(json!({ "id": id, "name": name, "error": error })),
            }
        }
        self.rescan().await;
        json!({ "updates": updates, "errors": errors })
    }

    /// Check each template installed from a package where it came from (or
    /// `only`'s) for a new version, as plugins' are.
    pub(super) async fn check_template_updates(&self, only: Option<&str>) -> Value {
        let dir = self.inner.data_dir.join(super::TEMPLATES_DIR);
        let listed = {
            let dir = dir.clone();
            tokio::task::spawn_blocking(move || template_packages::checkable(&dir)).await.unwrap_or_default()
        };
        let mut updates = Vec::new();
        let mut errors = Vec::new();
        for (id, name, key, hash, source) in listed.into_iter().filter(|c| only.is_none_or(|o| o == c.0)) {
            match template_packages::fetch_again(&source).await {
                Ok(Some((fetched, source))) => match template_packages::compare(&dir, &id, &key, &hash, &fetched, source) {
                    Some(found) => {
                        let keep = found.refused.is_none().then_some(&fetched);
                        if let Err(error) = template_packages::keep_found(&dir, &id, &found, keep) {
                            errors.push(json!({ "id": id, "name": name, "error": error }));
                            continue;
                        }
                        let mut shown = found.shown();
                        shown["id"] = json!(id);
                        shown["name"] = json!(name);
                        updates.push(shown);
                    }
                    None => template_packages::forget_found(&dir, &id),
                },
                Ok(None) => template_packages::forget_found(&dir, &id),
                Err(error) => errors.push(json!({ "id": id, "name": name, "error": error })),
            }
        }
        json!({ "updates": updates, "errors": errors })
    }

    async fn update(&self, id: &str) -> Result<RpcReply, RpcError> {
        self.rescan().await;
        let entry = self.entry(id).ok_or_else(|| failed(format!("There's no plugin {id}")))?;
        if entry.item.builtin {
            return Err(failed("Built-in plugins update when Zeron does"));
        }
        let mut found = install::found(&self.inner.plugins_dir, id, &entry.item.hash);
        if found.is_none() {
            let checked = self.check_updates(Some(id)).await;
            if let Some(error) = checked["errors"].as_array().and_then(|e| e.first()) {
                return Err(failed(error["error"].as_str().unwrap_or("Couldn't check for an update").to_owned()));
            }
            found = install::found(&self.inner.plugins_dir, id, &entry.item.hash);
        }
        let Some(found) = found else {
            return Err(failed(install::failure(install::reason::UP_TO_DATE, format!("{} is up to date", entry.item.name))));
        };
        if let Some(refused) = found.refused {
            return Err(failed(refused));
        }
        let path = install::found_package_path(&self.inner.plugins_dir, id);
        let package = blocking(move || package::read(&path, &install::WORDS).and_then(install::parse)).await?;
        if package.hash != found.hash {
            return Err(failed("The update changed since it was found; check again"));
        }
        let source = found
            .source
            .or_else(|| Source::load(Path::new(&entry.item.dir)))
            .ok_or_else(|| failed("Where it came from isn't known"))?;
        self.install_package(package, source).await
    }

    /// Plugin `id` installed again from where it came from: fetched and
    /// verified first, then put in place of the folder there (kept aside
    /// until the new one is in, and put back if it can't be). What it
    /// stored stays; your decision goes, so it asks again.
    async fn reinstall(&self, id: &str) -> Result<RpcReply, RpcError> {
        self.rescan().await;
        self.ensure_state_readable()?;
        let entry = self.entry(id).ok_or_else(|| failed(format!("There's no plugin {id}")))?;
        if entry.item.builtin {
            return Err(failed("Built-in plugins update when Zeron does"));
        }
        if entry.item.own {
            return Err(failed("It's one you're making on this device: there's nowhere else to get it from"));
        }
        let dir = PathBuf::from(&entry.item.dir);
        let source = Source::load(&dir).ok_or_else(|| {
            failed(install::failure(
                install::reason::NO_SOURCE,
                "Where it came from isn't known, so it can't be installed again from there",
            ))
        })?;
        self.ensure_plugins_root_available_for_write(false)?;
        let scratch = Self::fetch_scratch()?;
        let (package, mut fresh) = install::refetch(&source, scratch.path()).await.map_err(failed)?;
        if package.id() != id {
            return Err(failed(install::failure(
                install::reason::DIFFERENT_PLUGIN,
                format!("What's there now is a different plugin ({})", package.id()),
            )));
        }
        // (A git source keeps the folder in the repository it named.)
        if fresh.path.is_none() {
            fresh.path = source.path.clone();
        }
        let aside = {
            let _scan = self.inner.scan_lock.lock().await;
            let incoming = self.ensure_incoming_dir(false)?;
            let aside = incoming.join(format!("{id}-reinstall-{}", crate::new_id()));
            std::fs::rename(&dir, &aside).map_err(|_| failed("Couldn't replace the installed one"))?;
            aside
        };
        let reinstall_result = match self.update_state(|state| {
            state.decisions.remove(id);
        }) {
            Ok(()) => {
                install::forget_found(&self.inner.plugins_dir, id);
                self.install_package_keeping(package, fresh, true).await
            }
            Err(error) => Err(error),
        };
        match reinstall_result {
            Ok(reply) => {
                let _ = std::fs::remove_dir_all(&aside);
                Ok(reply)
            }
            Err(error) => {
                if std::fs::symlink_metadata(&dir).is_err() {
                    let _ = std::fs::rename(&aside, &dir);
                }
                self.rescan().await;
                Err(error)
            }
        }
    }

    /// Check for updates a while after starting, then every few hours.
    pub(super) fn spawn_update_checks(&self) {
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let weak = std::sync::Arc::downgrade(&self.inner);
        let task = runtime.spawn(async move {
            tokio::time::sleep(FIRST_CHECK).await;
            loop {
                let Some(inner) = weak.upgrade() else { return };
                let plugins = Plugins { inner };
                let checked = plugins.check_updates(None).await;
                if let Some(n) = checked["updates"].as_array().map(Vec::len).filter(|n| *n > 0) {
                    tracing::info!(updates = n, "plugins: updates found");
                }
                let checked = plugins.check_template_updates(None).await;
                if let Some(n) = checked["updates"].as_array().map(Vec::len).filter(|n| *n > 0) {
                    tracing::info!(updates = n, "templates: updates found");
                }
                drop(plugins);
                tokio::time::sleep(CHECK_EVERY).await;
            }
        });
        lock(&self.inner.tasks).push(task);
    }
}

/// What a scan adds to an item from someone else: where it came from, and
/// the update found for it. Preserves prior metadata on indeterminate reads
/// (e.g. transient I/O errors or a root moved between enumeration and
/// annotation) and returns `true` when a bounded retry rescan should be
/// scheduled.
pub(super) fn annotate(
    plugins_dir: &Path,
    item: &mut super::scan::PluginItem,
    prior_hash: Option<&str>,
    prior_source: Option<&Value>,
    prior_update: Option<&Value>,
) -> bool {
    if item.builtin {
        return false;
    }
    let mut transient = false;
    match Source::load_checked(plugins_dir, &item.id) {
        install::SourceLoad::Loaded(source) => {
            item.source = Some(source.shown());
            item.source_indeterminate = false;
        }
        install::SourceLoad::Missing => {
            item.source = None;
            item.source_indeterminate = false;
        }
        install::SourceLoad::Indeterminate => {
            item.source = prior_source.cloned();
            item.source_indeterminate = true;
            transient = true;
        }
    }
    match install::found_checked(plugins_dir, &item.id, &item.hash) {
        Some(found) => {
            item.update = found.map(|f| f.shown());
            item.update_indeterminate = false;
        }
        None => {
            item.update = (prior_hash == Some(item.hash.as_str()))
                .then(|| prior_update.cloned())
                .flatten();
            item.update_indeterminate = true;
            transient = true;
        }
    }
    transient
}

