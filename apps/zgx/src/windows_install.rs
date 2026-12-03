//! A Windows install the old Zeron's updater left as this `zeron.exe` alone.
//!
//! Zeron before this app was one self-contained `zeron.exe`, and its updater
//! (still running on every PC that hasn't updated) installs a release by
//! swapping that one file (`zeron-<version>-windows-<arch>.exe`). This app
//! also needs its version's folder beside it (`beta\<version>\`: scripts,
//! plugins, the engine). So before anything else, a `zeron.exe` that finds
//! its folder missing brings it in from the release feed, as an update would
//! (crates/update `windows::complete_install`), whether it was started as the
//! app, relaunched by the update (`--wait-for-exit`), or started as
//! `zeron.exe engine` by the old engine restarting into the new version, or
//! as an update's trial, run from where the update staged it in place of the
//! installation (`ZERON_INSTALLED_AT`, as an engine on another device asked).
//!
//! On failure nothing has changed. A window launch says so and offers to try
//! again; any other command prints why and exits, and the next start retries.

use std::path::{Path, PathBuf};

use zeron_update::windows::{self, Completion};

use crate::about::APP_VERSION;

/// Why this launch can't go on, as `main`'s error: said as written
/// ("Error: …"), exit status 1.
pub struct Failed(String);

impl std::fmt::Debug for Failed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::fmt::Display for Failed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Failed {}

/// Complete this installation if it needs it; returns once this process may
/// go on, yielding the verified `beta\<APP_VERSION>` directory when already
/// complete or freshly installed so startup derives both the engine helper and
/// bundled UI paths without walking/hashing the package a second time.
/// Exits instead when the newer `zeron.exe` the feed had by then ran
/// in its place; fails when the person gives up (or isn't asked: a command).
pub fn complete_if_needed(argv: &[String]) -> Result<Option<PathBuf>, Failed> {
    windows::set_packaged();
    // Answered without the folder: the old updater checks a staged copy so.
    if crate::is_metadata_cli_command(argv) {
        return Ok(None);
    }
    let Ok(exe) = std::env::current_exe() else {
        return Ok(None);
    };
    let Some(directory) = windows::install_directory_for(&exe, Some(APP_VERSION)) else {
        return Ok(None);
    };
    let version_dir = directory.join("beta").join(APP_VERSION);
    if zeron_update::windows_version_files_complete(&version_dir) {
        return Ok(Some(version_dir));
    }
    if !windows::is_managed(&directory.join("zeron.exe")) {
        return Ok(None);
    }
    // A window launch: nothing, a link, or the update's relaunch.
    let window = argv
        .get(1)
        .is_none_or(|arg| arg.starts_with("--") || arg.starts_with("zeron:"));
    loop {
        match complete(&directory) {
            Ok(Completion::Complete | Completion::Installed) => return Ok(Some(version_dir)),
            Ok(Completion::Updated(version)) => {
                return Err(run_installed(&directory, &argv[1..], &version));
            }
            Err(error) => {
                if !window || !ask_to_retry(&error) {
                    return Err(Failed(format!("Zeron couldn't finish installing this update: {error}")));
                }
            }
        }
    }
}

/// The error in words, its causes included.
fn complete(directory: &Path) -> Result<Completion, String> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| error.to_string())?;
    runtime
        .block_on(windows::complete_install(zeron_cli::DEFAULT_EDGE_URL, directory, APP_VERSION))
        .map_err(|error| format!("{error:#}"))
}

/// The feed had a newer release, now installed as `zeron.exe`: it runs this
/// launch instead, and its exit is this one's. Returns only when it
/// couldn't start.
fn run_installed(directory: &Path, args: &[String], version: &str) -> Failed {
    let installed = directory.join("zeron.exe");
    match std::process::Command::new(&installed).args(args).status() {
        Ok(status) => std::process::exit(status.code().unwrap_or(1)),
        Err(error) => Failed(format!("Zeron {version} is installed, but couldn't start: {error}")),
    }
}

/// Retry or Cancel, in a dialog of the system's own (this app's window
/// can't open without the files it's missing).
fn ask_to_retry(error: &str) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        IDRETRY, MB_ICONERROR, MB_RETRYCANCEL, MB_SETFOREGROUND, MessageBoxW,
    };
    let text = format!(
        "Zeron couldn't finish installing its update.\n\n{error}\n\nCheck your internet connection and choose Retry. Nothing was removed: if you cancel, Zeron tries again the next time it opens."
    );
    let wide = |s: &str| s.encode_utf16().chain(std::iter::once(0)).collect::<Vec<u16>>();
    let (text, caption) = (wide(&text), wide("Zeron"));
    // SAFETY: both are NUL-terminated UTF-16 strings that outlive the call.
    let answer = unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            text.as_ptr(),
            caption.as_ptr(),
            MB_RETRYCANCEL | MB_ICONERROR | MB_SETFOREGROUND,
        )
    };
    answer == IDRETRY
}

/// Show a fatal missing-files dialog when a packaged Windows executable is
/// launched without its `beta\<version>\ui` folder (e.g. a standalone `.exe`
/// or `zeron.exe` run directly from inside an unextracted ZIP).
pub fn show_missing_files(message: &str) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        MB_ICONERROR, MB_OK, MB_SETFOREGROUND, MessageBoxW,
    };
    let wide = |s: &str| s.encode_utf16().chain(std::iter::once(0)).collect::<Vec<u16>>();
    let (text, caption) = (wide(message), wide("Zeron"));
    // SAFETY: both are NUL-terminated UTF-16 strings that outlive the call.
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            text.as_ptr(),
            caption.as_ptr(),
            MB_OK | MB_ICONERROR | MB_SETFOREGROUND,
        );
    }
}
