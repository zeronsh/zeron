pub mod agents;
pub mod broker;
pub mod capability;
pub mod files;
pub mod guides;
pub mod install;
pub mod keys;
mod lifecycle;
pub mod manifest;
pub mod package;
pub mod reviews;
pub mod scaffold;
pub mod scan;
pub mod service;
pub mod signing;
pub mod snapshot;
pub mod status;
pub mod template_packages;
pub mod templates;
pub mod themes;
pub mod uploads;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, Instant};

use futures::StreamExt;
use futures::stream::BoxStream;
use serde::Deserialize;
use tokio::sync::{mpsc, watch};
use zeron_rpc::{RpcError, RpcReply, methods, parse_params};

use broker::{CallError, Slot, ToolAnswer, ToolBroker};
use keys::{CachedKey, KeyCache, KeyDirectory};
use manifest::MANIFEST_FILE;
use scan::{Entry, Inspected};
use signing::{SigCheck, SigningKey};
use snapshot::Retention;
use service::{Plan, Refusal, Services, reason};
use status::{Author, State, Status};

pub const PLUGINS_DIR: &str = "plugins";
pub const TEMPLATES_DIR: &str = "templates";
pub const REMOVED_DIR: &str = ".removed";
pub(super) const STATE_UNREADABLE_ERROR: &str =
    "Couldn't read your saved plugin choices; try again once the file is readable";
pub(super) const PLUGINS_ROOT_UNAVAILABLE_ERROR: &str =
    "Plugins folder is temporarily unavailable";

fn storage_file_names(id: &str) -> Vec<String> {
    let mut names: Vec<String> = ["json", "settings.json", "sqlite3", "sqlite3-wal", "sqlite3-shm"]
        .into_iter()
        .map(|end| format!("{id}.{end}"))
        .collect();
    if let Some(store_name) = Services::store_path(Path::new(""), id)
        .file_name()
        .and_then(|n| n.to_str())
    {
        names.push(store_name.to_owned());
    }
    names
}

fn close_storage_db(plugins_dir: &Path, id: &str) {
    if let Some(db) = zeron_plugin_db::path_in(&plugins_dir.join(".storage"), id) {
        zeron_plugin_db::close(&db);
    }
}

pub(crate) fn forget_storage(plugins_dir: &Path, id: &str) {
    close_storage_db(plugins_dir, id);
    let names = storage_file_names(id);
    snapshot::remove_files_in_child_dir_nofollow(plugins_dir, ".storage", &names);
}

pub(crate) fn forget_storage_in_pinned(
    plugins_dir: &Path,
    pinned_root: &snapshot::PinnedRoot,
    id: &str,
) {
    close_storage_db(plugins_dir, id);
    let names = storage_file_names(id);
    pinned_root.remove_files_in_child_dir(".storage", &names);
}

/// Take away what removing plugins left in `plugins_dir/.removed` (each is
/// moved there first, so it's gone from the list at once, then deleted).
/// Opens both `plugins_dir` and `.removed` without following symlinks or
/// junctions and deletes strictly relative to the held directory handle.
pub(crate) fn sweep_removed(plugins_dir: &Path) {
    snapshot::sweep_child_dir_nofollow(plugins_dir, REMOVED_DIR);
}
pub const MAX_SEND_BYTES: usize = 64 * 1024;
pub const MAX_CALL_BYTES: usize = 1024 * 1024;
pub const BUILTIN_AUTHOR: &str = "zeron";

fn check_real_file_typed(path: &Path) -> Result<(), zeron_update::PackageVerifyError> {
    match std::fs::symlink_metadata(path) {
        Ok(_) if zeron_update::is_real_file(path) => Ok(()),
        Ok(_) => Err(zeron_update::PackageVerifyError::Integrity(format!(
            "{} is not a real file",
            path.display()
        ))),
        Err(err) if zeron_update::is_transient_io_error(&err) => {
            Err(zeron_update::PackageVerifyError::Transient(format!(
                "{}: {err}",
                path.display()
            )))
        }
        Err(err) => Err(zeron_update::PackageVerifyError::Integrity(format!(
            "{}: {err}",
            path.display()
        ))),
    }
}

/// Recognized packaged desktop installation location for this engine binary,
/// retained independently of whether `plugins-builtin/` currently passes
/// content verification so an engine restarting inside a damaged package keeps
/// its provenance pin, enforces reserved built-in IDs, and reports
/// `builtin_integrity_failed = true` instead of appearing unregistered.
#[derive(Clone, Debug, PartialEq, Eq)]
struct BundledInstallSpec {
    resource_root: PathBuf,
    builtins_dir: PathBuf,
    os: String,
    engine_version: String,
}

/// Compile-time canonical SHA-256 digest of the packaged `apps/zgx/plugins-builtin/`
/// tree (with `apps/zgx/plugins-sdk/zeron.luau` overlaid as each plugin's
/// `zeron.luau`, excluding dot-named entries), computed by `crates/engine/build.rs`.
/// Used to authenticate `package-manifest.json` before auto-trusting built-ins.
pub(crate) const EMBEDDED_BUILTIN_PLUGINS_DIGEST: &str = env!("ZERON_BUILTIN_PLUGINS_DIGEST");
pub(super) const EMBEDDED_BUILTIN_PLUGIN_IDS: &str = env!("ZERON_BUILTIN_PLUGIN_IDS");

fn embedded_builtin_plugin_ids() -> impl Iterator<Item = String> {
    EMBEDDED_BUILTIN_PLUGIN_IDS
        .split(',')
        .filter(|id| !id.is_empty())
        .map(str::to_owned)
}

/// Compute the canonical length-prefixed SHA-256 digest over a package
/// manifest's `builtins_sha256` inventory, matching `crates/engine/build.rs`.
pub(super) fn builtins_inventory_digest(
    builtins_sha256: &std::collections::BTreeMap<String, std::collections::BTreeMap<String, String>>,
) -> String {
    use sha2::Digest as _;
    let mut hasher = sha2::Sha256::new();
    hasher.update(b"zeron-builtins-v1\n");
    for (plugin_id, files) in builtins_sha256 {
        for (rel_path, digest_hex) in files {
            let normalized = digest_hex.to_ascii_lowercase();
            hasher.update((plugin_id.len() as u64).to_le_bytes());
            hasher.update(plugin_id.as_bytes());
            hasher.update((rel_path.len() as u64).to_le_bytes());
            hasher.update(rel_path.as_bytes());
            hasher.update((normalized.len() as u64).to_le_bytes());
            hasher.update(normalized.as_bytes());
        }
    }
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let digest = hasher.finalize();
    let mut out = String::with_capacity(64);
    for b in digest {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

/// Validate a packaged desktop resource root (`Contents/Resources`,
/// `beta/<version>`, or Linux package root) and return its verified
/// [`BuiltinRoot`] with its real directory identity, exact built-in allowlist,
/// per-plugin file inventory, and pinned SHA-256 digests from
/// `package-manifest.json`.
///
/// Authenticates the manifest's `builtins_sha256` inventory against the
/// compile-time [`EMBEDDED_BUILTIN_PLUGINS_DIGEST`] baked into the engine
/// binary before trusting any built-in plugin, then enforces per-file digest
/// verification and fails closed on any mismatch.
///
/// Returns a typed [`zeron_update::PackageVerifyError`] distinguishing
/// confirmed tampering/corruption from transient OS read errors (e.g. Windows
/// sharing violations or temporary permission locks).
fn verify_packaged_builtin_package(
    resource_root: &Path,
    os: &str,
    engine_version: &str,
) -> Result<BuiltinRoot, zeron_update::PackageVerifyError> {
    packaged_layout_matches_typed(resource_root, os, engine_version)?;
    let Some(manifest) = zeron_update::verify_packaged_resources(
        resource_root,
        zeron_update::ManifestPolicy::Required,
    )?
    else {
        return Err(zeron_update::PackageVerifyError::Integrity(format!(
            "missing required {}",
            zeron_update::PACKAGE_MANIFEST_FILE
        )));
    };
    if manifest.engine_version.trim() != engine_version {
        return Err(zeron_update::PackageVerifyError::Integrity(format!(
            "package manifest engine_version {:?} does not match {engine_version:?}",
            manifest.engine_version.trim()
        )));
    }
    if EMBEDDED_BUILTIN_PLUGINS_DIGEST.is_empty() {
        return Err(zeron_update::PackageVerifyError::Integrity(
            "engine binary lacks embedded built-in plugins digest".into(),
        ));
    }
    let manifest_builtins_digest = builtins_inventory_digest(&manifest.builtins_sha256);
    if manifest_builtins_digest != EMBEDDED_BUILTIN_PLUGINS_DIGEST {
        return Err(zeron_update::PackageVerifyError::Integrity(format!(
            "package manifest built-ins digest {manifest_builtins_digest} does not match embedded engine digest"
        )));
    }
    let candidate = resource_root.join("plugins-builtin");
    let canonical_root = std::fs::canonicalize(resource_root).map_err(|e| {
        if zeron_update::is_transient_io_error(&e) {
            zeron_update::PackageVerifyError::Transient(e.to_string())
        } else {
            zeron_update::PackageVerifyError::Integrity(e.to_string())
        }
    })?;
    let canonical_candidate = std::fs::canonicalize(&candidate).map_err(|e| {
        if zeron_update::is_transient_io_error(&e) {
            zeron_update::PackageVerifyError::Transient(e.to_string())
        } else {
            zeron_update::PackageVerifyError::Integrity(e.to_string())
        }
    })?;
    if !canonical_candidate.starts_with(&canonical_root) {
        return Err(zeron_update::PackageVerifyError::Integrity(
            "plugins-builtin escapes packaged resource root".into(),
        ));
    }
    let dir_identity = snapshot::dir_identity_nofollow(&candidate).map_err(|e| {
        if zeron_update::is_transient_io_error(&e) {
            zeron_update::PackageVerifyError::Transient(e.to_string())
        } else {
            zeron_update::PackageVerifyError::Integrity(e.to_string())
        }
    })?;
    let allowlist: HashSet<String> = manifest.builtins.keys().cloned().collect();
    let expected_files: std::collections::BTreeMap<String, std::collections::BTreeSet<String>> =
        manifest
            .builtins
            .into_iter()
            .map(|(id, files)| {
                let non_manifest = files
                    .into_iter()
                    .filter(|rel| rel != manifest::MANIFEST_FILE)
                    .collect();
                (id, non_manifest)
            })
            .collect();
    let mut expected_digests = std::collections::BTreeMap::new();
    for (id, digest_map) in manifest.builtins_sha256 {
        let manifest_sha = digest_map
            .get(manifest::MANIFEST_FILE)
            .cloned()
            .ok_or_else(|| {
                zeron_update::PackageVerifyError::Integrity(format!(
                    "package manifest missing digest for {id}/{}",
                    manifest::MANIFEST_FILE
                ))
            })?;
        let file_hashes: signing::FileHashes = digest_map
            .into_iter()
            .filter(|(rel, _)| rel != manifest::MANIFEST_FILE)
            .collect();
        expected_digests.insert(id, (manifest_sha, file_hashes));
    }
    Ok(BuiltinRoot {
        dir: candidate,
        packaged: Some(PackagedBuiltinSpec {
            resource_root: resource_root.to_path_buf(),
            os: os.to_owned(),
            engine_version: engine_version.to_owned(),
            dir_identity,
            allowlist,
            expected_files: Some(expected_files),
            expected_digests,
        }),
    })
}

/// Detect whether `exe` (already canonicalized) belongs to a recognized
/// packaged desktop installation layout, purely from structural executable
/// path and sibling desktop launcher markers — WITHOUT requiring
/// `package-manifest.json`, `Info.plist`, or `plugins-builtin/` to be intact
/// or match `engine_version`. That way an engine starting inside a damaged or
/// mismatched package is never misclassified as a standalone engine.
fn detect_bundled_install_for(
    exe: &Path,
    os: &str,
    engine_version: &str,
) -> Option<BundledInstallSpec> {
    match os {
        "macos" => {
            if exe.file_name()?.to_str()? != "Zeron Engine" {
                return None;
            }
            let macos = exe.parent()?;
            if macos.file_name()?.to_str()? != "MacOS" {
                return None;
            }
            let contents = macos.parent()?;
            if contents.file_name()?.to_str()? != "Contents" {
                return None;
            }
            let bundle = contents.parent()?;
            if !bundle.extension().is_some_and(|e| e == "app") {
                return None;
            }
            if !zeron_update::is_real_file(&macos.join("zeron")) {
                return None;
            }
            let resource_root = contents.join("Resources");
            Some(BundledInstallSpec {
                builtins_dir: resource_root.join("plugins-builtin"),
                resource_root,
                os: os.to_owned(),
                engine_version: engine_version.to_owned(),
            })
        }
        "windows" => {
            if !exe.file_name()?.eq_ignore_ascii_case("zeron.exe") {
                return None;
            }
            let engine_dir = exe.parent()?;
            if !engine_dir.file_name()?.eq_ignore_ascii_case("engine") {
                return None;
            }
            let version_dir = engine_dir.parent()?;
            let _ = version_dir.file_name()?.to_str()?;
            let beta_dir = version_dir.parent()?;
            if !beta_dir.file_name()?.eq_ignore_ascii_case("beta") {
                return None;
            }
            let install_dir = beta_dir.parent()?;
            if !zeron_update::is_real_file(&install_dir.join("zeron.exe"))
                || !zeron_update::is_real_file(&install_dir.join("zeron-update.json"))
            {
                return None;
            }
            Some(BundledInstallSpec {
                builtins_dir: version_dir.join("plugins-builtin"),
                resource_root: version_dir.to_path_buf(),
                os: os.to_owned(),
                engine_version: engine_version.to_owned(),
            })
        }
        _ => {
            if exe.file_name()?.to_str()? != "zeron-engine" {
                return None;
            }
            let dir = exe.parent()?;
            let has_explicit_marker = zeron_update::is_real_file(&dir.join("zgx-package"));
            let has_desktop_markers = zeron_update::is_real_file(&dir.join("zeron"))
                && zeron_update::is_real_file(&dir.join("zeron.desktop"));
            // Distinguish zgx Linux desktop packages from legacy (non-zgx)
            // Linux packages built without `ZGX_VERSION`, which also ship
            // `zeron`, `zeron-engine`, and `zeron.desktop` but no zgx assets.
            // The explicit `zgx-package` marker establishes a packaged zgx
            // layout even if `zeron` or `zeron.desktop` was removed, letting
            // `packaged_layout_matches_typed` report the missing file as an
            // integrity failure rather than falling back to non-packaged mode.
            let has_zgx_assets = dir.join("ui").exists()
                || dir.join("plugins-builtin").exists()
                || dir.join(zeron_update::PACKAGE_MANIFEST_FILE).exists();
            if !(has_explicit_marker || (has_desktop_markers && has_zgx_assets)) {
                return None;
            }
            Some(BundledInstallSpec {
                builtins_dir: dir.join("plugins-builtin"),
                resource_root: dir.to_path_buf(),
                os: os.to_owned(),
                engine_version: engine_version.to_owned(),
            })
        }
    }
}

/// Zeron's own packaged plugins folder + exact allowlist beside this engine
/// binary, ONLY when `exe` (already canonicalized) belongs to a recognized
/// desktop package of a matching version whose `package-manifest.json` and
/// SHA-256 digests pass verification.
#[cfg(test)]
fn bundled_builtin_package_for(
    exe: &Path,
    os: &str,
    engine_version: &str,
) -> Option<BuiltinRoot> {
    let install = detect_bundled_install_for(exe, os, engine_version)?;
    verify_packaged_builtin_package(&install.resource_root, &install.os, &install.engine_version)
        .ok()
}

#[cfg(test)]
fn bundled_builtin_dir_for(exe: &Path, os: &str, engine_version: &str) -> Option<PathBuf> {
    bundled_builtin_package_for(exe, os, engine_version).map(|root| root.dir)
}

fn packaged_layout_matches_typed(
    resource_root: &Path,
    os: &str,
    engine_version: &str,
) -> Result<(), zeron_update::PackageVerifyError> {
    match os {
        "macos" => {
            let Some("Resources") = resource_root.file_name().and_then(|n| n.to_str()) else {
                return Err(zeron_update::PackageVerifyError::Integrity(
                    "macOS resource root must be Contents/Resources".into(),
                ));
            };
            let Some(contents) = resource_root.parent() else {
                return Err(zeron_update::PackageVerifyError::Integrity(
                    "macOS resource root has no Contents parent".into(),
                ));
            };
            if contents.file_name().and_then(|n| n.to_str()) != Some("Contents") {
                return Err(zeron_update::PackageVerifyError::Integrity(
                    "macOS resource root parent must be Contents".into(),
                ));
            }
            let Some(bundle) = contents.parent() else {
                return Err(zeron_update::PackageVerifyError::Integrity(
                    "macOS Contents has no .app bundle".into(),
                ));
            };
            if !bundle.extension().is_some_and(|e| e == "app") {
                return Err(zeron_update::PackageVerifyError::Integrity(
                    "macOS bundle must end in .app".into(),
                ));
            }
            check_real_file_typed(&contents.join("MacOS").join("zeron"))?;
            match zeron_update::bundle_engine_version_checked(bundle)? {
                Some(ver) if ver.trim() == engine_version => Ok(()),
                _ => Err(zeron_update::PackageVerifyError::Integrity(
                    "macOS Info.plist engine version does not match".into(),
                )),
            }
        }
        "windows" => {
            let Some(beta_dir) = resource_root.parent() else {
                return Err(zeron_update::PackageVerifyError::Integrity(
                    "Windows version folder has no beta parent".into(),
                ));
            };
            if !beta_dir
                .file_name()
                .is_some_and(|n| n.eq_ignore_ascii_case("beta"))
            {
                return Err(zeron_update::PackageVerifyError::Integrity(
                    "Windows resource root parent must be beta".into(),
                ));
            }
            let Some(install_dir) = beta_dir.parent() else {
                return Err(zeron_update::PackageVerifyError::Integrity(
                    "Windows beta folder has no install root".into(),
                ));
            };
            check_real_file_typed(&install_dir.join("zeron.exe"))?;
            check_real_file_typed(&install_dir.join("zeron-update.json"))?;
            check_real_file_typed(&resource_root.join("engine").join("zeron.exe"))?;
            Ok(())
        }
        _ => {
            check_real_file_typed(&resource_root.join("zeron"))?;
            check_real_file_typed(&resource_root.join("zeron.desktop"))?;
            check_real_file_typed(&resource_root.join("zeron-engine"))?;
            Ok(())
        }
    }
}

/// Validate a `SetBuiltinPlugins` registration request.
///
/// - Always requires an absolute real directory (never a symlink/junction).
/// - Development roots (`dev_mode: true`) are accepted ONLY when `allow_dev`
///   is true (debug/test builds — never in release binaries).
/// - When this engine binary itself belongs to a recognized desktop package
///   (`bundled_install == Some(install)`), packaged registration MUST target
///   that installation's `plugins-builtin` directory (even if the package was
///   already damaged at engine startup, so a damaged packaged engine can never
///   be redirected to a lookalike directory elsewhere). When `bundled_package`
///   was verified at startup, registration also enforces the startup-pinned
///   directory identity and digests.
/// - Packaged roots (`dev_mode: false`, the only mode accepted by release
///   engines) must match the exact platform desktop package layout AND pass
///   strict `package-manifest.json` + SHA-256 digest + `engine_version`
///   verification.
/// Environment opt-in that allows an unpackaged (non-bundled) engine built in
/// release mode to register a development built-in plugins folder (`dev: true`).
/// Packaged engines (`bundled_install.is_some()`) always remain verified-only.
pub(crate) const DEV_BUILTIN_PLUGINS_ENV: &str = "ZERON_DEV_BUILTIN_PLUGINS";

fn allow_dev_builtin_registration(
    debug_or_test: bool,
    env_opt_in: Option<&str>,
    bundled_install: Option<&BundledInstallSpec>,
) -> bool {
    if bundled_install.is_some() {
        return false;
    }
    debug_or_test || matches!(env_opt_in, Some("1" | "true" | "TRUE"))
}

fn resolve_builtin_registration(
    dir: &Path,
    dev_mode: bool,
    allow_dev: bool,
    os: &str,
    engine_version: &str,
    bundled_install: Option<&BundledInstallSpec>,
    bundled_package: Option<&BuiltinRoot>,
    existing_packaged: Option<&PackagedBuiltinSpec>,
) -> Result<BuiltinRoot, String> {
    if !dir.is_absolute() || !zeron_update::is_real_dir(dir) {
        return Err("Zeron's own plugins: that isn't a real folder".into());
    }
    if dev_mode {
        if !allow_dev || bundled_install.is_some() {
            return Err("Zeron's own plugins: development folders aren't allowed in release builds".into());
        }
        return Ok(BuiltinRoot {
            dir: dir.to_path_buf(),
            packaged: None,
        });
    }
    if let Some(own) = bundled_package
        && let Some(own_spec) = own.packaged.as_ref()
    {
        let same_dir = snapshot::dir_identity_nofollow(dir)
            .ok()
            .is_some_and(|id| id == own_spec.dir_identity);
        if !same_dir {
            return Err(
                "Zeron's own plugins: packaged folder doesn't match this engine's installation"
                    .into(),
            );
        }
        let reverified = verify_packaged_builtin_package(
            &own_spec.resource_root,
            &own_spec.os,
            &own_spec.engine_version,
        )
        .map_err(|_| {
            "Zeron's own plugins: packaged resources failed integrity verification".to_string()
        })?;
        if reverified.packaged.as_ref() != Some(own_spec) {
            return Err("Zeron's own plugins: packaged resources failed integrity verification".into());
        }
        return Ok(own.clone());
    }
    if let Some(install) = bundled_install {
        let same_install = std::fs::canonicalize(dir)
            .ok()
            .zip(std::fs::canonicalize(&install.builtins_dir).ok())
            .is_some_and(|(a, b)| a == b);
        if !same_install {
            return Err(
                "Zeron's own plugins: packaged folder doesn't match this engine's installation"
                    .into(),
            );
        }
        let verified = verify_packaged_builtin_package(
            &install.resource_root,
            &install.os,
            &install.engine_version,
        )
        .map_err(|_| {
            "Zeron's own plugins: packaged resources failed integrity verification".to_string()
        })?;
        if let (Some(prev), Some(next)) = (existing_packaged, verified.packaged.as_ref())
            && next != prev
        {
            return Err("Zeron's own plugins: packaged resources changed after registration".into());
        }
        return Ok(verified);
    }
    let dir_name = dir.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let name_ok = if os == "windows" {
        dir_name.eq_ignore_ascii_case("plugins-builtin")
    } else {
        dir_name == "plugins-builtin"
    };
    if !name_ok {
        return Err("Zeron's own plugins: packaged folder must be plugins-builtin".into());
    }
    let resource_root = dir
        .parent()
        .ok_or_else(|| "Zeron's own plugins: packaged folder has no resource root".to_string())?;
    match zeron_update::read_package_manifest_checked(resource_root) {
        Ok(Some(_)) => {}
        Ok(None) | Err(_) => {
            return Err("Zeron's own plugins: package manifest is missing or invalid".into());
        }
    }
    let verified = verify_packaged_builtin_package(resource_root, os, engine_version).map_err(
        |_| {
            "Zeron's own plugins: packaged resources don't match this engine version or inventory"
                .to_string()
        },
    )?;
    if let (Some(prev), Some(next)) = (existing_packaged, verified.packaged.as_ref())
        && (next.dir_identity == prev.dir_identity || next.resource_root == prev.resource_root)
        && next != prev
    {
        return Err("Zeron's own plugins: packaged resources changed after registration".into());
    }
    Ok(verified)
}

fn discover_bundled_install() -> (Option<BundledInstallSpec>, Option<BuiltinRoot>) {
    let Ok(exe) = std::env::current_exe() else {
        return (None, None);
    };
    let Ok(canonical) = std::fs::canonicalize(&exe) else {
        return (None, None);
    };
    let Some(install) = detect_bundled_install_for(
        &canonical,
        std::env::consts::OS,
        zeron_update::current_version(),
    ) else {
        return (None, None);
    };
    let verified = verify_packaged_builtin_package(
        &install.resource_root,
        &install.os,
        &install.engine_version,
    )
    .ok();
    (Some(install), verified)
}
/// How often this device looks for signing keys added on the account's
/// other devices, and rescans so authors looked up longer ago than
/// `keys::CACHE_TTL_SECS` are looked up again (a key revoked elsewhere
/// stops counting within the hour).
const NEW_KEYS_EVERY: Duration = Duration::from_secs(15 * 60);
const OWN_KEY_CHECK_APART: Duration = Duration::from_secs(5);
const KEYS_RETRY: Duration = Duration::from_secs(30);

const RESCAN_DEBOUNCE: Duration = Duration::from_millis(200);
const RESIGN_DEBOUNCE: Duration = Duration::from_millis(300);
const LOOKUP_RETRY: Duration = Duration::from_secs(5 * 60);
const LOOKUP_NOW_TIMEOUT: Duration = Duration::from_secs(5);
const DELIVER_TIMEOUT: Duration = Duration::from_secs(15);
const WATCH_FOR: Duration = Duration::from_secs(10 * 60);
const WATCH_RENEW: Duration = Duration::from_secs(4 * 60);
const LINK_SLACK: Duration = Duration::from_secs(10);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

fn failed(message: impl Into<String>) -> RpcError {
    RpcError::Failed(message.into())
}

fn now_secs() -> i64 {
    chrono::Utc::now().timestamp()
}

pub fn handles(method: &str) -> bool {
    matches!(
        method,
        methods::LIST_PLUGINS
            | methods::WATCH_PLUGINS
            | methods::DECIDE_PLUGIN
            | methods::REVIEW_PLUGIN
            | methods::REVIEW_TEMPLATE
            | methods::SET_PLUGIN_OFF
            | methods::SET_BUILTIN_PLUGINS
            | methods::REMOVE_PLUGIN
            | methods::NEW_PLUGIN
            | methods::SIGN_PLUGIN
            | methods::VERIFY_PLUGIN
            | methods::LIST_PLUGIN_TOOLS
            | methods::WATCH_PLUGIN_TOOLS
            | methods::CALL_PLUGIN_TOOL
            | methods::SERVE_PLUGIN_TOOLS
            | methods::PLUGIN_TOOL_RESULT
            | methods::PLUGIN_SEND
            | methods::PLUGIN_DELIVER
            | methods::CALL_PLUGIN_SERVICE
            | methods::SERVE_PLUGIN_CALL
            | methods::PLUGIN_AGENTS
            | methods::SERVE_PLUGIN_AGENTS
            | methods::WATCH_PLUGIN_CHANNEL
            | methods::PLUGIN_SIGNING_KEY
            | methods::CHECK_PLUGIN_KEY
            | methods::LIST_TEMPLATES
            | methods::CREATE_TEMPLATE
            | methods::USE_TEMPLATE
            | methods::TEMPLATE_STATUS
            | methods::DELETE_TEMPLATE
            | methods::EXPORT_TEMPLATE
            | methods::IMPORT_TEMPLATE
            | methods::DECIDE_TEMPLATE
            | methods::CHECK_TEMPLATE_UPDATES
            | methods::UPDATE_TEMPLATE
            | methods::DESCRIBE_APP
            | methods::DESCRIBE_ELEMENTS
            | methods::PLUGIN_STATUS
            | methods::WATCH_THEMES
    ) || lifecycle::handles(method)
        || themes::handles(method)
}

const STATUS_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(8);

pub const ELEMENTS_FILE: &str = ".elements.json";

type AccountFn = Arc<dyn Fn() -> Option<String> + Send + Sync>;
type NotifyFn = Arc<dyn Fn(&str, &str, &str, Option<&str>) -> String + Send + Sync>;
type FoldersFn = Arc<dyn Fn() -> Vec<String> + Send + Sync>;

enum Kick {
    Rescan,
    Paths(Vec<PathBuf>),
}

fn is_change(event: &notify::Event) -> bool {
    use notify::event::{AccessKind, AccessMode, EventKind};
    match event.kind {
        EventKind::Access(kind) => kind == AccessKind::Close(AccessMode::Write),
        _ => true,
    }
}

#[derive(Clone)]
pub struct Plugins {
    inner: Arc<Inner>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct PackagedBuiltinSpec {
    resource_root: PathBuf,
    os: String,
    engine_version: String,
    dir_identity: snapshot::DirIdentity,
    allowlist: HashSet<String>,
    /// Exact non-manifest relative file inventory per plugin ID when
    /// `package-manifest.json` was present at registration/discovery time.
    expected_files: Option<std::collections::BTreeMap<String, std::collections::BTreeSet<String>>>,
    /// Exact pinned SHA-256 digests per built-in plugin ID:
    /// `(manifest_sha256, non_manifest_file_hashes)`. Re-verified against both
    /// `package-manifest.json` and each inspected folder on every rescan.
    expected_digests: std::collections::BTreeMap<String, (String, signing::FileHashes)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct BuiltinRoot {
    dir: PathBuf,
    /// Present for every packaged desktop built-in root (`dev_mode == false`
    /// or auto-discovered). Re-verified against `dir_identity`, layout, and
    /// per-plugin inventory and SHA-256 digests on every rescan.
    packaged: Option<PackagedBuiltinSpec>,
}

/// Atomic scan result committed and read together so `ListPlugins` /
/// `WatchPlugins` never mix entries, readiness flags, key notices, or revision
/// numbers from different scans or concurrent publishers.
#[derive(Clone)]
struct ScanSnapshot {
    revision: u64,
    entries: Vec<Entry>,
    /// User plugins root pin from which `entries` were produced, stored
    /// atomically alongside `entries` so `DECIDE_PLUGIN` binds reviewed
    /// consent to the exact root that produced the entry.
    user_root_pin: Option<snapshot::RootPin>,
    /// Revocation epoch under which `entries` were authorized, stored
    /// atomically alongside `entries` so `DECIDE_PLUGIN` rejects consent if
    /// signing-key revocation advanced the epoch after the reviewed entry was
    /// produced.
    revocation_epoch: u64,
    roots_ready: (bool, bool),
    /// True when the packaged built-in root failed integrity verification on
    /// the latest scan (distinct from transient I/O errors or pre-registration
    /// startup), signalling desktop to immediately unload running built-ins.
    builtin_integrity_failed: bool,
    /// True while `.state.json` is unreadable or unparseable, signalling
    /// desktop to withhold runnable plugins (without forgetting settings) even
    /// if a root is temporarily unready.
    state_unreadable: bool,
    /// What the host says about the account's signing keys (a key added on
    /// another device, this device's revoked): `{id, kind, words}`, carried
    /// on the plugin list for the app's own strip, newest last.
    key_notices: Vec<serde_json::Value>,
}

#[derive(Debug)]
enum PinnedUserRootError {
    NotFound,
    Transient(String),
    Invalid(String),
}

impl std::fmt::Display for PinnedUserRootError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotFound => f.write_str("plugins folder not found"),
            Self::Transient(msg) | Self::Invalid(msg) => f.write_str(msg),
        }
    }
}

struct PrunedUserRoot {
    pinned: Result<(snapshot::PinnedRoot, Vec<String>), PinnedUserRootError>,
    state: State,
    state_indeterminate: bool,
    root_changed: bool,
}

struct ScanOutcome {
    entries: Vec<Entry>,
    owed: Vec<String>,
    keeps: bool,
    roots_ready: (bool, bool),
    builtin_integrity_failed: bool,
    state_unreadable: bool,
    transient_retry: bool,
    retry_epoch_before: u64,
    /// Pinned user root handle from which this scan's state, directory
    /// enumeration, inspections, and snapshots were produced; re-verified
    /// against live `plugins_dir` and `user_root_pin` before publishing.
    scanned_user_root: Option<snapshot::PinnedRoot>,
    /// Revocation epoch under which this scan's entries were authorized.
    revocation_epoch: u64,
    /// Live device revocation epoch observed right before authorizing entries
    /// in `scan_blocking`, re-checked under `snapshot` lock before publishing
    /// so a concurrent key revocation can never publish stale outside-sandbox
    /// grants to watchers.
    live_epoch_at_scan: u64,
    /// True when this scan already stripped outside-sandbox grants for a
    /// pending or unreadable revocation state.
    stripped_for_revocation: bool,
    /// True when the user plugins root changed mid-scan and this scan must be
    /// discarded without publishing entries, tools, or services.
    root_changed: bool,
}

#[derive(Default)]
struct RetryState {
    scheduled: bool,
    pending: bool,
    attempt: u32,
    epoch: u64,
}

#[derive(Default)]
struct WatchLifecycle {
    generation: u64,
    active: bool,
    user: Option<crate::fs_watch::FsWatch>,
    builtin: Option<crate::fs_watch::FsWatch>,
}

fn transient_retry_delay(attempt: u32) -> Duration {
    #[cfg(test)]
    {
        Duration::from_millis(50u64 << attempt.min(4)).min(Duration::from_secs(1))
    }
    #[cfg(not(test))]
    {
        Duration::from_secs(2u64 << attempt.min(5)).min(Duration::from_secs(60))
    }
}

#[derive(Default)]
struct RevocationEpochLedger {
    recorded: HashSet<String>,
    pending_retry: HashSet<String>,
}

impl RevocationEpochLedger {
    fn mark_pending_recorded(&mut self) {
        self.recorded.extend(self.pending_retry.drain());
    }
}

struct Inner {
    data_dir: PathBuf,
    plugins_dir: PathBuf,
    device_id: String,
    /// Fresh per-engine-instance identifier paired with monotonic
    /// `ScanSnapshot::revision` so clients reject stale out-of-order frames
    /// within one engine while accepting revision 1 after an engine restart.
    instance_id: String,
    device_name: Mutex<String>,
    workspace: Mutex<Option<crate::WorkspaceHost>>,
    /// The account's plugin switches (the workspace's `pluginSwitches`
    /// rows), for plugins whose switch is the account's.
    switches: Mutex<Option<watch::Receiver<std::collections::BTreeMap<String, bool>>>>,
    /// Whether each plugin watched by id (`Plugins::watch`) is on.
    on_watches: Mutex<HashMap<String, watch::Sender<bool>>>,
    /// `(on, disable_gen)` for each plugin watched by `Plugins::watch_state`:
    /// `disable_gen` increments on every `true -> false` transition so quick
    /// disable/re-enable flips are never coalesced away by a Tokio watch.
    on_state_watches: Mutex<HashMap<String, watch::Sender<(bool, u64)>>>,
    /// Shared synchronous gate serializing plugin switch publication with
    /// orchestration send-admission checks (`queue_gate -> switch_gate -> runs/update_lock`;
    /// `plugins.snapshot -> switch_gate -> watch::Sender`).
    switch_gate: Arc<Mutex<()>>,
    directory: Mutex<Option<Arc<dyn KeyDirectory>>>,
    can_look_up: Arc<tokio::sync::Notify>,
    #[cfg(test)]
    scans: std::sync::atomic::AtomicUsize,
    /// Optional one-shot test hook run inside `scan_blocking` immediately after
    /// `prune_state_with` releases `state_io` to deterministically test a
    /// mid-scan root replacement before inspection and publication.
    #[cfg(test)]
    scan_before_prune_hook: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    #[cfg(test)]
    scan_after_prune_hook: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    /// Optional one-shot test hook run inside `SET_PLUGIN_OFF` immediately after
    /// verifying `entry.item.status` and right before `try_update_state` takes
    /// `state_io` to deterministically test concurrent key revocation.
    #[cfg(test)]
    set_off_before_update_hook: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    /// Optional one-shot test hook run inside `auto_resign` after loading the
    /// signing key and immediately before pre-write revalidation & manifest
    /// write to deterministically test an external/concurrent key rotation.
    #[cfg(test)]
    auto_resign_before_write_hook: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    /// Test-only one-shot hook invoked in `rescan_with_guard` right before taking
    /// `self.inner.snapshot` to deterministically exercise concurrent epoch
    /// advances between `scan_blocking` and publication.
    #[cfg(test)]
    publish_before_snapshot_lock_hook: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    /// Test-only one-shot hook invoked in `sync_revocation_epoch_from_disk`
    /// after reading the epoch file and before taking `self.inner.snapshot`.
    #[cfg(test)]
    sync_epoch_before_snapshot_hook: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    /// Test-only one-shot hook invoked in `install_watch` after subscribing to
    /// `FsWatchHub` and right before checking `watch_lifecycle` to store it.
    #[cfg(test)]
    install_watch_before_store_hook: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    #[cfg(test)]
    install_before_commit_hook: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    #[cfg(test)]
    install_after_commit_hook: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    #[cfg(test)]
    reinstall_after_fetch_hook: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    #[cfg(test)]
    reinstall_before_move_aside_hook: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    account: Mutex<Option<AccountFn>>,
    links: Mutex<Option<Arc<zeron_rpc::LinkCache>>>,
    /// Serializes signing-key rotation/deletion against `auto_resign` manifest
    /// signing and pending-resign acknowledgement so an in-flight watcher
    /// signer can never overwrite a newer signature with a retired key or clear
    /// a newer revocation's work. Lock order is always `resign_io` -> `state_io` -> `state`.
    resign_io: Mutex<()>,
    /// Serializes all `.state.json` mutations and disk persistence so
    /// `update_state` and `prune_state_with` can never race on disk writes or
    /// clobber `state_dirty`. Lock order is always `state_io` -> `state`.
    state_io: Mutex<()>,
    state: Mutex<State>,
    /// Monotonic counter incremented under `state_io` on every `update_state`,
    /// allowing `prune_state_with` to re-enumerate `plugins_dir` under `state_io`
    /// if a concurrent `NewPlugin`/`InstallPlugin` mutated state after the
    /// scan's initial directory listing.
    state_gen: AtomicU64,
    /// True once `<data>/plugins/` is known to have existed; prevents
    /// `update_state`, `prune_state_with`, and `NewPlugin` from recreating an
    /// initialized user root empty if it temporarily vanishes.
    user_root_initialized: AtomicBool,
    /// Pinned OS directory handle/identity of the `<data>/plugins` root whose
    /// state is currently loaded in `state`. Retains an open directory fd on
    /// Unix so deleting the root and creating a new directory can never reuse
    /// its `(dev, ino)` while it is still trusted.
    user_root_pin: Mutex<Option<snapshot::RootPin>>,
    /// True when in-memory `state` was mutated while `<data>/plugins/` was
    /// unavailable; flushed under `state_io` via `save_in_existing_dir` once
    /// the user root enumerates cleanly again.
    state_dirty: AtomicBool,
    /// True when a `.state.json.rollback` transaction journal may still exist
    /// on disk and must be reconciled against its recorded directory identity
    /// and publication evidence before any live mutation or auto-resign.
    journal_pending: AtomicBool,
    /// Own plugin IDs whose `auto_resign` was deferred while a rollback journal
    /// or plugins root was pending/unavailable; drained on retry wakeups.
    deferred_resign: Mutex<HashSet<String>>,
    /// Acknowledged dirty plugin choices (such as a built-in off-switch toggled
    /// while an initialized root was temporarily missing) retained per root
    /// identity together with its live [`snapshot::RootPin`] (keeping an open
    /// Unix fd so inode reuse can never restore an old root's state into a new
    /// directory).
    deferred_root_states: Mutex<HashMap<snapshot::DirIdentity, (snapshot::RootPin, State)>>,
    /// Monotonic device signing-key revocation generation cached from
    /// `<data_dir>/plugin-revocation-epoch`. Never cleared once bumped; every
    /// plugins root (including offline or swapped roots returning later) must
    /// strip owned-plugin outside-sandbox grants and persist
    /// `State::revocation_epoch == revocation_epoch` before granting or
    /// re-signing.
    /// Serializes `<data_dir>/plugin-revocation-epoch` disk reads/writes with
    /// their in-memory publication under `snapshot` so an older successful read
    /// can never overwrite a newer read failure (or vice versa). Lock order is
    /// always `resign_io` -> `state_io` -> `state` -> `revocation_epoch_io` -> `snapshot`.
    revocation_epoch_io: Mutex<RevocationEpochLedger>,
    revocation_epoch: AtomicU64,
    /// True when `<data_dir>/plugin-revocation-epoch` could not be read or
    /// parsed (fail closed: strip outside-sandbox grants and refuse re-signing
    /// until readable again).
    revocation_epoch_unreadable: AtomicBool,
    /// True when a key revocation was observed but durably advancing
    /// `<data_dir>/plugin-revocation-epoch` failed (so the old key was kept for
    /// retry, outside-sandbox grants stay stripped in memory, and no root may
    /// advance its `revocation_epoch` or re-sign until epoch persistence
    /// succeeds).
    revocation_write_pending: AtomicBool,
    /// True when startup failed to read `.state.json` due to an OS I/O error
    /// (not `NotFound`). While set, migration, pruning, and state saves are
    /// deferred so an unreadable `.state.json` is never overwritten with an
    /// empty `State::default()`.
    state_unreadable: AtomicBool,
    cache: Mutex<KeyCache>,
    lookup_failed: Mutex<HashMap<String, Instant>>,
    lookups: Mutex<HashSet<String>>,
    /// Latest atomic scan result (`revision`, `entries`, `roots_ready`).
    snapshot: Mutex<ScanSnapshot>,
    /// Built-in plugin IDs learned for the current packaged installation (from
    /// verified allowlists or best-effort manifest reads during damaged startup)
    /// so repeated failed scans can never drop a reserved ID even if the
    /// manifest is subsequently removed. Replaced only by a successful
    /// authoritative built-in verification.
    reserved_builtin_ids: Mutex<HashSet<String>>,
    scanned: AtomicBool,
    list_tx: watch::Sender<serde_json::Value>,
    tools_tx: watch::Sender<serde_json::Value>,
    scan_lock: Arc<tokio::sync::Mutex<()>>,
    retention: Mutex<Retention>,
    sweep_scheduled: AtomicBool,
    /// Coalesced bounded backoff retry for scans that encountered transient
    /// filesystem/read errors (cache verification, built-in read, user root,
    /// dirty state flush, or unreadable `.state.json`).
    transient_retry: Mutex<RetryState>,
    /// Manifest bytes the auto re-sign last wrote, per id.
    written: Mutex<HashMap<String, Vec<u8>>>,
    tools: Arc<ToolBroker>,
    channel: Arc<Slot>,
    themes: Arc<Slot>,
    kick: Mutex<Option<mpsc::UnboundedSender<Kick>>>,
    tasks: Mutex<Vec<tokio::task::JoinHandle<()>>>,
    shut_down: AtomicBool,
    /// Guards both user and built-in filesystem watch subscriptions against
    /// racing with `shutdown()`: a blocking `install_watch`/`watch_builtin`
    /// job finishing after `shutdown()` drops its subscription immediately.
    watch_lifecycle: Mutex<WatchLifecycle>,
    root: Mutex<Option<PathBuf>>,
    /// Recognized packaged desktop installation location for this engine binary,
    /// retained even if the package was already damaged at startup.
    bundled_install: Option<BundledInstallSpec>,
    /// Zeron's own packaged built-in root verified from this engine binary at
    /// startup, if intact when the engine started.
    bundled_package: Option<BuiltinRoot>,
    /// Zeron's own plugins' root and exact allowlist policy, stored together
    /// under one lock and updated under `scan_lock` so root and policy never
    /// tear across concurrent registrations and scans.
    builtin_root: Mutex<Option<BuiltinRoot>>,
    services: Services,
    agents: agents::Agents,
    watchers: Mutex<HashMap<String, HashMap<String, Instant>>>,
    watching: Mutex<HashSet<(String, String)>>,
    notifier: Mutex<Option<NotifyFn>>,
    folders: Mutex<Option<FoldersFn>>,
    reviews: Mutex<reviews::Reviews>,
    uploads: Mutex<uploads::Uploads>,
    step_up: Mutex<Option<StepUpFn>>,
    new_keys: Mutex<Vec<keys::KeyRow>>,
    /// When this device's own key was last looked up on a peer's word
    /// (`CheckPluginKey`): at most every few seconds.
    own_key_checked: Mutex<Option<Instant>>,
}

type StepUpFn = Arc<dyn Fn() -> Option<String> + Send + Sync>;

enum JournalReconcile {
    Clean,
    Pending,
    RootMissing,
    Unavailable(String),
}

#[derive(Deserialize)]
struct IdParams {
    id: String,
}

#[derive(Deserialize)]
struct DecideParams {
    id: String,
    allow: bool,
    hash: String,
    #[serde(default)]
    review: Option<String>,
}

#[derive(Deserialize)]
struct ReviewParams {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    pending: Option<String>,
    hash: String,
}

#[derive(Deserialize)]
struct OffParams {
    id: String,
    off: bool,
}

#[derive(Deserialize)]
struct NewParams {
    id: String,
    name: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    permissions: Vec<String>,
}

#[derive(Deserialize)]
struct SignParams {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    review: Option<String>,
}

#[derive(Deserialize)]
struct PathParams {
    path: String,
}

#[derive(Deserialize)]
struct CallParams {
    #[serde(default, alias = "mcpName")]
    mcp_name: Option<String>,
    #[serde(default)]
    plugin: Option<String>,
    #[serde(default)]
    tool: Option<String>,
    #[serde(default)]
    args: serde_json::Value,
    #[serde(default, rename = "chatId", alias = "chat_id")]
    chat_id: Option<String>,
}

#[derive(Deserialize)]
struct ResultParams {
    #[serde(rename = "callId", alias = "call_id")]
    call_id: String,
    ok: bool,
    #[serde(default)]
    value: serde_json::Value,
    #[serde(default)]
    error: Option<String>,
}

#[derive(Deserialize)]
struct SendParams {
    plugin: String,
    to: String,
    #[serde(default)]
    data: serde_json::Value,
}

#[derive(Deserialize)]
struct DeliverParams {
    plugin: String,
    from: String,
    #[serde(default, alias = "authorKey")]
    author_key: Option<String>,
    #[serde(default)]
    data: serde_json::Value,
    #[serde(default)]
    event: Option<String>,
    #[serde(skip)]
    unverified_from: bool,
}

#[derive(Deserialize)]
struct ServiceParams {
    plugin: String,
    #[serde(default)]
    method: String,
    #[serde(default)]
    args: serde_json::Value,
    #[serde(default)]
    device: Option<String>,
    #[serde(default)]
    timeout: Option<f64>,
}

#[derive(Deserialize, serde::Serialize)]
struct ServeParams {
    plugin: String,
    #[serde(default)]
    version: String,
    #[serde(default, rename = "authorKey", alias = "author_key")]
    author_key: Option<String>,
    #[serde(default)]
    from: String,
    #[serde(default)]
    method: String,
    #[serde(default)]
    args: serde_json::Value,
    #[serde(default)]
    timeout: Option<f64>,
    #[serde(skip)]
    unverified_from: bool,
}

pub mod outcome {
    pub const DELIVERED: &str = "delivered";
    pub const NOT_INSTALLED: &str = "not_installed";
    pub const NOT_ALLOWED: &str = "not_allowed";
    pub const NOT_OPEN: &str = "not_open";
    pub const OFFLINE: &str = "offline";
    pub const TOO_BIG: &str = "too_big";
}

pub fn mcp_name(plugin: &str, tool: &str) -> String {
    format!("{plugin}__{tool}").replace('-', "_")
}

fn write_replace(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("file");
    let temp = dir.join(format!(".{name}.tmp-{}", crate::new_id()));
    let result = std::fs::write(&temp, bytes).and_then(|()| std::fs::rename(&temp, path));
    if result.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    result
}

/// Permanent monotonic generation file in `<data_dir>` incremented BEFORE
/// deleting or rotating a revoked signing key. Never deleted once bumped so
/// any offline, restarted, or later-restored plugins root whose `.state.json`
/// carries an older `revocation_epoch` must still strip outside-sandbox grants
/// on owned plugins and durably persist the updated epoch before granting or
/// re-signing.
const REVOCATION_EPOCH_FILE: &str = "plugin-revocation-epoch";

static REVOCATION_EPOCH_LOCK: Mutex<()> = Mutex::new(());

fn read_revocation_epoch_in_pinned(root: &snapshot::PinnedRoot) -> Result<u64, String> {
    match root.read_file_in_root(REVOCATION_EPOCH_FILE)? {
        None => Ok(0),
        Some(bytes) => {
            let text = std::str::from_utf8(&bytes)
                .map_err(|_| format!("invalid {REVOCATION_EPOCH_FILE}: non-UTF-8 content"))?;
            text.trim()
                .parse::<u64>()
                .map_err(|err| format!("invalid {REVOCATION_EPOCH_FILE}: {err}"))
        }
    }
}

fn read_revocation_epoch(data_dir: &Path) -> Result<u64, String> {
    match snapshot::PinnedRoot::open_existing(data_dir) {
        Ok(root) => read_revocation_epoch_in_pinned(&root),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(0),
        Err(err) => Err(err.to_string()),
    }
}

/// Durably increment `<data_dir>/plugin-revocation-epoch` through a single
/// nofollow pinned handle (synced file + Unix directory barrier) as a mandatory
/// prerequisite BEFORE deleting or rotating a revoked signing key.
pub(super) fn record_key_revocation_epoch(data_dir: &Path) -> Result<u64, String> {
    let _held = lock(&REVOCATION_EPOCH_LOCK);
    std::fs::create_dir_all(data_dir).map_err(|err| err.to_string())?;
    let root = snapshot::PinnedRoot::open_existing(data_dir).map_err(|err| err.to_string())?;
    let current = read_revocation_epoch_in_pinned(&root)?;
    let next = current
        .checked_add(1)
        .ok_or_else(|| "revocation epoch overflow".to_string())?;
    root.write_private_in_root(REVOCATION_EPOCH_FILE, format!("{next}\n").as_bytes())?;
    Ok(next)
}

/// Strip outside-sandbox grants from a published owned plugin entry so desktop
/// watchers and engine permission readers withdraw host-escaping capabilities
/// immediately at a signing-key revocation boundary.
fn strip_own_outside_sandbox_from_entry(entry: &mut Entry) -> bool {
    if entry.item.builtin || !(entry.item.own || entry.item.author == Author::You) {
        return false;
    }
    let asks_outside = entry
        .item
        .permissions
        .iter()
        .any(|p| capability::OUTSIDE_SANDBOX.contains(&p.as_str()));
    let allows_outside = entry
        .item
        .allowed
        .iter()
        .any(|p| capability::OUTSIDE_SANDBOX.contains(&p.as_str()));
    if !asks_outside && !allows_outside {
        return false;
    }
    let mut changed = false;
    if allows_outside {
        entry
            .item
            .allowed
            .retain(|p| !capability::OUTSIDE_SANDBOX.contains(&p.as_str()));
        changed = true;
    }
    for perm in &entry.item.permissions {
        if capability::OUTSIDE_SANDBOX.contains(&perm.as_str())
            && !entry.item.ask.iter().any(|a| a == perm)
        {
            entry.item.ask.push(perm.clone());
            changed = true;
        }
    }
    if entry.item.status == Status::On {
        entry.item.status = Status::Pending;
        changed = true;
    }
    if entry.item.snapshot.take().is_some() {
        changed = true;
    }
    changed
}

/// Strip outside-sandbox permissions from every owned plugin's saved decision
/// so revoked-key rotation always requires fresh consent for host-escaping powers.
fn strip_own_outside_sandbox(state: &mut State) -> bool {
    let mut changed = false;
    let own: Vec<String> = state.own.iter().cloned().collect();
    for id in own {
        if let Some(d) = state.decisions.get_mut(&id) {
            let inside = capability::inside_sandbox(&d.allowed_record());
            let had_outside = d
                .permissions
                .iter()
                .any(|p| capability::OUTSIDE_SANDBOX.contains(&p.as_str()));
            if had_outside || d.grants.as_ref() != Some(&inside) {
                d.permissions
                    .retain(|p| !capability::OUTSIDE_SANDBOX.contains(&p.as_str()));
                d.grants = Some(inside);
                changed = true;
            }
        }
    }
    changed
}

/// Collect owned plugin IDs that must be queued into `deferred_resign` on
/// startup OR on the first successful reload after an unreadable state/root:
/// includes durably persisted `state.pending_resign`, all `state.own` when the
/// root lags the device revocation epoch (or the signing key is missing/unreadable
/// after a revocation), and any owned plugin whose manifest on disk still
/// carries a valid signature from a previous key (`SigCheck::Valid(k != own_key)`).
fn collect_stale_own_resigns(
    data_dir: &Path,
    plugins_dir: &Path,
    state: &State,
    root_pin: Option<&snapshot::RootPin>,
    revocation_epoch: u64,
    reset_needed: bool,
) -> HashSet<String> {
    let mut pending: HashSet<String> = state
        .pending_resign
        .iter()
        .filter(|id| state.own.contains(*id))
        .cloned()
        .collect();
    if reset_needed {
        pending.extend(state.own.iter().cloned());
        return pending;
    }
    if state.own.is_empty() {
        return pending;
    }
    match signing::load_key_checked(data_dir) {
        Ok(Some(own_signing_key)) => {
            let own_key = own_signing_key.public();
            if let Some(root_pin) = root_pin
                && let Ok(pinned) = snapshot::PinnedRoot::open_existing(plugins_dir)
                && pinned.matches_current_pin(root_pin, status::STATE_FILE)
            {
                for id in &state.own {
                    if pending.contains(id) {
                        continue;
                    }
                    match pinned.open_child_dir(id) {
                        Ok(child) => {
                            let inspected =
                                scan::inspect_pinned(&child, &plugins_dir.join(id), id, true);
                            if matches!(&inspected.sig, SigCheck::Valid(key) if key != &own_key)
                                || (inspected.transient_io && revocation_epoch > 0)
                            {
                                pending.insert(id.clone());
                            }
                        }
                        Err(snapshot::OpenChildDirError::Io(_)) => {
                            if revocation_epoch > 0 {
                                pending.insert(id.clone());
                            }
                        }
                        Err(_) => {}
                    }
                }
            } else if revocation_epoch > 0 {
                pending.extend(state.own.iter().cloned());
            }
        }
        // Key missing (e.g. crash between revocation key deletion and
        // replacement creation) or transiently unreadable after revocation:
        // keep retrying owned plugins until a usable replacement key exists.
        Ok(None) | Err(_) if revocation_epoch > 0 => {
            pending.extend(state.own.iter().cloned());
        }
        Ok(None) | Err(_) => {}
    }
    pending
}

/// Classification of errors from [`sign_folder_in_pinned_dir`] so `auto_resign`
/// keeps the plugin ID in `deferred_resign` and schedules retry on transient
/// file-level sharing/I/O failures while dropping malformed/broken manifests.
enum SignPinnedError {
    Transient(String),
    Permanent(String),
}

impl std::fmt::Display for SignPinnedError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Transient(msg) | Self::Permanent(msg) => f.write_str(msg),
        }
    }
}

