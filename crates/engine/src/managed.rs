use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use zeron_rpc::{RpcError, RpcReply, RpcService, methods};

use crate::{Engine, EngineConfig, InstanceLock, WorkspaceScope, deferred, desktop_notify};

pub use zeron_launch::{
    APP_ENV, ENGINE_EXECUTABLES, ENGINE_SUBCOMMAND, MANAGED_ENV, app_path, engine_command,
    reap, spawn_detached,
};

const HANDOFF: Duration = Duration::from_secs(60);

pub fn launch(config: &EngineConfig, app_exe: &Path) -> std::io::Result<Child> {
    zeron_launch::launch(
        &zeron_launch::LaunchConfig {
            data_dir: config.data_dir.clone(),
            ipc_port: config.ipc_port,
            edge_url: config.edge_url.clone(),
            workos_client_id: config.workos_client_id.clone(),
            edge_token: config.edge_token.clone(),
            org_id: config.org_id.clone(),
            idle_exit_secs: config.idle_exit_secs,
        },
        app_exe,
    )
}

struct ManagedRpc {
    inner: Arc<dyn RpcService>,
    stop_tx: tokio::sync::mpsc::UnboundedSender<()>,
    data_dir: PathBuf,
    runtime: Arc<tokio::sync::Mutex<Option<crate::EngineRuntime>>>,
    quit: crate::keep_running::QuitWhenIdle,
    activity: Arc<zeron_rpc::IpcActivity>,
}

impl ManagedRpc {
    async fn sessions(&self) -> Option<crate::sessions::SessionsEngine> {
        self.runtime
            .lock()
            .await
            .as_ref()
            .map(|runtime| runtime.core().sessions.clone())
    }

    async fn doc_host(&self) -> Option<crate::doc_host::DocHost> {
        self.runtime
            .lock()
            .await
            .as_ref()
            .map(|runtime| runtime.core().doc_host.clone())
    }
}

#[async_trait]
impl RpcService for ManagedRpc {
    async fn handle(&self, method: &str, params: serde_json::Value) -> Result<RpcReply, RpcError> {
        use crate::keep_running as keep;
        if zeron_rpc::caller().is_local() {
            self.activity.note_activity();
            if !matches!(method, methods::APP_QUITTING | methods::QUIT_CHECK)
                && self.quit.disarm()
            {
                tracing::info!(method, "the app is back: the engine keeps running");
            }
        }
        match method {
            methods::STOP_ENGINE => {
                let stop_tx = self.stop_tx.clone();
                tokio::spawn(async move {
                    tokio::time::sleep(Duration::from_millis(500)).await;
                    let _ = stop_tx.send(());
                });
                RpcReply::value(&serde_json::json!({ "ok": true }))
            }
            methods::GET_BACKGROUND_SETTINGS => RpcReply::value(&keep::load(&self.data_dir)),
            methods::SET_BACKGROUND_SETTINGS => {
                let settings: keep::BackgroundSettings = serde_json::from_value(params)
                    .map_err(|err| RpcError::BadParams(err.to_string()))?;
                keep::save(&self.data_dir, &settings)
                    .map_err(|err| RpcError::Failed(format!("couldn't save: {err}")))?;
                RpcReply::value(&settings)
            }
            methods::QUIT_CHECK => {
                let working = match self.sessions().await {
                    Some(sessions) => sessions.chats_with_work().len(),
                    None => 0,
                };
                RpcReply::value(&keep::QuitCheck {
                    keep_running: keep::load(&self.data_dir).keep_running_after_quit,
                    working,
                })
            }
            methods::APP_QUITTING => {
                let stop_work = params
                    .get("stopWork")
                    .and_then(serde_json::Value::as_bool)
                    .unwrap_or(false);
                let mut stopped = 0;
                if stop_work
                    && let (Some(sessions), Some(doc_host)) = (self.sessions().await, self.doc_host().await)
                {
                    for chat in sessions.chats_with_work() {
                        match doc_host.queue_command(
                            &chat,
                            zeron_doc::SessionCommandPayload::Interrupt {},
                        ) {
                            Ok(_) => stopped += 1,
                            Err(err) => tracing::warn!(chat, error = %err, "couldn't stop a chat as the app quit"),
                        }
                    }
                }
                if let Some(sessions) = self.sessions().await {
                    tokio::spawn(async move { sessions.warm_stop_all().await });
                }
                tracing::info!(stop_work, stopped, "the app quit: stopping once nothing is pending");
                self.quit.arm();
                RpcReply::value(&serde_json::json!({ "ok": true, "stopped": stopped }))
            }
            _ => self.inner.handle(method, params).await,
        }
    }
}

async fn stop_after_quit(
    runtime: Arc<tokio::sync::Mutex<Option<crate::EngineRuntime>>>,
    quit: crate::keep_running::QuitWhenIdle,
) {
    let sessions = loop {
        if let Some(runtime) = runtime.lock().await.as_ref() {
            break Some(runtime.core().sessions.clone());
        }
        if quit.armed() {
            break None;
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    };
    crate::keep_running::wait_until_idle_after_quit(quit, move || {
        sessions
            .as_ref()
            .map_or(0, crate::keep_running::pending)
    })
    .await;
}

pub(crate) async fn acquire_lock(data_dir: &Path) -> anyhow::Result<InstanceLock> {
    std::fs::create_dir_all(data_dir)?;
    let deadline = std::time::Instant::now() + HANDOFF;
    loop {
        match InstanceLock::acquire(data_dir) {
            Ok(lock) => return Ok(lock),
            Err(err) if std::time::Instant::now() >= deadline => return Err(err.into()),
            Err(_) => tokio::time::sleep(Duration::from_millis(250)).await,
        }
    }
}

fn installed_executable(exe: &Path, install: &zeron_update::InstallKind) -> PathBuf {
    let name = exe.file_name().unwrap_or_default();
    match install {
        zeron_update::InstallKind::Managed { app_root } => app_root.join("current").join(name),
        zeron_update::InstallKind::MacApp { bundle } => {
            bundle.join("Contents").join("MacOS").join(name)
        }
        #[cfg(windows)]
        zeron_update::InstallKind::WindowsPortable { directory } => directory.join("zeron.exe"),
        _ => exe.to_path_buf(),
    }
}

pub(crate) fn mcp_executable() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let raw = exe.to_string_lossy();
    let deleted = raw.ends_with(" (deleted)");
    let exe = match raw.strip_suffix(" (deleted)") {
        Some(path) => PathBuf::from(path),
        None => exe.clone(),
    };
    if !deleted && exe.exists() {
        return Some(exe);
    }
    let installed = installed_executable(&exe, &zeron_update::detect_install());
    tracing::info!(stale = %exe.display(), installed = %installed.display(), "this engine's image moved; agents launch the installed Zeron MCP");
    installed.exists().then_some(installed)
}

#[cfg(unix)]
const UNIX_SHIM_HEADER: &str = "#!/bin/sh\n# zeron-managed-cli-shim\n";
#[cfg(any(windows, test))]
const WINDOWS_CMD_HEADER: &str = "@echo off\r\n@rem zeron-managed-cli-shim\r\n";
#[cfg(any(windows, test))]
const WINDOWS_EXE_MARKER_HEADER: &str = "zeron-managed-exe-v2\n";
#[cfg(any(windows, test))]
const WINDOWS_EXE_MARKER_V1_HEADER: &str = "zeron-managed-exe-v1\n";

pub(crate) fn ensure_cli_shim(data_dir: &Path) -> Option<PathBuf> {
    let exe = mcp_executable()?;
    install_cli_shim_for(data_dir, &exe)
}

