#[cfg(not(windows))]
pub use std::process::Stdio;
#[cfg(not(windows))]
pub use tokio::process::{Child, ChildStdin, ChildStdout, Command};
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) mod cmd_shim;

pub fn npm_shim_target(shim: &std::path::Path) -> Option<std::path::PathBuf> {
    use std::io::Read as _;
    let is_shim = shim
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("cmd") || ext.eq_ignore_ascii_case("bat"));
    if !is_shim {
        return None;
    }
    let file = std::fs::File::open(shim).ok()?;
    if file.metadata().ok()?.len() > cmd_shim::MAX_SHIM_BYTES {
        return None;
    }
    let mut contents = String::new();
    file.take(cmd_shim::MAX_SHIM_BYTES)
        .read_to_string(&mut contents)
        .ok()?;
    let relative = match cmd_shim::parse(&contents)? {
        cmd_shim::ShimTarget::Exe(relative) => relative,
        cmd_shim::ShimTarget::Node { script, .. } => script,
    };
    let mut target = shim.parent()?.to_path_buf();
    target.extend(relative.split(['\\', '/']).filter(|part| !part.is_empty()));
    Some(target)
}
#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::{Child, ChildStdin, ChildStdout, Command, Stdio};

#[cfg(any(windows, test))]
const SPAWN_RETRY_DELAYS: [std::time::Duration; 3] = [
    std::time::Duration::from_millis(100),
    std::time::Duration::from_millis(300),
    std::time::Duration::from_millis(1000),
];

#[cfg(any(windows, test))]
fn sleep_off_runtime(delay: std::time::Duration) {
    match tokio::runtime::Handle::try_current() {
        Ok(handle) if handle.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread => {
            tokio::task::block_in_place(|| std::thread::sleep(delay));
        }
        _ => std::thread::sleep(delay),
    }
}

#[cfg(any(windows, test))]
fn spawn_retryable(error: &std::io::Error, image_age: Option<std::time::Duration>) -> bool {
    match error.raw_os_error() {
        Some(32 | 33) => true,
        Some(5) => image_age.is_some_and(|age| age < std::time::Duration::from_secs(60)),
        _ => false,
    }
}

pub(crate) fn ignores_stdin_eof(child: &mut Child) {
    #[cfg(windows)]
    child.ignore_stdin_eof();
    #[cfg(not(windows))]
    let _ = child;
}

#[cfg(unix)]
pub(crate) fn signal_target(child: &Child) -> Option<i32> {
    let pid = child.id()? as i32;
    Some(if unsafe { libc::getpgid(pid) } == pid {
        -pid
    } else {
        pid
    })
}
#[cfg(windows)]
pub(crate) fn signal_target(child: &Child) -> Option<std::sync::Arc<crate::windows_process::Job>> {
    Some(child.job.clone())
}

pub(crate) fn warm_in_background(pid: Option<u32>) {
    #[cfg(target_os = "macos")]
    if let Some(pid) = pid {
        set_background(pid, true);
    }
    #[cfg(not(target_os = "macos"))]
    let _ = pid;
}

pub(crate) fn warm_taken(pid: Option<u32>) {
    #[cfg(target_os = "macos")]
    if let Some(pid) = pid {
        set_background(pid, false);
        tokio::spawn(async move {
            for each in descendants(pid).await {
                if let Ok(pid) = u32::try_from(each.pid) {
                    set_background(pid, false);
                }
            }
        });
    }
    #[cfg(not(target_os = "macos"))]
    let _ = pid;
}

#[cfg(target_os = "macos")]
fn set_background(pid: u32, on: bool) {
    let value = if on { libc::PRIO_DARWIN_BG } else { 0 };
    let done = unsafe { libc::setpriority(libc::PRIO_DARWIN_PROCESS, pid, value) };
    if done != 0 {
        tracing::debug!(
            target: "first_word",
            pid,
            on,
            error = %std::io::Error::last_os_error(),
            "warm start priority not changed"
        );
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(not(unix), allow(dead_code))]
pub(crate) struct Tracked {
    pub(crate) pid: i32,
    start: Option<u64>,
}

#[cfg(unix)]
impl Tracked {
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn now(pid: i32) -> Self {
        Self {
            pid,
            start: proc_table::start_time(pid),
        }
    }
}

#[cfg(unix)]
pub(crate) async fn descendants(root: u32) -> Vec<Tracked> {
    let mut table = tokio::task::spawn_blocking(proc_table::read)
        .await
        .unwrap_or_default();
    if table.is_empty() {
        table = ps_table().await;
    }
    tree_of(root as i32, &table)
        .into_iter()
        .map(|pid| Tracked {
            pid,
            start: table
                .iter()
                .find(|entry| entry.pid == pid)
                .and_then(|entry| entry.start),
        })
        .collect()
}

#[cfg(unix)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ProcEntry {
    pid: i32,
    ppid: i32,
    pgid: i32,
    start: Option<u64>,
}

#[cfg(unix)]
fn tree_of(root: i32, table: &[ProcEntry]) -> Vec<i32> {
    let mut found = Vec::new();
    let mut frontier = vec![root];
    while let Some(parent) = frontier.pop() {
        for entry in table {
            if entry.ppid == parent && entry.pid > 1 && !found.contains(&entry.pid) {
                found.push(entry.pid);
                frontier.push(entry.pid);
            }
        }
    }
    found
}

#[cfg(unix)]
async fn ps_table() -> Vec<ProcEntry> {
    let Ok(out) = tokio::process::Command::new("ps")
        .args(["-A", "-o", "pid=,ppid=,pgid="])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .await
    else {
        tracing::warn!("no process table (/proc or ps): agent descendants cannot be traced");
        return Vec::new();
    };
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|line| {
            let mut cols = line.split_whitespace().map(str::parse::<i32>);
            let (pid, ppid) = (cols.next()?.ok()?, cols.next()?.ok()?);
            let pgid = cols.next().and_then(Result::ok).unwrap_or(0);
            Some(ProcEntry {
                pid,
                ppid,
                pgid,
                start: proc_table::start_time(pid),
            })
        })
        .collect()
}

#[cfg(unix)]
mod proc_table {
    use super::ProcEntry;

    #[cfg(target_os = "linux")]
    pub(super) fn read() -> Vec<ProcEntry> {
        let Ok(dir) = std::fs::read_dir("/proc") else {
            return Vec::new();
        };
        dir.flatten()
            .filter_map(|entry| entry.file_name().to_str()?.parse::<i32>().ok())
            .filter_map(|pid| {
                let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
                let (ppid, pgid, start) = parse_stat(&stat)?;
                Some(ProcEntry {
                    pid,
                    ppid,
                    pgid,
                    start: Some(start),
                })
            })
            .collect()
    }