/// Sign an already-opened, root-bound plugin directory handle with `key`
/// without reopening any path component (eliminating root-swap TOCTOU between
/// ownership reconciliation and manifest replacement).
fn sign_folder_in_pinned_dir(
    dir: &snapshot::PinnedRoot,
    key: &SigningKey,
) -> Result<Option<Vec<u8>>, SignPinnedError> {
    let (manifest_bytes, files) = dir.read_plugin_for_signing().map_err(|err| match err {
        snapshot::CacheVerifyError::Transient(msg) => SignPinnedError::Transient(msg),
        snapshot::CacheVerifyError::Invalid(msg) => SignPinnedError::Permanent(msg),
    })?;
    let manifest = manifest::Manifest::parse(&manifest_bytes).map_err(SignPinnedError::Permanent)?;
    if let Some(problem) = manifest.problem() {
        return Err(SignPinnedError::Permanent(problem.to_owned()));
    }
    if !manifest.id.is_empty()
        && let Err(error) = manifest::check_id(&manifest.id)
    {
        return Err(SignPinnedError::Permanent(error));
    }
    if signing::check(&manifest, &files) == SigCheck::Valid(key.public()) {
        return Ok(None);
    }
    let bytes = signing::pretty(&key.sign_manifest(&manifest.raw, &files));
    dir.write_regular_in_root_io(MANIFEST_FILE, &bytes)
        .map_err(|err| {
            let msg = format!("Couldn't write its zeron-plugin.json: {err}");
            if zeron_update::is_transient_io_error(&err) {
                SignPinnedError::Transient(msg)
            } else {
                SignPinnedError::Permanent(msg)
            }
        })?;
    Ok(Some(bytes))
}

/// Sign the plugin folder `dir` with `key` (its manifest rewritten in place).
/// Returns the bytes written, or `None` when it was signed by `key` already.
fn sign_folder(dir: &Path, key: &SigningKey) -> Result<Option<Vec<u8>>, String> {
    let inspected = scan::inspect(dir, false);
    let Some(manifest) = inspected.manifest.as_ref() else {
        return Err(inspected.error.unwrap_or_else(|| "It can't be read".into()));
    };
    if let Some(problem) = manifest.problem() {
        return Err(problem.to_owned());
    }
    if inspected.hash.is_empty() {
        return Err(inspected
            .error
            .unwrap_or_else(|| "Its files can't be read".into()));
    }
    if inspected.sig == SigCheck::Valid(key.public()) {
        return Ok(None);
    }
    let bytes = signing::pretty(&key.sign_manifest(&manifest.raw, &inspected.files));
    write_replace(&dir.join(MANIFEST_FILE), &bytes)
        .map_err(|_| "Couldn't write its zeron-plugin.json".to_string())?;
    Ok(Some(bytes))
}

/// Whether plugin `id` is on, from the last scan and the account's
/// switches (`Plugins::is_on`).
fn on_now(entries: &[Entry], switches: &std::collections::BTreeMap<String, bool>, id: &str) -> bool {
    // Zeron's own first: a folder of yours under its id is broken anyway.
    let entry = entries
        .iter()
        .find(|e| e.item.id == id && e.item.builtin)
        .or_else(|| entries.iter().find(|e| e.item.id == id));
    match entry {
        // The account's switch as it is now, not as the last scan read it.
        Some(e) if e.item.builtin && e.item.scope.is_some() && e.item.status != Status::Broken => {
            switches.get(id).copied().unwrap_or(!e.item.default_off)
        }
        Some(e) => e.item.status == Status::On,
        None => switches.get(id).copied().unwrap_or(false),
    }
}

/// On Windows, best-effort upgrade a legacy `.state.json` (written by an older
/// build without `root_id`) by stamping a fresh cryptographic `root_id` through
/// the verified pinned directory handle so the root transitions immediately
/// from content-hash provenance to `Token(root_id)` (allowing deferred-state
/// continuity and defeating Windows file-ID reuse). On read-only directories or
/// if the directory changed concurrently, leaves `state` and `root_pin`
/// untouched. No-op on Unix, where `RootPin` retains an open `OwnedFd`.
fn maybe_stamp_legacy_windows_root_id(
    plugins_dir: &Path,
    state: &mut State,
    root_pin: &mut snapshot::RootPin,
) {
    #[cfg(not(windows))]
    {
        let _ = (plugins_dir, state, root_pin);
    }
    #[cfg(windows)]
    {
        if !root_pin.is_legacy_unstamped() || state.root_id.is_some() {
            return;
        }
        let Ok(pinned) = snapshot::PinnedRoot::open_existing(plugins_dir) else {
            return;
        };
        if !pinned.matches_pin_for_write(root_pin, status::STATE_FILE) {
            return;
        }
        let token = crate::new_id();
        state.root_id = Some(token.clone());
        let bytes = serde_json::to_vec_pretty(&*state).unwrap_or_default();
        if pinned
            .write_private_in_root(status::STATE_FILE, &bytes)
            .is_ok()
        {
            *root_pin = pinned.pin().with_state_provenance(true, Some(&token));
        } else {
            state.root_id = None;
        }
    }
}

impl Plugins {
    pub fn new(data_dir: &Path, device_id: &str) -> Self {
        Self::with_services(data_dir, device_id, service::Config::default())
    }

    pub fn with_services(data_dir: &Path, device_id: &str, config: service::Config) -> Self {
        let (bundled_install, bundled_package) = discover_bundled_install();
        Self::with_services_and_install(data_dir, device_id, config, bundled_install, bundled_package)
    }

    #[cfg(test)]
    fn with_discovered_exe(
        data_dir: &Path,
        device_id: &str,
        exe: &Path,
        os: &str,
        engine_version: &str,
    ) -> Self {
        let install = detect_bundled_install_for(exe, os, engine_version);
        let verified = install.as_ref().and_then(|spec| {
            verify_packaged_builtin_package(&spec.resource_root, &spec.os, &spec.engine_version)
                .ok()
        });
        Self::with_services_and_install(
            data_dir,
            device_id,
            service::Config::default(),
            install,
            verified,
        )
    }

    fn with_services_and_install(
        data_dir: &Path,
        device_id: &str,
        config: service::Config,
        bundled_install: Option<BundledInstallSpec>,
        bundled_package: Option<BuiltinRoot>,
    ) -> Self {
        let plugins_dir = data_dir.join(PLUGINS_DIR);
        let storage = plugins_dir.join(".storage");
        let (revocation_epoch, revocation_epoch_unreadable) = match read_revocation_epoch(data_dir)
        {
            Ok(epoch) => (epoch, false),
            Err(err) => {
                tracing::warn!(
                    error = %err,
                    "plugins: couldn't read signing-key revocation generation; failing closed"
                );
                (0, true)
            }
        };
        let (mut state, state_unreadable, state_dirty, journal_pending, mut user_root_pin) =
            match State::load_checked(&plugins_dir) {
                status::LoadState::Loaded {
                    state,
                    journal_pending,
                    had_journal: _,
                    root_pin,
                } => (
                    state,
                    false,
                    journal_pending,
                    journal_pending,
                    Some(root_pin),
                ),
                status::LoadState::RootMissing => (State::fresh(), false, false, false, None),
                status::LoadState::Unreadable(err) => {
                    tracing::warn!(
                        error = %err,
                        "plugins: couldn't read .state.json at startup; preserving existing file until readable"
                    );
                    (State::default(), true, false, false, None)
                }
            };
        if !state_unreadable
            && !journal_pending
            && let Some(pin) = user_root_pin.as_mut()
        {
            maybe_stamp_legacy_windows_root_id(&plugins_dir, &mut state, pin);
        }
        let mut initial_deferred_resign: HashSet<String> = HashSet::new();
        if !state_unreadable {
            let reset_needed = revocation_epoch_unreadable || state.revocation_epoch < revocation_epoch;
            if reset_needed {
                strip_own_outside_sandbox(&mut state);
            }
            initial_deferred_resign = collect_stale_own_resigns(
                data_dir,
                &plugins_dir,
                &state,
                user_root_pin.as_ref(),
                revocation_epoch,
                reset_needed,
            );
        }
        let cache = KeyCache::load(data_dir);
        let instance_id = crate::new_id();
        let empty = serde_json::json!({
            "instance": instance_id,
            "revision": 0,
            "dirs": {
                "plugins": plugins_dir.display().to_string(),
                "templates": data_dir.join(TEMPLATES_DIR).display().to_string(),
            },
            "roots": {
                "user": false,
                "builtin": false,
                "builtin_integrity_failed": false,
                "state_unreadable": state_unreadable,
            },
            "plugins": [],
        });
        let (list_tx, _) = watch::channel(empty);
        let (tools_tx, _) = watch::channel(serde_json::Value::Null);
        let retention = Retention::from_existing(&plugins_dir, Instant::now());
        let user_root_initialized = user_root_pin.is_some();
        let mut initial_reserved_builtins: HashSet<String> = HashSet::new();
        if let Some(spec) = bundled_package.as_ref().and_then(|r| r.packaged.as_ref()) {
            initial_reserved_builtins.extend(spec.allowlist.iter().cloned());
        } else if bundled_install.is_some() {
            initial_reserved_builtins.extend(
                zeron_update::REQUIRED_BUILTIN_PLUGINS
                    .iter()
                    .map(|id| (*id).to_owned()),
            );
            initial_reserved_builtins.extend(embedded_builtin_plugin_ids());
        }
        let plugins = Self {
            inner: Arc::new(Inner {
                data_dir: data_dir.to_path_buf(),
                plugins_dir,
                device_id: device_id.to_owned(),
                instance_id,
                device_name: Mutex::new(crate::local_device_name(device_id)),
                workspace: Mutex::new(None),
                switches: Mutex::new(None),
                on_watches: Mutex::new(HashMap::new()),
                on_state_watches: Mutex::new(HashMap::new()),
                switch_gate: Arc::new(Mutex::new(())),
                directory: Mutex::new(None),
                can_look_up: Arc::new(tokio::sync::Notify::new()),
                #[cfg(test)]
                scans: Default::default(),
                #[cfg(test)]
                scan_before_prune_hook: Mutex::new(None),
                #[cfg(test)]
                scan_after_prune_hook: Mutex::new(None),
                #[cfg(test)]
                set_off_before_update_hook: Mutex::new(None),
                #[cfg(test)]
                auto_resign_before_write_hook: Mutex::new(None),
                #[cfg(test)]
                publish_before_snapshot_lock_hook: Mutex::new(None),
                #[cfg(test)]
                sync_epoch_before_snapshot_hook: Mutex::new(None),
                #[cfg(test)]
                install_watch_before_store_hook: Mutex::new(None),
                #[cfg(test)]
                install_before_commit_hook: Mutex::new(None),
                #[cfg(test)]
                install_after_commit_hook: Mutex::new(None),
                #[cfg(test)]
                reinstall_after_fetch_hook: Mutex::new(None),
                #[cfg(test)]
                reinstall_before_move_aside_hook: Mutex::new(None),
                account: Mutex::new(None),
                links: Mutex::new(None),
                resign_io: Mutex::new(()),
                state_io: Mutex::new(()),
                state: Mutex::new(state),
                state_gen: AtomicU64::new(0),
                user_root_initialized: AtomicBool::new(user_root_initialized),
                user_root_pin: Mutex::new(user_root_pin),
                state_dirty: AtomicBool::new(state_dirty),
                journal_pending: AtomicBool::new(journal_pending),
                deferred_resign: Mutex::new(initial_deferred_resign),
                deferred_root_states: Mutex::new(HashMap::new()),
                revocation_epoch_io: Mutex::new(RevocationEpochLedger::default()),
                revocation_epoch: AtomicU64::new(revocation_epoch),
                revocation_epoch_unreadable: AtomicBool::new(revocation_epoch_unreadable),
                revocation_write_pending: AtomicBool::new(false),
                state_unreadable: AtomicBool::new(state_unreadable),
                cache: Mutex::new(cache),
                lookup_failed: Mutex::new(HashMap::new()),
                lookups: Mutex::new(HashSet::new()),
                snapshot: Mutex::new(ScanSnapshot {
                    revision: 0,
                    entries: Vec::new(),
                    user_root_pin: None,
                    revocation_epoch: 0,
                    roots_ready: (false, false),
                    builtin_integrity_failed: false,
                    state_unreadable,
                    key_notices: Vec::new(),
                }),
                reserved_builtin_ids: Mutex::new(initial_reserved_builtins),
                scanned: AtomicBool::new(false),
                list_tx,
                tools_tx,
                scan_lock: Arc::new(tokio::sync::Mutex::new(())),
                retention: Mutex::new(retention),
                sweep_scheduled: AtomicBool::new(false),
                transient_retry: Mutex::new(RetryState::default()),
                written: Mutex::new(HashMap::new()),
                reviews: Mutex::new(reviews::Reviews::default()),
                uploads: Mutex::new(uploads::Uploads::default()),
                tools: Arc::new(ToolBroker::default()),
                channel: Arc::new(Slot::default()),
                themes: Arc::new(Slot::default()),
                kick: Mutex::new(None),
                tasks: Mutex::new(Vec::new()),
                shut_down: AtomicBool::new(false),
                watch_lifecycle: Mutex::new(WatchLifecycle::default()),
                root: Mutex::new(None),
                bundled_install,
                bundled_package: bundled_package.clone(),
                builtin_root: Mutex::new(bundled_package),
                services: Services::new(&storage, config),
                agents: agents::Agents::default(),
                watchers: Mutex::new(HashMap::new()),
                watching: Mutex::new(HashSet::new()),
                notifier: Mutex::new(None),
                folders: Mutex::new(None),
                step_up: Mutex::new(None),
                new_keys: Mutex::new(Vec::new()),
                own_key_checked: Mutex::new(None),
            }),
        };
        plugins.inner.services.set_hooks(Arc::new(ServiceHooks {
            inner: Arc::downgrade(&plugins.inner),
        }));
        plugins.inner.agents.set_sink(Arc::new(AgentSink {
            inner: Arc::downgrade(&plugins.inner),
        }));
        plugins.publish_tools();
        plugins
    }

    pub fn set_notifier(
        &self,
        notify: impl Fn(&str, &str, &str, Option<&str>) -> String + Send + Sync + 'static,
    ) {
        *lock(&self.inner.notifier) = Some(Arc::new(notify));
    }

    pub fn set_folders(&self, folders: impl Fn() -> Vec<String> + Send + Sync + 'static) {
        *lock(&self.inner.folders) = Some(Arc::new(folders));
    }