fn install_cli_shim_for(data_dir: &Path, exe: &Path) -> Option<PathBuf> {
    let bin_dir = data_dir.join("cli-shim");
    match std::fs::symlink_metadata(&bin_dir) {
        Ok(meta) => {
            if meta.file_type().is_symlink() || !meta.file_type().is_dir() {
                tracing::warn!(
                    dir = %bin_dir.display(),
                    "refusing to install Zeron CLI shim: destination dir is not a real directory"
                );
                return None;
            }
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                let mut builder = std::fs::DirBuilder::new();
                builder.recursive(true).mode(0o700);
                if let Err(err) = builder.create(&bin_dir) {
                    tracing::warn!(dir = %bin_dir.display(), error = %err, "could not create Zeron CLI shim dir");
                    return None;
                }
            }
            #[cfg(not(unix))]
            {
                if let Err(err) = std::fs::create_dir_all(&bin_dir) {
                    tracing::warn!(dir = %bin_dir.display(), error = %err, "could not create Zeron CLI shim dir");
                    return None;
                }
            }
        }
        Err(err) => {
            tracing::warn!(dir = %bin_dir.display(), error = %err, "could not inspect Zeron CLI shim dir");
            return None;
        }
    }

    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};

        let _install_lock = acquire_shim_install_lock(&bin_dir)?;

        let exe_str = exe.to_str()?;
        if exe_str.contains('\0') {
            tracing::warn!("refusing to install Zeron CLI shim for path containing NUL");
            return None;
        }
        let escaped = exe_str.replace('\'', "'\\''");
        let content = format!("{UNIX_SHIM_HEADER}exec '{escaped}' \"$@\"\n");
        let shim = bin_dir.join("zeron");

        match std::fs::symlink_metadata(&shim) {
            Ok(meta) => {
                if !meta.file_type().is_file() {
                    tracing::warn!(
                        path = %shim.display(),
                        "refusing to overwrite non-regular file at Zeron CLI shim path"
                    );
                    return None;
                }
                let existing = match std::fs::read_to_string(&shim) {
                    Ok(s) => s,
                    Err(err) => {
                        tracing::warn!(path = %shim.display(), error = %err, "refusing to overwrite unreadable Zeron CLI shim");
                        return None;
                    }
                };
                if !existing.starts_with(UNIX_SHIM_HEADER) {
                    tracing::warn!(
                        path = %shim.display(),
                        "refusing to overwrite unrecognized file at Zeron CLI shim path"
                    );
                    return None;
                }
                if existing == content {
                    let _ = std::fs::set_permissions(&shim, std::fs::Permissions::from_mode(0o700));
                    return Some(bin_dir);
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => {
                tracing::warn!(path = %shim.display(), error = %err, "could not inspect Zeron CLI shim");
                return None;
            }
        }

        let nonce = uuid::Uuid::new_v4().simple();
        let tmp = bin_dir.join(format!(".zeron-shim-{}-{nonce}.tmp", std::process::id()));
        let mut file = match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o700)
            .open(&tmp)
        {
            Ok(f) => f,
            Err(err) => {
                tracing::warn!(error = %err, "could not create Zeron CLI shim temp file");
                return None;
            }
        };
        if let Err(err) = file.write_all(content.as_bytes()).and_then(|()| file.sync_all()) {
            drop(file);
            let _ = std::fs::remove_file(&tmp);
            tracing::warn!(error = %err, "could not write Zeron CLI shim");
            return None;
        }
        drop(file);
        if let Err(err) = std::fs::rename(&tmp, &shim) {
            let _ = std::fs::remove_file(&tmp);
            tracing::warn!(error = %err, "could not install Zeron CLI shim");
            return None;
        }
    }

    #[cfg(windows)]
    {
        let is_real_zeron_exe = exe
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| {
                matches!(
                    n.to_ascii_lowercase().as_str(),
                    "zeron.exe" | "zeron-engine.exe" | "zeron engine.exe"
                )
            });
        if !install_windows_cli_shim(&bin_dir, exe, is_real_zeron_exe) {
            return None;
        }
    }

    Some(bin_dir)
}

fn acquire_shim_install_lock(bin_dir: &Path) -> Option<std::fs::File> {
    let lock_path = bin_dir.join(".zeron-shim.lock");
    match std::fs::symlink_metadata(&lock_path) {
        Ok(meta) if !meta.file_type().is_file() => {
            tracing::warn!(
                path = %lock_path.display(),
                "refusing to lock non-regular Zeron CLI shim lock path"
            );
            return None;
        }
        Err(err) if err.kind() != std::io::ErrorKind::NotFound => {
            tracing::warn!(path = %lock_path.display(), error = %err, "could not inspect Zeron CLI shim lock");
            return None;
        }
        _ => {}
    }
    let mut opts = std::fs::OpenOptions::new();
    opts.read(true).write(true).create(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        opts.custom_flags(libc::O_NOFOLLOW).mode(0o600);
    }
    let file = match opts.open(&lock_path) {
        Ok(f) => f,
        Err(err) => {
            tracing::warn!(path = %lock_path.display(), error = %err, "could not open Zeron CLI shim lock");
            return None;
        }
    };
    if let Err(err) = file.lock() {
        tracing::warn!(path = %lock_path.display(), error = %err, "could not acquire Zeron CLI shim lock");
        return None;
    }
    Some(file)
}

#[cfg(any(windows, test))]
enum ExistingWindowsExe {
    Missing,
    Managed {
        file: std::fs::File,
        sha256: String,
        already_current: bool,
    },
    Unrecognized,
}

#[cfg(any(windows, test))]
enum ExistingWindowsCmd {
    Missing,
    Managed {
        file: std::fs::File,
        content: String,
    },
    Unrecognized,
}

#[cfg(any(windows, test))]
fn open_regular_for_verify(path: &Path, for_delete: bool) -> std::io::Result<std::fs::File> {
    let meta = std::fs::symlink_metadata(path)?;
    if !meta.file_type().is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "destination is not a regular file",
        ));
    }
    let mut opts = std::fs::OpenOptions::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        let _ = for_delete;
        opts.read(true).custom_flags(libc::O_NOFOLLOW);
        let file = opts.open(path)?;
        if !file.metadata()?.file_type().is_file() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "opened handle is not a regular file",
            ));
        }
        Ok(file)
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt as _;
        const FILE_READ_DATA: u32 = 0x0001;
        const FILE_READ_ATTRIBUTES: u32 = 0x0080;
        const DELETE: u32 = 0x0001_0000;
        const FILE_SHARE_READ: u32 = 0x0000_0001;
        const FILE_SHARE_DELETE: u32 = 0x0000_0004;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x0010;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;

        let access = if for_delete {
            FILE_READ_DATA | FILE_READ_ATTRIBUTES | DELETE
        } else {
            FILE_READ_DATA | FILE_READ_ATTRIBUTES
        };
        opts.access_mode(access)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
        let file = opts.open(path)?;
        let attrs = win_file_basic_attributes(&file).ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "could not query file attributes",
            )
        })?;
        if (attrs & (FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT)) != 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "opened handle is a directory or reparse point",
            ));
        }
        Ok(file)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = for_delete;
        opts.read(true).open(path)
    }
}

#[cfg(any(windows, test))]
fn hash_open_file_sha256_hex(file: &mut std::fs::File) -> Option<String> {
    use std::fmt::Write as _;
    use std::io::{Read as _, Seek as _, SeekFrom};
    file.seek(SeekFrom::Start(0)).ok()?;
    let mut ctx = ring::digest::Context::new(&ring::digest::SHA256);
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf).ok()?;
        if n == 0 {
            break;
        }
        ctx.update(&buf[..n]);
    }
    let digest = ctx.finish();
    let mut hex = String::with_capacity(digest.as_ref().len() * 2);
    for b in digest.as_ref() {
        let _ = write!(&mut hex, "{b:02x}");
    }
    Some(hex)
}

#[cfg(any(windows, test))]
fn inspect_windows_cmd_shim(cmd_shim: &Path) -> ExistingWindowsCmd {
    use std::io::Read as _;
    let mut file = match open_regular_for_verify(cmd_shim, true) {
        Ok(f) => f,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return ExistingWindowsCmd::Missing;
        }
        Err(_) => return ExistingWindowsCmd::Unrecognized,
    };
    let mut content = String::new();
    match file.read_to_string(&mut content) {
        Ok(_) if content.starts_with(WINDOWS_CMD_HEADER) => {
            ExistingWindowsCmd::Managed { file, content }
        }
        _ => ExistingWindowsCmd::Unrecognized,
    }
}

#[cfg(any(windows, test))]
fn file_sha256_hex(path: &Path) -> Option<String> {
    let mut file = open_regular_for_verify(path, false).ok()?;
    hash_open_file_sha256_hex(&mut file)
}

#[cfg(any(windows, test))]
enum WindowsExeMarker {
    V2 {
        sha256: String,
        previous_sha256: Option<String>,
    },
    V1 {
        target: String,
    },
}

#[cfg(windows)]
mod win_handle_ops {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt as _;
    use std::os::windows::io::AsRawHandle as _;
    use std::path::Path;

    const FILE_BASIC_INFO_CLASS: u32 = 0;
    const FILE_RENAME_INFO_CLASS: u32 = 3;
    const FILE_DISPOSITION_INFO_CLASS: u32 = 4;
    const FILE_ID_INFO_CLASS: u32 = 18;
    const FILE_DISPOSITION_INFO_EX_CLASS: u32 = 21;

    const FILE_DISPOSITION_DELETE: u32 = 0x0000_0001;
    const FILE_DISPOSITION_POSIX_SEMANTICS: u32 = 0x0000_0002;

    #[repr(C)]
    struct FileBasicInfo {
        creation_time: i64,
        last_access_time: i64,
        last_write_time: i64,
        change_time: i64,
        file_attributes: u32,
        _pad: u32,
    }
    const _: () = assert!(std::mem::size_of::<FileBasicInfo>() == 40);

    #[repr(C)]
    struct FileIdInfo {
        volume_serial_number: u64,
        file_id: [u8; 16],
    }
    const _: () = assert!(std::mem::size_of::<FileIdInfo>() == 24);

