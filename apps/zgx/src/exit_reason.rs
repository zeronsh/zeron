//! Why this process ends, as one line in `zeron-headed.log` (stderr where
//! there is no log), for every way out a crash report doesn't already tell:
//! the last window closing, a relaunch, a quit to install an update, an error
//! out of the event loop (which also leaves a crash report), and a
//! terminating signal (with who sent it). Panics, a spawned task's included,
//! are the panic hooks' (`errors.rs`, `zeron_cli::logging`).

const TARGET: &str = "zeron_zgx::exit";

/// One reason line.
pub fn note(reason: &str) {
    if tracing::dispatcher::has_been_set() {
        tracing::warn!(target: TARGET, pid = std::process::id(), "exiting: {reason}");
    } else {
        eprintln!("zeron-zgx: exiting: {reason}");
    }
}

/// An error ends the app: its reason line and a crash report on disk before
/// the process goes.
pub fn failed(reason: &str) {
    note(reason);
    crate::errors::capture_fatal("exit_error", reason);
}

/// The line for an app that relaunches itself, from what asked.
pub fn relaunch_reason(asked_by: Option<&str>) -> String {
    match asked_by.filter(|by| !by.is_empty()) {
        Some(by) => format!("relaunching, as asked by {by}"),
        None => "relaunching, as asked".to_string(),
    }
}

/// The line for a terminating signal, from its number and its sender.
#[cfg(unix)]
pub fn signal_reason(signal: i32, sender: i32) -> String {
    let name = match signal {
        libc::SIGTERM => "SIGTERM".to_string(),
        libc::SIGHUP => "SIGHUP".to_string(),
        libc::SIGINT => "SIGINT".to_string(),
        libc::SIGQUIT => "SIGQUIT".to_string(),
        other => format!("signal {other}"),
    };
    if sender <= 0 {
        return format!("stopped by {name}");
    }
    let comm = std::fs::read_to_string(format!("/proc/{sender}/comm")).unwrap_or_default();
    match comm.trim() {
        "" => format!("stopped by {name} from pid {sender}"),
        comm => format!("stopped by {name} from pid {sender} ({comm})"),
    }
}

#[cfg(target_os = "linux")]
static PIPE_WRITE: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(-1);

#[cfg(target_os = "linux")]
const SIGNALS: [libc::c_int; 4] = [libc::SIGTERM, libc::SIGHUP, libc::SIGINT, libc::SIGQUIT];

#[cfg(target_os = "linux")]
extern "C" fn on_signal(signal: libc::c_int, info: *mut libc::siginfo_t, _: *mut libc::c_void) {
    let sender = if info.is_null() { 0 } else { unsafe { (*info).si_pid() } };
    let mut message = [0u8; 8];
    message[..4].copy_from_slice(&signal.to_ne_bytes());
    message[4..].copy_from_slice(&sender.to_ne_bytes());
    // A second signal while the first is noted ends the process at once.
    let fd = PIPE_WRITE.swap(-1, std::sync::atomic::Ordering::SeqCst);
    if fd < 0 || unsafe { libc::write(fd, message.as_ptr().cast(), message.len()) } != message.len() as isize {
        unsafe {
            libc::signal(signal, libc::SIG_DFL);
            libc::raise(signal);
        }
    }
}

/// A terminating signal is noted before it ends the process as it would have
/// without this: the handler hands it to a thread, which writes the line and
/// raises it again with the default action.
#[cfg(target_os = "linux")]
pub fn note_signals() {
    let mut fds = [0 as libc::c_int; 2];
    if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
        return;
    }
    let [read, write] = fds;
    let spawned = std::thread::Builder::new()
        .name("exit-signals".into())
        .stack_size(64 * 1024)
        .spawn(move || {
            let mut message = [0u8; 8];
            loop {
                let got = unsafe { libc::read(read, message.as_mut_ptr().cast(), message.len()) };
                if got == message.len() as isize {
                    break;
                }
                if got < 0 && std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                    continue;
                }
                return;
            }
            let signal = i32::from_ne_bytes(message[..4].try_into().unwrap_or_default());
            let sender = i32::from_ne_bytes(message[4..].try_into().unwrap_or_default());
            note(&signal_reason(signal, sender));
            unsafe {
                libc::signal(signal, libc::SIG_DFL);
                libc::raise(signal);
            }
        });
    if spawned.is_err() {
        unsafe {
            libc::close(read);
            libc::close(write);
        }
        return;
    }
    PIPE_WRITE.store(write, std::sync::atomic::Ordering::Relaxed);
    for signal in SIGNALS {
        unsafe {
            let mut action: libc::sigaction = std::mem::zeroed();
            action.sa_sigaction = on_signal as *const () as libc::sighandler_t;
            action.sa_flags = libc::SA_SIGINFO | libc::SA_RESTART;
            libc::sigemptyset(&mut action.sa_mask);
            let mut previous: libc::sigaction = std::mem::zeroed();
            if libc::sigaction(signal, std::ptr::null(), &mut previous) == 0 && previous.sa_sigaction == libc::SIG_IGN {
                continue;
            }
            libc::sigaction(signal, &action, std::ptr::null_mut());
        }
    }
}

#[cfg(not(target_os = "linux"))]
pub fn note_signals() {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_relaunch_says_what_asked() {
        assert_eq!(relaunch_reason(Some("palette")), "relaunching, as asked by palette");
        assert_eq!(relaunch_reason(Some("")), "relaunching, as asked");
        assert_eq!(relaunch_reason(None), "relaunching, as asked");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_signal_says_which_and_from_whom() {
        assert_eq!(signal_reason(libc::SIGTERM, 0), "stopped by SIGTERM");
        assert_eq!(signal_reason(libc::SIGHUP, -1), "stopped by SIGHUP");
        let me = std::process::id() as i32;
        let comm = std::fs::read_to_string(format!("/proc/{me}/comm")).unwrap();
        assert_eq!(signal_reason(libc::SIGINT, me), format!("stopped by SIGINT from pid {me} ({})", comm.trim()));
        assert_eq!(signal_reason(libc::SIGQUIT, 4_194_305 + 1000), "stopped by SIGQUIT from pid 4195305");
    }

    /// The signal is noted, then ends the process as before: a child that
    /// noted signals and is sent SIGTERM says so on stderr and dies of it.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_terminating_signal_is_noted_then_still_ends_the_process() {
        if std::env::var_os("ZERON_ZGX_EXIT_SIGNAL_CHILD").is_some() {
            note_signals();
            unsafe { libc::kill(libc::getpid(), libc::SIGTERM) };
            std::thread::sleep(std::time::Duration::from_secs(10));
            std::process::exit(0);
        }
        use std::os::unix::process::ExitStatusExt;
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "exit_reason::tests::a_terminating_signal_is_noted_then_still_ends_the_process", "--nocapture"])
            .env("ZERON_ZGX_EXIT_SIGNAL_CHILD", "1")
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.signal(), Some(libc::SIGTERM), "{stderr}");
        assert!(stderr.contains("zeron-zgx: exiting: stopped by SIGTERM from pid"), "{stderr}");
    }
}