    pub fn agents(&self) -> &agents::Agents {
        &self.inner.agents
    }

    pub fn follow_agents(
        &self,
        accounts: watch::Receiver<Option<zeron_proto::AgentAccountsSnapshot>>,
        sessions: watch::Receiver<Vec<zeron_proto::Session>>,
        chats: watch::Receiver<Vec<zeron_proto::Chat>>,
    ) {
        let tasks = agents::follow(&self.inner.agents, accounts, sessions, chats);
        lock(&self.inner.tasks).extend(tasks);
    }

    pub fn plugins_dir(&self) -> &Path {
        &self.inner.plugins_dir
    }

    pub fn set_directory(&self, directory: Arc<dyn KeyDirectory>) {
        *lock(&self.inner.directory) = Some(directory);
        self.inner.can_look_up.notify_one();
    }

    pub fn set_account(&self, account: impl Fn() -> Option<String> + Send + Sync + 'static) {
        *lock(&self.inner.account) = Some(Arc::new(account));
        self.inner.can_look_up.notify_one();
    }

    pub fn set_workspace(&self, workspace: crate::WorkspaceHost) {
        *lock(&self.inner.switches) = Some(workspace.watch_plugin_switches());
        *lock(&self.inner.workspace) = Some(workspace);
        self.refresh_on_watches();
    }

    // ── Is it on? (for the engine's own Rust) ───────────────────────────────

    /// Whether plugin `id` is on here: what Rust outside the plugins
    /// gates on. A plugin listed here is on when its status is (for one of
    /// Zeron's own whose switch is the account's, the account's switch, or
    /// its manifest's default while nobody chose). One whose files this
    /// engine doesn't have (a headless or Cloud engine, which never hears
    /// where Zeron's own are) follows the account's switch by id alone, and
    /// is off with none.
    pub fn is_on(&self, id: &str) -> bool {
        let switches = self.account_switches();
        let snap = lock(&self.inner.snapshot);
        on_now(&snap.entries, &switches, id)
    }

    /// [`Self::is_on`] for `id`, told every time it changes: a toggle in
    /// Settings → Plugins here, or the account's switch landing from
    /// another device.
    pub fn watch(&self, id: &str) -> watch::Receiver<bool> {
        let rx = {
            let mut watches = lock(&self.inner.on_watches);
            match watches.get(id) {
                Some(tx) => tx.subscribe(),
                None => {
                    let (tx, rx) = watch::channel(false);
                    watches.insert(id.to_owned(), tx);
                    rx
                }
            }
        };
        // (Settled after it's registered, so a change meanwhile isn't missed.)
        self.refresh_on_watches();
        rx
    }

    /// [`Self::watch`] with a monotonic `disable_gen` that bumps on every
    /// `true -> false` transition, so readers never miss a disable across a
    /// quick disable/re-enable cycle.
    pub fn watch_state(&self, id: &str) -> watch::Receiver<(bool, u64)> {
        let rx = {
            let mut watches = lock(&self.inner.on_state_watches);
            match watches.get(id) {
                Some(tx) => tx.subscribe(),
                None => {
                    let (tx, rx) = watch::channel((false, 0));
                    watches.insert(id.to_owned(), tx);
                    rx
                }
            }
        };
        self.refresh_on_watches();
        rx
    }

    /// Shared gate held during [`Self::refresh_on_watches`] watch publication.
    pub(crate) fn switch_gate(&self) -> Arc<Mutex<()>> {
        self.inner.switch_gate.clone()
    }

    /// The account's plugin switches as the registry holds them now.
    fn account_switches(&self) -> std::collections::BTreeMap<String, bool> {
        lock(&self.inner.switches)
            .as_ref()
            .map(|rx| rx.borrow().clone())
            .unwrap_or_default()
    }

    /// Tell every [`Self::watch`] and [`Self::watch_state`] what it reads now;
    /// forget those no one watches any more.
    fn refresh_on_watches(&self) {
        let watches: Vec<(String, watch::Sender<bool>)> = {
            let mut watches = lock(&self.inner.on_watches);
            watches.retain(|_, tx| !tx.is_closed());
            watches.iter().map(|(id, tx)| (id.clone(), tx.clone())).collect()
        };
        let state_watches: Vec<(String, watch::Sender<(bool, u64)>)> = {
            let mut watches = lock(&self.inner.on_state_watches);
            watches.retain(|_, tx| !tx.is_closed());
            watches.iter().map(|(id, tx)| (id.clone(), tx.clone())).collect()
        };
        if watches.is_empty() && state_watches.is_empty() {
            return;
        }
        let switches = self.account_switches();
        let snap = lock(&self.inner.snapshot);
        let entries = &snap.entries;
        let _switch_gate = lock(&self.inner.switch_gate);
        // Update `state_watches` BEFORE `watches` so any caller waking on
        // `watch()` immediately observes the matching `is_on()` / `disable_gen`
        // state on `OrchestrationSwitch::state_rx`.
        for (id, tx) in state_watches {
            let on = on_now(&entries, &switches, &id);
            tx.send_if_modified(|state| {
                if state.0 == on {
                    return false;
                }
                if state.0 && !on {
                    state.1 = state.1.saturating_add(1);
                }
                state.0 = on;
                true
            });
        }
        for (id, tx) in watches {
            let on = on_now(&entries, &switches, &id);
            tx.send_if_modified(|was| std::mem::replace(was, on) != on);
        }
    }

    pub fn set_links(&self, links: Arc<zeron_rpc::LinkCache>) {
        *lock(&self.inner.links) = Some(links);
    }

    pub fn attach_auth(&self, auth: crate::Auth) {
        let for_account = auth.clone();
        self.set_account(move || for_account.user_id());
        let for_step_up = auth.clone();
        *lock(&self.inner.step_up) = Some(Arc::new(move || for_step_up.step_up()));
        if self.directory().is_none() && auth.workos_enabled() {
            self.set_directory(Arc::new(keys::EdgeDirectory::new(auth.edge_url(), Arc::new(auth.clone()))));
        }
        let weak = Arc::downgrade(&self.inner);
        let fresh: Arc<dyn KeyDirectory> = Arc::new(keys::EdgeDirectory::new(auth.edge_url(), auth.session_bearer()));
        auth.on_fresh_ticket(Arc::new(move |account: String| {
            let (weak, fresh) = (weak.clone(), fresh.clone());
            Box::pin(async move {
                if let Some(inner) = weak.upgrade() {
                    Plugins { inner }.register_key_through(fresh.as_ref(), &account).await;
                }
            })
        }));
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let weak = Arc::downgrade(&self.inner);
        let mut states = auth.watch_state();
        let task = runtime.spawn(async move {
            let mut first = true;
            loop {
                if !std::mem::take(&mut first) && states.changed().await.is_err() {
                    return;
                }
                let Some(inner) = weak.upgrade() else { return };
                let plugins = Plugins { inner };
                plugins.inner.can_look_up.notify_one();
                lock(&plugins.inner.lookup_failed).clear();
                plugins.settle_revokes().await;
                plugins.register_key().await;
                plugins.check_keys().await;
                plugins.kick(Kick::Rescan);
            }
        });
        lock(&self.inner.tasks).push(task);
    }

    fn account(&self) -> Option<String> {
        let account = lock(&self.inner.account).clone();
        account.and_then(|f| f())
    }

    fn directory(&self) -> Option<Arc<dyn KeyDirectory>> {
        lock(&self.inner.directory).clone()
    }

    /// Chat `id`'s folder, when it's on this device.
    fn chat_folder(&self, id: &str) -> Option<String> {
        let workspace = lock(&self.inner.workspace).clone()?;
        let chat = workspace.chat(id).ok()??;
        (chat.device_id == self.inner.device_id).then_some(chat.cwd?).filter(|cwd| !cwd.is_empty())
    }

    fn device_name(&self, device_id: &str) -> String {
        let workspace = lock(&self.inner.workspace).clone();
        let known = workspace
            .and_then(|ws| ws.read_devices().ok())
            .and_then(|devices| devices.into_iter().find(|d| d.id == device_id))
            .map(|d| d.name)
            .filter(|name| !name.trim().is_empty());
        match known {
            Some(name) => name,
            None if device_id == self.inner.device_id => lock(&self.inner.device_name).clone(),
            None => device_id.to_owned(),
        }
    }

    pub fn start(&self) {
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        self.inner.shut_down.store(false, Ordering::SeqCst);
        {
            let _io = lock(&self.inner.state_io);
            if !self.inner.user_root_initialized.load(Ordering::SeqCst)
                && !self.inner.state_unreadable.load(Ordering::SeqCst)
                && matches!(
                    std::fs::symlink_metadata(&self.inner.plugins_dir),
                    Err(err) if err.kind() == std::io::ErrorKind::NotFound
                )
            {
                match std::fs::create_dir_all(&self.inner.plugins_dir) {
                    Ok(()) => self.inner.user_root_initialized.store(true, Ordering::SeqCst),
                    Err(err) => tracing::warn!(error = %err, "plugins: couldn't make the plugins folder"),
                }
            }
        }
        let start_gen = {
            let mut lc = lock(&self.inner.watch_lifecycle);
            lc.generation = lc.generation.wrapping_add(1);
            lc.active = true;
            lc.generation
        };
        let (tx, rx) = mpsc::unbounded_channel();
        *lock(&self.inner.kick) = Some(tx.clone());
        let worker = runtime.spawn(Self::worker(Arc::downgrade(&self.inner), rx));
        let this = self.clone();
        let setup = runtime.spawn(async move {
            if !this.inner.state_unreadable.load(Ordering::SeqCst) {
                let plugins_dir = this.inner.plugins_dir.clone();
                let _ = tokio::task::spawn_blocking(move || sweep_removed(&plugins_dir)).await;
            }
            let watcher = this.clone();
            let _ = tokio::task::spawn_blocking(move || watcher.install_watch(tx, start_gen)).await;
            this.register_key().await;
            this.rescan().await;
            if !lock(&this.inner.deferred_resign).is_empty() {
                this.kick(Kick::Rescan);
            }
        });
        let weak = Arc::downgrade(&self.inner);
        let renew = runtime.spawn(async move {
            loop {
                tokio::time::sleep(WATCH_RENEW).await;
                let Some(inner) = weak.upgrade() else { return };
                let plugins = Plugins { inner };
                if !plugins.inner.channel.is_open() {
                    continue;
                }
                let watching: Vec<(String, String)> = lock(&plugins.inner.watching).iter().cloned().collect();
                for (plugin, device) in watching {
                    let this = plugins.clone();
                    tokio::spawn(async move {
                        this.call_service(ServiceParams {
                            plugin,
                            method: "@watch".into(),
                            args: serde_json::Value::Null,
                            device: Some(device),
                            timeout: None,
                        })
                        .await;
                    });
                }
            }
        });
        let weak = Arc::downgrade(&self.inner);
        let can_look_up = self.inner.can_look_up.clone();
        let new_keys = runtime.spawn(async move {
            loop {
                let Some(inner) = weak.upgrade() else { return };
                let plugins = Plugins { inner };
                if plugins.directory().is_none() || plugins.account().is_none() {
                    drop(plugins);
                    can_look_up.notified().await;
                    continue;
                }
                let checked = plugins.check_keys().await;
                plugins.kick(Kick::Rescan);
                drop(plugins);
                tokio::time::sleep(if checked { NEW_KEYS_EVERY } else { KEYS_RETRY }).await;
            }
        });
        lock(&self.inner.tasks).extend([worker, setup, renew, new_keys]);
        // The account's switches, changed here or landing from another
        // device: watchers told at once, and the list (and services) follow.
        if let Some(mut switches) = lock(&self.inner.switches).clone() {
            let weak = Arc::downgrade(&self.inner);
            let follow = runtime.spawn(async move {
                while switches.changed().await.is_ok() {
                    let Some(inner) = weak.upgrade() else { return };
                    let plugins = Plugins { inner };
                    plugins.refresh_on_watches();
                    plugins.kick(Kick::Rescan);
                }
            });
            lock(&self.inner.tasks).push(follow);
        }
        self.spawn_update_checks();
    }

    fn install_watch(&self, tx: mpsc::UnboundedSender<Kick>, start_gen: u64) {
        {
            let lc = lock(&self.inner.watch_lifecycle);
            if !lc.active || lc.generation != start_gen {
                return;
            }
        }
        let root = std::fs::canonicalize(&self.inner.plugins_dir)
            .unwrap_or_else(|_| self.inner.plugins_dir.clone());
        *lock(&self.inner.root) = Some(root);
        let watch = crate::fs_watch::FsWatchHub::global().watch(
            &self.inner.plugins_dir,
            notify::RecursiveMode::Recursive,
            move |event: &notify::Event| {
                if !is_change(event) {
                    return;
                }
                let kick = if event.need_rescan() || event.paths.is_empty() {
                    Kick::Rescan
                } else {
                    Kick::Paths(event.paths.clone())
                };
                let _ = tx.send(kick);
            },
        );
        #[cfg(test)]
        if let Some(hook) = lock(&self.inner.install_watch_before_store_hook).take() {
            hook();
        }
        let discarded = {
            let mut lc = lock(&self.inner.watch_lifecycle);
            if lc.active && lc.generation == start_gen {
                lc.user.replace(watch)
            } else {
                Some(watch)
            }
        };
        drop(discarded);
    }

    fn watch_builtin(&self, dir: &Path) {
        let Some(tx) = lock(&self.inner.kick).clone() else { return };
        let start_gen = {
            let lc = lock(&self.inner.watch_lifecycle);
            if !lc.active {
                return;
            }
            lc.generation
        };
        let watch = crate::fs_watch::FsWatchHub::global().watch(dir, notify::RecursiveMode::Recursive, move |event: &notify::Event| {
            if is_change(event) {
                let _ = tx.send(Kick::Rescan);
            }
        });
        let discarded = {
            let mut lc = lock(&self.inner.watch_lifecycle);
            if lc.active && lc.generation == start_gen {
                lc.builtin.replace(watch)
            } else {
                Some(watch)
            }
        };
        drop(discarded);
    }

    pub async fn shutdown(&self) {
        self.inner.shut_down.store(true, Ordering::SeqCst);
        {
            let mut retry = lock(&self.inner.transient_retry);
            retry.pending = false;
            retry.scheduled = false;
        }
        let (prev_user, prev_builtin) = {
            let mut lc = lock(&self.inner.watch_lifecycle);
            lc.active = false;
            lc.generation = lc.generation.wrapping_add(1);
            (lc.user.take(), lc.builtin.take())
        };
        drop((prev_user, prev_builtin));
        lock(&self.inner.kick).take();
        for task in lock(&self.inner.tasks).drain(..) {
            task.abort();
        }
        let _scan_guard = Arc::clone(&self.inner.scan_lock).lock_owned().await;
        self.inner.tools.drop_pending();
        self.inner.services.shutdown();
        self.inner.agents.shutdown();
        *lock(&self.inner.user_root_pin) = None;
        lock(&self.inner.deferred_root_states).clear();
    }

    fn kick(&self, kick: Kick) {
        if self.inner.shut_down.load(Ordering::SeqCst) {
            return;
        }
        if let Some(tx) = lock(&self.inner.kick).as_ref() {
            let _ = tx.send(kick);
        }
    }

    async fn run_blocking_in_shutdown_barrier<F>(&self, work: F)
    where
        F: FnOnce(Plugins) + Send + 'static,
    {
        if self.inner.shut_down.load(Ordering::SeqCst) {
            return;
        }
        let guard = Arc::clone(&self.inner.scan_lock).lock_owned().await;
        if self.inner.shut_down.load(Ordering::SeqCst) {
            return;
        }
        let this = self.clone();
        let _ = tokio::spawn(async move {
            let _guard = guard;
            let _ = tokio::task::spawn_blocking(move || work(this)).await;
        })
        .await;
    }

    async fn worker(weak: Weak<Inner>, mut rx: mpsc::UnboundedReceiver<Kick>) {
        while let Some(first) = rx.recv().await {
            let Some(inner) = weak.upgrade() else { return };
            let plugins = Plugins { inner };
            let mut scan = false;
            let mut resign: HashSet<String> = HashSet::new();
            plugins.note(first, &mut scan, &mut resign);
            loop {
                let wait = if resign.is_empty() {
                    RESCAN_DEBOUNCE
                } else {
                    RESIGN_DEBOUNCE
                };
                match tokio::time::timeout(wait, rx.recv()).await {
                    Ok(Some(kick)) => plugins.note(kick, &mut scan, &mut resign),
                    Ok(None) => return,
                    Err(_) => break,
                }
            }
            {
                let mut deferred = lock(&plugins.inner.deferred_resign);
                if !deferred.is_empty() {
                    resign.extend(deferred.drain());
                }
            }
            if !resign.is_empty() {
                plugins
                    .run_blocking_in_shutdown_barrier(move |this| {
                        for id in resign {
                            this.auto_resign(&id);
                        }
                    })
                    .await;
                scan = true;
            }
            if scan {
                plugins.rescan().await;
            }
        }
    }

    fn note(&self, kick: Kick, scan: &mut bool, resign: &mut HashSet<String>) {
        let paths = match kick {
            Kick::Rescan => {
                *scan = true;
                return;
            }
            Kick::Paths(paths) => paths,
        };
        let root = lock(&self.inner.root).clone();
        for path in paths {
            let rel = root
                .as_deref()
                .and_then(|root| path.strip_prefix(root).ok())
                .or_else(|| path.strip_prefix(&self.inner.plugins_dir).ok());
            let Some(rel) = rel else { continue };
            let parts: Vec<String> = rel
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect();
            let Some(id) = parts.first() else {
                *scan = true;
                continue;
            };
            if parts.iter().any(|part| part.starts_with('.')) {
                continue;
            }
            *scan = true;
            if !lock(&self.inner.state).own.contains(id) {
                continue;
            }
            if parts.len() == 2 && parts[1] == MANIFEST_FILE {
                let written = lock(&self.inner.written).get(id).cloned();
                if written.is_some_and(|bytes| std::fs::read(&path).is_ok_and(|now| now == bytes)) {
                    continue;
                }
            }
            resign.insert(id.clone());
        }
    }

    /// Re-sign an own plugin after it changed (never one that isn't own).
    /// Always reconciles any pending `.state.json.rollback` journal and flushes
    /// any pending revoked-key outside-sandbox reset BEFORE signing, then opens
    /// the plugin folder strictly relative to the reconciled root handle so a
    /// concurrent root swap can never cause another root's same-ID plugin to be
    /// signed with this device's key.
    ///
    /// Serialized with key deletion/rotation via `resign_io` and re-validates
    /// both `signed_epoch` and current key identity before acknowledging
    /// `pending_resign` so an in-flight signer can never overwrite a newer
    /// signature with a retired key or clear a newer revocation's work.
    fn clear_pending_resign_for(
        &self,
        id: &str,
        expected_root_pin: &snapshot::RootPin,
        signed_epoch: u64,
    ) -> bool {
        let io = lock(&self.inner.state_io);
        if lock(&self.inner.user_root_pin)
            .as_ref()
            .is_none_or(|pin| !pin.same_root(expected_root_pin))
        {
            return false;
        }
        if self.inner.revocation_epoch.load(Ordering::SeqCst) != signed_epoch {
            return false;
        }
        let next = {
            let mut state = lock(&self.inner.state);
            if self.state_needs_revocation_reset(&state)
                || state.revocation_epoch != signed_epoch
            {
                return false;
            }
            if !state.pending_resign.remove(id) {
                return true;
            }
            self.inner.state_gen.fetch_add(1, Ordering::SeqCst);
            state.clone()
        };
        if self
            .persist_state_locked(&io, &next, false, true)
            .is_err()
        {
            self.schedule_transient_retry();
        }
        true
    }

    fn auto_resign(&self, id: &str) {
        let _resign_guard = lock(&self.inner.resign_io);
        if !lock(&self.inner.state).own.contains(id)
            && !self.inner.state_unreadable.load(Ordering::SeqCst)
            && !self.revocation_reset_pending()
        {
            lock(&self.inner.deferred_resign).remove(id);
            return;
        }
        let (child_dir, expected_root_pin, signed_epoch) = {
            let io = lock(&self.inner.state_io);
            if !self.try_reload_unreadable_state_locked(&io) {
                lock(&self.inner.deferred_resign).insert(id.to_owned());
                self.schedule_transient_retry();
                return;
            }
            match self.reconcile_pending_journal_locked(&io) {
                JournalReconcile::Clean => {}
                JournalReconcile::Pending
                | JournalReconcile::RootMissing
                | JournalReconcile::Unavailable(_) => {
                    if lock(&self.inner.state).own.contains(id) {
                        lock(&self.inner.deferred_resign).insert(id.to_owned());
                    } else {
                        lock(&self.inner.deferred_resign).remove(id);
                    }
                    self.schedule_transient_retry();
                    return;
                }
            }
            if self.apply_revocation_reset_locked(&io).is_err() {
                if lock(&self.inner.state).own.contains(id) {
                    lock(&self.inner.deferred_resign).insert(id.to_owned());
                } else {
                    lock(&self.inner.deferred_resign).remove(id);
                }
                self.schedule_transient_retry();
                return;
            }
            if !lock(&self.inner.state).own.contains(id) {
                lock(&self.inner.deferred_resign).remove(id);
                return;
            }
            let signed_epoch = self.inner.revocation_epoch.load(Ordering::SeqCst);
            let Some(expected_root_pin) = lock(&self.inner.user_root_pin).clone() else {
                lock(&self.inner.deferred_resign).insert(id.to_owned());
                self.schedule_transient_retry();
                return;
            };
            let root = match snapshot::PinnedRoot::open_existing(&self.inner.plugins_dir) {
                Ok(root) if root.matches_current_pin(&expected_root_pin, status::STATE_FILE) => {
                    root
                }
                _ => {
                    lock(&self.inner.deferred_resign).insert(id.to_owned());
                    self.schedule_transient_retry();
                    return;
                }
            };
            let child_dir = match root.open_child_dir(id) {
                Ok(child) => child,
                Err(
                    snapshot::OpenChildDirError::NotFound
                    | snapshot::OpenChildDirError::NotDirOrLink
                    | snapshot::OpenChildDirError::Invalid(_),
                ) => {
                    lock(&self.inner.deferred_resign).remove(id);
                    drop(io);
                    let _ = self.clear_pending_resign_for(id, &expected_root_pin, signed_epoch);
                    return;
                }
                Err(snapshot::OpenChildDirError::Io(_)) => {
                    lock(&self.inner.deferred_resign).insert(id.to_owned());
                    self.schedule_transient_retry();
                    return;
                }
            };
            (child_dir, expected_root_pin, signed_epoch)
        };
        // Keep `id` in `deferred_resign` across key loading, file reading, and
        // manifest replacement; only remove it once signing succeeds or hits a
        // non-transient error so any transient sharing/I/O error is retried.
        let key = match signing::load_key_checked(&self.inner.data_dir) {
            Ok(Some(key)) => key,
            Ok(None) => {
                // Retain and retry durable re-sign work (or post-revocation
                // recovery after key deletion before replacement key creation)
                // until a usable replacement signing key exists.
                let needs_retry = {
                    let state = lock(&self.inner.state);
                    state.pending_resign.contains(id)
                        || (self.inner.revocation_epoch.load(Ordering::SeqCst) > 0
                            && state.own.contains(id))
                };
                if needs_retry {
                    lock(&self.inner.deferred_resign).insert(id.to_owned());
                    self.schedule_transient_retry();
                } else {
                    lock(&self.inner.deferred_resign).remove(id);
                }
                return;
            }
            Err(error) => {
                tracing::debug!(plugin = %id, %error, "plugins: transient error loading signing key; retrying");
                lock(&self.inner.deferred_resign).insert(id.to_owned());
                self.schedule_transient_retry();
                return;
            }
        };
        let signed_pub = key.public();
        #[cfg(test)]
        if let Some(hook) = lock(&self.inner.auto_resign_before_write_hook).take() {
            hook();
        }
        let key_and_epoch_current = || -> bool {
            let _ = self.sync_revocation_epoch_from_disk();
            self.inner.revocation_epoch.load(Ordering::SeqCst) == signed_epoch
                && !self.revocation_reset_pending()
                && matches!(
                    signing::load_key_checked(&self.inner.data_dir),
                    Ok(Some(ref cur)) if cur.public() == signed_pub
                )
        };
        if !key_and_epoch_current() {
            lock(&self.inner.deferred_resign).insert(id.to_owned());
            self.schedule_transient_retry();
            return;
        }
        match sign_folder_in_pinned_dir(&child_dir, &key) {
            Ok(Some(bytes)) => {
                if !key_and_epoch_current() {
                    // Key or revocation epoch advanced externally before we
                    // acknowledged the write: do NOT record self-write or clear
                    // pending work; requeue so the new key signs it.
                    lock(&self.inner.deferred_resign).insert(id.to_owned());
                    self.schedule_transient_retry();
                    return;
                }
                tracing::debug!(plugin = %id, "plugins: re-signed");
                if lock(&self.inner.user_root_pin)
                    .as_ref()
                    .is_some_and(|pin| pin.same_root(&expected_root_pin))
                {
                    lock(&self.inner.written).insert(id.to_owned(), bytes);
                }
                if self.clear_pending_resign_for(id, &expected_root_pin, signed_epoch) {
                    lock(&self.inner.deferred_resign).remove(id);
                } else {
                    lock(&self.inner.deferred_resign).insert(id.to_owned());
                    self.schedule_transient_retry();
                }
            }
            Ok(None) => {
                if !key_and_epoch_current() {
                    lock(&self.inner.deferred_resign).insert(id.to_owned());
                    self.schedule_transient_retry();
                    return;
                }
                if self.clear_pending_resign_for(id, &expected_root_pin, signed_epoch) {
                    lock(&self.inner.deferred_resign).remove(id);
                } else {
                    lock(&self.inner.deferred_resign).insert(id.to_owned());
                    self.schedule_transient_retry();
                }
            }
            Err(SignPinnedError::Transient(error)) => {
                tracing::debug!(plugin = %id, %error, "plugins: transient error re-signing; retrying");
                lock(&self.inner.deferred_resign).insert(id.to_owned());
                self.schedule_transient_retry();
            }
            // Broken right now (a half-saved manifest): it shows as broken.
            Err(SignPinnedError::Permanent(error)) => {
                lock(&self.inner.deferred_resign).remove(id);
                tracing::debug!(plugin = %id, %error, "plugins: not re-signed");
            }
        }
    }

    fn resign_all_own(&self) {
        let own: Vec<String> = lock(&self.inner.state).own.iter().cloned().collect();
        for id in own {
            self.auto_resign(&id);
        }
    }

    async fn register_key(&self) {
        if let Some(account) = self.account() {
            self.register_key_as(&account).await;
        }
    }

    fn spawn_register(&self) {
        let (Some(account), Ok(runtime)) = (self.account(), tokio::runtime::Handle::try_current()) else {
            return;
        };
        let registered = signing::load_key(&self.inner.data_dir)
            .is_some_and(|key| keys::Registration::load(&self.inner.data_dir).covers(&key.public(), &account));
        if !registered {
            let this = self.clone();
            runtime.spawn(async move { this.register_key().await });
        }
    }

    async fn register_key_as(&self, account: &str) {
        if let Some(directory) = self.directory() {
            self.register_key_through(directory.as_ref(), account).await;
        }
    }

    async fn register_key_through(&self, directory: &dyn KeyDirectory, account: &str) {
        let account = account.to_owned();
        let step_up = lock(&self.inner.step_up).clone().and_then(|f| f());
        let old_key = signing::load_key(&self.inner.data_dir).map(|k| k.public());
        let mut revoked_keys: Vec<String> = Vec::new();
        let result = keys::ensure_registered_checked(
            &self.inner.data_dir,
            directory,
            &self.inner.device_id,
            &account,
            step_up.as_deref(),
            Some(&self.inner.resign_io),
            |revoked_key| {
                let newly = self.record_key_revocation_epoch_live_for(revoked_key)?;
                if newly {
                    revoked_keys.push(revoked_key.to_owned());
                }
                Ok(newly)
            },
            || {
                self.publish_tools();
                self.sync_services();
            },
        )
        .await;
        // Always refresh the device revocation generation from disk (including
        // on Err, e.g. when attempt 1 observed RegisterError::Revoked, bumped
        // the epoch, rotated the key, and attempt 2 then failed) and combine
        // with `revoked_keys` (since `record_key_revocation_epoch_live_for`
        // already published the new live epoch before awaiting attempt 2) so
        // both revocation paths run the exact same outside-sandbox reset protocol.
        let synced_advance = self.sync_revocation_epoch_from_disk();
        let epoch_advanced = !revoked_keys.is_empty() || synced_advance;
        if epoch_advanced {
            let current_key = signing::load_key(&self.inner.data_dir).map(|k| k.public());
            let mut to_invalidate: Vec<String> = revoked_keys;
            if let Some(old_key) = old_key
                && !to_invalidate.contains(&old_key)
            {
                to_invalidate.push(old_key);
            }
            let retired: Vec<String> = to_invalidate
                .into_iter()
                .filter(|k| current_key.as_deref() != Some(k.as_str()))
                .collect();
            if !retired.is_empty() {
                let cached = {
                    let mut cache = lock(&self.inner.cache);
                    let now = now_secs();
                    for retired_key in &retired {
                        cache.0.insert(
                            retired_key.clone(),
                            keys::CachedKey::from_lookup(&keys::Lookup::Unknown, &account, now),
                        );
                    }
                    cache.clone()
                };
                cached.save(&self.inner.data_dir);
                lock(&self.inner.new_keys).retain(|row| !retired.contains(&row.key));
            }
            self.run_blocking_in_shutdown_barrier(|this| {
                this.apply_revocation_reset_and_seed_resign();
            })
            .await;
        }
        match result {
            Ok(true) => {
                self.run_blocking_in_shutdown_barrier(|this| this.resign_all_own())
                    .await;
                self.kick(Kick::Rescan);
            }
            Ok(false) => {
                if epoch_advanced {
                    if signing::load_key(&self.inner.data_dir).is_some() {
                        self.run_blocking_in_shutdown_barrier(|this| this.resign_all_own())
                            .await;
                    }
                    self.kick(Kick::Rescan);
                }
            }
            Err(keys::RegisterAttemptError::RevocationRecordFailed(error)) => {
                tracing::warn!(
                    %error,
                    "plugins: couldn't durably record key revocation during registration; holding old key until retry"
                );
                self.publish_tools();
                self.sync_services();
                let this = self.clone();
                let _ = tokio::task::spawn_blocking(move || {
                    this.strip_in_memory_outside_sandbox();
                })
                .await;
                self.schedule_transient_retry();
                self.kick(Kick::Rescan);
            }
            Err(keys::RegisterAttemptError::Other(error)) => {
                tracing::warn!(%error, "plugins: signing key not registered yet");
                if epoch_advanced {
                    self.kick(Kick::Rescan);
                }
            }
        }
    }

    async fn settle_revokes(&self) {
        if let (Some(directory), Some(account)) = (self.directory(), self.account()) {
            keys::settle_revokes(&self.inner.data_dir, directory.as_ref(), &account).await;
        }
    }

    pub async fn retire_signing_key(&self) {
        let directory = self.directory();
        keys::retire_key(&self.inner.data_dir, directory.as_deref(), self.account().as_deref()).await;
        lock(&self.inner.new_keys).clear();
    }

    async fn look_for_new_keys(&self) -> bool {
        let (Some(directory), Some(account)) = (self.directory(), self.account()) else {
            return false;
        };
        match keys::new_keys_elsewhere(&self.inner.data_dir, directory.as_ref(), &self.inner.device_id, &account).await {
            Ok(rows) => {
                for row in &rows {
                    let named = self.device_name(&row.device_id);
                    let device = if named == row.device_id || named.trim().is_empty() { "another device".to_owned() } else { named };
                    tracing::info!(device = %row.device_id, fingerprint = %row.fingerprint, "plugins: a new signing key on the account");
                    self.key_notice(
                        &format!("key-added:{}", row.key),
                        "key_added",
                        Some(&device),
                        "A new signing key",
                        &format!(
                            "A new signing key was added to your account on {device}. If that wasn't you, revoke it in Settings → Account. (Fingerprint {}.)",
                            row.fingerprint
                        ),
                    );
                }
                lock(&self.inner.new_keys).extend(rows);
                true
            }
            Err(error) => {
                tracing::info!(%error, "plugins: couldn't look for new signing keys yet");
                false
            }
        }
    }

    async fn check_own_key(&self) -> bool {
        let (Some(directory), Some(account)) = (self.directory(), self.account()) else {
            return false;
        };
        let Some(key) = signing::load_key(&self.inner.data_dir).map(|k| k.public()) else {
            return true;
        };
        let registered = keys::Registration::load(&self.inner.data_dir).covers(&key, &account);
        *lock(&self.inner.own_key_checked) = Some(Instant::now());
        let revoked = match directory.lookup(&key).await {
            Ok(keys::Lookup::Found { revoked: true, mine: true, .. }) => true,
            Ok(keys::Lookup::Found { mine: false, .. }) | Ok(keys::Lookup::Unknown) => registered,
            Ok(keys::Lookup::Found { .. }) => false,
            Err(error) => {
                tracing::info!(%error, "plugins: couldn't check this device's signing key yet");
                return false;
            }
        };
        if revoked {
            return self.own_key_revoked(&key).await;
        }
        true
    }

    fn snapshot_grants_stale(&self, snap: &ScanSnapshot) -> bool {
        snap.revocation_epoch < self.inner.revocation_epoch.load(Ordering::SeqCst)
            || self.inner.revocation_epoch_unreadable.load(Ordering::SeqCst)
            || self.inner.revocation_write_pending.load(Ordering::SeqCst)
    }

    fn effective_entry_for_snapshot(&self, snap: &ScanSnapshot, entry: &Entry) -> Entry {
        let mut out = entry.clone();
        if self.snapshot_grants_stale(snap) {
            strip_own_outside_sandbox_from_entry(&mut out);
        }
        out
    }

    fn invalidate_published_own_outside_sandbox_locked(&self, snap: &mut ScanSnapshot) -> bool {
        let mut changed = false;
        for entry in &mut snap.entries {
            if strip_own_outside_sandbox_from_entry(entry) {
                changed = true;
            }
        }
        if changed {
            snap.revision += 1;
            self.publish_list_locked(snap);
        }
        changed
    }