    #[cfg(target_os = "linux")]
    pub(super) fn start_time(pid: i32) -> Option<u64> {
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        parse_stat(&stat).map(|(_, _, start)| start)
    }

    #[cfg(target_os = "macos")]
    pub(super) fn read() -> Vec<ProcEntry> {
        let count = unsafe { libc::proc_listallpids(std::ptr::null_mut(), 0) };
        if count <= 0 {
            return Vec::new();
        }
        let mut pids = vec![0 as libc::pid_t; count as usize + 64];
        let bytes = (pids.len() * std::mem::size_of::<libc::pid_t>()) as libc::c_int;
        let filled = unsafe { libc::proc_listallpids(pids.as_mut_ptr().cast(), bytes) };
        if filled <= 0 {
            return Vec::new();
        }
        pids.truncate((filled as usize).min(pids.len()));
        pids.into_iter()
            .filter_map(|pid| {
                let info = bsd_info(pid)?;
                Some(ProcEntry {
                    pid,
                    ppid: info.pbi_ppid as i32,
                    pgid: info.pbi_pgid as i32,
                    start: Some(start_of(&info)),
                })
            })
            .collect()
    }

    #[cfg(target_os = "macos")]
    pub(super) fn start_time(pid: i32) -> Option<u64> {
        bsd_info(pid).map(|info| start_of(&info))
    }

    #[cfg(target_os = "macos")]
    fn bsd_info(pid: i32) -> Option<libc::proc_bsdinfo> {
        unsafe {
            let mut info: libc::proc_bsdinfo = std::mem::zeroed();
            let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
            let written = libc::proc_pidinfo(
                pid,
                libc::PROC_PIDTBSDINFO,
                0,
                (&mut info as *mut libc::proc_bsdinfo).cast(),
                size,
            );
            (written == size).then_some(info)
        }
    }

    #[cfg(target_os = "macos")]
    fn start_of(info: &libc::proc_bsdinfo) -> u64 {
        info.pbi_start_tvsec * 1_000_000 + info.pbi_start_tvusec
    }

    #[cfg(target_os = "linux")]
    pub(super) fn ppid(pid: i32) -> Option<i32> {
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        parse_stat(&stat).map(|(ppid, _, _)| ppid)
    }

