use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

pub const ENGINE_SUBCOMMAND: &str = "engine";

#[cfg(target_os = "macos")]
pub const ENGINE_EXECUTABLES: &[&str] = &["Zeron Engine", "zeron-engine"];
#[cfg(windows)]
pub const ENGINE_EXECUTABLES: &[&str] = &["zeron-engine.exe"];
#[cfg(not(any(target_os = "macos", windows)))]
pub const ENGINE_EXECUTABLES: &[&str] = &["zeron-engine"];

pub const MANAGED_ENV: &str = "ZERON_MANAGED_ENGINE";
pub const APP_ENV: &str = "ZERON_APP";

static FULL_APP_ENGINE: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

pub fn set_full_app_engine(binary: PathBuf) {
    let _ = FULL_APP_ENGINE.set(binary);
}

fn full_app_engine() -> Option<&'static Path> {
    FULL_APP_ENGINE.get().map(PathBuf::as_path).filter(|path| path.is_file())
}

pub fn engine_executable(app_exe: &Path) -> Option<PathBuf> {
    if let Some(engine) = full_app_engine() {
        return Some(engine.to_path_buf());
    }
    let dir = app_exe.parent().unwrap_or(Path::new("."));
    ENGINE_EXECUTABLES
        .iter()
        .map(|name| dir.join(name))
        .find(|path| path.is_file())
}

pub fn engine_command(app_exe: &Path) -> Command {
    if let Some(engine) = full_app_engine() {
        let mut command = Command::new(engine);
        command.arg(ENGINE_SUBCOMMAND);
        return command;
    }
    match engine_executable(app_exe) {
        Some(engine) => Command::new(engine),
        None => {
            let mut command = Command::new(app_exe);
            command.arg(ENGINE_SUBCOMMAND);
            command
        }
    }
}

pub fn app_path(app_exe: &Path) -> PathBuf {
    app_exe
        .ancestors()
        .find(|dir| dir.extension().is_some_and(|ext| ext == "app"))
        .unwrap_or(app_exe)
        .to_path_buf()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchConfig {
    pub data_dir: PathBuf,
    pub ipc_port: u16,
    pub edge_url: String,
    pub workos_client_id: Option<String>,
    pub edge_token: Option<String>,
    pub org_id: Option<String>,
}

pub fn launch(config: &LaunchConfig, app_exe: &Path) -> std::io::Result<Child> {
    let mut command = engine_command(app_exe);
    command
        .env(MANAGED_ENV, "1")
        .env(APP_ENV, app_path(app_exe))
        .env("ZERON_DATA_DIR", &config.data_dir)
        .env("ZERON_IPC_PORT", config.ipc_port.to_string())
        .env("ZERON_EDGE_URL", &config.edge_url)
        .env(
            "ZERON_WORKOS_CLIENT_ID",
            config.workos_client_id.as_deref().unwrap_or(""),
        );
    match &config.edge_token {
        Some(token) => command.env("ZERON_EDGE_TOKEN", token),
        None => command.env_remove("ZERON_EDGE_TOKEN"),
    };
    if let Some(org) = &config.org_id {
        command.env("ZERON_ORG_ID", org);
    }
    spawn_detached(&mut command)
}

pub fn spawn_detached(command: &mut Command) -> std::io::Result<Child> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt as _;
        unsafe {
            command.pre_exec(|| {
                if libc::setsid() == -1 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        command.spawn()
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        use windows_sys::Win32::System::Threading::{
            CREATE_BREAKAWAY_FROM_JOB, CREATE_NEW_PROCESS_GROUP, CREATE_NO_WINDOW,
        };
        let detached = CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP;
        command.creation_flags(detached | CREATE_BREAKAWAY_FROM_JOB);
        match command.spawn() {
            Ok(child) => Ok(child),
            Err(_) => {
                command.creation_flags(detached);
                command.spawn()
            }
        }
    }
    #[cfg(not(any(unix, windows)))]
    command.spawn()
}

pub fn data_dir_held(data_dir: &Path) -> bool {
    let Ok(lock) = std::fs::File::options()
        .read(true)
        .write(true)
        .open(data_dir.join("engine.lock"))
    else {
        return false;
    };
    matches!(lock.try_lock(), Err(std::fs::TryLockError::WouldBlock))
}

pub fn reap(mut child: Child) {
    let _ = std::thread::Builder::new()
        .name("engine-reaper".into())
        .spawn(move || {
            let _ = child.wait();
        });
}

pub fn exec_helper(app_exe: &Path, args: impl IntoIterator<Item = OsString>) -> std::io::Error {
    let Some(helper) = engine_executable(app_exe) else {
        return std::io::Error::new(
            std::io::ErrorKind::NotFound,
            format!(
                "no engine beside {} ({})",
                app_exe.display(),
                ENGINE_EXECUTABLES.join(" or ")
            ),
        );
    };
    let mut command = Command::new(&helper);
    command.args(args);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt as _;
        command.exec()
    }
    #[cfg(not(unix))]
    {
        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(error) => return error,
        };
        #[cfg(windows)]
        if std::env::var_os("ZERON_INSTALLED_AT").is_some() {
            ends_with_this_process(&child);
        }
        match child.wait() {
            Ok(status) => std::process::exit(status.code().unwrap_or(1)),
            Err(error) => error,
        }
    }
}

