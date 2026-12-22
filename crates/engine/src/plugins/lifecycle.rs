use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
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
    #[serde(default)]
    reinstall: Option<String>,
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

    async fn install_package(&self, package: Package, source: Source) -> Result<RpcReply, RpcError> {
        self.install_package_keeping(package, source, false).await
    }

    async fn install_package_keeping(&self, package: Package, mut source: Source, keep_storage: bool) -> Result<RpcReply, RpcError> {
        self.rescan().await;
        self.ensure_state_readable()?;
        let id = package.id().to_owned();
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
        if self.inner.shut_down.load(Ordering::SeqCst) {
            return Err(failed("Zeron is shutting down"));
        }
        let scan_guard = std::sync::Arc::clone(&self.inner.scan_lock).lock_owned().await;
        if self.inner.shut_down.load(Ordering::SeqCst) {
            return Err(failed("Zeron is shutting down"));
        }
        let this = self.clone();
        let id_for_task = id.clone();
        let package_for_task = package.clone();
        let replaced = tokio::spawn(async move {
            let _scan_guard = scan_guard;
            if this.inner.shut_down.load(Ordering::SeqCst) {
                return Err(failed("Zeron is shutting down"));
            }
            if this.entry(&id_for_task).is_some_and(|e| e.item.builtin) {
                return Err(failed(super::manifest::RESERVED_ID_ERROR));
            }
            if super::lock(&this.inner.state).own.contains(&id_for_task)
                || this.entry(&id_for_task).is_some_and(|e| e.item.own)
            {
                return Err(failed(format!(
                    "You're making a plugin called {id_for_task} on this device. Remove or rename it first to install this one."
                )));
            }
            this.ensure_plugins_root_for_write(true)?;
            let pinned_root = super::snapshot::PinnedRoot::open_existing(&this.inner.plugins_dir)
                .map_err(|_| failed(super::PLUGINS_ROOT_UNAVAILABLE_ERROR))?;
            let plugins_dir = this.inner.plugins_dir.clone();
            let staged = package_for_task.clone();
            #[cfg(test)]
            let before_commit = super::lock(&this.inner.install_before_commit_hook).take();
            #[cfg(test)]
            let after_commit = super::lock(&this.inner.install_after_commit_hook).take();
            let (replaced, pinned_root) = tokio::task::spawn_blocking(move || {
                #[cfg(test)]
                if let Some(hook) = before_commit {
                    hook();
                }
                let res = install::install_in_pinned(
                    &plugins_dir,
                    &pinned_root,
                    &staged,
                    &source,
                    rotated_from.as_deref(),
                );
                #[cfg(test)]
                if res.is_ok()
                    && let Some(hook) = after_commit
                {
                    hook();
                }
                (res, pinned_root)
            })
            .await
            .map_err(|_| failed("Couldn't finish installing the plugin"))?;
            let replaced = replaced.map_err(failed)?;
            let record = capability::record(&package_for_task.manifest);
            if replaced.is_none() && !keep_storage {
                super::forget_storage_in_pinned(&this.inner.plugins_dir, &pinned_root, &id_for_task);
            }
            install::forget_found_in_pinned(&pinned_root, &id_for_task);
            this.try_update_state_in_pinned(&pinned_root, |state| {
                match &replaced {
                    None => {
                        state.decisions.remove(&id_for_task);
                        if author == Author::You && local {
                            let granted = capability::inside_sandbox(&record);
                            let permissions = granted["permissions"]
                                .as_array()
                                .into_iter()
                                .flatten()
                                .filter_map(|p| p.as_str().map(str::to_owned))
                                .collect();
                            state.decisions.insert(
                                id_for_task.clone(),
                                Decision {
                                    allowed: true,
                                    author_key: Some(package_for_task.key.clone()),
                                    permissions,
                                    content_hash: None,
                                    off: false,
                                    grants: Some(granted),
                                    reask: false,
                                },
                            );
                        }
                    }
                    Some(old) if old.key != package_for_task.key => {
                        if let Some(d) = state.decisions.get_mut(&id_for_task)
                            && d.allowed
                        {
                            d.author_key = Some(package_for_task.key.clone());
                            d.content_hash = None;
                            d.reask = true;
                        }
                    }
                    Some(old) => {
                        if let Some(d) = state.decisions.get_mut(&id_for_task)
                            && d.allowed
                            && d.author_key.is_none()
                            && d.content_hash.as_deref() == Some(old.hash.as_str())
                            && old.hash != package_for_task.hash
                        {
                            d.content_hash = Some(package_for_task.hash.clone());
                            d.reask = true;
                        }
                    }
                }
                Ok(())
            })?;
            Ok::<Option<install::Replaced>, RpcError>(replaced)
        })
        .await
        .map_err(|_| failed("Couldn't finish installing the plugin"))??;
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
                Err(error) => errors.push(json!({ "id": id, "name": name, "error": error })),
            }
        }
        self.rescan().await;
        json!({ "updates": updates, "errors": errors })
    }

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
        let (orig_root_identity, orig_dir_identity, source, orig_hash, orig_sig) = {
            let orig_root = super::snapshot::PinnedRoot::open_existing(&self.inner.plugins_dir)
                .map_err(|_| failed(super::PLUGINS_ROOT_UNAVAILABLE_ERROR))?;
            let orig_child = orig_root.open_child_dir(id).map_err(|_| {
                failed(install::failure(
                    install::reason::NO_SOURCE,
                    "Where it came from isn't known, so it can't be installed again from there",
                ))
            })?;
            let source_bytes = orig_child
                .read_file_in_root(install::SOURCE_FILE)
                .ok()
                .flatten()
                .ok_or_else(|| {
                    failed(install::failure(
                        install::reason::NO_SOURCE,
                        "Where it came from isn't known, so it can't be installed again from there",
                    ))
                })?;
            let source: Source = serde_json::from_slice(&source_bytes).map_err(|_| {
                failed(install::failure(
                    install::reason::NO_SOURCE,
                    "Where it came from isn't known, so it can't be installed again from there",
                ))
            })?;
            let inspected = super::scan::inspect_pinned(&orig_child, &dir, id, false);
            (
                orig_root.identity(),
                orig_child.identity(),
                source,
                inspected.hash,
                inspected.sig,
            )
        };
        self.ensure_plugins_root_available_for_write(false)?;
        let scratch = Self::fetch_scratch()?;
        let (package, mut fresh) = install::refetch(&source, scratch.path()).await.map_err(failed)?;
        #[cfg(test)]
        if let Some(hook) = super::lock(&self.inner.reinstall_after_fetch_hook).take() {
            hook();
        }
        if package.id() != id {
            return Err(failed(install::failure(
                install::reason::DIFFERENT_PLUGIN,
                format!("What's there now is a different plugin ({})", package.id()),
            )));
        }
        if fresh.path.is_none() {
            fresh.path = source.path.clone();
        }
        self.ensure_scanned().await;
        if let Some(entry) = self.entry(id) {
            if entry.item.builtin {
                return Err(failed(super::manifest::RESERVED_ID_ERROR));
            }
            if entry.item.own {
                return Err(failed(format!(
                    "You're making a plugin called {id} on this device. Remove or rename it first to install this one."
                )));
            }
        }
        fresh.version = package.manifest.version.clone();
        fresh.installed_at = now_secs();
        let local = zeron_rpc::caller().is_local();
        let author = self.resolve_now(&package.key).await;
        if self.inner.shut_down.load(Ordering::SeqCst) {
            return Err(failed("Zeron is shutting down"));
        }
        let scan_guard = std::sync::Arc::clone(&self.inner.scan_lock).lock_owned().await;
        if self.inner.shut_down.load(Ordering::SeqCst) {
            return Err(failed("Zeron is shutting down"));
        }
        let this = self.clone();
        let id_owned = id.to_owned();
        let package_for_task = package.clone();
        let orig_source = source;
        let fresh_shown = fresh.shown();
        let committed_identity = tokio::spawn(async move {
            let _scan_guard = scan_guard;
            if this.inner.shut_down.load(Ordering::SeqCst) {
                return Err(failed("Zeron is shutting down"));
            }
            if super::lock(&this.inner.state).own.contains(&id_owned)
                || this
                    .entry(&id_owned)
                    .is_some_and(|e| e.item.builtin || e.item.own)
            {
                return Err(failed(
                    "That plugin changed while it was being fetched; try again",
                ));
            }
            this.ensure_plugins_root_for_write(false)?;
            let pinned_root = super::snapshot::PinnedRoot::open_existing(&this.inner.plugins_dir)
                .map_err(|_| failed(super::PLUGINS_ROOT_UNAVAILABLE_ERROR))?;
            if pinned_root.identity() != orig_root_identity {
                return Err(failed(super::PLUGINS_ROOT_UNAVAILABLE_ERROR));
            }
            let aside_name = format!("{id_owned}-reinstall-{}", crate::new_id());
            let plugins_dir = this.inner.plugins_dir.clone();
            let id_for_block = id_owned.clone();
            let aside_for_block = aside_name.clone();
            let staged = package_for_task.clone();
            let fresh_for_rollback = fresh.clone();
            #[cfg(test)]
            let before_move_aside = super::lock(&this.inner.reinstall_before_move_aside_hook).take();
            #[cfg(test)]
            let before_commit = super::lock(&this.inner.install_before_commit_hook).take();
            #[cfg(test)]
            let after_commit = super::lock(&this.inner.install_after_commit_hook).take();
            let (install_res, pinned_root) = tokio::task::spawn_blocking(move || {
                if !pinned_root.root_matches_path(&plugins_dir) {
                    return (
                        Err(super::PLUGINS_ROOT_UNAVAILABLE_ERROR.to_string()),
                        pinned_root,
                    );
                }
                let still_same_target = pinned_root.open_child_dir(&id_for_block).ok().is_some_and(
                    |live_child| {
                        pinned_dir_matches_expected(
                            &live_child,
                            &plugins_dir.join(&id_for_block),
                            &id_for_block,
                            orig_dir_identity,
                            &orig_source,
                            &orig_hash,
                            &orig_sig,
                        )
                    },
                );
                if !still_same_target {
                    return (
                        Err("That plugin changed while it was being fetched; try again".to_string()),
                        pinned_root,
                    );
                }
                #[cfg(test)]
                if let Some(hook) = before_move_aside {
                    hook();
                }
                match pinned_root.move_child_dir_to_subdir_if_identity(
                    &id_for_block,
                    orig_dir_identity,
                    install::INCOMING_DIR,
                    &aside_for_block,
                ) {
                    Ok(true) => {}
                    Ok(false) => {
                        return (
                            Err("That plugin changed while it was being fetched; try again".to_string()),
                            pinned_root,
                        );
                    }
                    Err(_) => {
                        return (
                            Err("Couldn't replace the installed one".to_string()),
                            pinned_root,
                        );
                    }
                }
                let moved_matches = pinned_root
                    .open_child_dir(install::INCOMING_DIR)
                    .ok()
                    .and_then(|inc| inc.open_child_dir(&aside_for_block).ok())
                    .is_some_and(|aside_child| {
                        pinned_dir_matches_expected(
                            &aside_child,
                            &plugins_dir.join(install::INCOMING_DIR).join(&aside_for_block),
                            &id_for_block,
                            orig_dir_identity,
                            &orig_source,
                            &orig_hash,
                            &orig_sig,
                        )
                    });
                if !moved_matches {
                    let restored = pinned_root
                        .move_subdir_entry_to_child(
                            install::INCOMING_DIR,
                            &aside_for_block,
                            &id_for_block,
                        )
                        .is_ok();
                    let msg = if restored {
                        "That plugin changed while it was being fetched; try again".to_string()
                    } else {
                        format!(
                            "That plugin changed while it was being fetched; preserved previous copy in .incoming/{aside_for_block}"
                        )
                    };
                    return (Err(msg), pinned_root);
                }
                #[cfg(test)]
                if let Some(hook) = before_commit {
                    hook();
                }
                let res = install::install_in_pinned_with_identity(
                    &plugins_dir,
                    &pinned_root,
                    &staged,
                    &fresh,
                    None,
                );
                if res.is_ok() {
                    #[cfg(test)]
                    if let Some(hook) = after_commit {
                        hook();
                    }
                } else if pinned_root.child_missing(&id_for_block).unwrap_or(false) {
                    let _ = pinned_root.move_subdir_entry_to_child(
                        install::INCOMING_DIR,
                        &aside_for_block,
                        &id_for_block,
                    );
                }
                (res, pinned_root)
            })
            .await
            .map_err(|_| failed("Couldn't finish reinstalling the plugin"))?;
            let (_, committed_identity) = install_res.map_err(failed)?;
            let expected_sig = super::signing::SigCheck::Valid(package_for_task.key.clone());
            let record = capability::record(&package_for_task.manifest);
            let mut committed_changed_externally = false;
            let state_result = this.try_update_state_in_pinned(&pinned_root, |state| {
                let live_matches_committed = pinned_root
                    .open_child_dir(&id_owned)
                    .ok()
                    .is_some_and(|live_child| {
                        pinned_dir_matches_expected(
                            &live_child,
                            &this.inner.plugins_dir.join(&id_owned),
                            &id_owned,
                            committed_identity,
                            &fresh_for_rollback,
                            &package_for_task.hash,
                            &expected_sig,
                        ) && live_child
                            .has_unexpected_dotfiles_or_empty_dirs(install::SOURCE_FILE)
                            == Ok(false)
                    });
                if !live_matches_committed {
                    committed_changed_externally = true;
                    return Err(failed(format!(
                        "Couldn't finish reinstalling {id_owned} because it changed externally (backup kept in .incoming/{aside_name})"
                    )));
                }
                state.decisions.remove(&id_owned);
                if author == Author::You && local {
                    let granted = capability::inside_sandbox(&record);
                    let permissions = granted["permissions"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|p| p.as_str().map(str::to_owned))
                        .collect();
                    state.decisions.insert(
                        id_owned.clone(),
                        Decision {
                            allowed: true,
                            author_key: Some(package_for_task.key.clone()),
                            permissions,
                            content_hash: None,
                            off: false,
                            grants: Some(granted),
                            reask: false,
                        },
                    );
                }
                Ok(())
            });
            match state_result {
                Ok(()) => {
                    install::forget_found_in_pinned(&pinned_root, &id_owned);
                    let still_committed = pinned_root
                        .open_child_dir(&id_owned)
                        .ok()
                        .is_some_and(|live_child| live_child.identity() == committed_identity);
                    if !still_committed {
                        return Err(failed(format!(
                            "Couldn't confirm reinstalling {id_owned} because it changed externally (backup kept in .incoming/{aside_name})"
                        )));
                    }
                    pinned_root.remove_subdir_entry(install::INCOMING_DIR, &aside_name);
                    Ok(committed_identity)
                }
                Err(error) if committed_changed_externally => Err(error),
                Err(error) => {
                    let has_aside = pinned_root
                        .open_child_dir(install::INCOMING_DIR)
                        .ok()
                        .and_then(|inc| inc.child_missing(&aside_name).ok())
                        == Some(false);
                    if has_aside {
                        let discard_name = format!("{id_owned}-discard-{}", crate::new_id());
                        match pinned_root.move_child_dir_to_subdir_if_identity(
                            &id_owned,
                            committed_identity,
                            install::INCOMING_DIR,
                            &discard_name,
                        ) {
                            Ok(true) => {
                                let still_unmodified = pinned_root
                                    .open_child_dir(install::INCOMING_DIR)
                                    .ok()
                                    .and_then(|inc| inc.open_child_dir(&discard_name).ok())
                                    .is_some_and(|discard_dir| {
                                        pinned_dir_matches_expected(
                                            &discard_dir,
                                            &this
                                                .inner
                                                .plugins_dir
                                                .join(install::INCOMING_DIR)
                                                .join(&discard_name),
                                            &id_owned,
                                            committed_identity,
                                            &fresh_for_rollback,
                                            &package_for_task.hash,
                                            &expected_sig,
                                        ) && discard_dir
                                            .has_unexpected_dotfiles_or_empty_dirs(
                                                install::SOURCE_FILE,
                                            )
                                            == Ok(false)
                                    });
                                if !still_unmodified {
                                    let restored_edited = pinned_root
                                        .move_subdir_entry_to_child(
                                            install::INCOMING_DIR,
                                            &discard_name,
                                            &id_owned,
                                        )
                                        .is_ok();
                                    tracing::warn!(
                                        plugin = %id_owned,
                                        backup = %aside_name,
                                        discard = %discard_name,
                                        restored_edited,
                                        "plugins: reinstall rollback preserved in-place edits and retained original backup"
                                    );
                                    return Err(failed(if restored_edited {
                                        format!(
                                            "{error}; preserved modified {id_owned} folder in place and kept previous backup in .incoming/{aside_name}"
                                        )
                                    } else {
                                        format!(
                                            "{error}; preserved modified {id_owned} folder in .incoming/{discard_name} and previous backup in .incoming/{aside_name}"
                                        )
                                    }));
                                }
                                pinned_root
                                    .remove_subdir_entry(install::INCOMING_DIR, &discard_name);
                                if pinned_root
                                    .move_subdir_entry_to_child(
                                        install::INCOMING_DIR,
                                        &aside_name,
                                        &id_owned,
                                    )
                                    .is_err()
                                {
                                    tracing::warn!(
                                        plugin = %id_owned,
                                        backup = %aside_name,
                                        "plugins: reinstall rollback skipped restoring backup because another folder now occupies the plugin name"
                                    );
                                    return Err(failed(format!(
                                        "{error}; couldn't restore the previous {id_owned} folder because it was replaced externally (backup kept in .incoming/{aside_name})"
                                    )));
                                }
                            }
                            Ok(false) => {
                                tracing::warn!(
                                    plugin = %id_owned,
                                    backup = %aside_name,
                                    "plugins: reinstall rollback preserved externally modified plugin folder and kept backup"
                                );
                                return Err(failed(format!(
                                    "{error}; couldn't roll back {id_owned} because it was replaced externally (backup kept in .incoming/{aside_name})"
                                )));
                            }
                            Err(rollback_err) => {
                                tracing::warn!(
                                    plugin = %id_owned,
                                    backup = %aside_name,
                                    error = %rollback_err,
                                    "plugins: reinstall rollback failed to move committed folder aside; keeping backup"
                                );
                                return Err(failed(format!(
                                    "{error}; couldn't roll back {id_owned} ({rollback_err}; backup kept in .incoming/{aside_name})"
                                )));
                            }
                        }
                    }
                    Err(error)
                }
            }
        })
        .await
        .map_err(|_| failed("Couldn't finish reinstalling the plugin"))??;
        self.rescan().await;
        let entry = self
            .entry(id)
            .ok_or_else(|| failed(format!("There's no plugin {id}")))?;
        let rescan_matches_committed = entry.item.hash == package.hash
            && entry.key() == Some(package.key.as_str())
            && !entry.item.source_indeterminate
            && entry.item.source.as_ref() == Some(&fresh_shown)
            && super::snapshot::PinnedRoot::open_existing(&self.inner.plugins_dir)
                .ok()
                .and_then(|root| root.open_child_dir(id).ok())
                .is_some_and(|live| live.identity() == committed_identity);
        if !rescan_matches_committed {
            return Err(failed(format!(
                "{id} changed externally before reinstall finished; check what's installed"
            )));
        }
        let change = install::grant_change(&[], &package.manifest.permissions);
        let mut reply = json!({
            "plugin": entry.item,
            "update": false,
            "added": change.added,
            "removed": change.removed,
            "waiting": matches!(entry.item.status, Status::Pending | Status::Tampered),
        });
        if let Some(diff) = &entry.item.digest_diff {
            reply["digest_diff"] = diff.clone();
        }
        RpcReply::value(&reply)
    }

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

fn pinned_dir_matches_expected(
    dir_handle: &super::snapshot::PinnedRoot,
    display_dir: &Path,
    folder: &str,
    expected_identity: super::snapshot::DirIdentity,
    expected_source: &Source,
    expected_hash: &str,
    expected_sig: &super::signing::SigCheck,
) -> bool {
    if dir_handle.identity() != expected_identity {
        return false;
    }
    let Ok(Some(src_bytes)) = dir_handle.read_file_in_root(install::SOURCE_FILE) else {
        return false;
    };
    let Ok(live_source) = serde_json::from_slice::<Source>(&src_bytes) else {
        return false;
    };
    if &live_source != expected_source {
        return false;
    }
    let inspected = super::scan::inspect_pinned(dir_handle, display_dir, folder, false);
    inspected.error.is_none()
        && inspected.hash == expected_hash
        && &inspected.sig == expected_sig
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
            let same_source = !(item.source_indeterminate && item.source.is_none())
                && item.source.as_ref() == prior_source;
            item.update = (prior_hash == Some(item.hash.as_str()) && same_source)
                .then(|| prior_update.cloned())
                .flatten();
            item.update_indeterminate = true;
            transient = true;
        }
    }
    transient
}