    #[repr(C)]
    struct FileDispositionInfo {
        delete_file: u8,
    }

    #[repr(C)]
    struct FileDispositionInfoEx {
        flags: u32,
    }

    #[repr(C)]
    struct FileRenameInfoHeader {
        flags: u32,
        root_directory: *mut c_void,
        file_name_length: u32,
        file_name: [u16; 1],
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetFileInformationByHandleEx(
            h_file: *mut c_void,
            file_information_class: u32,
            lp_file_information: *mut c_void,
            dw_buffer_size: u32,
        ) -> i32;
        fn SetFileInformationByHandle(
            h_file: *mut c_void,
            file_information_class: u32,
            lp_file_information: *mut c_void,
            dw_buffer_size: u32,
        ) -> i32;
    }

    pub(super) fn file_basic_attributes(file: &std::fs::File) -> Option<u32> {
        let mut info = FileBasicInfo {
            creation_time: 0,
            last_access_time: 0,
            last_write_time: 0,
            change_time: 0,
            file_attributes: 0,
            _pad: 0,
        };
        let ok = unsafe {
            GetFileInformationByHandleEx(
                file.as_raw_handle(),
                FILE_BASIC_INFO_CLASS,
                (&mut info as *mut FileBasicInfo).cast::<c_void>(),
                std::mem::size_of::<FileBasicInfo>() as u32,
            )
        };
        (ok != 0).then_some(info.file_attributes)
    }

    pub(super) fn file_id_128(file: &std::fs::File) -> Option<(u64, [u8; 16])> {
        let mut info = FileIdInfo {
            volume_serial_number: 0,
            file_id: [0u8; 16],
        };
        let ok = unsafe {
            GetFileInformationByHandleEx(
                file.as_raw_handle(),
                FILE_ID_INFO_CLASS,
                (&mut info as *mut FileIdInfo).cast::<c_void>(),
                std::mem::size_of::<FileIdInfo>() as u32,
            )
        };
        if ok == 0 || info.volume_serial_number == 0 || info.file_id == [0u8; 16] {
            return None;
        }
        Some((info.volume_serial_number, info.file_id))
    }

    pub(super) fn dispose_open_handle(file: std::fs::File) -> bool {
        let mut ex = FileDispositionInfoEx {
            flags: FILE_DISPOSITION_DELETE | FILE_DISPOSITION_POSIX_SEMANTICS,
        };
        let ok = unsafe {
            SetFileInformationByHandle(
                file.as_raw_handle(),
                FILE_DISPOSITION_INFO_EX_CLASS,
                (&mut ex as *mut FileDispositionInfoEx).cast::<c_void>(),
                std::mem::size_of::<FileDispositionInfoEx>() as u32,
            )
        };
        if ok != 0 {
            drop(file);
            return true;
        }
        let mut legacy = FileDispositionInfo { delete_file: 1 };
        let ok = unsafe {
            SetFileInformationByHandle(
                file.as_raw_handle(),
                FILE_DISPOSITION_INFO_CLASS,
                (&mut legacy as *mut FileDispositionInfo).cast::<c_void>(),
                std::mem::size_of::<FileDispositionInfo>() as u32,
            )
        };
        drop(file);
        ok != 0
    }

    pub(super) fn rename_open_handle_no_replace(file: &std::fs::File, target: &Path) -> bool {
        let wide: Vec<u16> = target.as_os_str().encode_wide().collect();
        if wide.is_empty() {
            return false;
        }
        let name_offset = std::mem::offset_of!(FileRenameInfoHeader, file_name);
        let Some(name_bytes) = wide.len().checked_mul(std::mem::size_of::<u16>()) else {
            return false;
        };
        let Some(total_bytes) = name_offset
            .checked_add(name_bytes)
            .and_then(|n| n.checked_add(std::mem::size_of::<u16>()))
        else {
            return false;
        };
        let Ok(name_len_u32) = u32::try_from(name_bytes) else {
            return false;
        };
        let Ok(buf_size_u32) = u32::try_from(total_bytes) else {
            return false;
        };
        let words = total_bytes.div_ceil(std::mem::size_of::<usize>());
        let mut storage = vec![0usize; words];
        let base_ptr = storage.as_mut_ptr().cast::<u8>();
        unsafe {
            let hdr = base_ptr.cast::<FileRenameInfoHeader>();
            (*hdr).flags = 0;
            (*hdr).root_directory = std::ptr::null_mut();
            (*hdr).file_name_length = name_len_u32;
            let dst_name = base_ptr.add(name_offset).cast::<u16>();
            std::ptr::copy_nonoverlapping(wide.as_ptr(), dst_name, wide.len());
            *dst_name.add(wide.len()) = 0;
            SetFileInformationByHandle(
                file.as_raw_handle(),
                FILE_RENAME_INFO_CLASS,
                base_ptr.cast::<c_void>(),
                buf_size_u32,
            ) != 0
        }
    }
}

#[cfg(windows)]
fn win_file_basic_attributes(file: &std::fs::File) -> Option<u32> {
    win_handle_ops::file_basic_attributes(file)
}

#[cfg(any(windows, test))]
fn same_open_file_identity(file_a: &std::fs::File, file_b: &std::fs::File) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        let Ok(meta_a) = file_a.metadata() else {
            return false;
        };
        let Ok(meta_b) = file_b.metadata() else {
            return false;
        };
        meta_a.file_type().is_file()
            && meta_b.file_type().is_file()
            && meta_a.dev() == meta_b.dev()
            && meta_a.ino() == meta_b.ino()
    }
    #[cfg(windows)]
    {
        match (
            win_handle_ops::file_id_128(file_a),
            win_handle_ops::file_id_128(file_b),
        ) {
            (Some(id_a), Some(id_b)) => id_a == id_b,
            _ => false,
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (file_a, file_b);
        false
    }
}

#[cfg(any(windows, test))]
fn same_file_identity(a: &Path, b: &Path) -> bool {
    let Ok(file_a) = open_regular_for_verify(a, false) else {
        return false;
    };
    let Ok(file_b) = open_regular_for_verify(b, false) else {
        return false;
    };
    let same = same_open_file_identity(&file_a, &file_b);
    drop((file_a, file_b));
    same
}

#[cfg(any(windows, test))]
fn remove_verified_handle(file: std::fs::File, expected_path: &Path) -> bool {
    #[cfg(windows)]
    {
        let _ = expected_path;
        win_handle_ops::dispose_open_handle(file)
    }
    #[cfg(not(windows))]
    {
        let Ok(current) = open_regular_for_verify(expected_path, false) else {
            return false;
        };
        if !same_open_file_identity(&file, &current) {
            return false;
        }
        drop((file, current));
        std::fs::remove_file(expected_path).is_ok()
    }
}

#[cfg(any(windows, test))]
fn replace_verified_windows_exe(
    bin_dir: &Path,
    verified_old: std::fs::File,
    new_exe: &Path,
    exe_shim: &Path,
) -> bool {
    #[cfg(windows)]
    {
        let nonce = uuid::Uuid::new_v4().simple();
        let aside = bin_dir.join(format!(".zeron-old-{}-{nonce}.tmp", std::process::id()));
        if !win_handle_ops::rename_open_handle_no_replace(&verified_old, &aside) {
            return false;
        }
        if std::fs::hard_link(new_exe, exe_shim).is_ok() {
            let _ = win_handle_ops::dispose_open_handle(verified_old);
            return true;
        }
        let _ = win_handle_ops::rename_open_handle_no_replace(&verified_old, exe_shim);
        false
    }
    #[cfg(not(windows))]
    {
        let nonce = uuid::Uuid::new_v4().simple();
        let tmp = bin_dir.join(format!(".zeron-exe-{}-{nonce}.tmp", std::process::id()));
        if std::fs::hard_link(new_exe, &tmp).is_err() {
            return false;
        }
        let still_same = open_regular_for_verify(exe_shim, false)
            .is_ok_and(|cur| same_open_file_identity(&verified_old, &cur));
        if !still_same {
            let _ = std::fs::remove_file(&tmp);
            return false;
        }
        let ok = std::fs::rename(&tmp, exe_shim).is_ok();
        if !ok {
            let _ = std::fs::remove_file(&tmp);
        }
        drop(verified_old);
        ok
    }
}

#[cfg(any(windows, test))]
fn write_atomic_no_replace(bin_dir: &Path, prefix: &str, dest: &Path, content: &[u8]) -> bool {
    use std::io::Write;
    let nonce = uuid::Uuid::new_v4().simple();
    let tmp = bin_dir.join(format!("{prefix}-{}-{nonce}.tmp", std::process::id()));
    let mut file = match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp)
    {
        Ok(f) => f,
        Err(_) => return false,
    };
    if file.write_all(content).and_then(|()| file.sync_all()).is_err() {
        drop(file);
        let _ = std::fs::remove_file(&tmp);
        return false;
    }
    drop(file);
    let ok = std::fs::hard_link(&tmp, dest).is_ok();
    let _ = std::fs::remove_file(&tmp);
    ok
}