    #[cfg(target_os = "macos")]
    pub(super) fn ppid(pid: i32) -> Option<i32> {
        bsd_info(pid).map(|info| info.pbi_ppid as i32)
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    pub(super) fn ppid(_pid: i32) -> Option<i32> {
        None
    }

    #[cfg(target_os = "linux")]
    pub(super) fn exe(pid: i32) -> Option<std::path::PathBuf> {
        let link = std::fs::read_link(format!("/proc/{pid}/exe")).ok()?;
        let text = link.to_str()?;
        Some(text.strip_suffix(" (deleted)").unwrap_or(text).into())
    }

    #[cfg(target_os = "macos")]
    pub(super) fn exe(pid: i32) -> Option<std::path::PathBuf> {
        use std::os::unix::ffi::OsStrExt as _;
        let mut buf = vec![0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
        let len = unsafe { libc::proc_pidpath(pid, buf.as_mut_ptr().cast(), buf.len() as u32) };
        if len <= 0 {
            return None;
        }
        buf.truncate(len as usize);
        Some(std::ffi::OsStr::from_bytes(&buf).into())
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    pub(super) fn exe(_pid: i32) -> Option<std::path::PathBuf> {
        None
    }

    #[cfg(target_os = "linux")]
    pub(super) fn zombie(pid: i32) -> bool {
        std::fs::read_to_string(format!("/proc/{pid}/stat"))
            .ok()
            .and_then(|stat| {
                let rest = &stat[stat.rfind(')')? + 1..];
                rest.split_whitespace().next().map(|state| state == "Z")
            })
            .unwrap_or(false)
    }

    #[cfg(target_os = "linux")]
    pub(super) fn argv(pid: i32) -> Option<Vec<String>> {
        let raw = std::fs::read(format!("/proc/{pid}/cmdline")).ok()?;
        Some(
            raw.split(|byte| *byte == 0)
                .filter(|arg| !arg.is_empty())
                .map(|arg| String::from_utf8_lossy(arg).into_owned())
                .collect(),
        )
    }

    #[cfg(target_os = "linux")]
    pub(super) fn name(pid: i32) -> Option<String> {
        let comm = std::fs::read_to_string(format!("/proc/{pid}/comm")).ok()?;
        let comm = comm.trim_end_matches('\n');
        (!comm.is_empty()).then(|| comm.to_owned())
    }

    #[cfg(target_os = "macos")]
    pub(super) fn name(pid: i32) -> Option<String> {
        let info = bsd_info(pid)?;
        let field = |raw: &[libc::c_char]| {
            let bytes: Vec<u8> = raw
                .iter()
                .take_while(|byte| **byte != 0)
                .map(|byte| *byte as u8)
                .collect();
            (!bytes.is_empty()).then(|| String::from_utf8_lossy(&bytes).into_owned())
        };
        field(&info.pbi_name).or_else(|| field(&info.pbi_comm))
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    pub(super) fn name(_pid: i32) -> Option<String> {
        None
    }

    #[cfg(target_os = "macos")]
    pub(super) fn zombie(pid: i32) -> bool {
        bsd_info(pid).is_some_and(|info| info.pbi_status == 5)
    }

    #[cfg(target_os = "macos")]
    pub(super) fn argv(pid: i32) -> Option<Vec<String>> {
        let mut mib = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid];
        let mut size: libc::size_t = 0;
        let asked = unsafe {
            libc::sysctl(
                mib.as_mut_ptr(),
                3,
                std::ptr::null_mut(),
                &mut size,
                std::ptr::null_mut(),
                0,
            )
        };
        if asked != 0 || size < 4 {
            return None;
        }
        let mut buf = vec![0u8; size];
        let read = unsafe {
            libc::sysctl(
                mib.as_mut_ptr(),
                3,
                buf.as_mut_ptr().cast(),
                &mut size,
                std::ptr::null_mut(),
                0,
            )
        };
        if read != 0 || size < 4 {
            return None;
        }
        buf.truncate(size);
        let argc = i32::from_ne_bytes(buf[..4].try_into().ok()?).max(0) as usize;
        let mut rest = &buf[4..];
        let path_end = rest.iter().position(|byte| *byte == 0)?;
        rest = &rest[path_end..];
        let start = rest.iter().position(|byte| *byte != 0)?;
        rest = &rest[start..];
        Some(
            rest.split(|byte| *byte == 0)
                .take(argc)
                .map(|arg| String::from_utf8_lossy(arg).into_owned())
                .collect(),
        )
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    pub(super) fn zombie(_pid: i32) -> bool {
        false
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    pub(super) fn argv(_pid: i32) -> Option<Vec<String>> {
        None
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    pub(super) fn read() -> Vec<ProcEntry> {
        Vec::new()
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    pub(super) fn start_time(_pid: i32) -> Option<u64> {
        None
    }

    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub(super) fn parse_stat(stat: &str) -> Option<(i32, i32, u64)> {
        let rest = &stat[stat.rfind(')')? + 1..];
        let fields: Vec<&str> = rest.split_whitespace().collect();
        Some((
            fields.get(1)?.parse().ok()?,
            fields.get(2)?.parse().ok()?,
            fields.get(19)?.parse().ok()?,
        ))
    }
}

pub type KnownServer = (String, Vec<String>);

pub fn unexpected_descendants(root: u32, known: &[KnownServer]) -> Vec<String> {
    #[cfg(unix)]
    {
        let launchers: Vec<(&KnownServer, KnownServer)> = known
            .iter()
            .filter_map(|server| Some((server, shell_exec_target(&server.0, &server.1)?)))
            .collect();
        let table = proc_table::read();
        if table.is_empty() {
            return vec!["(the process table can't be read)".to_owned()];
        }
        let root = root as i32;
        let group = table
            .iter()
            .any(|entry| entry.pid == root && entry.pgid == root)
            .then_some(root);
        let tree = group.map(|_| tree_of(root, &table)).unwrap_or_default();
        let mut shells: Vec<Vec<usize>> = Vec::new();
        let mut candidates: Vec<(i32, Option<u64>, Vec<String>)> = Vec::new();
        for entry in table.iter().filter(|entry| {
            entry.pid > 1
                && entry.pid != root
                && (entry.ppid == root
                    || (group == Some(entry.pgid) && !tree.contains(&entry.pid)))
        }) {
            if proc_table::zombie(entry.pid) {
                continue;
            }
            let argv = proc_table::argv(entry.pid).unwrap_or_default();
            if known
                .iter()
                .any(|(command, args)| started_as(&argv, command, args))
            {
                shells.push(
                    launchers
                        .iter()
                        .enumerate()
                        .filter(|(_, ((command, args), _))| started_as(&argv, command, args))
                        .map(|(slot, _)| slot)
                        .collect(),
                );
                continue;
            }
            candidates.push((entry.pid, entry.start, argv));
        }
        let options: Vec<Vec<usize>> = shells
            .into_iter()
            .chain(candidates.iter().map(|(_, _, argv)| {
                launchers
                    .iter()
                    .enumerate()
                    .filter(|(_, (_, (program, args)))| exec_matches(argv, program, args))
                    .map(|(slot, _)| slot)
                    .collect()
            }))
            .collect();
        let reserved = options.len() - candidates.len();
        let mut owner: Vec<Option<usize>> = vec![None; launchers.len()];
        for vertex in 0..options.len() {
            assign(
                vertex,
                &options,
                &mut owner,
                &mut vec![false; launchers.len()],
            );
        }
        let mut matched = vec![false; candidates.len()];
        for vertex in owner.iter().flatten() {
            if let Some(candidate) = vertex.checked_sub(reserved) {
                matched[candidate] = true;
            }
        }
        let mut found = Vec::new();
        for ((pid, start, argv), matched) in candidates.into_iter().zip(matched) {
            if matched {
                if still_same(pid, start) && !proc_table::zombie(pid) {
                    continue;
                }
                found.push(format!(
                    "{pid} (an MCP server that exited during the check)"
                ));
                continue;
            }
            let name = proc_table::name(pid)
                .or_else(|| {
                    let program = std::path::Path::new(argv.first()?).file_name()?;
                    Some(program.to_string_lossy().into_owned())
                })
                .unwrap_or_else(|| "?".to_owned());
            found.push(format!("{pid} {name}"));
        }
        found
    }
    #[cfg(not(unix))]
    {
        let _ = (root, known);
        Vec::new()
    }
}

#[cfg_attr(not(unix), allow(dead_code))]
fn assign(
    candidate: usize,
    options: &[Vec<usize>],
    owner: &mut [Option<usize>],
    seen: &mut [bool],
) -> bool {
    for &slot in &options[candidate] {
        if std::mem::replace(&mut seen[slot], true) {
            continue;
        }
        if owner[slot].is_none_or(|other| assign(other, options, owner, seen)) {
            owner[slot] = Some(candidate);
            return true;
        }
    }
    false
}

#[cfg_attr(not(unix), allow(dead_code))]
fn exec_matches(argv: &[String], program: &str, args: &[String]) -> bool {
    let name = |path: &str| {
        std::path::Path::new(path)
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default()
    };
    let is_program =
        |arg: &String| arg == program || (!program.contains('/') && name(arg) == program);
    let interpreter = argv.first().is_some_and(|first| is_interpreter(first));
    let at = if argv.first().is_some_and(is_program) {
        0
    } else if interpreter
        && argv.get(1).is_some_and(|script| {
            !script.starts_with('-') && script.contains('/') && is_program(script)
        })
    {
        1
    } else {
        return false;
    };
    argv[at + 1..].starts_with(args)
}

#[cfg_attr(not(unix), allow(dead_code))]
fn shell_exec_target(command: &str, args: &[String]) -> Option<KnownServer> {
    const SHELLS: [&str; 8] = ["sh", "bash", "zsh", "dash", "ksh", "mksh", "ash", "fish"];
    let shell = std::path::Path::new(command).file_name()?.to_str()?;
    if !SHELLS.contains(&shell) {
        return None;
    }
    let script = command_string(shell, args)?;
    let commands = shell_commands(&join_continuations(script), matches!(shell, "bash" | "zsh"))?;
    let only = commands.len() == 1;
    let mut commands = commands.into_iter();
    let last = commands.next_back()?;
    for earlier in commands {
        let (exec, rest) = leading_words(&earlier);
        if rest < earlier.len() && (exec || (rest > 0 && earlier[rest].starts_with('-'))) {
            return None;
        }
    }
    let (exec, rest) = leading_words(&last);
    let mut words = last.into_iter().skip(rest);
    let dynamic = |word: &String| word.contains('$') || word.contains('`');
    let program = words.next()?;
    let relative = program.contains('/') && !program.starts_with('/');
    if !(exec || only) || relative || program.starts_with('-') || dynamic(&program) {
        return None;
    }
    let mut args = Vec::new();
    for word in words {
        if dynamic(&word) {
            if args.is_empty() {
                return None;
            }
            break;
        }
        args.push(word);
    }
    if is_interpreter(&program) && args.first().is_none_or(|script| !script.starts_with('/')) {
        return None;
    }
    Some((program, args))
}

#[cfg_attr(not(unix), allow(dead_code))]
fn leading_words(words: &[String]) -> (bool, usize) {
    let mut exec = false;
    for (at, word) in words.iter().enumerate() {
        let assignment = word.split_once('=').is_some_and(|(name, _)| {
            !name.is_empty()
                && !name.starts_with(|c: char| c.is_ascii_digit())
                && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        });
        if !(assignment || matches!(word.as_str(), "exec" | "command" | "env" | "nohup")) {
            return (exec, at);
        }
        exec |= word == "exec";
    }
    (exec, words.len())
}

#[cfg_attr(not(unix), allow(dead_code))]
fn is_interpreter(program: &str) -> bool {
    const INTERPRETERS: [&str; 11] = [
        "node", "nodejs", "bun", "python", "python3", "ruby", "perl", "sh", "bash", "zsh", "dash",
    ];
    let name = std::path::Path::new(program)
        .file_name()
        .map(|name| name.to_string_lossy())
        .unwrap_or_default();
    INTERPRETERS.contains(&name.as_ref()) || name.starts_with("python3.")
}

#[cfg_attr(not(unix), allow(dead_code))]
fn command_string<'a>(shell: &str, args: &'a [String]) -> Option<&'a String> {
    let mut command_string = false;
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        let operands = match (shell, arg.as_str()) {
            (_, "--" | "-") => return rest.next().filter(|_| command_string),
            (
                "bash",
                "--login" | "--noprofile" | "--norc" | "--posix" | "--restricted" | "--verbose"
                | "--noediting",
            ) => 0,
            ("bash", "--rcfile" | "--init-file") => 1,
            ("zsh", "--emulate") => 1,
            ("fish", "--login" | "--interactive" | "--no-config" | "--private") => 0,
            ("fish", "-C" | "--init-command") => 1,
            (_, _) => match arg.strip_prefix('-').or_else(|| arg.strip_prefix('+')) {
                Some(flags)
                    if !flags.is_empty() && flags.chars().all(|c| c.is_ascii_alphabetic()) =>
                {
                    command_string |= arg.starts_with('-') && flags.contains('c');
                    flags.chars().filter(|c| matches!(c, 'o' | 'O')).count()
                }
                Some(_) => return None,
                None => return command_string.then_some(arg),
            },
        };
        for _ in 0..operands {
            rest.next()?;
        }
    }
    None
}

#[cfg_attr(not(unix), allow(dead_code))]
fn join_continuations(script: &str) -> String {
    let mut out = String::with_capacity(script.len());
    let (mut single, mut double) = (false, false);
    let mut chars = script.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\'' if !double => single = !single,
            '"' if !single => double = !double,
            '\\' if !single => {
                if chars.next_if_eq(&'\n').is_none() {
                    out.push(c);
                    out.extend(chars.next());
                }
                continue;
            }
            '#' if !single
                && !double
                && out.ends_with(|c: char| c.is_whitespace() || ";&|(".contains(c))
                || out.is_empty() =>
            {
                out.push(c);
                while let Some(c) = chars.next_if(|c| *c != '\n') {
                    out.push(c);
                }
                continue;
            }
            _ => {}
        }
        out.push(c);
    }
    out
}

#[cfg_attr(not(unix), allow(dead_code))]
#[derive(Default)]
struct ShellLexer {
    commands: Vec<Vec<String>>,
    words: Vec<String>,
    word: String,
    started: bool,
    quoted: bool,
    redirected: bool,
}

#[cfg_attr(not(unix), allow(dead_code))]
impl ShellLexer {
    fn end_word(&mut self) -> Option<()> {
        if std::mem::take(&mut self.started) {
            let word = std::mem::take(&mut self.word);
            if !std::mem::take(&mut self.redirected) {
                const COMPOUND: [&str; 19] = [
                    "{", "}", "!", "if", "then", "else", "elif", "fi", "while", "until", "do",
                    "done", "for", "case", "esac", "function", "select", "[[", "coproc",
                ];
                if self.words.is_empty() && !self.quoted && COMPOUND.contains(&word.as_str()) {
                    return None;
                }
                self.words.push(word);
            }
        }
        self.quoted = false;
        Some(())
    }

    fn end_command(&mut self) -> Option<()> {
        self.end_word()?;
        if self.redirected {
            return None;
        }
        if !self.words.is_empty() {
            self.commands.push(std::mem::take(&mut self.words));
        }
        Some(())
    }

    fn redirect(
        &mut self,
        first: char,
        chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
    ) -> Option<()> {
        if self.started && !self.quoted && self.word.chars().all(|c| c.is_ascii_digit()) {
            self.word.clear();
            self.started = false;
        } else {
            self.end_word()?;
        }
        let mut operator = String::from(first);
        while let Some(c) = chars.next_if(|c| matches!(c, '<' | '>' | '&' | '|')) {
            operator.push(c);
        }
        if operator.contains("<<") || self.redirected {
            return None;
        }
        self.redirected = true;
        Some(())
    }

    fn substitution(&mut self, chars: &mut std::iter::Peekable<std::str::Chars<'_>>) -> Option<()> {
        chars.next_if_eq(&'(')?;
        self.word.push_str("$(");
        loop {
            match chars.next()? {
                ')' => break,
                '\'' | '"' | '`' | '(' | '$' | '\\' | '\n' => return None,
                c => self.word.push(c),
            }
        }
        self.word.push(')');
        Some(())
    }
}

#[cfg_attr(not(unix), allow(dead_code))]
fn shell_commands(script: &str, combined_redirects: bool) -> Option<Vec<Vec<String>>> {
    let mut lexer = ShellLexer::default();
    let mut chars = script.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            ' ' | '\t' => lexer.end_word()?,
            '#' if !lexer.started => while chars.next_if(|c| *c != '\n').is_some() {},
            '\n' | ';' => lexer.end_command()?,
            '&' if chars.next_if_eq(&'&').is_some() => lexer.end_command()?,
            '<' | '>' => lexer.redirect(c, &mut chars)?,
            '&' if combined_redirects && chars.peek() == Some(&'>') => {
                lexer.redirect(c, &mut chars)?
            }
            '&' | '|' | '(' | ')' | '`' => return None,
            '\'' => {
                lexer.started = true;
                lexer.quoted = true;
                loop {
                    match chars.next()? {
                        '\'' => break,
                        c => lexer.word.push(c),
                    }
                }
            }
            '"' => {
                lexer.started = true;
                lexer.quoted = true;
                loop {
                    match chars.next()? {
                        '"' => break,
                        '`' => return None,
                        '$' if chars.peek() == Some(&'{') => return None,
                        '$' if chars.peek() == Some(&'(') => lexer.substitution(&mut chars)?,
                        '\\' => match chars.next()? {
                            c @ ('$' | '`' | '"' | '\\') => lexer.word.push(c),
                            c => {
                                lexer.word.push('\\');
                                lexer.word.push(c);
                            }
                        },
                        c => lexer.word.push(c),
                    }
                }
            }
            '\\' => match chars.next()? {
                '\n' => return None,
                c => {
                    lexer.started = true;
                    lexer.quoted = true;
                    lexer.word.push(c);
                }
            },
            '$' if chars.peek() == Some(&'{') => return None,
            '$' if chars.peek() == Some(&'(') => {
                lexer.started = true;
                lexer.substitution(&mut chars)?;
            }
            c => {
                lexer.started = true;
                lexer.word.push(c);
            }
        }
    }
    lexer.end_command()?;
    Some(lexer.commands)
}

