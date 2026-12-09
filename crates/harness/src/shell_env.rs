use std::ffi::{OsStr, OsString};
#[cfg(unix)]
use std::sync::OnceLock;

#[cfg_attr(not(unix), allow(dead_code))]
const CAPTURED_VARS: [&str; 9] = [
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "NODE_EXTRA_CA_CERTS",
    "REQUESTS_CA_BUNDLE",
    "SSH_AUTH_SOCK",
    "LANG",
    "LC_ALL",
    "LC_CTYPE",
    "__MISE_DIFF",
];

const LOCALE_VARS: [&str; 3] = ["LANG", "LC_ALL", "LC_CTYPE"];

#[derive(Debug, Default)]
#[cfg_attr(not(unix), allow(dead_code))]
struct Snapshot {
    path: Option<OsString>,
    vars: Vec<(OsString, OsString)>,
}

#[cfg(unix)]
enum CaptureOutcome {
    Full(Snapshot),
    #[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
    Fallback(Snapshot),
    Failed,
}

#[cfg(unix)]
struct CaptureState {
    failures: usize,
    retry_at: Option<std::time::Instant>,
    in_flight: bool,
}

#[cfg(unix)]
static CACHE: OnceLock<Snapshot> = OnceLock::new();

#[cfg(unix)]
static FALLBACK_CACHE: OnceLock<Snapshot> = OnceLock::new();

#[cfg(unix)]
static CAPTURE_RETRY: std::sync::Mutex<CaptureState> = std::sync::Mutex::new(CaptureState {
    failures: 0,
    retry_at: None,
    in_flight: false,
});

#[cfg(unix)]
static CAPTURE_DONE: std::sync::Condvar = std::sync::Condvar::new();

#[cfg(unix)]
const INITIAL_IN_FLIGHT_WAIT: std::time::Duration = std::time::Duration::from_secs(2);

#[cfg(unix)]
const FAILED_CAPTURE_COOLDOWN: std::time::Duration = std::time::Duration::from_secs(15);

#[cfg(unix)]
const MAX_FAILED_CAPTURES: usize = 3;

#[cfg(unix)]
fn disabled_by_env() -> bool {
    std::env::var_os("ZERON_NO_LOGIN_SHELL").is_some_and(|v| !v.is_empty())
}

#[cfg(unix)]
fn record_failed_capture(state: &mut CaptureState, cooldown: std::time::Duration) {
    state.failures = state.failures.saturating_add(1);
    state.retry_at = Some(std::time::Instant::now() + cooldown);
}

#[cfg(unix)]
fn allow_explicit_retry_with(
    cache: &'static OnceLock<Snapshot>,
    retry: &std::sync::Mutex<CaptureState>,
    max_failures: usize,
) {
    if cache.get().is_some() {
        return;
    }
    let mut state = retry
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if state.failures >= max_failures
        && state
            .retry_at
            .is_none_or(|until| std::time::Instant::now() >= until)
    {
        state.failures = max_failures.saturating_sub(1);
    }
}

#[cfg(unix)]
struct InFlightGuard<'a> {
    retry: &'a std::sync::Mutex<CaptureState>,
    done: &'a std::sync::Condvar,
    active: bool,
}

#[cfg(unix)]
impl Drop for InFlightGuard<'_> {
    fn drop(&mut self) {
        if self.active {
            let mut state = self
                .retry
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            state.in_flight = false;
            self.done.notify_all();
        }
    }
}

#[cfg(unix)]
fn snapshot_with(
    cache: &'static OnceLock<Snapshot>,
    fallback: &'static OnceLock<Snapshot>,
    retry: &std::sync::Mutex<CaptureState>,
    done: &std::sync::Condvar,
    cooldown: std::time::Duration,
    max_failures: usize,
    capture: impl FnOnce() -> CaptureOutcome,
) -> Option<&'static Snapshot> {
    if let Some(snapshot) = cache.get() {
        return Some(snapshot);
    }
    {
        let mut state = retry
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(snapshot) = cache.get() {
            return Some(snapshot);
        }
        if state.in_flight {
            if fallback.get().is_some() || state.failures > 0 {
                return fallback.get();
            }
            let deadline = std::time::Instant::now() + INITIAL_IN_FLIGHT_WAIT;
            while state.in_flight && cache.get().is_none() {
                let remaining = deadline.saturating_duration_since(std::time::Instant::now());
                if remaining.is_zero() {
                    break;
                }
                let (next, _) = done
                    .wait_timeout(state, remaining)
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                state = next;
            }
            return cache.get().or_else(|| fallback.get());
        }
        if state.failures >= max_failures {
            return fallback.get();
        }
        if state
            .retry_at
            .is_some_and(|until| std::time::Instant::now() < until)
        {
            return fallback.get();
        }
        state.in_flight = true;
    }
    let mut guard = InFlightGuard {
        retry,
        done,
        active: true,
    };
    let outcome = capture();
    let mut state = retry
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    state.in_flight = false;
    guard.active = false;
    let out = match outcome {
        CaptureOutcome::Full(snapshot) => {
            let _ = cache.set(snapshot);
            state.failures = 0;
            state.retry_at = None;
            cache.get()
        }
        CaptureOutcome::Fallback(snapshot) => {
            let _ = fallback.set(snapshot);
            record_failed_capture(&mut state, cooldown);
            fallback.get()
        }
        CaptureOutcome::Failed => {
            record_failed_capture(&mut state, cooldown);
            fallback.get()
        }
    };
    done.notify_all();
    out
}

