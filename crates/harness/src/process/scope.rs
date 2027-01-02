use std::collections::HashMap;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use super::Command;

pub const SLICE: &str = "app-zeron.slice";
pub const DISABLE_ENV: &str = "ZERON_AGENT_SCOPES";
const CHILD_WAIT_MS: i32 = 3_000;
const PLACE_TIMEOUT: Duration = Duration::from_millis(2_500);

static PLACED: Mutex<Vec<(i32, String)>> = Mutex::new(Vec::new());
static SEQUENCE: AtomicU64 = AtomicU64::new(0);

fn placed() -> std::sync::MutexGuard<'static, Vec<(i32, String)>> {
    PLACED
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        if std::env::var_os(DISABLE_ENV).is_some_and(|value| value == "0") {
            return false;
        }
        let bus = std::env::var_os("XDG_RUNTIME_DIR")
            .map(|dir| Path::new(&dir).join("bus").exists())
            .unwrap_or(false);
        let managed = std::fs::read_to_string("/proc/self/cgroup")
            .ok()
            .and_then(|text| unified_path(&text).map(str::to_owned))
            .is_some_and(|path| under_user_manager(&path));
        let on = bus && managed && busctl().is_some();
        if !on {
            tracing::info!(
                bus,
                managed,
                busctl = busctl().is_some(),
                "agents stay in the engine's cgroup (no systemd user manager to give them scopes)"
            );
        }
        on
    })
}

fn busctl() -> Option<&'static Path> {
    static BUSCTL: OnceLock<Option<PathBuf>> = OnceLock::new();
    BUSCTL
        .get_or_init(|| {
            let path = std::env::var_os("PATH").unwrap_or_default();
            std::env::split_paths(&path)
                .chain([PathBuf::from("/usr/bin"), PathBuf::from("/bin")])
                .map(|dir| dir.join("busctl"))
                .find(|candidate| candidate.is_file())
        })
        .as_deref()
}

fn unified_path(text: &str) -> Option<&str> {
    text.lines().find_map(|line| line.strip_prefix("0::"))
}

fn under_user_manager(path: &str) -> bool {
    path.split('/')
        .any(|part| part.starts_with("user@") && part.ends_with(".service"))
}

fn unit_name(engine: u32, sequence: u64) -> String {
    format!("zeron-agent-{engine}-{sequence}.scope")
}

pub struct Armed {
    _pid_w: OwnedFd,
    _ack_r: OwnedFd,
}

pub fn arm(command: &mut Command, label: &str) -> Option<Armed> {
    if !enabled() {
        return None;
    }
    let (pid_r, pid_w) = pipe()?;
    let (ack_r, ack_w) = pipe()?;
    let unit = unit_name(std::process::id(), SEQUENCE.fetch_add(1, Ordering::Relaxed));
    let description = format!("Zeron agent: {label}");
    let helper = std::thread::Builder::new()
        .name("zeron-agent-scope".into())
        .spawn(move || helper(pid_r, ack_w, unit, description));
    if let Err(error) = helper {
        tracing::warn!(%error, "no thread to place the agent in a scope; it stays in the engine's cgroup");
        return None;
    }
    let (child_pid_w, child_ack_r) = (pid_w.as_raw_fd(), ack_r.as_raw_fd());
    unsafe {
        command.pre_exec(move || {
            wait_for_scope(child_pid_w, child_ack_r);
            Ok(())
        });
    }
    Some(Armed {
        _pid_w: pid_w,
        _ack_r: ack_r,
    })
}

fn pipe() -> Option<(OwnedFd, OwnedFd)> {
    let mut fds = [0 as RawFd; 2];
    if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
        tracing::warn!(error = %std::io::Error::last_os_error(), "no pipe for the agent's scope handoff");
        return None;
    }
    Some(unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) })
}

const AGENT_OOM_SCORE_ADJ: &[u8] = b"300";

