//! Updates for Windows installs — the per-user installer
//! (`dist/windows/zeron.iss`) and the portable zip. Both place
//! `zeron-update.json` beside `zeron.exe`; source builds remain unmanaged.
use std::io::Read;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};

use anyhow::{Context, bail, ensure};
use sha2::{Digest, Sha256};
use windows_sys::Win32::Foundation::{ERROR_INVALID_PARAMETER, WAIT_OBJECT_0};
use windows_sys::Win32::System::Threading::{
    CREATE_NO_WINDOW, OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject,
};

const CONFIG: &str = "zeron-update.json";
/// The running image, moved aside during a swap. A running executable can be
/// renamed but not deleted, so the file survives until the process exits and
/// is removed by the relaunched instance (or the next update attempt).
const BACKUP: &str = "zeron.exe.old";
/// Prefix for the exclusively-locked temporary copy created inside the
/// installation directory and atomically renamed into `zeron.exe` by open
/// handle (unique per attempt so no pre-existing file or external handle can
/// collide with it).
const INCOMING_PREFIX: &str = ".zeron-incoming-";
/// The installed version, written by each update: the app's background
/// engine (`zeron.exe engine`) compares it with its own to restart into the
/// new image once idle.
const VERSION_FILE: &str = "zeron-version";
/// The installer's uninstall entry (`AppId` in `dist/windows/zeron.iss`, plus
/// Inno Setup's `_is1` suffix). Settings → Apps reads `DisplayVersion` here.
const UNINSTALL_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\{AD5DEC34-E254-467B-8F24-8127EBAF4DA6}_is1";
/// The zgx app's own files beside `zeron.exe`, by version:
/// `beta\<version>\ui`, `plugins-builtin` and `engine\zeron.exe` (a whole
/// Zeron executable run as `zeron.exe engine`), for a stable release as for a
/// beta. (Named for the betas that came first. Every beta in the field checks
/// a package for `beta\<version>` before it installs it, and the beta channel
/// carries stable releases too, so the one name stays.) Such an app can't
/// update by swapping one file, so it updates from the package
/// (`zeron-<version>-windows-<arch>.zip`); nothing already there is replaced,
/// which a running engine would prevent. The old app (one self-contained
/// `zeron.exe`) reads no such folder.
const BETA: &str = "beta";
/// Where a staged package unpacks, beside the staged `zeron.exe`.
const PACKAGE: &str = "package";
/// Sidecar recording that `package\beta\<version>` was moved into
/// `<install>\beta\<version>` during `apply` so if a sharing lock or crash
/// interrupts rollback, a later `apply` retry moves it back before validating
/// the stage.
const MOVED_VERSION_FILES: &str = "version-files-moved";
/// Sidecar recording `{version}\n{backup_dir_name}` BEFORE an existing
/// `<install>\beta\<version>` folder is moved aside during replacement, so the
/// original folder is retained until post-move verification and executable swap
/// commit, restored on any failure or crash, and never deleted prematurely by
/// dot-prefixed cleanup.
const REPLACED_VERSION_FILES_BACKUP: &str = "version-files-backup";
/// Sidecar recording the running app version (`super::app_version()`) that
/// initiated `install_version_files` BEFORE replacing or moving
/// `<install>\beta\<version>`. Distinguishes a cross-version executable swap
/// (`origin != recorded`) from a same-version replacement/repair
/// (`origin == recorded`), where `<install>\beta\<recorded>` existing alone
/// does NOT prove post-move verification or swap commit.
const MOVED_VERSION_FILES_ORIGIN: &str = "version-files-origin";
/// Durable rollback-progress marker written inside the staging directory if
/// Phase 1 of rollback moved `<install>\beta\<version>` back to
/// `package\beta\<version>` cleanly but [`MOVED_VERSION_FILES`] could not yet
/// be unlinked (e.g. held by a sharing lock). Lets subsequent recovery passes
/// distinguish completed Phase 1 from a collision instead of retrying the move
/// and failing with `DestinationAlreadyExists`.
const MOVED_BACK_VERSION_FILES: &str = "version-files-moved-back";
/// Durable pre-swap transaction marker written inside the staging directory
/// AFTER post-move resource verification and verified executable copy into the
/// installation directory succeed, and IMMEDIATELY BEFORE renaming the
/// installed executable aside and renaming the verified copy into place.
///
/// Records `{version}\n{installed_name}\n{vol}:{index_high}:{index_low}\n{sha256}`
/// for the freshly created incoming executable handle so a crash between
/// executable swap and [`COMMITTED_VERSION_FILES`] still recovers the new
/// executable and new resources as a pair (including same-version replacements).
const SWAP_TARGET_EXE_FILE: &str = "version-files-swap";
/// Durable commit marker written inside the staging directory ONLY AFTER
/// post-move verification (and executable swap, for `apply`) succeeds,
/// immediately before removing the journaled backup directory and clearing
/// `MOVED_VERSION_FILES` / `REPLACED_VERSION_FILES_BACKUP`.
const COMMITTED_VERSION_FILES: &str = "version-files-committed";
/// Held while one process completes an install ([`complete_install`]), so a
/// relaunched app and a restarting engine don't both unpack at once.
const COMPLETING: &str = ".zeron-completing.lock";

/// Set by an app whose `zeron.exe` needs its version's folder beside it (the
/// zgx app): its updates come as the package on every channel.
static PACKAGED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// This app is a packaged one (see [`PACKAGED`]). Called first thing in `main`.
pub fn set_packaged() {
    PACKAGED.store(true, std::sync::atomic::Ordering::SeqCst);
}

fn packaged() -> bool {
    PACKAGED.load(std::sync::atomic::Ordering::SeqCst)
}

/// `version`'s own files in the installation at `directory`.
pub fn version_files(directory: &Path, version: &str) -> PathBuf {
    directory.join(BETA).join(version)
}

#[derive(serde::Deserialize)]
struct Config {
    releases_url: String,
}

pub fn is_managed(exe: &Path) -> bool {
    exe.file_name().is_some_and(|name| name.eq_ignore_ascii_case("zeron.exe"))
        && exe.parent().is_some_and(|dir| dir.join(CONFIG).is_file())
}

/// The installation `exe` belongs to, if it's update-managed: the folder of
/// its `zeron.exe`, or for the zgx app's engine
/// (`<directory>\beta\<version>\engine\zeron.exe`), the folder its version's
/// files are in.
pub(super) fn managed_directory(exe: &Path) -> Option<PathBuf> {
    if is_managed(exe) {
        return exe.parent().map(Path::to_path_buf);
    }
    let engine = exe.parent()?;
    let folder = engine.parent()?.parent()?;
    if !exe.file_name()?.eq_ignore_ascii_case("zeron.exe")
        || !engine.file_name()?.eq_ignore_ascii_case("engine")
        || !folder.file_name()?.eq_ignore_ascii_case(BETA)
    {
        return None;
    }
    let directory = folder.parent()?;
    is_managed(&directory.join("zeron.exe")).then(|| directory.to_path_buf())
}

pub(super) fn release_url() -> anyhow::Result<Option<String>> {
    // Prefer the cached install kind (settled before trial cleanup deletes
    // `.zeron-update-*`), else validate a running trial or managed exe path.
    let exe = match super::detect_install() {
        super::InstallKind::WindowsPortable { directory } => directory.join("zeron.exe"),
        _ => {
            let current = std::env::current_exe()?;
            let canonical = std::fs::canonicalize(&current).ok().map(super::strip_verbatim_prefix);
            let effective = canonical.as_deref().unwrap_or(&current);
            match super::validated_windows_trial_install_dir(
                effective,
                std::env::var_os(super::INSTALLED_AT_ENV).as_deref(),
                Some(super::app_version()),
            )
            .or_else(|| managed_directory(effective))
            {
                Some(directory) => directory.join("zeron.exe"),
                None => return Ok(None),
            }
        }
    };
    if !is_managed(&exe) {
        return Ok(None);
    }
    let config: Config = serde_json::from_slice(&std::fs::read(exe.with_file_name(CONFIG))?)
        .context("reading Windows update configuration")?;
    super::validate_release_override(&config.releases_url).map(Some)
}

pub fn artifact(version: &str) -> String {
    format!("zeron-{version}-windows-{}.exe", std::env::consts::ARCH)
}

/// A packaged app's update: the portable package.
fn package(version: &str) -> String {
    format!("zeron-{version}-windows-{}.zip", std::env::consts::ARCH)
}

/// `x.y.z`, or a beta's `x.y.z-beta.n`: digits and dots only, since it names
/// files and folders.
fn valid_version(version: &str) -> bool {
    let digits = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
    let (core, beta) = match version.split_once("-beta.") {
        Some((core, beta)) => (core, Some(beta)),
        None => (version, None),
    };
    core.split('.').all(digits) && beta.is_none_or(digits)
}

/// The manifest's mandatory checksum for `file`.
fn expected_checksum<'a>(manifest: &'a super::Manifest, file: &str) -> anyhow::Result<&'a str> {
    let expected = manifest
        .files
        .get(file)
        .and_then(|meta| meta.sha256.as_deref())
        .context("Windows updates require a SHA-256 checksum")?;
    ensure!(
        expected.len() == 64 && expected.bytes().all(|b| b.is_ascii_hexdigit()),
        "invalid SHA-256 checksum"
    );
    Ok(expected)
}

/// The staged executable must run and be the release the manifest promised.
async fn verify_staged_version(staged: &Path, version: &str) -> anyhow::Result<()> {
    let output = tokio::time::timeout(
        std::time::Duration::from_secs(15),
        tokio::process::Command::new(staged)
            .arg("--version")
            .creation_flags(CREATE_NO_WINDOW)
            .kill_on_drop(true)
            .output(),
    )
    .await
    .context("staged executable version check timed out")??;
    ensure!(
        output.status.success()
            && String::from_utf8_lossy(&output.stdout).trim() == format!("zeron {version}"),
        "staged executable has the wrong version or cannot run"
    );
    Ok(())
}

/// Run `staged --version` synchronously under a single 15-second deadline and
/// return the version reported after `"zeron "`.
///
/// Captures stdout via an anonymous temp file rather than a pipe so neither a
/// full pipe buffer nor a descendant process retaining an inherited stdout
/// handle can block output collection past the deadline while `apply` holds
/// the completion lock.
fn probe_staged_version_blocking(staged: &Path) -> anyhow::Result<String> {
    use std::io::{Seek as _, SeekFrom};
    let mut out_file = tempfile::tempfile()
        .or_else(|_| {
            tempfile::tempfile_in(staged.parent().unwrap_or_else(|| Path::new(".")))
        })
        .context("creating staged executable version output file")?;
    let stdout_handle = out_file
        .try_clone()
        .context("duplicating staged executable version output handle")?;
    let mut child = std::process::Command::new(staged)
        .arg("--version")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::from(stdout_handle))
        .stderr(std::process::Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .context("running staged executable for version check")?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
    let status = loop {
        if let Some(status) = child.try_wait().context("waiting for staged executable")? {
            break status;
        }
        if std::time::Instant::now() >= deadline {
            if child.kill().is_ok() {
                // Non-blocking reap attempt only: never call blocking `wait()`
                // past the deadline while holding the completion lock.
                let _ = child.try_wait();
            }
            bail!("staged executable version check timed out");
        }
        std::thread::sleep(std::time::Duration::from_millis(25));
    };
    ensure!(
        status.success(),
        "staged executable exited unsuccessfully during version check"
    );
    out_file
        .seek(SeekFrom::Start(0))
        .context("rewinding staged executable version output")?;
    let mut out = Vec::new();
    out_file
        .take(4097)
        .read_to_end(&mut out)
        .context("reading staged executable version output")?;
    ensure!(
        out.len() <= 4096,
        "staged executable printed excessive version output"
    );
    let text = String::from_utf8_lossy(&out);
    let trimmed = text.trim();
    let version = trimmed
        .strip_prefix("zeron ")
        .filter(|v| !v.is_empty())
        .context("staged executable has the wrong version or cannot run")?;
    Ok(version.to_owned())
}

/// Stage a release from its package: the executable where the single-file
/// path leaves one (its checksum beside it), the rest in [`PACKAGE`].
/// From the feed at `base` (a channel's, or one release's own).
async fn stage_package(
    base: &str,
    manifest: &super::Manifest,
    directory: &Path,
) -> anyhow::Result<PathBuf> {
    let file = package(&manifest.version);
    expected_checksum(manifest, &file)?;
    let temporary = tempfile::Builder::new()
        .prefix(".zeron-update-")
        .tempdir_in(directory)?;
    let archive = temporary.path().join(&file);
    super::download_release_file_from(base, manifest, &file, &archive).await?;
    let unpacked = temporary.path().join(PACKAGE);
    std::fs::create_dir(&unpacked)?;
    // Windows' own tar (since Windows 10 1803), by its full path.
    let system = std::env::var_os("SystemRoot").map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from);
    let output = tokio::process::Command::new(system.join(r"System32\tar.exe"))
        .arg("-xf")
        .arg(&archive)
        .arg("-C")
        .arg(&unpacked)
        .creation_flags(CREATE_NO_WINDOW)
        .kill_on_drop(true)
        .output()
        .await
        .context("unpacking the update")?;
    ensure!(
        output.status.success(),
        "unpacking the update failed: {}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    std::fs::remove_file(&archive)?;
    // Every zgx release (`0.3.0+` and every beta) has its version's folder;
    // only a strictly older pre-zgx stable release (`< 0.3.0`, going back to
    // the old non-zgx app) may omit the `beta\` folder altogether.
    ensure!(
        super::windows_unpacked_package_complete(&unpacked, &manifest.version, super::app_version()),
        "the package's {BETA}\\{} folder is incomplete",
        manifest.version
    );
    let stage_kind = if super::is_real_dir(&unpacked.join(BETA)) {
        super::WindowsStageKind::Packaged
    } else {
        super::WindowsStageKind::LegacyPackaged
    };
    let staged = temporary.path().join("zeron.exe");
    std::fs::rename(unpacked.join("zeron.exe"), &staged).context("the package has no zeron.exe")?;
    std::fs::write(temporary.path().join("sha256"), digest(&staged)?)?;
    std::fs::write(temporary.path().join("version"), &manifest.version)?;
    std::fs::write(
        temporary.path().join(super::WINDOWS_STAGE_KIND_FILE),
        stage_kind.as_str(),
    )?;
    verify_staged_version(&staged, &manifest.version).await?;
    let _ = temporary.keep();
    Ok(staged)
}

/// Outcome of [`install_version_files`], tracking whether `package\beta\<version>`
/// was moved from the staging directory so a subsequent swap failure can roll it
/// back cleanly and leave the staged update intact for retry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InstalledVersionFiles {
    NoneIncoming,
    KeptExisting,
    MovedFromStage,
}

/// Move only the validated `version`'s staged folder into place under
/// `beta\<version>\`, so it replaces nothing in use and never touches
/// unrelated sibling folders. A version that's already whole there stays as it
/// is: its engine may be running.
fn install_version_files(
    staged: &Path,
    directory: &Path,
    version: &str,
) -> anyhow::Result<InstalledVersionFiles> {
    ensure!(valid_version(version), "invalid Windows release version");
    let incoming_pkg = staged.with_file_name(PACKAGE);
    let incoming_beta = incoming_pkg.join(BETA);
    let incoming = incoming_beta.join(version);
    if !super::is_real_dir(&incoming_pkg)
        || !super::is_real_dir(&incoming_beta)
        || !super::is_real_dir(&incoming)
    {
        return Ok(InstalledVersionFiles::NoneIncoming);
    }
    ensure!(
        super::is_real_dir(directory),
        "{} is not a real installation directory",
        directory.display()
    );
    // Settle any outstanding sibling `.zeron-update-*` transaction in
    // `directory` BEFORE modifying `beta\<version>` so an older stage (e.g.
    // one whose exe swap succeeded before its commit marker was written) can
    // never later misclassify and roll back this installation's resources.
    settle_other_pending_stages_before_install(
        directory,
        staged.parent(),
        Some(version),
        Some(super::app_version()),
    )?;
    let installed = directory.join(BETA);
    match std::fs::symlink_metadata(&installed) {
        Ok(_) => ensure!(
            super::is_real_dir(&installed),
            "{} is not a real directory",
            installed.display()
        ),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            std::fs::create_dir(&installed)
                .with_context(|| format!("creating {}", installed.display()))?;
        }
        Err(err) => {
            return Err(err).with_context(|| format!("checking {}", installed.display()));
        }
    }
    ensure!(
        super::is_real_dir(&installed),
        "{} is not a real directory",
        installed.display()
    );
    // Verify EVERY file in `incoming` is a real, readable file BEFORE comparing
    // against or replacing `target` so an early inventory/digest mismatch can
    // never hide a later unreadable file in `incoming`.
    let incoming_digests = super::verify_dir_files_readable_checked(&incoming).map_err(|err| {
        anyhow::anyhow!(
            "cannot verify readability of incoming {}: {err}",
            incoming.display()
        )
    })?;
    let target = installed.join(version);
    let backup_marker = staged.with_file_name(REPLACED_VERSION_FILES_BACKUP);
    let origin_marker = staged.with_file_name(MOVED_VERSION_FILES_ORIGIN);
    let moved_back_marker = staged.with_file_name(MOVED_BACK_VERSION_FILES);
    let swap_marker = staged.with_file_name(SWAP_TARGET_EXE_FILE);
    let committed_marker = staged.with_file_name(COMMITTED_VERSION_FILES);
    let clear_stale_transaction_markers = || -> anyhow::Result<()> {
        remove_file_if_exists(&committed_marker).with_context(|| {
            format!(
                "clearing stale commit marker {}",
                committed_marker.display()
            )
        })?;
        remove_file_if_exists(&moved_back_marker).with_context(|| {
            format!(
                "clearing stale rollback progress marker {}",
                moved_back_marker.display()
            )
        })?;
        remove_file_if_exists(&swap_marker).with_context(|| {
            format!("clearing stale swap marker {}", swap_marker.display())
        })?;
        Ok(())
    };
    let mut replaced_aside: Option<PathBuf> = None;
    let mut origin_written = false;
    match std::fs::symlink_metadata(&target) {
        Ok(_) => {
            if !super::is_real_dir(&target) {
                let removed = std::fs::remove_dir(&target)
                    .or_else(|_| std::fs::remove_file(&target))
                    .is_ok();
                ensure!(
                    removed,
                    "{} is not a real directory and cannot be replaced",
                    target.display()
                );
            } else {
                let incoming_has_manifest = match std::fs::symlink_metadata(
                    incoming.join(super::PACKAGE_MANIFEST_FILE),
                ) {
                    Ok(_) => true,
                    Err(err) if err.kind() == std::io::ErrorKind::NotFound => false,
                    Err(err) => {
                        return Err(err).with_context(|| {
                            format!(
                                "checking incoming package manifest in {}",
                                incoming.display()
                            )
                        });
                    }
                };
                let target_policy = if !incoming_has_manifest
                    && super::is_supported_pre_manifest_windows_release(
                        version,
                        super::app_version(),
                    )
                {
                    super::ManifestPolicy::AllowLegacy
                } else {
                    super::ManifestPolicy::Required
                };
                let target_complete = match super::verify_windows_version_files(&target, target_policy)
                {
                    Ok(_) => true,
                    Err(super::PackageVerifyError::Transient(msg)) => {
                        bail!("cannot verify existing {}: {msg}", target.display());
                    }
                    Err(super::PackageVerifyError::Integrity(_)) => false,
                };
                if target_complete {
                    match super::dir_matches_digests_checked(&target, &incoming_digests) {
                        Ok(true) => return Ok(InstalledVersionFiles::KeptExisting),
                        Ok(false) => {}
                        Err(err) => {
                            bail!(
                                "cannot compare existing {} with incoming {}: {err}",
                                target.display(),
                                incoming.display()
                            );
                        }
                    }
                }
                clear_stale_transaction_markers()?;
                write_durable_file(&origin_marker, super::app_version().as_bytes()).with_context(
                    || format!("recording staged origin marker {}", origin_marker.display()),
                )?;
                origin_written = true;
                let aside = match move_aside_for_replace(&target, &backup_marker, version) {
                    Ok(aside) => aside,
                    Err(err) => {
                        let _ = std::fs::remove_file(&origin_marker);
                        return Err(err)
                            .with_context(|| format!("{} is in use and incomplete", target.display()));
                    }
                };
                replaced_aside = Some(aside);
            }
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => {
            return Err(err).with_context(|| format!("checking {}", target.display()));
        }
    }
    if !origin_written {
        clear_stale_transaction_markers()?;
        write_durable_file(&origin_marker, super::app_version().as_bytes()).with_context(|| {
            format!("recording staged origin marker {}", origin_marker.display())
        })?;
    }
    let moved_marker = staged.with_file_name(MOVED_VERSION_FILES);
    if let Err(err) = write_durable_file(&moved_marker, version.as_bytes()) {
        let mut backup_cleared = true;
        if let Some(aside) = replaced_aside {
            if std::fs::rename(&aside, &target).is_ok() {
                backup_cleared = remove_file_confirmed(&backup_marker);
            } else {
                backup_cleared = false;
            }
        }
        if backup_cleared {
            let _ = std::fs::remove_file(&origin_marker);
        }
        return Err(err)
            .with_context(|| format!("recording staged move marker {}", moved_marker.display()));
    }
    if let Err(err) = std::fs::rename(&incoming, &target) {
        let moved_cleared = remove_file_confirmed(&moved_marker);
        let phase1_settled = moved_cleared
            || write_durable_file(&moved_back_marker, version.as_bytes()).is_ok();
        let mut backup_cleared = replaced_aside.is_none();
        if phase1_settled && let Some(aside) = replaced_aside {
            if std::fs::rename(&aside, &target).is_ok() {
                backup_cleared = remove_file_confirmed(&backup_marker);
            }
        }
        if moved_cleared && backup_cleared {
            let _ = std::fs::remove_file(&moved_back_marker);
            let _ = std::fs::remove_file(&origin_marker);
        }
        return Err(err).with_context(|| format!("moving {} into place", target.display()));
    }
    // Retain `replaced_aside` and `backup_marker` until the caller commits
    // after post-move verification and executable replacement (`commit_moved_version_files`).
    Ok(InstalledVersionFiles::MovedFromStage)
}

fn parse_backup_marker(text: &str) -> Option<(String, String)> {
    let mut lines = text.lines();
    let version = lines.next()?.trim();
    let aside_name = lines.next()?.trim();
    if lines.next().is_some() || !valid_version(version) {
        return None;
    }
    let prefix = format!(".{version}.replacing-");
    if !aside_name.starts_with(&prefix)
        || aside_name.len() <= prefix.len()
        || aside_name.contains(['/', '\\', '\0'])
        || aside_name.contains("..")
    {
        return None;
    }
    Some((version.to_owned(), aside_name.to_owned()))
}

struct SwapTargetRecord {
    version: String,
    installed_name: String,
    file_id: win_nofollow_rename::WinFileId,
    sha256: String,
}

fn format_swap_target_record(
    version: &str,
    installed_name: &str,
    file_id: win_nofollow_rename::WinFileId,
    sha256: &str,
) -> String {
    format!(
        "{version}\n{installed_name}\n{:08x}:{:08x}:{:08x}\n{}",
        file_id.volume_serial,
        file_id.index_high,
        file_id.index_low,
        sha256.to_ascii_lowercase(),
    )
}

fn parse_swap_target_record(text: &str) -> Option<SwapTargetRecord> {
    let mut lines = text.lines();
    let version = lines.next()?.trim();
    let installed_name = lines.next()?.trim();
    let id_line = lines.next()?.trim();
    let sha256 = lines.next()?.trim();
    if lines.next().is_some()
        || !valid_version(version)
        || installed_name.is_empty()
        || installed_name == "."
        || installed_name == ".."
        || installed_name.contains(['/', '\\', '\0'])
        || sha256.len() != 64
        || !sha256.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return None;
    }
    let mut parts = id_line.split(':');
    let volume_serial = u32::from_str_radix(parts.next()?, 16).ok()?;
    let index_high = u32::from_str_radix(parts.next()?, 16).ok()?;
    let index_low = u32::from_str_radix(parts.next()?, 16).ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some(SwapTargetRecord {
        version: version.to_owned(),
        installed_name: installed_name.to_owned(),
        file_id: win_nofollow_rename::WinFileId {
            volume_serial,
            index_high,
            index_low,
        },
        sha256: sha256.to_ascii_lowercase(),
    })
}

/// Durably write `bytes` to `path` via an exclusively-created, write-through,
/// synced temporary file in the same real parent directory atomically renamed
/// onto `path` (nofollow, pinned to parent handle) and flushed before return.
fn write_durable_file(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    write_durable_file_checked_with_post_sync(path, bytes, |f| f.sync_all())
        .map_err(win_nofollow_rename::DurableWriteError::into_io)
}

fn write_durable_file_checked_with_post_sync<PostSync>(
    path: &Path,
    bytes: &[u8],
    post_sync: PostSync,
) -> Result<(), win_nofollow_rename::DurableWriteError>
where
    PostSync: FnOnce(&std::fs::File) -> std::io::Result<()>,
{
    use std::os::windows::io::AsHandle as _;
    let (Some(parent), Some(name)) = (path.parent(), path.file_name().and_then(|n| n.to_str()))
    else {
        return Err(win_nofollow_rename::DurableWriteError::BeforePublish(
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "durable file path has no valid parent or filename",
            ),
        ));
    };
    let parent_h = win_nofollow_rename::open_real_dir_nofollow(parent)
        .map_err(win_nofollow_rename::DurableWriteError::BeforePublish)?;
    win_nofollow_rename::write_durable_child_file_in_handle_with_post_sync(
        parent_h.as_handle(),
        name,
        bytes,
        post_sync,
    )
}

fn remove_file_if_exists(path: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err),
    }
}

/// Durably journal a unique backup name to `backup_marker` BEFORE renaming
/// `dir` aside so a crash or power loss at any point after moving `dir`
/// preserves the backup name for recovery and prevents dot-prefixed startup
/// cleanup from deleting it.
fn move_aside_for_replace(
    dir: &Path,
    backup_marker: &Path,
    version: &str,
) -> std::io::Result<PathBuf> {
    static NEXT_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let (Some(parent), Some(name)) = (dir.parent(), dir.file_name()) else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "directory has no parent or name",
        ));
    };
    for _ in 0..32 {
        let seq = NEXT_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let aside_name = format!(
            ".{}.replacing-{}-{seq}",
            name.to_string_lossy(),
            std::process::id()
        );
        let aside = parent.join(&aside_name);
        match std::fs::symlink_metadata(&aside) {
            Ok(_) => continue,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => return Err(err),
        }
        write_durable_file(backup_marker, format!("{version}\n{aside_name}").as_bytes())?;
        match std::fs::rename(dir, &aside) {
            Ok(()) => return Ok(aside),
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
                let _ = std::fs::remove_file(backup_marker);
                continue;
            }
            Err(err) => {
                let _ = std::fs::remove_file(backup_marker);
                return Err(err);
            }
        }
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        "could not allocate replacement backup path",
    ))
}

fn remove_file_confirmed(path: &Path) -> bool {
    match std::fs::remove_file(path) {
        Ok(()) => true,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => true,
        Err(_) => false,
    }
}

#[derive(Debug)]
enum CommitMovedError {
    /// Failed BEFORE [`COMMITTED_VERSION_FILES`] was renamed into place on
    /// disk: backup and markers remain untouched, and non-swap callers
    /// (`complete_install`) may safely roll back.
    Unpublished(anyhow::Error),
    /// [`COMMITTED_VERSION_FILES`] WAS already renamed into place on disk and
    /// only the post-rename flush failed: callers MUST NOT roll back (recovery
    /// and callers stay on the same committed decision).
    PublishedFlushFailed(anyhow::Error),
}

impl CommitMovedError {
    fn into_anyhow(self) -> anyhow::Error {
        match self {
            Self::Unpublished(err) | Self::PublishedFlushFailed(err) => err,
        }
    }
}

/// Finalize a committed [`install_version_files`] move AFTER post-move
/// verification (and executable replacement, for `apply`) succeeds: durably
/// write [`COMMITTED_VERSION_FILES`] FIRST and abort WITHOUT deleting the
/// backup or markers if that durable write fails; only after commit is durably
/// recorded delete the journaled replacement backup folder and clear the stage
/// markers (keeping proof markers intact if a pending marker cannot be unlinked).
fn commit_moved_version_files(
    staged: &Path,
    directory: &Path,
    version: &str,
) -> Result<(), CommitMovedError> {
    commit_moved_version_files_with_post_sync(staged, directory, version, |f| f.sync_all())
}

fn commit_moved_version_files_with_post_sync<PostSync>(
    staged: &Path,
    directory: &Path,
    version: &str,
    post_sync: PostSync,
) -> Result<(), CommitMovedError>
where
    PostSync: FnOnce(&std::fs::File) -> std::io::Result<()>,
{
    let committed_marker = staged.with_file_name(COMMITTED_VERSION_FILES);
    if let Err(err) =
        write_durable_file_checked_with_post_sync(&committed_marker, version.as_bytes(), post_sync)
    {
        return Err(match err {
            win_nofollow_rename::DurableWriteError::BeforePublish(io) => {
                CommitMovedError::Unpublished(anyhow::Error::new(io).context(format!(
                    "recording durable commit marker {}",
                    committed_marker.display()
                )))
            }
            win_nofollow_rename::DurableWriteError::AfterPublishFlush(io) => {
                CommitMovedError::PublishedFlushFailed(anyhow::Error::new(io).context(format!(
                    "flushing published commit marker {}",
                    committed_marker.display()
                )))
            }
        });
    }
    let backup_marker = staged.with_file_name(REPLACED_VERSION_FILES_BACKUP);
    if let Ok(text) = std::fs::read_to_string(&backup_marker)
        && let Some((_ver, aside_name)) = parse_backup_marker(&text)
    {
        let aside = directory.join(BETA).join(aside_name);
        if super::is_real_dir(&aside) {
            let _ = std::fs::remove_dir_all(&aside);
        }
    }
    let backup_cleared = remove_file_confirmed(&backup_marker);
    let moved_cleared = remove_file_confirmed(&staged.with_file_name(MOVED_VERSION_FILES));
    // Keep `COMMITTED_VERSION_FILES`, `SWAP_TARGET_EXE_FILE`, and
    // `MOVED_VERSION_FILES_ORIGIN` if either pending marker could not yet be
    // unlinked so recovery still knows the move committed instead of rolling
    // back a committed same-version replacement.
    if backup_cleared && moved_cleared {
        let _ = std::fs::remove_file(staged.with_file_name(MOVED_BACK_VERSION_FILES));
        let _ = std::fs::remove_file(staged.with_file_name(MOVED_VERSION_FILES_ORIGIN));
        let _ = std::fs::remove_file(staged.with_file_name(SWAP_TARGET_EXE_FILE));
        let _ = std::fs::remove_file(&committed_marker);
    }
    Ok(())
}