    /// Durably advance `<data_dir>/plugin-revocation-epoch` for `key` if that
    /// public key has not already been recorded as revoked, publish the new
    /// live revocation generation (or set the fail-closed pending flag on write
    /// failure), and immediately strip + publish withdrawal of any already-live
    /// owned outside-sandbox grants under `snapshot` while serialized by
    /// `revocation_epoch_io`. Returns `Ok(true)` if this call newly recorded
    /// `key`'s revocation, or `Ok(false)` if `key` was already recorded.
    fn record_key_revocation_epoch_live_for(&self, key: &str) -> Result<bool, String> {
        let mut ledger = lock(&self.inner.revocation_epoch_io);
        if ledger.recorded.contains(key) {
            return Ok(false);
        }
        match record_key_revocation_epoch(&self.inner.data_dir) {
            Ok(epoch) => {
                ledger.recorded.insert(key.to_owned());
                ledger.pending_retry.remove(key);
                ledger.mark_pending_recorded();
                // Synchronize the in-memory epoch advance and immediate
                // withdrawal of already-published grants with `snapshot`
                // publication so neither in-flight scans nor existing desktop
                // watchers retain revoked outside-sandbox grants.
                let mut snap = lock(&self.inner.snapshot);
                self.inner
                    .revocation_epoch
                    .fetch_max(epoch, Ordering::SeqCst);
                self.inner
                    .revocation_epoch_unreadable
                    .store(false, Ordering::SeqCst);
                self.inner
                    .revocation_write_pending
                    .store(false, Ordering::SeqCst);
                self.invalidate_published_own_outside_sandbox_locked(&mut snap);
                Ok(true)
            }
            Err(error) => {
                ledger.pending_retry.insert(key.to_owned());
                let mut snap = lock(&self.inner.snapshot);
                self.inner
                    .revocation_write_pending
                    .store(true, Ordering::SeqCst);
                self.invalidate_published_own_outside_sandbox_locked(&mut snap);
                Err(error)
            }
        }
    }

    fn retry_stale_pending_revocations(&self) {
        let mut ledger = lock(&self.inner.revocation_epoch_io);
        if ledger.pending_retry.is_empty() {
            return;
        }
        let current_key = signing::load_key(&self.inner.data_dir).map(|k| k.public());
        if current_key
            .as_deref()
            .is_some_and(|cur| ledger.pending_retry.contains(cur))
        {
            return;
        }
        if let Ok(epoch) = record_key_revocation_epoch(&self.inner.data_dir) {
            ledger.mark_pending_recorded();
            let mut snap = lock(&self.inner.snapshot);
            self.inner
                .revocation_epoch
                .fetch_max(epoch, Ordering::SeqCst);
            self.inner
                .revocation_epoch_unreadable
                .store(false, Ordering::SeqCst);
            self.inner
                .revocation_write_pending
                .store(false, Ordering::SeqCst);
            self.invalidate_published_own_outside_sandbox_locked(&mut snap);
        }
    }

    async fn own_key_revoked(&self, key: &str) -> bool {
        tracing::warn!("plugins: this device's signing key was revoked elsewhere; making a new one");
        // What runs outside their sandbox was allowed your own plugins as
        // you: durably advance `<data_dir>/plugin-revocation-epoch` FIRST as a
        // mandatory prerequisite BEFORE deleting or replacing the signing key
        // so a crash, pending rollback journal, unreadable state, or offline
        // root can NEVER leave old grants on disk without the revocation epoch
        // or the old key needed to rediscover revocation.
        // Serialize epoch advance + old key deletion against any in-flight
        // `auto_resign` signer (dropped strictly before any `.await`).
        let (still_current, record_res) = {
            let _resign_guard = lock(&self.inner.resign_io);
            let still_current = signing::load_key(&self.inner.data_dir)
                .is_some_and(|current| current.public() == key);
            let record_res = self.record_key_revocation_epoch_live_for(key);
            if still_current && record_res.is_ok() {
                signing::delete_key(&self.inner.data_dir);
                let _ = std::fs::remove_file(self.inner.data_dir.join(keys::REGISTRATION_FILE));
            }
            (still_current, record_res)
        };
        if !still_current && matches!(record_res, Ok(false)) {
            return true;
        }
        self.publish_tools();
        self.sync_services();
        if let Err(error) = record_res {
            tracing::warn!(
                %error,
                "plugins: couldn't durably record key revocation generation; keeping old key until retry"
            );
            let this = self.clone();
            let _ = tokio::task::spawn_blocking(move || {
                this.strip_in_memory_outside_sandbox();
            })
            .await;
            self.schedule_transient_retry();
            self.kick(Kick::Rescan);
            return false;
        }
        let cached = {
            let mut cache = lock(&self.inner.cache);
            if let Some(account) = self.account() {
                cache.0.insert(key.to_owned(), keys::CachedKey::from_lookup(&keys::Lookup::Unknown, &account, now_secs()));
            }
            cache.clone()
        };
        cached.save(&self.inner.data_dir);
        self.run_blocking_in_shutdown_barrier(|this| {
            this.apply_revocation_reset_and_seed_resign();
            if signing::load_or_create_key(&this.inner.data_dir).is_ok() {
                this.resign_all_own();
            }
        })
        .await;
        lock(&self.inner.new_keys).retain(|row| row.key != key);
        let here = if cfg!(target_os = "macos") { "This Mac's" } else { "This device's" };
        self.key_notice(
            &format!("key-revoked:{key}"),
            "own_key_revoked",
            None,
            "Signing key revoked",
            &format!(
                "{here} signing key was revoked from another device. Plugins it signed no longer count as yours; your own plugins' programs, services and other code-running powers wait for you to allow them again. Sign in again to register a new key."
            ),
        );
        self.register_key().await;
        self.kick(Kick::Rescan);
        true
    }

    fn tell_key_revoked(&self, device: String) {
        let (Some(links), Ok(runtime)) = (lock(&self.inner.links).clone(), tokio::runtime::Handle::try_current()) else {
            return;
        };
        runtime.spawn(async move {
            let told = tokio::time::timeout(DELIVER_TIMEOUT, async {
                links.client(&device).await?.call(methods::CHECK_PLUGIN_KEY, serde_json::json!({})).await
            })
            .await;
            if !matches!(told, Ok(Ok(_))) {
                tracing::info!(%device, "plugins: couldn't tell the device its key was revoked; it checks on its own");
            }
        });
    }

    fn key_notice(&self, id: &str, kind: &str, device: Option<&str>, title: &str, words: &str) {
        {
            let mut snap = lock(&self.inner.snapshot);
            if snap.key_notices.iter().any(|n| n["id"] == id) {
                return;
            }
            snap.key_notices
                .push(serde_json::json!({ "id": id, "kind": kind, "device": device, "words": words }));
            let excess = snap.key_notices.len().saturating_sub(20);
            snap.key_notices.drain(..excess);
            snap.revision += 1;
            self.publish_list_locked(&snap);
        }
        if let Some(notify) = lock(&self.inner.notifier).clone() {
            notify("zeron", title, words, None);
        }
    }

    async fn check_own_key_soon(&self) {
        let recent = lock(&self.inner.own_key_checked).is_some_and(|at| at.elapsed() < OWN_KEY_CHECK_APART);
        if !recent {
            self.check_own_key().await;
        }
    }

    async fn check_keys(&self) -> bool {
        let own = self.check_own_key().await;
        let others = self.look_for_new_keys().await;
        own && others
    }

    // ── Scanning ────────────────────────────────────────────────────────────

    fn scan_blocking(&self) -> ScanOutcome {
        #[cfg(test)]
        self.inner.scans.fetch_add(1, Ordering::SeqCst);
        let folder_names = |dirs: &[PathBuf]| -> std::collections::BTreeSet<String> {
            dirs.iter()
                .filter_map(|d| d.file_name().map(|n| n.to_string_lossy().into_owned()))
                .collect()
        };
        enum BuiltinScanError {
            Transient(String),
            Integrity(String),
        }

        // Capture `retry_epoch_before` before scanning so `rescan_locked` never
        // clears a retry scheduled by a concurrent RPC.
        let retry_epoch_before = lock(&self.inner.transient_retry).epoch;
        let mut builtin_root = lock(&self.inner.builtin_root).clone();
        let mut startup_install_err: Option<BuiltinScanError> = None;
        if builtin_root.is_none()
            && let Some(install) = self.inner.bundled_install.as_ref()
        {
            match packaged_layout_matches_typed(
                &install.resource_root,
                &install.os,
                &install.engine_version,
            )
            .and_then(|()| {
                verify_packaged_builtin_package(
                    &install.resource_root,
                    &install.os,
                    &install.engine_version,
                )
            }) {
                Ok(verified) => {
                    let mut slot = lock(&self.inner.builtin_root);
                    if slot.is_none() {
                        *slot = Some(verified.clone());
                    }
                    builtin_root = slot.clone();
                }
                Err(zeron_update::PackageVerifyError::Transient(msg)) => {
                    startup_install_err = Some(BuiltinScanError::Transient(msg));
                }
                Err(zeron_update::PackageVerifyError::Integrity(msg)) => {
                    startup_install_err = Some(BuiltinScanError::Integrity(msg));
                }
            }
        }
        let builtin_scan: Option<Result<Vec<PathBuf>, BuiltinScanError>> =
            if let Some(err) = startup_install_err {
                Some(Err(err))
            } else {
                builtin_root.as_ref().map(|root| {
                    if let Some(spec) = &root.packaged {
                        match snapshot::dir_identity_nofollow(&root.dir) {
                            Ok(id) if id == spec.dir_identity => {}
                            Ok(_) => {
                                return Err(BuiltinScanError::Integrity(
                                    "packaged plugins-builtin directory identity changed".into(),
                                ));
                            }
                            Err(err)
                                if err.kind() == std::io::ErrorKind::NotFound
                                    || zeron_update::is_transient_io_error(&err) =>
                            {
                                return Err(BuiltinScanError::Transient(err.to_string()));
                            }
                            Err(err) => {
                                return Err(BuiltinScanError::Integrity(format!(
                                    "packaged plugins-builtin is no longer a real directory: {err}"
                                )));
                            }
                        }
                        if let Err(err) = packaged_layout_matches_typed(
                            &spec.resource_root,
                            &spec.os,
                            &spec.engine_version,
                        ) {
                            return Err(match err {
                                zeron_update::PackageVerifyError::Transient(msg) => {
                                    BuiltinScanError::Transient(msg)
                                }
                                zeron_update::PackageVerifyError::Integrity(msg) => {
                                    BuiltinScanError::Integrity(msg)
                                }
                            });
                        }
                        let reverified = match verify_packaged_builtin_package(
                            &spec.resource_root,
                            &spec.os,
                            &spec.engine_version,
                        ) {
                            Ok(v) => v,
                            Err(zeron_update::PackageVerifyError::Transient(msg)) => {
                                return Err(BuiltinScanError::Transient(msg));
                            }
                            Err(zeron_update::PackageVerifyError::Integrity(msg)) => {
                                return Err(BuiltinScanError::Integrity(msg));
                            }
                        };
                        if reverified.packaged.as_ref() != Some(spec) {
                            return Err(BuiltinScanError::Integrity(
                                "packaged built-in inventory changed after registration".into(),
                            ));
                        }
                    }
                    let dirs = scan::try_plugin_dirs(&root.dir)
                        .map_err(|e| BuiltinScanError::Transient(e.to_string()))?;
                    if let Some(spec) = &root.packaged {
                        for d in &dirs {
                            let name_ok = d
                                .file_name()
                                .and_then(|n| n.to_str())
                                .is_some_and(|name| spec.allowlist.contains(name));
                            if !name_ok {
                                return Err(BuiltinScanError::Integrity(format!(
                                    "unexpected entry in packaged plugins-builtin: {}",
                                    d.display()
                                )));
                            }
                            match std::fs::symlink_metadata(d) {
                                Ok(_) if zeron_update::is_real_dir(d) => {}
                                Ok(_) => {
                                    return Err(BuiltinScanError::Integrity(format!(
                                        "linked or non-directory entry in packaged plugins-builtin: {}",
                                        d.display()
                                    )));
                                }
                                Err(err) if zeron_update::is_transient_io_error(&err) => {
                                    return Err(BuiltinScanError::Transient(err.to_string()));
                                }
                                Err(err) => {
                                    return Err(BuiltinScanError::Integrity(format!(
                                        "packaged built-in folder unreadable: {}: {err}",
                                        d.display()
                                    )));
                                }
                            }
                        }
                    }
                    Ok(dirs)
                })
            };
        let builtin_present = builtin_scan
            .as_ref()
            .and_then(|res| res.as_ref().ok())
            .map(|dirs| folder_names(dirs));
        #[cfg(test)]
        if let Some(hook) = lock(&self.inner.scan_before_prune_hook).take() {
            hook();
        }
        let pruned_user = self.prune_state_with(builtin_present.as_ref());
        #[cfg(test)]
        if let Some(hook) = lock(&self.inner.scan_after_prune_hook).take() {
            hook();
        }
        if pruned_user.root_changed {
            return ScanOutcome {
                entries: Vec::new(),
                owed: Vec::new(),
                keeps: false,
                roots_ready: (false, false),
                builtin_integrity_failed: false,
                state_unreadable: self.inner.state_unreadable.load(Ordering::SeqCst),
                transient_retry: true,
                retry_epoch_before,
                scanned_user_root: None,
                revocation_epoch: 0,
                live_epoch_at_scan: 0,
                stripped_for_revocation: false,
                root_changed: true,
            };
        }
        let state_unreadable =
            self.inner.state_unreadable.load(Ordering::SeqCst) || pruned_user.state_indeterminate;

        let mut state = pruned_user.state;
        let live_epoch_at_scan = self.inner.revocation_epoch.load(Ordering::SeqCst);
        let pending_reset_at_scan = self
            .inner
            .revocation_epoch_unreadable
            .load(Ordering::SeqCst)
            || self.inner.revocation_write_pending.load(Ordering::SeqCst);
        let scanned_revocation_epoch = state.revocation_epoch.min(live_epoch_at_scan);
        let stripped_for_revocation =
            pending_reset_at_scan || state.revocation_epoch < live_epoch_at_scan;
        if stripped_for_revocation {
            strip_own_outside_sandbox(&mut state);
        }
        if state_unreadable {
            // While `.state.json` or a pending rollback journal cannot be read
            // or verified, never advertise cached `own` / `Author::You` grants.
            // Keep `decisions` strictly so key revocations still drop approved
            // plugins to `Status::Tampered`, while lines below strip all
            // `Status::On`, `allowed`, and `snapshot` grants.
            state.own.clear();
        }
        let cache = lock(&self.inner.cache).clone();
        let failed = lock(&self.inner.lookup_failed).clone();
        let prior_entries = lock(&self.inner.snapshot).entries.clone();
        let own_key = signing::load_key(&self.inner.data_dir).map(|k| k.public());
        let account = self.account();
        let can_look_up = self.directory().is_some() && account.is_some();
        let now = now_secs();
        let mut owed = Vec::new();
        let mut preserved = std::collections::HashSet::new();

        // Always compute authorization (author, status, allowed, ask) from the
        // CURRENT state and key cache — both for freshly scanned folders and
        // for cached inspections preserved across an unavailable-root scan —
        // so key revocations and off decisions take effect immediately.
        let mut build_user_entry = |inspected: scan::Inspected| -> Entry {
            let own = state.own.contains(&inspected.folder);
            let author = match inspected.signature_author() {
                _ if own => Author::You,
                Ok(author) => author,
                Err(key) => {
                    let gave_up = !can_look_up || failed.contains_key(&key);
                    match keys::resolve_cached(
                        &cache,
                        &key,
                        own_key.as_deref(),
                        account.as_deref(),
                        now,
                        gave_up,
                    ) {
                        Ok(author) => author,
                        Err(author) => {
                            owed.push(key);
                            author
                        }
                    }
                }
            };
            scan::entry(inspected, author, &state)
        };

        let mut transient_user_retry = false;
        let (mut entries, user_ok, scanned_user_root): (
            Vec<Entry>,
            bool,
            Option<snapshot::PinnedRoot>,
        ) = match pruned_user.pinned {
            Ok((pinned_root, user_names)) => {
                let mut built = Vec::with_capacity(user_names.len());
                for id in user_names {
                    let display_dir = self.inner.plugins_dir.join(&id);
                    match pinned_root.open_child_dir(&id) {
                        Ok(child) => {
                            let inspected =
                                scan::inspect_pinned(&child, &display_dir, &id, true);
                            drop(child);
                            if inspected.transient_io {
                                transient_user_retry = true;
                            }
                            built.push(build_user_entry(inspected));
                        }
                        Err(snapshot::OpenChildDirError::NotFound) => {
                            transient_user_retry = true;
                        }
                        Err(snapshot::OpenChildDirError::NotDirOrLink) => {}
                        Err(snapshot::OpenChildDirError::Invalid(err)) => {
                            let inspected = scan::Inspected {
                                dir: display_dir,
                                folder: id,
                                manifest: None,
                                manifest_bytes: Vec::new(),
                                files: signing::FileHashes::new(),
                                hash: String::new(),
                                sig: SigCheck::Unsigned,
                                error: Some(err),
                                transient_io: false,
                                icon_svg: None,
                            };
                            built.push(build_user_entry(inspected));
                        }
                        Err(snapshot::OpenChildDirError::Io(_)) => {
                            transient_user_retry = true;
                            let inspected = scan::Inspected {
                                dir: display_dir,
                                folder: id,
                                manifest: None,
                                manifest_bytes: Vec::new(),
                                files: signing::FileHashes::new(),
                                hash: String::new(),
                                sig: SigCheck::Unsigned,
                                error: Some("Its folder can't be read".into()),
                                transient_io: true,
                                icon_svg: None,
                            };
                            built.push(build_user_entry(inspected));
                        }
                    }
                }
                (built, true, Some(pinned_root))
            }
            Err(error) => {
                if matches!(error, PinnedUserRootError::Transient(_))
                    || (matches!(error, PinnedUserRootError::NotFound)
                        && self.inner.user_root_initialized.load(Ordering::SeqCst))
                {
                    transient_user_retry = true;
                }
                tracing::warn!(%error, "plugins: couldn't read plugins folder; recomputing authorization for cached entries");
                let kept: Vec<Entry> = prior_entries
                    .iter()
                    .filter(|e| !e.item.builtin)
                    .map(|prior| {
                        let mut rebuilt = build_user_entry(prior.inspected.clone());
                        rebuilt.item.source = prior.item.source.clone();
                        rebuilt.item.update = prior.item.update.clone();
                        rebuilt.item.source_indeterminate = prior.item.source_indeterminate;
                        rebuilt.item.update_indeterminate = prior.item.update_indeterminate;
                        preserved.insert((rebuilt.item.id.clone(), false));
                        rebuilt
                    })
                    .collect();
                (kept, false, None)
            }
        };

        let builtin_off_for = |id: &str| -> bool {
            if state_unreadable {
                return true;
            }
            if state.builtin_off_migrated {
                state.builtin_off.contains(id)
            } else {
                state.builtin_off.contains(id)
                    || state
                        .decisions
                        .get(id)
                        .is_some_and(|d| d.off && d.author_key.is_none())
            }
        };
        // The account's switch, when its manifest makes it the account's
        // (this device's choice then counts for nothing); otherwise this
        // device's.
        let account_switches = self.account_switches();
        let builtin_chosen = |inspected: &scan::Inspected| -> Option<bool> {
            let id = inspected.folder.as_str();
            if scan::builtin_switch(inspected).account {
                account_switches.get(id).copied()
            } else if builtin_off_for(id) {
                Some(false)
            } else if state.builtin_on.contains(id) {
                Some(true)
            } else {
                None
            }
        };

        // Collect reserved built-in IDs unconditionally, retaining IDs already
        // learned for this installation across repeated failed scans (e.g. if a
        // damaged manifest is subsequently removed) until a successful
        // authoritative verification replaces them.
        let mut reserved_builtin_ids: HashSet<String> =
            lock(&self.inner.reserved_builtin_ids).clone();
        if let Some(spec) = builtin_root.as_ref().and_then(|r| r.packaged.as_ref()) {
            reserved_builtin_ids.extend(spec.allowlist.iter().cloned());
        } else if self.inner.bundled_install.is_some() {
            reserved_builtin_ids.extend(
                zeron_update::REQUIRED_BUILTIN_PLUGINS
                    .iter()
                    .map(|id| (*id).to_owned()),
            );
            reserved_builtin_ids.extend(embedded_builtin_plugin_ids());
        }

        let preserve_cached_builtins =
            |entries: &mut Vec<Entry>,
             preserved: &mut HashSet<(String, bool)>,
             reserved_builtin_ids: &mut HashSet<String>| {
                if let Some(root) = builtin_root.as_ref() {
                    let allowlist = root.packaged.as_ref().map(|p| &p.allowlist);
                    for prior in prior_entries.iter().filter(|e| {
                        e.item.builtin
                            && e.inspected.dir.parent() == Some(root.dir.as_path())
                            && allowlist
                                .is_none_or(|allowed| allowed.contains(&e.inspected.folder))
                    }) {
                        let id = prior.inspected.folder.clone();
                        reserved_builtin_ids.insert(id.clone());
                        let chosen = builtin_chosen(&prior.inspected);
                        let rebuilt = scan::builtin_entry(prior.inspected.clone(), chosen);
                        preserved.insert((rebuilt.item.id.clone(), true));
                        entries.push(rebuilt);
                    }
                }
            };

        // Zeron's own, from the app's folder of them. A folder of yours by
        // the same name gives way, said so.
        let mut transient_builtin_retry = false;
        let (builtin_ok, builtin_integrity_failed) = match builtin_scan {
            Some(Ok(builtin_dirs)) => {
                let packaged = builtin_root.as_ref().and_then(|r| r.packaged.as_ref());
                let mut staged_builtins: Vec<scan::Inspected> = Vec::with_capacity(builtin_dirs.len());
                enum InspectOutcome {
                    Ok,
                    Transient(String),
                    Integrity,
                }
                let mut outcome = InspectOutcome::Ok;
                for dir in builtin_dirs {
                    let inspected = scan::inspect(&dir, true);
                    if let Some(spec) = packaged {
                        if inspected.transient_io {
                            outcome = InspectOutcome::Transient(
                                inspected
                                    .error
                                    .unwrap_or_else(|| "transient read error".into()),
                            );
                            break;
                        }
                        let files_ok = match &spec.expected_files {
                            Some(expected_map) => expected_map.get(&inspected.folder).is_some_and(
                                |expected| {
                                    inspected.error.is_none()
                                        && inspected.files.len() == expected.len()
                                        && inspected.files.keys().all(|rel| expected.contains(rel))
                                },
                            ),
                            None => spec.allowlist.contains(&inspected.folder),
                        };
                        let digests_ok = spec.expected_digests.get(&inspected.folder).is_some_and(
                            |(expected_manifest_sha, expected_file_hashes)| {
                                inspected.error.is_none()
                                    && !inspected.manifest_bytes.is_empty()
                                    && signing::sha256_hex(&inspected.manifest_bytes)
                                        == *expected_manifest_sha
                                    && inspected.files == *expected_file_hashes
                            },
                        );
                        if !zeron_update::is_real_dir(&inspected.dir) || !files_ok || !digests_ok {
                            tracing::warn!(
                                plugin = %inspected.folder,
                                "plugins: packaged built-in inspection did not match registered inventory or digests; rejecting built-in scan"
                            );
                            outcome = InspectOutcome::Integrity;
                            break;
                        }
                    }
                    staged_builtins.push(inspected);
                }
                if matches!(outcome, InspectOutcome::Ok)
                    && let Some(spec) = packaged
                    && staged_builtins.len() != spec.expected_digests.len()
                {
                    outcome = InspectOutcome::Integrity;
                }
                match outcome {
                    InspectOutcome::Ok => {
                        let mut authoritative_ids: HashSet<String> = packaged
                            .map(|spec| spec.allowlist.clone())
                            .unwrap_or_default();
                        for inspected in staged_builtins {
                            let id = inspected.folder.clone();
                            authoritative_ids.insert(id.clone());
                            let chosen = builtin_chosen(&inspected);
                            entries.push(scan::builtin_entry(inspected, chosen));
                        }
                        reserved_builtin_ids = authoritative_ids.clone();
                        *lock(&self.inner.reserved_builtin_ids) = authoritative_ids;
                        (true, false)
                    }
                    InspectOutcome::Transient(error) => {
                        transient_builtin_retry = true;
                        tracing::warn!(%error, "plugins: transient read error inspecting built-in plugins; recomputing cached built-ins");
                        preserve_cached_builtins(
                            &mut entries,
                            &mut preserved,
                            &mut reserved_builtin_ids,
                        );
                        (false, false)
                    }
                    InspectOutcome::Integrity => (false, true),
                }
            }
            Some(Err(BuiltinScanError::Integrity(reason))) => {
                tracing::warn!(%reason, "plugins: packaged built-in root failed integrity check; refusing built-in grants");
                (false, true)
            }
            Some(Err(BuiltinScanError::Transient(error))) => {
                transient_builtin_retry = true;
                tracing::warn!(%error, "plugins: couldn't read built-in plugins folder; recomputing cached built-ins");
                preserve_cached_builtins(
                    &mut entries,
                    &mut preserved,
                    &mut reserved_builtin_ids,
                );
                (false, false)
            }
            None => (false, false),
        };

        if !builtin_ok && (builtin_root.is_some() || self.inner.bundled_install.is_some()) {
            lock(&self.inner.reserved_builtin_ids).extend(reserved_builtin_ids.iter().cloned());
        }

        // Enforce reserved built-in IDs across ALL user rows unconditionally
        // (including when built-ins failed integrity verification or had a
        // transient read error) BEFORE snapshot creation, tools publication, or
        // service synchronization.
        for entry in entries.iter_mut() {
            if !entry.item.builtin && reserved_builtin_ids.contains(&entry.item.id) {
                entry.item.status = Status::Broken;
                entry.item.error = Some(manifest::RESERVED_ID_ERROR.to_string());
                entry.item.snapshot = None;
            }
        }

        // While `.state.json` is unreadable or unparseable, saved off-switches
        // and decisions are unknown: withhold ALL runnable plugins (built-in
        // and user) and strip advertised `allowed` permissions and `snapshot`
        // paths until choices are loaded cleanly.
        if state_unreadable {
            for entry in entries.iter_mut() {
                if entry.item.status == Status::On {
                    entry.item.status = Status::Off;
                }
                entry.item.own = false;
                entry.item.allowed.clear();
                entry.item.snapshot = None;
                entry.verdict.status = entry.item.status;
                entry.verdict.allowed.clear();
            }
        }

        let prior_user_meta: HashMap<
            String,
            (String, Option<serde_json::Value>, Option<serde_json::Value>),
        > = prior_entries
            .iter()
            .filter(|e| !e.item.builtin)
            .map(|e| {
                (
                    e.item.id.clone(),
                    (
                        e.item.hash.clone(),
                        e.item.source.clone(),
                        e.item.update.clone(),
                    ),
                )
            })
            .collect();
        for entry in entries.iter_mut() {
            // Clear any snapshot path before verification so a failed
            // `snapshot::ensure` can NEVER publish a runnable snapshot path.
            entry.item.snapshot = None;
            if !preserved.contains(&(entry.item.id.clone(), entry.item.builtin)) {
                let (prior_hash, prior_source, prior_update) = prior_user_meta
                    .get(&entry.item.id)
                    .map_or((None, None, None), |(h, s, u)| {
                        (Some(h.as_str()), s.as_ref(), u.as_ref())
                    });
                if lifecycle::annotate(
                    &self.inner.plugins_dir,
                    &mut entry.item,
                    prior_hash,
                    prior_source,
                    prior_update,
                ) {
                    transient_user_retry = true;
                }
            }
        }
        entries.sort_by(|a, b| {
            (a.item.name.to_lowercase(), &a.item.id).cmp(&(b.item.name.to_lowercase(), &b.item.id))
        });
        let user_root_matches = |pinned: &snapshot::PinnedRoot| -> bool {
            pinned.check_root_path(&self.inner.plugins_dir) == snapshot::RootPathMatch::Matches
                && (state_unreadable
                    || lock(&self.inner.user_root_pin)
                        .as_ref()
                        .is_some_and(|pin| pinned.matches_current_pin(pin, status::STATE_FILE)))
        };
        if let Some(ref pinned_root) = scanned_user_root
            && !user_root_matches(pinned_root)
        {
            return ScanOutcome {
                entries: Vec::new(),
                owed: Vec::new(),
                keeps: false,
                roots_ready: (false, builtin_ok),
                builtin_integrity_failed,
                state_unreadable,
                transient_retry: true,
                retry_epoch_before,
                scanned_user_root: None,
                revocation_epoch: 0,
                live_epoch_at_scan: 0,
                stripped_for_revocation: false,
                root_changed: true,
            };
        }
        let mut current = HashMap::new();
        let mut transient_snapshot_retry = false;
        for entry in entries.iter_mut().filter(|e| e.item.status == Status::On) {
            let inspected = &entry.inspected;
            // Never create or touch `.loaded` inside a missing/unreadable user
            // plugins root (calling `snapshot::ensure` while `!user_ok` must
            // not recreate `<data>/plugins/` or trust an unverified copy).
            let Some(ref pinned_root) = scanned_user_root else {
                if inspected.hash.len() >= 16 {
                    current.insert(entry.item.id.clone(), inspected.hash[..16].to_owned());
                }
                continue;
            };
            // Reopen only this single `Status::On` user plugin strictly
            // relative to `pinned_root` (bounding scan descriptors to O(1)
            // while `ensure_checked_in_pinned` verifies every byte against the
            // inspected manifest and file hashes).
            let source_pinned = if entry.item.builtin {
                None
            } else {
                match pinned_root.open_child_dir(&entry.item.id) {
                    Ok(child) => Some(child),
                    Err(snapshot::OpenChildDirError::Io(_)) => {
                        transient_snapshot_retry = true;
                        if inspected.hash.len() >= 16 {
                            current.insert(entry.item.id.clone(), inspected.hash[..16].to_owned());
                        }
                        continue;
                    }
                    Err(_) => {
                        transient_snapshot_retry = true;
                        continue;
                    }
                }
            };
            match snapshot::ensure_checked_in_pinned(
                pinned_root,
                &self.inner.plugins_dir,
                &entry.item.id,
                source_pinned.as_ref(),
                &inspected.dir,
                &inspected.hash,
                &inspected.manifest_bytes,
                &inspected.files,
            ) {
                Ok(path) => {
                    current.insert(entry.item.id.clone(), inspected.hash[..16].to_owned());
                    entry.item.snapshot = Some(path.display().to_string());
                }
                // It changed while it was copied or failed verification (or
                // hit a transient cache-read error): withhold `snapshot = None`
                // so desktop never loads an unverified copy, while keeping the
                // hash in `current` so retention never sweeps a temporarily
                // unreadable cached snapshot directory.
                Err(error) => {
                    if matches!(error, snapshot::EnsureError::Transient(_)) {
                        transient_snapshot_retry = true;
                    }
                    if inspected.hash.len() >= 16 {
                        current.insert(entry.item.id.clone(), inspected.hash[..16].to_owned());
                    }
                    tracing::debug!(plugin = %entry.item.id, %error, "plugins: no snapshot yet")
                }
            }
            drop(source_pinned);
        }
        if let Some(ref pinned_root) = scanned_user_root
            && !user_root_matches(pinned_root)
        {
            return ScanOutcome {
                entries: Vec::new(),
                owed: Vec::new(),
                keeps: false,
                roots_ready: (false, builtin_ok),
                builtin_integrity_failed,
                state_unreadable,
                transient_retry: true,
                retry_epoch_before,
                scanned_user_root: None,
                revocation_epoch: 0,
                live_epoch_at_scan: 0,
                stripped_for_revocation: false,
                root_changed: true,
            };
        }
        let hold_seeded = !(user_ok && builtin_ok) || state_unreadable;
        let keeps = if let Some(ref pinned_root) = scanned_user_root {
            lock(&self.inner.retention).sweep_with_pinned(
                pinned_root,
                current,
                Instant::now(),
                hold_seeded,
            )
        } else {
            lock(&self.inner.retention).has_pending()
        };
        let reset_pending = self.revocation_reset_pending()
            && (user_ok
                || self.inner.user_root_initialized.load(Ordering::SeqCst)
                || self.inner.revocation_epoch_unreadable.load(Ordering::SeqCst)
                || self.inner.revocation_write_pending.load(Ordering::SeqCst));
        let transient_retry = transient_user_retry
            || transient_builtin_retry
            || transient_snapshot_retry
            || state_unreadable
            || self.inner.state_dirty.load(Ordering::SeqCst)
            || reset_pending
            || !lock(&self.inner.deferred_resign).is_empty();
        ScanOutcome {
            entries,
            owed,
            keeps,
            roots_ready: (user_ok, builtin_ok),
            builtin_integrity_failed,
            state_unreadable,
            transient_retry,
            retry_epoch_before,
            scanned_user_root,
            revocation_epoch: scanned_revocation_epoch,
            live_epoch_at_scan,
            stripped_for_revocation,
            root_changed: false,
        }
    }

    fn stash_deferred_root_state(&self, root_pin: snapshot::RootPin, state: State) {
        const MAX_DEFERRED_ROOTS: usize = 16;
        let root_id = root_pin.identity();
        let mut map = lock(&self.inner.deferred_root_states);
        if map.len() >= MAX_DEFERRED_ROOTS && !map.contains_key(&root_id) {
            if let Some(evict) = map.keys().next().copied() {
                map.remove(&evict);
            }
        }
        map.insert(root_id, (root_pin, state));
    }

    fn state_needs_revocation_reset(&self, state: &State) -> bool {
        self.inner
            .revocation_epoch_unreadable
            .load(Ordering::SeqCst)
            || self.inner.revocation_write_pending.load(Ordering::SeqCst)
            || state.revocation_epoch < self.inner.revocation_epoch.load(Ordering::SeqCst)
    }

    fn revocation_reset_pending(&self) -> bool {
        let state = lock(&self.inner.state);
        self.state_needs_revocation_reset(&state)
    }