fn wait_for_scope(pid_w: RawFd, ack_r: RawFd) {
    let adj = unsafe {
        libc::open(
            c"/proc/self/oom_score_adj".as_ptr(),
            libc::O_WRONLY | libc::O_CLOEXEC,
        )
    };
    if adj >= 0 {
        unsafe {
            libc::write(
                adj,
                AGENT_OOM_SCORE_ADJ.as_ptr().cast(),
                AGENT_OOM_SCORE_ADJ.len(),
            );
            libc::close(adj);
        }
    }
    let pid = unsafe { libc::getpid() }.to_ne_bytes();
    if unsafe { libc::write(pid_w, pid.as_ptr().cast(), pid.len()) } != pid.len() as isize {
        return;
    }
    let mut ready = libc::pollfd {
        fd: ack_r,
        events: libc::POLLIN,
        revents: 0,
    };
    for _ in 0..4 {
        let polled = unsafe { libc::poll(&mut ready, 1, CHILD_WAIT_MS) };
        if polled >= 0 {
            break;
        }
        if std::io::Error::last_os_error().raw_os_error() != Some(libc::EINTR) {
            return;
        }
    }
    if ready.revents & (libc::POLLIN | libc::POLLHUP) != 0 {
        let mut byte = 0u8;
        unsafe { libc::read(ack_r, (&mut byte as *mut u8).cast(), 1) };
    }
}

fn helper(pid_r: OwnedFd, ack_w: OwnedFd, unit: String, description: String) {
    let mut bytes = [0u8; 4];
    let mut read = 0;
    while read < bytes.len() {
        let n = unsafe {
            libc::read(
                pid_r.as_raw_fd(),
                bytes[read..].as_mut_ptr().cast(),
                bytes.len() - read,
            )
        };
        if n > 0 {
            read += n as usize;
        } else if n == 0 || std::io::Error::last_os_error().raw_os_error() != Some(libc::EINTR) {
            return;
        }
    }
    let pid = i32::from_ne_bytes(bytes);
    let started = Instant::now();
    match place(pid, &unit, &description) {
        Ok(()) => {
            placed().push((pid, unit.clone()));
            tracing::debug!(
                pid,
                unit,
                elapsed_ms = started.elapsed().as_millis() as u64,
                "agent placed in its own scope"
            );
        }
        Err(error) => {
            tracing::warn!(pid, unit, error, "agent stays in the engine's cgroup");
        }
    }
    let go = [1u8];
    unsafe { libc::write(ack_w.as_raw_fd(), go.as_ptr().cast(), 1) };
    drop(ack_w);
    tune_slice();
}

const GIB: u64 = 1 << 30;
static SLICE_TUNED: Mutex<Option<Instant>> = Mutex::new(None);

fn slice_limits(total: u64, swap: u64) -> (Option<u64>, u64) {
    let high = (swap > 0).then(|| total.saturating_sub(6 * GIB).max(total / 2));
    let max = total.saturating_sub(4 * GIB).max(total / 4 * 3);
    (high, max)
}

fn meminfo() -> Option<(u64, u64)> {
    let text = std::fs::read_to_string("/proc/meminfo").ok()?;
    let field = |name: &str| {
        text.lines()
            .find_map(|line| {
                line.strip_prefix(name)?
                    .trim()
                    .strip_suffix("kB")?
                    .trim()
                    .parse::<u64>()
                    .ok()
            })
            .map(|kb| kb * 1024)
    };
    Some((field("MemTotal:")?, field("SwapTotal:").unwrap_or(0)))
}