mod win_nofollow_rename {
    use std::ffi::{OsStr, OsString};
    use std::io::{self, Read as _};
    use std::os::windows::ffi::{OsStrExt as _, OsStringExt as _};
    use std::os::windows::io::{AsHandle as _, AsRawHandle as _, BorrowedHandle, FromRawHandle as _, OwnedHandle};
    use std::path::{Path, PathBuf};
    use std::ptr;
    use std::sync::atomic::{AtomicU32, Ordering};

    use sha2::{Digest as _, Sha256};
    use windows_sys::Win32::Foundation::{HANDLE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, CreateFileW, DELETE, FILE_ATTRIBUTE_DIRECTORY,
        FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_LIST_DIRECTORY, FILE_READ_ATTRIBUTES, FILE_READ_DATA,
        FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_WRITE_DATA,
        GetFileInformationByHandle, GetFinalPathNameByHandleW, OPEN_EXISTING, SYNCHRONIZE,
        VOLUME_NAME_DOS,
    };

    const OBJ_DONT_REPARSE: u32 = 0x0000_1000;
    const FILE_CREATE: u32 = 0x0000_0002;
    const FILE_DIRECTORY_FILE: u32 = 0x0000_0001;
    const FILE_WRITE_THROUGH: u32 = 0x0000_0002;
    const FILE_SYNCHRONOUS_IO_NONALERT: u32 = 0x0000_0020;
    const FILE_NON_DIRECTORY_FILE: u32 = 0x0000_0040;
    const FILE_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    const FILE_RENAME_INFORMATION_CLASS: u32 = 10;
    const FILE_DISPOSITION_INFORMATION_CLASS: u32 = 13;
    const STATUS_INVALID_PARAMETER: i32 = 0xC000_000Du32 as i32;
    const STATUS_REPARSE_POINT_ENCOUNTERED: i32 = 0xC000_050Bu32 as i32;
    const ERROR_REPARSE_POINT_ENCOUNTERED: i32 = 4395;

    #[repr(C)]
    struct FileDispositionInformation {
        delete_file: u8,
    }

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

    #[repr(C)]
    struct FileRenameInformation {
        replace_if_exists: u8,
        root_directory: HANDLE,
        file_name_length: u32,
        file_name: [u16; 1],
    }

    #[link(name = "ntdll")]
    unsafe extern "system" {
        fn NtCreateFile(
            file_handle: *mut HANDLE,
            desired_access: u32,
            object_attributes: *const ObjectAttributes,
            io_status_block: *mut IoStatusBlock,
            allocation_size: *const i64,
            file_attributes: u32,
            share_access: u32,
            create_disposition: u32,
            create_options: u32,
            ea_buffer: *mut core::ffi::c_void,
            ea_length: u32,
        ) -> i32;
        fn NtOpenFile(
            file_handle: *mut HANDLE,
            desired_access: u32,
            object_attributes: *const ObjectAttributes,
            io_status_block: *mut IoStatusBlock,
            share_access: u32,
            open_options: u32,
        ) -> i32;
        fn NtSetInformationFile(
            file_handle: HANDLE,
            io_status_block: *mut IoStatusBlock,
            file_information: *const core::ffi::c_void,
            length: u32,
            file_information_class: u32,
        ) -> i32;
        fn RtlNtStatusToDosError(status: i32) -> u32;
    }

    fn ntstatus_to_io_error(status: i32) -> io::Error {
        if status == STATUS_REPARSE_POINT_ENCOUNTERED {
            io::Error::from_raw_os_error(ERROR_REPARSE_POINT_ENCOUNTERED)
        } else {
            // SAFETY: pure status-code conversion.
            let dos = unsafe { RtlNtStatusToDosError(status) };
            io::Error::from_raw_os_error(dos as i32)
        }
    }

    fn validate_child_name(name: &[u16]) -> io::Result<u16> {
        if name.is_empty()
            || name == [b'.' as u16]
            || name == [b'.' as u16, b'.' as u16]
            || name
                .iter()
                .any(|&c| c == 0 || c == b'\\' as u16 || c == b'/' as u16)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid single-component child name",
            ));
        }
        let byte_len = name.len().checked_mul(2).ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "child name too long")
        })?;
        u16::try_from(byte_len)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "child name too long"))
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(super) struct WinFileId {
        pub(super) volume_serial: u32,
        pub(super) index_high: u32,
        pub(super) index_low: u32,
    }

    pub(super) fn handle_file_id(handle: BorrowedHandle<'_>) -> io::Result<WinFileId> {
        let mut info = std::mem::MaybeUninit::<BY_HANDLE_FILE_INFORMATION>::zeroed();
        // SAFETY: `handle` is valid and `info` is writable.
        let ok = unsafe { GetFileInformationByHandle(handle.as_raw_handle(), info.as_mut_ptr()) };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `GetFileInformationByHandle` initialized `info` on success.
        let info = unsafe { info.assume_init() };
        Ok(WinFileId {
            volume_serial: info.dwVolumeSerialNumber,
            index_high: info.nFileIndexHigh,
            index_low: info.nFileIndexLow,
        })
    }

    pub(super) fn path_dir_file_id_nofollow(path: &Path) -> io::Result<WinFileId> {
        let handle = open_real_dir_nofollow(path)?;
        handle_file_id(handle.as_handle())
    }

    pub(super) fn path_file_id_nofollow(path: &Path) -> io::Result<WinFileId> {
        let wide: Vec<u16> = path
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let share = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;
        let flags = FILE_FLAG_OPEN_REPARSE_POINT;
        // SAFETY: `wide` is NUL-terminated UTF-16.
        let raw = unsafe {
            CreateFileW(
                wide.as_ptr(),
                FILE_READ_ATTRIBUTES | SYNCHRONIZE,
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
        // SAFETY: `raw` is a newly created valid Windows handle.
        let handle = unsafe { OwnedHandle::from_raw_handle(raw) };
        if !is_real_file_handle(handle.as_handle())? {
            return Err(io::Error::other("not a regular file"));
        }
        handle_file_id(handle.as_handle())
    }

    pub(super) fn child_file_id_nofollow(
        parent: BorrowedHandle<'_>,
        name: &str,
    ) -> io::Result<WinFileId> {
        let file = open_child_real_file_nofollow(parent, name).map_err(|err| match err {
            ReadChildFileError::NotFound => io::Error::new(io::ErrorKind::NotFound, "not found"),
            ReadChildFileError::NotRealFile => io::Error::other("not a regular file"),
            ReadChildFileError::Io(e) => e,
        })?;
        handle_file_id(file.as_handle())
    }

    fn is_real_dir_handle(handle: BorrowedHandle<'_>) -> io::Result<bool> {
        let mut info = std::mem::MaybeUninit::<BY_HANDLE_FILE_INFORMATION>::zeroed();
        // SAFETY: `handle` is valid and `info` is writable.
        let ok = unsafe { GetFileInformationByHandle(handle.as_raw_handle(), info.as_mut_ptr()) };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `GetFileInformationByHandle` initialized `info` on success.
        let attrs = unsafe { info.assume_init() }.dwFileAttributes;
        Ok((attrs & FILE_ATTRIBUTE_DIRECTORY) != 0 && (attrs & FILE_ATTRIBUTE_REPARSE_POINT) == 0)
    }

    pub(super) fn open_real_dir_nofollow(path: &Path) -> io::Result<OwnedHandle> {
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
        // SAFETY: `raw` is a newly created valid Windows handle.
        let handle = unsafe { OwnedHandle::from_raw_handle(raw) };
        if !is_real_dir_handle(handle.as_handle())? {
            return Err(io::Error::other("not a real directory"));
        }
        Ok(handle)
    }

    pub(super) fn open_child_real_dir_nofollow(
        parent: BorrowedHandle<'_>,
        name: &str,
        access: u32,
    ) -> io::Result<OwnedHandle> {
        static ATTRS: AtomicU32 = AtomicU32::new(OBJ_DONT_REPARSE);
        let name_u16: Vec<u16> = OsStr::new(name).encode_wide().collect();
        let byte_len = validate_child_name(&name_u16)?;
        let uname = UnicodeString {
            length: byte_len,
            maximum_length: byte_len,
            buffer: name_u16.as_ptr() as *mut u16,
        };
        let share = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;
        let open_options = FILE_OPEN_REPARSE_POINT | FILE_DIRECTORY_FILE | FILE_SYNCHRONOUS_IO_NONALERT;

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
            let mut iosb = IoStatusBlock { status: 0, information: 0 };
            // SAFETY: `obj` and `uname` live across the synchronous `NtOpenFile` call.
            let status = unsafe { NtOpenFile(&mut raw, access, &obj, &mut iosb, share, open_options) };
            if status >= 0 {
                // SAFETY: `raw` is a newly created kernel handle on NT_SUCCESS.
                Ok(unsafe { OwnedHandle::from_raw_handle(raw) })
            } else {
                Err(status)
            }
        };

        let cur = ATTRS.load(Ordering::Relaxed);
        let handle = match try_open(cur) {
            Err(STATUS_INVALID_PARAMETER) if cur == OBJ_DONT_REPARSE => {
                ATTRS.store(0, Ordering::Relaxed);
                try_open(0)
            }
            other => other,
        }
        .map_err(ntstatus_to_io_error)?;
        if !is_real_dir_handle(handle.as_handle())? {
            return Err(io::Error::other("not a real directory"));
        }
        Ok(handle)
    }

    pub(super) fn rename_open_handle_into(
        handle: BorrowedHandle<'_>,
        target_parent: BorrowedHandle<'_>,
        to_name: &str,
        replace_if_exists: bool,
    ) -> io::Result<()> {
        let to_u16: Vec<u16> = OsStr::new(to_name).encode_wide().collect();
        let byte_len = validate_child_name(&to_u16)?;
        let name_offset = std::mem::offset_of!(FileRenameInformation, file_name);
        let info_len = (name_offset + (byte_len as usize))
            .max(std::mem::size_of::<FileRenameInformation>());
        let words = info_len.div_ceil(std::mem::size_of::<u64>());
        let mut buf = vec![0u64; words];
        // SAFETY: `buf` is 8-byte aligned and sized to hold `FileRenameInformation` + `to_u16`.
        unsafe {
            let hdr = buf.as_mut_ptr() as *mut FileRenameInformation;
            (*hdr).replace_if_exists = u8::from(replace_if_exists);
            (*hdr).root_directory = target_parent.as_raw_handle();
            (*hdr).file_name_length = byte_len as u32;
            let dst = std::ptr::addr_of_mut!((*hdr).file_name) as *mut u16;
            ptr::copy_nonoverlapping(to_u16.as_ptr(), dst, to_u16.len());
        }
        let mut iosb = IoStatusBlock { status: 0, information: 0 };
        // SAFETY: `handle` is open with `DELETE`, `buf` holds a valid `FileRenameInformation`.
        let status = unsafe {
            NtSetInformationFile(
                handle.as_raw_handle(),
                &mut iosb,
                buf.as_ptr().cast(),
                info_len as u32,
                FILE_RENAME_INFORMATION_CLASS,
            )
        };
        if status >= 0 {
            Ok(())
        } else {
            Err(ntstatus_to_io_error(status))
        }
    }

    fn create_exclusive_temp_file_for_rename_with_options(
        parent: BorrowedHandle<'_>,
        name: &str,
        extra_options: u32,
    ) -> io::Result<std::fs::File> {
        static ATTRS: AtomicU32 = AtomicU32::new(OBJ_DONT_REPARSE);
        let name_u16: Vec<u16> = OsStr::new(name).encode_wide().collect();
        let byte_len = validate_child_name(&name_u16)?;
        let uname = UnicodeString {
            length: byte_len,
            maximum_length: byte_len,
            buffer: name_u16.as_ptr() as *mut u16,
        };
        let access = DELETE | FILE_READ_DATA | FILE_WRITE_DATA | FILE_READ_ATTRIBUTES | SYNCHRONIZE;
        let share = 0;
        let create_options = FILE_NON_DIRECTORY_FILE
            | FILE_SYNCHRONOUS_IO_NONALERT
            | FILE_OPEN_REPARSE_POINT
            | extra_options;

        let try_create = |attrs: u32| -> Result<OwnedHandle, i32> {
            let obj = ObjectAttributes {
                length: std::mem::size_of::<ObjectAttributes>() as u32,
                root_directory: parent.as_raw_handle(),
                object_name: &uname,
                attributes: attrs,
                security_descriptor: ptr::null_mut(),
                security_quality_of_service: ptr::null_mut(),
            };
            let mut raw: HANDLE = ptr::null_mut();
            let mut iosb = IoStatusBlock { status: 0, information: 0 };
            // SAFETY: `obj` and `uname` live across the synchronous `NtCreateFile` call.
            let status = unsafe {
                NtCreateFile(
                    &mut raw,
                    access,
                    &obj,
                    &mut iosb,
                    ptr::null(),
                    FILE_ATTRIBUTE_NORMAL,
                    share,
                    FILE_CREATE,
                    create_options,
                    ptr::null_mut(),
                    0,
                )
            };
            if status >= 0 {
                // SAFETY: `raw` is a newly created kernel handle on NT_SUCCESS.
                Ok(unsafe { OwnedHandle::from_raw_handle(raw) })
            } else {
                Err(status)
            }
        };

        let cur = ATTRS.load(Ordering::Relaxed);
        let handle = match try_create(cur) {
            Err(STATUS_INVALID_PARAMETER) if cur == OBJ_DONT_REPARSE => {
                ATTRS.store(0, Ordering::Relaxed);
                try_create(0)
            }
            other => other,
        }
        .map_err(ntstatus_to_io_error)?;
        if !is_real_file_handle(handle.as_handle())? {
            let _ = mark_handle_for_delete(handle.as_handle());
            return Err(io::Error::other("created file is not a regular file"));
        }
        Ok(std::fs::File::from(handle))
    }

    /// Create a brand-new regular file `name` strictly inside `parent` with
    /// exclusive access (`share = 0`, denying all concurrent read, write, and
    /// delete/rename opens) and `DELETE | FILE_READ_DATA | FILE_WRITE_DATA |
    /// FILE_READ_ATTRIBUTES | SYNCHRONIZE` so the caller can write, flush,
    /// verify SHA-256 directly on the open handle, and atomically rename that
    /// exact handle into place without ever closing it or reopening a pathname.
    pub(super) fn create_exclusive_temp_file_for_rename(
        parent: BorrowedHandle<'_>,
        name: &str,
    ) -> io::Result<std::fs::File> {
        create_exclusive_temp_file_for_rename_with_options(parent, name, 0)
    }

    pub(super) enum DurableWriteError {
        /// Failed before the temp file was renamed onto the target name;
        /// the target marker was NOT published.
        BeforePublish(io::Error),
        /// The temp file was already written, flushed, and renamed onto the
        /// target name (so the marker IS now visible on disk); only the
        /// post-rename flush failed.
        AfterPublishFlush(io::Error),
    }

    impl DurableWriteError {
        pub(super) fn into_io(self) -> io::Error {
            match self {
                Self::BeforePublish(err) | Self::AfterPublishFlush(err) => err,
            }
        }
    }

    /// Atomically and durably write `bytes` into child file `name` strictly
    /// inside pinned directory handle `parent`: creates an exclusive
    /// write-through temporary file in `parent`, writes and flushes its bytes
    /// (`FlushFileBuffers`), atomically renames the open handle onto `name`,
    /// and flushes again so NTFS commits the rename metadata before return.
    pub(super) fn write_durable_child_file_in_handle(
        parent: BorrowedHandle<'_>,
        name: &str,
        bytes: &[u8],
    ) -> io::Result<()> {
        write_durable_child_file_in_handle_with_post_sync(parent, name, bytes, |f| f.sync_all())
            .map_err(DurableWriteError::into_io)
    }

    pub(super) fn write_durable_child_file_in_handle_with_post_sync<PostSync>(
        parent: BorrowedHandle<'_>,
        name: &str,
        bytes: &[u8],
        post_sync: PostSync,
    ) -> Result<(), DurableWriteError>
    where
        PostSync: FnOnce(&std::fs::File) -> io::Result<()>,
    {
        use std::io::Write as _;
        static NEXT_TMP: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let name_u16: Vec<u16> = OsStr::new(name).encode_wide().collect();
        let _ = validate_child_name(&name_u16).map_err(DurableWriteError::BeforePublish)?;
        let mut last_err = None;
        let mut file = None;
        for _ in 0..32 {
            let seq = NEXT_TMP.fetch_add(1, Ordering::Relaxed);
            let tmp_name = format!(".{name}.tmp-{}-{seq}", std::process::id());
            match create_exclusive_temp_file_for_rename_with_options(
                parent,
                &tmp_name,
                FILE_WRITE_THROUGH,
            ) {
                Ok(f) => {
                    file = Some(f);
                    break;
                }
                Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {
                    last_err = Some(err);
                    continue;
                }
                Err(err) => return Err(DurableWriteError::BeforePublish(err)),
            }
        }
        let mut file = file.ok_or_else(|| {
            DurableWriteError::BeforePublish(last_err.unwrap_or_else(|| {
                io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    "could not allocate durable temporary file name",
                )
            }))
        })?;
        let pre_rename = (|| -> io::Result<()> {
            file.write_all(bytes)?;
            file.sync_all()?;
            rename_open_handle_into(file.as_handle(), parent, name, true)?;
            Ok(())
        })();
        if let Err(err) = pre_rename {
            delete_open_file_handle(file);
            return Err(DurableWriteError::BeforePublish(err));
        }
        post_sync(&file).map_err(DurableWriteError::AfterPublishFlush)?;
        Ok(())
    }

    pub(super) fn rename_child_file_in_dir(
        parent: BorrowedHandle<'_>,
        from_name: &str,
        to_name: &str,
        replace_if_exists: bool,
    ) -> io::Result<()> {
        let handle = open_child_nofollow_raw(
            parent,
            from_name,
            DELETE | FILE_READ_ATTRIBUTES | SYNCHRONIZE,
            FILE_NON_DIRECTORY_FILE,
        )?;
        if !is_real_file_handle(handle.as_handle())? {
            return Err(io::Error::other("not a regular file"));
        }
        rename_open_handle_into(handle.as_handle(), parent, to_name, replace_if_exists)
    }

    pub(super) fn mark_handle_for_delete(handle: BorrowedHandle<'_>) -> io::Result<()> {
        let info = FileDispositionInformation { delete_file: 1 };
        let mut iosb = IoStatusBlock { status: 0, information: 0 };
        // SAFETY: `handle` is open with `DELETE`, `info` matches `FileDispositionInformation`.
        let status = unsafe {
            NtSetInformationFile(
                handle.as_raw_handle(),
                &mut iosb,
                (&raw const info).cast(),
                std::mem::size_of::<FileDispositionInformation>() as u32,
                FILE_DISPOSITION_INFORMATION_CLASS,
            )
        };
        if status >= 0 {
            Ok(())
        } else {
            Err(ntstatus_to_io_error(status))
        }
    }

    pub(super) fn delete_open_file_handle(file: std::fs::File) {
        let _ = mark_handle_for_delete(file.as_handle());
        drop(file);
    }

    /// Resolve the real, symlink/junction-free volume path of an already-open
    /// handle via `GetFinalPathNameByHandleW` so `CreateProcessW` launches the
    /// exact pinned file even if an ancestor directory above `directory` was a
    /// junction.
    pub(super) fn handle_final_path(handle: BorrowedHandle<'_>) -> io::Result<PathBuf> {
        let mut buf = vec![0u16; 260];
        loop {
            // SAFETY: `handle` is valid and `buf` holds `buf.len()` UTF-16 code units.
            let len = unsafe {
                GetFinalPathNameByHandleW(
                    handle.as_raw_handle(),
                    buf.as_mut_ptr(),
                    buf.len() as u32,
                    VOLUME_NAME_DOS,
                )
            } as usize;
            if len == 0 {
                return Err(io::Error::last_os_error());
            }
            if len < buf.len() {
                let raw = OsString::from_wide(&buf[..len]);
                return Ok(super::super::strip_verbatim_prefix(PathBuf::from(raw)));
            }
            buf.resize(len + 1, 0);
        }
    }

    pub(super) fn is_real_file_handle(handle: BorrowedHandle<'_>) -> io::Result<bool> {
        let mut info = std::mem::MaybeUninit::<BY_HANDLE_FILE_INFORMATION>::zeroed();
        // SAFETY: `handle` is valid and `info` is writable.
        let ok = unsafe { GetFileInformationByHandle(handle.as_raw_handle(), info.as_mut_ptr()) };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `GetFileInformationByHandle` initialized `info` on success.
        let attrs = unsafe { info.assume_init() }.dwFileAttributes;
        Ok((attrs & FILE_ATTRIBUTE_DIRECTORY) == 0 && (attrs & FILE_ATTRIBUTE_REPARSE_POINT) == 0)
    }

    pub(super) enum ReadChildFileError {
        NotFound,
        NotRealFile,
        Io(io::Error),
    }

    fn open_child_nofollow_raw_with_share(
        parent: BorrowedHandle<'_>,
        name: &str,
        access: u32,
        share: u32,
        extra_options: u32,
    ) -> io::Result<OwnedHandle> {
        static ATTRS: AtomicU32 = AtomicU32::new(OBJ_DONT_REPARSE);
        let name_u16: Vec<u16> = OsStr::new(name).encode_wide().collect();
        let byte_len = validate_child_name(&name_u16)?;
        let uname = UnicodeString {
            length: byte_len,
            maximum_length: byte_len,
            buffer: name_u16.as_ptr() as *mut u16,
        };
        let open_options = FILE_OPEN_REPARSE_POINT | FILE_SYNCHRONOUS_IO_NONALERT | extra_options;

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
            let mut iosb = IoStatusBlock { status: 0, information: 0 };
            // SAFETY: `obj` and `uname` live across the synchronous `NtOpenFile` call.
            let status = unsafe { NtOpenFile(&mut raw, access, &obj, &mut iosb, share, open_options) };
            if status >= 0 {
                // SAFETY: `raw` is a newly created kernel handle on NT_SUCCESS.
                Ok(unsafe { OwnedHandle::from_raw_handle(raw) })
            } else {
                Err(status)
            }
        };

        let cur = ATTRS.load(Ordering::Relaxed);
        match try_open(cur) {
            Err(STATUS_INVALID_PARAMETER) if cur == OBJ_DONT_REPARSE => {
                ATTRS.store(0, Ordering::Relaxed);
                try_open(0)
            }
            other => other,
        }
        .map_err(ntstatus_to_io_error)
    }

    fn open_child_nofollow_raw(
        parent: BorrowedHandle<'_>,
        name: &str,
        access: u32,
        extra_options: u32,
    ) -> io::Result<OwnedHandle> {
        open_child_nofollow_raw_with_share(
            parent,
            name,
            access,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            extra_options,
        )
    }

    fn open_child_real_file_nofollow_with_share(
        parent: BorrowedHandle<'_>,
        name: &str,
        share: u32,
    ) -> Result<std::fs::File, ReadChildFileError> {
        let handle = match open_child_nofollow_raw_with_share(
            parent,
            name,
            FILE_READ_DATA | FILE_READ_ATTRIBUTES | SYNCHRONIZE,
            share,
            FILE_NON_DIRECTORY_FILE,
        ) {
            Ok(h) => h,
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                return Err(ReadChildFileError::NotFound);
            }
            Err(err)
                if err.raw_os_error() == Some(ERROR_REPARSE_POINT_ENCOUNTERED)
                    || err.kind() == io::ErrorKind::IsADirectory =>
            {
                return Err(ReadChildFileError::NotRealFile);
            }
            Err(err) => return Err(ReadChildFileError::Io(err)),
        };
        match is_real_file_handle(handle.as_handle()) {
            Ok(true) => Ok(std::fs::File::from(handle)),
            Ok(false) => Err(ReadChildFileError::NotRealFile),
            Err(err) => Err(ReadChildFileError::Io(err)),
        }
    }

    pub(super) fn open_child_real_file_nofollow(
        parent: BorrowedHandle<'_>,
        name: &str,
    ) -> Result<std::fs::File, ReadChildFileError> {
        open_child_real_file_nofollow_with_share(
            parent,
            name,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
        )
    }

    pub(super) fn read_child_real_file_string_nofollow(
        parent: BorrowedHandle<'_>,
        name: &str,
    ) -> Result<String, ReadChildFileError> {
        let mut file = open_child_real_file_nofollow(parent, name)?;
        let mut text = String::new();
        file.read_to_string(&mut text)
            .map_err(ReadChildFileError::Io)?;
        Ok(text)
    }

    /// Whether child regular file `name` strictly inside `parent` currently
    /// exists with exact NTFS file identity `expected_id` AND SHA-256 matching
    /// `expected_sha256`. Returns `Ok(false)` when absent, non-regular, or
    /// mismatched, and propagates `Err` on I/O errors so callers fail closed.
    pub(super) fn child_file_matches_id_and_sha256_nofollow(
        parent: BorrowedHandle<'_>,
        name: &str,
        expected_id: WinFileId,
        expected_sha256: &str,
    ) -> io::Result<bool> {
        let mut file = match open_child_real_file_nofollow(parent, name) {
            Ok(file) => file,
            Err(ReadChildFileError::NotFound | ReadChildFileError::NotRealFile) => {
                return Ok(false);
            }
            Err(ReadChildFileError::Io(err)) => return Err(err),
        };
        let live_id = handle_file_id(file.as_handle())?;
        if live_id != expected_id {
            return Ok(false);
        }
        let mut hasher = Sha256::new();
        let mut buf = [0u8; 65536];
        loop {
            let n = file.read(&mut buf)?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
        }
        let actual = format!("{:x}", hasher.finalize());
        Ok(actual.eq_ignore_ascii_case(expected_sha256))
    }

    pub(super) fn delete_child_real_file_nofollow(parent: BorrowedHandle<'_>, name: &str) -> bool {
        let handle = match open_child_nofollow_raw(
            parent,
            name,
            DELETE | FILE_READ_ATTRIBUTES | SYNCHRONIZE,
            FILE_NON_DIRECTORY_FILE,
        ) {
            Ok(h) => h,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return true,
            Err(_) => return false,
        };
        mark_handle_for_delete(handle.as_handle()).is_ok()
    }

    pub(super) enum VerifyStageError {
        Transient(io::Error),
        Invalid,
    }

    pub(super) struct VerifiedStagedExe {
        pub(super) file: std::fs::File,
        pub(super) file_id: WinFileId,
        pub(super) sha256: String,
    }

    fn verify_staged_exe_in_handle_with_share(
        stage_h: BorrowedHandle<'_>,
        exe_share: u32,
    ) -> Result<VerifiedStagedExe, VerifyStageError> {
        let expected_raw = match read_child_real_file_string_nofollow(stage_h, "sha256") {
            Ok(text) => text,
            Err(ReadChildFileError::Io(err))
                if super::super::is_transient_io_error(&err) =>
            {
                return Err(VerifyStageError::Transient(err));
            }
            Err(_) => return Err(VerifyStageError::Invalid),
        };
        let expected = expected_raw.trim();
        if expected.len() != 64 || !expected.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(VerifyStageError::Invalid);
        }
        let mut exe = match open_child_real_file_nofollow_with_share(stage_h, "zeron.exe", exe_share)
        {
            Ok(file) => file,
            Err(ReadChildFileError::Io(err))
                if super::super::is_transient_io_error(&err) =>
            {
                return Err(VerifyStageError::Transient(err));
            }
            Err(_) => return Err(VerifyStageError::Invalid),
        };
        let file_id = match handle_file_id(exe.as_handle()) {
            Ok(id) => id,
            Err(err) if super::super::is_transient_io_error(&err) => {
                return Err(VerifyStageError::Transient(err));
            }
            Err(_) => return Err(VerifyStageError::Invalid),
        };
        let mut hasher = Sha256::new();
        let mut buf = [0u8; 65536];
        loop {
            match exe.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => hasher.update(&buf[..n]),
                Err(err) if super::super::is_transient_io_error(&err) => {
                    return Err(VerifyStageError::Transient(err));
                }
                Err(_) => return Err(VerifyStageError::Invalid),
            }
        }
        let actual = format!("{:x}", hasher.finalize());
        if actual == expected.to_ascii_lowercase() {
            Ok(VerifiedStagedExe {
                file: exe,
                file_id,
                sha256: actual,
            })
        } else {
            Err(VerifyStageError::Invalid)
        }
    }

    /// Verify `sha256` + `zeron.exe` strictly relative to the already-open
    /// `stage_h` handle with normal sharing (used by startup cleanup).
    pub(super) fn verify_staged_exe_in_handle(
        stage_h: BorrowedHandle<'_>,
    ) -> Result<VerifiedStagedExe, VerifyStageError> {
        verify_staged_exe_in_handle_with_share(
            stage_h,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
        )
    }

    /// Verify `sha256` + `zeron.exe` strictly relative to `stage_h` while
    /// holding `zeron.exe` open with `FILE_SHARE_READ` ONLY (denying ALL write
    /// and delete/rename access to `zeron.exe` and preventing renames of
    /// `stage_h` and its ancestors while the handle remains open across
    /// version probing, recovery, validation, and binary swap).
    pub(super) fn verify_staged_exe_in_handle_read_locked(
        stage_h: BorrowedHandle<'_>,
    ) -> Result<VerifiedStagedExe, VerifyStageError> {
        verify_staged_exe_in_handle_with_share(stage_h, FILE_SHARE_READ)
    }

    pub(super) enum MoveBackError {
        /// `<directory>\beta` or `<directory>\beta\<version>` does not exist.
        SourceMissing,
        /// `package\beta\<version>` already exists inside the pinned `stage_h`.
        DestinationAlreadyExists,
        /// Any other failure (missing destination `package`/`beta`, junction,
        /// sharing violation, etc.) while `<directory>\beta\<version>` still exists.
        Failed(io::Error),
    }

    /// Open `directory` and its direct child staging directory `stage_dir`
    /// strictly relative to `directory_h` so every subsequent check and rename
    /// shares the exact same pinned handles.
    pub(super) fn open_stage_handles(
        staged: &Path,
        directory: &Path,
    ) -> io::Result<(OwnedHandle, OwnedHandle)> {
        let stage_dir = staged
            .parent()
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "staged update has no parent"))?;
        let stage_parent = stage_dir
            .parent()
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "stage has no parent"))?;
        let same_parent = stage_parent == directory
            || (std::fs::canonicalize(stage_parent).ok() == std::fs::canonicalize(directory).ok()
                && std::fs::canonicalize(directory).is_ok());
        if !same_parent {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "staged update is not inside the installation directory",
            ));
        }
        let stage_name = stage_dir
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "invalid stage folder name"))?;
        let directory_h = open_real_dir_nofollow(directory)?;
        let stage_h = open_child_real_dir_nofollow(
            directory_h.as_handle(),
            stage_name,
            FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES | SYNCHRONIZE,
        )?;
        Ok((directory_h, stage_h))
    }

    /// Move `<directory_h>\beta\<version>` back into `<stage_h>\package\beta\<version>`
    /// strictly relative to the already-pinned `directory_h` and `stage_h` handles,
    /// distinguishing `SourceMissing` from destination errors.
    pub(super) fn move_version_dir_back_from_handles(
        directory_h: BorrowedHandle<'_>,
        stage_h: BorrowedHandle<'_>,
        version: &str,
    ) -> Result<(), MoveBackError> {
        let installed_beta_h = match open_child_real_dir_nofollow(
            directory_h,
            super::BETA,
            FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES | SYNCHRONIZE,
        ) {
            Ok(h) => h,
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                return Err(MoveBackError::SourceMissing);
            }
            Err(err) => return Err(MoveBackError::Failed(err)),
        };
        let target_h = match open_child_real_dir_nofollow(
            installed_beta_h.as_handle(),
            version,
            DELETE | FILE_READ_ATTRIBUTES | SYNCHRONIZE,
        ) {
            Ok(h) => h,
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                return Err(MoveBackError::SourceMissing);
            }
            Err(err) => return Err(MoveBackError::Failed(err)),
        };
        let package_h = open_child_real_dir_nofollow(
            stage_h,
            super::PACKAGE,
            FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES | SYNCHRONIZE,
        )
        .map_err(MoveBackError::Failed)?;
        let incoming_beta_h = open_child_real_dir_nofollow(
            package_h.as_handle(),
            super::BETA,
            FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES | SYNCHRONIZE,
        )
        .map_err(MoveBackError::Failed)?;
        match rename_open_handle_into(target_h.as_handle(), incoming_beta_h.as_handle(), version, false) {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {
                Err(MoveBackError::DestinationAlreadyExists)
            }
            Err(err) => Err(MoveBackError::Failed(err)),
        }
    }

    /// Rename `<directory_h>\beta\<aside_name>` back to `<directory_h>\beta\<version>`
    /// strictly relative to `directory_h` without replacing an existing folder.
    pub(super) fn restore_backup_version_dir_in_handles(
        directory_h: BorrowedHandle<'_>,
        aside_name: &str,
        version: &str,
    ) -> Result<(), MoveBackError> {
        let installed_beta_h = match open_child_real_dir_nofollow(
            directory_h,
            super::BETA,
            FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES | SYNCHRONIZE,
        ) {
            Ok(h) => h,
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                return Err(MoveBackError::SourceMissing);
            }
            Err(err) => return Err(MoveBackError::Failed(err)),
        };
        let aside_h = match open_child_real_dir_nofollow(
            installed_beta_h.as_handle(),
            aside_name,
            DELETE | FILE_READ_ATTRIBUTES | SYNCHRONIZE,
        ) {
            Ok(h) => h,
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                return Err(MoveBackError::SourceMissing);
            }
            Err(err) => return Err(MoveBackError::Failed(err)),
        };
        match rename_open_handle_into(aside_h.as_handle(), installed_beta_h.as_handle(), version, false) {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {
                Err(MoveBackError::DestinationAlreadyExists)
            }
            Err(err) => Err(MoveBackError::Failed(err)),
        }
    }

    /// Whether `<directory_h>\beta\<version>` currently exists as a real directory.
    pub(super) fn beta_version_exists_in_handles(
        directory_h: BorrowedHandle<'_>,
        version: &str,
    ) -> io::Result<bool> {
        let installed_beta_h = match open_child_real_dir_nofollow(
            directory_h,
            super::BETA,
            FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES | SYNCHRONIZE,
        ) {
            Ok(h) => h,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(err) => return Err(err),
        };
        match open_child_real_dir_nofollow(
            installed_beta_h.as_handle(),
            version,
            FILE_READ_ATTRIBUTES | SYNCHRONIZE,
        ) {
            Ok(_) => Ok(true),
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(err) => Err(err),
        }
    }
}