    /// Re-read `<data_dir>/plugin-revocation-epoch` from disk and return `true`
    /// if the observed monotonic generation strictly increased. Serialized under
    /// `revocation_epoch_io` so an older successful read can never clear a newer
    /// read failure (or vice versa).
    fn sync_revocation_epoch_from_disk(&self) -> bool {
        let mut ledger = lock(&self.inner.revocation_epoch_io);
        let read_result = read_revocation_epoch(&self.inner.data_dir);
        #[cfg(test)]
        if let Some(hook) = lock(&self.inner.sync_epoch_before_snapshot_hook).take() {
            hook();
        }
        match read_result {
            Ok(disk_epoch) => {
                let mut snap = lock(&self.inner.snapshot);
                self.inner
                    .revocation_epoch_unreadable
                    .store(false, Ordering::SeqCst);
                let prev = self
                    .inner
                    .revocation_epoch
                    .fetch_max(disk_epoch, Ordering::SeqCst);
                if disk_epoch > prev {
                    ledger.mark_pending_recorded();
                    self.inner
                        .revocation_write_pending
                        .store(false, Ordering::SeqCst);
                    self.invalidate_published_own_outside_sandbox_locked(&mut snap);
                    true
                } else {
                    false
                }
            }
            Err(err) => {
                tracing::warn!(
                    error = %err,
                    "plugins: couldn't read signing-key revocation generation; failing closed"
                );
                let mut snap = lock(&self.inner.snapshot);
                self.inner
                    .revocation_epoch_unreadable
                    .store(true, Ordering::SeqCst);
                self.invalidate_published_own_outside_sandbox_locked(&mut snap);
                false
            }
        }
    }

    fn strip_in_memory_outside_sandbox(&self) {
        let _io = lock(&self.inner.state_io);
        {
            let mut st = lock(&self.inner.state);
            if strip_own_outside_sandbox(&mut st) {
                self.inner.state_gen.fetch_add(1, Ordering::SeqCst);
            }
        }
        for (_, deferred) in lock(&self.inner.deferred_root_states).values_mut() {
            strip_own_outside_sandbox(deferred);
        }
    }

    fn apply_revocation_reset_and_seed_resign(&self) {
        let io = lock(&self.inner.state_io);
        {
            let mut st = lock(&self.inner.state);
            if strip_own_outside_sandbox(&mut st) {
                self.inner.state_gen.fetch_add(1, Ordering::SeqCst);
            }
            lock(&self.inner.deferred_resign).extend(st.own.iter().cloned());
        }
        for (_, deferred) in lock(&self.inner.deferred_root_states).values_mut() {
            strip_own_outside_sandbox(deferred);
        }
        if self.try_reload_unreadable_state_locked(&io)
            && matches!(
                self.reconcile_pending_journal_locked(&io),
                JournalReconcile::Clean
            )
        {
            let _ = self.apply_revocation_reset_locked(&io);
        } else {
            self.schedule_transient_retry();
        }
    }

    /// Apply and durably persist any pending revoked-key outside-sandbox
    /// permission reset to the CURRENT root's `.state.json` under `state_io`,
    /// advancing `State::revocation_epoch` to the device's monotonic
    /// `<data_dir>/plugin-revocation-epoch` (and recording `pending_resign`
    /// atomically alongside it so a crash before all manifests are re-signed
    /// still finishes re-signing on restart) ONLY after the write succeeds.
    /// The device epoch file itself is NEVER deleted so any offline, restarted,
    /// or later-restored root behind `device_epoch` must also apply the reset.
    /// While this returns `Err`, callers must never re-sign owned plugins.
    fn apply_revocation_reset_locked(&self, io: &MutexGuard<'_, ()>) -> Result<(), String> {
        let _ = self.sync_revocation_epoch_from_disk();
        if self
            .inner
            .revocation_epoch_unreadable
            .load(Ordering::SeqCst)
        {
            self.schedule_transient_retry();
            return Err("Couldn't read signing key revocation state".to_string());
        }
        if self.inner.revocation_write_pending.load(Ordering::SeqCst) {
            self.retry_stale_pending_revocations();
        }
        if self.inner.revocation_write_pending.load(Ordering::SeqCst) {
            self.schedule_transient_retry();
            return Err("Couldn't record signing key revocation".to_string());
        }
        let device_epoch = self.inner.revocation_epoch.load(Ordering::SeqCst);
        if !self.inner.state_unreadable.load(Ordering::SeqCst)
            && lock(&self.inner.state).revocation_epoch >= device_epoch
        {
            return Ok(());
        }
        if self.inner.state_unreadable.load(Ordering::SeqCst) {
            return Err(STATE_UNREADABLE_ERROR.to_string());
        }
        if self.inner.journal_pending.load(Ordering::SeqCst) {
            return Err("Couldn't save your plugin choices".to_string());
        }
        let next_state = {
            let mut state = lock(&self.inner.state);
            if strip_own_outside_sandbox(&mut state) {
                self.inner.state_gen.fetch_add(1, Ordering::SeqCst);
            }
            let mut next = state.clone();
            next.revocation_epoch = device_epoch;
            next.pending_resign.extend(next.own.iter().cloned());
            next
        };
        for (_, deferred) in lock(&self.inner.deferred_root_states).values_mut() {
            strip_own_outside_sandbox(deferred);
        }
        // Never stash `next_state` (with speculative `revocation_epoch =
        // device_epoch`) when the root is missing; a returning root MUST still
        // see `revocation_epoch < device_epoch` until durably persisted to it.
        match self.persist_state_locked(io, &next_state, false, false) {
            Ok(true) => {
                let mut state = lock(&self.inner.state);
                state.revocation_epoch = device_epoch;
                let own: Vec<String> = state.own.iter().cloned().collect();
                state.pending_resign.extend(own);
                let pending = state.pending_resign.clone();
                drop(state);
                lock(&self.inner.deferred_resign).extend(pending);
                self.inner.state_gen.fetch_add(1, Ordering::SeqCst);
                Ok(())
            }
            Ok(false) => {
                if self.inner.user_root_initialized.load(Ordering::SeqCst) {
                    self.schedule_transient_retry();
                }
                Err(PLUGINS_ROOT_UNAVAILABLE_ERROR.to_string())
            }
            Err(err) => {
                self.schedule_transient_retry();
                Err(err)
            }
        }
    }

    /// Install a freshly loaded (and journal-recovered) root state under
    /// `state_io`. Shared by both [`Self::try_reload_unreadable_state_locked`]
    /// and [`Self::reconcile_pending_journal_locked`] so recovering from an
    /// unreadable replacement root uses the exact same journal-aware
    /// deferred-state selection and always discards any superseded deferred
    /// state when a rollback journal took precedence.
    fn install_loaded_state_locked(
        &self,
        _io: &MutexGuard<'_, ()>,
        mut loaded: State,
        journal_pending: bool,
        had_journal: bool,
        mut root_pin: snapshot::RootPin,
    ) {
        let root_identity = root_pin.identity();
        let mut restored_deferred = false;
        if had_journal || journal_pending {
            lock(&self.inner.deferred_root_states).remove(&root_identity);
        } else {
            let mut map = lock(&self.inner.deferred_root_states);
            if map
                .get(&root_identity)
                .is_some_and(|(stored_pin, _)| stored_pin.matches_loaded_for_deferred(&root_pin))
                && let Some((_pin, deferred)) = map.remove(&root_identity)
            {
                loaded = deferred;
                restored_deferred = true;
            }
        }
        if !journal_pending && !restored_deferred {
            maybe_stamp_legacy_windows_root_id(&self.inner.plugins_dir, &mut loaded, &mut root_pin);
        }
        let reset_needed = self.state_needs_revocation_reset(&loaded);
        if reset_needed {
            strip_own_outside_sandbox(&mut loaded);
        }
        let stale_resigns = collect_stale_own_resigns(
            &self.inner.data_dir,
            &self.inner.plugins_dir,
            &loaded,
            Some(&root_pin),
            self.inner.revocation_epoch.load(Ordering::SeqCst),
            reset_needed,
        );
        if !stale_resigns.is_empty() {
            lock(&self.inner.deferred_resign).extend(stale_resigns);
        }
        *lock(&self.inner.state) = loaded;
        *lock(&self.inner.user_root_pin) = Some(root_pin);
        self.inner.user_root_initialized.store(true, Ordering::SeqCst);
        self.inner.state_unreadable.store(false, Ordering::SeqCst);
        self.inner.journal_pending.store(journal_pending, Ordering::SeqCst);
        self.inner
            .state_dirty
            .store(journal_pending || restored_deferred, Ordering::SeqCst);
        self.inner.state_gen.fetch_add(1, Ordering::SeqCst);
    }

    /// If initial `.state.json` load hit an OS I/O or parse error, retry
    /// reading it under `state_io`. Returns `true` when in-memory state is
    /// authoritative (already loaded or just reloaded), and `false` while
    /// `.state.json` remains unreadable or `plugins_dir` is missing so callers
    /// never overwrite saved choices with an empty state.
    fn try_reload_unreadable_state_locked(&self, io: &MutexGuard<'_, ()>) -> bool {
        if !self.inner.state_unreadable.load(Ordering::SeqCst) {
            return true;
        }
        match State::load_checked(&self.inner.plugins_dir) {
            status::LoadState::Loaded {
                state: loaded,
                journal_pending,
                had_journal,
                root_pin,
            } => {
                self.install_loaded_state_locked(
                    io,
                    loaded,
                    journal_pending,
                    had_journal,
                    root_pin,
                );
                true
            }
            status::LoadState::RootMissing => {
                tracing::warn!(
                    "plugins: plugins folder is missing while .state.json is still unreadable; keeping guard active"
                );
                false
            }
            status::LoadState::Unreadable(err) => {
                tracing::warn!(
                    error = %err,
                    "plugins: .state.json is still unreadable; deferring state changes to avoid overwriting saved choices"
                );
                false
            }
        }
    }

