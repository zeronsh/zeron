use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, OnceLock};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

pub const PREDECESSOR: &str = "ZERON_ZGX_RELAUNCHED_FROM";

const NOT_PASSED_ON: [&str; 3] = ["XDG_ACTIVATION_TOKEN", "DESKTOP_STARTUP_ID", PREDECESSOR];

const WAIT_AT_MOST: Duration = Duration::from_secs(10);

#[derive(Clone, Debug)]
pub struct Launch {
    pub args: Vec<OsString>,
    pub env: Vec<(OsString, OsString)>,
    pub cwd: Option<PathBuf>,
}

static LAUNCH: OnceLock<Launch> = OnceLock::new();
static ASKED: AtomicBool = AtomicBool::new(false);
static ASKED_BY: Mutex<Option<String>> = Mutex::new(None);

pub fn remember() {
    let launch = Launch {
        args: std::env::args_os().collect(),
        env: std::env::vars_os().collect(),
        cwd: std::env::current_dir().ok(),
    };
    let predecessor = launch
        .env
        .iter()
        .find(|(key, _)| key == PREDECESSOR)
        .and_then(|(_, pid)| pid.to_str()?.parse::<u32>().ok());
    let _ = LAUNCH.set(launch);
    if std::env::var_os(PREDECESSOR).is_some() {
        unsafe { std::env::remove_var(PREDECESSOR) };
    }
    if let Some(pid) = predecessor {
        wait_for_exit(pid, WAIT_AT_MOST);
    }
}

pub fn ask(by: Option<&str>, quit: impl FnOnce()) {
    if let Ok(mut asked_by) = ASKED_BY.lock() {
        *asked_by = by.map(str::to_owned);
    }
    ASKED.store(true, Ordering::SeqCst);
    quit();
}

pub fn asked() -> bool {
    ASKED.load(Ordering::SeqCst)
}

pub fn after_quit() {
    if !ASKED.load(Ordering::SeqCst) {
        return;
    }
    let by = ASKED_BY.lock().ok().and_then(|by| by.clone());
    crate::exit_reason::note(&crate::exit_reason::relaunch_reason(by.as_deref()));
    let Some(launch) = LAUNCH.get() else {
        crate::exit_reason::note("relaunch: this launch wasn't remembered, so nothing starts after it");
        return;
    };
    let exe = program(std::env::current_exe().ok(), launch);
    let mut command = command(launch, &exe, std::process::id());
    detach(&mut command);
    match command.spawn() {
        Ok(child) => crate::exit_reason::note(&format!("relaunched as {} ({})", child.id(), exe.display())),
        Err(error) => crate::exit_reason::note(&format!("relaunch of {} failed: {error}", exe.display())),
    }
}

pub fn command(launch: &Launch, exe: &Path, pid: u32) -> Command {
    let mut command = Command::new(exe);
    #[cfg(unix)]
    if let Some(first) = launch.args.first() {
        use std::os::unix::process::CommandExt;
        command.arg0(first);
    }
    command.args(launch.args.iter().skip(1));
    command.env_clear();
    command.envs(
        launch
            .env
            .iter()
            .filter(|(key, _)| !NOT_PASSED_ON.iter().any(|skip| key == OsStr::new(skip)))
            .map(|(key, value)| (key, value)),
    );
    command.env(PREDECESSOR, pid.to_string());
    if let Some(cwd) = &launch.cwd {
        command.current_dir(cwd);
    }
    command
}

pub fn program(current: Option<PathBuf>, launch: &Launch) -> PathBuf {
    if let Some(exe) = &current {
        if exe.is_file() {
            return exe.clone();
        }
        if let Some(path) = exe.to_str().and_then(|p| p.strip_suffix(" (deleted)"))
            && Path::new(path).is_file()
        {
            return PathBuf::from(path);
        }
    }
    match launch.args.first().map(PathBuf::from) {
        Some(first) if first.is_relative() && first.components().count() > 1 => match &launch.cwd {
            Some(cwd) => cwd.join(first),
            None => first,
        },
        Some(first) => first,
        None => current.unwrap_or_default(),
    }
}