#[cfg(windows)]
fn ends_with_this_process(child: &std::process::Child) {
    use std::os::windows::io::AsRawHandle as _;
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JobObjectExtendedLimitInformation, SetInformationJobObject,
    };
    unsafe {
        let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if job.is_null() {
            return;
        }
        let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        limits.BasicLimitInformation.LimitFlags =
            JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK;
        let set = SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            (&raw const limits).cast(),
            std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        );
        if set == 0 || AssignProcessToJobObject(job, child.as_raw_handle()) == 0 {
            CloseHandle(job);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn engine_command_prefers_the_engine_beside_the_app() {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("zeron");
        std::fs::write(&app, "").unwrap();
        let command = engine_command(&app);
        assert_eq!(command.get_program(), app.as_os_str());
        assert_eq!(
            command.get_args().collect::<Vec<_>>(),
            vec![std::ffi::OsStr::new(ENGINE_SUBCOMMAND)]
        );
        assert_eq!(engine_executable(&app), None);
        let engine = dir.path().join(ENGINE_EXECUTABLES[0]);
        std::fs::write(&engine, "").unwrap();
        let command = engine_command(&app);
        assert_eq!(command.get_program(), engine.as_os_str());
        assert_eq!(command.get_args().count(), 0);
        assert_eq!(engine_executable(&app), Some(engine));
    }

    #[test]
    fn app_path_is_the_bundle_on_macos_layouts() {
        assert_eq!(
            app_path(Path::new("/Applications/Zeron.app/Contents/MacOS/zeron")),
            PathBuf::from("/Applications/Zeron.app")
        );
        assert_eq!(
            app_path(Path::new("/home/me/.zeron/app/current/zeron")),
            PathBuf::from("/home/me/.zeron/app/current/zeron")
        );
    }

    #[test]
    fn a_data_dir_is_held_while_its_lock_is() {
        let dir = tempfile::tempdir().unwrap();
        assert!(!data_dir_held(dir.path()), "no lock file: nobody holds it");
        let lock = std::fs::File::create(dir.path().join("engine.lock")).unwrap();
        assert!(!data_dir_held(dir.path()), "a lock file nobody locks");
        lock.try_lock().unwrap();
        assert!(data_dir_held(dir.path()));
        lock.unlock().unwrap();
        assert!(!data_dir_held(dir.path()));
        lock.try_lock().unwrap();
    }

    #[test]
    fn a_missing_helper_is_an_error_not_a_hang() {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("zeron");
        let error = exec_helper(&app, [OsString::from("headless")]);
        assert_eq!(error.kind(), std::io::ErrorKind::NotFound);
    }
}