    /// Reconcile any root swap OR pending `.state.json.rollback` journal on
    /// disk under `state_io` by resolving it against the recorded staged
    /// directory identity and publication evidence via [`State::load_checked`].
    ///
    /// - If `<data>/plugins` now points to a DIFFERENT real directory than
    ///   `user_root_pin`, stashes any acknowledged dirty state for the
    ///   previous root (keyed by its identity and retaining its live
    ///   [`snapshot::RootPin`] so Unix inode reuse can never restore it into a
    ///   different directory), immediately reloads the replacement root's
    ///   authoritative state, and never flushes the old root's grants into it.
    /// - Live callers (`auto_resign`, `prune_state_with`, `update_state`,
    ///   `commit_staged_new_plugin`) MUST call this before mutating
    ///   `.state.json` or signing a plugin so a replacement directory placed at
    ///   `<pending_id>` while a journal remained on disk loses ownership instead
    ///   of inheriting `own[pending_id]` or being signed with this device's key.
    fn reconcile_pending_journal_locked(&self, io: &MutexGuard<'_, ()>) -> JournalReconcile {
        let pinned_root = match snapshot::PinnedRoot::open_existing(&self.inner.plugins_dir) {
            Ok(root) => root,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return JournalReconcile::RootMissing;
            }
            Err(err) => {
                return JournalReconcile::Unavailable(err.to_string());
            }
        };
        let recorded_root_pin = lock(&self.inner.user_root_pin).clone();
        if !recorded_root_pin
            .as_ref()
            .is_some_and(|pin| pinned_root.matches_current_pin(pin, status::STATE_FILE))
        {
            if let Some(prev_pin) = recorded_root_pin
                && prev_pin.can_preserve_deferred()
                && self.inner.state_dirty.load(Ordering::SeqCst)
                && !self.inner.journal_pending.load(Ordering::SeqCst)
                && !self.inner.state_unreadable.load(Ordering::SeqCst)
            {
                let prev_state = lock(&self.inner.state).clone();
                self.stash_deferred_root_state(prev_pin, prev_state);
            }
            drop(pinned_root);
            return match State::load_checked(&self.inner.plugins_dir) {
                status::LoadState::Loaded {
                    state: loaded,
                    journal_pending,
                    had_journal,
                    root_pin,
                } => {
                    self.install_loaded_state_locked(
                        io,
                        loaded,
                        journal_pending,
                        had_journal,
                        root_pin,
                    );
                    if journal_pending {
                        self.schedule_transient_retry();
                        JournalReconcile::Pending
                    } else {
                        JournalReconcile::Clean
                    }
                }
                status::LoadState::RootMissing => JournalReconcile::RootMissing,
                status::LoadState::Unreadable(err) => {
                    tracing::warn!(
                        error = %err,
                        "plugins: swapped plugins root state could not be read; withholding grants"
                    );
                    *lock(&self.inner.state) = State::default();
                    *lock(&self.inner.user_root_pin) = None;
                    self.inner.state_unreadable.store(true, Ordering::SeqCst);
                    self.inner.state_dirty.store(false, Ordering::SeqCst);
                    self.inner.journal_pending.store(false, Ordering::SeqCst);
                    self.inner.state_gen.fetch_add(1, Ordering::SeqCst);
                    self.schedule_transient_retry();
                    JournalReconcile::Unavailable(STATE_UNREADABLE_ERROR.to_string())
                }
            };
        }
        match pinned_root.file_exists_in_root(status::STATE_ROLLBACK_FILE) {
            Ok(false) => {
                self.inner.journal_pending.store(false, Ordering::SeqCst);
                JournalReconcile::Clean
            }
            Ok(true) => {
                drop(pinned_root);
                match State::load_checked(&self.inner.plugins_dir) {
                    status::LoadState::Loaded {
                        state: recovered,
                        journal_pending,
                        had_journal,
                        root_pin,
                    } => {
                        self.install_loaded_state_locked(
                            io,
                            recovered,
                            journal_pending,
                            had_journal,
                            root_pin,
                        );
                        if journal_pending {
                            self.schedule_transient_retry();
                            JournalReconcile::Pending
                        } else {
                            JournalReconcile::Clean
                        }
                    }
                    status::LoadState::RootMissing => {
                        self.inner.state_dirty.store(true, Ordering::SeqCst);
                        self.inner.journal_pending.store(true, Ordering::SeqCst);
                        self.schedule_transient_retry();
                        JournalReconcile::RootMissing
                    }
                    status::LoadState::Unreadable(err) => {
                        tracing::warn!(
                            error = %err,
                            "plugins: pending rollback journal could not be read; deferring state writes"
                        );
                        self.inner.state_unreadable.store(true, Ordering::SeqCst);
                        self.schedule_transient_retry();
                        JournalReconcile::Unavailable(STATE_UNREADABLE_ERROR.to_string())
                    }
                }
            }
            Err(err) => {
                let missing = matches!(
                    std::fs::symlink_metadata(&self.inner.plugins_dir),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound
                );
                if missing {
                    JournalReconcile::RootMissing
                } else {
                    JournalReconcile::Unavailable(err)
                }
            }
        }
    }

    fn ensure_state_readable(&self) -> Result<(), RpcError> {
        let io = lock(&self.inner.state_io);
        if self.try_reload_unreadable_state_locked(&io) {
            Ok(())
        } else {
            Err(failed(STATE_UNREADABLE_ERROR))
        }
    }

    /// Verify `<data>/plugins` is available for a write without creating it
    /// yet (used before consuming a staged upload or starting a remote fetch).
    fn ensure_plugins_root_available_for_write(
        &self,
        allow_create_fresh: bool,
    ) -> Result<(), RpcError> {
        let io = lock(&self.inner.state_io);
        if !self.try_reload_unreadable_state_locked(&io) {
            return Err(failed(STATE_UNREADABLE_ERROR));
        }
        if zeron_update::is_real_dir(&self.inner.plugins_dir) {
            self.inner.user_root_initialized.store(true, Ordering::SeqCst);
            return Ok(());
        }
        let missing = matches!(
            std::fs::symlink_metadata(&self.inner.plugins_dir),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound
        );
        if missing
            && allow_create_fresh
            && !self.inner.user_root_initialized.load(Ordering::SeqCst)
        {
            return Ok(());
        }
        Err(failed(PLUGINS_ROOT_UNAVAILABLE_ERROR))
    }

    /// Ensure `<data>/plugins` is an existing real directory before creating
    /// child scratch/staging/plugin directories inside it. Only creates a
    /// brand-new root on a fresh install (`allow_create_fresh &&
    /// !user_root_initialized && !state_unreadable`); refuses to recreate a
    /// temporarily missing initialized root or follow a symlink/junction.
    fn ensure_plugins_root_for_write(&self, allow_create_fresh: bool) -> Result<(), RpcError> {
        let io = lock(&self.inner.state_io);
        if !self.try_reload_unreadable_state_locked(&io) {
            return Err(failed(STATE_UNREADABLE_ERROR));
        }
        if zeron_update::is_real_dir(&self.inner.plugins_dir) {
            self.inner.user_root_initialized.store(true, Ordering::SeqCst);
            return Ok(());
        }
        let missing = matches!(
            std::fs::symlink_metadata(&self.inner.plugins_dir),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound
        );
        if missing
            && allow_create_fresh
            && !self.inner.user_root_initialized.load(Ordering::SeqCst)
        {
            std::fs::create_dir_all(&self.inner.plugins_dir)
                .map_err(|_| failed("Couldn't make the plugins folder"))?;
            self.inner.user_root_initialized.store(true, Ordering::SeqCst);
            return Ok(());
        }
        Err(failed(PLUGINS_ROOT_UNAVAILABLE_ERROR))
    }

    fn schedule_transient_retry(&self) {
        if self.inner.shut_down.load(Ordering::SeqCst) {
            return;
        }
        let delay_to_spawn = {
            let mut r = lock(&self.inner.transient_retry);
            if self.inner.shut_down.load(Ordering::SeqCst) {
                return;
            }
            r.pending = true;
            r.epoch = r.epoch.wrapping_add(1);
            if !r.scheduled
                && lock(&self.inner.kick).is_some()
                && tokio::runtime::Handle::try_current().is_ok()
            {
                r.scheduled = true;
                let delay = transient_retry_delay(r.attempt);
                r.attempt = r.attempt.saturating_add(1);
                Some(delay)
            } else {
                None
            }
        };
        if let Some(delay) = delay_to_spawn
            && let Ok(runtime) = tokio::runtime::Handle::try_current()
        {
            let weak = Arc::downgrade(&self.inner);
            runtime.spawn(async move {
                tokio::time::sleep(delay).await;
                if let Some(inner) = weak.upgrade() {
                    let should_kick = {
                        let mut r = lock(&inner.transient_retry);
                        r.scheduled = false;
                        r.pending
                    };
                    if should_kick {
                        Plugins { inner }.kick(Kick::Rescan);
                    }
                }
            });
        }
    }

    /// Persist `state` while holding `state_io`.
    ///
    /// Opens `<data>/plugins/` ONCE via [`snapshot::PinnedRoot::open_existing`],
    /// verifies its exact OS directory identity on that open handle against
    /// `user_root_identity`, and writes `.state.json` strictly through that
    /// same handle (eliminating TOCTOU root-swap writes and never falling
    /// through on identity lookup errors). Only creates a brand-new
    /// `plugins_dir` when `allow_create_fresh` is true AND `plugins_dir` has
    /// never existed in this engine run (`!user_root_initialized`), verifying
    /// the newly created handle holds no pre-existing state or rollback file
    /// before writing.
    fn persist_state_locked(
        &self,
        _io: &MutexGuard<'_, ()>,
        state: &State,
        allow_create_fresh: bool,
        stash_if_missing: bool,
    ) -> Result<bool, String> {
        if self.inner.state_unreadable.load(Ordering::SeqCst) {
            return Err(STATE_UNREADABLE_ERROR.to_string());
        }
        let mut to_write = state.clone();
        let stamped_new = to_write.root_id.is_none();
        let root_id = to_write.root_id.get_or_insert_with(crate::new_id).clone();
        let bytes = serde_json::to_vec_pretty(&to_write).unwrap_or_default();
        let recorded_root = lock(&self.inner.user_root_pin).clone();
        let mark_dirty = || {
            self.inner.state_dirty.store(true, Ordering::SeqCst);
            let mut r = lock(&self.inner.transient_retry);
            r.epoch = r.epoch.wrapping_add(1);
        };
        let pinned = match snapshot::PinnedRoot::open_existing(&self.inner.plugins_dir) {
            Ok(root) => match recorded_root.as_ref() {
                Some(pin) if root.matches_pin_for_write(pin, status::STATE_FILE) => root,
                Some(_) => {
                    mark_dirty();
                    return Err(PLUGINS_ROOT_UNAVAILABLE_ERROR.to_string());
                }
                None => {
                    // An already-existing root appeared after reconciliation
                    // reported `RootMissing` (or before any root was loaded):
                    // refuse to overwrite its existing choices with fresh
                    // in-memory defaults until it is loaded and reconciled.
                    let mut r = lock(&self.inner.transient_retry);
                    r.epoch = r.epoch.wrapping_add(1);
                    return Err(PLUGINS_ROOT_UNAVAILABLE_ERROR.to_string());
                }
            },
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                if allow_create_fresh && !self.inner.user_root_initialized.load(Ordering::SeqCst) {
                    if let Some(parent) = self.inner.plugins_dir.parent() {
                        std::fs::create_dir_all(parent)
                            .map_err(|_| "Couldn't save your plugin choices".to_string())?;
                    }
                    match std::fs::create_dir(&self.inner.plugins_dir) {
                        Ok(()) => {}
                        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                            let mut r = lock(&self.inner.transient_retry);
                            r.epoch = r.epoch.wrapping_add(1);
                            return Err(PLUGINS_ROOT_UNAVAILABLE_ERROR.to_string());
                        }
                        Err(_) => {
                            mark_dirty();
                            return Err("Couldn't save your plugin choices".to_string());
                        }
                    }
                    let root = snapshot::PinnedRoot::open_existing(&self.inner.plugins_dir)
                        .map_err(|_| {
                            mark_dirty();
                            PLUGINS_ROOT_UNAVAILABLE_ERROR.to_string()
                        })?;
                    if root.file_exists_in_root(status::STATE_FILE).unwrap_or(true)
                        || root
                            .file_exists_in_root(status::STATE_ROLLBACK_FILE)
                            .unwrap_or(true)
                    {
                        let mut r = lock(&self.inner.transient_retry);
                        r.epoch = r.epoch.wrapping_add(1);
                        return Err(PLUGINS_ROOT_UNAVAILABLE_ERROR.to_string());
                    }
                    root
                } else {
                    if stash_if_missing {
                        if let Some(root_pin) = recorded_root {
                            if !root_pin.can_preserve_deferred() {
                                // On platforms without a held directory fd
                                // (Windows), a root with no persisted `root_id`
                                // cannot prove continuity on return: refuse to
                                // acknowledge an un-reassociable deferred write.
                                return Err(PLUGINS_ROOT_UNAVAILABLE_ERROR.to_string());
                            }
                            self.stash_deferred_root_state(root_pin, state.clone());
                        }
                    }
                    mark_dirty();
                    return Ok(false);
                }
            }
            Err(_) => {
                mark_dirty();
                return Err(PLUGINS_ROOT_UNAVAILABLE_ERROR.to_string());
            }
        };
        match pinned.write_private_in_root(status::STATE_FILE, &bytes) {
            Ok(()) => {
                let pin = pinned.pin().with_state_provenance(true, Some(&root_id));
                let id = pin.identity();
                if stamped_new {
                    lock(&self.inner.state).root_id = Some(root_id);
                }
                *lock(&self.inner.user_root_pin) = Some(pin);
                lock(&self.inner.deferred_root_states).remove(&id);
                self.inner.user_root_initialized.store(true, Ordering::SeqCst);
                self.inner.state_dirty.store(false, Ordering::SeqCst);
                Ok(true)
            }
            Err(err) => {
                mark_dirty();
                Err(err)
            }
        }
    }

    /// Reconcile root state, open a single [`snapshot::PinnedRoot`] verified to
    /// match that reconciled root, enumerate its plugin subdirectories strictly
    /// through that open handle, and prune/flush `.state.json` under `state_io`
    /// so subsequent plugin inspection and snapshot publication are bound to
    /// the exact same root handle and state snapshot.
    fn prune_state_with(
        &self,
        builtin_present: Option<&std::collections::BTreeSet<String>>,
    ) -> PrunedUserRoot {
        let io = lock(&self.inner.state_io);
        let open_and_list = || -> Result<(snapshot::PinnedRoot, Vec<String>), PinnedUserRootError> {
            let root = snapshot::PinnedRoot::open_existing(&self.inner.plugins_dir).map_err(|err| {
                if err.kind() == std::io::ErrorKind::NotFound {
                    PinnedUserRootError::NotFound
                } else if zeron_update::is_transient_io_error(&err) {
                    PinnedUserRootError::Transient(err.to_string())
                } else {
                    PinnedUserRootError::Invalid(err.to_string())
                }
            })?;
            let names = root.list_child_dirs().map_err(|err| match err {
                snapshot::ListChildDirsError::Transient(msg) => PinnedUserRootError::Transient(msg),
                snapshot::ListChildDirsError::Invalid(msg) => PinnedUserRootError::Invalid(msg),
            })?;
            Ok((root, names))
        };
        if !self.try_reload_unreadable_state_locked(&io) {
            let pinned = open_and_list();
            if pinned.is_ok() {
                self.inner.user_root_initialized.store(true, Ordering::SeqCst);
            }
            return PrunedUserRoot {
                pinned,
                state: lock(&self.inner.state).clone(),
                state_indeterminate: true,
                root_changed: false,
            };
        }
        match self.reconcile_pending_journal_locked(&io) {
            JournalReconcile::Clean => {
                let _ = self.apply_revocation_reset_locked(&io);
            }
            JournalReconcile::RootMissing
                if !self.inner.journal_pending.load(Ordering::SeqCst) =>
            {
                let _ = self.apply_revocation_reset_locked(&io);
            }
            JournalReconcile::Pending => {
                self.schedule_transient_retry();
                let expected_pin = lock(&self.inner.user_root_pin).clone();
                let pinned = open_and_list();
                if let Ok((ref root, _)) = pinned {
                    self.inner.user_root_initialized.store(true, Ordering::SeqCst);
                    if !expected_pin
                        .as_ref()
                        .is_some_and(|pin| root.matches_current_pin(pin, status::STATE_FILE))
                    {
                        return PrunedUserRoot {
                            pinned: Err(PinnedUserRootError::Transient(
                                PLUGINS_ROOT_UNAVAILABLE_ERROR.to_string(),
                            )),
                            state: lock(&self.inner.state).clone(),
                            state_indeterminate: false,
                            root_changed: true,
                        };
                    }
                }
                return PrunedUserRoot {
                    pinned,
                    state: lock(&self.inner.state).clone(),
                    state_indeterminate: false,
                    root_changed: false,
                };
            }
            JournalReconcile::RootMissing | JournalReconcile::Unavailable(_) => {
                // Journal or root identity could not be verified: withhold
                // cached ownership/trust grants for this scan until retry!
                self.schedule_transient_retry();
                let pinned = open_and_list();
                if pinned.is_ok() {
                    self.inner.user_root_initialized.store(true, Ordering::SeqCst);
                }
                return PrunedUserRoot {
                    pinned,
                    state: lock(&self.inner.state).clone(),
                    state_indeterminate: true,
                    root_changed: false,
                };
            }
        }
        let expected_pin = lock(&self.inner.user_root_pin).clone();
        let pinned = open_and_list();
        if let Ok((ref root, _)) = pinned {
            self.inner.user_root_initialized.store(true, Ordering::SeqCst);
            if !expected_pin
                .as_ref()
                .is_some_and(|pin| root.matches_current_pin(pin, status::STATE_FILE))
            {
                return PrunedUserRoot {
                    pinned: Err(PinnedUserRootError::Transient(
                        PLUGINS_ROOT_UNAVAILABLE_ERROR.to_string(),
                    )),
                    state: lock(&self.inner.state).clone(),
                    state_indeterminate: false,
                    root_changed: true,
                };
            }
        }
        let user_present: Option<std::collections::BTreeSet<String>> = pinned
            .as_ref()
            .ok()
            .map(|(_, names)| names.iter().cloned().collect());
        let (pruned, current_state) = {
            let mut state = lock(&self.inner.state);
            let before = state.clone();
            if !state.builtin_off_migrated
                && let (Some(users), Some(builtins)) = (user_present.as_ref(), builtin_present)
            {
                // Migrate legacy ≤0.3.23 built-in `off` decisions recorded in
                // `decisions` before `builtin_off` was separated from user
                // trust grants. When a user folder shares the same ID, copy the
                // disable choice into `builtin_off` while retaining the user-side
                // decision so removing the conflicting user folder later still
                // keeps the built-in disabled.
                for id in builtins {
                    if state
                        .decisions
                        .get(id)
                        .is_some_and(|d| d.off && d.author_key.is_none())
                    {
                        state.builtin_off.insert(id.clone());
                        if !users.contains(id) {
                            state.decisions.remove(id);
                        }
                    }
                }
                state.builtin_off_migrated = true;
            }
            if let Some(builtins) = builtin_present {
                state.builtin_off.retain(|id| builtins.contains(id));
                state.builtin_on.retain(|id| builtins.contains(id));
            }
            if let Some(users) = user_present.as_ref() {
                let state = &mut *state;
                state.own.retain(|id| users.contains(id));
                state.pending_resign.retain(|id| state.own.contains(id));
                let hold_legacy_builtin_off =
                    !state.builtin_off_migrated && builtin_present.is_none();
                state.decisions.retain(|id, d| {
                    users.contains(id)
                        || (hold_legacy_builtin_off && d.off && d.author_key.is_none())
                });
            }
            (*state != before, state.clone())
        };
        if pruned {
            tracing::info!("plugins: forgot decisions for plugins that are gone");
            if user_present.is_some() {
                if let Err(error) = self.persist_state_locked(&io, &current_state, false, true) {
                    tracing::warn!(%error, "plugins: couldn't save pruned choices");
                }
            } else {
                // Never call `create_dir_all` while the user plugins root is
                // missing or unavailable: defer until the user root returns
                // cleanly so we never recreate `<data>/plugins/` empty and
                // wipe user grants on the next scan.
                if let Some(root_pin) = lock(&self.inner.user_root_pin).clone()
                    && root_pin.can_preserve_deferred()
                {
                    self.stash_deferred_root_state(root_pin, current_state.clone());
                }
                self.inner.state_dirty.store(true, Ordering::SeqCst);
            }
        } else if user_present.is_some() && self.inner.state_dirty.load(Ordering::SeqCst) {
            if let Err(error) = self.persist_state_locked(&io, &current_state, false, true) {
                tracing::warn!(%error, "plugins: couldn't flush deferred choices");
            }
        }
        PrunedUserRoot {
            pinned,
            state: current_state,
            state_indeterminate: false,
            root_changed: false,
        }
    }

    pub async fn rescan(&self) {
        if self.inner.shut_down.load(Ordering::SeqCst) {
            return;
        }
        let guard = Arc::clone(&self.inner.scan_lock).lock_owned().await;
        if self.inner.shut_down.load(Ordering::SeqCst) {
            return;
        }
        let this = self.clone();
        // Run the blocking scan and publication in a spawned task that owns
        // `scan_lock` so cancelling/dropping an RPC caller stops waiting
        // without releasing `scan_lock` while blocking work can still mutate
        // `.state.json` or publish.
        let _ = tokio::spawn(async move {
            this.rescan_with_guard(guard).await;
        })
        .await;
    }

    async fn rescan_with_guard(&self, _guard: tokio::sync::OwnedMutexGuard<()>) {
        if self.inner.shut_down.load(Ordering::SeqCst) {
            return;
        }
        let mut published_outcome: Option<ScanOutcome> = None;
        for attempt in 0..2 {
            if self.inner.shut_down.load(Ordering::SeqCst) {
                return;
            }
            let this = self.clone();
            let Ok(mut outcome) = tokio::task::spawn_blocking(move || this.scan_blocking()).await
            else {
                return;
            };
            if self.inner.shut_down.load(Ordering::SeqCst) {
                return;
            }
            if outcome.root_changed {
                if attempt == 0 {
                    continue;
                }
                self.schedule_transient_retry();
                self.kick(Kick::Rescan);
                return;
            }
            let mut matched_user_pin: Option<snapshot::RootPin> = None;
            let root_still_matches = match outcome.scanned_user_root.as_ref() {
                Some(pinned) => {
                    if pinned.check_root_path(&self.inner.plugins_dir)
                        != snapshot::RootPathMatch::Matches
                    {
                        false
                    } else if outcome.state_unreadable {
                        matched_user_pin = Some(pinned.pin());
                        true
                    } else {
                        let current = lock(&self.inner.user_root_pin).clone();
                        if current
                            .as_ref()
                            .is_some_and(|pin| pinned.matches_current_pin(pin, status::STATE_FILE))
                        {
                            matched_user_pin = current;
                            true
                        } else {
                            false
                        }
                    }
                }
                None => true,
            };
            if !root_still_matches {
                // Discard scan whose user root changed before publication.
                if attempt == 0 {
                    continue;
                }
                self.schedule_transient_retry();
                self.kick(Kick::Rescan);
                return;
            }
            #[cfg(test)]
            if let Some(hook) = lock(&self.inner.publish_before_snapshot_lock_hook).take() {
                hook();
            }
            enum PublishResult {
                Published,
                StaleRevocation,
                ShutDown,
            }
            // Serialize scan publication against shutdown and concurrent
            // signing-key revocation epoch advances under `snapshot`.
            let publish_result = {
                let mut snap = lock(&self.inner.snapshot);
                if self.inner.shut_down.load(Ordering::SeqCst) {
                    PublishResult::ShutDown
                } else {
                    let live_epoch_now = self.inner.revocation_epoch.load(Ordering::SeqCst);
                    let pending_reset_now = self
                        .inner
                        .revocation_epoch_unreadable
                        .load(Ordering::SeqCst)
                        || self.inner.revocation_write_pending.load(Ordering::SeqCst);
                    let revocation_advanced = live_epoch_now > outcome.live_epoch_at_scan
                        || (!outcome.stripped_for_revocation && pending_reset_now);
                    if revocation_advanced {
                        PublishResult::StaleRevocation
                    } else {
                        let changed = snap.revision == 0
                            || snap.roots_ready != outcome.roots_ready
                            || snap.builtin_integrity_failed != outcome.builtin_integrity_failed
                            || snap.state_unreadable != outcome.state_unreadable
                            || snap.entries.len() != outcome.entries.len()
                            || snap.entries.iter().zip(&outcome.entries).any(|(a, b)| {
                                serde_json::to_value(&a.item).ok()
                                    != serde_json::to_value(&b.item).ok()
                            });
                        if changed {
                            snap.revision += 1;
                        }
                        snap.entries = std::mem::take(&mut outcome.entries);
                        if outcome.scanned_user_root.is_some() || outcome.roots_ready.0 {
                            snap.user_root_pin = matched_user_pin;
                        }
                        snap.revocation_epoch = outcome.revocation_epoch;
                        snap.roots_ready = outcome.roots_ready;
                        snap.builtin_integrity_failed = outcome.builtin_integrity_failed;
                        snap.state_unreadable = outcome.state_unreadable;
                        self.inner.scanned.store(true, Ordering::SeqCst);
                        self.publish_list_locked(&snap);
                        PublishResult::Published
                    }
                }
            };
            match publish_result {
                PublishResult::ShutDown => return,
                PublishResult::StaleRevocation => {
                    if attempt == 0 {
                        continue;
                    }
                    self.schedule_transient_retry();
                    self.kick(Kick::Rescan);
                    return;
                }
                PublishResult::Published => {
                    published_outcome = Some(outcome);
                    break;
                }
            }
        }
        if self.inner.shut_down.load(Ordering::SeqCst) {
            return;
        }
        let Some(outcome) = published_outcome else {
            self.schedule_transient_retry();
            return;
        };
        self.refresh_on_watches();
        self.publish_tools();
        self.sync_services();
        self.spawn_lookups(outcome.owed);
        if self.inner.shut_down.load(Ordering::SeqCst) {
            return;
        }
        if outcome.keeps && !self.inner.sweep_scheduled.swap(true, Ordering::SeqCst) {
            let weak = Arc::downgrade(&self.inner);
            tokio::spawn(async move {
                tokio::time::sleep(snapshot::KEEP_PREVIOUS + Duration::from_secs(1)).await;
                if let Some(inner) = weak.upgrade() {
                    inner.sweep_scheduled.store(false, Ordering::SeqCst);
                    Plugins { inner }.kick(Kick::Rescan);
                }
            });
        }
        if outcome.transient_retry {
            self.schedule_transient_retry();
        } else {
            let reset_pending = self.revocation_reset_pending()
                && (outcome.roots_ready.0
                    || self.inner.user_root_initialized.load(Ordering::SeqCst)
                    || self.inner.revocation_epoch_unreadable.load(Ordering::SeqCst)
                    || self.inner.revocation_write_pending.load(Ordering::SeqCst));
            let has_deferred_resign = !lock(&self.inner.deferred_resign).is_empty();
            let need_retry = {
                let mut r = lock(&self.inner.transient_retry);
                if r.epoch == outcome.retry_epoch_before
                    && !self.inner.state_dirty.load(Ordering::SeqCst)
                    && !self.inner.state_unreadable.load(Ordering::SeqCst)
                    && !reset_pending
                    && !has_deferred_resign
                {
                    r.pending = false;
                    r.attempt = 0;
                    false
                } else {
                    true
                }
            };
            if need_retry {
                self.schedule_transient_retry();
            }
        }
    }

    async fn ensure_scanned(&self) {
        if !self.inner.scanned.load(Ordering::SeqCst) {
            self.rescan().await;
        }
    }

    fn list_value_from(&self, snap: &ScanSnapshot) -> serde_json::Value {
        let stale = self.snapshot_grants_stale(snap);
        let items: Vec<scan::PluginItem> = snap
            .entries
            .iter()
            .map(|e| {
                if stale {
                    self.effective_entry_for_snapshot(snap, e).item
                } else {
                    e.item.clone()
                }
            })
            .collect();
        let (user_ready, builtin_ready) = snap.roots_ready;
        serde_json::json!({
            "instance": self.inner.instance_id,
            "revision": snap.revision,
            "dirs": {
                "plugins": self.inner.plugins_dir.display().to_string(),
                "templates": self.inner.data_dir.join(TEMPLATES_DIR).display().to_string(),
            },
            "roots": {
                "user": user_ready,
                "builtin": builtin_ready,
                "builtin_integrity_failed": snap.builtin_integrity_failed,
                "state_unreadable": snap.state_unreadable,
            },
            "plugins": items,
            "key_notices": snap.key_notices,
        })
    }

    fn list_value(&self) -> serde_json::Value {
        let snap = lock(&self.inner.snapshot);
        self.list_value_from(&snap)
    }

    fn publish_list_locked(&self, snap: &ScanSnapshot) {
        let value = self.list_value_from(snap);
        let next_rev = snap.revision;
        self.inner.list_tx.send_if_modified(|current| {
            let cur_rev = current["revision"].as_u64().unwrap_or(0);
            if next_rev < cur_rev || *current == value {
                return false;
            }
            *current = value;
            true
        });
    }

    fn tools_value_from(&self, snap: &ScanSnapshot, device_name: String) -> serde_json::Value {
        let window = self.inner.tools.serve.is_open();
        let tools: Vec<serde_json::Value> = snap
            .entries
            .iter()
            .map(|e| self.effective_entry_for_snapshot(snap, e))
            .filter(|e| e.allows("tools"))
            .flat_map(|e| {
                let open = window || service_plan(&e).is_some();
                let id = e.item.id.clone();
                let name = e.item.name.clone();
                e.item.tools.into_iter().map(move |tool| {
                    serde_json::json!({
                        "plugin": id,
                        "plugin_name": name,
                        "tool": tool.name,
                        "mcp_name": mcp_name(&id, &tool.name),
                        "description": tool.description,
                        "input": tool.input,
                        "open": open,
                    })
                })
            })
            .collect();
        serde_json::json!({
            "device": { "id": self.inner.device_id, "name": device_name },
            "tools": tools,
        })
    }

    fn tools_value(&self) -> serde_json::Value {
        let device_name = self.device_name(&self.inner.device_id);
        let snap = lock(&self.inner.snapshot);
        self.tools_value_from(&snap, device_name)
    }

    fn publish_tools(&self) {
        let device_name = self.device_name(&self.inner.device_id);
        let snap = lock(&self.inner.snapshot);
        let value = self.tools_value_from(&snap, device_name);
        self.inner.tools_tx.send_if_modified(|current| {
            if *current == value {
                return false;
            }
            *current = value;
            true
        });
    }

    fn spawn_lookups(&self, keys_owed: Vec<String>) {
        if self.inner.shut_down.load(Ordering::SeqCst) {
            return;
        }
        let (Some(directory), Some(account)) = (self.directory(), self.account()) else {
            return;
        };
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        for key in keys_owed {
            let recently_failed = lock(&self.inner.lookup_failed)
                .get(&key)
                .is_some_and(|at| at.elapsed() < LOOKUP_RETRY);
            if recently_failed || !lock(&self.inner.lookups).insert(key.clone()) {
                continue;
            }
            let this = self.clone();
            let directory = directory.clone();
            let account = account.clone();
            runtime.spawn(async move {
                this.look_up(directory.as_ref(), &key, &account).await;
                lock(&this.inner.lookups).remove(&key);
                this.kick(Kick::Rescan);
            });
        }
    }

    async fn look_up(
        &self,
        directory: &dyn KeyDirectory,
        key: &str,
        account: &str,
    ) -> Option<CachedKey> {
        match directory.lookup(key).await {
            Ok(lookup) => {
                let entry = CachedKey::from_lookup(&lookup, account, now_secs());
                let cache = {
                    let mut cache = lock(&self.inner.cache);
                    cache.0.insert(key.to_owned(), entry.clone());
                    cache.clone()
                };
                cache.save(&self.inner.data_dir);
                lock(&self.inner.lookup_failed).remove(key);
                Some(entry)
            }
            Err(error) => {
                tracing::debug!(%error, "plugins: key lookup failed");
                lock(&self.inner.lookup_failed).insert(key.to_owned(), Instant::now());
                None
            }
        }
    }

    pub fn author_of(&self, key: &str) -> Author {
        let cache = lock(&self.inner.cache).clone();
        let own_key = signing::load_key(&self.inner.data_dir).map(|k| k.public());
        let account = self.account();
        let gave_up = self.directory().is_none()
            || account.is_none()
            || lock(&self.inner.lookup_failed).contains_key(key);
        let resolved = keys::resolve_cached(&cache, key, own_key.as_deref(), account.as_deref(), now_secs(), gave_up);
        if resolved.is_err() {
            self.spawn_lookups(vec![key.to_owned()]);
        }
        keys::for_granting(resolved, gave_up)
    }

    fn with_template_authors(&self, mut reply: serde_json::Value) -> serde_json::Value {
        let Some(list) = reply.get_mut("templates").and_then(|t| t.as_array_mut()) else {
            return reply;
        };
        let dir = self.inner.data_dir.join(TEMPLATES_DIR);
        for entry in list.iter_mut() {
            if let Some(key) = entry["imported"]["key"].as_str().map(str::to_owned) {
                entry["imported"]["author"] = serde_json::json!(self.author_of(&key));
            }
            if let Some(source) = entry["imported"]
                .as_object_mut()
                .and_then(|i| i.remove("source"))
                .and_then(|s| serde_json::from_value::<install::Source>(s).ok())
            {
                entry["imported"]["source"] = source.shown();
            }
            if let (Some(id), Some(hash)) = (entry["id"].as_str(), entry["imported"]["hash"].as_str())
                && let Some(found) = template_packages::found(&dir, id, hash)
            {
                entry["update"] = found.shown();
            }
        }
        let pending: Vec<serde_json::Value> = template_packages::pending(&dir)
            .into_iter()
            .map(|mut p| {
                if let Some(key) = p["key"].as_str().map(str::to_owned) {
                    p["author"] = serde_json::json!(self.author_of(&key));
                }
                p
            })
            .collect();
        reply["pending"] = serde_json::json!(pending);
        reply
    }

    async fn resolve_now(&self, key: &str) -> Author {
        let own_key = signing::load_key(&self.inner.data_dir).map(|k| k.public());
        let account = self.account();
        let cached = {
            let cache = lock(&self.inner.cache);
            keys::resolve_cached(
                &cache,
                key,
                own_key.as_deref(),
                account.as_deref(),
                now_secs(),
                false,
            )
        };
        if let Ok(author) = cached {
            return author;
        }
        let (Some(directory), Some(account)) = (self.directory(), account) else {
            return Author::unknown(keys::COULD_NOT_CHECK);
        };
        match tokio::time::timeout(
            LOOKUP_NOW_TIMEOUT,
            self.look_up(directory.as_ref(), key, &account),
        )
        .await
        {
            Ok(Some(entry)) => entry.author(),
            _ => Author::unknown(keys::COULD_NOT_CHECK),
        }
    }

    pub(super) async fn same_account(&self, old: &str, new: &str) -> bool {
        if old == new {
            return false;
        }
        let (Some(directory), Some(account)) = (self.directory(), self.account()) else {
            return false;
        };
        let look = |key: &str| {
            let (directory, account, key) = (directory.clone(), account.clone(), key.to_owned());
            async move { tokio::time::timeout(LOOKUP_NOW_TIMEOUT, self.look_up(directory.as_ref(), &key, &account)).await.ok().flatten() }
        };
        let (Some(old), Some(new)) = (look(old).await, look(new).await) else {
            return false;
        };
        keys::same_account(&old, &new)
    }

    fn entry(&self, id: &str) -> Option<Entry> {
        self.entry_with_context(id).map(|(entry, _, _)| entry)
    }

    fn entry_with_context(&self, id: &str) -> Option<(Entry, Option<snapshot::RootPin>, u64)> {
        let snap = lock(&self.inner.snapshot);
        let raw = snap
            .entries
            .iter()
            .find(|e| e.item.id == id && e.item.builtin)
            .or_else(|| snap.entries.iter().find(|e| e.item.id == id))?;
        let entry = self.effective_entry_for_snapshot(&snap, raw);
        Some((entry, snap.user_root_pin.clone(), snap.revocation_epoch))
    }

    fn item(&self, id: &str) -> Result<RpcReply, RpcError> {
        let entry = self
            .entry(id)
            .ok_or_else(|| failed(format!("There's no plugin {id}")))?;
        RpcReply::value(&entry.item)
    }

    fn update_state(&self, change: impl FnOnce(&mut State)) -> Result<(), RpcError> {
        self.try_update_state(|state| {
            change(state);
            Ok(())
        })
    }

    fn try_update_state(
        &self,
        change: impl FnOnce(&mut State) -> Result<(), RpcError>,
    ) -> Result<(), RpcError> {
        let io = lock(&self.inner.state_io);
        if !self.try_reload_unreadable_state_locked(&io) {
            return Err(failed(STATE_UNREADABLE_ERROR));
        }
        match self.reconcile_pending_journal_locked(&io) {
            JournalReconcile::Clean => {
                if let Err(err) = self.apply_revocation_reset_locked(&io) {
                    return Err(failed(err));
                }
            }
            JournalReconcile::RootMissing
                if !self.inner.journal_pending.load(Ordering::SeqCst) =>
            {
                if self.inner.user_root_initialized.load(Ordering::SeqCst) {
                    if let Err(err) = self.apply_revocation_reset_locked(&io) {
                        return Err(failed(err));
                    }
                } else {
                    let _ = self.sync_revocation_epoch_from_disk();
                    if self
                        .inner
                        .revocation_epoch_unreadable
                        .load(Ordering::SeqCst)
                        || self.inner.revocation_write_pending.load(Ordering::SeqCst)
                    {
                        self.schedule_transient_retry();
                        return Err(failed("Couldn't verify signing key revocation state"));
                    }
                }
            }
            JournalReconcile::Pending | JournalReconcile::RootMissing => {
                self.schedule_transient_retry();
                return Err(failed("Couldn't save your plugin choices"));
            }
            JournalReconcile::Unavailable(msg) => {
                self.schedule_transient_retry();
                return Err(failed(msg));
            }
        }
        let recorded_root_before = lock(&self.inner.user_root_pin)
            .as_ref()
            .map(snapshot::RootPin::identity);
        let fresh_epoch = if recorded_root_before.is_none()
            && !self.inner.user_root_initialized.load(Ordering::SeqCst)
        {
            Some(self.inner.revocation_epoch.load(Ordering::SeqCst))
        } else {
            None
        };
        let (before, state) = {
            let mut state = lock(&self.inner.state);
            let before = state.clone();
            if let Err(err) = change(&mut state) {
                *state = before;
                return Err(err);
            }
            if let Some(epoch) = fresh_epoch {
                strip_own_outside_sandbox(&mut state);
                state.revocation_epoch = state.revocation_epoch.max(epoch);
            }
            self.inner.state_gen.fetch_add(1, Ordering::SeqCst);
            (before, state.clone())
        };
        match self.persist_state_locked(&io, &state, true, true) {
            Ok(true) => Ok(()),
            Ok(false) => {
                tracing::warn!(
                    "plugins: plugins folder is temporarily missing; deferring state save until it returns"
                );
                self.schedule_transient_retry();
                Ok(())
            }
            Err(err) => {
                if recorded_root_before.is_none() {
                    *lock(&self.inner.state) = before;
                    self.inner.state_gen.fetch_add(1, Ordering::SeqCst);
                }
                self.schedule_transient_retry();
                Err(failed(err))
            }
        }
    }

    pub(super) fn try_update_state_in_pinned(
        &self,
        pinned: &snapshot::PinnedRoot,
        change: impl FnOnce(&mut State) -> Result<(), RpcError>,
    ) -> Result<(), RpcError> {
        let io = lock(&self.inner.state_io);
        if !self.try_reload_unreadable_state_locked(&io) {
            return Err(failed(STATE_UNREADABLE_ERROR));
        }
        if !pinned.root_matches_path(&self.inner.plugins_dir) {
            self.schedule_transient_retry();
            return Err(failed(PLUGINS_ROOT_UNAVAILABLE_ERROR));
        }
        match self.reconcile_pending_journal_locked(&io) {
            JournalReconcile::Clean => {
                if let Err(err) = self.apply_revocation_reset_locked(&io) {
                    return Err(failed(err));
                }
            }
            JournalReconcile::RootMissing
                if !self.inner.journal_pending.load(Ordering::SeqCst) =>
            {
                if self.inner.user_root_initialized.load(Ordering::SeqCst) {
                    if let Err(err) = self.apply_revocation_reset_locked(&io) {
                        return Err(failed(err));
                    }
                } else {
                    let _ = self.sync_revocation_epoch_from_disk();
                    if self
                        .inner
                        .revocation_epoch_unreadable
                        .load(Ordering::SeqCst)
                        || self.inner.revocation_write_pending.load(Ordering::SeqCst)
                    {
                        self.schedule_transient_retry();
                        return Err(failed("Couldn't verify signing key revocation state"));
                    }
                }
            }
            JournalReconcile::Pending | JournalReconcile::RootMissing => {
                self.schedule_transient_retry();
                return Err(failed("Couldn't save your plugin choices"));
            }
            JournalReconcile::Unavailable(msg) => {
                self.schedule_transient_retry();
                return Err(failed(msg));
            }
        }
        if !pinned.root_matches_path(&self.inner.plugins_dir) {
            self.schedule_transient_retry();
            return Err(failed(PLUGINS_ROOT_UNAVAILABLE_ERROR));
        }
        let recorded_root = lock(&self.inner.user_root_pin).clone();
        match recorded_root.as_ref() {
            Some(pin) => {
                if !pinned.matches_pin_for_write(pin, status::STATE_FILE) {
                    self.schedule_transient_retry();
                    return Err(failed(PLUGINS_ROOT_UNAVAILABLE_ERROR));
                }
            }
            None => {
                if pinned.file_exists_in_root(status::STATE_FILE).unwrap_or(true)
                    || pinned
                        .file_exists_in_root(status::STATE_ROLLBACK_FILE)
                        .unwrap_or(true)
                {
                    self.schedule_transient_retry();
                    return Err(failed(PLUGINS_ROOT_UNAVAILABLE_ERROR));
                }
            }
        }
        let mut next_state = lock(&self.inner.state).clone();
        change(&mut next_state)?;
        if recorded_root.is_none() {
            let epoch = self.inner.revocation_epoch.load(Ordering::SeqCst);
            strip_own_outside_sandbox(&mut next_state);
            next_state.revocation_epoch = next_state.revocation_epoch.max(epoch);
        }
        let root_id = next_state.root_id.get_or_insert_with(crate::new_id).clone();
        let bytes = serde_json::to_vec_pretty(&next_state).unwrap_or_default();
        pinned
            .write_private_in_root(status::STATE_FILE, &bytes)
            .map_err(|err| {
                self.schedule_transient_retry();
                failed(err)
            })?;
        let pin = pinned.pin().with_state_provenance(true, Some(&root_id));
        let id = pin.identity();
        *lock(&self.inner.state) = next_state;
        self.inner.state_gen.fetch_add(1, Ordering::SeqCst);
        *lock(&self.inner.user_root_pin) = Some(pin);
        lock(&self.inner.deferred_root_states).remove(&id);
        self.inner.user_root_initialized.store(true, Ordering::SeqCst);
        self.inner.state_dirty.store(false, Ordering::SeqCst);
        Ok(())
    }

    /// Commit a privately staged `NewPlugin` directory (`staged`) and its
    /// `own[id]` grant atomically under `state_io`:
    /// 1. Verifies the live `plugins_dir` still resolves to `staged`'s pinned
    ///    root and that `id` does not yet exist inside that root.
    /// 2. If any prior unresolved rollback journal (`.state.json.rollback`) or
    ///    `state_dirty` flag exists, flushes the authoritative in-memory
    ///    `previous` state to `.state.json` (synced) and unlinks the prior
    ///    journal (synced) FIRST; if that flush fails (e.g. a persistent
    ///    Windows sharing lock on `.state.json`), aborts immediately WITHOUT
    ///    overwriting or unlinking the existing rollback journal.
    /// 3. Writes a structured [`status::StateRollbackJournal`] containing BOTH
    ///    `previous` and `committed` together with `staged.temp_identity()` and
    ///    `sha256(signed_bytes)` to `.state.json.rollback` (synced with a
    ///    directory durability barrier) BEFORE updating `.state.json` (synced).
    /// 4. Atomically publishes `.new-<id>-<uuid>` -> `<id>` via strict
    ///    no-replace rename (`RENAME_EXCL` / `RENAME_NOREPLACE` /
    ///    `ReplaceIfExists = 0`).
    /// 5. On publish failure, writes `previous` back to `.state.json` (synced)
    ///    and unlinks `.state.json.rollback` ONLY IF restoring `.state.json`
    ///    succeeded; otherwise retains `.state.json.rollback` on disk and
    ///    schedules retry so recovery on restart rolls back to `previous`.
    /// 6. On publish success, syncs the pinned root directory and unlinks
    ///    `.state.json.rollback` (synced); even if crash or `EROFS` prevents
    ///    unlinking the journal, restart verifies `(<id>'s OS identity,
    ///    zeron-plugin.json sha256)` against the journal and preserves
    ///    `own[id]`.
    fn commit_staged_new_plugin(
        &self,
        mut staged: snapshot::StagedDirTree,
        id: &str,
        signed_bytes: Vec<u8>,
        signing_key: &str,
    ) -> Result<(), RpcError> {
        let io = lock(&self.inner.state_io);
        if !self.try_reload_unreadable_state_locked(&io) {
            staged.cleanup();
            return Err(failed(STATE_UNREADABLE_ERROR));
        }

        // Layer 1: Always reconcile any root swap or pending rollback journal
        // under `state_io` AND flush any pending outside-sandbox reset BEFORE
        // checking that `staged.root()` matches the exact loaded root identity
        // (so a root swap before the next scan can NEVER copy the previous
        // root's cached ownership/decisions into a replacement root).
        match self.reconcile_pending_journal_locked(&io) {
            JournalReconcile::Clean => {}
            JournalReconcile::Pending => {
                self.inner.state_dirty.store(true, Ordering::SeqCst);
                self.inner.journal_pending.store(true, Ordering::SeqCst);
                self.schedule_transient_retry();
                staged.cleanup();
                return Err(failed("Couldn't save your plugin choices"));
            }
            JournalReconcile::RootMissing | JournalReconcile::Unavailable(_) => {
                self.schedule_transient_retry();
                staged.cleanup();
                return Err(failed(PLUGINS_ROOT_UNAVAILABLE_ERROR));
            }
        }
        if let Err(err) = self.apply_revocation_reset_locked(&io) {
            staged.cleanup();
            return Err(failed(err));
        }
        let staged_root_id = staged.root().identity();
        if !lock(&self.inner.user_root_pin)
            .as_ref()
            .is_some_and(|pin| staged.root().matches_pin_for_write(pin, status::STATE_FILE))
            || staged.root().check_root_path(&self.inner.plugins_dir)
                != snapshot::RootPathMatch::Matches
        {
            staged.cleanup();
            return Err(failed(PLUGINS_ROOT_UNAVAILABLE_ERROR));
        }
        match staged
            .root()
            .file_exists_in_root(status::STATE_ROLLBACK_FILE)
        {
            Ok(false) => {}
            Ok(true) | Err(_) => {
                self.inner.state_dirty.store(true, Ordering::SeqCst);
                self.inner.journal_pending.store(true, Ordering::SeqCst);
                self.schedule_transient_retry();
                staged.cleanup();
                return Err(failed("Couldn't save your plugin choices"));
            }
        }
        match staged.target_missing() {
            Ok(true) => {}
            Ok(false) => {
                staged.cleanup();
                return Err(failed(format!("There's already a plugin called {id}")));
            }
            Err(_) => {
                staged.cleanup();
                return Err(failed(format!("Couldn't make the folder for {id}")));
            }
        }
        // `<id>` was just confirmed absent inside the exact loaded pinned root:
        // scrub any stale unpruned ownership/decision for `<id>` from BOTH the
        // live in-memory state and `previous` and stamp `root_id` if missing
        // so both `previous` and `committed` share cryptographic provenance.
        let previous = {
            let mut live = lock(&self.inner.state);
            let stamped_root_id = live.root_id.is_none();
            if stamped_root_id {
                live.root_id = Some(crate::new_id());
            }
            let removed_own = live.own.remove(id);
            let removed_dec = live.decisions.remove(id).is_some();
            let removed_resign = live.pending_resign.remove(id);
            if removed_own || removed_dec || removed_resign {
                self.inner.state_dirty.store(true, Ordering::SeqCst);
                self.inner.state_gen.fetch_add(1, Ordering::SeqCst);
            }
            live.clone()
        };
        let prev_bytes = serde_json::to_vec_pretty(&previous).unwrap_or_default();
        if self.inner.state_dirty.load(Ordering::SeqCst) {
            if staged
                .root()
                .write_private_in_root(status::STATE_FILE, &prev_bytes)
                .is_err()
            {
                self.inner.state_dirty.store(true, Ordering::SeqCst);
                self.schedule_transient_retry();
                staged.cleanup();
                return Err(failed("Couldn't save your plugin choices"));
            }
            *lock(&self.inner.user_root_pin) = Some(
                staged
                    .root()
                    .pin()
                    .with_state_provenance(true, previous.root_id.as_deref()),
            );
            lock(&self.inner.deferred_root_states).remove(&staged_root_id);
            self.inner.state_dirty.store(false, Ordering::SeqCst);
        }

        // Write and sync a hidden per-transaction provenance token inside the
        // staged directory BEFORE recording the rollback journal so normal
        // edits to scaffold files or `zeron-plugin.json` while `.state.json.rollback`
        // remains on disk never invalidate publication evidence.
        let publish_token = format!("{}{}", crate::new_id(), crate::new_id());
        if staged.write_publish_token(&publish_token).is_err() {
            staged.cleanup();
            return Err(failed(format!("Couldn't make the folder for {id}")));
        }

        let mut next = previous.clone();
        next.own.insert(id.to_owned());
        let next_bytes = serde_json::to_vec_pretty(&next).unwrap_or_default();
        let (staged_dir_dev, staged_dir_ino) = staged.temp_identity().to_pair();
        let journal = status::StateRollbackJournal {
            previous,
            committed: next.clone(),
            pending_id: id.to_owned(),
            staged_dir_dev,
            staged_dir_ino,
            publish_token: Some(publish_token),
            manifest_sha256: signing::sha256_hex(&signed_bytes),
            signing_key: Some(signing_key.to_owned()),
        };
        let journal_bytes = serde_json::to_vec_pretty(&journal).unwrap_or_default();
        if staged
            .root()
            .write_private_in_root(status::STATE_ROLLBACK_FILE, &journal_bytes)
            .is_err()
        {
            if staged.root().check_root_path(&self.inner.plugins_dir)
                != snapshot::RootPathMatch::DifferentRoot
            {
                self.inner.state_dirty.store(true, Ordering::SeqCst);
                self.inner.journal_pending.store(true, Ordering::SeqCst);
                self.schedule_transient_retry();
            } else {
                self.inner.state_unreadable.store(true, Ordering::SeqCst);
                *lock(&self.inner.user_root_pin) = None;
                self.schedule_transient_retry();
            }
            staged.cleanup();
            return Err(failed("Couldn't save your plugin choices"));
        }
        if staged
            .root()
            .write_private_in_root(status::STATE_FILE, &next_bytes)
            .is_err()
        {
            // `write_private_in_root` may have already replaced `.state.json`
            // via `rename_at` before a directory-sync error (`EIO`), so NEVER
            // unlink `.state.json.rollback` until `previous` has been durably
            // restored; otherwise retain the journal on disk and mark dirty.
            let rollback_restored = staged
                .root()
                .write_private_in_root(status::STATE_FILE, &prev_bytes)
                .is_ok()
                && staged
                    .root()
                    .unlink_file_in_root(status::STATE_ROLLBACK_FILE)
                    .is_ok();
            let root_match = staged.root().check_root_path(&self.inner.plugins_dir);
            if rollback_restored && root_match == snapshot::RootPathMatch::Matches {
                *lock(&self.inner.user_root_pin) = Some(
                    staged
                        .root()
                        .pin()
                        .with_state_provenance(true, journal.previous.root_id.as_deref()),
                );
            } else if !rollback_restored {
                if root_match != snapshot::RootPathMatch::DifferentRoot {
                    self.inner.state_dirty.store(true, Ordering::SeqCst);
                    self.inner.journal_pending.store(true, Ordering::SeqCst);
                } else {
                    self.inner.state_unreadable.store(true, Ordering::SeqCst);
                    *lock(&self.inner.user_root_pin) = None;
                }
                self.schedule_transient_retry();
            }
            staged.cleanup();
            return Err(failed("Couldn't save your plugin choices"));
        }
        let pre_publish_root = staged.root().check_root_path(&self.inner.plugins_dir);
        if pre_publish_root != snapshot::RootPathMatch::Matches {
            let rollback_restored = staged
                .root()
                .write_private_in_root(status::STATE_FILE, &prev_bytes)
                .is_ok()
                && staged
                    .root()
                    .unlink_file_in_root(status::STATE_ROLLBACK_FILE)
                    .is_ok();
            if !rollback_restored {
                if pre_publish_root != snapshot::RootPathMatch::DifferentRoot {
                    self.inner.state_dirty.store(true, Ordering::SeqCst);
                    self.inner.journal_pending.store(true, Ordering::SeqCst);
                } else {
                    self.inner.state_unreadable.store(true, Ordering::SeqCst);
                    *lock(&self.inner.user_root_pin) = None;
                }
                self.schedule_transient_retry();
            }
            staged.cleanup();
            return Err(failed(PLUGINS_ROOT_UNAVAILABLE_ERROR));
        }
        match staged.publish() {
            Ok(published) => {
                lock(&self.inner.deferred_root_states).remove(&staged_root_id);
                let cleared_rollback = published.root().sync_root().is_ok()
                    && published
                        .root()
                        .unlink_file_in_root(status::STATE_ROLLBACK_FILE)
                        .is_ok();
                if cleared_rollback {
                    published.clear_publish_token();
                }
                match published.root().check_root_path(&self.inner.plugins_dir) {
                    snapshot::RootPathMatch::Matches => {
                        lock(&self.inner.written).insert(id.to_owned(), signed_bytes);
                        let published_pin = published
                            .root()
                            .pin()
                            .with_state_provenance(true, next.root_id.as_deref());
                        *lock(&self.inner.state) = next;
                        *lock(&self.inner.user_root_pin) = Some(published_pin);
                        self.inner
                            .state_dirty
                            .store(!cleared_rollback, Ordering::SeqCst);
                        self.inner
                            .journal_pending
                            .store(!cleared_rollback, Ordering::SeqCst);
                        if !cleared_rollback {
                            self.schedule_transient_retry();
                        }
                        self.inner.state_gen.fetch_add(1, Ordering::SeqCst);
                        self.inner.user_root_initialized.store(true, Ordering::SeqCst);
                        Ok(())
                    }
                    snapshot::RootPathMatch::Indeterminate
                    | snapshot::RootPathMatch::DifferentRoot => {
                        // Publication already committed in this root, so our
                        // pre-commit in-memory state is now stale even if this
                        // root returns before a scan observes a replacement:
                        // invalidate cached identity and force a disk reload
                        // before any future save can overwrite `.state.json`.
                        self.inner.state_unreadable.store(true, Ordering::SeqCst);
                        *lock(&self.inner.user_root_pin) = None;
                        if !cleared_rollback {
                            self.inner.state_dirty.store(true, Ordering::SeqCst);
                            self.inner.journal_pending.store(true, Ordering::SeqCst);
                        }
                        self.schedule_transient_retry();
                        Err(failed(PLUGINS_ROOT_UNAVAILABLE_ERROR))
                    }
                }
            }
            Err((staged, err)) => {
                let rollback_restored = staged
                    .root()
                    .write_private_in_root(status::STATE_FILE, &prev_bytes)
                    .is_ok()
                    && staged
                        .root()
                        .unlink_file_in_root(status::STATE_ROLLBACK_FILE)
                        .is_ok();
                let root_match = staged.root().check_root_path(&self.inner.plugins_dir);
                if rollback_restored && root_match == snapshot::RootPathMatch::Matches {
                    *lock(&self.inner.user_root_pin) = Some(
                        staged
                            .root()
                            .pin()
                            .with_state_provenance(true, journal.previous.root_id.as_deref()),
                    );
                } else if !rollback_restored {
                    if root_match != snapshot::RootPathMatch::DifferentRoot {
                        self.inner.state_dirty.store(true, Ordering::SeqCst);
                        self.inner.journal_pending.store(true, Ordering::SeqCst);
                    } else {
                        self.inner.state_unreadable.store(true, Ordering::SeqCst);
                        *lock(&self.inner.user_root_pin) = None;
                    }
                    self.schedule_transient_retry();
                }
                staged.cleanup();
                Err(failed(match err {
                    snapshot::CreateDirTreeError::AlreadyExists => {
                        format!("There's already a plugin called {id}")
                    }
                    snapshot::CreateDirTreeError::RootUnavailable => {
                        PLUGINS_ROOT_UNAVAILABLE_ERROR.to_string()
                    }
                    snapshot::CreateDirTreeError::Failed(_) => {
                        format!("Couldn't make the folder for {id}")
                    }
                }))
            }
        }
    }

    pub fn native_mcp_servers(&self) -> Vec<zeron_proto::McpServer> {
        let snap = lock(&self.inner.snapshot);
        snap.entries
            .iter()
            .map(|e| self.effective_entry_for_snapshot(&snap, e))
            .filter(|e| e.allows("native"))
            .filter_map(|e| {
                let mcp = e.mcp()?;
                let snapshot = e.item.snapshot.as_ref()?;
                let command = match mcp.command.strip_prefix("./") {
                    Some(rest) => rest
                        .split('/')
                        .filter(|part| !part.is_empty())
                        .fold(PathBuf::from(snapshot), |path, part| path.join(part))
                        .display()
                        .to_string(),
                    None => mcp.command.clone(),
                };
                Some(zeron_proto::McpServer {
                    name: format!("plugin-{}", e.item.id),
                    command,
                    args: mcp.args.clone(),
                    env: mcp.env.clone(),
                    http: None,
                })
            })
            .collect()
    }

    fn redeem_review(
        &self,
        kind: reviews::Kind,
        subject: &str,
        hash: &str,
        review: Option<&str>,
    ) -> Result<(), RpcError> {
        let what = match kind {
            reviews::Kind::Plugin => "Allowing a plugin",
            reviews::Kind::Template => "Allowing a template",
        };
        let origin = reviews::Origin::of(&zeron_rpc::caller()).ok_or_else(|| reviews::needed(what))?;
        if kind == reviews::Kind::Template && origin != reviews::Origin::Local {
            return Err(reviews::needed(what));
        }
        lock(&self.inner.reviews).redeem(kind, &origin, subject, hash, review)
    }

    async fn redeem_sign_review(
        &self,
        id: Option<&str>,
        path: Option<&str>,
        review: Option<&str>,
    ) -> Result<(), RpcError> {
        let id = match (id, path) {
            (Some(id), _) => Some(id.to_owned()),
            (None, Some(path)) => {
                let canonical = std::fs::canonicalize(path).ok();
                let root = std::fs::canonicalize(&self.inner.plugins_dir).ok();
                canonical
                    .filter(|c| root.is_some() && c.parent() == root.as_deref())
                    .and_then(|c| c.file_name().map(|n| n.to_string_lossy().into_owned()))
            }
            (None, None) => None,
        };
        let Some(id) = id else {
            return Err(failed("Only a plugin in your plugins folder can be signed, by its id"));
        };
        if !zeron_rpc::caller().is_local() {
            return Err(reviews::needed("Signing a plugin"));
        }
        self.rescan().await;
        let hash = self.entry(&id).map(|e| e.item.hash).unwrap_or_default();
        self.redeem_review(reviews::Kind::Plugin, &id, &hash, review)
    }

    pub async fn dispatch(
        &self,
        method: &str,
        params: serde_json::Value,
    ) -> Result<RpcReply, RpcError> {
        let params = if params.is_null() {
            serde_json::json!({})
        } else {
            params
        };
        match method {
            methods::LIST_PLUGINS => {
                self.rescan().await;
                RpcReply::value(&self.list_value())
            }
            methods::REVIEW_PLUGIN | methods::REVIEW_TEMPLATE => {
                let p: ReviewParams = parse_params(params)?;
                let origin = reviews::Origin::of(&zeron_rpc::caller())
                    .filter(|origin| method == methods::REVIEW_PLUGIN || *origin == reviews::Origin::Local)
                    .ok_or_else(|| reviews::needed("A review"))?;
                let review = if method == methods::REVIEW_PLUGIN {
                    let id = p.id.unwrap_or_default();
                    self.rescan().await;
                    let entry = self
                        .entry(&id)
                        .ok_or_else(|| failed(format!("There's no plugin {id}")))?;
                    if entry.item.hash != p.hash {
                        return Err(failed("It changed while you were looking; review it again"));
                    }
                    lock(&self.inner.reviews).mint(reviews::Kind::Plugin, origin, &id, &p.hash)?
                } else {
                    let pending = p.pending.unwrap_or_default();
                    lock(&self.inner.reviews).mint(reviews::Kind::Template, origin, pending.trim(), &p.hash)?
                };
                RpcReply::value(&serde_json::json!({ "review": review }))
            }
            methods::WATCH_PLUGINS => {
                self.ensure_scanned().await;
                Ok(RpcReply::Stream(watch_stream(
                    self.inner.list_tx.subscribe(),
                )))
            }
            methods::DECIDE_PLUGIN => {
                let p: DecideParams = parse_params(params)?;
                self.ensure_state_readable()?;
                // Allowing is Zeron's consent window's alone: this device's
                // app's, or another of the account's devices' (its Settings →
                // Plugins), with a review minted for this plugin as shown,
                // for whoever decides.
                if p.allow {
                    self.rescan().await;
                    if self.entry(&p.id).is_some_and(|e| e.item.hash != p.hash) {
                        return Err(failed("It changed while you were looking; review it again"));
                    }
                    self.redeem_review(reviews::Kind::Plugin, &p.id, &p.hash, p.review.as_deref())?;
                }
                self.rescan().await;
                let (entry, reviewed_root, reviewed_epoch) = self
                    .entry_with_context(&p.id)
                    .ok_or_else(|| failed(format!("There's no plugin {}", p.id)))?;
                if entry.item.hash != p.hash {
                    return Err(failed("It changed while you were looking; review it again"));
                }
                if p.allow && entry.item.status == Status::Tampered {
                    return Err(failed(format!(
                        "{} changed after you allowed it. Remove it, or install it again from where it came from",
                        entry.item.name
                    )));
                }
                if entry.item.status == Status::Broken {
                    return Err(failed(
                        entry
                            .item
                            .error
                            .unwrap_or_else(|| "It can't be turned on".into()),
                    ));
                }
                if p.allow
                    && !entry.item.own
                    && !entry.item.builtin
                    && let Some(key) = entry.key()
                    && self.resolve_now(key).await != entry.item.author
                {
                    self.rescan().await;
                    return Err(failed("Who made it couldn't be confirmed just now; review it again"));
                }
                let decision = entry.facts().record(p.allow);
                self.try_update_state(|state| {
                    let current_root = lock(&self.inner.user_root_pin).clone();
                    let root_unchanged = match (&current_root, &reviewed_root) {
                        (Some(a), Some(b)) => a.same_root(b),
                        (None, None) => true,
                        _ => false,
                    };
                    if !root_unchanged {
                        return Err(failed("It changed while you were looking; review it again"));
                    }
                    if p.allow
                        && entry.item.own
                        && (!state.own.contains(&p.id)
                            || self.inner.revocation_epoch.load(Ordering::SeqCst) != reviewed_epoch
                            || state.revocation_epoch != reviewed_epoch
                            || self.state_needs_revocation_reset(state))
                    {
                        return Err(failed("It changed while you were looking; review it again"));
                    }
                    state.decisions.insert(p.id.clone(), decision);
                    Ok(())
                })?;
                self.rescan().await;
                self.item(&p.id)
            }
            methods::SET_BUILTIN_PLUGINS => {
                #[derive(serde::Deserialize)]
                struct BuiltinParams {
                    dir: String,
                    #[serde(default)]
                    dev: bool,
                }
                let p: BuiltinParams = parse_params(params)?;
                let dir = PathBuf::from(p.dir.trim());
                if self.inner.shut_down.load(Ordering::SeqCst) {
                    return Err(failed("Zeron is shutting down"));
                }
                let guard = Arc::clone(&self.inner.scan_lock).lock_owned().await;
                if self.inner.shut_down.load(Ordering::SeqCst) {
                    return Err(failed("Zeron is shutting down"));
                }
                let this = self.clone();
                let dev = p.dev;
                let dev_env = std::env::var(DEV_BUILTIN_PLUGINS_ENV).ok();
                let value = tokio::spawn(async move {
                    if this.inner.shut_down.load(Ordering::SeqCst) {
                        return Err(failed("Zeron is shutting down"));
                    }
                    let bundled_install = this.inner.bundled_install.clone();
                    let bundled_package = this.inner.bundled_package.clone();
                    let existing_packaged = lock(&this.inner.builtin_root)
                        .as_ref()
                        .and_then(|r| r.packaged.clone());
                    let had_existing_packaged = existing_packaged.is_some();
                    let resolved = tokio::task::spawn_blocking(move || {
                        let allow_dev = allow_dev_builtin_registration(
                            cfg!(any(debug_assertions, test)),
                            dev_env.as_deref(),
                            bundled_install.as_ref(),
                        );
                        resolve_builtin_registration(
                            &dir,
                            dev,
                            allow_dev,
                            std::env::consts::OS,
                            zeron_update::current_version(),
                            bundled_install.as_ref(),
                            bundled_package.as_ref(),
                            existing_packaged.as_ref(),
                        )
                    })
                    .await
                    .map_err(|_| failed("Zeron's own plugins: couldn't verify folder"))?;
                    if this.inner.shut_down.load(Ordering::SeqCst) {
                        return Err(failed("Zeron is shutting down"));
                    }
                    let root = match resolved {
                        Ok(root) => root,
                        Err(err) => {
                            if this.inner.bundled_install.is_some() || had_existing_packaged {
                                this.rescan_with_guard(guard).await;
                            }
                            return Err(failed(err));
                        }
                    };
                    let watch_dir = root.dir.clone();
                    *lock(&this.inner.builtin_root) = Some(root);
                    this.watch_builtin(&watch_dir);
                    this.rescan_with_guard(guard).await;
                    Ok(this.list_value())
                })
                .await
                .map_err(|_| failed("Zeron's own plugins: couldn't verify folder"))??;
                RpcReply::value(&value)
            }
            methods::SET_PLUGIN_OFF => {
                let p: OffParams = parse_params(params)?;
                self.rescan().await;
                let reviewed_root = lock(&self.inner.user_root_pin).clone();
                let entry = self
                    .entry(&p.id)
                    .ok_or_else(|| failed(format!("There's no plugin {}", p.id)))?;
                if entry.item.builtin && entry.item.scope.is_some() {
                    let workspace = lock(&self.inner.workspace).clone();
                    let Some(workspace) = workspace else {
                        return Err(failed("Couldn't save it for your account"));
                    };
                    if workspace.is_cloud() {
                        return Err(failed(format!(
                            "{} is turned on or off for your whole account, from one of your devices",
                            entry.item.name
                        )));
                    }
                    workspace
                        .set_plugin_switch(&p.id, !p.off)
                        .map_err(|_| failed("Couldn't save it for your account"))?;
                    self.rescan().await;
                    return self.item(&p.id);
                }
                // Zeron's own: on or off is kept apart from user-plugin grants.
                if entry.item.builtin {
                    #[cfg(test)]
                    if let Some(hook) = lock(&self.inner.set_off_before_update_hook).take() {
                        hook();
                    }
                    self.try_update_state(|state| {
                        let current_root = lock(&self.inner.user_root_pin).clone();
                        let root_unchanged = match (&current_root, &reviewed_root) {
                            (Some(a), Some(b)) => a.same_root(b),
                            (None, None) => true,
                            _ => false,
                        };
                        if !root_unchanged {
                            return Err(failed(
                                "It changed while you were looking; review it again",
                            ));
                        }
                        if p.off {
                            state.builtin_off.insert(p.id.clone());
                            state.builtin_on.remove(&p.id);
                        } else {
                            state.builtin_off.remove(&p.id);
                            state.builtin_on.insert(p.id.clone());
                        }
                        if !state.builtin_off_migrated {
                            let no_user_folder = match snapshot::PinnedRoot::open_existing(
                                &self.inner.plugins_dir,
                            ) {
                                Ok(pinned)
                                    if current_root.as_ref().is_some_and(|pin| {
                                        pinned.matches_current_pin(pin, status::STATE_FILE)
                                    }) =>
                                {
                                    matches!(
                                        pinned.open_child_dir(&p.id),
                                        Err(snapshot::OpenChildDirError::NotFound)
                                    )
                                }
                                Err(err)
                                    if err.kind() == std::io::ErrorKind::NotFound
                                        && current_root.is_none() =>
                                {
                                    true
                                }
                                _ => false,
                            };
                            if no_user_folder {
                                state.decisions.remove(&p.id);
                            }
                        }
                        Ok(())
                    })?;
                    self.rescan().await;
                    return self.item(&p.id);
                }
                if !matches!(entry.item.status, Status::On | Status::Off) {
                    return Err(failed(format!("Review {} first", entry.item.name)));
                }
                #[cfg(test)]
                if let Some(hook) = lock(&self.inner.set_off_before_update_hook).take() {
                    hook();
                }
                // Read and update the reconciled decision strictly under
                // `state_io`, changing ONLY `decision.off` so a concurrent
                // key-revocation reset can never have its stripped permissions
                // or capability record overwritten by a pre-lock clone.
                self.try_update_state(|state| {
                    let current_root = lock(&self.inner.user_root_pin).clone();
                    let root_unchanged = match (&current_root, &reviewed_root) {
                        (Some(a), Some(b)) => a.same_root(b),
                        (None, None) => true,
                        _ => false,
                    };
                    if !root_unchanged {
                        return Err(failed("It changed while you were looking; review it again"));
                    }
                    match state.decisions.get_mut(&p.id) {
                        Some(decision) if decision.allowed => {
                            decision.off = p.off;
                            Ok(())
                        }
                        Some(_) => Err(failed(format!("Allow {} first", entry.item.name))),
                        None => {
                            // Own and asking for nothing: on without a decision.
                            if !state.own.contains(&p.id) || !entry.item.permissions.is_empty() {
                                return Err(failed(format!("Review {} first", entry.item.name)));
                            }
                            let mut decision = entry.facts().record(true);
                            decision.off = p.off;
                            state.decisions.insert(p.id.clone(), decision);
                            Ok(())
                        }
                    }
                })?;
                self.rescan().await;
                self.item(&p.id)
            }
            methods::REMOVE_PLUGIN => {
                let p: IdParams = parse_params(params)?;
                let builtin = self.entry(&p.id).is_some_and(|e| e.item.builtin);
                let dir = match zeron_plugin_guard::path::join(&self.inner.plugins_dir, &p.id) {
                    Ok(dir) if !p.id.starts_with('.') && !p.id.contains('/') => dir,
                    _ => return Err(failed(format!("There's no plugin {}", p.id))),
                };
                if std::fs::symlink_metadata(&dir).is_err() {
                    return Err(failed(if builtin {
                        "Built-in plugins can be turned off, but not removed".to_string()
                    } else {
                        format!("There's no plugin {}", p.id)
                    }));
                }
                if !builtin {
                    self.ensure_state_readable()?;
                }
                if !zeron_update::is_real_dir(&self.inner.plugins_dir) {
                    return Err(failed(PLUGINS_ROOT_UNAVAILABLE_ERROR));
                }
                let removed = self.inner.plugins_dir.join(REMOVED_DIR);
                match std::fs::create_dir(&removed) {
                    Ok(()) => {}
                    Err(err)
                        if err.kind() == std::io::ErrorKind::AlreadyExists
                            && zeron_update::is_real_dir(&removed) => {}
                    Err(_) => return Err(failed("Couldn't remove it")),
                }
                std::fs::rename(&dir, removed.join(format!("{}-{}", p.id, now_secs())))
                    .map_err(|_| failed("Couldn't remove it"))?;
                let plugins_dir = self.inner.plugins_dir.clone();
                let _ = tokio::task::spawn_blocking(move || sweep_removed(&plugins_dir)).await;
                if builtin {
                    self.rescan().await;
                    return RpcReply::value(&serde_json::json!({}));
                }
                self.update_state(|state| {
                    state.decisions.remove(&p.id);
                    state.own.remove(&p.id);
                })?;
                forget_storage(&self.inner.plugins_dir, &p.id);
                install::forget_found(&self.inner.plugins_dir, &p.id);
                self.rescan().await;
                RpcReply::value(&serde_json::json!({}))
            }
            methods::NEW_PLUGIN => {
                let p: NewParams = parse_params(params)?;
                manifest::check_id(&p.id).map_err(failed)?;
                if p.name.trim().is_empty() {
                    return Err(failed("It needs a name"));
                }
                if let Some(unknown) = p
                    .permissions
                    .iter()
                    .find(|x| !manifest::KNOWN_PERMISSIONS.contains(&x.as_str()))
                {
                    return Err(failed(format!(
                        "\"{unknown}\" isn't a permission Zeron knows"
                    )));
                }
                if self.inner.shut_down.load(Ordering::SeqCst) {
                    return Err(failed("Zeron is shutting down"));
                }
                let scan_guard = Arc::clone(&self.inner.scan_lock).lock_owned().await;
                if self.inner.shut_down.load(Ordering::SeqCst) {
                    return Err(failed("Zeron is shutting down"));
                }
                let this = self.clone();
                let id = p.id.clone();
                let name = p.name.trim().to_owned();
                let description = p.description.clone();
                let permissions = p.permissions.clone();
                tokio::spawn(async move {
                    let scan_guard = scan_guard;
                    if this.inner.shut_down.load(Ordering::SeqCst) {
                        return Err(failed("Zeron is shutting down"));
                    }
                    let this_block = this.clone();
                    tokio::task::spawn_blocking(move || -> Result<(), String> {
                        this_block
                            .ensure_plugins_root_for_write(true)
                            .map_err(|e| match e {
                                RpcError::Failed(msg) => msg,
                                other => other.to_string(),
                            })?;
                        let key = signing::load_or_create_key(&this_block.inner.data_dir)?;
                        let (guide, _) = guides::ensure(&this_block.inner.data_dir);
                        let readme = guides::plugin_readme(&name, &guide);
                        let (signed_bytes, staged) = scaffold::stage_signed_in_root(
                            &this_block.inner.plugins_dir,
                            &id,
                            &name,
                            description.as_deref().unwrap_or(""),
                            &permissions,
                            &readme,
                            &key,
                        )?;
                        this_block
                            .commit_staged_new_plugin(staged, &id, signed_bytes, &key.public())
                            .map_err(|err| match err {
                                RpcError::Failed(msg) => msg,
                                other => other.to_string(),
                            })?;
                        Ok(())
                    })
                    .await
                    .map_err(|_| failed("Couldn't make it"))?
                    .map_err(failed)?;
                    this.rescan_with_guard(scan_guard).await;
                    Ok(())
                })
                .await
                .map_err(|_| failed("Couldn't make it"))??;
                let entry = self
                    .entry(&p.id)
                    .ok_or_else(|| failed(format!("There's no plugin {}", p.id)))?;
                let mut item = serde_json::to_value(&entry.item).unwrap_or_default();
                let (guide, _) = guides::ensure(&self.inner.data_dir);
                item["guide"] = serde_json::json!(guide.display().to_string());
                item["guide_summary"] = serde_json::json!(guides::PLUGINS_SUMMARY);
                RpcReply::value(&item)
            }
            methods::SIGN_PLUGIN => {
                let p: SignParams = parse_params(params)?;
                self.ensure_state_readable()?;
                // Signing makes a plugin yours: the consent window's alone,
                // with a review minted for this plugin as shown. Only a
                // plugin in the plugins folder can be signed.
                self.redeem_sign_review(p.id.as_deref(), p.path.as_deref(), p.review.as_deref())
                    .await?;
                let not_here = || failed("Only a plugin in your plugins folder can be signed");
                let id = match (p.id, p.path) {
                    (Some(id), _) => id,
                    (None, Some(path)) => {
                        let canonical = std::fs::canonicalize(PathBuf::from(path))
                            .map_err(|_| failed("That folder can't be found"))?;
                        let root = std::fs::canonicalize(&self.inner.plugins_dir).ok();
                        if root.is_none() || canonical.parent() != root.as_deref() {
                            return Err(not_here());
                        }
                        canonical
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .ok_or_else(not_here)?
                    }
                    (None, None) => return Err(failed("Say which plugin to sign")),
                };
                manifest::check_id(&id).map_err(failed)?;
                let dir = self.inner.plugins_dir.join(&id);
                if !std::fs::symlink_metadata(&dir).is_ok_and(|m| m.is_dir()) {
                    return Err(failed("That folder can't be found"));
                }
                if self.entry(&id).is_some_and(|e| e.item.builtin) {
                    return Err(failed(manifest::RESERVED_ID_ERROR));
                }
                let id = Some(id);
                if self.inner.shut_down.load(Ordering::SeqCst) {
                    return Err(failed("Zeron is shutting down"));
                }
                let scan_guard = Arc::clone(&self.inner.scan_lock).lock_owned().await;
                if self.inner.shut_down.load(Ordering::SeqCst) {
                    return Err(failed("Zeron is shutting down"));
                }
                let this = self.clone();
                let id_for_task = id.clone();
                let dir_for_task = dir.clone();
                let files = tokio::spawn(async move {
                    let scan_guard = scan_guard;
                    if this.inner.shut_down.load(Ordering::SeqCst) {
                        return Err(failed("Zeron is shutting down"));
                    }
                    this.ensure_state_readable()?;
                    if let Some(id) = &id_for_task
                        && this.entry(id).is_some_and(|e| e.item.builtin)
                    {
                        return Err(failed(manifest::RESERVED_ID_ERROR));
                    }
                    let this_block = this.clone();
                    let id_for_sign = id_for_task.clone();
                    let dir_for_sign = dir_for_task.clone();
                    let files = tokio::task::spawn_blocking(move || -> Result<usize, String> {
                        if !std::fs::symlink_metadata(&dir_for_sign).is_ok_and(|m| m.is_dir()) {
                            return Err("That folder can't be found".into());
                        }
                        let key = signing::load_or_create_key(&this_block.inner.data_dir)?;
                        if let Some(id) = &id_for_sign {
                            let own = lock(&this_block.inner.state).own.contains(id);
                            if !own {
                                if let SigCheck::Valid(theirs) =
                                    scan::inspect(&dir_for_sign, true).sig
                                    && theirs != key.public()
                                {
                                    return Err("It's signed by someone else, so it can't be made yours. Copy it under a new id to make your own version.".into());
                                }
                            }
                            this_block
                                .update_state(|state| {
                                    if !own {
                                        state.decisions.remove(id);
                                    }
                                    state.own.insert(id.clone());
                                })
                                .map_err(|e| e.to_string())?;
                        }
                        let written = sign_folder(&dir_for_sign, &key)?;
                        if let (Some(id), Some(bytes)) = (&id_for_sign, written) {
                            lock(&this_block.inner.written).insert(id.clone(), bytes);
                        }
                        Ok(files::hash_files(&dir_for_sign)
                            .map(|f| f.len())
                            .unwrap_or(0))
                    })
                    .await
                    .map_err(|_| failed("Couldn't sign it"))?
                    .map_err(failed)?;
                    if id_for_task.is_some() {
                        this.rescan_with_guard(scan_guard).await;
                    } else {
                        drop(scan_guard);
                    }
                    Ok(files)
                })
                .await
                .map_err(|_| failed("Couldn't sign it"))??;
                self.spawn_register();
                match id {
                    Some(id) => {
                        let mut reply = serde_json::to_value(
                            self.entry(&id)
                                .ok_or_else(|| failed(format!("There's no plugin {id}")))?
                                .item,
                        )
                        .unwrap_or_default();
                        reply["files"] = serde_json::json!(files);
                        Ok(RpcReply::Value(reply))
                    }
                    None => {
                        let mut reply = self.verify(&dir).await;
                        reply["files"] = serde_json::json!(files);
                        Ok(RpcReply::Value(reply))
                    }
                }
            }
            methods::VERIFY_PLUGIN => {
                let p: PathParams = parse_params(params)?;
                let dir = PathBuf::from(&p.path);
                if !dir.is_dir() {
                    return Err(failed("That folder can't be found"));
                }
                Ok(RpcReply::Value(self.verify(&dir).await))
            }
            methods::LIST_PLUGIN_TOOLS => {
                self.ensure_scanned().await;
                self.publish_tools();
                RpcReply::value(&self.tools_value())
            }
            methods::WATCH_PLUGIN_TOOLS => {
                self.ensure_scanned().await;
                self.publish_tools();
                Ok(RpcReply::Stream(watch_stream(
                    self.inner.tools_tx.subscribe(),
                )))
            }
            methods::CALL_PLUGIN_TOOL => {
                let p: CallParams = parse_params(params)?;
                self.call_tool(p).await
            }
            methods::SERVE_PLUGIN_TOOLS => {
                let weak = Arc::downgrade(&self.inner);
                let stream = self.inner.tools.serve.subscribe(move || {
                    if let Some(inner) = weak.upgrade() {
                        inner.tools.drop_pending();
                        Plugins { inner }.publish_tools();
                    }
                });
                self.publish_tools();
                Ok(RpcReply::Stream(stream))
            }
            methods::PLUGIN_TOOL_RESULT => {
                let p: ResultParams = parse_params(params)?;
                let answer = if p.ok {
                    ToolAnswer::Ok(p.value)
                } else {
                    ToolAnswer::Err(p.error.unwrap_or_else(|| "The tool failed".into()))
                };
                self.inner.tools.answer(&p.call_id, answer);
                RpcReply::value(&serde_json::json!({}))
            }
            methods::PLUGIN_SEND => {
                let p: SendParams = parse_params(params)?;
                self.send(p).await
            }
            methods::PLUGIN_DELIVER => {
                let mut p: DeliverParams = parse_params(params)?;
                p.from = self.trusted_from(p.from, &mut p.unverified_from);
                let outcome = self.deliver(p).await;
                RpcReply::value(&serde_json::json!({ "outcome": outcome }))
            }
            methods::CALL_PLUGIN_SERVICE => {
                let p: ServiceParams = parse_params(params)?;
                RpcReply::value(&self.call_service(p).await)
            }
            methods::SERVE_PLUGIN_CALL => {
                let mut p: ServeParams = parse_params(params)?;
                p.from = self.trusted_from(p.from, &mut p.unverified_from);
                RpcReply::value(&self.serve_call(p).await)
            }
            methods::PLUGIN_AGENTS => {
                let p: AgentsParams = parse_params(params)?;
                RpcReply::value(&self.plugin_agents(p).await)
            }
            methods::SERVE_PLUGIN_AGENTS => {
                let mut p: ServeAgentsParams = parse_params(params)?;
                p.from = self.trusted_from(p.from, &mut p.unverified_from);
                RpcReply::value(&self.serve_agents(p).await)
            }
            methods::WATCH_PLUGIN_CHANNEL => {
                Ok(RpcReply::Stream(self.inner.channel.subscribe(|| {})))
            }
            methods::WATCH_THEMES => Ok(RpcReply::Stream(self.inner.themes.subscribe(|| {}))),
            method if themes::handles(method) => {
                if let Some(by) = zeron_rpc::caller().record() {
                    tracing::info!(method, %by, "themes: asked by an agent");
                }
                let (data_dir, asked) = (self.inner.data_dir.clone(), method.to_owned());
                let reply = tokio::task::spawn_blocking(move || themes::answer(&data_dir, &asked, &params))
                    .await
                    .map_err(|_| failed("Couldn't reach the themes"))?
                    .map_err(failed)?;
                if themes::changes(method) {
                    self.inner.themes.push(serde_json::json!({ "changed": true }));
                }
                RpcReply::value(&reply)
            }
            methods::LIST_TEMPLATES
            | methods::CREATE_TEMPLATE
            | methods::USE_TEMPLATE
            | methods::TEMPLATE_STATUS
            | methods::DELETE_TEMPLATE
            | methods::DESCRIBE_APP => {
                #[derive(serde::Deserialize, Default)]
                struct TemplateParams {
                    #[serde(default)]
                    id: Option<String>,
                    #[serde(default)]
                    name: Option<String>,
                    #[serde(default)]
                    from: Option<String>,
                }
                let p: TemplateParams = parse_params(params)?;
                let dir = self.inner.data_dir.join(TEMPLATES_DIR);
                let data_dir = self.inner.data_dir.clone();
                let by = zeron_rpc::caller().record();
                if let Some(by) = &by {
                    tracing::info!(method, id = ?p.id, %by, "templates: asked by an agent or another device");
                }
                let method = method.to_owned();
                let reply = tokio::task::spawn_blocking(move || {
                    let id = p.id.as_deref().map(str::trim).filter(|id| !id.is_empty());
                    match (method.as_str(), id) {
                        (methods::LIST_TEMPLATES, _) => templates::list(&dir),
                        (methods::DESCRIBE_APP, _) => templates::describe(&dir).map(|mut v| {
                            let (_, guide) = guides::ensure(&data_dir);
                            v["guide"] = serde_json::json!(guide.display().to_string());
                            v["guide_summary"] = serde_json::json!(guides::TEMPLATES_SUMMARY);
                            v
                        }),
                        (_, None) => {
                            Err("Say which template: its id, from list_templates.".to_string())
                        }
                        (methods::CREATE_TEMPLATE, Some(id)) => {
                            let name = p.name.as_deref().map(str::trim).filter(|n| !n.is_empty());
                            let (_, guide) = guides::ensure(&data_dir);
                            templates::create(&dir, id, name.unwrap_or(id), p.from.as_deref(), &guide).map(|mut v| {
                                v["guide"] = serde_json::json!(guide.display().to_string());
                                v["guide_summary"] = serde_json::json!(guides::TEMPLATES_SUMMARY);
                                v
                            })
                        }
                        (methods::USE_TEMPLATE, Some(id)) => templates::use_template(&dir, id, by.as_ref()),
                        (methods::TEMPLATE_STATUS, Some(id)) => templates::status(&dir, id),
                        (_, Some(id)) => templates::delete(&dir, id),
                    }
                })
                .await
                .map_err(|_| failed("Couldn't reach the templates folder"))?
                .map_err(failed)?;
                RpcReply::value(&self.with_template_authors(reply))
            }
            methods::IMPORT_TEMPLATE if params.get("url").and_then(|u| u.as_str()).is_some_and(|u| !u.trim().is_empty()) => {
                if params.get("path").and_then(|p| p.as_str()).is_some_and(|p| !p.trim().is_empty()) {
                    return Err(failed("Give a template file (`path`) or a link (`url`), not both"));
                }
                let url = params["url"].as_str().unwrap_or("").to_owned();
                let origin = template_packages::origin(&url).map_err(failed)?;
                let (package, mut source) = template_packages::fetch(&origin).await.map_err(failed)?;
                source.version = package.version();
                source.installed_at = now_secs();
                let from = source.url.clone().unwrap_or_default();
                let dir = self.inner.data_dir.join(TEMPLATES_DIR);
                let this = self.clone();
                let reply = tokio::task::spawn_blocking(move || {
                    template_packages::import_package(&dir, package, &from, source, |key: &str| this.author_of(key))
                })
                .await
                .map_err(|_| failed("Couldn't reach the templates folder"))?
                .map_err(failed)?;
                RpcReply::value(&reply)
            }
            methods::CHECK_TEMPLATE_UPDATES => {
                #[derive(serde::Deserialize, Default)]
                struct CheckParams {
                    #[serde(default)]
                    id: Option<String>,
                }
                let p: CheckParams = parse_params(params)?;
                RpcReply::value(&self.check_template_updates(p.id.as_deref()).await)
            }
            methods::UPDATE_TEMPLATE => {
                #[derive(serde::Deserialize)]
                struct UpdateParams {
                    id: String,
                }
                let p: UpdateParams = parse_params(params)?;
                let dir = self.inner.data_dir.join(TEMPLATES_DIR);
                let this = self.clone();
                let reply = tokio::task::spawn_blocking(move || {
                    template_packages::update(&dir, p.id.trim(), |key: &str| this.author_of(key))
                })
                .await
                .map_err(|_| failed("Couldn't reach the templates folder"))?
                .map_err(failed)?;
                RpcReply::value(&reply)
            }
            methods::EXPORT_TEMPLATE | methods::IMPORT_TEMPLATE | methods::DECIDE_TEMPLATE => {
                #[derive(serde::Deserialize, Default)]
                struct PackageParams {
                    #[serde(default)]
                    id: Option<String>,
                    #[serde(default)]
                    path: Option<String>,
                    #[serde(default)]
                    pending: Option<String>,
                    #[serde(default)]
                    allow: bool,
                    #[serde(default)]
                    hash: Option<String>,
                    #[serde(default)]
                    review: Option<String>,
                }
                let p: PackageParams = parse_params(params)?;
                if method == methods::DECIDE_TEMPLATE && p.allow {
                    let pending = p.pending.as_deref().unwrap_or_default().trim();
                    self.redeem_review(
                        reviews::Kind::Template,
                        pending,
                        p.hash.as_deref().unwrap_or_default(),
                        p.review.as_deref(),
                    )?;
                }
                if method == methods::EXPORT_TEMPLATE
                    && !zeron_rpc::caller().is_local()
                    && p.path.as_deref().is_some_and(|path| !path.trim().is_empty())
                {
                    return Err(failed(
                        "Agents export to Zeron's exports folder: leave out `path` (the reply says where it went)",
                    ));
                }
                let dir = self.inner.data_dir.join(TEMPLATES_DIR);
                let this = self.clone();
                let method = method.to_owned();
                let reply = tokio::task::spawn_blocking(move || {
                    let path = p.path.as_deref().map(str::trim).filter(|p| !p.is_empty()).map(PathBuf::from);
                    let author_of = |key: &str| this.author_of(key);
                    match method.as_str() {
                        methods::EXPORT_TEMPLATE => {
                            let id = p.id.as_deref().map(str::trim).filter(|id| !id.is_empty());
                            let Some(id) = id else {
                                return Err("Say which template (`id`).".to_string());
                            };
                            let path = match path {
                                Some(path) => {
                                    template_packages::check_export_path(&path, &this.inner.data_dir, Some(&crate::repos::home_dir()))?;
                                    path
                                }
                                None => {
                                    let path = template_packages::default_export_path(&this.inner.data_dir, id);
                                    if let Some(parent) = path.parent() {
                                        std::fs::create_dir_all(parent).map_err(|e| format!("Couldn't make its folder: {e}"))?;
                                    }
                                    path
                                }
                            };
                            let key = signing::load_or_create_key(&this.inner.data_dir)?;
                            template_packages::export(&dir, id, &path, &key)
                        }
                        methods::IMPORT_TEMPLATE => {
                            let path = path.ok_or("Say which file to import (`path`, a .zeron-template file).")?;
                            template_packages::import(&dir, &path, author_of)
                        }
                        _ => {
                            let pending = p.pending.unwrap_or_default();
                            template_packages::decide(&dir, pending.trim(), p.allow, p.hash.as_deref().unwrap_or(""), author_of)
                        }
                    }
                })
                .await
                .map_err(|_| failed("Couldn't reach the templates folder"))?
                .map_err(failed)?;
                RpcReply::value(&reply)
            }
            methods::PLUGIN_STATUS => {
                #[derive(serde::Deserialize)]
                struct StatusParams {
                    id: String,
                    #[serde(default)]
                    snapshot: bool,
                }
                let p: StatusParams = parse_params(params)?;
                self.rescan().await;
                let entry = self
                    .entry(&p.id)
                    .ok_or_else(|| failed(format!("There's no plugin {}", p.id)))?;
                let item = serde_json::to_value(&entry.item).unwrap_or_default();
                let mut out = serde_json::json!({ "id": entry.item.id, "name": entry.item.name });
                for key in ["status", "error", "permissions", "allowed", "dir", "version"] {
                    if let Some(v) = item.get(key).filter(|v| !v.is_null()) {
                        out[key] = v.clone();
                    }
                }
                if entry.item.service.is_some() {
                    let status = self.inner.services.status(&entry.item.id);
                    out["service"] = if status.is_null() { serde_json::json!({ "running": false }) } else { status };
                }
                let agents = self.inner.agents.status(&entry.item.id);
                if !agents.is_null() {
                    out["agents"] = agents;
                }
                let tool = if p.snapshot { "@snapshot" } else { "@status" };
                match self
                    .inner
                    .tools
                    .call(&entry.item.id, tool, serde_json::json!({}), None, STATUS_TIMEOUT)
                    .await
                {
                    Ok(window) => {
                        out["open"] = serde_json::json!(true);
                        for (k, v) in window.as_object().into_iter().flatten() {
                            out[k] = v.clone();
                        }
                    }
                    Err(CallError::NotOpen) => {
                        out["open"] = serde_json::json!(false);
                        out["note"] = serde_json::json!("Zeron's window isn't open on this device: open it to see where the plugin shows.");
                    }
                    Err(CallError::TimedOut) => {
                        out["open"] = serde_json::json!(true);
                        out["note"] = serde_json::json!("The window didn't answer in time.");
                    }
                    Err(CallError::Failed(why)) => {
                        out["open"] = serde_json::json!(true);
                        out["note"] = serde_json::json!(why);
                    }
                }
                RpcReply::value(&out)
            }
            methods::DESCRIBE_ELEMENTS => {
                let path = self.inner.plugins_dir.join(ELEMENTS_FILE);
                let text = tokio::fs::read_to_string(&path).await.map_err(|_| {
                    failed("Zeron's window hasn't said where plugins can go yet: open Zeron, then ask again.")
                })?;
                let mut map: serde_json::Value = serde_json::from_str(&text)
                    .map_err(|_| failed("Zeron's map of where plugins can go couldn't be read."))?;
                let (guide, _) = guides::ensure(&self.inner.data_dir);
                map["guide"] = serde_json::json!(guide.display().to_string());
                map["guide_summary"] = serde_json::json!(guides::PLUGINS_SUMMARY);
                RpcReply::value(&map)
            }
            methods::CHECK_PLUGIN_KEY => {
                let this = self.clone();
                if let Ok(runtime) = tokio::runtime::Handle::try_current() {
                    runtime.spawn(async move { this.check_own_key_soon().await });
                }
                RpcReply::value(&serde_json::json!({ "checking": true }))
            }
            methods::PLUGIN_SIGNING_KEY => {
                #[derive(Deserialize, Default)]
                struct KeyParams {
                    #[serde(default)]
                    keys: bool,
                    #[serde(default)]
                    revoke: Option<String>,
                }
                let p: KeyParams = parse_params(params)?;
                if let Some(revoke) = p.revoke.map(|k| k.trim().to_owned()).filter(|k| !k.is_empty()) {
                    let directory = self.directory().ok_or_else(|| failed("Sign in to revoke a key"))?;
                    let own = signing::load_key(&self.inner.data_dir).map(|k| k.public());
                    if own.as_deref() == Some(revoke.as_str()) {
                        self.retire_signing_key().await;
                    } else {
                        let device = directory
                            .keys_since(0)
                            .await
                            .ok()
                            .and_then(|(rows, _)| rows.into_iter().find(|r| r.key == revoke).map(|r| r.device_id));
                        directory.revoke(&revoke).await.map_err(|_| failed("Couldn't revoke it: the edge can't be reached"))?;
                        if let Some(device) = device.filter(|d| !d.is_empty() && *d != self.inner.device_id) {
                            self.tell_key_revoked(device);
                        }
                    }
                    lock(&self.inner.new_keys).retain(|row| row.key != revoke);
                    lock(&self.inner.cache).0.remove(&revoke);
                    self.kick(Kick::Rescan);
                    return RpcReply::value(&serde_json::json!({ "revoked": revoke }));
                }
                let listed = if p.keys {
                    let directory = self.directory().ok_or_else(|| failed("Sign in to see your keys"))?;
                    let (rows, _) = directory.keys_since(0).await.map_err(|_| failed("Couldn't list your keys"))?;
                    Some(rows)
                } else {
                    None
                };
                let data_dir = self.inner.data_dir.clone();
                let key =
                    tokio::task::spawn_blocking(move || signing::load_or_create_key(&data_dir))
                        .await
                        .map_err(|_| failed("Couldn't read this device's signing key"))?
                        .map_err(failed)?;
                let registered = self.account().is_some_and(|account| {
                    keys::Registration::load(&self.inner.data_dir).covers(&key.public(), &account)
                });
                let new_keys = lock(&self.inner.new_keys).clone();
                let mut reply = serde_json::json!({ "key": key.public(), "registered": registered, "new_keys": new_keys });
                if let Some(rows) = listed {
                    reply["keys"] = serde_json::json!(rows
                        .iter()
                        .map(|row| {
                            let mut row_value = serde_json::json!(row);
                            row_value["this_device"] = serde_json::json!(row.key == key.public());
                            row_value["device_name"] = serde_json::json!(self.device_name(&row.device_id));
                            row_value
                        })
                        .collect::<Vec<_>>());
                }
                RpcReply::value(&reply)
            }
            method if lifecycle::handles(method) => self.lifecycle(method, params).await,
            _ => Err(RpcError::UnknownMethod(method.to_owned())),
        }
    }

    async fn verify(&self, dir: &Path) -> serde_json::Value {
        let probe = dir.to_path_buf();
        let root = std::fs::canonicalize(&self.inner.plugins_dir).ok();
        let inspected: Inspected = tokio::task::spawn_blocking(move || {
            let under = std::fs::canonicalize(&probe)
                .ok()
                .and_then(|c| c.parent().map(Path::to_path_buf))
                == root;
            scan::inspect(&probe, under)
        })
        .await
        .unwrap_or_else(|_| scan::inspect(dir, false));
        let own = lock(&self.inner.state).own.contains(&inspected.folder)
            && std::fs::canonicalize(dir).ok()
                == std::fs::canonicalize(self.inner.plugins_dir.join(&inspected.folder)).ok();
        let author = match inspected.signature_author() {
            _ if own => Author::You,
            Ok(author) => author,
            Err(key) => self.resolve_now(&key).await,
        };
        let status = match (&inspected.error, &inspected.sig) {
            (Some(_), _) => "broken",
            (None, SigCheck::Unsigned) => "unsigned",
            (None, SigCheck::FilesDiffer | SigCheck::BadSignature) => "tampered",
            (None, SigCheck::Valid(_)) => "ok",
        };
        let mut reply =
            serde_json::json!({ "author": author, "status": status, "hash": inspected.hash });
        if let Some(error) = inspected.error {
            reply["error"] = serde_json::json!(error);
        }
        reply
    }

    async fn call_tool(&self, p: CallParams) -> Result<RpcReply, RpcError> {
        self.ensure_scanned().await;
        let wanted = match (&p.mcp_name, &p.plugin, &p.tool) {
            (Some(name), _, _) => name.clone(),
            (None, Some(plugin), Some(tool)) => mcp_name(plugin, tool),
            _ => return Err(failed("Say which tool to call")),
        };
        let found = {
            let snap = lock(&self.inner.snapshot);
            snap.entries
                .iter()
                .map(|e| self.effective_entry_for_snapshot(&snap, e))
                .filter(|e| e.allows("tools"))
                .find_map(|e| {
                    e.item
                        .tools
                        .iter()
                        .find(|t| mcp_name(&e.item.id, &t.name) == wanted)
                        .map(|t| (e.item.id.clone(), e.item.name.clone(), t.name.clone()))
                })
        };
        let Some((plugin, plugin_name, tool)) = found else {
            return Err(failed(format!("There's no tool {wanted}")));
        };
        let args = if p.args.is_null() {
            serde_json::json!({})
        } else {
            p.args
        };
        if let Some(plan) = self.entry(&plugin).as_ref().and_then(service_plan) {
            let mut call = serde_json::json!({
                "kind": "tool",
                "from": self.here(),
                "chat": p.chat_id,
            });
            // The chat's folder, where its work goes (`zeron.write_file`):
            // as much as "sessions.read" says, for a chat on this device.
            if plan.allows("sessions.read")
                && let Some(chat) = p.chat_id.as_deref()
                && let Some(cwd) = self.chat_folder(chat)
            {
                call["cwd"] = serde_json::json!(cwd);
            }
            match self
                .inner
                .services
                .call(&plan, service::Kind::Tool, &tool, args.clone(), call, broker::TOOL_TIMEOUT)
                .await
            {
                Ok(value) => {
                    return RpcReply::value(&serde_json::json!({ "ok": true, "value": value }));
                }
                Err(refusal) if refusal.reason == reason::UNKNOWN_METHOD => {}
                Err(refusal) => return Err(failed(refusal.message)),
            }
        }
        match self
            .inner
            .tools
            .call(
                &plugin,
                &tool,
                args,
                p.chat_id.as_deref(),
                broker::TOOL_TIMEOUT,
            )
            .await
        {
            Ok(value) => RpcReply::value(&serde_json::json!({ "ok": true, "value": value })),
            Err(CallError::NotOpen) => Err(failed(format!(
                "Open Zeron on {} to use {tool}",
                self.device_name(&self.inner.device_id)
            ))),
            Err(CallError::TimedOut) => Err(failed(format!("{plugin_name} didn't answer in time"))),
            Err(CallError::Failed(error)) => Err(failed(error)),
        }
    }

    async fn send(&self, p: SendParams) -> Result<RpcReply, RpcError> {
        self.ensure_scanned().await;
        let entry = self
            .entry(&p.plugin)
            .ok_or_else(|| failed(format!("There's no plugin {}", p.plugin)))?;
        if !entry.allows("devices") {
            return Err(failed(format!(
                "{} isn't allowed to reach your other devices",
                entry.item.name
            )));
        }
        if serde_json::to_vec(&p.data)
            .map(|b| b.len())
            .unwrap_or(usize::MAX)
            > MAX_SEND_BYTES
        {
            return Err(failed("That's more than 64 KB to send at once"));
        }
        let targets: Vec<String> = if p.to == "*" {
            let workspace = lock(&self.inner.workspace).clone();
            workspace
                .and_then(|ws| ws.read_devices().ok())
                .unwrap_or_default()
                .into_iter()
                .map(|d| d.id)
                .filter(|id| id != &self.inner.device_id)
                .collect()
        } else {
            vec![p.to.clone()]
        };
        let deliver = serde_json::json!({
            "plugin": p.plugin,
            "from": self.inner.device_id,
            "author_key": author_identity(&entry),
            "data": p.data,
        });
        let links = lock(&self.inner.links).clone();
        let results = futures::future::join_all(targets.into_iter().map(|target| {
            let deliver = deliver.clone();
            let links = links.clone();
            async move {
                if target == self.inner.device_id {
                    let p: DeliverParams = serde_json::from_value(deliver).expect("built above");
                    return (target, self.deliver(p).await.to_owned());
                }
                let Some(links) = links else {
                    return (target, outcome::OFFLINE.to_owned());
                };
                let reply = tokio::time::timeout(DELIVER_TIMEOUT, async {
                    let client = links.client(&target).await?;
                    client.call(methods::PLUGIN_DELIVER, deliver).await
                })
                .await;
                let outcome = match reply {
                    Ok(Ok(reply)) => reply
                        .get("outcome")
                        .and_then(|v| v.as_str())
                        .unwrap_or(outcome::OFFLINE)
                        .to_owned(),
                    Ok(Err(RpcError::UnknownMethod(_))) => outcome::NOT_INSTALLED.to_owned(),
                    Ok(Err(_)) | Err(_) => {
                        if reply.is_err() {
                            links.invalidate(&target);
                        }
                        outcome::OFFLINE.to_owned()
                    }
                };
                (target, outcome)
            }
        }))
        .await;
        let results: serde_json::Map<String, serde_json::Value> = results
            .into_iter()
            .map(|(id, o)| (id, serde_json::Value::String(o)))
            .collect();
        RpcReply::value(&serde_json::json!({ "results": results }))
    }

    async fn deliver(&self, p: DeliverParams) -> &'static str {
        self.ensure_scanned().await;
        let Some(entry) = self.entry(&p.plugin) else {
            return outcome::NOT_INSTALLED;
        };
        let needs = if p.event.is_some() { "service" } else { "devices" };
        if !entry.allows(needs) {
            return outcome::NOT_ALLOWED;
        }
        let size = serde_json::to_vec(&p.data).map_or(usize::MAX, |b| b.len())
            + p.event.as_ref().map_or(0, String::len);
        if size > MAX_SEND_BYTES {
            return outcome::TOO_BIG;
        }
        if !self.same_author(&entry, p.author_key.as_deref()).await {
            return outcome::NOT_ALLOWED;
        }
        let from = self.sender(&p.from, p.unverified_from);
        let mut message = serde_json::json!({
            "plugin": p.plugin,
            "from": from,
            "data": p.data,
            "at": crate::now_ms(),
        });
        if let Some(event) = p.event {
            message["event"] = serde_json::json!(event);
        }
        if self.inner.channel.push(message) {
            outcome::DELIVERED
        } else {
            outcome::NOT_OPEN
        }
    }

    async fn same_author(&self, entry: &Entry, there: Option<&str>) -> bool {
        let here = author_identity(entry);
        let (here, there) = match (here.as_deref(), there) {
            (Some(BUILTIN_AUTHOR), there) | (there, Some(BUILTIN_AUTHOR)) => {
                return entry.item.builtin && there == Some(BUILTIN_AUTHOR);
            }
            (None, None) => return true,
            (Some(here), Some(there)) => (here.to_owned(), there.to_owned()),
            _ => return false,
        };
        if here == there {
            return true;
        }
        let (a, b) = futures::join!(self.resolve_now(&here), self.resolve_now(&there));
        same_account(&a, &b)
    }
}