/// Restore any journaled replacement backup recorded by [`REPLACED_VERSION_FILES_BACKUP`]
/// strictly relative to `(directory_h, stage_h)` after `<install>\beta\<version>`
/// has been vacated (or was missing after a mid-replace crash).
fn restore_backup_from_handles(
    directory_h: std::os::windows::io::BorrowedHandle<'_>,
    stage_h: std::os::windows::io::BorrowedHandle<'_>,
    expected_version: &str,
) -> Result<(), win_nofollow_rename::MoveBackError> {
    let text = match win_nofollow_rename::read_child_real_file_string_nofollow(
        stage_h,
        REPLACED_VERSION_FILES_BACKUP,
    ) {
        Ok(text) => text,
        Err(win_nofollow_rename::ReadChildFileError::NotFound) => return Ok(()),
        Err(win_nofollow_rename::ReadChildFileError::NotRealFile) => {
            win_nofollow_rename::delete_child_real_file_nofollow(
                stage_h,
                REPLACED_VERSION_FILES_BACKUP,
            );
            return Ok(());
        }
        Err(win_nofollow_rename::ReadChildFileError::Io(err)) => {
            return Err(win_nofollow_rename::MoveBackError::Failed(err));
        }
    };
    let Some((recorded_ver, aside_name)) = parse_backup_marker(&text) else {
        win_nofollow_rename::delete_child_real_file_nofollow(stage_h, REPLACED_VERSION_FILES_BACKUP);
        return Ok(());
    };
    if recorded_ver != expected_version {
        return Ok(());
    }
    match win_nofollow_rename::restore_backup_version_dir_in_handles(
        directory_h,
        &aside_name,
        &recorded_ver,
    ) {
        Ok(()) | Err(win_nofollow_rename::MoveBackError::SourceMissing) => {
            if win_nofollow_rename::delete_child_real_file_nofollow(
                stage_h,
                REPLACED_VERSION_FILES_BACKUP,
            ) {
                Ok(())
            } else {
                Err(win_nofollow_rename::MoveBackError::Failed(
                    std::io::Error::other("could not delete replacement backup marker"),
                ))
            }
        }
        Err(err) => Err(err),
    }
}

/// Whether a staged version-files move or replacement for `recorded` is proven
/// to have committed, strictly from pinned `(directory_h, stage_h)` handles:
/// - Durable commit marker [`COMMITTED_VERSION_FILES`] equals `recorded`
///   (required for `complete_install` same-version repairs and also written
///   after `apply` swap), OR
/// - Durable pre-swap executable identity [`SWAP_TARGET_EXE_FILE`] matches
///   `recorded` AND `<install>\<installed_name>` currently has that exact
///   newly created NTFS file identity and SHA-256 digest AND
///   `<install>\beta\<recorded>` exists (proves both post-move verification and
///   executable swap committed, covering a crash between swap and
///   [`COMMITTED_VERSION_FILES`] including same-version replacements), OR
/// - Cross-version executable swap proof: `keep == Some(recorded)`,
///   `<install>\beta\<recorded>` exists, AND [`MOVED_VERSION_FILES_ORIGIN`]
///   explicitly records a strictly different originating version
///   (`origin != recorded`), proving that the running `recorded` binary could
///   only be active because the cross-version swap already committed.
///
/// Without one of those three proofs, `<install>\beta\<recorded>` existing
/// alone NEVER proves commit (a crash right after `install_version_files` moved
/// incoming resources into place already satisfies directory existence), so
/// recovery rolls back both the moved folder and any journaled backup.
fn is_staged_move_committed_in_handles(
    directory_h: std::os::windows::io::BorrowedHandle<'_>,
    stage_h: std::os::windows::io::BorrowedHandle<'_>,
    recorded: &str,
    keep: Option<&str>,
) -> std::io::Result<bool> {
    match win_nofollow_rename::read_child_real_file_string_nofollow(
        stage_h,
        COMMITTED_VERSION_FILES,
    ) {
        Ok(text)
            if text.trim() == recorded
                && win_nofollow_rename::beta_version_exists_in_handles(directory_h, recorded)? =>
        {
            return Ok(true);
        }
        Ok(_)
        | Err(win_nofollow_rename::ReadChildFileError::NotFound)
        | Err(win_nofollow_rename::ReadChildFileError::NotRealFile) => {}
        Err(win_nofollow_rename::ReadChildFileError::Io(err)) => return Err(err),
    }
    match win_nofollow_rename::read_child_real_file_string_nofollow(stage_h, SWAP_TARGET_EXE_FILE) {
        Ok(text) => {
            if let Some(rec) = parse_swap_target_record(&text)
                && rec.version == recorded
                && win_nofollow_rename::child_file_matches_id_and_sha256_nofollow(
                    directory_h,
                    &rec.installed_name,
                    rec.file_id,
                    &rec.sha256,
                )?
                && win_nofollow_rename::beta_version_exists_in_handles(directory_h, recorded)?
            {
                return Ok(true);
            }
        }
        Err(win_nofollow_rename::ReadChildFileError::NotFound)
        | Err(win_nofollow_rename::ReadChildFileError::NotRealFile) => {}
        Err(win_nofollow_rename::ReadChildFileError::Io(err)) => return Err(err),
    }
    if keep != Some(recorded) {
        return Ok(false);
    }
    let cross_version_origin = match win_nofollow_rename::read_child_real_file_string_nofollow(
        stage_h,
        MOVED_VERSION_FILES_ORIGIN,
    ) {
        Ok(text) => {
            let origin = text.trim();
            valid_version(origin) && origin != recorded
        }
        Err(win_nofollow_rename::ReadChildFileError::NotFound)
        | Err(win_nofollow_rename::ReadChildFileError::NotRealFile) => false,
        Err(win_nofollow_rename::ReadChildFileError::Io(err)) => return Err(err),
    };
    if !cross_version_origin {
        return Ok(false);
    }
    win_nofollow_rename::beta_version_exists_in_handles(directory_h, recorded)
}

fn clear_stage_aux_markers_in_handle(stage_h: std::os::windows::io::BorrowedHandle<'_>) {
    let _ = win_nofollow_rename::delete_child_real_file_nofollow(stage_h, MOVED_BACK_VERSION_FILES);
    let _ = win_nofollow_rename::delete_child_real_file_nofollow(
        stage_h,
        MOVED_VERSION_FILES_ORIGIN,
    );
    let _ = win_nofollow_rename::delete_child_real_file_nofollow(stage_h, SWAP_TARGET_EXE_FILE);
    let _ = win_nofollow_rename::delete_child_real_file_nofollow(stage_h, COMMITTED_VERSION_FILES);
}

/// Move a version folder back from `<install>\beta\<version>` into
/// `package\beta\<version>` strictly via verified nofollow handles pinned under
/// `directory_h` when a subsequent apply step (such as [`swap_into_place`])
/// fails, AND restore any journaled replacement backup back into
/// `<install>\beta\<version>` so neither the staged update nor the previous
/// installation is lost.
///
/// Clears [`MOVED_VERSION_FILES`] / [`REPLACED_VERSION_FILES_BACKUP`] strictly
/// relative to `stage_h` ONLY when each respective rename succeeds. If Phase 1
/// succeeds in moving `<install>\beta\<version>` back to staging but
/// [`MOVED_VERSION_FILES`] cannot be unlinked yet, durably records
/// [`MOVED_BACK_VERSION_FILES`] BEFORE Phase 2 restores the backup (and skips
/// Phase 2 if neither marker update succeeds) so subsequent recovery passes
/// never mistake the completed Phase 1 for a destination collision.
fn restore_staged_version_files(staged: &Path, directory: &Path, version: &str) -> bool {
    use std::os::windows::io::AsHandle as _;
    let Ok((directory_h, stage_h)) = win_nofollow_rename::open_stage_handles(staged, directory)
    else {
        return false;
    };
    // Never roll back if `COMMITTED_VERSION_FILES` is already visible on disk
    // (or unreadable) so rollback and crash recovery always agree on the
    // transaction decision.
    match win_nofollow_rename::read_child_real_file_string_nofollow(
        stage_h.as_handle(),
        COMMITTED_VERSION_FILES,
    ) {
        Ok(text) if text.trim() == version => return false,
        Err(win_nofollow_rename::ReadChildFileError::Io(_)) => return false,
        Ok(_)
        | Err(win_nofollow_rename::ReadChildFileError::NotFound)
        | Err(win_nofollow_rename::ReadChildFileError::NotRealFile) => {}
    }
    let already_moved_back = match win_nofollow_rename::read_child_real_file_string_nofollow(
        stage_h.as_handle(),
        MOVED_BACK_VERSION_FILES,
    ) {
        Ok(text) => text.trim() == version,
        Err(win_nofollow_rename::ReadChildFileError::NotFound)
        | Err(win_nofollow_rename::ReadChildFileError::NotRealFile) => false,
        Err(win_nofollow_rename::ReadChildFileError::Io(_)) => return false,
    };
    let move_back_ok = if already_moved_back {
        true
    } else {
        matches!(
            win_nofollow_rename::move_version_dir_back_from_handles(
                directory_h.as_handle(),
                stage_h.as_handle(),
                version,
            ),
            Ok(()) | Err(win_nofollow_rename::MoveBackError::SourceMissing)
        )
    };
    if !move_back_ok {
        return false;
    }
    let moved_cleared = win_nofollow_rename::delete_child_real_file_nofollow(
        stage_h.as_handle(),
        MOVED_VERSION_FILES,
    );
    let phase1_settled = moved_cleared
        || already_moved_back
        || win_nofollow_rename::write_durable_child_file_in_handle(
            stage_h.as_handle(),
            MOVED_BACK_VERSION_FILES,
            version.as_bytes(),
        )
        .is_ok();
    if !phase1_settled {
        return false;
    }
    let backup_ok = restore_backup_from_handles(
        directory_h.as_handle(),
        stage_h.as_handle(),
        version,
    )
    .is_ok();
    if moved_cleared && backup_ok {
        clear_stage_aux_markers_in_handle(stage_h.as_handle());
    }
    let _ = std::fs::remove_dir(directory.join(BETA));
    moved_cleared && backup_ok
}

/// Complete any interrupted rollback recorded by [`MOVED_VERSION_FILES`] and/or
/// [`REPLACED_VERSION_FILES_BACKUP`] strictly through the already-opened and
/// verified `(directory_h, stage_h)` handle pair before
/// [`super::validate_windows_apply_stage`] inspects `package\beta\<version>`.
/// Never moves a durably committed version's `beta\<version>` folder back into
/// staging, rolls back uncommitted same-version replacements cleanly, honors
/// [`MOVED_BACK_VERSION_FILES`] when Phase 1 already finished with a locked
/// move marker, and never clears markers on a destination collision.
fn recover_moved_staged_version_files_in_handles(
    directory_h: std::os::windows::io::BorrowedHandle<'_>,
    stage_h: std::os::windows::io::BorrowedHandle<'_>,
    directory: &Path,
    probed_exe_version: &str,
) -> anyhow::Result<()> {
    let probed = probed_exe_version.trim();
    let keep = Some(super::app_version());
    let moved_back_recorded = match win_nofollow_rename::read_child_real_file_string_nofollow(
        stage_h,
        MOVED_BACK_VERSION_FILES,
    ) {
        Ok(text) => {
            let v = text.trim().to_owned();
            if valid_version(&v) { Some(v) } else { None }
        }
        Err(win_nofollow_rename::ReadChildFileError::NotFound)
        | Err(win_nofollow_rename::ReadChildFileError::NotRealFile) => None,
        Err(win_nofollow_rename::ReadChildFileError::Io(err)) => {
            return Err(err).context("reading staged rollback progress marker");
        }
    };
    let mut moved_cleared = true;
    match win_nofollow_rename::read_child_real_file_string_nofollow(stage_h, MOVED_VERSION_FILES) {
        Ok(text) => {
            let recorded = text.trim().to_owned();
            if recorded != probed || !valid_version(&recorded) {
                moved_cleared = win_nofollow_rename::delete_child_real_file_nofollow(
                    stage_h,
                    MOVED_VERSION_FILES,
                );
            } else if is_staged_move_committed_in_handles(directory_h, stage_h, &recorded, keep)
                .with_context(|| {
                    format!(
                        "checking commit state for {}\\{BETA}\\{recorded}",
                        directory.display()
                    )
                })?
            {
                moved_cleared = win_nofollow_rename::delete_child_real_file_nofollow(
                    stage_h,
                    MOVED_VERSION_FILES,
                );
                if !moved_cleared {
                    let _ = win_nofollow_rename::write_durable_child_file_in_handle(
                        stage_h,
                        COMMITTED_VERSION_FILES,
                        recorded.as_bytes(),
                    );
                }
            } else if moved_back_recorded.as_deref() == Some(recorded.as_str()) {
                // Phase 1 already moved `<install>\beta\<recorded>` back into
                // staging; just finish unlinking the move marker without
                // retrying the move.
                moved_cleared = win_nofollow_rename::delete_child_real_file_nofollow(
                    stage_h,
                    MOVED_VERSION_FILES,
                );
            } else {
                match win_nofollow_rename::move_version_dir_back_from_handles(
                    directory_h,
                    stage_h,
                    &recorded,
                ) {
                    Ok(()) | Err(win_nofollow_rename::MoveBackError::SourceMissing) => {
                        moved_cleared = win_nofollow_rename::delete_child_real_file_nofollow(
                            stage_h,
                            MOVED_VERSION_FILES,
                        );
                        if !moved_cleared {
                            win_nofollow_rename::write_durable_child_file_in_handle(
                                stage_h,
                                MOVED_BACK_VERSION_FILES,
                                recorded.as_bytes(),
                            )
                            .context(
                                "recording rollback progress after staged move marker stayed locked",
                            )?;
                        }
                    }
                    Err(win_nofollow_rename::MoveBackError::DestinationAlreadyExists) => {
                        bail!(
                            "cannot restore {}\\{BETA}\\{recorded} back to staging: destination already exists",
                            directory.display(),
                        );
                    }
                    Err(win_nofollow_rename::MoveBackError::Failed(err)) => {
                        return Err(err).with_context(|| {
                            format!(
                                "restoring {}\\{BETA}\\{recorded} back to staging before retrying update",
                                directory.display(),
                            )
                        });
                    }
                }
            }
        }
        Err(win_nofollow_rename::ReadChildFileError::NotFound) => {}
        Err(win_nofollow_rename::ReadChildFileError::NotRealFile) => {
            moved_cleared =
                win_nofollow_rename::delete_child_real_file_nofollow(stage_h, MOVED_VERSION_FILES);
        }
        Err(win_nofollow_rename::ReadChildFileError::Io(err)) => {
            return Err(err).context("reading staged move marker");
        }
    }
    let mut backup_cleared = true;
    match win_nofollow_rename::read_child_real_file_string_nofollow(
        stage_h,
        REPLACED_VERSION_FILES_BACKUP,
    ) {
        Ok(text) => {
            if let Some((recorded_ver, aside_name)) = parse_backup_marker(&text) {
                if recorded_ver != probed {
                    backup_cleared = win_nofollow_rename::delete_child_real_file_nofollow(
                        stage_h,
                        REPLACED_VERSION_FILES_BACKUP,
                    );
                } else if is_staged_move_committed_in_handles(
                    directory_h,
                    stage_h,
                    &recorded_ver,
                    keep,
                )
                .with_context(|| {
                    format!(
                        "checking commit state for {}\\{BETA}\\{recorded_ver}",
                        directory.display()
                    )
                })? {
                    backup_cleared = win_nofollow_rename::delete_child_real_file_nofollow(
                        stage_h,
                        REPLACED_VERSION_FILES_BACKUP,
                    );
                    if !backup_cleared {
                        let _ = win_nofollow_rename::write_durable_child_file_in_handle(
                            stage_h,
                            COMMITTED_VERSION_FILES,
                            recorded_ver.as_bytes(),
                        );
                    }
                } else {
                    match win_nofollow_rename::restore_backup_version_dir_in_handles(
                        directory_h,
                        &aside_name,
                        &recorded_ver,
                    ) {
                        Ok(()) | Err(win_nofollow_rename::MoveBackError::SourceMissing) => {
                            backup_cleared = win_nofollow_rename::delete_child_real_file_nofollow(
                                stage_h,
                                REPLACED_VERSION_FILES_BACKUP,
                            );
                        }
                        Err(win_nofollow_rename::MoveBackError::DestinationAlreadyExists) => {
                            bail!(
                                "cannot restore backup {}\\{BETA}\\{aside_name}: {}\\{BETA}\\{recorded_ver} already exists",
                                directory.display(),
                                directory.display(),
                            );
                        }
                        Err(win_nofollow_rename::MoveBackError::Failed(err)) => {
                            return Err(err).with_context(|| {
                                format!(
                                    "restoring backup {}\\{BETA}\\{aside_name} to {}\\{BETA}\\{recorded_ver}",
                                    directory.display(),
                                    directory.display(),
                                )
                            });
                        }
                    }
                }
            } else {
                backup_cleared = win_nofollow_rename::delete_child_real_file_nofollow(
                    stage_h,
                    REPLACED_VERSION_FILES_BACKUP,
                );
            }
        }
        Err(win_nofollow_rename::ReadChildFileError::NotFound) => {}
        Err(win_nofollow_rename::ReadChildFileError::NotRealFile) => {
            backup_cleared = win_nofollow_rename::delete_child_real_file_nofollow(
                stage_h,
                REPLACED_VERSION_FILES_BACKUP,
            );
        }
        Err(win_nofollow_rename::ReadChildFileError::Io(err)) => {
            return Err(err).context("reading replacement backup marker");
        }
    }
    if moved_cleared && backup_cleared {
        clear_stage_aux_markers_in_handle(stage_h);
    }
    let _ = std::fs::remove_dir(directory.join(BETA));
    ensure!(
        moved_cleared && backup_cleared,
        "could not clear staged version-files recovery markers before retrying update"
    );
    Ok(())
}

#[cfg(test)]
fn recover_moved_staged_version_files(
    staged: &Path,
    directory: &Path,
    probed_exe_version: &str,
) -> anyhow::Result<()> {
    use std::os::windows::io::AsHandle as _;
    let (directory_h, stage_h) = win_nofollow_rename::open_stage_handles(staged, directory)
        .with_context(|| format!("opening staged update handles in {}", directory.display()))?;
    recover_moved_staged_version_files_in_handles(
        directory_h.as_handle(),
        stage_h.as_handle(),
        directory,
        probed_exe_version,
    )
}

/// Settle every sibling `.zeron-update-*` stage in `directory` (excluding
/// `current_stage_dir`, if it lives inside `directory`) BEFORE starting a new
/// resource installation or executable swap:
///
/// - Any sibling stage whose transaction is currently proven committed (e.g.
///   via [`SWAP_TARGET_EXE_FILE`] matching live `zeron.exe` before this stage
///   replaces `zeron.exe`) has its obsolete backup swept and its pending
///   markers cleared; if a marker is locked, [`COMMITTED_VERSION_FILES`] is
///   crystallized and this call fails closed so no overlapping install starts.
/// - Any sibling stage with an uncommitted pending move/backup targeting the
///   same `target_version` is rolled back and its markers cleared; if rollback
///   or marker cleanup fails, this call fails closed.
/// - Any unreadable sibling stage or marker fails closed so an older stage can
///   never later roll back a newer same-version install.
fn settle_other_pending_stages_before_install(
    directory: &Path,
    current_stage_dir: Option<&Path>,
    target_version: Option<&str>,
    keep: Option<&str>,
) -> anyhow::Result<()> {
    use std::os::windows::io::AsHandle as _;
    let directory_h = win_nofollow_rename::open_real_dir_nofollow(directory)
        .with_context(|| format!("opening installation directory {}", directory.display()))?;
    let skip_stage_id = current_stage_dir
        .and_then(|dir| win_nofollow_rename::path_dir_file_id_nofollow(dir).ok());
    settle_other_pending_stages_in_handle(
        directory_h.as_handle(),
        directory,
        skip_stage_id,
        target_version,
        keep,
    )
}

fn settle_other_pending_stages_in_handle(
    directory_h: std::os::windows::io::BorrowedHandle<'_>,
    directory: &Path,
    skip_stage_id: Option<win_nofollow_rename::WinFileId>,
    target_version: Option<&str>,
    keep: Option<&str>,
) -> anyhow::Result<()> {
    use std::os::windows::io::AsHandle as _;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_LIST_DIRECTORY, FILE_READ_ATTRIBUTES, SYNCHRONIZE,
    };

    let entries = std::fs::read_dir(directory)
        .with_context(|| format!("listing staged updates in {}", directory.display()))?;
    for entry in entries {
        let entry = entry.with_context(|| {
            format!("reading staged update entry in {}", directory.display())
        })?;
        let name = entry.file_name();
        let Some(stage_name) = name.to_str() else {
            continue;
        };
        if !stage_name.starts_with(".zeron-update-") {
            continue;
        }
        let stage_h = match win_nofollow_rename::open_child_real_dir_nofollow(
            directory_h,
            stage_name,
            FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES | SYNCHRONIZE,
        ) {
            Ok(h) => h,
            Err(err) if super::is_transient_io_error(&err) => {
                return Err(err).with_context(|| {
                    format!("opening sibling staged update directory {stage_name}")
                });
            }
            Err(_) => continue,
        };
        let other_id = win_nofollow_rename::handle_file_id(stage_h.as_handle())
            .with_context(|| format!("identifying sibling staged update {stage_name}"))?;
        if skip_stage_id == Some(other_id) {
            continue;
        }
        let moved_recorded = match win_nofollow_rename::read_child_real_file_string_nofollow(
            stage_h.as_handle(),
            MOVED_VERSION_FILES,
        ) {
            Ok(text) => {
                let v = text.trim().to_owned();
                if valid_version(&v) { Some(v) } else { None }
            }
            Err(win_nofollow_rename::ReadChildFileError::NotFound)
            | Err(win_nofollow_rename::ReadChildFileError::NotRealFile) => None,
            Err(win_nofollow_rename::ReadChildFileError::Io(err)) => {
                return Err(err).with_context(|| {
                    format!("reading {MOVED_VERSION_FILES} in sibling stage {stage_name}")
                });
            }
        };
        let backup_info = match win_nofollow_rename::read_child_real_file_string_nofollow(
            stage_h.as_handle(),
            REPLACED_VERSION_FILES_BACKUP,
        ) {
            Ok(text) => parse_backup_marker(&text),
            Err(win_nofollow_rename::ReadChildFileError::NotFound)
            | Err(win_nofollow_rename::ReadChildFileError::NotRealFile) => None,
            Err(win_nofollow_rename::ReadChildFileError::Io(err)) => {
                return Err(err).with_context(|| {
                    format!(
                        "reading {REPLACED_VERSION_FILES_BACKUP} in sibling stage {stage_name}"
                    )
                });
            }
        };
        if moved_recorded.is_none() && backup_info.is_none() {
            continue;
        }
        let stage_ver = moved_recorded
            .as_deref()
            .or_else(|| backup_info.as_ref().map(|(v, _)| v.as_str()))
            .unwrap_or_default()
            .to_owned();
        let committed = is_staged_move_committed_in_handles(
            directory_h,
            stage_h.as_handle(),
            &stage_ver,
            keep,
        )
        .with_context(|| {
            format!("checking commit state for sibling stage {stage_name} ({stage_ver})")
        })?;
        let same_version = target_version.is_some_and(|v| v == stage_ver);
        if committed {
            if let Some((_, aside_name)) = backup_info.as_ref() {
                let aside = directory.join(BETA).join(aside_name);
                if super::is_real_dir(&aside) {
                    let _ = std::fs::remove_dir_all(&aside);
                }
            }
            let moved_cleared = moved_recorded.is_none()
                || win_nofollow_rename::delete_child_real_file_nofollow(
                    stage_h.as_handle(),
                    MOVED_VERSION_FILES,
                );
            let backup_cleared = backup_info.is_none()
                || win_nofollow_rename::delete_child_real_file_nofollow(
                    stage_h.as_handle(),
                    REPLACED_VERSION_FILES_BACKUP,
                );
            if moved_cleared && backup_cleared {
                clear_stage_aux_markers_in_handle(stage_h.as_handle());
            } else {
                let _ = win_nofollow_rename::write_durable_child_file_in_handle(
                    stage_h.as_handle(),
                    COMMITTED_VERSION_FILES,
                    stage_ver.as_bytes(),
                );
                bail!(
                    "cannot start a new update while committed sibling stage {stage_name} still has locked recovery markers"
                );
            }
        } else if same_version {
            // Uncommitted sibling stage targeting the SAME version: verify it
            // and roll it back completely before starting a new replacement of
            // `stage_ver`.
            match win_nofollow_rename::read_child_real_file_string_nofollow(
                stage_h.as_handle(),
                "version",
            ) {
                Ok(v) if v.trim() == stage_ver => {}
                Ok(_)
                | Err(win_nofollow_rename::ReadChildFileError::NotFound)
                | Err(win_nofollow_rename::ReadChildFileError::NotRealFile) => {
                    bail!(
                        "cannot start replacement for {stage_ver}: sibling stage {stage_name} has pending markers without matching version metadata"
                    );
                }
                Err(win_nofollow_rename::ReadChildFileError::Io(err)) => {
                    return Err(err).with_context(|| {
                        format!("reading version metadata in sibling stage {stage_name}")
                    });
                }
            }
            match win_nofollow_rename::verify_staged_exe_in_handle(stage_h.as_handle()) {
                Ok(_) => {}
                Err(win_nofollow_rename::VerifyStageError::Transient(err)) => {
                    return Err(err).with_context(|| {
                        format!("verifying sibling stage {stage_name} before rollback")
                    });
                }
                Err(win_nofollow_rename::VerifyStageError::Invalid) => {
                    bail!(
                        "cannot start replacement for {stage_ver}: sibling stage {stage_name} has pending markers and failed executable verification"
                    );
                }
            }
            recover_moved_staged_version_files_in_handles(
                directory_h,
                stage_h.as_handle(),
                directory,
                &stage_ver,
            )
            .with_context(|| {
                format!("settling sibling stage {stage_name} for {stage_ver} before starting new install")
            })?;
        }
    }
    Ok(())
}

/// Install a packaged update's `beta\<version>` folder (when `packaged_update`
/// is true) and swap the already-verified, read-locked `exe_file` onto
/// `installed_name` inside the pinned `directory_h` using `exe_sha256` (never
/// reopening `staged`, `sha256`, or the incoming binary by pathname), rolling
/// back a newly moved `beta\<version>` folder back into the staging directory
/// if verification or [`swap_into_place_from_handle`] fails so retrying
/// `apply` on the same stage succeeds.
#[allow(clippy::too_many_arguments)]
fn install_version_files_and_swap_verified(
    staged: &Path,
    directory: &Path,
    directory_h: std::os::windows::io::BorrowedHandle<'_>,
    installed_name: &str,
    version: &str,
    packaged_update: bool,
    exe_file: &mut std::fs::File,
    exe_sha256: &str,
) -> anyhow::Result<()> {
    install_version_files_and_swap_verified_with_hooks(
        staged,
        directory,
        directory_h,
        installed_name,
        version,
        packaged_update,
        exe_file,
        exe_sha256,
        || Ok(()),
    )
}