#[cfg(unix)]
fn probe_inconclusive_with(
    cache: &'static OnceLock<Snapshot>,
    retry: &std::sync::Mutex<CaptureState>,
    max_failures: usize,
) -> bool {
    retry_after_ms_with(cache, retry, max_failures).is_some()
}

#[cfg(unix)]
fn retry_after_ms_with(
    cache: &'static OnceLock<Snapshot>,
    retry: &std::sync::Mutex<CaptureState>,
    max_failures: usize,
) -> Option<u64> {
    if cache.get().is_some() {
        return None;
    }
    let state = retry
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if state.in_flight {
        return Some(2_000);
    }
    if state.failures > 0 && state.failures < max_failures {
        let wait_ms = state
            .retry_at
            .map(|until| until.saturating_duration_since(std::time::Instant::now()).as_millis() as u64)
            .unwrap_or(0);
        return Some(wait_ms.saturating_add(250).max(500));
    }
    None
}

#[cfg(unix)]
fn snapshot() -> Option<&'static Snapshot> {
    if disabled_by_env() {
        return None;
    }
    snapshot_with(
        &CACHE,
        &FALLBACK_CACHE,
        &CAPTURE_RETRY,
        &CAPTURE_DONE,
        FAILED_CAPTURE_COOLDOWN,
        MAX_FAILED_CAPTURES,
        unix::capture,
    )
}

#[cfg(not(unix))]
fn snapshot() -> Option<&'static Snapshot> {
    None
}

pub fn has_snapshot() -> bool {
    #[cfg(unix)]
    {
        CACHE.get().is_some()
    }
    #[cfg(not(unix))]
    {
        false
    }
}

pub fn allow_explicit_retry() {
    #[cfg(unix)]
    if !disabled_by_env() {
        allow_explicit_retry_with(&CACHE, &CAPTURE_RETRY, MAX_FAILED_CAPTURES);
    }
}

pub fn probe_inconclusive() -> bool {
    #[cfg(unix)]
    {
        if disabled_by_env() {
            return false;
        }
        probe_inconclusive_with(&CACHE, &CAPTURE_RETRY, MAX_FAILED_CAPTURES)
    }
    #[cfg(not(unix))]
    {
        false
    }
}

pub fn retry_after_ms() -> Option<u64> {
    #[cfg(unix)]
    {
        if disabled_by_env() {
            return None;
        }
        retry_after_ms_with(&CACHE, &CAPTURE_RETRY, MAX_FAILED_CAPTURES)
    }
    #[cfg(not(unix))]
    {
        None
    }
}

pub fn login_shell_path() -> Option<&'static OsStr> {
    snapshot()?.path.as_deref()
}

pub(crate) fn user_path() -> Option<OsString> {
    #[cfg(windows)]
    {
        crate::windows_process::registry_path()
    }
    #[cfg(not(windows))]
    {
        login_shell_path().map(OsString::from)
    }
}

pub(crate) fn child_env_defaults() -> Vec<(OsString, OsString)> {
    let captured = snapshot().map(|s| s.vars.as_slice()).unwrap_or_default();
    defaults_for(
        captured,
        |key| std::env::var_os(key).is_some_and(|v| !v.is_empty()),
        cfg!(target_os = "macos"),
    )
}

fn defaults_for(
    captured: &[(OsString, OsString)],
    present: impl Fn(&OsStr) -> bool,
    macos: bool,
) -> Vec<(OsString, OsString)> {
    let mut defaults: Vec<(OsString, OsString)> = captured
        .iter()
        .filter(|(key, value)| !value.is_empty() && !present(key))
        .cloned()
        .collect();
    let has_locale =
        |key: &str| present(OsStr::new(key)) || defaults.iter().any(|(k, _)| k.as_os_str() == key);
    if macos && !LOCALE_VARS.iter().any(|key| has_locale(key)) {
        defaults.push(("LC_CTYPE".into(), "en_US.UTF-8".into()));
    }
    defaults
}

pub fn prewarm() {
    #[cfg(unix)]
    {
        let _ = std::thread::Builder::new()
            .name("zeron-shell-env".into())
            .spawn(|| {
                let _ = login_shell_path();
            });
    }
}

#[cfg(any(target_os = "macos", all(unix, test)))]
pub(crate) fn set_fd_nonblocking(fd: std::os::fd::RawFd) -> bool {
    unix::set_nonblocking(fd)
}