#[cfg(any(windows, test))]
fn inspect_windows_exe_marker(marker: &Path) -> Option<WindowsExeMarker> {
    let meta = std::fs::symlink_metadata(marker).ok()?;
    if !meta.file_type().is_file() {
        return None;
    }
    let body = std::fs::read_to_string(marker).ok()?;
    if let Some(rest) = body.strip_prefix(WINDOWS_EXE_MARKER_HEADER) {
        let mut sha256: Option<String> = None;
        let mut previous_sha256: Option<String> = None;
        let mut target: Option<String> = None;
        let is_hex64 = |hex: &str| {
            hex.len() == 64 && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        };
        for line in rest.lines() {
            let line = line.trim_end_matches('\r');
            if let Some(hex) = line.strip_prefix("sha256=") {
                if is_hex64(hex) {
                    sha256 = Some(hex.to_owned());
                }
            } else if let Some(hex) = line.strip_prefix("previous_sha256=") {
                if is_hex64(hex) {
                    previous_sha256 = Some(hex.to_owned());
                }
            } else if let Some(t) = line.strip_prefix("target=") {
                let trimmed = t.trim();
                if !trimmed.is_empty() {
                    target = Some(trimmed.to_owned());
                }
            }
        }
        let _target = target?;
        return Some(WindowsExeMarker::V2 {
            sha256: sha256?,
            previous_sha256,
        });
    }
    if let Some(rest) = body.strip_prefix(WINDOWS_EXE_MARKER_V1_HEADER) {
        let target = rest.trim();
        if !target.is_empty() {
            return Some(WindowsExeMarker::V1 {
                target: target.to_owned(),
            });
        }
    }
    None
}

#[cfg(any(windows, test))]
fn inspect_windows_exe_shim(
    exe_shim: &Path,
    marker: &Path,
    current_exe: &Path,
) -> ExistingWindowsExe {
    let mut file = match open_regular_for_verify(exe_shim, true) {
        Ok(f) => f,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return ExistingWindowsExe::Missing;
        }
        Err(_) => return ExistingWindowsExe::Unrecognized,
    };
    let Some(actual_sha256) = hash_open_file_sha256_hex(&mut file) else {
        return ExistingWindowsExe::Unrecognized;
    };
    if let Ok(cur_file) = open_regular_for_verify(current_exe, false)
        && same_open_file_identity(&file, &cur_file)
    {
        return ExistingWindowsExe::Managed {
            file,
            sha256: actual_sha256,
            already_current: true,
        };
    }
    match inspect_windows_exe_marker(marker) {
        Some(WindowsExeMarker::V2 {
            sha256,
            previous_sha256,
            ..
        }) if actual_sha256 == sha256 || previous_sha256.as_deref() == Some(actual_sha256.as_str()) => {
            ExistingWindowsExe::Managed {
                file,
                sha256: actual_sha256,
                already_current: false,
            }
        }
        Some(WindowsExeMarker::V1 { target }) => {
            if let Ok(target_file) = open_regular_for_verify(Path::new(&target), false)
                && same_open_file_identity(&file, &target_file)
            {
                ExistingWindowsExe::Managed {
                    file,
                    sha256: actual_sha256,
                    already_current: false,
                }
            } else {
                ExistingWindowsExe::Unrecognized
            }
        }
        _ => ExistingWindowsExe::Unrecognized,
    }
}

#[cfg(any(windows, test))]
fn write_atomic_regular_file(bin_dir: &Path, prefix: &str, dest: &Path, content: &[u8]) -> bool {
    use std::io::Write;
    let nonce = uuid::Uuid::new_v4().simple();
    let tmp = bin_dir.join(format!("{prefix}-{}-{nonce}.tmp", std::process::id()));
    let mut file = match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp)
    {
        Ok(f) => f,
        Err(err) => {
            tracing::warn!(error = %err, "could not create Zeron CLI shim temp file");
            return false;
        }
    };
    if let Err(err) = file.write_all(content).and_then(|()| file.sync_all()) {
        drop(file);
        let _ = std::fs::remove_file(&tmp);
        tracing::warn!(error = %err, "could not write Zeron CLI shim");
        return false;
    }
    drop(file);
    if let Err(err) = std::fs::rename(&tmp, dest) {
        let _ = std::fs::remove_file(&tmp);
        tracing::warn!(error = %err, "could not install Zeron CLI shim");
        return false;
    }
    true
}

#[cfg(any(windows, test))]
fn install_windows_cli_shim(bin_dir: &Path, exe: &Path, is_real_zeron_exe: bool) -> bool {
    let Some(_install_lock) = acquire_shim_install_lock(bin_dir) else {
        return false;
    };
    let exe_shim = bin_dir.join("zeron.exe");
    let cmd_shim = bin_dir.join("zeron.cmd");
    let marker = bin_dir.join(".zeron-managed-exe");

    let exe_state = inspect_windows_exe_shim(&exe_shim, &marker, exe);
    if matches!(exe_state, ExistingWindowsExe::Unrecognized) {
        tracing::warn!(
            path = %exe_shim.display(),
            "refusing to install Zeron CLI shim: unrecognized zeron.exe would shadow CLI lookup"
        );
        return false;
    }

    if is_real_zeron_exe {
        let marker_safe = match std::fs::symlink_metadata(&marker) {
            Ok(meta) => meta.file_type().is_file(),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => true,
            Err(_) => false,
        };
        if marker_safe
            && let Some(exe_sha256) = file_sha256_hex(exe)
        {
            let final_marker_body = format!(
                "{WINDOWS_EXE_MARKER_HEADER}sha256={exe_sha256}\ntarget={}\n",
                exe.to_string_lossy()
            );
            match exe_state {
                ExistingWindowsExe::Managed {
                    file,
                    already_current: true,
                    ..
                } => {
                    drop(file);
                    if !write_atomic_regular_file(
                        bin_dir,
                        ".zeron-marker",
                        &marker,
                        final_marker_body.as_bytes(),
                    ) {
                        return false;
                    }
                    if let ExistingWindowsCmd::Managed { file: cmd_file, .. } =
                        inspect_windows_cmd_shim(&cmd_shim)
                    {
                        let _ = remove_verified_handle(cmd_file, &cmd_shim);
                    }
                    return true;
                }
                ExistingWindowsExe::Missing => {
                    if !write_atomic_regular_file(
                        bin_dir,
                        ".zeron-marker",
                        &marker,
                        final_marker_body.as_bytes(),
                    ) {
                        tracing::warn!(
                            path = %marker.display(),
                            "could not write Zeron CLI exe identity marker before installing hardlink"
                        );
                        return false;
                    }
                    if std::fs::hard_link(exe, &exe_shim).is_ok() {
                        if let ExistingWindowsCmd::Managed { file: cmd_file, .. } =
                            inspect_windows_cmd_shim(&cmd_shim)
                        {
                            let _ = remove_verified_handle(cmd_file, &cmd_shim);
                        }
                        return true;
                    }
                    let _ = std::fs::remove_file(&marker);
                    if std::fs::symlink_metadata(&exe_shim).is_ok() {
                        return false;
                    }
                }
                ExistingWindowsExe::Managed {
                    file: verified_old,
                    sha256: previous_sha256,
                    already_current: false,
                } => {
                    let staging_marker_body = if previous_sha256 != exe_sha256 {
                        format!(
                            "{WINDOWS_EXE_MARKER_HEADER}sha256={exe_sha256}\nprevious_sha256={previous_sha256}\ntarget={}\n",
                            exe.to_string_lossy()
                        )
                    } else {
                        final_marker_body.clone()
                    };
                    if !write_atomic_regular_file(
                        bin_dir,
                        ".zeron-marker",
                        &marker,
                        staging_marker_body.as_bytes(),
                    ) {
                        tracing::warn!(
                            path = %marker.display(),
                            "could not write Zeron CLI exe identity marker before replacing hardlink"
                        );
                        return false;
                    }
                    if replace_verified_windows_exe(bin_dir, verified_old, exe, &exe_shim) {
                        if staging_marker_body != final_marker_body {
                            let _ = write_atomic_regular_file(
                                bin_dir,
                                ".zeron-marker",
                                &marker,
                                final_marker_body.as_bytes(),
                            );
                        }
                        if let ExistingWindowsCmd::Managed { file: cmd_file, .. } =
                            inspect_windows_cmd_shim(&cmd_shim)
                        {
                            let _ = remove_verified_handle(cmd_file, &cmd_shim);
                        }
                        return true;
                    }
                    let retry_state = inspect_windows_exe_shim(&exe_shim, &marker, exe);
                    return install_windows_cmd_fallback(bin_dir, exe, &exe_shim, &cmd_shim, &marker, retry_state);
                }
                ExistingWindowsExe::Unrecognized => return false,
            }
            return install_windows_cmd_fallback(
                bin_dir,
                exe,
                &exe_shim,
                &cmd_shim,
                &marker,
                ExistingWindowsExe::Missing,
            );
        }
    }

    install_windows_cmd_fallback(bin_dir, exe, &exe_shim, &cmd_shim, &marker, exe_state)
}