fn service_plan(entry: &Entry) -> Option<Plan> {
    let item = &entry.item;
    let file = item.service.clone()?;
    if !entry.allows("service") {
        return None;
    }
    Some(Plan {
        plugin: item.id.clone(),
        name: item.name.clone(),
        version: item.version.clone(),
        hash: item.hash.clone(),
        dir: PathBuf::from(item.snapshot.as_ref()?),
        entry: file,
        allowed: item.allowed.clone(),
        commands: item.commands.clone(),
        hosts: item.network_hosts.clone(),
        memory_mb: item.service_memory_mb,
    })
}

struct ServiceHooks {
    inner: Weak<Inner>,
}

impl service::Hooks for ServiceHooks {
    fn emit(&self, plugin: &str, event: &str, data: serde_json::Value) {
        if let Some(inner) = self.inner.upgrade() {
            Plugins { inner }.emit_event(plugin, event, data);
        }
    }

    fn notify(&self, plugin: &str, title: &str, body: &str, session: Option<&str>) -> String {
        let notify = self.inner.upgrade().and_then(|inner| lock(&inner.notifier).clone());
        match notify {
            Some(notify) => notify(plugin, title, body, session),
            None => "unavailable".into(),
        }
    }

    fn device(&self) -> serde_json::Value {
        match self.inner.upgrade() {
            Some(inner) => Plugins { inner }.here(),
            None => serde_json::Value::Null,
        }
    }