#[cfg(unix)]
mod unix {
    use super::{CAPTURED_VARS, CaptureOutcome, Snapshot};
    use std::ffi::OsString;
    use std::io::Read;
    use std::os::fd::AsRawFd;
    use std::os::unix::ffi::{OsStrExt, OsStringExt};
    use std::os::unix::process::CommandExt;
    use std::path::{Path, PathBuf};
    use std::process::Stdio;
    use std::time::{Duration, Instant};

    const BEGIN_MARKER: &str = "__ZERON_SHELL_ENV_BEGIN__";
    const END_MARKER: &str = "__ZERON_SHELL_ENV_END__";
    const MAX_OUTPUT: usize = 2 * 1024 * 1024;
    const ATTEMPT_TIMEOUT: Duration = Duration::from_secs(5);
    const TOTAL_BUDGET: Duration = Duration::from_secs(10);
    const EXIT_FLUSH_GRACE: Duration = Duration::from_millis(250);

    pub(super) fn capture() -> CaptureOutcome {
        if std::env::var_os("ZERON_NO_LOGIN_SHELL").is_some_and(|v| !v.is_empty()) {
            return CaptureOutcome::Failed;
        }
        let deadline = Instant::now() + TOTAL_BUDGET;
        let mut earlier_shell_timed_out = false;
        for shell in user_shells() {
            if Instant::now() >= deadline {
                break;
            }
            let (outcome, timed_out) = snapshot_shell(&shell, ATTEMPT_TIMEOUT, deadline);
            match outcome {
                CaptureOutcome::Full(snapshot) => {
                    return if earlier_shell_timed_out {
                        CaptureOutcome::Fallback(snapshot)
                    } else {
                        CaptureOutcome::Full(snapshot)
                    };
                }
                CaptureOutcome::Fallback(snapshot) => {
                    return CaptureOutcome::Fallback(snapshot);
                }
                CaptureOutcome::Failed => {
                    earlier_shell_timed_out |= timed_out;
                }
            }
            tracing::debug!(shell = %shell.display(), "login shell produced no environment");
        }
        #[cfg(target_os = "macos")]
        if let Some(path) = launchctl_path() {
            return CaptureOutcome::Fallback(Snapshot {
                path: Some(path),
                vars: Vec::new(),
            });
        }
        CaptureOutcome::Failed
    }

    fn user_shells() -> Vec<PathBuf> {
        let mut candidates: Vec<PathBuf> = Vec::new();
        if let Some(s) = std::env::var_os("SHELL").filter(|s| !s.is_empty()) {
            candidates.push(PathBuf::from(s));
        }
        if let Some(p) = passwd_shell() {
            candidates.push(p);
        }
        candidates.push(PathBuf::from("/bin/zsh"));
        candidates.push(PathBuf::from("/bin/bash"));
        candidates.push(PathBuf::from("/bin/sh"));
        let mut seen = std::collections::HashSet::new();
        candidates
            .into_iter()
            .filter(|p| {
                let name = p.file_name().map(|n| n.to_string_lossy().to_string());
                let blocked = matches!(name.as_deref(), Some("nologin" | "false") | None);
                !blocked && is_executable(p) && seen.insert(p.clone())
            })
            .collect()
    }

    fn passwd_shell() -> Option<PathBuf> {
        unsafe {
            let pw = libc::getpwuid(libc::getuid());
            if pw.is_null() || (*pw).pw_shell.is_null() {
                return None;
            }
            let shell = std::ffi::CStr::from_ptr((*pw).pw_shell);
            (!shell.to_bytes().is_empty())
                .then(|| PathBuf::from(std::ffi::OsStr::from_bytes(shell.to_bytes())))
        }
    }

    fn is_executable(p: &Path) -> bool {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    }

    fn shell_name(shell: &Path) -> String {
        shell
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default()
    }