#[cfg(any(windows, test))]
fn install_windows_cmd_fallback(
    bin_dir: &Path,
    exe: &Path,
    exe_shim: &Path,
    cmd_shim: &Path,
    marker: &Path,
    exe_state: ExistingWindowsExe,
) -> bool {
    match exe_state {
        ExistingWindowsExe::Unrecognized => return false,
        ExistingWindowsExe::Managed { file, .. } => {
            if !remove_verified_handle(file, exe_shim) {
                tracing::warn!(
                    path = %exe_shim.display(),
                    "could not remove verified managed zeron.exe before .cmd fallback; declining CLI-only"
                );
                return false;
            }
            let _ = std::fs::remove_file(marker);
        }
        ExistingWindowsExe::Missing => {}
    }

    let Some(exe_str) = exe.to_str() else {
        return false;
    };
    if exe_str.contains('\r') || exe_str.contains('\n') || exe_str.contains('"') {
        tracing::warn!("refusing to install Zeron CLI .cmd shim for unsafe executable path");
        return false;
    }
    let content = format!("{WINDOWS_CMD_HEADER}\"{exe_str}\" %*\r\n");
    match inspect_windows_cmd_shim(cmd_shim) {
        ExistingWindowsCmd::Unrecognized => {
            tracing::warn!(
                path = %cmd_shim.display(),
                "refusing to overwrite unrecognized file at Zeron CLI shim path"
            );
            false
        }
        ExistingWindowsCmd::Managed { content: existing, .. } if existing == content => true,
        ExistingWindowsCmd::Missing => {
            write_atomic_no_replace(bin_dir, ".zeron-shim", cmd_shim, content.as_bytes())
        }
        ExistingWindowsCmd::Managed { file: old_cmd, .. } => {
            if !remove_verified_handle(old_cmd, cmd_shim) {
                return false;
            }
            write_atomic_no_replace(bin_dir, ".zeron-shim", cmd_shim, content.as_bytes())
        }
    }
}

fn stop_when_uninstalled(
    runtime: &crate::EngineRuntime,
    stop: tokio::sync::mpsc::UnboundedSender<()>,
) {
    const CHECK: Duration = Duration::from_secs(30);
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let install = zeron_update::detect_install();
    let installed = installed_executable(&exe, &install);
    let sessions = runtime.core().sessions.clone();
    let terminals = runtime.core().terminals.clone();
    let updater = runtime.core().updater();
    let root = install_root(&install, &installed);
    tokio::spawn(async move {
        let (tx, mut changed) = tokio::sync::mpsc::unbounded_channel::<()>();
        let _keep = tx.clone();
        let watched = match root.clone() {
            Some(root) => tokio::task::spawn_blocking(move || {
                let hub = crate::fs_watch::FsWatchHub::global();
                let mut watches = Vec::new();
                for dir in std::iter::once(root.as_path()).chain(root.parent()) {
                    let tx = tx.clone();
                    watches.push(
                        hub.watch(dir, notify::RecursiveMode::NonRecursive, move |_| {
                            let _ = tx.send(());
                        }),
                    );
                }
                watches
            })
            .await
            .unwrap_or_default(),
            None => Vec::new(),
        };
        let live = || !watched.is_empty() && watched.iter().all(crate::fs_watch::FsWatch::is_live);
        let mut told_updater = false;
        loop {
            if installed.exists() || sessions.any_active() || terminals.any_open() {
                if !told_updater && live() {
                    told_updater = true;
                    if let Some(updater) = &updater {
                        updater.follow_installs();
                    }
                }
                let gone = !installed.exists();
                if gone || !live() {
                    tokio::select! {
                        () = tokio::time::sleep_until(zeron_sync::wake::next_beat(CHECK)) => {}
                        event = changed.recv() => if event.is_none() { return },
                    }
                } else if changed.recv().await.is_none() {
                    return;
                }
                while let Ok(Some(())) =
                    tokio::time::timeout(Duration::from_millis(500), changed.recv()).await
                {
                }
                if let Some(updater) = &updater {
                    updater.poke();
                }
                continue;
            }
            tracing::info!(path = %installed.display(), "the app is gone; stopping the background engine");
            let _ = stop.send(());
            return;
        }
    });
}

fn install_root(install: &zeron_update::InstallKind, installed: &Path) -> Option<PathBuf> {
    match install {
        zeron_update::InstallKind::Managed { app_root } => Some(app_root.clone()),
        zeron_update::InstallKind::MacApp { bundle } => Some(bundle.clone()),
        _ => installed.parent().map(Path::to_path_buf),
    }
}

#[cfg(target_os = "macos")]
fn app_starts_engine() -> bool {
    let Some(bundle) = std::env::var_os(APP_ENV).map(PathBuf::from) else {
        return false;
    };
    app_running(&bundle.join("Contents").join("MacOS"))
}

#[cfg(target_os = "macos")]
fn app_running(dir: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt as _;
    let dir = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    let mut pids = vec![0 as libc::pid_t; 8192];
    let bytes = (pids.len() * std::mem::size_of::<libc::pid_t>()) as libc::c_int;
    let count = unsafe { libc::proc_listallpids(pids.as_mut_ptr().cast(), bytes) };
    let mut path = vec![0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    for &pid in pids.iter().take(count.max(0) as usize) {
        if pid <= 0 {
            continue;
        }
        let len = unsafe { libc::proc_pidpath(pid, path.as_mut_ptr().cast(), path.len() as u32) };
        if len <= 0 {
            continue;
        }
        let exe = Path::new(std::ffi::OsStr::from_bytes(&path[..len as usize]));
        let is_engine = exe
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| ENGINE_EXECUTABLES.contains(&name));
        if exe.parent() == Some(dir.as_path()) && !is_engine {
            return true;
        }
    }
    false
}

fn relaunch_self() -> anyhow::Result<()> {
    let exe = installed_executable(&std::env::current_exe()?, &zeron_update::detect_install());
    let mut command = Command::new(exe);
    command.args(std::env::args_os().skip(1));
    let child = spawn_detached(&mut command)?;
    reap(child);
    Ok(())
}

impl Engine {
    pub async fn run_managed(self) -> anyhow::Result<()> {
        let config = self.config;
        tracing::info!(data_dir = %config.data_dir.display(), port = config.ipc_port, "background engine starting");
        std::fs::create_dir_all(&config.data_dir)?;
        crate::update_trial::boot(&config.data_dir)?;
        desktop_notify::enable();
        crate::sessions::expect_ipc_port(true);

        let mut engine = deferred::DeferredEngine::prepare(&config).await?;
        let initial_profile = engine.initial_profile().cloned();
        let (lock, token_dir, mirror_dir) = match initial_profile.as_ref() {
            Some(profile) => {
                let store_root = profile.store_root().to_path_buf();
                let lock = acquire_lock(&store_root).await?;
                (Some(lock), store_root, Some(config.data_dir.clone()))
            }
            None => (None, config.data_dir.clone(), None),
        };
        let (stop_tx, mut stop_rx) = tokio::sync::mpsc::unbounded_channel();
        let quit = crate::keep_running::QuitWhenIdle::default();
        let activity = Arc::new(zeron_rpc::IpcActivity::default());
        let service: Arc<dyn RpcService> = Arc::new(ManagedRpc {
            inner: engine.service.clone(),
            stop_tx: stop_tx.clone(),
            data_dir: config.data_dir.clone(),
            runtime: engine.runtime.clone(),
            quit: quit.clone(),
            activity: activity.clone(),
        });
        let (server, actual_port, token_dir, tokens) = {
            let deadline = std::time::Instant::now() + HANDOFF;
            loop {
                match crate::serve_ipc_with(
                    config.ipc_port,
                    &token_dir,
                    mirror_dir.as_deref(),
                    Some(activity.clone()),
                    service.clone(),
                )
                .await
                {
                    Ok(server) => break server,
                    Err(err) if std::time::Instant::now() >= deadline => return Err(err.into()),
                    Err(_) => tokio::time::sleep(Duration::from_millis(250)).await,
                }
            }
        };

        let descriptor_dir = Arc::new(std::sync::Mutex::new(None));
        if let Some(profile) = &initial_profile {
            let descriptor = crate::build_descriptor(profile, actual_port, &token_dir);
            zeron_launch::write_descriptor_atomic(profile.store_root(), &descriptor)?;
            *descriptor_dir
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) =
                Some(profile.store_root().to_path_buf());
        }