fn tune_slice() {
    {
        let mut tuned = SLICE_TUNED
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if tuned.is_some_and(|at| at.elapsed() < Duration::from_secs(60)) {
            return;
        }
        *tuned = Some(Instant::now());
    }
    let (Some((total, swap)), Some(busctl)) = (meminfo(), busctl()) else {
        return;
    };
    let (high, max) = slice_limits(total, swap);
    let high = high.unwrap_or(u64::MAX).to_string();
    let max = max.to_string();
    let output = std::process::Command::new(busctl)
        .args([
            "--user",
            "--timeout=2",
            "call",
            "org.freedesktop.systemd1",
            "/org/freedesktop/systemd1",
            "org.freedesktop.systemd1.Manager",
            "SetUnitProperties",
            "sba(sv)",
            SLICE,
            "true",
            "2",
            "MemoryHigh",
            "t",
            &high,
            "MemoryMax",
            "t",
            &max,
        ])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .output();
    match output {
        Ok(output) if output.status.success() => {
            tracing::debug!(
                slice = SLICE,
                memory_high = high,
                memory_max = max,
                "agent slice limits set"
            );
        }
        Ok(output) => tracing::warn!(
            slice = SLICE,
            error = %String::from_utf8_lossy(&output.stderr).trim(),
            "couldn't set the agent slice's memory limits"
        ),
        Err(error) => {
            tracing::warn!(slice = SLICE, %error, "couldn't set the agent slice's memory limits")
        }
    }
}