#[cfg_attr(not(unix), allow(dead_code))]
fn started_as(argv: &[String], command: &str, args: &[String]) -> bool {
    let name = |path: &str| {
        std::path::Path::new(path)
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default()
    };
    let wanted = name(command);
    (0..argv.len().min(3)).any(|i| {
        (argv[i] == command || (!wanted.is_empty() && name(&argv[i]) == wanted))
            && argv[i + 1..].starts_with(args)
    })
}

#[cfg(unix)]
fn still_same(pid: i32, recorded: Option<u64>) -> bool {
    match recorded {
        Some(start) => proc_table::start_time(pid) == Some(start),
        None => (unsafe { libc::kill(pid, 0) }) == 0,
    }
}

#[cfg(unix)]
pub(crate) async fn terminate_tree(tracked: &[Tracked], grace: std::time::Duration) {
    let recorded: Vec<(i32, Option<u64>)> = tracked
        .iter()
        .map(|process| (process.pid, process.start))
        .collect();
    let targets: Vec<(i32, Option<u64>)> = recorded
        .iter()
        .filter(|&&(pid, start)| still_same(pid, start))
        .map(|&(pid, start)| {
            if unsafe { libc::getpgid(pid) } == pid {
                (-pid, start)
            } else {
                (pid, start)
            }
        })
        .collect();
    let alive = |target: i32| unsafe { libc::kill(target, 0) } == 0;
    let current = |&(target, start): &(i32, Option<u64>)| {
        if target < 0 {
            alive(target)
        } else {
            still_same(target, start)
        }
    };
    for target in &targets {
        if current(target) {
            crate::send_signal(&target.0, crate::Signal::Term);
        }
    }
    let deadline = tokio::time::Instant::now() + grace;
    while targets.iter().any(current) && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    for target in &targets {
        if current(target) {
            crate::send_signal(&target.0, crate::Signal::Kill);
        }
    }
}