        let restart_stop = stop_tx.clone();
        let stopped_for_update = Arc::new(std::sync::atomic::AtomicBool::new(false));
        #[cfg(target_os = "macos")]
        zeron_update::set_managed_restart_ready(app_starts_engine);
        zeron_update::set_managed_restart(managed_restart(
            config.data_dir.clone(),
            || std::env::current_exe().ok(),
            restart_stop,
            stopped_for_update.clone(),
        ));
        let uninstalled_stop = stop_tx.clone();
        if !engine.profile_is_resolved {
            crate::update_trial::commit_without_a_profile(&config, actual_port, &token_dir);
        }
        let trial_config = config.clone();
        let trial_token_dir = token_dir.clone();
        let idle_probes = Arc::new(std::sync::Mutex::new(None::<(
            crate::sessions::SessionsEngine,
            crate::terminals::Terminals,
        )>));
        let boot_idle_probes = idle_probes.clone();
        let boot = engine.spawn_boot(
            config.clone(),
            lock,
            Some((actual_port, tokens)),
            descriptor_dir.clone(),
            move |runtime| {
                *boot_idle_probes
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) = Some((
                    runtime.core().sessions.clone(),
                    runtime.core().terminals.clone(),
                ));
                if let Some(updater) = runtime.core().updater() {
                    updater.restart_when_superseded();
                }
                stop_when_uninstalled(runtime, uninstalled_stop);
                crate::update_trial::prove_and_commit(
                    runtime.core(),
                    &trial_config,
                    actual_port,
                    &trial_token_dir,
                );
            },
        );

        let idle_exit_secs = crate::effective_idle_exit_secs(&config);
        let mut auth_state = engine.auth.watch_state();
        let mut assembly = engine.state();
        let synced = engine.workspace_scope == WorkspaceScope::Synced;
        let mut stop_requested = false;
        let outcome = tokio::select! {
            result = crate::shutdown_signal() => result.map_err(anyhow::Error::from),
            _ = stop_rx.recv() => {
                tracing::info!("background engine stop requested");
                stop_requested = true;
                Ok(())
            }
            () = crate::wait_for_idle_exit(
                idle_exit_secs.unwrap_or(1),
                activity.clone(),
                move || {
                    let guard = idle_probes
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    match guard.as_ref() {
                        Some((sessions, terminals)) => {
                            sessions.active_count() == 0 && !terminals.any_open()
                        }
                        None => false,
                    }
                },
            ), if idle_exit_secs.is_some() => {
                tracing::info!(
                    secs = idle_exit_secs.unwrap_or_default(),
                    "background engine idle timeout reached; stopping"
                );
                Ok(())
            }
            () = stop_after_quit(engine.runtime.clone(), quit.clone()) => {
                tracing::info!("the app quit and nothing is pending: stopping");
                Ok(())
            }
            _ = crate::wait_for_signed_out(&mut auth_state), if synced => {
                tracing::info!("signed out; stopping the synced background engine");
                tokio::time::sleep(Duration::from_millis(100)).await;
                Ok(())
            }
            failure = async {
                match deferred::wait(&mut assembly).await {
                    Ok(()) => std::future::pending().await,
                    Err(message) => message,
                }
            } => Err(anyhow::anyhow!("engine assembly failed: {failure}")),
        };
        tracing::info!("background engine shutting down");
        server.abort();
        boot.abort();
        engine.refresh_task.abort();
        let _ = tokio::time::timeout(Duration::from_secs(5), boot).await;
        if let Some(dir) = descriptor_dir
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
        {
            zeron_launch::remove_descriptor(&dir);
        }
        engine.auth.quiesce_refresh(Duration::from_secs(10)).await;
        let runtime = engine.runtime.lock().await.take();
        if let Some(runtime) = runtime {
            runtime.shutdown().await;
            drop(runtime);
        }
        #[cfg(target_os = "macos")]
        {
            let booted = if stop_requested {
                crate::update_trial::boot(&config.data_dir)
            } else {
                Ok(())
            };
            let for_update = stopped_for_update.load(std::sync::atomic::Ordering::SeqCst);
            if comes_back(for_update, stop_requested) {
                if let Err(err) = &booted {
                    tracing::error!(error = %format!("{err:#}"), "the update couldn't start");
                }
                match after_a_failed_update(&config.data_dir) {
                    AfterFailedUpdate::Exec => return Err(exec_installed().into()),
                    AfterFailedUpdate::LeaveIt => {
                        tracing::info!("another engine has the update in hand; leaving it");
                        return outcome;
                    }
                }
            }
            booted?;
        }
        #[cfg(not(target_os = "macos"))]
        let _ = stop_requested;
        outcome
    }
}

fn managed_restart(
    data_dir: PathBuf,
    exe: impl Fn() -> Option<PathBuf> + Send + Sync + 'static,
    stop: tokio::sync::mpsc::UnboundedSender<()>,
    stopped_for_update: Arc<std::sync::atomic::AtomicBool>,
) -> impl Fn() -> anyhow::Result<()> + Send + Sync + 'static {
    use zeron_update::transaction;
    move || {
        if cfg!(target_os = "macos") {
            if transaction::read(&data_dir).is_some_and(|update| update.in_progress()) {
                let exe = exe();
                let here = |step: fn(&Path, &Path) -> bool| {
                    exe.as_deref().is_some_and(|exe| step(&data_dir, exe))
                };
                if here(transaction::superseded_from) {
                    tracing::info!("restarting into a newer app: the app starts the new engine");
                } else {
                    stop_for_update(here(transaction::starts_from))?;
                    stopped_for_update.store(true, std::sync::atomic::Ordering::SeqCst);
                    tracing::info!("restarting into the update: this engine becomes the new one");
                }
            } else {
                tracing::info!("restarting into the update: the app starts the new engine");
            }
        } else {
            relaunch_self()?;
        }
        let _ = stop.send(());
        Ok(())
    }
}

#[cfg(target_os = "macos")]
fn comes_back(stopped_for_update: bool, stop_requested: bool) -> bool {
    stopped_for_update && stop_requested
}

fn stop_for_update(starts_here: bool) -> anyhow::Result<()> {
    anyhow::ensure!(
        starts_here,
        "this engine can't start the new version itself, so it kept running the current one"
    );
    Ok(())
}

#[cfg(target_os = "macos")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AfterFailedUpdate {
    Exec,
    LeaveIt,
}

#[cfg(target_os = "macos")]
fn after_a_failed_update(data_dir: &Path) -> AfterFailedUpdate {
    use zeron_update::transaction::{self, Phase};
    let lock = match InstanceLock::acquire(data_dir) {
        Ok(lock) => lock,
        Err(_) if stamped_by_this_process(data_dir) => {
            tracing::warn!("this engine still holds its own data-directory lock; coming back");
            return AfterFailedUpdate::Exec;
        }
        Err(_) => return AfterFailedUpdate::LeaveIt,
    };
    let after = match transaction::read(data_dir) {
        None => AfterFailedUpdate::Exec,
        Some(update) if !update.in_progress() => AfterFailedUpdate::Exec,
        Some(update) if update.phase == Phase::Requested => {
            transaction::fail_request(
                data_dir,
                &update.id,
                "Zeron couldn't start the new version, so it stayed on this one.".into(),
            );
            let failed = transaction::read(data_dir)
                .is_some_and(|now| now.id == update.id && now.phase == Phase::Failed);
            if failed { AfterFailedUpdate::Exec } else { AfterFailedUpdate::LeaveIt }
        }
        Some(_) => AfterFailedUpdate::LeaveIt,
    };
    if after == AfterFailedUpdate::Exec {
        tracing::error!("the update didn't start; coming back on the installed version");
    }
    drop(lock);
    after
}

#[cfg(target_os = "macos")]
fn stamped_by_this_process(data_dir: &Path) -> bool {
    std::fs::read_to_string(data_dir.join("engine.lock"))
        .is_ok_and(|holder| holder.trim() == std::process::id().to_string())
}