fn place(pid: i32, unit: &str, description: &str) -> Result<(), String> {
    let busctl = busctl().ok_or("no busctl")?;
    let pid_text = pid.to_string();
    let output = std::process::Command::new(busctl)
        .args([
            "--user",
            "--timeout=2",
            "call",
            "org.freedesktop.systemd1",
            "/org/freedesktop/systemd1",
            "org.freedesktop.systemd1.Manager",
            "StartTransientUnit",
            "ssa(sv)a(sa(sv))",
            unit,
            "fail",
            "4",
            "PIDs",
            "au",
            "1",
            &pid_text,
            "Slice",
            "s",
            SLICE,
            "Description",
            "s",
            description,
            "OOMPolicy",
            "s",
            "continue",
            "0",
        ])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .output()
        .map_err(|error| format!("busctl: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "StartTransientUnit: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let suffix = format!("/{unit}");
    let deadline = Instant::now() + PLACE_TIMEOUT;
    loop {
        let moved = std::fs::read_to_string(format!("/proc/{pid}/cgroup"))
            .ok()
            .is_some_and(|text| unified_path(&text).is_some_and(|path| path.ends_with(&suffix)));
        if moved {
            return Ok(());
        }
        if Instant::now() > deadline {
            return Err("the scope didn't take the agent in time".into());
        }
        std::thread::sleep(Duration::from_millis(3));
    }
}

pub fn forget(pid: i32) {
    placed().retain(|(placed_pid, _)| *placed_pid != pid);
}

pub fn take_oom_kill() -> bool {
    if !enabled() {
        return false;
    }
    let prefix = format!("zeron-agent-{}-", std::process::id());
    let mut found = false;
    for unit in failed_units(&format!("{prefix}*.scope")) {
        if unit_result(&unit).as_deref() == Some("oom-kill") {
            found = true;
        }
        reset_failed(&unit);
        if found {
            break;
        }
    }
    found
}

pub fn reset_stale() {
    if !enabled() {
        return;
    }
    let ours = format!("zeron-agent-{}-", std::process::id());
    for unit in failed_units("zeron-agent-*.scope") {
        if !unit.starts_with(&ours) {
            reset_failed(&unit);
        }
    }
}

fn systemctl(args: &[&str]) -> Option<String> {
    let output = std::process::Command::new("systemctl")
        .arg("--user")
        .args(args)
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}

fn failed_units(pattern: &str) -> Vec<String> {
    systemctl(&[
        "list-units",
        "--state=failed",
        "--plain",
        "--no-legend",
        "--full",
        pattern,
    ])
    .map(|text| parse_unit_list(&text))
    .unwrap_or_default()
}

fn parse_unit_list(text: &str) -> Vec<String> {
    text.lines()
        .filter_map(|line| line.split_whitespace().next())
        .filter(|unit| unit.ends_with(".scope"))
        .map(str::to_owned)
        .collect()
}

fn unit_result(unit: &str) -> Option<String> {
    systemctl(&["show", "--property=Result", "--value", unit]).map(|text| text.trim().to_owned())
}

fn reset_failed(unit: &str) {
    let _ = systemctl(&["reset-failed", unit]);
}

pub fn units() -> HashMap<i32, String> {
    placed().iter().cloned().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_unified_cgroup_path() {
        let text = "12:pids:/legacy\n0::/user.slice/user-1000.slice/user@1000.service/app.slice/app-x.scope\n";
        let path = unified_path(text).unwrap();
        assert!(path.ends_with("/app-x.scope"));
        assert!(under_user_manager(path));
        assert!(!under_user_manager("/system.slice/zeron.service"));
        assert!(!under_user_manager(
            "/user.slice/user-1000.slice/session-3.scope"
        ));
    }

    #[test]
    fn unit_names_are_per_engine_and_unique() {
        assert_eq!(unit_name(42, 7), "zeron-agent-42-7.scope");
    }

    #[test]
    fn slice_limits_leave_headroom() {
        let (high, max) = slice_limits(62 * GIB, 64 * GIB);
        assert_eq!(high, Some(56 * GIB));
        assert_eq!(max, 58 * GIB);
        let (high, max) = slice_limits(16 * GIB, 8 * GIB);
        assert_eq!(high, Some(10 * GIB));
        assert_eq!(max, 12 * GIB);
        let (high, max) = slice_limits(4 * GIB, GIB);
        assert_eq!(high, Some(2 * GIB));
        assert_eq!(max, 3 * GIB);
        assert_eq!(slice_limits(32 * GIB, 0).0, None);
    }

    #[test]
    fn parses_failed_unit_listings() {
        let text = "zeron-agent-1-3.scope loaded failed failed Zeron agent: claude\nzeron-agent-1-9.scope loaded failed failed Zeron agent: codex\n";
        assert_eq!(
            parse_unit_list(text),
            vec!["zeron-agent-1-3.scope", "zeron-agent-1-9.scope"]
        );
        assert!(parse_unit_list("").is_empty());
    }

    #[test]
    fn a_spawned_agent_gets_its_own_scope() {
        if !enabled() {
            eprintln!("skipped: no systemd user manager here");
            return;
        }
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let mut command = Command::new("/bin/sh");
            command.args(["-c", "sleep 30 & cat /proc/self/cgroup; wait"]);
            command.stdout(std::process::Stdio::piped());
            command.kill_on_drop(true);
            let mut child = super::super::registry::spawn(&mut command).unwrap();
            let pid = child.id().unwrap() as i32;
            let own = std::fs::read_to_string(format!("/proc/{pid}/cgroup")).unwrap();
            let own = unified_path(&own).unwrap().to_owned();
            assert!(own.contains("/app-zeron.slice/zeron-agent-"), "{own}");
            assert_eq!(
                units().get(&pid).map(|unit| own.ends_with(unit.as_str())),
                Some(true)
            );
            let score = std::fs::read_to_string(format!("/proc/{pid}/oom_score_adj")).unwrap();
            let engine_score = std::fs::read_to_string("/proc/self/oom_score_adj").unwrap();
            if engine_score.trim().parse::<i32>().unwrap_or(0) <= 300 {
                assert_eq!(score.trim(), "300");
            }
            let mut out = String::new();
            let mut stdout = tokio::io::BufReader::new(child.stdout.take().unwrap());
            tokio::time::timeout(
                Duration::from_secs(10),
                tokio::io::AsyncBufReadExt::read_line(&mut stdout, &mut out),
            )
            .await
            .expect("the agent printed nothing")
            .unwrap();
            let reported = unified_path(&out).unwrap_or_default();
            assert_eq!(reported, own, "the agent's child is in another cgroup");
            let _ = child.kill().await;
        });
    }
}