#[allow(clippy::too_many_arguments)]
fn install_version_files_and_swap_verified_with_hooks<AfterSwap>(
    staged: &Path,
    directory: &Path,
    directory_h: std::os::windows::io::BorrowedHandle<'_>,
    installed_name: &str,
    version: &str,
    packaged_update: bool,
    exe_file: &mut std::fs::File,
    exe_sha256: &str,
    after_swap_before_commit: AfterSwap,
) -> anyhow::Result<()>
where
    AfterSwap: FnOnce() -> anyhow::Result<()>,
{
    let outcome = if packaged_update {
        let incoming_has_manifest = staged
            .with_file_name(PACKAGE)
            .join(BETA)
            .join(version)
            .join(super::PACKAGE_MANIFEST_FILE)
            .exists();
        let outcome = install_version_files(staged, directory, version)?;
        let allow_legacy = !incoming_has_manifest
            && super::is_supported_pre_manifest_windows_release(version, super::app_version());
        if !super::windows_version_files_complete_for_release(
            &version_files(directory, version),
            version,
            allow_legacy,
        ) {
            if outcome == InstalledVersionFiles::MovedFromStage {
                let _ = restore_staged_version_files(staged, directory, version);
            }
            bail!("installed {BETA}\\{version} folder is incomplete");
        }
        outcome
    } else {
        InstalledVersionFiles::NoneIncoming
    };
    let swap_marker = staged.with_file_name(SWAP_TARGET_EXE_FILE);
    let swap_res = swap_into_place_from_handle_with_hooks(
        exe_file,
        exe_sha256,
        directory_h,
        installed_name,
        |incoming_file_id| {
            if outcome == InstalledVersionFiles::MovedFromStage {
                let payload =
                    format_swap_target_record(version, installed_name, incoming_file_id, exe_sha256);
                write_durable_file(&swap_marker, payload.as_bytes()).with_context(|| {
                    format!(
                        "recording pre-swap executable identity marker {}",
                        swap_marker.display()
                    )
                })?;
            }
            Ok(())
        },
        |dst, dir, target_name| {
            win_nofollow_rename::rename_open_handle_into(dst, dir, target_name, false)
        },
    );
    if let Err(err) = swap_res {
        if outcome == InstalledVersionFiles::MovedFromStage {
            let _ = restore_staged_version_files(staged, directory, version);
        }
        return Err(err);
    }
    // The new executable is now installed; never roll `beta\<version>` back to
    // the previous build if the caller/hook aborts or commit-marker creation
    // fails — `SWAP_TARGET_EXE_FILE` proves commit on the next recovery pass.
    after_swap_before_commit()?;
    if outcome == InstalledVersionFiles::MovedFromStage {
        commit_moved_version_files(staged, directory, version)
            .map_err(CommitMovedError::into_anyhow)?;
    }
    Ok(())
}

#[cfg(test)]
fn install_version_files_and_swap(
    staged: &Path,
    directory: &Path,
    installed: &Path,
    version: &str,
    packaged_update: bool,
) -> anyhow::Result<()> {
    use std::os::windows::io::AsHandle as _;
    let installed_name = installed
        .file_name()
        .and_then(|n| n.to_str())
        .context("installation executable has no valid filename")?;
    let (directory_h, stage_h) = win_nofollow_rename::open_stage_handles(staged, directory)
        .with_context(|| format!("opening staged update handles in {}", directory.display()))?;
    let mut verified = verify_staged_exe_in_handle_read_locked_strict(stage_h.as_handle())?;
    install_version_files_and_swap_verified(
        staged,
        directory,
        directory_h.as_handle(),
        installed_name,
        version,
        packaged_update,
        &mut verified.file,
        &verified.sha256,
    )
}

/// A version's folder has all it runs on: its engine, required UI entry
/// scripts (including `intro.luau`), and complete built-in plugins. (An
/// engine alone or half-extracted ZIP can be what a cleanup or interrupted
/// unpack left behind.)
pub fn files_complete(files: &Path) -> bool {
    super::windows_version_files_complete(files)
}

/// Delete `dir` whole or not at all: it's first moved aside, which Windows
/// refuses while anything inside is in use (a running engine), so a folder
/// in use is never left half deleted. Whether it went.
fn remove_whole(dir: &Path) -> bool {
    let (Some(parent), Some(name)) = (dir.parent(), dir.file_name()) else {
        return false;
    };
    let aside = parent.join(format!(".{}.removing-{}", name.to_string_lossy(), std::process::id()));
    if std::fs::rename(dir, &aside).is_err() {
        return false;
    }
    let _ = std::fs::remove_dir_all(&aside);
    true
}

/// An installation the old app's updater moved to the zgx app still names
/// that app's feed, the GitHub release marked latest, which has no beta
/// channel beside it: from its first launch as the zgx app it follows the
/// edge's (stable at its root, beta in `beta/`), as a zgx package names. A
/// feed someone set themselves stays.
fn leave_github_feed(directory: &Path) {
    let config = directory.join(CONFIG);
    let on_github = std::fs::read(&config)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Config>(&bytes).ok())
        .is_some_and(|c| c.releases_url.trim().trim_end_matches('/') == GITHUB_LATEST);
    if !on_github {
        return;
    }
    let new = directory.join(format!(".{CONFIG}.new"));
    let json = serde_json::json!({ "releases_url": EDGE_FEED }).to_string();
    if std::fs::write(&new, json).and_then(|()| std::fs::rename(&new, &config)).is_err() {
        let _ = std::fs::remove_file(&new);
    }
}

/// Remove every version's folder but `keep`'s (and any pending staged-move
/// version in `preserve`), best-effort: an engine that's still running keeps
/// its own executable until it stops.
#[cfg(test)]
fn remove_version_files(directory: &Path, keep: Option<&str>) {
    remove_version_files_preserving(directory, keep, &std::collections::HashSet::new());
}

fn remove_version_files_preserving(
    directory: &Path,
    keep: Option<&str>,
    preserve: &std::collections::HashSet<String>,
) {
    if !super::is_real_dir(directory) {
        return;
    }
    let installed = directory.join(BETA);
    if !super::is_real_dir(&installed) {
        return;
    }
    let Ok(entries) = std::fs::read_dir(&installed) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !super::is_real_dir(&path) {
            continue;
        }
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if name_str.starts_with('.') {
            // Moved aside by a removal that didn't finish: nothing runs from it,
            // EXCEPT a journaled replacement backup preserved for recovery.
            if !preserve.contains(name_str.as_ref()) {
                let _ = std::fs::remove_dir_all(&path);
            }
        } else if keep.is_none_or(|keep| name != keep) && !preserve.contains(name_str.as_ref()) {
            remove_whole(&path);
        }
    }
    let _ = std::fs::remove_dir(&installed);
}

enum PendingMovesOutcome {
    Preserve(std::collections::HashSet<String>),
    /// A stage directory or its `MOVED_VERSION_FILES` marker could not be read
    /// cleanly (e.g. sharing violation), so we cannot safely identify which
    /// version folder is pending recovery: skip destructive cleanup this launch.
    SkipCleanup,
}

/// Recover any interrupted pre-swap staged-package version moves inside
/// `directory` back into their `.zeron-update-*\package\beta\<version>` folder
/// using a single pinned `(directory_h, stage_h)` handle pair per stage.
///
/// - If `keep == Some(recorded)`, the executable swap already committed for the
///   running release: deletes the stale move marker without moving `keep`'s own
///   `beta\<recorded>` resources away.
/// - If a stage or marker hits a transient read failure before its version can
///   be identified, returns [`PendingMovesOutcome::SkipCleanup`].
/// - If checksum verification or move-back fails while `<install>\beta\<recorded>`
///   may still exist (including transient sharing locks or missing destination
///   parent), preserves `recorded` in [`PendingMovesOutcome::Preserve`].
fn recover_or_preserve_pending_staged_moves(
    directory: &Path,
    keep: Option<&str>,
) -> PendingMovesOutcome {
    use std::os::windows::io::AsHandle as _;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_LIST_DIRECTORY, FILE_READ_ATTRIBUTES, SYNCHRONIZE,
    };

    let Ok(directory_h) = win_nofollow_rename::open_real_dir_nofollow(directory) else {
        return PendingMovesOutcome::SkipCleanup;
    };
    let Ok(entries) = std::fs::read_dir(directory) else {
        return PendingMovesOutcome::SkipCleanup;
    };
    let mut preserve = std::collections::HashSet::new();
    for entry in entries {
        let Ok(entry) = entry else {
            return PendingMovesOutcome::SkipCleanup;
        };
        let name = entry.file_name();
        let Some(stage_name) = name.to_str() else {
            continue;
        };
        if !stage_name.starts_with(".zeron-update-") {
            continue;
        }
        let stage_h = match win_nofollow_rename::open_child_real_dir_nofollow(
            directory_h.as_handle(),
            stage_name,
            FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES | SYNCHRONIZE,
        ) {
            Ok(h) => h,
            Err(err) if super::is_transient_io_error(&err) => {
                return PendingMovesOutcome::SkipCleanup;
            }
            Err(_) => continue,
        };
        let backup_info = match win_nofollow_rename::read_child_real_file_string_nofollow(
            stage_h.as_handle(),
            REPLACED_VERSION_FILES_BACKUP,
        ) {
            Ok(text) => parse_backup_marker(&text),
            Err(win_nofollow_rename::ReadChildFileError::NotFound)
            | Err(win_nofollow_rename::ReadChildFileError::NotRealFile) => None,
            Err(win_nofollow_rename::ReadChildFileError::Io(_)) => {
                return PendingMovesOutcome::SkipCleanup;
            }
        };
        let preserve_backup = |info: &Option<(String, String)>, preserve: &mut std::collections::HashSet<String>| {
            if let Some((_, aside_name)) = info {
                preserve.insert(aside_name.clone());
            }
        };
        let moved_recorded = match win_nofollow_rename::read_child_real_file_string_nofollow(
            stage_h.as_handle(),
            MOVED_VERSION_FILES,
        ) {
            Ok(text) => {
                let v = text.trim().to_owned();
                if valid_version(&v) { Some(v) } else { None }
            }
            Err(win_nofollow_rename::ReadChildFileError::NotFound)
            | Err(win_nofollow_rename::ReadChildFileError::NotRealFile) => None,
            Err(win_nofollow_rename::ReadChildFileError::Io(_)) => {
                return PendingMovesOutcome::SkipCleanup;
            }
        };
        let moved_back_recorded = match win_nofollow_rename::read_child_real_file_string_nofollow(
            stage_h.as_handle(),
            MOVED_BACK_VERSION_FILES,
        ) {
            Ok(text) => {
                let v = text.trim().to_owned();
                if valid_version(&v) { Some(v) } else { None }
            }
            Err(win_nofollow_rename::ReadChildFileError::NotFound)
            | Err(win_nofollow_rename::ReadChildFileError::NotRealFile) => None,
            Err(win_nofollow_rename::ReadChildFileError::Io(_)) => {
                return PendingMovesOutcome::SkipCleanup;
            }
        };
        let mut moved_cleared = moved_recorded.is_none();
        let mut can_restore_backup = true;
        if let Some(recorded) = moved_recorded {
            let moved_committed = match is_staged_move_committed_in_handles(
                directory_h.as_handle(),
                stage_h.as_handle(),
                &recorded,
                keep,
            ) {
                Ok(committed) => committed,
                Err(_) => return PendingMovesOutcome::SkipCleanup,
            };
            if moved_committed {
                moved_cleared = win_nofollow_rename::delete_child_real_file_nofollow(
                    stage_h.as_handle(),
                    MOVED_VERSION_FILES,
                );
                if !moved_cleared {
                    let _ = win_nofollow_rename::write_durable_child_file_in_handle(
                        stage_h.as_handle(),
                        COMMITTED_VERSION_FILES,
                        recorded.as_bytes(),
                    );
                }
            } else if moved_back_recorded.as_deref() == Some(recorded.as_str()) {
                // Phase 1 already moved `<install>\beta\<recorded>` back to
                // staging; just finish unlinking the move marker without
                // retrying the move.
                match win_nofollow_rename::read_child_real_file_string_nofollow(
                    stage_h.as_handle(),
                    "version",
                ) {
                    Ok(v) if v.trim() == recorded => {
                        moved_cleared = win_nofollow_rename::delete_child_real_file_nofollow(
                            stage_h.as_handle(),
                            MOVED_VERSION_FILES,
                        );
                    }
                    Err(win_nofollow_rename::ReadChildFileError::Io(err))
                        if super::is_transient_io_error(&err) =>
                    {
                        preserve.insert(recorded.clone());
                        preserve_backup(&backup_info, &mut preserve);
                        can_restore_backup = false;
                    }
                    _ => {
                        can_restore_backup = false;
                    }
                }
            } else {
                let mut proceed_move_back = true;
                match win_nofollow_rename::read_child_real_file_string_nofollow(
                    stage_h.as_handle(),
                    "version",
                ) {
                    Ok(v) if v.trim() == recorded => {}
                    Err(win_nofollow_rename::ReadChildFileError::Io(err))
                        if super::is_transient_io_error(&err) =>
                    {
                        preserve.insert(recorded.clone());
                        preserve_backup(&backup_info, &mut preserve);
                        proceed_move_back = false;
                        can_restore_backup = false;
                    }
                    _ => {
                        proceed_move_back = false;
                        can_restore_backup = false;
                    }
                }
                if proceed_move_back {
                    match win_nofollow_rename::verify_staged_exe_in_handle(stage_h.as_handle()) {
                        Ok(_verified) => {}
                        Err(win_nofollow_rename::VerifyStageError::Transient(_)) => {
                            preserve.insert(recorded.clone());
                            preserve_backup(&backup_info, &mut preserve);
                            proceed_move_back = false;
                            can_restore_backup = false;
                        }
                        Err(win_nofollow_rename::VerifyStageError::Invalid) => {
                            proceed_move_back = false;
                            can_restore_backup = false;
                        }
                    }
                }
                if proceed_move_back {
                    match win_nofollow_rename::move_version_dir_back_from_handles(
                        directory_h.as_handle(),
                        stage_h.as_handle(),
                        &recorded,
                    ) {
                        Ok(()) | Err(win_nofollow_rename::MoveBackError::SourceMissing) => {
                            moved_cleared = win_nofollow_rename::delete_child_real_file_nofollow(
                                stage_h.as_handle(),
                                MOVED_VERSION_FILES,
                            );
                            if !moved_cleared
                                && win_nofollow_rename::write_durable_child_file_in_handle(
                                    stage_h.as_handle(),
                                    MOVED_BACK_VERSION_FILES,
                                    recorded.as_bytes(),
                                )
                                .is_err()
                            {
                                preserve_backup(&backup_info, &mut preserve);
                                can_restore_backup = false;
                            }
                        }
                        Err(win_nofollow_rename::MoveBackError::DestinationAlreadyExists) => {
                            // Never clear `MOVED_VERSION_FILES` or allow destructive cleanup
                            // of `<install>\beta\<recorded>` or its journaled backup on a
                            // destination collision: preserve both until recovery succeeds.
                            preserve.insert(recorded);
                            preserve_backup(&backup_info, &mut preserve);
                            can_restore_backup = false;
                        }
                        Err(win_nofollow_rename::MoveBackError::Failed(_)) => {
                            preserve.insert(recorded);
                            preserve_backup(&backup_info, &mut preserve);
                            can_restore_backup = false;
                        }
                    }
                }
            }
        }
        let mut backup_cleared = backup_info.is_none();
        if can_restore_backup && let Some((backup_ver, aside_name)) = backup_info {
            let committed_running = match is_staged_move_committed_in_handles(
                directory_h.as_handle(),
                stage_h.as_handle(),
                &backup_ver,
                keep,
            ) {
                Ok(committed) => committed,
                Err(_) => {
                    preserve.insert(aside_name);
                    continue;
                }
            };
            if committed_running {
                backup_cleared = win_nofollow_rename::delete_child_real_file_nofollow(
                    stage_h.as_handle(),
                    REPLACED_VERSION_FILES_BACKUP,
                );
                if !backup_cleared {
                    let _ = win_nofollow_rename::write_durable_child_file_in_handle(
                        stage_h.as_handle(),
                        COMMITTED_VERSION_FILES,
                        backup_ver.as_bytes(),
                    );
                    preserve.insert(aside_name);
                }
            } else {
                let stage_version_matches = match win_nofollow_rename::read_child_real_file_string_nofollow(
                    stage_h.as_handle(),
                    "version",
                ) {
                    Ok(v) => v.trim() == backup_ver,
                    Err(win_nofollow_rename::ReadChildFileError::Io(err))
                        if super::is_transient_io_error(&err) =>
                    {
                        preserve.insert(aside_name);
                        continue;
                    }
                    _ => false,
                };
                if stage_version_matches {
                    match win_nofollow_rename::restore_backup_version_dir_in_handles(
                        directory_h.as_handle(),
                        &aside_name,
                        &backup_ver,
                    ) {
                        Ok(()) | Err(win_nofollow_rename::MoveBackError::SourceMissing) => {
                            backup_cleared = win_nofollow_rename::delete_child_real_file_nofollow(
                                stage_h.as_handle(),
                                REPLACED_VERSION_FILES_BACKUP,
                            );
                        }
                        Err(win_nofollow_rename::MoveBackError::DestinationAlreadyExists)
                        | Err(win_nofollow_rename::MoveBackError::Failed(_)) => {
                            preserve.insert(aside_name);
                        }
                    }
                }
            }
        }
        if moved_cleared && backup_cleared {
            clear_stage_aux_markers_in_handle(stage_h.as_handle());
        }
    }
    PendingMovesOutcome::Preserve(preserve)
}

/// Startup version-folder cleanup (called with the completion lock held): first
/// recovers or preserves any pending staged-update version move so a normal
/// launch after a crashed apply never deletes the only copy of a staged update
/// and never moves the running release's own `beta\<keep>` folder away.
fn cleanup_installation_directory(directory: &Path, keep: Option<&str>) {
    match recover_or_preserve_pending_staged_moves(directory, keep) {
        PendingMovesOutcome::Preserve(preserved) => {
            remove_version_files_preserving(directory, keep, &preserved);
        }
        PendingMovesOutcome::SkipCleanup => {
            tracing::debug!(
                "skipping Windows version-folder cleanup while a staged move marker is unreadable"
            );
        }
    }
}

/// Download next to the installation, verifying its mandatory checksum.
/// Each attempt has its own directory, so failed or concurrent downloads cannot
/// leave a reusable, partially staged executable.
pub async fn stage(
    edge_url: &str,
    manifest: &super::Manifest,
    directory: &Path,
) -> anyhow::Result<PathBuf> {
    ensure!(
        valid_version(&manifest.version),
        "invalid Windows release version"
    );
    // The zgx app (this one, or the one whose engine this is: its version's
    // folder is there) updates from the package, on every channel.
    if manifest.channel == super::Channel::Beta
        || packaged()
        || version_files(directory, super::app_version()).is_dir()
    {
        let base = manifest.channel.base(&super::release_base(edge_url)?);
        return stage_package(&base, manifest, directory).await;
    }
    let file = artifact(&manifest.version);
    let expected = expected_checksum(manifest, &file)?;
    let temporary = tempfile::Builder::new()
        .prefix(".zeron-update-")
        .tempdir_in(directory)?;
    let staged = temporary.path().join("zeron.exe");
    super::download_release_file(edge_url, manifest, &file, &staged).await?;
    std::fs::write(temporary.path().join("sha256"), expected)?;
    std::fs::write(temporary.path().join("version"), &manifest.version)?;
    std::fs::write(
        temporary.path().join(super::WINDOWS_STAGE_KIND_FILE),
        super::WindowsStageKind::SingleExe.as_str(),
    )?;
    verify(&staged)?;
    verify_staged_version(&staged, &manifest.version).await?;
    let _ = temporary.keep();
    Ok(staged)
}

/// What [`complete_install`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Completion {
    /// The version's folder was there already (another process finished it).
    Complete,
    /// The version's folder is in place now, from its own package.
    Installed,
    /// The feed had moved on: the newer release replaced `zeron.exe` and its
    /// folder is in place. Run the installed `zeron.exe` instead of this one.
    Updated(String),
}

/// The installation a packaged app at `exe` must complete before it runs:
/// its directory, when `exe` is an update-managed `zeron.exe` whose own
/// version's folder isn't beside it.
///
/// That's how an updater that only swaps the one file (every Zeron before
/// the zgx app, and the zgx app's own single-file artifact,
/// [`artifact`]) leaves a zgx app: the executable alone. And how an update's
/// trial starts one: staged on its own, run in place of the installation.
pub fn incomplete_install(exe: &Path, version: &str) -> Option<PathBuf> {
    let directory = install_directory_for(exe, Some(version))?;
    (is_managed(&directory.join("zeron.exe"))
        && !files_complete(&version_files(&directory, version)))
    .then_some(directory)
}

/// The installation the executable at `exe` belongs to: its folder, or, for a
/// verified new version on trial (started from `.zeron-update-*` inside the
/// installation it's going to become), [`super::INSTALLED_AT_ENV`].
pub fn install_directory(exe: &Path) -> Option<PathBuf> {
    install_directory_for(exe, None)
}

/// Like [`install_directory`], also requiring the staged trial's `version`
/// sidecar to match `expected_version` when supplied, and always preferring
/// the canonical executable's installation root over a raw alias/symlink path.
pub fn install_directory_for(exe: &Path, expected_version: Option<&str>) -> Option<PathBuf> {
    let canonical = std::fs::canonicalize(exe).ok().map(super::strip_verbatim_prefix);
    super::resolve_windows_install_root(
        exe,
        canonical.as_deref(),
        std::env::var_os(super::INSTALLED_AT_ENV).as_deref(),
        expected_version,
    )
}

fn stage_has_pending_recovery_markers(stage: &Path) -> bool {
    [
        MOVED_VERSION_FILES,
        REPLACED_VERSION_FILES_BACKUP,
        MOVED_BACK_VERSION_FILES,
        SWAP_TARGET_EXE_FILE,
        COMMITTED_VERSION_FILES,
    ]
    .iter()
    .any(|name| match std::fs::symlink_metadata(stage.join(name)) {
        Ok(_) => true,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => false,
        Err(_) => true,
    })
}

/// Install and verify `staged`'s version folder into `<directory>\beta\<version>`,
/// removing `staged`'s parent directory ONLY after commit OR confirmed rollback
/// AND only when no pending recovery or commit proof markers remain (so a
/// blocked rollback or locked marker retains the stage directory and its
/// journals for subsequent recovery).
fn install_and_verify_staged_version_files_and_cleanup(
    staged: &Path,
    directory: &Path,
    version: &str,
) -> anyhow::Result<()> {
    install_and_verify_staged_version_files_and_cleanup_with_hooks(
        staged,
        directory,
        version,
        || {},
        |f| f.sync_all(),
    )
}

#[cfg(test)]
fn install_and_verify_staged_version_files_and_cleanup_with_hook<F>(
    staged: &Path,
    directory: &Path,
    version: &str,
    after_install: F,
) -> anyhow::Result<()>
where
    F: FnOnce(),
{
    install_and_verify_staged_version_files_and_cleanup_with_hooks(
        staged,
        directory,
        version,
        after_install,
        |f| f.sync_all(),
    )
}

fn install_and_verify_staged_version_files_and_cleanup_with_hooks<F, PostSync>(
    staged: &Path,
    directory: &Path,
    version: &str,
    after_install: F,
    post_commit_sync: PostSync,
) -> anyhow::Result<()>
where
    F: FnOnce(),
    PostSync: FnOnce(&std::fs::File) -> std::io::Result<()>,
{
    let mut rollback_confirmed = true;
    let result = install_version_files(staged, directory, version).and_then(|outcome| {
        after_install();
        if !files_complete(&version_files(directory, version)) {
            if outcome == InstalledVersionFiles::MovedFromStage {
                rollback_confirmed = restore_staged_version_files(staged, directory, version);
            }
            bail!("installed {BETA}\\{version} folder is still incomplete");
        }
        if outcome == InstalledVersionFiles::MovedFromStage {
            match commit_moved_version_files_with_post_sync(
                staged,
                directory,
                version,
                post_commit_sync,
            ) {
                Ok(()) => {}
                Err(CommitMovedError::Unpublished(err)) => {
                    rollback_confirmed = restore_staged_version_files(staged, directory, version);
                    return Err(err);
                }
                Err(CommitMovedError::PublishedFlushFailed(err)) => {
                    // `COMMITTED_VERSION_FILES` is already visible on disk:
                    // keep the verified resources and markers intact so
                    // recovery and this caller agree on the committed decision.
                    rollback_confirmed = false;
                    return Err(err);
                }
            }
        }
        Ok(())
    });
    if let Some(stage) = staged.parent()
        && !stage_has_pending_recovery_markers(stage)
        && (result.is_ok() || rollback_confirmed)
    {
        let _ = std::fs::remove_dir_all(stage);
    }
    result
}

/// Bring in this version's folder from the release feed (the one
/// `zeron-update.json` names), as an update would: the package, its
/// checksum from the feed's manifest, unpacked beside the installation.
/// When the feed has a newer release by now, that one is installed instead,
/// `zeron.exe` with it. Nothing already installed is removed or replaced
/// unless the whole new version is in place, so a failure leaves things as
/// they were and the next start tries again.
pub async fn complete_install(
    edge_url: &str,
    directory: &Path,
    version: &str,
) -> anyhow::Result<Completion> {
    ensure!(valid_version(version), "invalid Windows release version");
    let _lock = lock_completion(directory).await?;
    if files_complete(&version_files(directory, version)) {
        return Ok(Completion::Complete);
    }
    tracing::info!(version, "completing the install: this version's files aren't here");
    // A trial started from where an update staged it has its package beside
    // it, verified when it was staged: no second download.
    if let Ok(exe) = std::env::current_exe()
        && files_complete(&version_files(&exe.with_file_name(PACKAGE), version))
    {
        let outcome = install_version_files(&exe, directory, version)?;
        if !files_complete(&version_files(directory, version)) {
            if outcome == InstalledVersionFiles::MovedFromStage {
                let _ = restore_staged_version_files(&exe, directory, version);
            }
            bail!("installed {BETA}\\{version} folder is still incomplete");
        }
        if outcome == InstalledVersionFiles::MovedFromStage {
            match commit_moved_version_files(&exe, directory, version) {
                Ok(()) => {}
                Err(CommitMovedError::Unpublished(err)) => {
                    let _ = restore_staged_version_files(&exe, directory, version);
                    return Err(err);
                }
                Err(CommitMovedError::PublishedFlushFailed(err)) => {
                    return Err(err);
                }
            }
        }
        return Ok(Completion::Installed);
    }
    // This version's own package first, wherever the feed keeps one release's
    // files: what `latest` says can be older (a release withdrawn) or newer.
    match pinned_release(edge_url, version).await {
        Some((base, manifest)) => match stage_package(&base, &manifest, directory).await {
            Ok(staged) => {
                install_and_verify_staged_version_files_and_cleanup(&staged, directory, version)?;
                return Ok(Completion::Installed);
            }
            Err(err) => tracing::warn!(error = %format!("{err:#}"), "this version's own package didn't install; trying the latest"),
        },
        None => tracing::info!(version, "the feed keeps no package of this version apart; trying the latest"),
    }
    let manifest = super::fetch_latest_on(edge_url, super::Channel::of_version(version))
        .await
        .with_context(|| {
            format!("reading the release feed (neither this version's own manifest nor the latest one could be read)")
        })?;
    let latest = manifest.version.trim().to_owned();
    if latest != version && !super::version_newer(&latest, version) {
        bail!("the release feed offers Zeron {latest}, which is older than this Zeron {version}");
    }
    let base = manifest.channel.base(&super::release_base(edge_url)?);
    let staged = stage_package(&base, &manifest, directory).await?;
    // A trial (or anything not run as the installed `zeron.exe`) can't
    // replace the installation; it installs only its own version's files.
    let installed = directory.join("zeron.exe");
    let is_installed = std::env::current_exe()
        .and_then(|exe| Ok(exe.canonicalize()? == installed.canonicalize()?))
        .unwrap_or(false);
    if latest != version && !is_installed {
        if let Some(stage) = staged.parent() {
            let _ = std::fs::remove_dir_all(stage);
        }
        bail!("the release feed has moved on to Zeron {latest}; this Zeron {version} can't be completed from it");
    }
    if latest == version {
        install_and_verify_staged_version_files_and_cleanup(&staged, directory, version)?;
        return Ok(Completion::Installed);
    }
    // (The lock is this call's already.)
    apply_locked(&staged, directory, false)?;
    Ok(Completion::Updated(latest))
}

/// The GitHub release marked latest, the feed the old app's Windows installs name.
const GITHUB_LATEST: &str = "https://github.com/zeronsh/zeron/releases/latest/download";
/// The edge's feed, the zgx app's: stable at its root, the beta channel in `beta/`.
const EDGE_FEED: &str = "https://zeron.sh/releases";

/// Where the feed keeps `version`'s own files, and its manifest: a GitHub
/// release of its own (`releases/download/v<version>`, whose `manifest.json`
/// is that release's), or on the edge, the files of every release side by
/// side with `manifest-<version>.json` (release.yml). `None` when there's
/// none to be had.
async fn pinned_release(edge_url: &str, version: &str) -> Option<(String, super::Manifest)> {
    let channel = super::Channel::of_version(version);
    let feed = super::release_base(edge_url).ok()?;
    let (base, manifest_url) = match feed.strip_suffix("/releases/latest/download") {
        Some(repository) if channel == super::Channel::Stable => {
            let base = format!("{repository}/releases/download/v{version}");
            let url = format!("{base}/manifest.json");
            (base, url)
        }
        _ => {
            let base = channel.base(&feed);
            let url = format!("{base}/manifest-{version}.json");
            (base, url)
        }
    };
    let client = super::http_client().ok()?;
    let response = super::fetch_release_metadata(&client, &manifest_url).await.ok()?;
    if !response.status.is_success() {
        return None;
    }
    let mut manifest: super::Manifest = serde_json::from_slice(&response.body).ok()?;
    if manifest.version.trim() != version {
        return None;
    }
    manifest.channel = channel;
    Some((base, manifest))
}