    fn folders(&self) -> Vec<String> {
        let folders = self.inner.upgrade().and_then(|inner| lock(&inner.folders).clone());
        folders.map(|f| f()).unwrap_or_default()
    }

    fn agents(&self, plugin: &str, args: serde_json::Value, done: service::vm::Done) {
        let (Some(inner), Ok(runtime)) = (self.inner.upgrade(), tokio::runtime::Handle::try_current()) else {
            return done(Err("Zeron is stopping".into()));
        };
        let (agents, plugin) = (inner.agents.clone(), plugin.to_owned());
        drop(inner);
        runtime.spawn(async move {
            done(agents.call(&plugin, args).await.map_err(|refused| refused.text()));
        });
    }

    fn listeners(&self, plugin: &str, listeners: &[(String, String, serde_json::Value)]) {
        if let Some(inner) = self.inner.upgrade() {
            inner.agents.listen(plugin, agents::Target::Service, listeners);
        }
    }

    /// R11: the snapshot a service loads from is the version allowed, or it
    /// isn't loaded: verified strictly handle-by-handle under `inner.plugins_dir`
    /// and returned as a handle-bound [`snapshot::VerifiedSnapshot`] so entry
    /// loading and `require()` cannot be swapped out after verification.
    fn verify(
        &self,
        plan: &service::Plan,
    ) -> Result<Option<Arc<snapshot::VerifiedSnapshot>>, String> {
        let Some(inner) = self.inner.upgrade() else {
            return Err("engine shutting down".into());
        };
        let expected_dir = snapshot::snapshot_dir(&inner.plugins_dir, &plan.plugin, &plan.hash);
        if plan.dir != expected_dir {
            tracing::warn!(
                plugin = %plan.plugin,
                dir = %plan.dir.display(),
                "plugins: refusing service plan outside verified snapshot directory"
            );
            return Err("unexpected snapshot location".into());
        }
        match snapshot::verify_hash_under(&inner.plugins_dir, &plan.plugin, &plan.hash) {
            Ok(verified) => Ok(Some(Arc::new(verified))),
            Err(why) => {
                tracing::warn!(plugin = %plan.plugin, %why, "plugins: a service's snapshot changed; not loaded");
                snapshot::remove_under(&inner.plugins_dir, &plan.plugin, &plan.hash);
                if let Ok(runtime) = tokio::runtime::Handle::try_current() {
                    runtime.spawn(async move { Plugins { inner }.rescan().await });
                }
                Err(format!(
                    "its files changed since you allowed it ({why}); Zeron is checking it again"
                ))
            }
        }
    }
}

struct AgentSink {
    inner: Weak<Inner>,
}

impl agents::Sink for AgentSink {
    fn grants(&self, plugin: &str) -> Option<agents::Grant> {
        let entry = Plugins { inner: self.inner.upgrade()? }.entry(plugin)?;
        (entry.item.status == Status::On).then(|| agents::Grant {
            name: entry.item.name.clone(),
            allowed: entry.item.allowed.clone(),
        })
    }

    fn to_window(&self, plugin: &str, listener: &str, event: &str, data: serde_json::Value) {
        let Some(inner) = self.inner.upgrade() else { return };
        let plugins = Plugins { inner };
        plugins.inner.channel.push(serde_json::json!({
            "plugin": plugin,
            "from": plugins.here(),
            "event": format!("zeron:{event}"),
            "here": true,
            "data": { "listener": listener, "data": data },
            "at": crate::now_ms(),
        }));
    }

    fn to_service(
        &self,
        plugin: &str,
        listener: &str,
        event: &str,
        data: serde_json::Value,
    ) -> futures::future::BoxFuture<'static, Result<(), String>> {
        let asked = self.ask_service(plugin, listener, event, data);
        Box::pin(async move { asked.await.map(|_| ()) })
    }

    fn ask_service(
        &self,
        plugin: &str,
        listener: &str,
        event: &str,
        data: serde_json::Value,
    ) -> futures::future::BoxFuture<'static, Result<serde_json::Value, String>> {
        let plan = self
            .inner
            .upgrade()
            .and_then(|inner| Some((inner.services.clone(), service_plan(&Plugins { inner }.entry(plugin)?)?)));
        let (listener, event) = (listener.to_owned(), event.to_owned());
        Box::pin(async move {
            let Some((services, plan)) = plan else {
                return Err("its service isn't running here".into());
            };
            let call = serde_json::json!({ "kind": "event", "event": event });
            services
                .call(&plan, service::Kind::Event, &listener, data, call, AGENT_EVENT_TIMEOUT)
                .await
                .map_err(|refusal| refusal.message)
        })
    }
}

const AGENT_EVENT_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Deserialize)]
struct AgentsParams {
    plugin: String,
    #[serde(default)]
    op: String,
    #[serde(default)]
    args: serde_json::Value,
    #[serde(default)]
    device: Option<String>,
    #[serde(default)]
    listeners: Vec<ListenerParam>,
}

#[derive(Deserialize)]
struct ListenerParam {
    key: String,
    event: String,
    #[serde(default)]
    opts: serde_json::Value,
}

#[derive(Deserialize, serde::Serialize)]
struct ServeAgentsParams {
    plugin: String,
    #[serde(default)]
    version: String,
    #[serde(default, rename = "authorKey", alias = "author_key")]
    author_key: Option<String>,
    #[serde(default)]
    from: String,
    #[serde(default)]
    op: String,
    #[serde(default)]
    args: serde_json::Value,
    #[serde(skip)]
    unverified_from: bool,
}

fn agents_reply(result: Result<serde_json::Value, agents::Refused>) -> serde_json::Value {
    match result {
        Ok(value) => serde_json::json!({ "ok": true, "value": value }),
        Err(refused) => serde_json::json!({ "ok": false, "reason": refused.reason, "message": refused.message }),
    }
}

impl Plugins {
    async fn plugin_agents(&self, p: AgentsParams) -> serde_json::Value {
        self.ensure_scanned().await;
        let here = self.device_name(&self.inner.device_id);
        let Some(entry) = self.entry(&p.plugin) else {
            return Refusal::new(reason::NOT_INSTALLED, format!("There's no plugin {} on {here}", p.plugin)).to_json();
        };
        if p.op == "listen" {
            let listeners: Vec<(String, String, serde_json::Value)> =
                p.listeners.into_iter().map(|l| (l.key, l.event, l.opts)).collect();
            self.inner.agents.listen(&p.plugin, agents::Target::Window, &listeners);
            return serde_json::json!({ "ok": true, "value": null });
        }
        let mut args = if p.args.is_object() { p.args } else { serde_json::json!({}) };
        args["op"] = serde_json::json!(p.op);
        let target = p.device.map(|d| d.trim().to_owned()).filter(|d| !d.is_empty() && *d != self.inner.device_id);
        let Some(target) = target else {
            return agents_reply(self.inner.agents.call(&p.plugin, args).await);
        };
        let call = ServeAgentsParams {
            plugin: p.plugin,
            version: entry.item.version.clone(),
            author_key: author_identity(&entry),
            from: self.inner.device_id.clone(),
            op: p.op,
            args,
            unverified_from: false,
        };
        let name = self.device_name(&target);
        let Some(links) = lock(&self.inner.links).clone() else {
            return Refusal::new(reason::OFFLINE, format!("{name} can't be reached: this device isn't connected")).to_json();
        };
        let params = serde_json::to_value(&call).unwrap_or_default();
        let reply = tokio::time::timeout(service::DEFAULT_TIMEOUT + LINK_SLACK, async {
            links.client(&target).await?.call(methods::SERVE_PLUGIN_AGENTS, params).await
        })
        .await;
        match reply {
            Ok(Ok(value)) => value,
            Ok(Err(RpcError::UnknownMethod(_))) => Refusal::new(
                reason::OLD_ENGINE,
                format!("{name} runs a Zeron from before plugins could read usage: update Zeron there"),
            )
            .to_json(),
            Ok(Err(error)) => {
                if matches!(error, RpcError::Closed | RpcError::Transport(_)) {
                    links.invalidate(&target);
                }
                Refusal::new(reason::OFFLINE, format!("{name} can't be reached right now ({error})")).to_json()
            }
            Err(_) => {
                links.invalidate(&target);
                Refusal::new(reason::TIMEOUT, format!("{name} didn't answer in time")).to_json()
            }
        }
    }

    async fn serve_agents(&self, p: ServeAgentsParams) -> serde_json::Value {
        self.ensure_scanned().await;
        let here = self.device_name(&self.inner.device_id);
        if p.unverified_from || p.from.is_empty() {
            return Refusal::new(reason::BAD_CALL, "Only another of your devices may ask this").to_json();
        }
        let Some(entry) = self.entry(&p.plugin) else {
            return Refusal::new(reason::NOT_INSTALLED, format!("{} isn't installed on {here}", p.plugin)).to_json();
        };
        let name = entry.item.name.clone();
        match entry.item.status {
            Status::On => {}
            Status::Off => return Refusal::new(reason::OFF, format!("{name} is turned off on {here}")).to_json(),
            Status::Pending => {
                return Refusal::new(reason::NOT_APPROVED, format!("{name} is waiting to be allowed on {here}")).to_json();
            }
            Status::Tampered | Status::Broken => {
                return Refusal::new(reason::BROKEN, format!("{name} can't run on {here}")).to_json();
            }
        }
        if entry.item.version != p.version {
            return Refusal::new(
                reason::VERSION_MISMATCH,
                format!("{here} has {name} {}, the caller {}", entry.item.version, p.version),
            )
            .to_json();
        }
        if !self.same_author(&entry, p.author_key.as_deref()).await {
            return Refusal::new(reason::OTHER_AUTHOR, format!("The {name} on {here} is someone else's plugin by the same name"))
                .to_json();
        }
        if serde_json::to_vec(&p.args).map_or(usize::MAX, |b| b.len()) > MAX_CALL_BYTES {
            return Refusal::new(reason::BAD_CALL, "That call's arguments are too big").to_json();
        }
        if matches!(p.op.as_str(), "set_default_model" | "listen") {
            return Refusal::new(reason::BAD_CALL, format!("\"{}\" is a window's own, on its device", p.op)).to_json();
        }
        let mut args = if p.args.is_object() { p.args } else { serde_json::json!({}) };
        args["op"] = serde_json::json!(p.op);
        tracing::info!(plugin = %p.plugin, from = %p.from, op = %p.op, "plugins: another device asked for an agent op");
        agents_reply(self.inner.agents.call(&p.plugin, args).await)
    }

    fn here(&self) -> serde_json::Value {
        let id = &self.inner.device_id;
        serde_json::json!({ "id": id, "name": self.device_name(id) })
    }

    fn sync_services(&self) {
        if self.inner.shut_down.load(Ordering::SeqCst) {
            return;
        }
        let (plans, on): (Vec<Plan>, HashSet<String>) = {
            let snap = lock(&self.inner.snapshot);
            let effective: Vec<Entry> = snap
                .entries
                .iter()
                .map(|e| self.effective_entry_for_snapshot(&snap, e))
                .collect();
            let on = effective
                .iter()
                .filter(|e| e.item.status == Status::On)
                .map(|e| e.item.id.clone())
                .collect();
            (effective.iter().filter_map(service_plan).collect(), on)
        };
        self.inner.agents.retain(&on);
        for id in &on {
            if !plans.iter().any(|p| p.plugin == *id) {
                self.inner.agents.listen(id, agents::Target::Service, &[]);
            }
        }
        self.inner.services.sync(plans);
    }

    fn emit_event(&self, plugin: &str, event: &str, data: serde_json::Value) {
        self.inner.channel.push(serde_json::json!({
            "plugin": plugin,
            "from": self.here(),
            "event": event,
            "here": true,
            "data": data,
            "at": crate::now_ms(),
        }));
        let now = Instant::now();
        let targets: Vec<String> = {
            let mut watchers = lock(&self.inner.watchers);
            let Some(devices) = watchers.get_mut(plugin) else { return };
            devices.retain(|_, until| *until > now);
            devices.keys().cloned().collect()
        };
        let (Some(links), Ok(runtime)) = (lock(&self.inner.links).clone(), tokio::runtime::Handle::try_current())
        else {
            return;
        };
        let deliver = serde_json::json!({
            "plugin": plugin,
            "from": self.inner.device_id,
            "author_key": self.entry(plugin).and_then(|e| author_identity(&e)),
            "event": event,
            "data": data,
        });
        for target in targets {
            let (links, deliver, this, plugin) = (links.clone(), deliver.clone(), self.clone(), plugin.to_owned());
            runtime.spawn(async move {
                let reply = tokio::time::timeout(DELIVER_TIMEOUT, async {
                    links.client(&target).await?.call(methods::PLUGIN_DELIVER, deliver).await
                })
                .await;
                let gone = match &reply {
                    Ok(Ok(reply)) => matches!(
                        reply.get("outcome").and_then(|o| o.as_str()),
                        Some(outcome::NOT_INSTALLED | outcome::NOT_ALLOWED)
                    ),
                    Ok(Err(RpcError::UnknownMethod(_))) => true,
                    _ => false,
                };
                if gone && let Some(devices) = lock(&this.inner.watchers).get_mut(&plugin) {
                    devices.remove(&target);
                }
            });
        }
    }

    async fn call_service(&self, p: ServiceParams) -> serde_json::Value {
        self.ensure_scanned().await;
        let here = self.device_name(&self.inner.device_id);
        let Some(entry) = self.entry(&p.plugin) else {
            return Refusal::new(reason::NOT_INSTALLED, format!("There's no plugin {} on {here}", p.plugin)).to_json();
        };
        if p.method.is_empty() {
            return Refusal::new(reason::BAD_CALL, "Say which method to call").to_json();
        }
        let call = ServeParams {
            plugin: p.plugin.clone(),
            version: entry.item.version.clone(),
            author_key: author_identity(&entry),
            from: self.inner.device_id.clone(),
            method: p.method.clone(),
            args: p.args,
            timeout: p.timeout,
            unverified_from: false,
        };
        let target = p.device.map(|d| d.trim().to_owned()).filter(|d| !d.is_empty() && *d != self.inner.device_id);
        let Some(target) = target else {
            return self.serve_call(call).await;
        };
        if p.method == "@watch" {
            lock(&self.inner.watching).insert((p.plugin.clone(), target.clone()));
        }
        self.forward_call(&target, call).await
    }

    async fn forward_call(&self, target: &str, call: ServeParams) -> serde_json::Value {
        let name = self.device_name(target);
        let Some(links) = lock(&self.inner.links).clone() else {
            return Refusal::new(reason::OFFLINE, format!("{name} can't be reached: this device isn't connected")).to_json();
        };
        let wait = clamp_timeout(call.timeout) + LINK_SLACK;
        let params = serde_json::to_value(&call).unwrap_or_default();
        let reply = tokio::time::timeout(wait, async {
            links.client(target).await?.call(methods::SERVE_PLUGIN_CALL, params).await
        })
        .await;
        match reply {
            Ok(Ok(value)) => value,
            Ok(Err(RpcError::UnknownMethod(_))) => Refusal::new(
                reason::OLD_ENGINE,
                format!("{name} runs a Zeron from before plugin services: update Zeron there"),
            )
            .to_json(),
            Ok(Err(RpcError::BadParams(why))) => Refusal::new(reason::BAD_CALL, why).to_json(),
            Ok(Err(error)) => {
                if matches!(error, RpcError::Closed | RpcError::Transport(_)) {
                    links.invalidate(target);
                }
                Refusal::new(reason::OFFLINE, format!("{name} can't be reached right now ({error})")).to_json()
            }
            Err(_) => {
                links.invalidate(target);
                Refusal::new(reason::TIMEOUT, format!("{name} didn't answer within {} s", wait.as_secs())).to_json()
            }
        }
    }

    async fn serve_call(&self, p: ServeParams) -> serde_json::Value {
        match self.serve_inner(p).await {
            Ok(value) => serde_json::json!({ "ok": true, "value": value }),
            Err(refusal) => refusal.to_json(),
        }
    }

    async fn serve_inner(&self, p: ServeParams) -> Result<serde_json::Value, Refusal> {
        self.ensure_scanned().await;
        let here = self.device_name(&self.inner.device_id);
        let entry = self
            .entry(&p.plugin)
            .ok_or_else(|| Refusal::new(reason::NOT_INSTALLED, format!("{} isn't installed on {here}", p.plugin)))?;
        let name = entry.item.name.clone();
        match entry.item.status {
            Status::On => {}
            Status::Off => return Err(Refusal::new(reason::OFF, format!("{name} is turned off on {here}"))),
            Status::Pending => {
                return Err(Refusal::new(reason::NOT_APPROVED, format!("{name} is waiting to be allowed on {here}")));
            }
            Status::Tampered | Status::Broken => {
                let why = entry.item.error.clone().unwrap_or_else(|| "its files don't match its signature".into());
                return Err(Refusal::new(reason::BROKEN, format!("{name} can't run on {here}: {why}")));
            }
        }
        if entry.item.service.is_none() {
            return Err(Refusal::new(
                reason::NO_SERVICE,
                format!("{name} {} on {here} has no service", entry.item.version),
            ));
        }
        if !entry.allows("service") {
            return Err(Refusal::new(reason::NOT_APPROVED, format!("{name}'s service isn't allowed on {here} yet")));
        }
        if entry.item.version != p.version {
            return Err(Refusal::new(
                reason::VERSION_MISMATCH,
                format!(
                    "{here} has {name} {}, the caller {}: update it so both have the same",
                    entry.item.version, p.version
                ),
            ));
        }
        if p.from != self.inner.device_id
            && serde_json::to_vec(&p.args).map_or(usize::MAX, |b| b.len()) > MAX_CALL_BYTES
        {
            return Err(Refusal::new(reason::BAD_CALL, "That call's arguments are too big"));
        }
        if !self.same_author(&entry, p.author_key.as_deref()).await {
            return Err(Refusal::new(
                reason::OTHER_AUTHOR,
                format!("The {name} on {here} is someone else's plugin by the same name"),
            ));
        }
        let plan = service_plan(&entry)
            .ok_or_else(|| Refusal::new(reason::NOT_LOADED, format!("{name} isn't ready on {here} yet")))?;
        if p.method == "@watch" {
            if !p.from.is_empty() && p.from != self.inner.device_id {
                lock(&self.inner.watchers)
                    .entry(p.plugin.clone())
                    .or_default()
                    .insert(p.from.clone(), Instant::now() + WATCH_FOR);
            }
            return Ok(serde_json::Value::Null);
        }
        if p.method.is_empty() || p.method.starts_with('@') {
            return Err(Refusal::new(reason::BAD_CALL, format!("\"{}\" isn't a method", p.method)));
        }
        let from = if p.from.is_empty() && !p.unverified_from {
            self.sender(&self.inner.device_id, false)
        } else {
            self.sender(&p.from, p.unverified_from)
        };
        let call = serde_json::json!({
            "kind": "call",
            "from": from,
        });
        let args = if p.args.is_null() { serde_json::json!({}) } else { p.args };
        self.inner
            .services
            .call(&plan, service::Kind::Method, &p.method, args, call, clamp_timeout(p.timeout))
            .await
    }
}

fn clamp_timeout(asked: Option<f64>) -> Duration {
    asked
        .filter(|s| s.is_finite() && *s > 0.0)
        .map_or(service::DEFAULT_TIMEOUT, |s| Duration::from_secs_f64(s).min(service::MAX_TIMEOUT))
}

pub fn same_account(a: &Author, b: &Author) -> bool {
    let mine = |x: &Author| matches!(x, Author::You | Author::Verified { mine: true, .. });
    match (a, b) {
        _ if mine(a) && mine(b) => true,
        (Author::Verified { username: Some(x), .. }, Author::Verified { username: Some(y), .. }) => x == y,
        _ => false,
    }
}

pub const UNKNOWN_DEVICE: &str = "unknown";

fn author_identity(entry: &Entry) -> Option<String> {
    if entry.item.builtin {
        return Some(BUILTIN_AUTHOR.to_owned());
    }
    entry.key().map(str::to_owned)
}

impl Plugins {
    fn trusted_from(&self, claimed: String, unverified: &mut bool) -> String {
        match zeron_rpc::caller() {
            zeron_rpc::Caller::Local => claimed,
            zeron_rpc::Caller::Peer { device: Some(device) } => device,
            zeron_rpc::Caller::Peer { device: None } | zeron_rpc::Caller::Agent { .. } => {
                *unverified = true;
                String::new()
            }
        }
    }

    fn sender(&self, from: &str, unverified: bool) -> serde_json::Value {
        if from.is_empty() && unverified {
            return serde_json::json!({ "id": UNKNOWN_DEVICE, "name": "Another device", "unverified": true });
        }
        let mut sender = serde_json::json!({ "id": from, "name": self.device_name(from) });
        if unverified {
            sender["unverified"] = serde_json::json!(true);
        }
        sender
    }
}

fn watch_stream(rx: watch::Receiver<serde_json::Value>) -> BoxStream<'static, serde_json::Value> {
    futures::stream::unfold((rx, false), |(mut rx, emitted)| async move {
        if emitted {
            rx.changed().await.ok()?;
        }
        let value = rx.borrow_and_update().clone();
        Some((value, (rx, true)))
    })
    .boxed()
}

#[cfg(test)]
mod authority_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod identity_tests;
#[cfg(test)]
mod service_tests;
#[cfg(test)]
mod design_lab_tests;
#[cfg(test)]
mod agents_service_tests;
#[cfg(all(test, unix))]
mod git_service_tests;