#[cfg(test)]
#[test]
fn a_spawn_retry_wait_does_not_stall_the_runtime() {
    use std::time::Duration;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let ticker = tokio::spawn(async {
            let mut ticks = 0;
            for _ in 0..5 {
                tokio::time::sleep(Duration::from_millis(20)).await;
                ticks += 1;
            }
            ticks
        });
        tokio::spawn(async { sleep_off_runtime(Duration::from_millis(400)) });
        let ticks = tokio::time::timeout(Duration::from_millis(300), ticker).await;
        assert_eq!(ticks.ok().and_then(Result::ok), Some(5));
        tokio::task::spawn_blocking(|| sleep_off_runtime(Duration::from_millis(1)))
            .await
            .unwrap();
    });
    tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap()
        .block_on(async { sleep_off_runtime(Duration::from_millis(1)) });
    sleep_off_runtime(Duration::from_millis(1));
}

#[cfg(test)]
#[test]
fn windows_spawn_retries_only_sharing_failures_and_fresh_images() {
    use std::io::Error;
    use std::time::Duration;
    let fresh = Some(Duration::from_secs(5));
    let old = Some(Duration::from_secs(3600));
    assert!(spawn_retryable(&Error::from_raw_os_error(32), old));
    assert!(spawn_retryable(&Error::from_raw_os_error(33), None));
    assert!(spawn_retryable(&Error::from_raw_os_error(5), fresh));
    assert!(!spawn_retryable(&Error::from_raw_os_error(5), old));
    assert!(!spawn_retryable(&Error::from_raw_os_error(5), None));
    assert!(!spawn_retryable(&Error::from_raw_os_error(2), fresh));
    assert!(!spawn_retryable(&Error::from_raw_os_error(193), fresh));
    assert_eq!(SPAWN_RETRY_DELAYS.len(), 3);
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[cfg(target_os = "macos")]
    fn priority(pid: u32) -> i32 {
        let out = std::process::Command::new("ps")
            .args(["-o", "pri=", "-p", &pid.to_string()])
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).trim().parse().unwrap()
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn a_warm_start_waits_in_the_background_until_its_run_takes_it() {
        let dir = tempfile::tempdir().unwrap();
        let go = dir.path().join("go");
        let started = dir.path().join("started");
        let script = format!(
            "while [ ! -f '{go}' ]; do sleep 0.01; done; sleep 60 & echo $! > '{started}'; wait",
            go = go.display(),
            started = started.display()
        );
        let mut agent = tokio::process::Command::new("sh")
            .args(["-c", &script])
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let pid = agent.id().unwrap();
        let normal = priority(pid);
        warm_in_background(Some(pid));
        assert!(
            priority(pid) < normal,
            "the warm start runs in the background"
        );
        std::fs::write(&go, "").unwrap();
        let mut child = None;
        for _ in 0..250 {
            if let Some(pid) = std::fs::read_to_string(&started)
                .ok()
                .and_then(|s| s.trim().parse::<u32>().ok())
            {
                child = Some(pid);
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        let child = child.expect("the warm start started its child");
        assert!(
            priority(child) < normal,
            "what it starts inherits the background"
        );
        warm_taken(Some(pid));
        assert_eq!(
            priority(pid),
            normal,
            "taken, the runtime is normal again at once"
        );
        for _ in 0..250 {
            if priority(child) == normal {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        assert_eq!(
            priority(child),
            normal,
            "and so is what it started meanwhile"
        );
        unsafe { libc::kill(child as i32, libc::SIGKILL) };
        agent.kill().await.unwrap();
    }

    #[tokio::test]
    async fn tree_teardown_reaches_shells_in_their_own_process_group() {
        struct Reap(i32);
        impl Drop for Reap {
            fn drop(&mut self) {
                unsafe { libc::kill(self.0, libc::SIGKILL) };
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let ready = dir.path().join("ready");
        let script = format!(
            "python3 -c 'import os, time; os.setpgid(0, 0); open(\"{}\", \"w\").write(str(os.getpid())); time.sleep(60)' & sleep 60",
            ready.display()
        );
        let mut parent = tokio::process::Command::new("sh")
            .args(["-c", &script])
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let root = parent.id().unwrap();
        let mut shell = None;
        for _ in 0..250 {
            if let Some(pid) = std::fs::read_to_string(&ready)
                .ok()
                .and_then(|s| s.trim().parse::<i32>().ok())
            {
                shell = Some(pid);
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        let shell = shell.expect("the shell leads its own process group");
        let _reap = Reap(shell);
        assert_eq!(unsafe { libc::getpgid(shell) }, shell);
        let tree = descendants(root).await;
        assert!(tree.iter().any(|found| found.pid == shell), "{tree:?}");
        parent.kill().await.unwrap();
        assert_eq!(unsafe { libc::kill(shell, 0) }, 0, "orphan survives");
        terminate_tree(&tree, std::time::Duration::from_secs(2)).await;
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        assert_ne!(unsafe { libc::kill(shell, 0) }, 0, "orphan ended");
    }

    #[test]
    fn proc_stat_fields_survive_hostile_command_names() {
        let stat = "4242 (evil) (name) S 17 4242 4242 0 -1 4194560 100 0 0 0 1 2 0 0 20 0 1 0 987654 1000 10";
        assert_eq!(proc_table::parse_stat(stat), Some((17, 4242, 987654)));
        assert_eq!(proc_table::parse_stat("4242 (truncated) S 17"), None);
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[tokio::test]
    async fn native_table_finds_children_with_start_times() {
        let mut child = tokio::process::Command::new("sleep")
            .arg("30")
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let pid = child.id().unwrap() as i32;
        let table = proc_table::read();
        let me = std::process::id() as i32;
        let entry = table
            .iter()
            .find(|entry| entry.pid == pid)
            .expect("child in the native table");
        assert_eq!(entry.ppid, me);
        assert!(entry.start.is_some());
        assert_eq!(proc_table::start_time(pid), entry.start);
        assert!(tree_of(me, &table).contains(&pid));
        child.kill().await.unwrap();
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[tokio::test]
    async fn teardown_skips_a_pid_that_was_reused() {
        let mut child = tokio::process::Command::new("sleep")
            .arg("30")
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let pid = child.id().unwrap() as i32;
        let start = proc_table::start_time(pid).unwrap();
        let impostor = Tracked {
            pid,
            start: Some(start + 1),
        };
        terminate_tree(&[impostor], std::time::Duration::from_millis(200)).await;
        assert!(
            child.try_wait().unwrap().is_none(),
            "an impostor pid was signaled"
        );
        terminate_tree(&[Tracked::now(pid)], std::time::Duration::from_millis(200)).await;
        let status = tokio::time::timeout(std::time::Duration::from_secs(5), child.wait())
            .await
            .expect("the verified process is ended")
            .unwrap();
        assert!(!status.success());
    }

    #[tokio::test]
    async fn unix_launch_retains_tokio_types_and_output() {
        let mut command: tokio::process::Command = Command::new(std::env::current_exe().unwrap());
        command
            .arg("--list")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .kill_on_drop(true);
        let child: tokio::process::Child = command.spawn().unwrap();
        let result = child.wait_with_output().await.unwrap();
        assert!(result.status.success());
        assert!(
            String::from_utf8_lossy(&result.stdout)
                .contains("unix_launch_retains_tokio_types_and_output")
        );
        let result = command.output().await.unwrap();
        assert!(result.status.success());
        assert!(!result.stdout.is_empty());
    }
}

pub mod owned;
pub mod registry;
#[cfg(target_os = "linux")]
pub mod scope;
pub use registry::spawn as spawn_agent;

#[cfg(all(test, unix))]
mod unexpected_descendants_tests {
    use super::*;

    fn agent() -> std::process::Child {
        let child = std::process::Command::new("/bin/sh")
            .args(["-c", "sleep 3601 & sleep 3602 & wait"])
            .spawn()
            .unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while unexpected_descendants(child.id(), &[]).len() < 2 {
            assert!(
                std::time::Instant::now() < deadline,
                "the children never started"
            );
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        child
    }

    fn end(mut agent: std::process::Child) {
        let group = agent.id();
        for pid in proc_table::read().iter().filter(|e| e.ppid == group as i32) {
            unsafe { libc::kill(pid.pid, libc::SIGKILL) };
        }
        let _ = agent.kill();
        let _ = agent.wait();
    }

    #[test]
    fn a_child_that_is_no_configured_mcp_server_is_reported() {
        let agent = agent();
        let mcp: Vec<KnownServer> = vec![("sleep".into(), vec!["3602".into()])];
        let found = unexpected_descendants(agent.id(), &mcp);
        let unconfigured = proc_table::read()
            .into_iter()
            .find(|entry| {
                entry.ppid == agent.id() as i32
                    && proc_table::argv(entry.pid)
                        .is_some_and(|argv| argv.ends_with(&["3601".into()]))
            })
            .unwrap()
            .pid;
        assert_eq!(found, vec![format!("{unconfigured} sleep")]);
        let both: Vec<KnownServer> = vec![
            ("/bin/sleep".into(), vec!["3601".into()]),
            ("sleep".into(), vec!["3602".into()]),
        ];
        assert_eq!(
            unexpected_descendants(agent.id(), &both),
            Vec::<String>::new()
        );
        end(agent);
    }

    #[test]
    fn a_server_run_through_an_interpreter_still_counts_as_configured() {
        let argv = |args: &[&str]| args.iter().map(|a| a.to_string()).collect::<Vec<_>>();
        let npx = argv(&["node", "/opt/homebrew/bin/npx", "-y", "server"]);
        assert!(started_as(&npx, "npx", &argv(&["-y", "server"])));
        assert!(!started_as(&npx, "npx", &argv(&["-y", "other"])));
        assert!(started_as(
            &argv(&["/x/zeron-engine", "mcp-proxy"]),
            "/x/zeron-engine",
            &argv(&["mcp-proxy"])
        ));
        assert!(!started_as(
            &argv(&["/bin/zsh", "-c", "npm run dev"]),
            "npx",
            &[]
        ));
    }

    fn argv(args: &[&str]) -> Vec<String> {
        args.iter().map(|a| a.to_string()).collect()
    }

    fn target(shell: &str, args: &[&str]) -> Option<KnownServer> {
        shell_exec_target(shell, &argv(args))
    }

    #[test]
    fn a_server_a_shell_execs_into_still_counts_as_configured() {
        let server = Some(("xcodebuildmcp".to_owned(), argv(&["mcp"])));
        for script in [
            r#"root=$(git rev-parse --show-toplevel) && cd "$root" && exec xcodebuildmcp mcp"#,
            "git fetch --all && exec xcodebuildmcp mcp",
            "xcodebuildmcp mcp",
            "cd /x && exec xcodebuildmcp mcp 2>/dev/null",
            "cd /x && exec xcodebuildmcp 2>&1 mcp",
            "cd /x && exec xcodebuildmcp mcp 2> /dev/null </dev/null",
            "cd /x && exec xcodebuildmcp mcp >|/tmp/log",
            "cd /x && exec xcodebuildmcp mcp>/tmp/log",
            "cd /x && exec xcodebuildmcp mcp 2>'/tmp/a log'",
            "cd /x && exec xcodebuildmcp mcp # it's the server",
            "# setup\ncd /x\nexec xcodebuildmcp mcp",
            "cd /x && \\\n  exec xcodebuildmcp \\\n    mcp",
            "exec \"xcode\\\nbuildmcp\" mcp",
            "root=\"$(pwd)\"; exec xcodebuildmcp mcp",
            "exec 2>/dev/null; exec xcodebuildmcp mcp",
        ] {
            assert_eq!(target("/bin/sh", &["-c", script]), server, "{script:?}");
        }
        for args in [
            &["-euo", "pipefail", "-c"][..],
            &["-o", "errexit", "+O", "extglob", "-lc"],
            &["--norc", "--rcfile", "x", "-c"],
            &["-c", "-e"],
        ] {
            let mut args = args.to_vec();
            args.push("cd / && exec xcodebuildmcp mcp");
            assert_eq!(target("bash", &args), server, "{args:?}");
        }
        assert_eq!(
            target("fish", &["-C", "cd /", "-c", "exec xcodebuildmcp mcp"]),
            server
        );
        assert_eq!(
            target("zsh", &["--emulate", "sh", "-c", "exec xcodebuildmcp mcp"]),
            server
        );
        for redirect in ["&>/tmp/log", "&>>/tmp/log"] {
            let script = format!("exec xcodebuildmcp mcp {redirect}");
            assert_eq!(target("bash", &["-c", &script]), server, "{script}");
            assert_eq!(target("sh", &["-c", &script]), None, "{script}");
        }
        assert_eq!(
            target("sh", &["-c", "exec node /srv/mcp/server.js --stdio"]),
            Some(("node".into(), argv(&["/srv/mcp/server.js", "--stdio"])))
        );
        assert_eq!(
            target("sh", &["-c", "exec server --label '>probe' 'a#b'"]),
            Some(("server".into(), argv(&["--label", ">probe", "a#b"])))
        );
        assert_eq!(
            target(
                "bash",
                &["-lc", "FOO='a b' exec env X=1 server --port 3 \"$P\""]
            ),
            Some(("server".into(), argv(&["--port", "3"])))
        );
    }

    #[test]
    fn a_launcher_the_parser_cannot_follow_infers_nothing() {
        for script in [
            "(exec server)",
            "exec server | tee log",
            "exec server &",
            "{ exec server; }",
            "exec server; cd /",
            "false && exec sleep 3620 || exec sleep 3621",
            "! { :; exec sleep 30; :; } & wait; exec sleep 60",
            "printf x |\nexec cat; exec sleep 60",
            "cat <<'EOF' >t\nexec npm run build\nEOF\nexec server",
            "cat <\\\n<EOF\nexec sleep 30\nEOF\nexec server",
            "root=\"$(printf '%s' \"a; exec sleep 30; b\")\"; exec sleep 60",
            "exec `which server`",
            "exec node \"$root/tools/mcp.js\"",
            "exec \"$HOME/bin/server\"",
            "exec -a name server",
            "cd /opt/mcp && exec ./server --stdio",
            "exec node --no-warnings \"$root/server.js\"",
            "exec node",
            "exec cat -u; exec sleep 60",
            "command -- exec /bin/true; exec cat -u",
            "cd /srv/mcp && exec node server.js",
            "exec node inspect \"$ENTRY\"",
            "cd / && env X=1 exec cat; exec sleep 60",
            "exec server --stdio &>/tmp/log",
            "printf '%s\\n' ${LABEL:-; exec cat #}",
            "x=\"${A:-;}\"; exec server",
            "if true; then exec server; fi",
        ] {
            assert_eq!(target("sh", &["-c", script]), None, "{script:?}");
        }
        assert_eq!(target("node", &["-c", "exec server"]), None);
        assert_eq!(target("sh", &["script.sh", "-c", "exec server"]), None);
        assert_eq!(target("bash", &["-e", "script.sh", "exec server"]), None);
    }

    #[test]
    fn an_inferred_program_must_be_what_runs() {
        assert!(exec_matches(
            &argv(&["node", "/opt/homebrew/bin/xcodebuildmcp", "mcp"]),
            "xcodebuildmcp",
            &argv(&["mcp"])
        ));
        assert!(exec_matches(
            &argv(&["/usr/local/bin/xcodebuildmcp", "mcp", "--x"]),
            "xcodebuildmcp",
            &argv(&["mcp"])
        ));
        assert!(!exec_matches(
            &argv(&["node", "/opt/homebrew/bin/other", "mcp"]),
            "xcodebuildmcp",
            &argv(&["mcp"])
        ));
        assert!(!exec_matches(&argv(&["tail", "-f", "cat"]), "cat", &[]));
        assert!(exec_matches(
            &argv(&["bun", "/opt/homebrew/bin/xcodebuildmcp", "mcp"]),
            "xcodebuildmcp",
            &argv(&["mcp"])
        ));
        assert!(!exec_matches(
            &argv(&["/workspace/tools/server", "--stdio"]),
            "/opt/mcp/bin/server",
            &argv(&["--stdio"])
        ));
        assert!(exec_matches(
            &argv(&["/opt/mcp/bin/server", "--stdio"]),
            "/opt/mcp/bin/server",
            &argv(&["--stdio"])
        ));
        assert!(!exec_matches(
            &argv(&["/usr/bin/server", "--stdio"]),
            "/opt/mcp/bin/server",
            &argv(&["--stdio"])
        ));
        assert!(!exec_matches(
            &argv(&["node", "--require=./server.js", "./worker.js"]),
            "server.js",
            &[]
        ));
        assert!(exec_matches(
            &argv(&["node", "/srv/mcp/server.js", "--stdio"]),
            "server.js",
            &argv(&["--stdio"])
        ));
        assert!(!exec_matches(
            &argv(&["bun", "build", "./src/main.ts", "--watch"]),
            "build",
            &argv(&["./src/main.ts", "--watch"])
        ));
        assert!(!exec_matches(
            &argv(&["node", "inspect", "x"]),
            "inspect",
            &argv(&["x"])
        ));
        assert!(!exec_matches(&argv(&["vim", "cat"]), "cat", &[]));
    }

    struct Fixture(Option<std::process::Child>);

    impl Fixture {
        fn spawn(script: &str) -> Self {
            use std::os::unix::process::CommandExt as _;
            Self(Some(
                std::process::Command::new("/bin/sh")
                    .args(["-c", script])
                    .stdin(std::process::Stdio::piped())
                    .stdout(std::process::Stdio::null())
                    .process_group(0)
                    .spawn()
                    .unwrap(),
            ))
        }

        fn pid(&self) -> i32 {
            self.0.as_ref().unwrap().id() as i32
        }

        fn await_children(&self, ready: impl Fn(&[Vec<String>]) -> bool) {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            loop {
                let children: Vec<Vec<String>> = proc_table::read()
                    .iter()
                    .filter(|entry| entry.ppid == self.pid())
                    .filter_map(|entry| proc_table::argv(entry.pid))
                    .collect();
                if ready(&children) {
                    return;
                }
                assert!(
                    std::time::Instant::now() < deadline,
                    "the fixture never became ready: {children:?}"
                );
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        }

        fn stop(&mut self) -> bool {
            let Some(mut shell) = self.0.take() else {
                return true;
            };
            drop(shell.stdin.take());
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            while std::time::Instant::now() < deadline {
                if shell.try_wait().unwrap().is_some() {
                    return true;
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            unsafe { libc::kill(-(shell.id() as i32), libc::SIGKILL) };
            let _ = shell.wait();
            false
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            self.stop();
        }
    }

    fn launcher(script: &str) -> KnownServer {
        ("/bin/sh".into(), argv(&["-c", script]))
    }

    #[test]
    fn a_shell_that_exec_replaced_itself_is_not_reported() {
        let script = "cd / && exec cat";
        let mut fixture = Fixture::spawn(&format!("/bin/sh -c '{script}'; :"));
        fixture.await_children(|children| children.iter().any(|argv| argv == &["cat"]));
        let pid = fixture.pid() as u32;
        assert_eq!(
            unexpected_descendants(pid, &[launcher(script)]),
            Vec::<String>::new()
        );
        assert_eq!(unexpected_descendants(pid, &[]).len(), 1);
        assert!(fixture.stop(), "the shell never reaped its server");
    }

    #[test]
    fn an_exec_target_covers_only_one_process() {
        let mut fixture = Fixture::spawn("exec 3<&0; cat -u <&3 & cat -u <&3 & wait");
        fixture.await_children(|children| {
            children
                .iter()
                .filter(|argv| *argv == &["cat", "-u"])
                .count()
                == 2
        });
        let pid = fixture.pid() as u32;
        let found = unexpected_descendants(pid, &[launcher("cd / && exec cat -u")]);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(
            unexpected_descendants(pid, &[("cat".into(), argv(&["-u"]))]),
            Vec::<String>::new()
        );
        assert!(fixture.stop());
    }

    #[test]
    fn a_launcher_still_running_as_its_shell_claims_its_exemption() {
        let script = "cat <&3; exec cat -u <&3";
        let mut fixture = Fixture::spawn(&format!(
            "exec 3<&0; /bin/sh -c '{script}' & cat -u <&3 & wait"
        ));
        fixture.await_children(|children| {
            children
                .iter()
                .any(|argv| argv == &["/bin/sh", "-c", script])
                && children.iter().any(|argv| argv == &["cat", "-u"])
        });
        let found = unexpected_descendants(fixture.pid() as u32, &[launcher(script)]);
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].ends_with(" cat"), "{found:?}");
        assert!(fixture.stop());
    }

    #[test]
    fn live_launchers_reserve_their_slots_in_any_order() {
        let script = "cat <&3; exec cat -u <&3";
        let mut fixture = Fixture::spawn(&format!(
            "exec 3<&0; /bin/sh -c '{script}' & /bin/sh -c '{script}' tag & cat -u <&3 & wait"
        ));
        fixture.await_children(|children| {
            children
                .iter()
                .any(|argv| argv == &["/bin/sh", "-c", script])
                && children
                    .iter()
                    .any(|argv| argv == &["/bin/sh", "-c", script, "tag"])
                && children.iter().any(|argv| argv == &["cat", "-u"])
        });
        let pid = fixture.pid() as u32;
        let broad = launcher(script);
        let tagged: KnownServer = ("/bin/sh".into(), argv(&["-c", script, "tag"]));
        for known in [[broad.clone(), tagged.clone()], [tagged, broad]] {
            let found = unexpected_descendants(pid, &known);
            assert_eq!(found.len(), 1, "{found:?}");
            assert!(found[0].ends_with(" cat"), "{found:?}");
        }
        assert!(fixture.stop());
    }

    #[test]
    fn overlapping_exec_targets_match_in_any_order() {
        let mut fixture = Fixture::spawn("exec 3<&0; cat <&3 & cat -s <&3 & wait");
        fixture.await_children(|children| {
            children.iter().any(|argv| argv == &["cat"])
                && children.iter().any(|argv| argv == &["cat", "-s"])
        });
        let pid = fixture.pid() as u32;
        let (short, long) = (launcher("exec cat"), launcher("exec cat -s"));
        assert_eq!(
            unexpected_descendants(pid, &[short.clone(), long.clone()]),
            Vec::<String>::new()
        );
        assert_eq!(
            unexpected_descendants(pid, &[long, short]),
            Vec::<String>::new()
        );
        assert!(fixture.stop());
    }

    #[test]
    fn an_orphan_left_in_the_agents_group_is_reported() {
        use std::os::unix::process::CommandExt as _;
        let mut agent = std::process::Command::new("/bin/sh")
            .args(["-c", "/bin/sh -c 'sleep 3608 >/dev/null 2>&1 &'; read _"])
            .stdin(std::process::Stdio::piped())
            .process_group(0)
            .spawn()
            .unwrap();
        let group = agent.id() as i32;
        struct Reap(i32);
        impl Drop for Reap {
            fn drop(&mut self) {
                unsafe { libc::kill(-self.0, libc::SIGKILL) };
            }
        }
        let _reap = Reap(group);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let orphan = loop {
            let table = proc_table::read();
            let orphan = table.iter().find(|entry| {
                entry.pgid == group
                    && entry.ppid != group
                    && entry.pid != group
                    && !proc_table::zombie(entry.pid)
                    && proc_table::argv(entry.pid)
                        .is_some_and(|argv| argv.last().is_some_and(|arg| arg == "3608"))
            });
            if let Some(orphan) = orphan
                && !table
                    .iter()
                    .any(|entry| entry.ppid == group && !proc_table::zombie(entry.pid))
            {
                break orphan.pid;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "the orphan never appeared"
            );
            std::thread::sleep(std::time::Duration::from_millis(20));
        };
        let found = unexpected_descendants(group as u32, &[]);
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].starts_with(&format!("{orphan} ")), "{found:?}");
        let mcp: Vec<KnownServer> = vec![("sleep".into(), vec!["3608".into()])];
        assert_eq!(
            unexpected_descendants(group as u32, &mcp),
            Vec::<String>::new()
        );
        let _ = agent.kill();
        let _ = agent.wait();
    }

    #[test]
    fn an_agent_without_its_own_group_counts_only_its_children() {
        let agent = agent();
        assert_eq!(unexpected_descendants(agent.id(), &[]).len(), 2);
        end(agent);
    }
}