/// The completion lock if no one holds it, without waiting.
fn try_lock_completion(directory: &Path) -> Option<std::fs::File> {
    use std::os::windows::fs::OpenOptionsExt as _;
    std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .share_mode(0)
        .open(directory.join(COMPLETING))
        .ok()
}

/// [`try_lock_completion`], waiting up to `wait` for a holder (a cleanup is
/// brief; a completion can take a download) to let go.
fn lock_completion_blocking(directory: &Path, wait: std::time::Duration) -> anyhow::Result<std::fs::File> {
    let deadline = std::time::Instant::now() + wait;
    loop {
        if let Some(file) = try_lock_completion(directory) {
            return Ok(file);
        }
        ensure!(
            std::time::Instant::now() < deadline,
            "another start of Zeron is completing this installation; try again in a moment"
        );
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
}

/// Exclusive use of the completion lock, waiting up to ten minutes for
/// another process that holds it (a download on a slow line).
async fn lock_completion(directory: &Path) -> anyhow::Result<std::fs::File> {
    use std::os::windows::fs::OpenOptionsExt as _;
    let path = directory.join(COMPLETING);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(600);
    loop {
        match std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .share_mode(0)
            .open(&path)
        {
            Ok(file) => return Ok(file),
            // ERROR_SHARING_VIOLATION: someone else is completing it.
            Err(err) if err.raw_os_error() == Some(32) && std::time::Instant::now() < deadline => {
                tokio::time::sleep(std::time::Duration::from_millis(500)).await;
            }
            Err(err) => return Err(err).with_context(|| format!("locking {}", path.display())),
        }
    }
}

fn verify(staged: &Path) -> anyhow::Result<()> {
    let expected = std::fs::read_to_string(staged.with_file_name("sha256"))?;
    verify_digest(staged, expected.trim())
}

fn verify_digest(path: &Path, expected: &str) -> anyhow::Result<()> {
    ensure!(
        digest(path)?.eq_ignore_ascii_case(expected),
        "staged update checksum mismatch"
    );
    Ok(())
}

fn digest(path: &Path) -> anyhow::Result<String> {
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 65536];
    loop {
        let count = file.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        hasher.update(&buffer[..count]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

/// Replace the running executable with the staged update.
///
/// A hand-rolled swap replaces `self-replace` here: that crate renames the
/// running executable away and schedules its deletion *before* copying the
/// replacement back, so a failed copy (disk full, antivirus lock) left no
/// launchable installation. This swap copies first, moves the running image
/// aside only when the replacement is verified in place, and restores the
/// previous executable on every failure after that move. The relaunch cleanup
/// and [`Self::recover_from_backup`] cover the leftovers of a hard crash
/// between the two renames.
pub fn apply(staged: &Path, directory: &Path, relaunch: bool) -> anyhow::Result<()> {
    // From the new version's folder going in to the swap, no start's cleanup
    // may take that folder for an old one (nothing runs from it yet).
    let _lock = lock_completion_blocking(directory, std::time::Duration::from_secs(30))?;
    apply_locked(staged, directory, relaunch)
}

fn verify_staged_exe_in_handle_read_locked_strict(
    stage_h: std::os::windows::io::BorrowedHandle<'_>,
) -> anyhow::Result<win_nofollow_rename::VerifiedStagedExe> {
    match win_nofollow_rename::verify_staged_exe_in_handle_read_locked(stage_h) {
        Ok(res) => Ok(res),
        Err(win_nofollow_rename::VerifyStageError::Transient(err)) => {
            Err(err).context("verifying staged update")
        }
        Err(win_nofollow_rename::VerifyStageError::Invalid) => {
            bail!("staged update checksum mismatch")
        }
    }
}

/// Verified stage ready for [`install_version_files_and_swap_verified`],
/// keeping both the pinned installation `directory_h` handle AND the
/// SHA-256-verified `zeron.exe` file handle open with `FILE_SHARE_READ` ONLY
/// so neither the executable nor its parent staging directory can be modified,
/// deleted, or swapped before the handle-based copy and rename complete.
struct VerifiedStageApply {
    version: String,
    stage_kind: super::WindowsStageKind,
    directory_h: OwnedHandle,
    exe_file: std::fs::File,
    exe_sha256: String,
}

/// Open `(directory_h, stage_h)` ONCE up front, open and SHA-256-verify
/// `zeron.exe` strictly through `stage_h` with `FILE_SHARE_READ` ONLY (denying
/// write and delete/rename access to `zeron.exe` and preventing renames of
/// `stage_dir`, `directory`, and their ancestors), verify path identities
/// before `probe`, complete any pending `MOVED_VERSION_FILES` recovery through
/// the EXACT SAME handle pair, validate the stage, and return the live
/// read-locked executable handle + digest for [`swap_into_place_from_handle`].
fn verify_probe_and_recover_stage<F>(
    staged: &Path,
    directory: &Path,
    is_zgx_install: bool,
    probe: F,
) -> anyhow::Result<VerifiedStageApply>
where
    F: FnOnce(&Path) -> anyhow::Result<String>,
{
    use std::os::windows::io::AsHandle as _;
    ensure!(
        staged
            .file_name()
            .is_some_and(|name| name.eq_ignore_ascii_case("zeron.exe")),
        "staged update must be zeron.exe"
    );
    let (directory_h, stage_h) = win_nofollow_rename::open_stage_handles(staged, directory)
        .with_context(|| format!("opening staged update handles in {}", directory.display()))?;
    let directory_id = win_nofollow_rename::handle_file_id(directory_h.as_handle())
        .context("reading installation directory identity")?;
    let stage_id = win_nofollow_rename::handle_file_id(stage_h.as_handle())
        .context("reading staged directory identity")?;
    let verified = verify_staged_exe_in_handle_read_locked_strict(stage_h.as_handle())?;
    let stage_dir = staged
        .parent()
        .context("staged update has no parent directory")?;
    // Because `verified.file` is held open with `FILE_SHARE_READ` ONLY (no
    // write or delete sharing), once these nofollow path identities match our
    // pinned handles and `verified_exe_path` is resolved directly from the
    // handle via `GetFinalPathNameByHandleW`, Windows prevents modifying,
    // deleting, or renaming `verified_exe_path` or any real directory along
    // its path for the entire duration of `probe` and installation.
    ensure!(
        win_nofollow_rename::path_dir_file_id_nofollow(directory).ok() == Some(directory_id)
            && win_nofollow_rename::path_dir_file_id_nofollow(stage_dir).ok() == Some(stage_id)
            && win_nofollow_rename::path_file_id_nofollow(staged).ok() == Some(verified.file_id),
        "staged update path changed before version probe"
    );
    let verified_exe_path = win_nofollow_rename::handle_final_path(verified.file.as_handle())
        .context("resolving verified staged executable path")?;
    ensure!(
        win_nofollow_rename::path_file_id_nofollow(&verified_exe_path).ok()
            == Some(verified.file_id),
        "verified staged executable path did not resolve to pinned handle"
    );
    let exe_version = probe(&verified_exe_path)?;
    ensure!(
        win_nofollow_rename::path_dir_file_id_nofollow(directory).ok() == Some(directory_id)
            && win_nofollow_rename::path_dir_file_id_nofollow(stage_dir).ok() == Some(stage_id)
            && win_nofollow_rename::child_file_id_nofollow(stage_h.as_handle(), "zeron.exe").ok()
                == Some(verified.file_id),
        "staged update changed during version probe"
    );
    recover_moved_staged_version_files_in_handles(
        directory_h.as_handle(),
        stage_h.as_handle(),
        directory,
        &exe_version,
    )?;
    let (version, stage_kind) = super::validate_windows_apply_stage(
        staged,
        is_zgx_install,
        super::app_version(),
        Some(&exe_version),
    )?;
    ensure!(
        win_nofollow_rename::path_dir_file_id_nofollow(directory).ok() == Some(directory_id)
            && win_nofollow_rename::path_dir_file_id_nofollow(stage_dir).ok() == Some(stage_id)
            && win_nofollow_rename::child_file_id_nofollow(stage_h.as_handle(), "zeron.exe").ok()
                == Some(verified.file_id),
        "staged update changed during validation"
    );
    drop(stage_h);
    Ok(VerifiedStageApply {
        version,
        stage_kind,
        directory_h,
        exe_file: verified.file,
        exe_sha256: verified.sha256,
    })
}

/// [`apply`], the completion lock held already.
fn apply_locked(staged: &Path, directory: &Path, relaunch: bool) -> anyhow::Result<()> {
    use std::os::windows::io::AsHandle as _;
    let installed = directory.join("zeron.exe");
    ensure!(
        std::env::current_exe()?.canonicalize()? == installed.canonicalize()?,
        "update must run from its installation"
    );
    let is_zgx_install = packaged() || version_files(directory, super::app_version()).is_dir();
    let mut verified = verify_probe_and_recover_stage(
        staged,
        directory,
        is_zgx_install,
        probe_staged_version_blocking,
    )?;
    recover_from_backup(&installed)?;
    let packaged_update = verified.stage_kind == super::WindowsStageKind::Packaged;
    let version = verified.version.clone();
    // Settle any outstanding sibling stage BEFORE replacing `zeron.exe` (even
    // for non-packaged single-exe swaps that skip `install_version_files`) so
    // an older committed stage's `SWAP_TARGET_EXE_FILE` is settled while the
    // current `zeron.exe` still matches it.
    settle_other_pending_stages_before_install(
        directory,
        staged.parent(),
        packaged_update.then_some(version.as_str()),
        Some(super::app_version()),
    )?;
    install_version_files_and_swap_verified(
        staged,
        directory,
        verified.directory_h.as_handle(),
        "zeron.exe",
        &version,
        packaged_update,
        &mut verified.exe_file,
        &verified.exe_sha256,
    )?;
    // Release the read-locked staged executable handle only after the verified
    // copy has been swapped into `installed`, before cleaning up the stage dir.
    drop(verified);
    // The old app (a single executable) reads no folder; the zgx app only
    // its own version's. Use pending-move-aware cleanup so another stage's
    // blocked rollback is still recovered or preserved.
    cleanup_installation_directory(directory, packaged_update.then_some(version.as_str()));
    refresh_installer_version(directory, &version);
    let _ = std::fs::write(directory.join(VERSION_FILE), &version);
    if relaunch {
        std::process::Command::new(&installed)
            .args(["--wait-for-exit", &std::process::id().to_string()])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .context("relaunching updated application")?;
    }
    cleanup_applied_stage_files(staged);
    Ok(())
}

/// Remove staged update files after a committed `apply_locked`, keeping commit
/// and origin proof markers intact if either pending marker
/// ([`MOVED_VERSION_FILES`] or [`REPLACED_VERSION_FILES_BACKUP`]) cannot yet
/// be unlinked.
fn cleanup_applied_stage_files(staged: &Path) {
    let _ = std::fs::remove_file(staged);
    let _ = std::fs::remove_file(staged.with_file_name("sha256"));
    let _ = std::fs::remove_file(staged.with_file_name("version"));
    let _ = std::fs::remove_file(staged.with_file_name(super::WINDOWS_STAGE_KIND_FILE));
    let moved_cleared = remove_file_confirmed(&staged.with_file_name(MOVED_VERSION_FILES));
    let backup_cleared =
        remove_file_confirmed(&staged.with_file_name(REPLACED_VERSION_FILES_BACKUP));
    if moved_cleared && backup_cleared {
        let _ = std::fs::remove_file(staged.with_file_name(MOVED_BACK_VERSION_FILES));
        let _ = std::fs::remove_file(staged.with_file_name(MOVED_VERSION_FILES_ORIGIN));
        let _ = std::fs::remove_file(staged.with_file_name(SWAP_TARGET_EXE_FILE));
        let _ = std::fs::remove_file(staged.with_file_name(COMMITTED_VERSION_FILES));
    }
    let _ = std::fs::remove_dir_all(staged.with_file_name(PACKAGE));
    if moved_cleared
        && backup_cleared
        && let Some(parent) = staged.parent()
    {
        let _ = std::fs::remove_dir(parent);
    }
}

/// Make a new version that's proved itself the installed one, from the exe it's
/// running as. A running image can be renamed, so it simply moves into place; the
/// old one moves aside first and goes on running until it exits.
pub(super) fn commit_trial(incoming: &Path, directory: &Path, version: &str) -> anyhow::Result<()> {
    // Cache `InstallKind::WindowsPortable` while `.zeron-update-*\version`
    // still exists on disk (before `tidy` removes the staging folder).
    let _ = super::detect_install();
    let installed = directory.join("zeron.exe");
    recover_from_backup(&installed)?;
    settle_other_pending_stages_before_install(
        directory,
        incoming.parent(),
        Some(version),
        Some(super::app_version()),
    )?;
    let backup = directory.join(BACKUP);
    std::fs::rename(&installed, &backup).context("moving the old executable aside")?;
    if let Err(err) = std::fs::rename(incoming, &installed) {
        std::fs::rename(&backup, &installed)
            .context("restoring the previous executable after a failed update")?;
        return Err(err).context("installing the updated executable");
    }
    refresh_installer_version(directory, version);
    std::fs::write(directory.join(VERSION_FILE), version).context("recording the installed version")?;
    Ok(())
}

/// Settle leftovers from a previous swap: restore the backup when the
/// installation itself is missing (a crash between the two renames), or drop
/// the backup when the installation is already in place.
fn recover_from_backup(installed: &Path) -> anyhow::Result<()> {
    let Some(directory) = installed.parent() else {
        return Ok(());
    };
    let backup = directory.join(BACKUP);
    if !backup.exists() {
        return Ok(());
    }
    if installed.exists() {
        let _ = std::fs::remove_file(&backup);
        return Ok(());
    }
    std::fs::rename(&backup, installed)
        .context("restoring the installation from its pre-update backup")
}

/// Copy bytes directly from the already-verified, read-locked `exe_file`
/// handle into a brand-new, exclusively-locked (`share = 0`) temporary file
/// strictly inside `directory_h`, sync and re-hash that exact open handle
/// against `expected` SHA-256, move `installed_name` aside to `BACKUP` inside
/// `directory_h`, and atomically rename the STILL-EXCLUSIVELY-LOCKED handle
/// onto `installed_name` via `NtSetInformationFile(FileRenameInformation)` —
/// never closing the destination handle or reopening any pathname between
/// verification and placement.
#[cfg(test)]
fn swap_into_place_from_handle(
    exe_file: &mut std::fs::File,
    expected: &str,
    directory_h: std::os::windows::io::BorrowedHandle<'_>,
    installed_name: &str,
) -> anyhow::Result<()> {
    swap_into_place_from_handle_with_rename(
        exe_file,
        expected,
        directory_h,
        installed_name,
        |dst, dir, target_name| {
            win_nofollow_rename::rename_open_handle_into(dst, dir, target_name, false)
        },
    )
}

#[cfg(test)]
fn swap_into_place_from_handle_with_rename<F>(
    exe_file: &mut std::fs::File,
    expected: &str,
    directory_h: std::os::windows::io::BorrowedHandle<'_>,
    installed_name: &str,
    rename_dst: F,
) -> anyhow::Result<()>
where
    F: FnOnce(
        std::os::windows::io::BorrowedHandle<'_>,
        std::os::windows::io::BorrowedHandle<'_>,
        &str,
    ) -> std::io::Result<()>,
{
    swap_into_place_from_handle_with_hooks(
        exe_file,
        expected,
        directory_h,
        installed_name,
        |_| Ok(()),
        rename_dst,
    )
}

fn swap_into_place_from_handle_with_hooks<BeforeSwap, F>(
    exe_file: &mut std::fs::File,
    expected: &str,
    directory_h: std::os::windows::io::BorrowedHandle<'_>,
    installed_name: &str,
    before_swap: BeforeSwap,
    rename_dst: F,
) -> anyhow::Result<()>
where
    BeforeSwap: FnOnce(win_nofollow_rename::WinFileId) -> anyhow::Result<()>,
    F: FnOnce(
        std::os::windows::io::BorrowedHandle<'_>,
        std::os::windows::io::BorrowedHandle<'_>,
        &str,
    ) -> std::io::Result<()>,
{
    use std::io::{Seek as _, Write as _};
    use std::os::windows::io::AsHandle as _;
    static NEXT_INCOMING: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

    // Allocate a brand-new, exclusively-locked (`share = 0`, `FILE_CREATE`)
    // destination file strictly inside `directory_h`: no other handle on the
    // machine can read, write, delete, or rename it until after placement.
    let mut dst = None;
    let mut last_err = None;
    for _ in 0..16 {
        let seq = NEXT_INCOMING.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let name = format!("{INCOMING_PREFIX}{}-{seq}.exe", std::process::id());
        match win_nofollow_rename::create_exclusive_temp_file_for_rename(directory_h, &name) {
            Ok(file) => {
                dst = Some(file);
                break;
            }
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
                last_err = Some(err);
                continue;
            }
            Err(err) => {
                return Err(err)
                    .context("copying the staged update into the installation directory");
            }
        }
    }
    let mut dst = match dst {
        Some(file) => file,
        None => {
            return Err(last_err.unwrap_or_else(|| {
                std::io::Error::new(
                    std::io::ErrorKind::AlreadyExists,
                    "could not allocate unique incoming executable name",
                )
            }))
            .context("copying the staged update into the installation directory");
        }
    };

    // Copy directly from the verified source handle and re-verify SHA-256
    // directly through the STILL-EXCLUSIVELY-LOCKED `dst` handle before
    // touching the installation: any error or corrupt copy leaves the launch
    // path alone and immediately deletes `dst` by open handle.
    let copy_and_verify = (|| -> std::io::Result<win_nofollow_rename::WinFileId> {
        exe_file.seek(std::io::SeekFrom::Start(0))?;
        let mut buf = [0u8; 65536];
        loop {
            let n = exe_file.read(&mut buf)?;
            if n == 0 {
                break;
            }
            dst.write_all(&buf[..n])?;
        }
        dst.sync_all()?;
        dst.seek(std::io::SeekFrom::Start(0))?;
        let mut hasher = Sha256::new();
        loop {
            let n = dst.read(&mut buf)?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
        }
        let actual = format!("{:x}", hasher.finalize());
        if !actual.eq_ignore_ascii_case(expected) {
            return Err(std::io::Error::other("staged update checksum mismatch"));
        }
        win_nofollow_rename::handle_file_id(dst.as_handle())
    })();
    let incoming_file_id = match copy_and_verify {
        Ok(id) => id,
        Err(err) => {
            win_nofollow_rename::delete_open_file_handle(dst);
            return Err(err).context("copying the staged update into the installation directory");
        }
    };

    // Record durable pre-swap transaction state (identifying `dst` by its
    // permanent intra-volume NTFS file ID + verified SHA-256) strictly BEFORE
    // renaming the running executable aside.
    if let Err(err) = before_swap(incoming_file_id) {
        win_nofollow_rename::delete_open_file_handle(dst);
        return Err(err);
    }

    // The running image can be renamed but not deleted; move it aside inside
    // `directory_h` only now that the exclusively-locked replacement is
    // verified in place.
    if let Err(err) =
        win_nofollow_rename::rename_child_file_in_dir(directory_h, installed_name, BACKUP, true)
    {
        win_nofollow_rename::delete_open_file_handle(dst);
        return Err(err).context("moving the running executable aside for replacement");
    }
    if let Err(err) = rename_dst(dst.as_handle(), directory_h, installed_name) {
        // The installation must not be left missing: restore the backup or
        // fail loudly about both errors, and always delete `dst` by open
        // handle so no orphaned incoming executable stays behind.
        let restore_res = win_nofollow_rename::rename_child_file_in_dir(
            directory_h,
            BACKUP,
            installed_name,
            true,
        );
        win_nofollow_rename::delete_open_file_handle(dst);
        restore_res.context("restoring the previous executable after a failed update")?;
        return Err(err).context("installing the updated executable");
    }
    let _ = dst.sync_all();
    drop(dst);
    Ok(())
}

#[cfg(test)]
fn swap_into_place(staged: &Path, installed: &Path) -> anyhow::Result<()> {
    use std::os::windows::io::AsHandle as _;
    let directory = installed
        .parent()
        .context("installation has no parent directory")?;
    let installed_name = installed
        .file_name()
        .and_then(|n| n.to_str())
        .context("installation executable has no valid filename")?;
    let directory_h = win_nofollow_rename::open_real_dir_nofollow(directory)
        .context("opening installation directory")?;
    let expected = std::fs::read_to_string(staged.with_file_name("sha256"))
        .context("reading the staged checksum")?;
    let mut exe_file = std::fs::File::open(staged)
        .context("copying the staged update into the installation directory")?;
    swap_into_place_from_handle(&mut exe_file, expected.trim(), directory_h.as_handle(), installed_name)
}

/// The version the last update installed in `directory`, if one recorded it.
pub(super) fn installed_version(directory: &Path) -> Option<String> {
    std::fs::read_to_string(directory.join(VERSION_FILE))
        .ok()
        .map(|version| version.trim().to_owned())
        .filter(|version| !version.is_empty())
}

/// Called by the newly installed desktop before it opens the engine profile.
/// The old image, renamed aside by the update, can only be deleted after its
/// process exits — this is that moment.
pub fn wait_for_exit(pid: u32) -> anyhow::Result<()> {
    ensure!(pid != std::process::id(), "cannot wait for own process");
    let result = wait_for_exit_impl(pid);
    let _ = remove_own_backup();
    result
}

fn wait_for_exit_impl(pid: u32) -> anyhow::Result<()> {
    let raw = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
    if raw.is_null() {
        let error = std::io::Error::last_os_error();
        if error.raw_os_error() == Some(ERROR_INVALID_PARAMETER as i32) {
            return Ok(()); // The previous instance already exited.
        }
        return Err(error).context("opening previous instance");
    }
    let process = unsafe { OwnedHandle::from_raw_handle(raw) };
    if unsafe { WaitForSingleObject(process.as_raw_handle(), 60000) } != WAIT_OBJECT_0 {
        bail!("previous instance did not exit within 60 seconds");
    }
    Ok(())
}

/// Startup cleanup for a normal launch: the image an earlier update renamed
/// aside can be deleted once no process runs it. Best-effort — a previous
/// instance still exiting keeps it until the next launch.
pub fn cleanup_previous_image() {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    if is_managed(&exe) {
        let _ = remove_own_backup();
        // Not while another start completes this installation: a folder it
        // just put in place may not be running anything yet.
        let Some(_lock) = exe.parent().and_then(try_lock_completion) else {
            return;
        };
        if let Some(directory) = exe.parent() {
            let own = super::app_version();
            let beta = super::Channel::of_version(own) == super::Channel::Beta;
            cleanup_installation_directory(directory, (beta || packaged()).then_some(own));
            if packaged() {
                leave_github_feed(directory);
            }
        }
    }
}

/// Keep the installer's uninstall entry truthful after an in-app update of
/// the installation in `directory`. Only the installer's own installation
/// may: the entry is per user, not per folder, so a portable copy (or a
/// test copy) updating elsewhere on the same PC must leave the installed
/// one's version alone. A portable-only PC has no entry, and the open fails.
fn refresh_installer_version(directory: &Path, version: &str) {
    refresh_installer_version_at(UNINSTALL_KEY, directory, version);
}

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(std::iter::once(0)).collect()
}

/// [`refresh_installer_version`] under `subkey` of HKEY_CURRENT_USER.
fn refresh_installer_version_at(subkey: &str, directory: &Path, version: &str) {
    use windows_sys::Win32::Foundation::ERROR_SUCCESS;
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_SZ, RegCloseKey,
        RegOpenKeyExW, RegSetValueExW,
    };
    let path = wide(subkey);
    let mut key: HKEY = std::ptr::null_mut();
    // SAFETY: a NUL-terminated path and an out pointer to a key closed below.
    let opened = unsafe {
        RegOpenKeyExW(HKEY_CURRENT_USER, path.as_ptr(), 0, KEY_QUERY_VALUE | KEY_SET_VALUE, &mut key)
    };
    if opened != ERROR_SUCCESS {
        return;
    }
    let location = read_string(key, "InstallLocation");
    if !installer_owns(location.as_deref(), directory) {
        tracing::info!(
            directory = %directory.display(),
            installer = location.as_deref().unwrap_or(""),
            "not the installer's installation; its DisplayVersion is left as it is"
        );
        // SAFETY: the key opened above.
        unsafe { RegCloseKey(key) };
        return;
    }
    let name = wide("DisplayVersion");
    let data = wide(version);
    // SAFETY: `data` is a NUL-terminated UTF-16 string of the length given.
    let status = unsafe {
        RegSetValueExW(
            key,
            name.as_ptr(),
            0,
            REG_SZ,
            data.as_ptr().cast(),
            (data.len() * std::mem::size_of::<u16>()) as u32,
        )
    };
    // SAFETY: the key opened above.
    unsafe { RegCloseKey(key) };
    if status != ERROR_SUCCESS {
        tracing::warn!(status, "could not update the installer's DisplayVersion");
    }
}

/// A string value of `key`, if it has one.
fn read_string(key: windows_sys::Win32::System::Registry::HKEY, name: &str) -> Option<String> {
    use windows_sys::Win32::Foundation::ERROR_SUCCESS;
    use windows_sys::Win32::System::Registry::{RRF_RT_REG_SZ, RegGetValueW};
    let name = wide(name);
    let mut bytes: u32 = 0;
    // SAFETY: asks the value's size only (no buffer).
    let sized = unsafe {
        RegGetValueW(key, std::ptr::null(), name.as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), std::ptr::null_mut(), &mut bytes)
    };
    if sized != ERROR_SUCCESS || bytes == 0 {
        return None;
    }
    let mut buffer = vec![0u16; (bytes as usize).div_ceil(2)];
    // SAFETY: `buffer` holds `bytes` bytes.
    let read = unsafe {
        RegGetValueW(key, std::ptr::null(), name.as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), buffer.as_mut_ptr().cast(), &mut bytes)
    };
    if read != ERROR_SUCCESS {
        return None;
    }
    let end = buffer.iter().position(|&unit| unit == 0).unwrap_or(buffer.len());
    Some(String::from_utf16_lossy(&buffer[..end]))
}