#[cfg(target_os = "macos")]
fn exec_installed() -> std::io::Error {
    use std::os::unix::process::CommandExt as _;
    let exe = match std::env::current_exe() {
        Ok(exe) => installed_executable(&exe, &zeron_update::detect_install()),
        Err(err) => return err,
    };
    Command::new(exe).args(std::env::args_os().skip(1)).exec()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relaunches_run_the_installed_version() {
        let exe = Path::new("/home/me/.zeron/app/0.2.114/zeron-engine");
        assert_eq!(
            installed_executable(
                exe,
                &zeron_update::InstallKind::Managed {
                    app_root: PathBuf::from("/home/me/.zeron/app"),
                }
            ),
            PathBuf::from("/home/me/.zeron/app/current/zeron-engine")
        );
        assert_eq!(
            installed_executable(
                Path::new("/Applications/Zeron.app/Contents/MacOS/Zeron Engine"),
                &zeron_update::InstallKind::MacApp {
                    bundle: PathBuf::from("/Applications/Zeron.app"),
                }
            ),
            PathBuf::from("/Applications/Zeron.app/Contents/MacOS/Zeron Engine")
        );
        assert_eq!(
            installed_executable(exe, &zeron_update::InstallKind::Unmanaged),
            exe.to_path_buf()
        );
    }

    #[cfg(target_os = "macos")]
    struct MacInstall {
        _root: tempfile::TempDir,
        data: PathBuf,
        bundle: PathBuf,
        engine: PathBuf,
    }

    #[cfg(target_os = "macos")]
    impl MacInstall {
        fn new() -> Self {
            let root = tempfile::tempdir().unwrap();
            let base = std::fs::canonicalize(root.path()).unwrap();
            let bundle = base.join("Applications/Zeron.app");
            let engine = bundle.join("Contents/MacOS/Zeron Engine");
            std::fs::create_dir_all(engine.parent().unwrap()).unwrap();
            std::fs::write(&engine, "").unwrap();
            std::fs::write(
                bundle.join("Contents/Info.plist"),
                "<plist><key>ZeronVersion</key><string>1.0.0</string></plist>",
            )
            .unwrap();
            let data = base.join(".zeron");
            std::fs::create_dir_all(&data).unwrap();
            Self { _root: root, data, bundle, engine }
        }

        fn request_update(&self) {
            let incoming = self.bundle.with_file_name(".Zeron.app.new-next");
            std::fs::create_dir_all(incoming.join("Contents/MacOS")).unwrap();
            zeron_update::transaction::request(
                &self.data,
                zeron_update::transaction::Layout::MacBundle {
                    bundle: self.bundle.clone(),
                    incoming,
                },
                "1.0.0",
                "2.0.0",
                zeron_update::transaction::RestartMode::Relaunch,
            )
            .unwrap();
        }

        fn restart_from(&self, exe: &Path) -> (bool, bool, bool) {
            let (stop, mut stopped) = tokio::sync::mpsc::unbounded_channel();
            let flag = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let exe = exe.to_path_buf();
            let restart =
                managed_restart(self.data.clone(), move || Some(exe.clone()), stop, flag.clone());
            let went_ahead = restart().is_ok();
            (
                went_ahead,
                stopped.try_recv().is_ok(),
                flag.load(std::sync::atomic::Ordering::SeqCst),
            )
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_newer_app_installed_by_the_app_still_stops_the_engine() {
        let install = MacInstall::new();
        let elsewhere = install.data.join("not-the-installation/Zeron Engine");
        for exe in [&install.engine, &elsewhere] {
            assert_eq!(install.restart_from(exe), (true, true, false), "{}", exe.display());
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn an_update_this_engine_carries_out_stops_it_flagged() {
        let install = MacInstall::new();
        install.request_update();
        let earlier = install.bundle.with_file_name(".Zeron.app.new-earlier");
        for exe in [install.engine.clone(), earlier.join("Contents/MacOS/Zeron Engine")] {
            assert_eq!(install.restart_from(&exe), (true, true, true), "{}", exe.display());
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn an_update_this_engine_cant_start_never_stops_it() {
        let install = MacInstall::new();
        install.request_update();
        let beside = install.data.join("build/Zeron Engine");
        assert_eq!(install.restart_from(&beside), (false, false, false));
        let refused = stop_for_update(false).unwrap_err().to_string();
        assert!(refused.contains("kept running"), "{refused}");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_backstop_leaves_another_engines_update_alone() {
        use zeron_update::transaction::{self, Phase};
        let install = MacInstall::new();
        install.request_update();
        let other = InstanceLock::acquire(&install.data).unwrap();
        std::fs::write(install.data.join("engine.lock"), "999999").unwrap();
        assert_eq!(after_a_failed_update(&install.data), AfterFailedUpdate::LeaveIt);
        assert_eq!(transaction::read(&install.data).unwrap().phase, Phase::Requested);
        drop(other);
        assert_eq!(after_a_failed_update(&install.data), AfterFailedUpdate::Exec);
        assert_eq!(transaction::read(&install.data).unwrap().phase, Phase::Failed);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_leaked_lock_of_its_own_still_comes_back() {
        use zeron_update::transaction::{self, Phase};
        let install = MacInstall::new();
        install.request_update();
        let leaked = InstanceLock::acquire(&install.data).unwrap();
        assert_eq!(after_a_failed_update(&install.data), AfterFailedUpdate::Exec);
        assert_eq!(transaction::read(&install.data).unwrap().phase, Phase::Requested);
        drop(leaked);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn another_process_trial_is_left_alone() {
        use zeron_update::transaction::{self, Phase};
        let install = MacInstall::new();
        install.request_update();
        for phase in [Phase::Trial, Phase::Restoring] {
            let mut record = transaction::read(&install.data).unwrap();
            record.phase = phase;
            record.trial_pid = Some(1);
            std::fs::write(
                install.data.join("update-transaction.json"),
                serde_json::to_vec(&record).unwrap(),
            )
            .unwrap();
            assert_eq!(after_a_failed_update(&install.data), AfterFailedUpdate::LeaveIt);
            assert_eq!(transaction::read(&install.data).unwrap().phase, phase);
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_newer_app_installed_during_an_update_still_stops_the_engine() {
        let install = MacInstall::new();
        install.request_update();
        std::fs::write(
            install.bundle.join("Contents/Info.plist"),
            "<plist><key>ZeronVersion</key><string>3.0.0</string></plist>",
        )
        .unwrap();
        assert_eq!(install.restart_from(&install.engine), (true, true, false));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn only_the_updates_own_stop_brings_it_back() {
        assert!(comes_back(true, true));
        assert!(!comes_back(true, false), "SIGTERM or sign-out won");
        assert!(!comes_back(false, true), "StopEngine, or the app's own update");
        assert!(!comes_back(false, false));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_running_app_is_found_in_its_bundle() {
        let dir = tempfile::tempdir().unwrap();
        let macos = dir.path().join("Bundle").join("Contents").join("MacOS");
        std::fs::create_dir_all(&macos).unwrap();
        let source = dir.path().join("wait.c");
        std::fs::write(
            &source,
            "#include <unistd.h>\nint main(void){sleep(30);return 0;}\n",
        )
        .unwrap();
        let built = dir.path().join("wait");
        let compiled = std::process::Command::new("cc")
            .arg("-o")
            .arg(&built)
            .arg(&source)
            .status();
        if !compiled.is_ok_and(|status| status.success()) {
            eprintln!("no C compiler: skipping");
            return;
        }
        let start = |name: &str| {
            let exe = macos.join(name);
            std::fs::copy(&built, &exe).unwrap();
            std::process::Command::new(&exe).spawn().unwrap()
        };
        assert!(!app_running(&macos), "nothing runs from the bundle yet");
        let mut engine = start("Zeron Engine");
        std::thread::sleep(Duration::from_millis(200));
        assert!(!app_running(&macos), "the engine isn't the app");
        let mut app = start("zeron");
        std::thread::sleep(Duration::from_millis(200));
        assert!(app_running(&macos));
        for child in [&mut engine, &mut app] {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    #[cfg(unix)]
    #[test]
    fn cli_shim_writes_managed_script_and_refuses_unrecognized_targets() {
        let dir = tempfile::tempdir().unwrap();
        let fake_exe = dir.path().join("Zeron Engine");
        std::fs::write(&fake_exe, "#!/bin/sh\necho ok \"$1\"\n").unwrap();

        let bin_dir = install_cli_shim_for(dir.path(), &fake_exe).expect("installs shim");
        let shim = bin_dir.join("zeron");
        let meta = std::fs::symlink_metadata(&shim).unwrap();
        assert!(meta.file_type().is_file(), "must be regular file, not symlink");
        assert!(!meta.file_type().is_symlink());
        let body = std::fs::read_to_string(&shim).unwrap();
        assert!(body.starts_with(UNIX_SHIM_HEADER));
        assert!(body.contains("Zeron Engine"));

        assert_eq!(install_cli_shim_for(dir.path(), &fake_exe), Some(bin_dir.clone()));

        std::fs::write(&shim, "#!/bin/sh\necho user-owned\n").unwrap();
        assert!(install_cli_shim_for(dir.path(), &fake_exe).is_none());
        assert_eq!(
            std::fs::read_to_string(&shim).unwrap(),
            "#!/bin/sh\necho user-owned\n"
        );

        std::fs::remove_file(&shim).unwrap();
        std::os::unix::fs::symlink(&fake_exe, &shim).unwrap();
        assert!(install_cli_shim_for(dir.path(), &fake_exe).is_none());
        assert!(std::fs::symlink_metadata(&shim).unwrap().file_type().is_symlink());
    }

    #[test]
    fn windows_cli_shim_verifies_ownership_preserves_unrelated_cmd_and_refuses_shadowing_exe() {
        let dir = tempfile::tempdir().unwrap();
        let bin_dir = dir.path().join("cli-shim");
        std::fs::create_dir_all(&bin_dir).unwrap();
        let fake_exe = dir.path().join("zeron-engine.exe");
        std::fs::write(&fake_exe, b"MZ-zeron-binary").unwrap();

        let exe_shim = bin_dir.join("zeron.exe");
        let cmd_shim = bin_dir.join("zeron.cmd");
        let marker = bin_dir.join(".zeron-managed-exe");

        std::fs::write(&cmd_shim, "@echo off\r\necho user-owned\r\n").unwrap();
        assert!(install_windows_cli_shim(&bin_dir, &fake_exe, true));
        assert!(exe_shim.is_file());
        assert!(
            std::fs::read_to_string(&marker)
                .unwrap()
                .starts_with(WINDOWS_EXE_MARKER_HEADER)
        );
        assert_eq!(
            std::fs::read_to_string(&cmd_shim).unwrap(),
            "@echo off\r\necho user-owned\r\n",
            "unrelated zeron.cmd must never be deleted"
        );

        std::fs::write(&cmd_shim, format!("{WINDOWS_CMD_HEADER}\"old.exe\" %*\r\n")).unwrap();
        assert!(install_windows_cli_shim(&bin_dir, &fake_exe, true));
        assert!(!cmd_shim.exists(), "managed zeron.cmd should be removed");

        assert!(install_windows_cli_shim(&bin_dir, &fake_exe, false));
        assert!(!exe_shim.exists(), "stale managed zeron.exe must not shadow zeron.cmd");
        assert!(
            std::fs::read_to_string(&cmd_shim)
                .unwrap()
                .starts_with(WINDOWS_CMD_HEADER)
        );

        std::fs::remove_file(&cmd_shim).unwrap();
        std::fs::write(&exe_shim, b"foreign-exe").unwrap();
        std::fs::write(&marker, "not-a-valid-header\n").unwrap();
        assert!(!install_windows_cli_shim(&bin_dir, &fake_exe, true));
        assert!(!install_windows_cli_shim(&bin_dir, &fake_exe, false));
        assert_eq!(std::fs::read(&exe_shim).unwrap(), b"foreign-exe");
        assert!(!cmd_shim.exists(), "must not install shadowed zeron.cmd");

        #[cfg(unix)]
        {
            let real_marker = dir.path().join("elsewhere-marker");
            let foreign_sha = file_sha256_hex(&exe_shim).unwrap();
            std::fs::write(
                &real_marker,
                format!("{WINDOWS_EXE_MARKER_HEADER}sha256={foreign_sha}\ntarget=ok\n"),
            )
            .unwrap();
            std::fs::remove_file(&marker).unwrap();
            std::os::unix::fs::symlink(&real_marker, &marker).unwrap();
            assert!(!install_windows_cli_shim(&bin_dir, &fake_exe, true));
            assert_eq!(std::fs::read(&exe_shim).unwrap(), b"foreign-exe");
        }

        let _ = std::fs::remove_file(&exe_shim);
        let _ = std::fs::remove_file(&marker);
        let _ = std::fs::remove_file(&cmd_shim);
        assert!(install_windows_cli_shim(&bin_dir, &fake_exe, true));
        assert!(marker.is_file());
        std::fs::remove_file(&exe_shim).unwrap();
        std::fs::write(&exe_shim, b"MZ-unrelated-user-binary").unwrap();
        assert!(
            !install_windows_cli_shim(&bin_dir, &fake_exe, true),
            "stale marker must not authorize overwriting a replaced zeron.exe"
        );
        assert!(
            !install_windows_cli_shim(&bin_dir, &fake_exe, false),
            "stale marker must not authorize deleting a replaced zeron.exe on .cmd fallback"
        );
        assert_eq!(
            std::fs::read(&exe_shim).unwrap(),
            b"MZ-unrelated-user-binary",
            "unrelated zeron.exe must remain untouched"
        );
        assert!(!cmd_shim.exists(), "must not write shadowed zeron.cmd");

        let old_exe = dir.path().join("zeron-old.exe");
        let new_exe = dir.path().join("zeron-new.exe");
        std::fs::write(&old_exe, b"MZ-old-zeron-binary").unwrap();
        std::fs::write(&new_exe, b"MZ-new-zeron-binary").unwrap();
        std::fs::remove_file(&exe_shim).unwrap();
        std::fs::remove_file(&marker).unwrap();

        std::fs::hard_link(&old_exe, &exe_shim).unwrap();
        std::fs::write(
            &marker,
            format!("{WINDOWS_EXE_MARKER_V1_HEADER}{}\n", old_exe.to_string_lossy()),
        )
        .unwrap();
        assert!(
            install_windows_cli_shim(&bin_dir, &new_exe, true),
            "legitimate v1 hardlink must upgrade cleanly to v2"
        );
        assert!(same_file_identity(&exe_shim, &new_exe));
        assert!(
            std::fs::read_to_string(&marker)
                .unwrap()
                .starts_with(WINDOWS_EXE_MARKER_HEADER),
            "marker must be upgraded to v2"
        );

        std::fs::remove_file(&exe_shim).unwrap();
        std::fs::write(&exe_shim, b"MZ-foreign-beside-v1").unwrap();
        std::fs::write(
            &marker,
            format!("{WINDOWS_EXE_MARKER_V1_HEADER}{}\n", old_exe.to_string_lossy()),
        )
        .unwrap();
        assert!(
            !install_windows_cli_shim(&bin_dir, &new_exe, true),
            "foreign executable beside v1 marker must be refused"
        );
        assert_eq!(std::fs::read(&exe_shim).unwrap(), b"MZ-foreign-beside-v1");

        std::fs::remove_file(&exe_shim).unwrap();
        std::fs::remove_file(&marker).unwrap();
        std::fs::hard_link(&new_exe, &exe_shim).unwrap();
        std::fs::write(&marker, "stale-old-marker\n").unwrap();
        assert!(
            install_windows_cli_shim(&bin_dir, &new_exe, true),
            "interrupted install with hardlink to current_exe must self-heal"
        );
        assert!(
            std::fs::read_to_string(&marker)
                .unwrap()
                .starts_with(WINDOWS_EXE_MARKER_HEADER)
        );
        assert!(
            !std::fs::read_to_string(&marker)
                .unwrap()
                .contains("previous_sha256="),
            "finalized v2 marker must drop previous_sha256"
        );

        let v3_exe = dir.path().join("zeron-v3.exe");
        std::fs::write(&v3_exe, b"MZ-v3-zeron-binary").unwrap();
        let old_sha = file_sha256_hex(&old_exe).unwrap();
        let new_sha = file_sha256_hex(&new_exe).unwrap();
        std::fs::remove_file(&exe_shim).unwrap();
        std::fs::hard_link(&old_exe, &exe_shim).unwrap();
        std::fs::write(
            &marker,
            format!(
                "{WINDOWS_EXE_MARKER_HEADER}sha256={new_sha}\nprevious_sha256={old_sha}\ntarget={}\n",
                new_exe.to_string_lossy()
            ),
        )
        .unwrap();
        assert!(
            install_windows_cli_shim(&bin_dir, &v3_exe, true),
            "staging marker with previous_sha256 must allow third-version recovery"
        );
        assert!(same_file_identity(&exe_shim, &v3_exe));

        std::fs::remove_file(&exe_shim).unwrap();
        std::fs::write(&exe_shim, b"MZ-foreign-beside-staging").unwrap();
        std::fs::write(
            &marker,
            format!(
                "{WINDOWS_EXE_MARKER_HEADER}sha256={new_sha}\nprevious_sha256={old_sha}\ntarget={}\n",
                new_exe.to_string_lossy()
            ),
        )
        .unwrap();
        assert!(
            !install_windows_cli_shim(&bin_dir, &v3_exe, true),
            "foreign executable beside staging marker must be refused"
        );
        assert_eq!(std::fs::read(&exe_shim).unwrap(), b"MZ-foreign-beside-staging");

        std::fs::remove_file(&exe_shim).unwrap();
        std::fs::remove_file(&marker).unwrap();
        assert!(install_windows_cli_shim(&bin_dir, &v3_exe, true));
        let verified_handle = open_regular_for_verify(&exe_shim, true).unwrap();
        let foreign_tmp = dir.path().join("foreign-swap.exe");
        std::fs::write(&foreign_tmp, b"MZ-swapped-foreign").unwrap();
        std::fs::rename(&foreign_tmp, &exe_shim).unwrap();
        assert!(
            !remove_verified_handle(verified_handle, &exe_shim),
            "verified-handle removal must refuse to unlink a swapped foreign file"
        );
        assert_eq!(
            std::fs::read(&exe_shim).unwrap(),
            b"MZ-swapped-foreign",
            "swapped foreign file must remain untouched"
        );
    }
}