fn detach(command: &mut Command) {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        unsafe {
            command.pre_exec(|| {
                if libc::setsid() == -1 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        command.creation_flags(CREATE_NEW_PROCESS_GROUP | DETACHED_PROCESS);
    }
}

fn wait_for_exit(pid: u32, at_most: Duration) {
    let start = Instant::now();
    while alive(pid) {
        if start.elapsed() >= at_most {
            eprintln!("zeron-zgx: relaunch: {pid} is still running; starting anyway");
            return;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}

fn alive(pid: u32) -> bool {
    #[cfg(target_os = "linux")]
    {
        let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) else {
            return false;
        };
        let state = stat
            .rsplit_once(')')
            .and_then(|(_, rest)| rest.trim_start().chars().next());
        !matches!(state, Some('Z' | 'X') | None)
    }
    #[cfg(all(unix, not(target_os = "linux")))]
    {
        let Ok(pid) = libc::pid_t::try_from(pid) else {
            return false;
        };
        unsafe {
            libc::kill(pid, 0) == 0
                || std::io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
        }
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn launch() -> Launch {
        let pairs = [
            ("ZERON_ZGX_ENV", "production"),
            ("ZERON_ZGX_ENGINE_PORT", "27881"),
            ("XDG_ACTIVATION_TOKEN", "spent"),
            ("DESKTOP_STARTUP_ID", "spent"),
            (PREDECESSOR, "7"),
        ];
        Launch {
            args: ["./target/release/zeron-zgx", "main", "--inspect"]
                .map(OsString::from)
                .to_vec(),
            env: pairs
                .iter()
                .map(|(k, v)| (OsString::from(k), OsString::from(v)))
                .collect(),
            cwd: Some(PathBuf::from("/work/apps/zgx")),
        }
    }

    fn envs(command: &Command) -> Vec<(String, Option<String>)> {
        command
            .get_envs()
            .map(|(k, v)| {
                (
                    k.to_string_lossy().into_owned(),
                    v.map(|v| v.to_string_lossy().into_owned()),
                )
            })
            .collect()
    }

    #[test]
    fn the_same_command_line_folder_and_environment() {
        let exe = PathBuf::from("/work/apps/zgx/target/release/zeron-zgx");
        let command = command(&launch(), &exe, 4242);
        assert_eq!(command.get_program(), exe.as_os_str());
        let args: Vec<&OsStr> = command.get_args().collect();
        assert_eq!(args, ["main", "--inspect"]);
        assert_eq!(command.get_current_dir(), Some(Path::new("/work/apps/zgx")));
        let envs = envs(&command);
        let get = |key: &str| envs.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone());
        assert_eq!(get("ZERON_ZGX_ENV"), Some(Some("production".into())));
        assert_eq!(get("ZERON_ZGX_ENGINE_PORT"), Some(Some("27881".into())));
        assert_eq!(get(PREDECESSOR), Some(Some("4242".into())));
        assert_eq!(envs.iter().filter(|(k, _)| k == PREDECESSOR).count(), 1);
        assert_eq!(get("XDG_ACTIVATION_TOKEN"), None);
        assert_eq!(get("DESKTOP_STARTUP_ID"), None);
    }

    #[test]
    fn a_bare_launch_has_no_arguments() {
        let mut bare = launch();
        bare.args.truncate(1);
        let command = command(&bare, Path::new("/bin/zeron-zgx"), 1);
        assert_eq!(command.get_args().count(), 0);
    }

    #[test]
    fn an_executable_rebuilt_since_launch_is_the_one_at_its_path() {
        let here = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
        let deleted = PathBuf::from(format!("{} (deleted)", here.display()));
        assert_eq!(program(Some(deleted), &launch()), here);
        assert_eq!(program(Some(here.clone()), &launch()), here);
    }

    #[test]
    fn without_one_the_command_lines_first_word_from_its_folder() {
        let gone = PathBuf::from("/nowhere/zeron-zgx (deleted)");
        assert_eq!(
            program(Some(gone), &launch()),
            PathBuf::from("/work/apps/zgx/./target/release/zeron-zgx")
        );
        assert_eq!(
            program(None, &launch()),
            PathBuf::from("/work/apps/zgx/./target/release/zeron-zgx")
        );
    }

    #[test]
    fn this_process_is_alive_and_a_gone_one_is_not() {
        assert!(alive(std::process::id()) || cfg!(not(unix)));
        assert!(!alive(4_194_305 + 1000));
        let start = Instant::now();
        wait_for_exit(4_194_305 + 1000, Duration::from_secs(5));
        assert!(start.elapsed() < Duration::from_secs(1));
    }
}