/// Whether the installer's recorded `InstallLocation` is `directory`: the
/// same folder however it's spelt (case, a trailing separator, `/` or `\`,
/// or a path that resolves to it). No location: not the installer's.
fn installer_owns(location: Option<&str>, directory: &Path) -> bool {
    let Some(location) = location.map(str::trim).filter(|l| !l.is_empty()) else {
        return false;
    };
    let spelt = |path: &Path| {
        let path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        let text = path.to_string_lossy().replace('/', "\\");
        let text = text.strip_prefix(r"\\?\").unwrap_or(&text).to_owned();
        text.trim_end_matches('\\').to_lowercase()
    };
    spelt(Path::new(location)) == spelt(directory)
}

fn remove_own_backup() -> std::io::Result<()> {
    let exe = std::env::current_exe()?;
    let Some(directory) = exe.parent() else {
        return Ok(());
    };
    std::fs::remove_file(directory.join(BACKUP))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An open handle sharing read/write but NOT delete: `std::fs::copy` can
    /// still write through it, while the final rename (which needs delete
    /// access) fails with a sharing violation — a deterministic stand-in for
    /// antivirus or file-sharing errors after the old image has moved.
    struct NoDeleteHandle(*mut core::ffi::c_void);
    impl NoDeleteHandle {
        fn open(path: &Path) -> Self {
            use std::os::windows::ffi::OsStrExt;
            use windows_sys::Win32::Foundation::GENERIC_READ;
            use windows_sys::Win32::Storage::FileSystem::{
                CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
            };
            let mut wide: Vec<u16> = path.as_os_str().encode_wide().collect();
            wide.push(0);
            let raw = unsafe {
                CreateFileW(
                    wide.as_ptr(),
                    GENERIC_READ,
                    FILE_SHARE_READ | FILE_SHARE_WRITE,
                    std::ptr::null(),
                    OPEN_EXISTING,
                    0,
                    std::ptr::null_mut(),
                )
            };
            assert!(
                raw != -1isize as _,
                "CreateFileW failed: {}",
                std::io::Error::last_os_error()
            );
            Self(raw)
        }
    }
    impl Drop for NoDeleteHandle {
        fn drop(&mut self) {
            use windows_sys::Win32::Foundation::CloseHandle;
            unsafe { CloseHandle(self.0) };
        }
    }

    /// A staged update layout: `<dir>/zeron.exe` plus its `sha256` sidecar.
    fn staged_with(dir: &Path, bytes: &[u8]) -> PathBuf {
        let staged = dir.join("zeron.exe");
        std::fs::write(&staged, bytes).unwrap();
        std::fs::write(dir.join("sha256"), format!("{:x}", Sha256::digest(bytes))).unwrap();
        staged
    }

    #[test]
    fn only_the_installers_own_folder_is_its_installation() {
        let install = tempfile::tempdir().unwrap();
        let dir = install.path();
        let text = dir.to_string_lossy().into_owned();
        // As Inno Setup records it: a trailing backslash.
        assert!(installer_owns(Some(&format!("{text}\\")), dir));
        assert!(installer_owns(Some(&text.to_uppercase()), dir));
        assert!(installer_owns(Some(&text.replace('\\', "/")), dir));
        assert!(installer_owns(Some(&format!("  {text}  ")), dir));
        let other = tempfile::tempdir().unwrap();
        assert!(!installer_owns(Some(&other.path().to_string_lossy()), dir));
        // A folder inside the installation is not the installation.
        let inner = dir.join("beta");
        std::fs::create_dir(&inner).unwrap();
        assert!(!installer_owns(Some(&text), &inner));
        assert!(!installer_owns(None, dir));
        assert!(!installer_owns(Some(""), dir));
    }

    /// The real registry path against a volatile key of the test's own: a
    /// copy elsewhere leaves the entry's version alone; the installer's own
    /// folder updates it; an entry without a location is never written.
    #[test]
    fn a_copy_elsewhere_leaves_the_installers_version_alone() {
        use windows_sys::Win32::Foundation::ERROR_SUCCESS;
        use windows_sys::Win32::System::Registry::{
            HKEY, HKEY_CURRENT_USER, KEY_ALL_ACCESS, REG_OPTION_VOLATILE, REG_SZ, RegCloseKey,
            RegCreateKeyExW, RegDeleteTreeW, RegDeleteValueW, RegSetValueExW,
        };
        let subkey = format!(r"Software\zeron-test-uninstall-{}", std::process::id());
        let path = wide(&subkey);
        let mut key: HKEY = std::ptr::null_mut();
        // SAFETY: a volatile key of this test's own, deleted below.
        let made = unsafe {
            RegCreateKeyExW(HKEY_CURRENT_USER, path.as_ptr(), 0, std::ptr::null(), REG_OPTION_VOLATILE, KEY_ALL_ACCESS, std::ptr::null(), &mut key, std::ptr::null_mut())
        };
        assert_eq!(made, ERROR_SUCCESS);
        let set = |name: &str, value: &str| {
            let (name, data) = (wide(name), wide(value));
            // SAFETY: NUL-terminated strings of the lengths given.
            let status = unsafe { RegSetValueExW(key, name.as_ptr(), 0, REG_SZ, data.as_ptr().cast(), (data.len() * 2) as u32) };
            assert_eq!(status, ERROR_SUCCESS);
        };
        let installed = tempfile::tempdir().unwrap();
        let elsewhere = tempfile::tempdir().unwrap();
        set("InstallLocation", &format!("{}\\", installed.path().display()));
        set("DisplayVersion", "0.2.139-beta.6");

        refresh_installer_version_at(&subkey, elsewhere.path(), "0.2.140");
        assert_eq!(read_string(key, "DisplayVersion").as_deref(), Some("0.2.139-beta.6"));

        refresh_installer_version_at(&subkey, installed.path(), "0.2.140");
        assert_eq!(read_string(key, "DisplayVersion").as_deref(), Some("0.2.140"));

        let name = wide("InstallLocation");
        // SAFETY: our key; a NUL-terminated name.
        assert_eq!(unsafe { RegDeleteValueW(key, name.as_ptr()) }, ERROR_SUCCESS);
        refresh_installer_version_at(&subkey, installed.path(), "0.2.141");
        assert_eq!(read_string(key, "DisplayVersion").as_deref(), Some("0.2.140"));

        // SAFETY: our key, then the tree under our own name.
        unsafe {
            RegCloseKey(key);
            RegDeleteTreeW(HKEY_CURRENT_USER, path.as_ptr());
        }
    }

    #[test]
    fn portable_install_requires_explicit_configuration() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("zeron.exe");
        assert!(!is_managed(&exe));
        std::fs::write(dir.path().join(CONFIG), "{}").unwrap();
        assert!(is_managed(&exe));
        assert!(is_managed(&dir.path().join("Zeron.EXE")));
        assert!(!is_managed(&dir.path().join("another.exe")));
    }

    #[test]
    fn a_beta_s_version_names_files_and_nothing_else_does() {
        assert!(valid_version("0.2.137"));
        assert!(valid_version("0.2.137-beta.1"));
        for bad in ["", "0.2.", "0.2.137-beta.", "0.2.137-rc.1", r"..\..\evil", "0.2.137-beta.1/x"] {
            assert!(!valid_version(bad), "{bad}");
        }
    }

    #[test]
    fn a_beta_s_files_go_in_by_version_and_old_ones_leave() {
        let install = tempfile::tempdir().unwrap();
        let old = install.path().join(BETA).join("0.2.137-beta.1");
        std::fs::create_dir_all(old.join("ui")).unwrap();
        let stage = tempfile::tempdir().unwrap();
        let staged = stage.path().join("zeron.exe");
        let incoming = stage.path().join(PACKAGE).join(BETA).join("0.2.137-beta.2");
        std::fs::create_dir_all(incoming.join("ui")).unwrap();
        std::fs::write(incoming.join("ui").join("app.luau"), "return {}").unwrap();
        install_version_files(&staged, install.path(), "0.2.137-beta.2").unwrap();
        let new = install.path().join(BETA).join("0.2.137-beta.2");
        assert!(new.join("ui").join("app.luau").is_file());
        assert!(old.is_dir(), "the running version's stays until the next launch");
        remove_version_files(install.path(), Some("0.2.137-beta.2"));
        assert!(!old.exists());
        assert!(new.is_dir());
        // The old app's update brings no package, and there's nothing to move.
        let plain = tempfile::tempdir().unwrap();
        install_version_files(&plain.path().join("zeron.exe"), install.path(), "0.2.138").unwrap();
        remove_version_files(install.path(), None);
        assert!(!install.path().join(BETA).exists());
    }

    fn write_complete_version_files(dir: &Path) {
        std::fs::create_dir_all(dir.join("engine")).unwrap();
        std::fs::create_dir_all(dir.join("ui")).unwrap();
        std::fs::write(dir.join("engine").join("zeron.exe"), "engine").unwrap();
        for file in super::super::REQUIRED_UI_FILES {
            std::fs::write(dir.join("ui").join(file), "return {}").unwrap();
        }
        let mut builtins = serde_json::Map::new();
        let mut builtins_sha256 = serde_json::Map::new();
        for plugin in super::super::REQUIRED_BUILTIN_PLUGINS {
            let plugin_dir = dir.join("plugins-builtin").join(plugin);
            std::fs::create_dir_all(&plugin_dir).unwrap();
            let manifest_path = plugin_dir.join("zeron-plugin.json");
            let init_path = plugin_dir.join("init.luau");
            std::fs::write(&manifest_path, format!(r#"{{"id":"{plugin}","entry":"init.luau"}}"#))
                .unwrap();
            std::fs::write(&init_path, "return {}").unwrap();
            builtins.insert(
                (*plugin).to_owned(),
                serde_json::json!(["init.luau", "zeron-plugin.json"]),
            );
            builtins_sha256.insert(
                (*plugin).to_owned(),
                serde_json::json!({
                    "init.luau": digest(&init_path).unwrap(),
                    "zeron-plugin.json": digest(&manifest_path).unwrap(),
                }),
            );
        }
        std::fs::write(
            dir.join(super::super::PACKAGE_MANIFEST_FILE),
            serde_json::json!({
                "engine_version": "0.2.139",
                "ui": super::super::REQUIRED_UI_FILES,
                "builtins": builtins,
                "builtins_sha256": builtins_sha256,
            })
            .to_string(),
        )
        .unwrap();
    }

    #[test]
    fn a_stable_release_s_files_replace_a_beta_s() {
        let install = tempfile::tempdir().unwrap();
        let beta = version_files(install.path(), "0.2.139-beta.6");
        std::fs::create_dir_all(beta.join("ui")).unwrap();
        let stage = tempfile::tempdir().unwrap();
        let staged = stage.path().join("zeron.exe");
        let incoming = stage.path().join(PACKAGE).join(BETA).join("0.2.139");
        write_complete_version_files(&incoming);
        install_version_files(&staged, install.path(), "0.2.139").unwrap();
        let stable = version_files(install.path(), "0.2.139");
        assert!(files_complete(&stable));
        remove_version_files(install.path(), Some("0.2.139"));
        assert!(!beta.exists());
        assert!(stable.is_dir());
        // Leftovers of a removal that didn't finish go too.
        let leftover = install.path().join(BETA).join(".0.2.138.removing-1");
        std::fs::create_dir_all(&leftover).unwrap();
        remove_version_files(install.path(), Some("0.2.139"));
        assert!(!leftover.exists());
    }

    /// A version folder whose engine runs can't be moved, so it isn't touched:
    /// never left with its engine and without its scripts.
    #[test]
    fn a_version_in_use_is_kept_whole() {
        let install = tempfile::tempdir().unwrap();
        let running = version_files(install.path(), "0.2.140");
        std::fs::create_dir_all(running.join("engine")).unwrap();
        std::fs::create_dir_all(running.join("ui")).unwrap();
        std::fs::write(running.join("ui").join("app.luau"), "return {}").unwrap();
        let engine = running.join("engine").join("zeron.exe");
        std::fs::write(&engine, "").unwrap();
        let lock = NoDeleteHandle::open(&engine);
        remove_version_files(install.path(), Some("0.2.139"));
        assert!(running.join("ui").join("app.luau").is_file(), "its scripts stay");
        drop(lock);
        remove_version_files(install.path(), Some("0.2.139"));
        assert!(!running.exists());
    }

    #[test]
    fn only_the_old_app_s_github_feed_moves_to_the_edge() {
        let install = tempfile::tempdir().unwrap();
        let config = install.path().join(CONFIG);
        std::fs::write(&config, format!(r#"{{"releases_url":"{GITHUB_LATEST}/"}}"#)).unwrap();
        leave_github_feed(install.path());
        assert!(std::fs::read_to_string(&config).unwrap().contains(EDGE_FEED));
        std::fs::write(&config, r#"{"releases_url":"https://example.com/feed"}"#).unwrap();
        leave_github_feed(install.path());
        assert!(std::fs::read_to_string(&config).unwrap().contains("example.com"));
    }

    #[test]
    fn only_a_managed_install_without_its_files_is_incomplete() {
        let install = tempfile::tempdir().unwrap();
        let exe = install.path().join("zeron.exe");
        // Not update-managed: a source build, left alone.
        assert_eq!(incomplete_install(&exe, "0.2.139"), None);
        std::fs::write(install.path().join(CONFIG), "{}").unwrap();
        assert_eq!(incomplete_install(&exe, "0.2.139").as_deref(), Some(install.path()));
        // A folder without its engine, or its engine + app.luau alone (missing
        // intro.luau or built-in plugins), is incomplete.
        let files = version_files(install.path(), "0.2.139");
        std::fs::create_dir_all(files.join("ui")).unwrap();
        assert!(incomplete_install(&exe, "0.2.139").is_some());
        std::fs::create_dir_all(files.join("engine")).unwrap();
        std::fs::write(files.join("engine").join("zeron.exe"), "engine").unwrap();
        assert!(incomplete_install(&exe, "0.2.139").is_some());
        std::fs::write(files.join("ui").join("app.luau"), "return {}").unwrap();
        assert!(incomplete_install(&exe, "0.2.139").is_some(), "missing intro.luau and built-ins");
        for file in super::super::REQUIRED_UI_FILES {
            std::fs::write(files.join("ui").join(file), "return {}").unwrap();
        }
        assert!(incomplete_install(&exe, "0.2.139").is_some(), "missing built-in plugins");
        // Having only `git` (missing `github` and `parallax-scenes`) is still incomplete.
        std::fs::create_dir_all(files.join("plugins-builtin").join("git")).unwrap();
        std::fs::write(
            files.join("plugins-builtin").join("git").join("zeron-plugin.json"),
            r#"{"id":"git","entry":"init.luau"}"#,
        )
        .unwrap();
        std::fs::write(files.join("plugins-builtin").join("git").join("init.luau"), "return {}").unwrap();
        assert!(incomplete_install(&exe, "0.2.139").is_some(), "partial built-in plugin set");
        write_complete_version_files(&files);
        assert_eq!(incomplete_install(&exe, "0.2.139"), None);
        // Another version's files don't count.
        assert!(incomplete_install(&exe, "0.2.140").is_some());
    }

    #[test]
    fn same_version_repair_replaces_partial_install_missing_intro_luau() {
        let install = tempfile::tempdir().unwrap();
        std::fs::write(install.path().join(CONFIG), "{}").unwrap();
        let exe = install.path().join("zeron.exe");
        let damaged = version_files(install.path(), "0.3.23");
        std::fs::create_dir_all(damaged.join("engine")).unwrap();
        std::fs::create_dir_all(damaged.join("ui")).unwrap();
        std::fs::write(damaged.join("engine").join("zeron.exe"), "").unwrap();
        std::fs::write(damaged.join("ui").join("app.luau"), "return {}").unwrap();
        assert!(incomplete_install(&exe, "0.3.23").is_some());

        let stage = tempfile::tempdir().unwrap();
        let staged = stage.path().join("zeron.exe");
        let incoming = stage.path().join(PACKAGE).join(BETA).join("0.3.23");
        write_complete_version_files(&incoming);
        install_version_files(&staged, install.path(), "0.3.23").unwrap();

        assert_eq!(incomplete_install(&exe, "0.3.23"), None);
        assert!(damaged.join("ui").join("intro.luau").is_file());
        assert!(damaged.join("plugins-builtin").join("git").join("init.luau").is_file());

        // An existing target folder with a zero-byte OR mismatched `engine\zeron.exe`
        // (even with a valid `package-manifest.json` and matching UI/built-ins)
        // MUST be replaced by the incoming package rather than returning `KeptExisting`!
        let bad_engine_target = version_files(install.path(), "0.3.25");
        write_complete_version_files(&bad_engine_target);
        std::fs::write(bad_engine_target.join("engine").join("zeron.exe"), b"").unwrap();
        let stage2 = tempfile::tempdir().unwrap();
        let staged2 = stage2.path().join("zeron.exe");
        let incoming2 = stage2.path().join(PACKAGE).join(BETA).join("0.3.25");
        write_complete_version_files(&incoming2);
        std::fs::write(incoming2.join("engine").join("zeron.exe"), b"good-engine-bin").unwrap();
        assert_eq!(
            install_version_files(&staged2, install.path(), "0.3.25").unwrap(),
            InstalledVersionFiles::MovedFromStage,
            "zero-byte installed engine must be replaced rather than KeptExisting"
        );
        assert_eq!(
            std::fs::read(bad_engine_target.join("engine").join("zeron.exe")).unwrap(),
            b"good-engine-bin"
        );

        // Non-empty but corrupted/different installed engine must also be replaced.
        std::fs::write(bad_engine_target.join("engine").join("zeron.exe"), b"corrupt-engine").unwrap();
        let stage3 = tempfile::tempdir().unwrap();
        let staged3 = stage3.path().join("zeron.exe");
        let incoming3 = stage3.path().join(PACKAGE).join(BETA).join("0.3.25");
        write_complete_version_files(&incoming3);
        std::fs::write(incoming3.join("engine").join("zeron.exe"), b"good-engine-bin").unwrap();
        assert_eq!(
            install_version_files(&staged3, install.path(), "0.3.25").unwrap(),
            InstalledVersionFiles::MovedFromStage,
            "mismatched installed engine must be replaced rather than KeptExisting"
        );
        assert_eq!(
            std::fs::read(bad_engine_target.join("engine").join("zeron.exe")).unwrap(),
            b"good-engine-bin"
        );

        // When the installed engine matches byte-for-byte and all resources are
        // complete, `KeptExisting` leaves a potentially running engine untouched.
        let stage4 = tempfile::tempdir().unwrap();
        let staged4 = stage4.path().join("zeron.exe");
        let incoming4 = stage4.path().join(PACKAGE).join(BETA).join("0.3.25");
        write_complete_version_files(&incoming4);
        std::fs::write(incoming4.join("engine").join("zeron.exe"), b"good-engine-bin").unwrap();
        assert_eq!(
            install_version_files(&staged4, install.path(), "0.3.25").unwrap(),
            InstalledVersionFiles::KeptExisting
        );

        // Zero-byte OR modified `ui\app.luau` MUST fail `incomplete_install` /
        // byte-for-byte comparison and be replaced rather than returning `KeptExisting`.
        std::fs::write(bad_engine_target.join("ui").join("app.luau"), "").unwrap();
        assert!(
            incomplete_install(&exe, "0.3.25").is_some(),
            "zero-byte ui/app.luau must be flagged incomplete on startup"
        );
        let stage5 = tempfile::tempdir().unwrap();
        let staged5 = stage5.path().join("zeron.exe");
        let incoming5 = stage5.path().join(PACKAGE).join(BETA).join("0.3.25");
        write_complete_version_files(&incoming5);
        std::fs::write(incoming5.join("engine").join("zeron.exe"), b"good-engine-bin").unwrap();
        assert_eq!(
            install_version_files(&staged5, install.path(), "0.3.25").unwrap(),
            InstalledVersionFiles::MovedFromStage,
            "zero-byte ui/app.luau must be replaced rather than KeptExisting"
        );
        assert_eq!(
            std::fs::read_to_string(bad_engine_target.join("ui").join("app.luau")).unwrap(),
            "return {}"
        );

        // Non-empty but modified UI file (even without `ui_sha256` in manifest)
        // must also be replaced rather than KeptExisting.
        std::fs::write(bad_engine_target.join("ui").join("app.luau"), "return { stale = true }")
            .unwrap();
        let stage6 = tempfile::tempdir().unwrap();
        let staged6 = stage6.path().join("zeron.exe");
        let incoming6 = stage6.path().join(PACKAGE).join(BETA).join("0.3.25");
        write_complete_version_files(&incoming6);
        std::fs::write(incoming6.join("engine").join("zeron.exe"), b"good-engine-bin").unwrap();
        assert_eq!(
            install_version_files(&staged6, install.path(), "0.3.25").unwrap(),
            InstalledVersionFiles::MovedFromStage,
            "modified ui/app.luau must be replaced rather than KeptExisting"
        );
        assert_eq!(
            std::fs::read_to_string(bad_engine_target.join("ui").join("app.luau")).unwrap(),
            "return {}"
        );

        // A transient sharing lock while hashing `incoming` or `target` MUST fail
        // `install_version_files` WITHOUT deleting the healthy existing target!
        use std::os::windows::fs::OpenOptionsExt as _;
        let stage7 = tempfile::tempdir().unwrap();
        let staged7 = stage7.path().join("zeron.exe");
        let incoming7 = stage7.path().join(PACKAGE).join(BETA).join("0.3.25");
        write_complete_version_files(&incoming7);
        std::fs::write(incoming7.join("engine").join("zeron.exe"), b"good-engine-bin").unwrap();
        let lock_incoming = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .share_mode(0)
            .open(incoming7.join("engine").join("zeron.exe"))
            .unwrap();
        assert!(
            install_version_files(&staged7, install.path(), "0.3.25").is_err(),
            "transient sharing violation reading incoming must abort without replacing target"
        );
        assert!(
            files_complete(&bad_engine_target),
            "healthy existing target must stay untouched after transient incoming read error"
        );
        assert!(!stage7.path().join(MOVED_VERSION_FILES).exists());
        drop(lock_incoming);

        let lock_target = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .share_mode(0)
            .open(bad_engine_target.join("engine").join("zeron.exe"))
            .unwrap();
        assert!(
            install_version_files(&staged7, install.path(), "0.3.25").is_err(),
            "transient sharing violation reading target must abort without deleting target"
        );
        drop(lock_target);
        assert!(
            files_complete(&bad_engine_target),
            "healthy existing target must stay intact after transient target read error"
        );

        // When target genuinely needs replacement but renaming `incoming -> target`
        // fails (e.g. a file inside `incoming` is open without delete sharing),
        // `target` is restored from its move-aside backup instead of being deleted!
        std::fs::write(bad_engine_target.join("ui").join("app.luau"), "return { old = true }")
            .unwrap();
        let incoming_no_delete = NoDeleteHandle::open(&incoming7.join("engine").join("zeron.exe"));
        assert!(
            install_version_files(&staged7, install.path(), "0.3.25").is_err(),
            "rename failure of locked incoming must return error"
        );
        drop(incoming_no_delete);
        assert!(
            !stage7.path().join(MOVED_VERSION_FILES).exists(),
            "failed incoming rename must clean up MOVED_VERSION_FILES"
        );
        assert_eq!(
            std::fs::read_to_string(bad_engine_target.join("ui").join("app.luau")).unwrap(),
            "return { old = true }",
            "existing target must be restored from backup when incoming rename fails"
        );
    }

    #[test]
    fn changed_staging_file_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("zeron.exe");
        std::fs::write(&exe, b"original").unwrap();
        std::fs::write(
            dir.path().join("sha256"),
            format!("{:x}", Sha256::digest(b"original")),
        )
        .unwrap();
        verify(&exe).unwrap();
        std::fs::write(&exe, b"changed").unwrap();
        assert!(verify(&exe).is_err());
    }

    #[test]
    fn failed_swap_after_old_image_moved_restores_the_installation() {
        use std::os::windows::io::AsHandle as _;
        let install = tempfile::tempdir().unwrap();
        let installed = install.path().join("zeron.exe");
        std::fs::write(&installed, b"old image").unwrap();
        let stage = tempfile::tempdir().unwrap();
        let staged = staged_with(stage.path(), b"new image");
        let expected = std::fs::read_to_string(stage.path().join("sha256")).unwrap();
        let dir_h = win_nofollow_rename::open_real_dir_nofollow(install.path()).unwrap();
        let mut exe_file = std::fs::File::open(&staged).unwrap();

        // Simulate a failure on the final rename AFTER the old image has moved
        // to `BACKUP` while simultaneously proving the incoming destination
        // handle is exclusively locked (`share = 0`, denying read, write, and
        // rename by any other handle) up through placement.
        let mut saw_exclusive_incoming = false;
        let error = swap_into_place_from_handle_with_rename(
            &mut exe_file,
            expected.trim(),
            dir_h.as_handle(),
            "zeron.exe",
            |dst, _dir, _name| {
                let incoming_path = win_nofollow_rename::handle_final_path(dst).unwrap();
                assert!(
                    std::fs::File::open(&incoming_path).is_err(),
                    "incoming destination must deny concurrent reads while exclusively locked"
                );
                assert!(
                    std::fs::OpenOptions::new()
                        .write(true)
                        .open(&incoming_path)
                        .is_err(),
                    "incoming destination must deny concurrent writes while exclusively locked"
                );
                assert!(
                    std::fs::rename(&incoming_path, install.path().join("hijack.exe")).is_err(),
                    "incoming destination must deny concurrent renames while exclusively locked"
                );
                saw_exclusive_incoming = true;
                Err(std::io::Error::from_raw_os_error(32))
            },
        )
        .unwrap_err();
        assert!(saw_exclusive_incoming);
        assert!(
            error
                .to_string()
                .contains("installing the updated executable"),
            "unexpected error: {error:#}"
        );
        // The launchable installation is the old executable again, no backup
        // is left dangling, and the incoming temp handle was deleted cleanly.
        assert_eq!(std::fs::read(&installed).unwrap(), b"old image");
        assert!(!install.path().join(BACKUP).exists());
        assert!(
            std::fs::read_dir(install.path())
                .unwrap()
                .flatten()
                .all(|e| !e.file_name().to_string_lossy().starts_with(INCOMING_PREFIX)),
            "failed swap must delete its exclusive incoming temp handle"
        );

        // Normal handle-based swap succeeds end to end with zero leftover temp files.
        swap_into_place(&staged, &installed).unwrap();
        assert_eq!(std::fs::read(&installed).unwrap(), b"new image");
        assert!(install.path().join(BACKUP).exists());
        assert!(
            std::fs::read_dir(install.path())
                .unwrap()
                .flatten()
                .all(|e| !e.file_name().to_string_lossy().starts_with(INCOMING_PREFIX)),
            "completed swap must leave no incoming temp files behind"
        );
    }

    #[test]
    fn corrupt_copy_is_rejected_before_the_installation_moves() {
        let install = tempfile::tempdir().unwrap();
        let installed = install.path().join("zeron.exe");
        std::fs::write(&installed, b"old image").unwrap();
        let stage = tempfile::tempdir().unwrap();
        let staged = staged_with(stage.path(), b"new image");
        // Corrupt the staged bytes after the sidecar was written.
        std::fs::write(&staged, b"tampered").unwrap();

        let error = swap_into_place(&staged, &installed).unwrap_err();
        assert!(
            error.to_string().contains("copying the staged update"),
            "unexpected error: {error:#}"
        );
        assert_eq!(std::fs::read(&installed).unwrap(), b"old image");
        assert!(!install.path().join(BACKUP).exists());
    }

    #[test]
    fn backup_recovers_a_missing_installation_and_clears_when_intact() {
        let install = tempfile::tempdir().unwrap();
        let installed = install.path().join("zeron.exe");
        let backup = install.path().join(BACKUP);
        std::fs::write(&backup, b"survivor").unwrap();

        // Installation missing: the backup is promoted back into place.
        recover_from_backup(&installed).unwrap();
        assert_eq!(std::fs::read(&installed).unwrap(), b"survivor");
        assert!(!backup.exists());

        // Installation present: a stale backup is dropped, not applied.
        std::fs::write(&backup, b"stale").unwrap();
        recover_from_backup(&installed).unwrap();
        assert_eq!(std::fs::read(&installed).unwrap(), b"survivor");
        assert!(!backup.exists());
    }

    #[tokio::test]
    async fn missing_checksum_is_rejected_before_download() {
        let dir = tempfile::tempdir().unwrap();
        let manifest = super::super::Manifest {
            version: "1.2.3".into(),
            ..Default::default()
        };
        assert!(
            stage("http://127.0.0.1:1", &manifest, dir.path())
                .await
                .unwrap_err()
                .to_string()
                .contains("checksum")
        );
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[tokio::test]
    async fn corrupt_download_preserves_install_and_removes_staging() {
        use std::io::Write;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(std::time::Duration::from_secs(5)))
                .unwrap();
            let mut request = [0u8; 4096];
            let _ = socket.read(&mut request).unwrap();
            socket
                .write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Length: 7\r\nConnection: close\r\n\r\ncorrupt",
                )
                .unwrap();
        });
        let dir = tempfile::tempdir().unwrap();
        let installed = dir.path().join("zeron.exe");
        std::fs::write(&installed, b"existing installation").unwrap();
        let manifest = super::super::Manifest {
            version: "1.2.3".into(),
            files: [(
                artifact("1.2.3"),
                super::super::FileMeta {
                    sha256: Some(format!("{:x}", Sha256::digest(b"expected"))),
                },
            )]
            .into(),
            ..Default::default()
        };
        let error = stage(&base, &manifest, dir.path()).await.unwrap_err();
        server.join().unwrap();
        assert!(error.to_string().contains("checksum mismatch"));
        assert_eq!(std::fs::read(&installed).unwrap(), b"existing installation");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn install_version_files_moves_only_requested_version_and_leaves_siblings_untouched() {
        let install = tempfile::tempdir().unwrap();
        let stage = install.path().join(".zeron-update-sibling");
        let staged_exe = stage.join("zeron.exe");
        std::fs::create_dir_all(stage.join(PACKAGE).join(BETA).join("0.3.24")).unwrap();
        std::fs::create_dir_all(stage.join(PACKAGE).join(BETA).join("0.3.23")).unwrap();
        std::fs::write(&staged_exe, b"new").unwrap();
        std::fs::write(
            stage.join(PACKAGE).join(BETA).join("0.3.24").join("marker"),
            b"new-24",
        )
        .unwrap();
        std::fs::write(
            stage.join(PACKAGE).join(BETA).join("0.3.23").join("marker"),
            b"stale-sibling",
        )
        .unwrap();

        // Existing installed `0.3.23` directory must NOT be removed or replaced
        // when installing only validated version `0.3.24`.
        let existing_23 = install.path().join(BETA).join("0.3.23");
        std::fs::create_dir_all(&existing_23).unwrap();
        std::fs::write(existing_23.join("marker"), b"keep-existing-23").unwrap();

        install_version_files(&staged_exe, install.path(), "0.3.24").unwrap();
        assert_eq!(
            std::fs::read(install.path().join(BETA).join("0.3.24").join("marker")).unwrap(),
            b"new-24"
        );
        assert_eq!(
            std::fs::read(existing_23.join("marker")).unwrap(),
            b"keep-existing-23",
            "unrelated sibling directory in package/beta/ must not replace installed 0.3.23"
        );
        assert!(
            stage.join(PACKAGE).join(BETA).join("0.3.23").is_dir(),
            "unrelated sibling directory in staging must remain untouched"
        );

        // Non-real-directory `<install>\beta` (regular file or NTFS junction)
        // must be rejected by `install_version_files` and ignored by
        // `remove_version_files` without touching external targets.
        let blocked = tempfile::tempdir().unwrap();
        std::fs::write(blocked.path().join(BETA), b"not-a-dir").unwrap();
        let stage2 = blocked.path().join(".zeron-update-blocked");
        let staged_exe2 = stage2.join("zeron.exe");
        std::fs::create_dir_all(stage2.join(PACKAGE).join(BETA).join("0.3.24")).unwrap();
        std::fs::write(&staged_exe2, b"new").unwrap();
        assert!(install_version_files(&staged_exe2, blocked.path(), "0.3.24").is_err());
        remove_version_files(blocked.path(), None);
        assert_eq!(std::fs::read(blocked.path().join(BETA)).unwrap(), b"not-a-dir");

        // Also test a real NTFS directory junction when `cmd /c mklink /J` is available.
        let junc_install = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let outside_victim = outside.path().join("0.3.23");
        std::fs::create_dir_all(&outside_victim).unwrap();
        std::fs::write(outside_victim.join("keep"), b"untouched").unwrap();
        let junc_beta = junc_install.path().join(BETA);
        if std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&junc_beta)
            .arg(outside.path())
            .creation_flags(CREATE_NO_WINDOW)
            .status()
            .is_ok_and(|s| s.success())
        {
            let stage3 = junc_install.path().join(".zeron-update-junc");
            let staged_exe3 = stage3.join("zeron.exe");
            std::fs::create_dir_all(stage3.join(PACKAGE).join(BETA).join("0.3.24")).unwrap();
            std::fs::write(&staged_exe3, b"new").unwrap();
            assert!(
                install_version_files(&staged_exe3, junc_install.path(), "0.3.24").is_err(),
                "install_version_files must refuse a junction at <install>\\beta"
            );
            remove_version_files(junc_install.path(), Some("0.3.24"));
            assert_eq!(
                std::fs::read(outside_victim.join("keep")).unwrap(),
                b"untouched",
                "remove_version_files must never delete siblings through a <install>\\beta junction"
            );
            assert!(
                !outside.path().join("0.3.24").exists(),
                "install_version_files must never write through a <install>\\beta junction"
            );
            // Even if the junction target holds a complete version folder,
            // `files_complete` must reject `<install>\\beta\\0.3.24`.
            let outside_complete = outside.path().join("0.3.24");
            write_complete_windows_pkg_for_test(&outside_complete, "0.3.24");
            assert!(
                !files_complete(&version_files(junc_install.path(), "0.3.24")),
                "files_complete must reject a complete version tree behind a <install>\\beta junction"
            );
        }
    }

    fn write_complete_windows_pkg_for_test(pkg: &Path, version: &str) {
        std::fs::create_dir_all(pkg.join("engine")).unwrap();
        std::fs::create_dir_all(pkg.join("ui")).unwrap();
        std::fs::write(pkg.join("engine/zeron.exe"), b"engine").unwrap();
        let mut ui = Vec::new();
        for f in super::super::REQUIRED_UI_FILES {
            std::fs::write(pkg.join("ui").join(f), b"return {}").unwrap();
            ui.push(f.to_string());
        }
        let mut builtins = serde_json::Map::new();
        let mut builtins_sha256 = serde_json::Map::new();
        for id in super::super::REQUIRED_BUILTIN_PLUGINS {
            let pdir = pkg.join("plugins-builtin").join(id);
            std::fs::create_dir_all(&pdir).unwrap();
            let manifest = format!(r#"{{"id":"{id}","entry":"init.luau"}}"#);
            std::fs::write(pdir.join("zeron-plugin.json"), &manifest).unwrap();
            std::fs::write(pdir.join("init.luau"), b"return {}").unwrap();
            builtins.insert(
                id.to_string(),
                serde_json::json!(["zeron-plugin.json", "init.luau"]),
            );
            builtins_sha256.insert(
                id.to_string(),
                serde_json::json!({
                    "zeron-plugin.json": format!("{:x}", Sha256::digest(manifest.as_bytes())),
                    "init.luau": format!("{:x}", Sha256::digest(b"return {}")),
                }),
            );
        }
        let pm = serde_json::json!({
            "engine_version": version,
            "ui": ui,
            "builtins": builtins,
            "builtins_sha256": builtins_sha256,
        });
        std::fs::write(pkg.join(super::super::PACKAGE_MANIFEST_FILE), pm.to_string()).unwrap();
    }

    #[test]
    fn failed_swap_restores_staged_version_files_for_retry() {
        let install = tempfile::tempdir().unwrap();
        let installed = install.path().join("zeron.exe");
        std::fs::write(&installed, b"old-0.3.23").unwrap();

        let stage = install.path().join(".zeron-update-retry");
        let staged_exe = stage.join("zeron.exe");
        let staged_pkg = stage.join(PACKAGE).join(BETA).join("0.3.24");
        write_complete_windows_pkg_for_test(&staged_pkg, "0.3.24");
        std::fs::write(&staged_exe, b"new-0.3.24").unwrap();
        std::fs::write(
            stage.join("sha256"),
            format!("{:x}", Sha256::digest(b"new-0.3.24")),
        )
        .unwrap();
        std::fs::write(stage.join("version"), "0.3.24").unwrap();
        std::fs::write(
            stage.join(super::super::WINDOWS_STAGE_KIND_FILE),
            super::super::WindowsStageKind::Packaged.as_str(),
        )
        .unwrap();

        // Force `swap_into_place_from_handle` to fail when moving `zeron.exe`
        // aside by holding a non-delete-sharing handle on `installed`.
        let lock = NoDeleteHandle::open(&installed);

        assert!(
            install_version_files_and_swap(&staged_exe, install.path(), &installed, "0.3.24", true)
                .is_err()
        );
        drop(lock);
        assert_eq!(std::fs::read(&installed).unwrap(), b"old-0.3.23");
        assert!(
            !version_files(install.path(), "0.3.24").exists(),
            "failed swap must roll back newly moved <install>\\beta\\0.3.24"
        );
        assert!(
            files_complete(&staged_pkg),
            "failed swap must restore package\\beta\\0.3.24 back to the staging directory"
        );
        assert!(
            super::super::validate_windows_apply_stage(&staged_exe, true, "0.3.23", Some("0.3.24"))
                .is_ok(),
            "staged update must remain valid and retryable after a swap failure"
        );

        // With the lock released, retrying on the same stage succeeds.
        install_version_files_and_swap(&staged_exe, install.path(), &installed, "0.3.24", true)
            .unwrap();
        assert_eq!(std::fs::read(&installed).unwrap(), b"new-0.3.24");
        assert!(files_complete(&version_files(install.path(), "0.3.24")));
        assert!(!stage.join(MOVED_VERSION_FILES).exists());

        // Also test interrupted rollback (e.g. sharing lock blocked `restore_staged_version_files`
        // after `install_version_files` moved `package\beta\0.3.25` into `<install>\beta\0.3.25`):
        // `recover_moved_staged_version_files` must restore the stage before validation so retry
        // succeeds once the lock clears.
        let stage2 = install.path().join(".zeron-update-interrupted-rollback");
        let staged_exe2 = stage2.join("zeron.exe");
        let staged_pkg2 = stage2.join(PACKAGE).join(BETA).join("0.3.25");
        write_complete_windows_pkg_for_test(&staged_pkg2, "0.3.25");
        std::fs::write(&staged_exe2, b"new-0.3.25").unwrap();
        std::fs::write(
            stage2.join("sha256"),
            format!("{:x}", Sha256::digest(b"new-0.3.25")),
        )
        .unwrap();
        std::fs::write(stage2.join("version"), "0.3.25").unwrap();
        std::fs::write(
            stage2.join(super::super::WINDOWS_STAGE_KIND_FILE),
            super::super::WindowsStageKind::Packaged.as_str(),
        )
        .unwrap();
        assert_eq!(
            install_version_files(&staged_exe2, install.path(), "0.3.25").unwrap(),
            InstalledVersionFiles::MovedFromStage
        );
        assert!(stage2.join(MOVED_VERSION_FILES).is_file());
        assert!(!staged_pkg2.exists());
        assert!(
            super::super::validate_windows_apply_stage(&staged_exe2, true, "0.3.24", Some("0.3.25"))
                .is_err()
        );
        // On an intervening normal launch of the old `0.3.24` executable after
        // a crashed apply, startup cleanup MUST recover `0.3.25` back into
        // `package\beta\0.3.25` instead of deleting it!
        cleanup_installation_directory(install.path(), Some("0.3.24"));
        assert!(!stage2.join(MOVED_VERSION_FILES).exists());
        assert!(
            files_complete(&staged_pkg2),
            "startup cleanup must recover pending staged move back to package\\beta\\0.3.25"
        );
        assert!(files_complete(&version_files(install.path(), "0.3.24")));
        super::super::validate_windows_apply_stage(&staged_exe2, true, "0.3.24", Some("0.3.25"))
            .unwrap();
        install_version_files_and_swap(&staged_exe2, install.path(), &installed, "0.3.25", true)
            .unwrap();
        assert_eq!(std::fs::read(&installed).unwrap(), b"new-0.3.25");
        assert!(files_complete(&version_files(install.path(), "0.3.25")));

        // Post-commit crash test: if `swap_into_place` committed cross-version
        // `0.3.24 -> 0.3.25` and crashed before clearing `MOVED_VERSION_FILES`,
        // the next launch of `0.3.25` (`keep = Some("0.3.25")`) MUST keep
        // `<install>\beta\0.3.25` in place and clear the stale markers instead
        // of moving the running release's resources back into staging!
        std::fs::write(stage2.join(MOVED_VERSION_FILES), "0.3.25").unwrap();
        std::fs::write(stage2.join(MOVED_VERSION_FILES_ORIGIN), "0.3.24").unwrap();
        cleanup_installation_directory(install.path(), Some("0.3.25"));
        assert!(
            files_complete(&version_files(install.path(), "0.3.25")),
            "startup cleanup must NEVER move the running release's beta\\<keep> back into staging"
        );
        assert!(
            !stage2.join(MOVED_VERSION_FILES).exists(),
            "stale move marker for the already-running version should be cleared"
        );
        assert!(
            !stage2.join(MOVED_VERSION_FILES_ORIGIN).exists(),
            "stale origin marker for the already-running version should be cleared"
        );
        assert!(
            !staged_pkg2.exists(),
            "running release's version folder must stay installed, not moved into stage2"
        );

        // Also verify direct `recover_moved_staged_version_files` recovers a
        // pending move when no intervening launch ran, preserves `<install>\beta\0.3.26`
        // if destination `package\beta` is missing during startup cleanup, and refuses
        // to move across an NTFS junction at `package` when `mklink /J` is available.
        let stage3 = install.path().join(".zeron-update-direct-recover");
        let staged_exe3 = stage3.join("zeron.exe");
        let staged_pkg3 = stage3.join(PACKAGE).join(BETA).join("0.3.26");
        write_complete_windows_pkg_for_test(&staged_pkg3, "0.3.26");
        std::fs::write(&staged_exe3, b"new-0.3.26").unwrap();
        std::fs::write(
            stage3.join("sha256"),
            format!("{:x}", Sha256::digest(b"new-0.3.26")),
        )
        .unwrap();
        std::fs::write(stage3.join("version"), "0.3.26").unwrap();
        std::fs::write(
            stage3.join(super::super::WINDOWS_STAGE_KIND_FILE),
            super::super::WindowsStageKind::Packaged.as_str(),
        )
        .unwrap();
        assert_eq!(
            install_version_files(&staged_exe3, install.path(), "0.3.26").unwrap(),
            InstalledVersionFiles::MovedFromStage
        );
        // If destination `package\beta` is temporarily missing while `<install>\beta\0.3.26`
        // still exists, startup cleanup for `0.3.25` must preserve `0.3.26` instead
        // of deleting it!
        std::fs::remove_dir(stage3.join(PACKAGE).join(BETA)).unwrap();
        cleanup_installation_directory(install.path(), Some("0.3.25"));
        assert!(
            files_complete(&version_files(install.path(), "0.3.26")),
            "missing destination parent must preserve <install>\\beta\\0.3.26 rather than deleting it"
        );
        // Destination collision with an EMPTY or PARTIAL `stage\package\beta\0.3.26`
        // directory MUST NOT clear `MOVED_VERSION_FILES` or delete the only complete
        // copy at `<install>\beta\0.3.26`!
        std::fs::create_dir_all(&staged_pkg3).unwrap();
        cleanup_installation_directory(install.path(), Some("0.3.25"));
        assert!(
            stage3.join(MOVED_VERSION_FILES).is_file(),
            "incomplete destination collision must keep MOVED_VERSION_FILES marker"
        );
        assert!(
            files_complete(&version_files(install.path(), "0.3.26")),
            "incomplete destination collision must preserve the complete installed copy at <install>\\beta\\0.3.26"
        );
        assert!(
            recover_moved_staged_version_files(&staged_exe3, install.path(), "0.3.26").is_err(),
            "direct recovery must refuse an incomplete destination collision without clearing the marker"
        );
        assert!(
            stage3.join(MOVED_VERSION_FILES).is_file(),
            "failed direct recovery on incomplete collision must keep MOVED_VERSION_FILES"
        );
        std::fs::remove_dir_all(&staged_pkg3).unwrap();
        recover_moved_staged_version_files(&staged_exe3, install.path(), "0.3.26").unwrap();
        assert!(!stage3.join(MOVED_VERSION_FILES).exists());
        assert!(files_complete(&staged_pkg3));

        // Verify a complete destination collision DOES clear `MOVED_VERSION_FILES`
        // and lets cleanup remove the duplicate installed copy, and verify post-apply
        // cleanup for another newly committed version (`0.3.27`) still preserves a
        // blocked pending move (`0.3.26`) while deleting stale versions (`0.3.25`).
        let post_apply_install = tempfile::tempdir().unwrap();
        let stage_a = post_apply_install.path().join(".zeron-update-a");
        let stage_a_exe = stage_a.join("zeron.exe");
        let stage_a_pkg = stage_a.join(PACKAGE).join(BETA).join("0.3.26");
        write_complete_windows_pkg_for_test(&stage_a_pkg, "0.3.26");
        std::fs::write(&stage_a_exe, b"new-0.3.26").unwrap();
        std::fs::write(
            stage_a.join("sha256"),
            format!("{:x}", Sha256::digest(b"new-0.3.26")),
        )
        .unwrap();
        std::fs::write(stage_a.join("version"), "0.3.26").unwrap();
        assert_eq!(
            install_version_files(&stage_a_exe, post_apply_install.path(), "0.3.26").unwrap(),
            InstalledVersionFiles::MovedFromStage
        );
        std::fs::remove_dir(stage_a.join(PACKAGE).join(BETA)).unwrap();
        write_complete_windows_pkg_for_test(&version_files(post_apply_install.path(), "0.3.27"), "0.3.27");
        write_complete_windows_pkg_for_test(&version_files(post_apply_install.path(), "0.3.24"), "0.3.24");
        cleanup_installation_directory(post_apply_install.path(), Some("0.3.27"));
        assert!(files_complete(&version_files(post_apply_install.path(), "0.3.27")));
        assert!(
            files_complete(&version_files(post_apply_install.path(), "0.3.26")),
            "post-apply cleanup for 0.3.27 must preserve stage A's blocked pending move 0.3.26"
        );
        assert!(
            !version_files(post_apply_install.path(), "0.3.24").exists(),
            "post-apply cleanup must still remove unrelated stale version 0.3.24"
        );
        // Any destination collision (truncated engine OR duplicate package at
        // `stage_a\package\beta\0.3.26`) MUST keep `MOVED_VERSION_FILES` and
        // preserve `<install>\beta\0.3.26` rather than relying on an unlocked
        // directory comparison that could race with concurrent writes.
        write_complete_windows_pkg_for_test(&stage_a_pkg, "0.3.26");
        std::fs::write(stage_a_pkg.join("engine/zeron.exe"), b"").unwrap();
        cleanup_installation_directory(post_apply_install.path(), Some("0.3.27"));
        assert!(
            stage_a.join(MOVED_VERSION_FILES).is_file(),
            "destination collision with truncated engine\\zeron.exe must keep MOVED_VERSION_FILES"
        );
        assert_eq!(
            std::fs::read(version_files(post_apply_install.path(), "0.3.26").join("engine/zeron.exe"))
                .unwrap(),
            b"engine",
            "destination collision with truncated engine\\zeron.exe must preserve the intact installed copy"
        );
        write_complete_windows_pkg_for_test(&stage_a_pkg, "0.3.26");
        cleanup_installation_directory(post_apply_install.path(), Some("0.3.27"));
        assert!(
            stage_a.join(MOVED_VERSION_FILES).is_file(),
            "destination collision must always keep MOVED_VERSION_FILES rather than deleting the installed copy"
        );
        assert!(
            files_complete(&version_files(post_apply_install.path(), "0.3.26")),
            "destination collision must always preserve <install>\\beta\\0.3.26"
        );
        assert!(
            recover_moved_staged_version_files(&stage_a_exe, post_apply_install.path(), "0.3.26")
                .is_err(),
            "direct recovery must refuse any destination collision without clearing MOVED_VERSION_FILES"
        );

        // Verify read-locked apply-retry (`verify_probe_and_recover_stage`)
        // prevents modifying, deleting, or renaming `zeron.exe` OR its parent
        // staging directory during `probe` AND carries the verified handle and
        // digest directly into `install_version_files_and_swap_verified`.
        let swap_install = tempfile::tempdir().unwrap();
        let swap_installed_exe = swap_install.path().join("zeron.exe");
        std::fs::write(&swap_installed_exe, b"old-0.3.23").unwrap();
        let stage_orig = swap_install.path().join(".zeron-update-swap");
        let stage_orig_exe = stage_orig.join("zeron.exe");
        std::fs::create_dir_all(stage_orig.join(PACKAGE).join(BETA)).unwrap();
        std::fs::write(&stage_orig_exe, b"exe-0.3.28").unwrap();
        std::fs::write(
            stage_orig.join("sha256"),
            format!("{:x}", Sha256::digest(b"exe-0.3.28")),
        )
        .unwrap();
        std::fs::write(stage_orig.join("version"), "0.3.28").unwrap();
        std::fs::write(
            stage_orig.join(super::super::WINDOWS_STAGE_KIND_FILE),
            super::super::WindowsStageKind::Packaged.as_str(),
        )
        .unwrap();
        std::fs::write(stage_orig.join(MOVED_VERSION_FILES), "0.3.28").unwrap();
        write_complete_windows_pkg_for_test(&version_files(swap_install.path(), "0.3.28"), "0.3.28");
        let exe_aside = stage_orig.join("zeron.exe.aside");
        let dir_aside = swap_install.path().join(".zeron-update-aside");
        let mut verified = verify_probe_and_recover_stage(
            &stage_orig_exe,
            swap_install.path(),
            true,
            |_| {
                // `FILE_SHARE_READ` ONLY prevents write, exe rename, and stage
                // dir rename BEFORE `CreateProcessW` launches the binary.
                assert!(
                    std::fs::OpenOptions::new()
                        .write(true)
                        .open(&stage_orig_exe)
                        .is_err(),
                    "staged zeron.exe must not be writable during version probe"
                );
                assert!(
                    std::fs::rename(&stage_orig_exe, &exe_aside).is_err(),
                    "staged zeron.exe must not be renameable during version probe"
                );
                assert!(
                    std::fs::rename(&stage_orig, &dir_aside).is_err(),
                    "staging directory must not be renameable during version probe"
                );
                Ok("0.3.28".to_owned())
            },
        )
        .unwrap();
        assert_eq!(verified.version, "0.3.28");
        assert_eq!(verified.stage_kind, super::super::WindowsStageKind::Packaged);
        // Even if the `sha256` sidecar on disk is modified after verification,
        // `install_version_files_and_swap_verified` uses the verified handle
        // and digest carried from `verify_probe_and_recover_stage`.
        std::fs::write(
            stage_orig.join("sha256"),
            format!("{:x}", Sha256::digest(b"different")),
        )
        .unwrap();
        {
            use std::os::windows::io::AsHandle as _;
            install_version_files_and_swap_verified(
                &stage_orig_exe,
                swap_install.path(),
                verified.directory_h.as_handle(),
                "zeron.exe",
                &verified.version,
                true,
                &mut verified.exe_file,
                &verified.exe_sha256,
            )
            .unwrap();
        }
        drop(verified);
        assert_eq!(std::fs::read(&swap_installed_exe).unwrap(), b"exe-0.3.28");
        assert!(files_complete(&version_files(swap_install.path(), "0.3.28")));

        // Junction test: replacing `stage\package` with a junction must cause
        // `recover_moved_staged_version_files` to fail without moving files.
        let junc_stage = install.path().join(".zeron-update-junc-recover");
        let junc_exe = junc_stage.join("zeron.exe");
        let junc_outside = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(junc_outside.path().join(BETA)).unwrap();
        std::fs::create_dir_all(&junc_stage).unwrap();
        std::fs::write(&junc_exe, b"junc").unwrap();
        std::fs::write(junc_stage.join(MOVED_VERSION_FILES), "0.3.25").unwrap();
        if std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(junc_stage.join(PACKAGE))
            .arg(junc_outside.path())
            .creation_flags(CREATE_NO_WINDOW)
            .status()
            .is_ok_and(|s| s.success())
        {
            assert!(
                recover_moved_staged_version_files(&junc_exe, install.path(), "0.3.25").is_err(),
                "recover_moved_staged_version_files must reject a junction at stage\\package"
            );
            assert!(
                !junc_outside.path().join(BETA).join("0.3.25").exists(),
                "recovery must never move version files through a stage\\package junction"
            );
            assert!(files_complete(&version_files(install.path(), "0.3.25")));
        }
    }

    #[test]
    fn round23_replacement_backup_survives_swap_failure_crash_and_late_unreadable_incoming() {
        use std::os::windows::fs::OpenOptionsExt as _;

        // 1. Finding #10: Even when existing `target` differs early (`ui/a.luau`)
        //    or is incomplete (missing a file), a sharing lock on a LATER incoming
        //    file (`ui/z_late.luau`) MUST fail `install_version_files` WITHOUT
        //    touching `target`!
        let install = tempfile::tempdir().unwrap();
        let target = version_files(install.path(), "0.3.29");
        write_complete_version_files(&target);
        std::fs::write(target.join("ui/app.luau"), "return { v = 'old' }").unwrap();

        let stage = install.path().join(".zeron-update-late-lock");
        let staged_exe = stage.join("zeron.exe");
        let incoming = stage.join(PACKAGE).join(BETA).join("0.3.29");
        write_complete_version_files(&incoming);
        std::fs::write(incoming.join("ui/z_late.luau"), "return { late = 1 }").unwrap();
        let late_lock = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .share_mode(0)
            .open(incoming.join("ui/z_late.luau"))
            .unwrap();
        assert!(
            install_version_files(&staged_exe, install.path(), "0.3.29").is_err(),
            "late unreadable incoming file must abort replacement even when early files differ"
        );
        drop(late_lock);
        assert_eq!(
            std::fs::read_to_string(target.join("ui/app.luau")).unwrap(),
            "return { v = 'old' }",
            "existing target must stay intact when a late incoming file is unreadable"
        );
        assert!(!stage.join(REPLACED_VERSION_FILES_BACKUP).exists());

        // 2. Finding #9: Replacement retains the journaled backup until commit,
        //    restoring the ORIGINAL `target` if exe swap fails AND cleaning up
        //    the backup only after swap commits!
        let swap_install = tempfile::tempdir().unwrap();
        let installed_exe = swap_install.path().join("zeron.exe");
        std::fs::write(&installed_exe, b"old-exe").unwrap();
        let orig_target = version_files(swap_install.path(), "0.3.30");
        write_complete_version_files(&orig_target);
        std::fs::write(orig_target.join("ui/app.luau"), "return { orig = true }").unwrap();

        let swap_stage = swap_install.path().join(".zeron-update-backup-swap");
        let swap_staged_exe = swap_stage.join("zeron.exe");
        let swap_incoming = swap_stage.join(PACKAGE).join(BETA).join("0.3.30");
        write_complete_version_files(&swap_incoming);
        std::fs::write(swap_incoming.join("ui/app.luau"), "return { updated = true }").unwrap();
        std::fs::write(&swap_staged_exe, b"new-exe-30").unwrap();
        std::fs::write(
            swap_stage.join("sha256"),
            format!("{:x}", Sha256::digest(b"new-exe-30")),
        )
        .unwrap();
        std::fs::write(swap_stage.join("version"), "0.3.30").unwrap();
        std::fs::write(
            swap_stage.join(super::super::WINDOWS_STAGE_KIND_FILE),
            super::super::WindowsStageKind::Packaged.as_str(),
        )
        .unwrap();

        // Hold `installed_exe` with NoDeleteHandle so `swap_into_place_from_handle`
        // fails AFTER `install_version_files` moved `incoming -> orig_target`.
        let block_swap = NoDeleteHandle::open(&installed_exe);
        assert!(
            install_version_files_and_swap(
                &swap_staged_exe,
                swap_install.path(),
                &installed_exe,
                "0.3.30",
                true,
            )
            .is_err(),
            "locked installed exe must fail swap"
        );
        drop(block_swap);
        assert!(
            swap_incoming.join("ui/app.luau").is_file(),
            "failed swap must restore incoming back to stage"
        );
        assert_eq!(
            std::fs::read_to_string(orig_target.join("ui/app.luau")).unwrap(),
            "return { orig = true }",
            "failed swap must restore original target from journaled backup"
        );
        assert!(!swap_stage.join(MOVED_VERSION_FILES).exists());
        assert!(!swap_stage.join(REPLACED_VERSION_FILES_BACKUP).exists());

        // 3. Simulate a crash right after moving `orig_target` aside into
        //    `.0.3.30.replacing-...` (BEFORE `incoming` moved into place):
        //    startup cleanup (`cleanup_installation_directory`) MUST restore
        //    `orig_target` from its journaled backup rather than deleting it!
        let aside_name = ".0.3.30.replacing-999-1";
        std::fs::write(
            swap_stage.join(REPLACED_VERSION_FILES_BACKUP),
            format!("0.3.30\n{aside_name}"),
        )
        .unwrap();
        std::fs::rename(&orig_target, swap_install.path().join(BETA).join(aside_name)).unwrap();
        cleanup_installation_directory(swap_install.path(), Some("0.3.30"));
        assert_eq!(
            std::fs::read_to_string(orig_target.join("ui/app.luau")).unwrap(),
            "return { orig = true }",
            "crash recovery must restore journaled replacement backup instead of treating it as disposable"
        );
        assert!(!swap_stage.join(REPLACED_VERSION_FILES_BACKUP).exists());

        // Now complete the swap cleanly: backup is deleted only AFTER commit!
        install_version_files_and_swap(
            &swap_staged_exe,
            swap_install.path(),
            &installed_exe,
            "0.3.30",
            true,
        )
        .unwrap();
        assert_eq!(std::fs::read(&installed_exe).unwrap(), b"new-exe-30");
        assert_eq!(
            std::fs::read_to_string(orig_target.join("ui/app.luau")).unwrap(),
            "return { updated = true }"
        );
        assert!(!swap_stage.join(REPLACED_VERSION_FILES_BACKUP).exists());
        assert!(
            std::fs::read_dir(swap_install.path().join(BETA))
                .unwrap()
                .flatten()
                .all(|e| !e.file_name().to_string_lossy().starts_with('.')),
            "committed update must clean up journaled backup directory"
        );
    }

    #[test]
    fn round24_same_version_mid_replace_crash_and_locked_rollback_stage_retention() {
        let app_ver = super::super::app_version();

        // 1. Finding #9 (startup cleanup): Same-version replacement crashes
        //    AFTER `install_version_files` moved `orig -> aside` and
        //    `incoming -> beta\<app_ver>`, BEFORE verification or exe swap
        //    (no `COMMITTED_VERSION_FILES`). Startup cleanup MUST NOT treat
        //    `beta\<app_ver>` existing as commit: it must move incoming back
        //    to staging AND restore the original `beta\<app_ver>` from backup!
        let install1 = tempfile::tempdir().unwrap();
        let target1 = version_files(install1.path(), app_ver);
        write_complete_windows_pkg_for_test(&target1, app_ver);
        std::fs::write(target1.join("ui/app.luau"), "return { state = 'orig' }").unwrap();

        let stage1 = install1.path().join(".zeron-update-samever-startup");
        let staged_exe1 = stage1.join("zeron.exe");
        let incoming1 = stage1.join(PACKAGE).join(BETA).join(app_ver);
        write_complete_windows_pkg_for_test(&incoming1, app_ver);
        std::fs::write(incoming1.join("ui/app.luau"), "return { state = 'new' }").unwrap();
        std::fs::write(&staged_exe1, b"samever-exe").unwrap();
        std::fs::write(
            stage1.join("sha256"),
            format!("{:x}", Sha256::digest(b"samever-exe")),
        )
        .unwrap();
        std::fs::write(stage1.join("version"), app_ver).unwrap();
        std::fs::write(
            stage1.join(super::super::WINDOWS_STAGE_KIND_FILE),
            super::super::WindowsStageKind::Packaged.as_str(),
        )
        .unwrap();

        assert_eq!(
            install_version_files(&staged_exe1, install1.path(), app_ver).unwrap(),
            InstalledVersionFiles::MovedFromStage
        );
        assert!(stage1.join(MOVED_VERSION_FILES).is_file());
        assert!(stage1.join(REPLACED_VERSION_FILES_BACKUP).is_file());
        assert!(stage1.join(MOVED_VERSION_FILES_ORIGIN).is_file());
        assert!(!stage1.join(COMMITTED_VERSION_FILES).exists());
        assert!(!incoming1.exists());

        // Crash here before verification / swap; next launch runs `app_ver`.
        cleanup_installation_directory(install1.path(), Some(app_ver));
        assert_eq!(
            std::fs::read_to_string(target1.join("ui/app.luau")).unwrap(),
            "return { state = 'orig' }",
            "uncommitted same-version crash must restore original beta\\<app_ver> instead of sweeping backup"
        );
        assert_eq!(
            std::fs::read_to_string(incoming1.join("ui/app.luau")).unwrap(),
            "return { state = 'new' }",
            "uncommitted same-version crash must move incoming back to staging"
        );
        assert!(!stage1.join(MOVED_VERSION_FILES).exists());
        assert!(!stage1.join(REPLACED_VERSION_FILES_BACKUP).exists());
        assert!(!stage1.join(MOVED_VERSION_FILES_ORIGIN).exists());

        // 2. Finding #9 (apply retry directly after same-version mid-replace
        //    crash, with NO intervening startup cleanup):
        //    `recover_moved_staged_version_files` must move incoming back AND
        //    restore original target so stage validation succeeds on retry!
        assert_eq!(
            install_version_files(&staged_exe1, install1.path(), app_ver).unwrap(),
            InstalledVersionFiles::MovedFromStage
        );
        assert!(!incoming1.exists());
        recover_moved_staged_version_files(&staged_exe1, install1.path(), app_ver).unwrap();
        assert_eq!(
            std::fs::read_to_string(target1.join("ui/app.luau")).unwrap(),
            "return { state = 'orig' }",
            "apply retry must restore original target from backup on uncommitted same-version crash"
        );
        assert!(
            files_complete(&incoming1),
            "apply retry must restore stage\\package\\beta\\<app_ver> so validation succeeds"
        );
        assert!(!stage1.join(MOVED_VERSION_FILES).exists());
        assert!(!stage1.join(REPLACED_VERSION_FILES_BACKUP).exists());
        assert!(!stage1.join(MOVED_VERSION_FILES_ORIGIN).exists());

        // 3. Finding #9 (same-version crash AFTER durable commit marker was
        //    written, before clearing move/backup markers): startup cleanup
        //    MUST keep the newly committed `beta\<app_ver>`, clear all markers,
        //    and sweep the obsolete backup folder!
        assert_eq!(
            install_version_files(&staged_exe1, install1.path(), app_ver).unwrap(),
            InstalledVersionFiles::MovedFromStage
        );
        std::fs::write(stage1.join(COMMITTED_VERSION_FILES), app_ver).unwrap();
        cleanup_installation_directory(install1.path(), Some(app_ver));
        assert_eq!(
            std::fs::read_to_string(target1.join("ui/app.luau")).unwrap(),
            "return { state = 'new' }",
            "durably committed same-version replacement must stay in place"
        );
        assert!(!incoming1.exists());
        assert!(!stage1.join(MOVED_VERSION_FILES).exists());
        assert!(!stage1.join(REPLACED_VERSION_FILES_BACKUP).exists());
        assert!(!stage1.join(MOVED_VERSION_FILES_ORIGIN).exists());
        assert!(!stage1.join(COMMITTED_VERSION_FILES).exists());
        assert!(
            std::fs::read_dir(install1.path().join(BETA))
                .unwrap()
                .flatten()
                .all(|e| !e.file_name().to_string_lossy().starts_with('.')),
            "committed same-version cleanup must sweep obsolete backup folder"
        );

        // 4. Finding #10: When `install_and_verify_staged_version_files_and_cleanup`
        //    (used by `complete_install`) fails verification AND a sharing lock
        //    prevents `restore_staged_version_files`, it MUST retain the stage
        //    directory and markers so startup cleanup preserves the backup until
        //    the lock clears and then restores the original resources!
        let install2 = tempfile::tempdir().unwrap();
        let target2 = version_files(install2.path(), app_ver);
        write_complete_windows_pkg_for_test(&target2, app_ver);
        std::fs::write(target2.join("ui/app.luau"), "return { keep = 'original' }").unwrap();

        let stage2 = install2.path().join(".zeron-update-locked-rollback");
        let staged_exe2 = stage2.join("zeron.exe");
        let incoming2 = stage2.join(PACKAGE).join(BETA).join(app_ver);
        // Incomplete incoming package (missing required files -> `files_complete` fails!),
        // with a valid `zeron.exe` + `sha256` + `version` like `stage_package` produces.
        std::fs::create_dir_all(incoming2.join("ui")).unwrap();
        std::fs::write(incoming2.join("ui/app.luau"), "return { broken = true }").unwrap();
        std::fs::write(&staged_exe2, b"repair-exe").unwrap();
        std::fs::write(
            stage2.join("sha256"),
            format!("{:x}", Sha256::digest(b"repair-exe")),
        )
        .unwrap();
        std::fs::write(stage2.join("version"), app_ver).unwrap();

        // (a) Clean rollback removes the temporary stage and restores `target2`:
        assert!(
            install_and_verify_staged_version_files_and_cleanup(
                &staged_exe2,
                install2.path(),
                app_ver
            )
            .is_err()
        );
        assert!(
            !stage2.exists(),
            "confirmed rollback must remove temporary stage directory"
        );
        assert_eq!(
            std::fs::read_to_string(target2.join("ui/app.luau")).unwrap(),
            "return { keep = 'original' }",
            "confirmed rollback must restore original beta\\<app_ver>"
        );

        // (b) Unconfirmed/blocked rollback: after `install_version_files` writes
        //     `MOVED_VERSION_FILES`, open a non-delete-sharing handle
        //     (`NoDeleteHandle`) on it so `files_complete` fails and
        //     `restore_staged_version_files` cannot delete the marker
        //     (`rollback_confirmed == false`). `restore_staged_version_files`
        //     must record `MOVED_BACK_VERSION_FILES`, retain the stage
        //     directory, and once the lock drops BOTH startup cleanup AND apply
        //     retry must clear all markers without `DestinationAlreadyExists`!
        let stage3 = install2.path().join(".zeron-update-locked-marker");
        let staged_exe3 = stage3.join("zeron.exe");
        let incoming3 = stage3.join(PACKAGE).join(BETA).join(app_ver);
        std::fs::create_dir_all(incoming3.join("ui")).unwrap();
        std::fs::write(incoming3.join("ui/app.luau"), "return { broken = true }").unwrap();
        std::fs::write(&staged_exe3, b"repair-exe-3").unwrap();
        std::fs::write(
            stage3.join("sha256"),
            format!("{:x}", Sha256::digest(b"repair-exe-3")),
        )
        .unwrap();
        std::fs::write(stage3.join("version"), app_ver).unwrap();
        let moved3 = stage3.join(MOVED_VERSION_FILES);
        let mut lock_marker: Option<NoDeleteHandle> = None;
        assert!(
            install_and_verify_staged_version_files_and_cleanup_with_hook(
                &staged_exe3,
                install2.path(),
                app_ver,
                || {
                    lock_marker = Some(NoDeleteHandle::open(&moved3));
                },
            )
            .is_err()
        );
        assert!(
            stage3.is_dir(),
            "unconfirmed rollback must RETAIN the stage directory instead of deleting markers"
        );
        assert!(
            stage3.join(MOVED_VERSION_FILES).is_file(),
            "unconfirmed rollback must retain MOVED_VERSION_FILES marker"
        );
        assert!(
            stage3.join(MOVED_BACK_VERSION_FILES).is_file(),
            "rollback with locked MOVED_VERSION_FILES must durably record MOVED_BACK_VERSION_FILES before restoring backup"
        );
        assert_eq!(
            std::fs::read_to_string(target2.join("ui/app.luau")).unwrap(),
            "return { keep = 'original' }"
        );
        assert!(incoming3.join("ui/app.luau").is_file());
        // Startup cleanup while locked keeps progress distinguishable on disk.
        cleanup_installation_directory(install2.path(), Some(app_ver));
        assert!(stage3.join(MOVED_VERSION_FILES).is_file());
        assert!(stage3.join(MOVED_BACK_VERSION_FILES).is_file());
        // Once the lock releases, the next startup cleanup pass finishes
        // clearing all markers with zero `DestinationAlreadyExists` errors.
        drop(lock_marker);
        cleanup_installation_directory(install2.path(), Some(app_ver));
        assert_eq!(
            std::fs::read_to_string(target2.join("ui/app.luau")).unwrap(),
            "return { keep = 'original' }",
            "next recovery pass after lock release must keep restored original target"
        );
        assert!(
            incoming3.join("ui/app.luau").is_file(),
            "next recovery pass after lock release must preserve staged incoming folder"
        );
        assert!(!stage3.join(MOVED_VERSION_FILES).exists());
        assert!(!stage3.join(MOVED_BACK_VERSION_FILES).exists());
        assert!(!stage3.join(REPLACED_VERSION_FILES_BACKUP).exists());
        assert!(!stage3.join(MOVED_VERSION_FILES_ORIGIN).exists());
        assert!(!stage3.join(COMMITTED_VERSION_FILES).exists());
        assert!(!stage_has_pending_recovery_markers(&stage3));

        // (c) Simulate a sharing lock on a file inside the newly moved
        //     `beta\<app_ver>` blocking `restore_staged_version_files` completely:
        //     markers remain, `stage_has_pending_recovery_markers` returns true,
        //     startup cleanup preserves the journaled `.replacing-*` backup
        //     while the lock is held, and once the lock clears startup cleanup
        //     rolls back incoming and restores the original `beta\<app_ver>`!
        let stage4 = install2.path().join(".zeron-update-locked-target");
        let staged_exe4 = stage4.join("zeron.exe");
        let incoming4 = stage4.join(PACKAGE).join(BETA).join(app_ver);
        std::fs::create_dir_all(incoming4.join("ui")).unwrap();
        std::fs::write(incoming4.join("ui/app.luau"), "return { broken = 4 }").unwrap();
        std::fs::write(&staged_exe4, b"repair-exe-4").unwrap();
        std::fs::write(
            stage4.join("sha256"),
            format!("{:x}", Sha256::digest(b"repair-exe-4")),
        )
        .unwrap();
        std::fs::write(stage4.join("version"), app_ver).unwrap();
        assert_eq!(
            install_version_files(&staged_exe4, install2.path(), app_ver).unwrap(),
            InstalledVersionFiles::MovedFromStage
        );
        let lock_moved = NoDeleteHandle::open(&target2.join("ui/app.luau"));
        assert!(
            !restore_staged_version_files(&staged_exe4, install2.path(), app_ver),
            "locked file inside moved target must prevent rollback"
        );
        assert!(
            stage_has_pending_recovery_markers(&stage4),
            "failed rollback must leave pending recovery markers so stage is retained"
        );
        // Startup cleanup while locked MUST preserve the journaled backup!
        cleanup_installation_directory(install2.path(), Some(app_ver));
        assert!(
            stage4.join(REPLACED_VERSION_FILES_BACKUP).is_file(),
            "locked rollback must keep backup marker across startup cleanup"
        );
        let backup_text =
            std::fs::read_to_string(stage4.join(REPLACED_VERSION_FILES_BACKUP)).unwrap();
        let (_, aside_name) = parse_backup_marker(&backup_text).unwrap();
        assert!(
            install2.path().join(BETA).join(&aside_name).is_dir(),
            "startup cleanup must preserve journaled backup while rollback is blocked"
        );
        drop(lock_moved);
        // Once the lock releases, startup cleanup rolls back incoming and
        // restores the original `beta\<app_ver>` from the retained backup!
        cleanup_installation_directory(install2.path(), Some(app_ver));
        assert_eq!(
            std::fs::read_to_string(target2.join("ui/app.luau")).unwrap(),
            "return { keep = 'original' }",
            "releasing lock must allow startup cleanup to restore original beta\\<app_ver>"
        );
        assert!(!stage4.join(MOVED_VERSION_FILES).exists());
        assert!(!stage4.join(REPLACED_VERSION_FILES_BACKUP).exists());
        assert!(!stage4.join(MOVED_VERSION_FILES_ORIGIN).exists());
    }

    #[test]
    fn round25_commit_marker_errors_post_swap_crash_and_rollback_progress_recovery() {
        use std::os::windows::io::AsHandle as _;

        let app_ver = super::super::app_version();

        // 1. Finding #6 + #9: `commit_moved_version_files` MUST fail BEFORE
        //    deleting the journaled backup or move/backup markers if creating
        //    `COMMITTED_VERSION_FILES` fails, and `cleanup_applied_stage_files`
        //    MUST NOT delete proof markers when a pending marker is locked.
        let install1 = tempfile::tempdir().unwrap();
        let target1 = version_files(install1.path(), app_ver);
        write_complete_windows_pkg_for_test(&target1, app_ver);
        std::fs::write(target1.join("ui/app.luau"), "return { v = 'orig-1' }").unwrap();

        let stage1 = install1.path().join(".zeron-update-r25-commit-err");
        let staged_exe1 = stage1.join("zeron.exe");
        let incoming1 = stage1.join(PACKAGE).join(BETA).join(app_ver);
        write_complete_windows_pkg_for_test(&incoming1, app_ver);
        std::fs::write(incoming1.join("ui/app.luau"), "return { v = 'new-1' }").unwrap();
        std::fs::write(&staged_exe1, b"r25-exe-1").unwrap();
        std::fs::write(
            stage1.join("sha256"),
            format!("{:x}", Sha256::digest(b"r25-exe-1")),
        )
        .unwrap();
        std::fs::write(stage1.join("version"), app_ver).unwrap();

        assert_eq!(
            install_version_files(&staged_exe1, install1.path(), app_ver).unwrap(),
            InstalledVersionFiles::MovedFromStage
        );
        // Verify Finding #9 durable writes left no stray `.tmp-*` files in stage.
        assert!(
            std::fs::read_dir(&stage1)
                .unwrap()
                .flatten()
                .all(|e| !e.file_name().to_string_lossy().contains(".tmp-")),
            "durable marker writes must not leave temporary files behind"
        );
        let backup_text1 =
            std::fs::read_to_string(stage1.join(REPLACED_VERSION_FILES_BACKUP)).unwrap();
        let (_, aside_name1) = parse_backup_marker(&backup_text1).unwrap();
        // Block durable `COMMITTED_VERSION_FILES` creation by placing a
        // directory at that path.
        std::fs::create_dir(stage1.join(COMMITTED_VERSION_FILES)).unwrap();
        assert!(
            commit_moved_version_files(&staged_exe1, install1.path(), app_ver).is_err(),
            "commit_moved_version_files must propagate durable commit-marker write errors"
        );
        assert!(
            install1.path().join(BETA).join(&aside_name1).is_dir(),
            "failed commit-marker write must NOT delete journaled backup directory"
        );
        assert!(
            stage1.join(REPLACED_VERSION_FILES_BACKUP).is_file(),
            "failed commit-marker write must NOT delete backup marker"
        );
        assert!(
            stage1.join(MOVED_VERSION_FILES).is_file(),
            "failed commit-marker write must NOT delete move marker"
        );
        std::fs::remove_dir(stage1.join(COMMITTED_VERSION_FILES)).unwrap();

        // Guarded proof-marker removal in `cleanup_applied_stage_files`: if
        // `MOVED_VERSION_FILES` is locked, `COMMITTED_VERSION_FILES` and
        // `MOVED_VERSION_FILES_ORIGIN` MUST survive cleanup!
        let lock_moved1 = NoDeleteHandle::open(&stage1.join(MOVED_VERSION_FILES));
        commit_moved_version_files(&staged_exe1, install1.path(), app_ver).unwrap();
        assert!(stage1.join(MOVED_VERSION_FILES).is_file());
        assert!(stage1.join(COMMITTED_VERSION_FILES).is_file());
        assert!(stage1.join(MOVED_VERSION_FILES_ORIGIN).is_file());
        cleanup_applied_stage_files(&staged_exe1);
        assert!(
            stage1.join(COMMITTED_VERSION_FILES).is_file(),
            "cleanup_applied_stage_files must retain COMMITTED_VERSION_FILES while MOVED_VERSION_FILES cannot be unlinked"
        );
        assert!(
            stage1.join(MOVED_VERSION_FILES_ORIGIN).is_file(),
            "cleanup_applied_stage_files must retain MOVED_VERSION_FILES_ORIGIN while MOVED_VERSION_FILES cannot be unlinked"
        );
        drop(lock_moved1);
        cleanup_applied_stage_files(&staged_exe1);
        assert!(!stage1.exists());

        // 2. Finding #7 (same-version post-swap / pre-commit-marker crash):
        //    Test BOTH distinct bytes AND identical bytes for `zeron.exe`, and
        //    BOTH startup cleanup AND `apply` retry recovery paths!
        for (idx, (old_exe_bytes, new_exe_bytes, via_apply_retry)) in [
            (&b"old-exe-v1"[..], &b"new-exe-v2"[..], false),
            (&b"identical-exe"[..], &b"identical-exe"[..], false),
            (&b"old-exe-v3"[..], &b"new-exe-v4"[..], true),
        ]
        .into_iter()
        .enumerate()
        {
            let install = tempfile::tempdir().unwrap();
            let installed_exe = install.path().join("zeron.exe");
            std::fs::write(&installed_exe, old_exe_bytes).unwrap();
            let target = version_files(install.path(), app_ver);
            write_complete_windows_pkg_for_test(&target, app_ver);
            std::fs::write(target.join("ui/app.luau"), "return { build = 'old' }").unwrap();

            let stage = install.path().join(format!(".zeron-update-r25-postswap-{idx}"));
            let staged_exe = stage.join("zeron.exe");
            let incoming = stage.join(PACKAGE).join(BETA).join(app_ver);
            write_complete_windows_pkg_for_test(&incoming, app_ver);
            std::fs::write(incoming.join("ui/app.luau"), "return { build = 'new' }").unwrap();
            std::fs::write(&staged_exe, new_exe_bytes).unwrap();
            std::fs::write(
                stage.join("sha256"),
                format!("{:x}", Sha256::digest(new_exe_bytes)),
            )
            .unwrap();
            std::fs::write(stage.join("version"), app_ver).unwrap();
            std::fs::write(
                stage.join(super::super::WINDOWS_STAGE_KIND_FILE),
                super::super::WindowsStageKind::Packaged.as_str(),
            )
            .unwrap();

            let (directory_h, stage_h) =
                win_nofollow_rename::open_stage_handles(&staged_exe, install.path()).unwrap();
            let mut verified =
                verify_staged_exe_in_handle_read_locked_strict(stage_h.as_handle()).unwrap();
            // Simulate a crash IMMEDIATELY after `swap_into_place_from_handle`
            // succeeded and BEFORE `commit_moved_version_files` ran!
            let crash_err = install_version_files_and_swap_verified_with_hooks(
                &staged_exe,
                install.path(),
                directory_h.as_handle(),
                "zeron.exe",
                app_ver,
                true,
                &mut verified.file,
                &verified.sha256,
                || bail!("simulated crash between exe swap and commit marker"),
            );
            assert!(crash_err.is_err());
            drop(verified);
            drop(stage_h);
            drop(directory_h);

            // At the crash boundary: NEW exe is installed, `COMMITTED_VERSION_FILES`
            // does NOT exist yet, and `SWAP_TARGET_EXE_FILE` + move/backup markers do.
            assert_eq!(std::fs::read(&installed_exe).unwrap(), new_exe_bytes);
            assert!(!stage.join(COMMITTED_VERSION_FILES).exists());
            assert!(stage.join(SWAP_TARGET_EXE_FILE).is_file());
            assert!(stage.join(MOVED_VERSION_FILES).is_file());
            assert!(stage.join(REPLACED_VERSION_FILES_BACKUP).is_file());

            if via_apply_retry {
                recover_moved_staged_version_files(&staged_exe, install.path(), app_ver).unwrap();
            } else {
                cleanup_installation_directory(install.path(), Some(app_ver));
            }
            // Recovery MUST keep NEW exe + NEW resources paired, clear ALL
            // markers, and (for startup cleanup) sweep the obsolete backup.
            assert_eq!(std::fs::read(&installed_exe).unwrap(), new_exe_bytes);
            assert_eq!(
                std::fs::read_to_string(target.join("ui/app.luau")).unwrap(),
                "return { build = 'new' }",
                "post-swap pre-commit crash (case {idx}) must keep NEW resources paired with NEW exe"
            );
            assert!(!incoming.exists());
            assert!(!stage.join(MOVED_VERSION_FILES).exists());
            assert!(!stage.join(REPLACED_VERSION_FILES_BACKUP).exists());
            assert!(!stage.join(MOVED_VERSION_FILES_ORIGIN).exists());
            assert!(!stage.join(SWAP_TARGET_EXE_FILE).exists());
            assert!(!stage.join(COMMITTED_VERSION_FILES).exists());
            if !via_apply_retry {
                assert!(
                    std::fs::read_dir(install.path().join(BETA))
                        .unwrap()
                        .flatten()
                        .all(|e| !e.file_name().to_string_lossy().starts_with('.')),
                    "post-swap startup cleanup (case {idx}) must sweep obsolete backup"
                );
            }
        }

        // 3. Finding #8 (apply-retry path after locked `MOVED_VERSION_FILES`
        //    during rollback): once lock clears, `recover_moved_staged_version_files`
        //    must honor `MOVED_BACK_VERSION_FILES`, return `Ok(())` without
        //    `DestinationAlreadyExists`, and clear all markers!
        let install3 = tempfile::tempdir().unwrap();
        let target3 = version_files(install3.path(), app_ver);
        write_complete_windows_pkg_for_test(&target3, app_ver);
        std::fs::write(target3.join("ui/app.luau"), "return { apply_retry = 'orig' }").unwrap();

        let stage3 = install3.path().join(".zeron-update-r25-apply-moved-back");
        let staged_exe3 = stage3.join("zeron.exe");
        let incoming3 = stage3.join(PACKAGE).join(BETA).join(app_ver);
        write_complete_windows_pkg_for_test(&incoming3, app_ver);
        std::fs::write(incoming3.join("ui/app.luau"), "return { apply_retry = 'new' }").unwrap();
        std::fs::write(&staged_exe3, b"r25-retry-exe").unwrap();
        std::fs::write(
            stage3.join("sha256"),
            format!("{:x}", Sha256::digest(b"r25-retry-exe")),
        )
        .unwrap();
        std::fs::write(stage3.join("version"), app_ver).unwrap();

        assert_eq!(
            install_version_files(&staged_exe3, install3.path(), app_ver).unwrap(),
            InstalledVersionFiles::MovedFromStage
        );
        let lock3 = NoDeleteHandle::open(&stage3.join(MOVED_VERSION_FILES));
        assert!(
            !restore_staged_version_files(&staged_exe3, install3.path(), app_ver),
            "locked MOVED_VERSION_FILES must report unconfirmed rollback"
        );
        assert!(stage3.join(MOVED_VERSION_FILES).is_file());
        assert!(stage3.join(MOVED_BACK_VERSION_FILES).is_file());
        assert_eq!(
            std::fs::read_to_string(target3.join("ui/app.luau")).unwrap(),
            "return { apply_retry = 'orig' }"
        );
        assert_eq!(
            std::fs::read_to_string(incoming3.join("ui/app.luau")).unwrap(),
            "return { apply_retry = 'new' }"
        );
        // While still locked, `recover_moved_staged_version_files` must refuse
        // to let `apply` proceed with stale markers still locked.
        assert!(
            recover_moved_staged_version_files(&staged_exe3, install3.path(), app_ver).is_err()
        );
        drop(lock3);
        // Once unlocked, `recover_moved_staged_version_files` MUST succeed with
        // NO `DestinationAlreadyExists` and clear every marker!
        recover_moved_staged_version_files(&staged_exe3, install3.path(), app_ver).unwrap();
        assert_eq!(
            std::fs::read_to_string(target3.join("ui/app.luau")).unwrap(),
            "return { apply_retry = 'orig' }"
        );
        assert_eq!(
            std::fs::read_to_string(incoming3.join("ui/app.luau")).unwrap(),
            "return { apply_retry = 'new' }"
        );
        assert!(!stage3.join(MOVED_VERSION_FILES).exists());
        assert!(!stage3.join(MOVED_BACK_VERSION_FILES).exists());
        assert!(!stage3.join(REPLACED_VERSION_FILES_BACKUP).exists());
        assert!(!stage3.join(MOVED_VERSION_FILES_ORIGIN).exists());
        assert!(!stage3.join(SWAP_TARGET_EXE_FILE).exists());
        assert!(!stage3.join(COMMITTED_VERSION_FILES).exists());
    }

    #[test]
    fn round26_two_stage_same_version_supersede_and_post_publish_flush_failure() {
        use std::os::windows::io::AsHandle as _;

        let app_ver = super::super::app_version();

        // 1. Finding #1 (P1): Stage A performs a same-version replacement and
        //    swaps `zeron.exe`, then its `COMMITTED_VERSION_FILES` write fails
        //    (leaving A's `MOVED_VERSION_FILES`, `REPLACED_VERSION_FILES_BACKUP`,
        //    and `SWAP_TARGET_EXE_FILE` on disk). Stage B then installs a NEWER
        //    build of the SAME version with DIFFERENT resources and runs
        //    post-apply `cleanup_installation_directory`.
        //    Stage B MUST settle Stage A while live `zeron.exe` still matches
        //    Stage A's `WinFileId`, so Stage B's post-apply cleanup NEVER moves
        //    Stage B's live resources into Stage A or restores Stage A's old
        //    backup under Stage B's executable!
        let install = tempfile::tempdir().unwrap();
        let installed_exe = install.path().join("zeron.exe");
        std::fs::write(&installed_exe, b"orig-exe-v0").unwrap();
        let target = version_files(install.path(), app_ver);
        write_complete_windows_pkg_for_test(&target, app_ver);
        std::fs::write(target.join("ui/app.luau"), "return { build = 'orig-v0' }").unwrap();

        let stage_a = install.path().join(".zeron-update-r26-stage-a");
        let staged_exe_a = stage_a.join("zeron.exe");
        let incoming_a = stage_a.join(PACKAGE).join(BETA).join(app_ver);
        write_complete_windows_pkg_for_test(&incoming_a, app_ver);
        std::fs::write(incoming_a.join("ui/app.luau"), "return { build = 'stage-a' }").unwrap();
        std::fs::write(&staged_exe_a, b"stage-a-exe").unwrap();
        std::fs::write(
            stage_a.join("sha256"),
            format!("{:x}", Sha256::digest(b"stage-a-exe")),
        )
        .unwrap();
        std::fs::write(stage_a.join("version"), app_ver).unwrap();
        std::fs::write(
            stage_a.join(super::super::WINDOWS_STAGE_KIND_FILE),
            super::super::WindowsStageKind::Packaged.as_str(),
        )
        .unwrap();

        // Simulate Stage A swapping its executable and then failing to write
        // `COMMITTED_VERSION_FILES` (blocked by a directory at that path after
        // swap via hook).
        let (dir_h_a, stage_h_a) =
            win_nofollow_rename::open_stage_handles(&staged_exe_a, install.path()).unwrap();
        let mut verified_a =
            verify_staged_exe_in_handle_read_locked_strict(stage_h_a.as_handle()).unwrap();
        let err_a = install_version_files_and_swap_verified_with_hooks(
            &staged_exe_a,
            install.path(),
            dir_h_a.as_handle(),
            "zeron.exe",
            app_ver,
            true,
            &mut verified_a.file,
            &verified_a.sha256,
            || {
                std::fs::create_dir(stage_a.join(COMMITTED_VERSION_FILES))?;
                Ok(())
            },
        );
        assert!(err_a.is_err());
        drop(verified_a);
        drop(stage_h_a);
        drop(dir_h_a);
        std::fs::remove_dir(stage_a.join(COMMITTED_VERSION_FILES)).unwrap();
        assert_eq!(std::fs::read(&installed_exe).unwrap(), b"stage-a-exe");
        assert_eq!(
            std::fs::read_to_string(target.join("ui/app.luau")).unwrap(),
            "return { build = 'stage-a' }"
        );
        assert!(stage_a.join(MOVED_VERSION_FILES).is_file());
        assert!(stage_a.join(REPLACED_VERSION_FILES_BACKUP).is_file());
        assert!(stage_a.join(SWAP_TARGET_EXE_FILE).is_file());
        assert!(!incoming_a.exists());

        // Now Stage B installs a newer build of the SAME version with DIFFERENT
        // resources and a different executable.
        let stage_b = install.path().join(".zeron-update-r26-stage-b");
        let staged_exe_b = stage_b.join("zeron.exe");
        let incoming_b = stage_b.join(PACKAGE).join(BETA).join(app_ver);
        write_complete_windows_pkg_for_test(&incoming_b, app_ver);
        std::fs::write(incoming_b.join("ui/app.luau"), "return { build = 'stage-b' }").unwrap();
        std::fs::write(&staged_exe_b, b"stage-b-exe").unwrap();
        std::fs::write(
            stage_b.join("sha256"),
            format!("{:x}", Sha256::digest(b"stage-b-exe")),
        )
        .unwrap();
        std::fs::write(stage_b.join("version"), app_ver).unwrap();
        std::fs::write(
            stage_b.join(super::super::WINDOWS_STAGE_KIND_FILE),
            super::super::WindowsStageKind::Packaged.as_str(),
        )
        .unwrap();

        install_version_files_and_swap(
            &staged_exe_b,
            install.path(),
            &installed_exe,
            app_ver,
            true,
        )
        .unwrap();
        // Run post-apply cleanup just as `apply_locked` does after swapping B!
        cleanup_installation_directory(install.path(), Some(app_ver));

        assert_eq!(
            std::fs::read(&installed_exe).unwrap(),
            b"stage-b-exe",
            "Stage B's executable must remain installed"
        );
        assert_eq!(
            std::fs::read_to_string(target.join("ui/app.luau")).unwrap(),
            "return { build = 'stage-b' }",
            "older Stage A MUST NOT roll back Stage B's live resources or restore Stage A's backup under Stage B's executable"
        );
        assert!(!incoming_a.exists());
        assert!(!stage_a.join(MOVED_VERSION_FILES).exists());
        assert!(!stage_a.join(REPLACED_VERSION_FILES_BACKUP).exists());
        assert!(!stage_a.join(SWAP_TARGET_EXE_FILE).exists());
        assert!(!stage_b.join(MOVED_VERSION_FILES).exists());
        assert!(!stage_b.join(REPLACED_VERSION_FILES_BACKUP).exists());

        // 2. Finding #2 (P1): Inject a second-flush failure AFTER
        //    `COMMITTED_VERSION_FILES` has already been renamed into place in
        //    `install_and_verify_staged_version_files_and_cleanup_with_hooks`.
        //    The caller MUST treat this as `PublishedFlushFailed` (NOT rolling
        //    back while `COMMITTED_VERSION_FILES` is visible on disk!), keeping
        //    verified resources and markers intact so startup recovery agrees
        //    on the committed decision.
        let install2 = tempfile::tempdir().unwrap();
        let target2 = version_files(install2.path(), app_ver);
        write_complete_windows_pkg_for_test(&target2, app_ver);
        std::fs::write(target2.join("ui/app.luau"), "return { state = 'orig-2' }").unwrap();

        let stage2 = install2.path().join(".zeron-update-r26-post-publish-flush");
        let staged_exe2 = stage2.join("zeron.exe");
        let incoming2 = stage2.join(PACKAGE).join(BETA).join(app_ver);
        write_complete_windows_pkg_for_test(&incoming2, app_ver);
        std::fs::write(incoming2.join("ui/app.luau"), "return { state = 'new-2' }").unwrap();
        std::fs::write(&staged_exe2, b"r26-flush-exe").unwrap();
        std::fs::write(
            stage2.join("sha256"),
            format!("{:x}", Sha256::digest(b"r26-flush-exe")),
        )
        .unwrap();
        std::fs::write(stage2.join("version"), app_ver).unwrap();

        let flush_err = install_and_verify_staged_version_files_and_cleanup_with_hooks(
            &staged_exe2,
            install2.path(),
            app_ver,
            || {},
            |_file| Err(std::io::Error::other("injected post-rename flush failure")),
        );
        assert!(flush_err.is_err());
        // `COMMITTED_VERSION_FILES` is visible on disk -> NO rollback occurred!
        assert!(stage2.join(COMMITTED_VERSION_FILES).is_file());
        assert!(stage2.join(MOVED_VERSION_FILES).is_file());
        assert!(stage2.join(REPLACED_VERSION_FILES_BACKUP).is_file());
        assert!(!incoming2.exists(), "must NOT roll back after commit marker was published");
        assert_eq!(
            std::fs::read_to_string(target2.join("ui/app.luau")).unwrap(),
            "return { state = 'new-2' }",
            "verified new resources must stay in place when commit marker is visible"
        );
        // Defense in depth: even calling `restore_staged_version_files` directly
        // while `COMMITTED_VERSION_FILES` is visible MUST refuse to roll back!
        assert!(
            !restore_staged_version_files(&staged_exe2, install2.path(), app_ver),
            "restore_staged_version_files must refuse to roll back while COMMITTED_VERSION_FILES is visible"
        );
        assert_eq!(
            std::fs::read_to_string(target2.join("ui/app.luau")).unwrap(),
            "return { state = 'new-2' }"
        );
        // Startup cleanup agrees with the published commit marker, keeps new
        // resources, clears markers, and sweeps the obsolete backup!
        cleanup_installation_directory(install2.path(), Some(app_ver));
        assert_eq!(
            std::fs::read_to_string(target2.join("ui/app.luau")).unwrap(),
            "return { state = 'new-2' }"
        );
        assert!(!stage2.join(COMMITTED_VERSION_FILES).exists());
        assert!(!stage2.join(MOVED_VERSION_FILES).exists());
        assert!(!stage2.join(REPLACED_VERSION_FILES_BACKUP).exists());

        // Defense in depth: if an interrupted process somehow left
        // `COMMITTED_VERSION_FILES` visible while `beta\<app_ver>` is MISSING
        // and only the backup exists, startup cleanup MUST NOT discard the only
        // installed-resource backup — it must restore `aside -> beta\<app_ver>`!
        let install3 = tempfile::tempdir().unwrap();
        let target3 = version_files(install3.path(), app_ver);
        write_complete_windows_pkg_for_test(&target3, app_ver);
        std::fs::write(target3.join("ui/app.luau"), "return { state = 'only-backup' }").unwrap();
        let stage3 = install3.path().join(".zeron-update-r26-missing-target");
        let staged_exe3 = stage3.join("zeron.exe");
        let incoming3 = stage3.join(PACKAGE).join(BETA).join(app_ver);
        write_complete_windows_pkg_for_test(&incoming3, app_ver);
        std::fs::write(incoming3.join("ui/app.luau"), "return { state = 'staged-3' }").unwrap();
        std::fs::write(&staged_exe3, b"r26-exe-3").unwrap();
        std::fs::write(
            stage3.join("sha256"),
            format!("{:x}", Sha256::digest(b"r26-exe-3")),
        )
        .unwrap();
        std::fs::write(stage3.join("version"), app_ver).unwrap();
        assert_eq!(
            install_version_files(&staged_exe3, install3.path(), app_ver).unwrap(),
            InstalledVersionFiles::MovedFromStage
        );
        // Simulate Phase 1 moving `target3` back to `incoming3` and crashing
        // BEFORE Phase 2 while a stale `COMMITTED_VERSION_FILES` is on disk.
        std::fs::rename(&target3, &incoming3).unwrap();
        write_durable_file(&stage3.join(COMMITTED_VERSION_FILES), app_ver.as_bytes()).unwrap();
        cleanup_installation_directory(install3.path(), Some(app_ver));
        assert_eq!(
            std::fs::read_to_string(target3.join("ui/app.luau")).unwrap(),
            "return { state = 'only-backup' }",
            "when beta\\<version> is absent, recovery must restore the backup rather than discarding it"
        );
    }
}