    fn attempt_flag_sets(shell: &Path) -> Vec<Vec<&'static str>> {
        match shell_name(shell).as_str() {
            "csh" | "tcsh" => vec![vec!["-c"]],
            "fish" => vec![vec!["-l", "-c"], vec!["-c"]],
            _ => vec![vec!["-l", "-i", "-c"], vec!["-l", "-c"]],
        }
    }

    fn script(shell: &Path) -> String {
        if shell_name(shell) == "nu" {
            format!("print '{BEGIN_MARKER}'; ^env; print '{END_MARKER}'")
        } else {
            format!("echo {BEGIN_MARKER}; env; echo {END_MARKER}")
        }
    }

    fn snapshot_shell(shell: &Path, timeout: Duration, deadline: Instant) -> (CaptureOutcome, bool) {
        let script = script(shell);
        let mut preferred_timed_out = false;
        let mut any_timed_out = false;
        for (idx, flags) in attempt_flag_sets(shell).into_iter().enumerate() {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break;
            }
            let (output, timed_out) = run_and_capture(shell, &flags, &script, timeout.min(remaining));
            any_timed_out |= timed_out;
            if let Some(snapshot) = parse_snapshot(&output) {
                let outcome = if idx > 0 && preferred_timed_out {
                    CaptureOutcome::Fallback(snapshot)
                } else {
                    CaptureOutcome::Full(snapshot)
                };
                return (outcome, any_timed_out);
            }
            if idx == 0 && timed_out {
                preferred_timed_out = true;
            }
        }
        (CaptureOutcome::Failed, any_timed_out)
    }

    #[cfg(test)]
    pub(super) fn snapshot_path(shell: &Path, timeout: Duration) -> Option<OsString> {
        match snapshot_shell(shell, timeout, Instant::now() + timeout * 4).0 {
            CaptureOutcome::Full(s) | CaptureOutcome::Fallback(s) => s.path,
            CaptureOutcome::Failed => None,
        }
    }

    #[cfg(test)]
    pub(super) fn snapshot_outcome(shell: &Path, timeout: Duration) -> CaptureOutcome {
        snapshot_shell(shell, timeout, Instant::now() + timeout * 4).0
    }

    pub(super) fn set_nonblocking(fd: std::os::fd::RawFd) -> bool {
        let flags = loop {
            let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
            if flags >= 0 {
                break flags;
            }
            if std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted {
                return false;
            }
        };
        loop {
            if unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } >= 0 {
                return true;
            }
            if std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted {
                return false;
            }
        }
    }

    fn run_and_capture(shell: &Path, flags: &[&str], script: &str, timeout: Duration) -> (Vec<u8>, bool) {
        let mut cmd = std::process::Command::new(shell);
        cmd.args(flags)
            .arg(script)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .env("ZERON_RESOLVING_ENVIRONMENT", "1")
            .env("TERM", "dumb");
        unsafe {
            cmd.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
        let Ok(mut child) = cmd.spawn() else {
            return (Vec::new(), false);
        };
        let kill = |child: &mut std::process::Child| {
            unsafe { libc::kill(-(child.id() as i32), libc::SIGKILL) };
            let _ = child.kill();
            let _ = child.wait();
        };
        let Some(pipe) = child.stdout.take() else {
            kill(&mut child);
            return (Vec::new(), false);
        };
        if !set_nonblocking(pipe.as_raw_fd()) {
            drop(pipe);
            kill(&mut child);
            return (Vec::new(), false);
        }
        let mut stdout = Some(pipe);
        let mut buf = Vec::<u8>::new();
        let deadline = Instant::now() + timeout;
        let mut exited_at: Option<Instant> = None;
        let mut timed_out = false;
        let mut scanned = 0usize;
        let mut eof = false;
        let mut chunk = [0u8; 8192];
        loop {
            if !eof && let Some(ref mut pipe) = stdout {
                let mut pfd = libc::pollfd {
                    fd: pipe.as_raw_fd(),
                    events: libc::POLLIN,
                    revents: 0,
                };
                let ready = unsafe { libc::poll(&mut pfd, 1, 20) };
                if ready > 0 {
                    loop {
                        if buf.len() >= MAX_OUTPUT {
                            eof = true;
                            break;
                        }
                        match pipe.read(&mut chunk) {
                            Ok(0) => {
                                eof = true;
                                break;
                            }
                            Ok(n) => {
                                let keep = n.min(MAX_OUTPUT - buf.len());
                                buf.extend_from_slice(&chunk[..keep]);
                            }
                            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                            Err(_) => {
                                eof = true;
                                break;
                            }
                        }
                    }
                } else if ready < 0 {
                    let err = std::io::Error::last_os_error();
                    if err.kind() != std::io::ErrorKind::Interrupted {
                        eof = true;
                    }
                }
                if eof {
                    stdout = None;
                }
            } else {
                let wait = deadline
                    .saturating_duration_since(Instant::now())
                    .min(Duration::from_millis(20));
                if !wait.is_zero() {
                    std::thread::sleep(wait);
                }
            }
            let from = scanned.saturating_sub(END_MARKER.len());
            if find_subslice(&buf[from..], END_MARKER.as_bytes()).is_some() {
                break;
            }
            scanned = buf.len();
            match exited_at {
                Some(_) if eof => break,
                Some(at) if at.elapsed() >= EXIT_FLUSH_GRACE => break,
                Some(_) => {}
                None => match child.try_wait() {
                    Ok(Some(_)) => {
                        exited_at = Some(Instant::now());
                        if eof {
                            break;
                        }
                    }
                    Ok(None) if Instant::now() >= deadline => {
                        timed_out = true;
                        break;
                    }
                    Ok(None) => {}
                    Err(_) => break,
                },
            }
        }
        drop(stdout);
        if exited_at.is_none() {
            if timed_out {
                kill(&mut child);
            } else {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
        (buf, timed_out)
    }

    #[cfg(target_os = "macos")]
    fn launchctl_path() -> Option<OsString> {
        let mut child = std::process::Command::new("/bin/launchctl")
            .args(["getenv", "PATH"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let deadline = Instant::now() + Duration::from_secs(2);
        while child.try_wait().ok()?.is_none() {
            if Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let mut out = Vec::new();
        child.stdout.take()?.read_to_end(&mut out).ok()?;
        let trimmed = out.trim_ascii();
        (!trimmed.is_empty()).then(|| OsString::from_vec(trimmed.to_vec()))
    }

    fn parse_snapshot(output: &[u8]) -> Option<Snapshot> {
        let begin = rfind_subslice(output, BEGIN_MARKER.as_bytes())?;
        let after = &output[begin + BEGIN_MARKER.len()..];
        let end = find_subslice(after, END_MARKER.as_bytes())?;
        let mut snapshot = Snapshot::default();
        for line in after[..end].split(|b| *b == b'\n') {
            let line = line.strip_suffix(b"\r").unwrap_or(line);
            let Some(eq) = line.iter().position(|b| *b == b'=') else {
                continue;
            };
            let (key, value) = (&line[..eq], &line[eq + 1..]);
            if value.is_empty() {
                continue;
            }
            if key == b"PATH" {
                snapshot
                    .path
                    .get_or_insert_with(|| OsString::from_vec(value.to_vec()));
            } else if CAPTURED_VARS.iter().any(|name| name.as_bytes() == key)
                && !snapshot.vars.iter().any(|(k, _)| k.as_bytes() == key)
            {
                snapshot.vars.push((
                    OsString::from_vec(key.to_vec()),
                    OsString::from_vec(value.to_vec()),
                ));
            }
        }
        snapshot.path.is_some().then_some(snapshot)
    }

    fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
        haystack
            .windows(needle.len())
            .position(|window| window == needle)
    }

    fn rfind_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
        haystack
            .windows(needle.len())
            .rposition(|window| window == needle)
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::os::unix::fs::PermissionsExt;

        fn fake_shell(dir: &Path, body: &str) -> PathBuf {
            let path = dir.join("fake-shell");
            std::fs::write(&path, body).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            path
        }

        const RUN_PAYLOAD: &str = r#"
while [ "$#" -gt 0 ]; do
  if [ "$1" = "-c" ]; then shift; exec /bin/sh -c "$1"; fi
  shift
done
exit 1
"#;

        #[test]
        fn parses_path_between_markers() {
            let output = format!(
                "rc noise\n{BEGIN_MARKER}\nHOME=/home/u\nPATH=/custom/bin:/usr/bin\nX=y\n{END_MARKER}\ntrailing"
            );
            let path = parse_snapshot(output.as_bytes()).unwrap().path.unwrap();
            assert_eq!(path, OsString::from("/custom/bin:/usr/bin"));
        }

        #[test]
        fn captures_tls_ssh_and_locale_variables_but_nothing_else() {
            let output = format!(
                "{BEGIN_MARKER}\nPATH=/bin\nSSL_CERT_FILE=/etc/corp.pem\nNODE_EXTRA_CA_CERTS=/etc/corp.pem\n\
                 SSH_AUTH_SOCK=/tmp/agent.sock\nLANG=de_DE.UTF-8\nSECRET_TOKEN=nope\nSSL_CERT_DIR=\n{END_MARKER}\n"
            );
            let snapshot = parse_snapshot(output.as_bytes()).unwrap();
            let keys: Vec<_> = snapshot
                .vars
                .iter()
                .map(|(k, v)| format!("{}={}", k.to_string_lossy(), v.to_string_lossy()))
                .collect();
            assert_eq!(
                keys,
                [
                    "SSL_CERT_FILE=/etc/corp.pem",
                    "NODE_EXTRA_CA_CERTS=/etc/corp.pem",
                    "SSH_AUTH_SOCK=/tmp/agent.sock",
                    "LANG=de_DE.UTF-8",
                ]
            );
            let output = format!("{BEGIN_MARKER}\nLANG=C\n{END_MARKER}\n");
            assert!(parse_snapshot(output.as_bytes()).is_none());
        }

        #[test]
        fn ignores_marker_echoed_by_init() {
            let output =
                format!("{BEGIN_MARKER}\ngarbage\n{BEGIN_MARKER}\nPATH=/real/bin\n{END_MARKER}\n");
            let path = parse_snapshot(output.as_bytes()).unwrap().path.unwrap();
            assert_eq!(path, OsString::from("/real/bin"));
        }

        #[test]
        fn nushell_gets_a_script_it_prints() {
            assert!(script(Path::new("/opt/homebrew/bin/nu")).starts_with("print '"));
            assert!(script(Path::new("/opt/homebrew/bin/nu")).contains("^env"));
            assert!(script(Path::new("/bin/zsh")).starts_with("echo "));
        }

        #[test]
        fn snapshots_path_from_fake_shell() {
            let dir = tempfile::tempdir().unwrap();
            let shell = fake_shell(
                dir.path(),
                &format!(
                    "#!/bin/sh\nPATH=\"/zeron-test/custom/bin:/usr/bin:/bin\"; export PATH\n{RUN_PAYLOAD}"
                ),
            );
            let path = snapshot_path(&shell, Duration::from_secs(10)).unwrap();
            let path = path.to_string_lossy();
            assert!(path.starts_with("/zeron-test/custom/bin:"), "got: {path}");
        }

        #[test]
        fn probe_runs_in_its_own_session() {
            let dir = tempfile::tempdir().unwrap();
            let shell = fake_shell(
                dir.path(),
                &format!(
                    "#!/bin/sh\nsid=$(python3 -c 'import os; print(os.getsid(0))')\n\
                     echo {BEGIN_MARKER}; echo \"PATH=/sid/$sid\"; echo {END_MARKER}\n"
                ),
            );
            let path = snapshot_path(&shell, Duration::from_secs(10)).unwrap();
            let sid: i32 = path
                .to_string_lossy()
                .strip_prefix("/sid/")
                .and_then(|rest| rest.split(':').next())
                .and_then(|sid| sid.parse().ok())
                .expect("session id reported");
            assert_ne!(sid, unsafe { libc::getsid(0) });
        }

        #[test]
        fn falls_back_when_interactive_attempt_hangs() {
            let dir = tempfile::tempdir().unwrap();
            let shell = fake_shell(
                dir.path(),
                &format!(
                    "#!/bin/sh\ncase \" $* \" in *\" -i \"*) sleep 60;; esac\nPATH=\"/zeron-test/fallback/bin:/usr/bin:/bin\"; export PATH\n{RUN_PAYLOAD}"
                ),
            );
            let start = Instant::now();
            let outcome = snapshot_outcome(&shell, Duration::from_secs(1));
            let CaptureOutcome::Fallback(snapshot) = outcome else {
                panic!("interactive timeout fallback must stay retryable as Fallback");
            };
            let path = snapshot.path.unwrap();
            assert!(
                path.to_string_lossy()
                    .starts_with("/zeron-test/fallback/bin"),
                "got: {}",
                path.to_string_lossy()
            );
            assert!(start.elapsed() < Duration::from_secs(15));
        }

        #[test]
        fn gives_up_on_a_shell_that_never_answers() {
            let dir = tempfile::tempdir().unwrap();
            let shell = fake_shell(dir.path(), "#!/bin/sh\nsleep 60\n");
            let start = Instant::now();
            assert!(snapshot_path(&shell, Duration::from_millis(300)).is_none());
            assert!(start.elapsed() < Duration::from_secs(5));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pairs(values: &[(&str, &str)]) -> Vec<(OsString, OsString)> {
        values
            .iter()
            .map(|(k, v)| (OsString::from(k), OsString::from(v)))
            .collect()
    }

    #[test]
    fn captured_variables_fill_only_what_our_environment_lacks() {
        let captured = pairs(&[
            ("SSL_CERT_FILE", "/etc/corp.pem"),
            ("SSH_AUTH_SOCK", "/tmp/shell-agent"),
        ]);
        let ours = |key: &OsStr| key == "SSH_AUTH_SOCK" || key == "LANG";
        assert_eq!(
            defaults_for(&captured, ours, true),
            pairs(&[("SSL_CERT_FILE", "/etc/corp.pem")])
        );
    }

    #[test]
    fn macos_gets_a_utf8_ctype_only_without_any_locale() {
        assert_eq!(
            defaults_for(&[], |_| false, true),
            pairs(&[("LC_CTYPE", "en_US.UTF-8")])
        );
        assert_eq!(
            defaults_for(&pairs(&[("LANG", "fr_FR.UTF-8")]), |_| false, true),
            pairs(&[("LANG", "fr_FR.UTF-8")])
        );
        assert!(defaults_for(&[], |key| key == "LC_ALL", true).is_empty());
        assert!(defaults_for(&[], |_| false, false).is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn failed_capture_retries_after_cooldown_and_caches_success() {
        static TEST_CACHE: OnceLock<Snapshot> = OnceLock::new();
        static TEST_FALLBACK: OnceLock<Snapshot> = OnceLock::new();
        let retry = std::sync::Mutex::new(CaptureState {
            failures: 0,
            retry_at: None,
            in_flight: false,
        });
        let done = std::sync::Condvar::new();
        let calls = std::sync::atomic::AtomicUsize::new(0);
        let run = |outcome: CaptureOutcome, cooldown: std::time::Duration| {
            snapshot_with(&TEST_CACHE, &TEST_FALLBACK, &retry, &done, cooldown, 3, || {
                calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                outcome
            })
        };
        assert!(!probe_inconclusive_with(&TEST_CACHE, &retry, 3));
        let fallback = run(
            CaptureOutcome::Fallback(Snapshot {
                path: Some(OsString::from("/usr/bin")),
                vars: Vec::new(),
            }),
            std::time::Duration::from_secs(60),
        )
        .expect("fallback PATH served immediately");
        assert_eq!(fallback.path.as_deref(), Some(OsStr::new("/usr/bin")));
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert!(probe_inconclusive_with(&TEST_CACHE, &retry, 3));
        let during_cooldown = run(
            CaptureOutcome::Full(Snapshot {
                path: Some(OsString::from("/custom/bin")),
                vars: Vec::new(),
            }),
            std::time::Duration::from_secs(60),
        )
        .expect("fallback PATH reused during cooldown");
        assert_eq!(during_cooldown.path.as_deref(), Some(OsStr::new("/usr/bin")));
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
        retry.lock().unwrap().retry_at = Some(std::time::Instant::now());
        let found = run(
            CaptureOutcome::Full(Snapshot {
                path: Some(OsString::from("/custom/bin")),
                vars: Vec::new(),
            }),
            std::time::Duration::from_secs(60),
        )
        .expect("recovered after cooldown");
        assert_eq!(found.path.as_deref(), Some(OsStr::new("/custom/bin")));
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 2);
        assert!(!probe_inconclusive_with(&TEST_CACHE, &retry, 3));
        let cached = run(CaptureOutcome::Failed, std::time::Duration::from_secs(60))
            .expect("cached permanently");
        assert_eq!(cached.path.as_deref(), Some(OsStr::new("/custom/bin")));
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 2);
    }

    #[cfg(unix)]
    #[test]
    fn failed_capture_stops_retrying_after_max_attempts_and_releases_pipe_when_descendant_lingers() {
        use std::os::unix::fs::PermissionsExt;
        static EXHAUSTED_CACHE: OnceLock<Snapshot> = OnceLock::new();
        static EXHAUSTED_FALLBACK: OnceLock<Snapshot> = OnceLock::new();
        let retry = std::sync::Mutex::new(CaptureState {
            failures: 0,
            retry_at: None,
            in_flight: false,
        });
        let done = std::sync::Condvar::new();
        let calls = std::sync::atomic::AtomicUsize::new(0);
        for expected in 1..=2 {
            assert!(snapshot_with(
                &EXHAUSTED_CACHE,
                &EXHAUSTED_FALLBACK,
                &retry,
                &done,
                std::time::Duration::ZERO,
                2,
                || {
                    calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    CaptureOutcome::Failed
                },
            )
            .is_none());
            assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), expected);
        }
        assert!(!probe_inconclusive_with(&EXHAUSTED_CACHE, &retry, 2));
        assert!(snapshot_with(
            &EXHAUSTED_CACHE,
            &EXHAUSTED_FALLBACK,
            &retry,
            &done,
            std::time::Duration::ZERO,
            2,
            || {
                calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                CaptureOutcome::Full(Snapshot::default())
            },
        )
        .is_none());
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 2);

        retry.lock().unwrap().retry_at =
            Some(std::time::Instant::now() + std::time::Duration::from_secs(60));
        allow_explicit_retry_with(&EXHAUSTED_CACHE, &retry, 2);
        assert!(snapshot_with(
            &EXHAUSTED_CACHE,
            &EXHAUSTED_FALLBACK,
            &retry,
            &done,
            std::time::Duration::from_secs(60),
            2,
            || {
                calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                CaptureOutcome::Full(Snapshot {
                    path: Some(OsString::from("/recovered/bin")),
                    vars: Vec::new(),
                })
            },
        )
        .is_none());
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 2);

        retry.lock().unwrap().retry_at = Some(std::time::Instant::now());
        allow_explicit_retry_with(&EXHAUSTED_CACHE, &retry, 2);
        let recovered = snapshot_with(
            &EXHAUSTED_CACHE,
            &EXHAUSTED_FALLBACK,
            &retry,
            &done,
            std::time::Duration::from_secs(60),
            2,
            || {
                calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                CaptureOutcome::Full(Snapshot {
                    path: Some(OsString::from("/recovered/bin")),
                    vars: Vec::new(),
                })
            },
        )
        .expect("explicit retry after cooldown recovers login-shell PATH");
        assert_eq!(
            recovered.path.as_deref(),
            Some(OsStr::new("/recovered/bin"))
        );
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 3);

        allow_explicit_retry_with(&EXHAUSTED_CACHE, &retry, 2);
        let kept = snapshot_with(
            &EXHAUSTED_CACHE,
            &EXHAUSTED_FALLBACK,
            &retry,
            &done,
            std::time::Duration::ZERO,
            2,
            || {
                calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                CaptureOutcome::Failed
            },
        )
        .expect("successful capture stays cached for process lifetime");
        assert_eq!(kept.path.as_deref(), Some(OsStr::new("/recovered/bin")));
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 3);

        static CONCURRENT_CACHE: OnceLock<Snapshot> = OnceLock::new();
        static CONCURRENT_FALLBACK: OnceLock<Snapshot> = OnceLock::new();
        let shared = std::sync::Arc::new((
            std::sync::Mutex::new(CaptureState {
                failures: 0,
                retry_at: None,
                in_flight: false,
            }),
            std::sync::Condvar::new(),
        ));
        let first_fb = snapshot_with(
            &CONCURRENT_CACHE,
            &CONCURRENT_FALLBACK,
            &shared.0,
            &shared.1,
            std::time::Duration::ZERO,
            3,
            || {
                CaptureOutcome::Fallback(Snapshot {
                    path: Some(OsString::from("/fallback/bin")),
                    vars: Vec::new(),
                })
            },
        )
        .expect("initial fallback cached");
        assert_eq!(first_fb.path.as_deref(), Some(OsStr::new("/fallback/bin")));
        let (entered_tx, entered_rx) = std::sync::mpsc::channel::<()>();
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
        let shared_bg = shared.clone();
        let handle = std::thread::spawn(move || {
            snapshot_with(
                &CONCURRENT_CACHE,
                &CONCURRENT_FALLBACK,
                &shared_bg.0,
                &shared_bg.1,
                std::time::Duration::from_secs(60),
                3,
                || {
                    let _ = entered_tx.send(());
                    let _ = release_rx.recv();
                    CaptureOutcome::Full(Snapshot {
                        path: Some(OsString::from("/full/bin")),
                        vars: Vec::new(),
                    })
                },
            )
            .and_then(|s| s.path.clone())
        });
        entered_rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .expect("retry entered capture outside mutex");
        let check_started = std::time::Instant::now();
        let concurrent_fb = snapshot_with(
            &CONCURRENT_CACHE,
            &CONCURRENT_FALLBACK,
            &shared.0,
            &shared.1,
            std::time::Duration::ZERO,
            3,
            || panic!("concurrent caller must not launch duplicate capture"),
        )
        .expect("concurrent caller gets fallback immediately");
        assert_eq!(
            concurrent_fb.path.as_deref(),
            Some(OsStr::new("/fallback/bin"))
        );
        assert!(probe_inconclusive_with(&CONCURRENT_CACHE, &shared.0, 3));
        assert_eq!(retry_after_ms_with(&CONCURRENT_CACHE, &shared.0, 3), Some(2_000));
        assert!(
            check_started.elapsed() < std::time::Duration::from_millis(200),
            "concurrent lookup must not block on in-flight retry capture"
        );
        let _ = release_tx.send(());
        assert_eq!(
            handle.join().unwrap().as_deref(),
            Some(OsStr::new("/full/bin"))
        );
        assert!(!probe_inconclusive_with(&CONCURRENT_CACHE, &shared.0, 3));
        assert_eq!(retry_after_ms_with(&CONCURRENT_CACHE, &shared.0, 3), None);

        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("leaky-shell");
        std::fs::write(&script, "#!/bin/sh\nsleep 2 &\nexit 0\n").unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let started = std::time::Instant::now();
        let captured = unix::snapshot_path(&script, std::time::Duration::from_secs(2));
        assert!(captured.is_none());
        assert!(started.elapsed() < std::time::Duration::from_secs(2));

        let pid_file = dir.path().join("helper.pid");
        let helper_shell = dir.path().join("helper-shell");
        std::fs::write(
            &helper_shell,
            format!(
                "#!/bin/sh\n\
                 sleep 10 >/dev/null 2>&1 &\n\
                 echo $! > '{}'\n\
                 printf '__ZERON_SHELL_ENV_BEGIN__\\nPATH=/helper/bin\\n__ZERON_SHELL_ENV_END__\\n'\n\
                 sleep 5\n",
                pid_file.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&helper_shell, std::fs::Permissions::from_mode(0o755)).unwrap();
        let got = unix::snapshot_path(&helper_shell, std::time::Duration::from_secs(2));
        assert_eq!(got.as_deref(), Some(OsStr::new("/helper/bin")));
        let helper_pid: i32 = std::fs::read_to_string(&pid_file)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        let alive = unsafe { libc::kill(helper_pid, 0) } == 0;
        unsafe { libc::kill(helper_pid, libc::SIGKILL) };
        assert!(alive, "complete capture must not kill background helpers in shell process group");

        let stuck_pid_file = dir.path().join("stuck-helper.pid");
        let redirect_shell = dir.path().join("redirect-shell");
        std::fs::write(
            &redirect_shell,
            format!(
                "#!/bin/sh\n\
                 sleep 10 >/dev/null 2>&1 &\n\
                 echo $! > '{}'\n\
                 exec >/dev/null\n\
                 wait\n",
                stuck_pid_file.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&redirect_shell, std::fs::Permissions::from_mode(0o755)).unwrap();
        let redirect_started = std::time::Instant::now();
        let redirect_got =
            unix::snapshot_path(&redirect_shell, std::time::Duration::from_millis(400));
        assert!(redirect_got.is_none());
        assert!(
            redirect_started.elapsed() >= std::time::Duration::from_millis(350),
            "incomplete EOF must wait for timeout instead of exiting early"
        );
        let stuck_pid: i32 = std::fs::read_to_string(&stuck_pid_file)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        let mut still_alive = true;
        for _ in 0..50 {
            if unsafe { libc::kill(stuck_pid, 0) } != 0 {
                still_alive = false;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        if still_alive {
            unsafe { libc::kill(stuck_pid, libc::SIGKILL) };
        }
        assert!(
            !still_alive,
            "timed-out incomplete capture after EOF must kill stuck helper in shell process group"
        );

        assert!(!unix::set_nonblocking(-1));
        let mut fds = [-1 as libc::c_int; 2];
        assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0);
        let ok = unix::set_nonblocking(fds[0]);
        let flags = unsafe { libc::fcntl(fds[0], libc::F_GETFL) };
        unsafe {
            libc::close(fds[0]);
            libc::close(fds[1]);
        }
        assert!(ok);
        assert!(flags >= 0 && (flags & libc::O_NONBLOCK) != 0);
    }
}
