use std::path::{Path, PathBuf};
#[cfg(unix)]
use std::sync::Mutex;
#[cfg(unix)]
use std::time::Duration;

use serde::{Deserialize, Serialize};

use super::{Child, Command};

pub const LEDGER_DIR: &str = "agent-processes";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    pub pid: i32,
    pub start: u64,
    pub exe: PathBuf,
    #[serde(default)]
    pub program: String,
    pub pgid: i32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<PathBuf>,
    pub claude_config: PathBuf,
}

#[cfg(unix)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Engine {
    pid: i32,
    start: u64,
}

#[cfg(unix)]
#[derive(Debug, Serialize, Deserialize)]
struct Ledger {
    engine: Engine,
    agents: Vec<Record>,
}

#[cfg(unix)]
struct State {
    dirs: Vec<PathBuf>,
    agents: Vec<Record>,
    active_origins: Vec<(i32, u64, String)>,
}

#[cfg(unix)]
static STATE: Mutex<State> = Mutex::new(State {
    dirs: Vec::new(),
    agents: Vec::new(),
    active_origins: Vec::new(),
});

#[cfg(unix)]
fn state() -> std::sync::MutexGuard<'static, State> {
    STATE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub fn spawn(command: &mut Command) -> std::io::Result<Child> {
    #[cfg(unix)]
    {
        let cwd = command.as_std().get_current_dir().map(Path::to_path_buf);
        let program = command
            .as_std()
            .get_program()
            .to_string_lossy()
            .into_owned();
        let claude_config = claude_config_of(command);
        let origin = env_of(command, zeron_proto::ORIGIN_ENV);
        #[cfg(target_os = "linux")]
        let child = {
            let label = scope_label(&program, origin.as_deref());
            let _armed = super::scope::arm(command, &label);
            linux::spawn(command)?
        };
        #[cfg(not(target_os = "linux"))]
        let child = command.spawn()?;
        if let Some(pid) = child.id() {
            record(pid as i32, program, cwd, claude_config, origin);
        }
        Ok(child)
    }
    #[cfg(not(unix))]
    command.spawn()
}

#[cfg(target_os = "linux")]
fn scope_label(program: &str, origin: Option<&str>) -> String {
    let name = Path::new(program)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| program.to_owned());
    match origin {
        Some(origin) => format!("{name} ({origin})"),
        None => name,
    }
}

#[cfg(unix)]
fn env_of(command: &Command, name: &str) -> Option<String> {
    command
        .as_std()
        .get_envs()
        .find(|(key, _)| *key == std::ffi::OsStr::new(name))
        .and_then(|(_, val)| val)
        .and_then(|v| v.to_str())
        .map(str::to_owned)
}

#[cfg(unix)]
fn claude_config_of(command: &Command) -> PathBuf {
    let var = |name: &str| match command
        .as_std()
        .get_envs()
        .find(|(key, _)| *key == std::ffi::OsStr::new(name))
    {
        Some((_, value)) => value.map(std::ffi::OsString::from),
        None => std::env::var_os(name),
    };
    crate::claude::refresh_lock::config_dir_with(
        var("CLAUDE_SECURESTORAGE_CONFIG_DIR"),
        var("CLAUDE_CONFIG_DIR"),
    )
}

#[cfg(unix)]
fn this_engine() -> Option<Engine> {
    static ENGINE: std::sync::OnceLock<Option<Engine>> = std::sync::OnceLock::new();
    *ENGINE.get_or_init(|| {
        let pid = std::process::id() as i32;
        super::proc_table::start_time(pid).map(|start| Engine { pid, start })
    })
}

#[cfg(unix)]
fn ledger_name(engine: Engine) -> String {
    format!("{}-{}.json", engine.pid, engine.start)
}

#[cfg(unix)]
fn record(
    pid: i32,
    program: String,
    cwd: Option<PathBuf>,
    claude_config: PathBuf,
    origin: Option<String>,
) {
    let mut state = state();
    let pgid = unsafe { libc::getpgid(pid) };
    let start = super::proc_table::start_time(pid);
    if let Some(origin) = origin {
        if let Some(start) = start {
            state.active_origins.retain(|(p, _, _)| *p != pid);
            state.active_origins.push((pid, start, origin));
        } else {
            tracing::warn!(
                pid,
                "agent started with origin, but process birth time could not be read; peer auth will deny it"
            );
        }
    }
    if state.dirs.is_empty() {
        return;
    }
    let (Some(start), Some(exe)) = (start, super::proc_table::exe(pid)) else {
        tracing::warn!(
            pid,
            "agent started, but the process table can't identify it"
        );
        return;
    };
    state.agents.retain(|agent| agent.pid != pid);
    state.agents.push(Record {
        pid,
        start,
        exe,
        program,
        pgid,
        cwd,
        claude_config,
    });
    write_ledgers(&mut state);
}

pub(crate) fn forget(pid: u32) {
    #[cfg(unix)]
    {
        #[cfg(target_os = "linux")]
        super::scope::forget(pid as i32);
        let mut state = state();
        state.active_origins.retain(|(p, _, _)| *p != pid as i32);
        let before = state.agents.len();
        state.agents.retain(|agent| agent.pid != pid as i32);
        if state.agents.len() != before {
            write_ledgers(&mut state);
        }
    }
    #[cfg(not(unix))]
    let _ = pid;
}

#[cfg(unix)]
pub fn authorize_peer_pid_for_chat(peer_pid: u32, chat_id: &str) -> bool {
    let expected_origin = zeron_proto::chat_origin(chat_id);
    let (own_agents, other_agents): (Vec<(i32, u64)>, Vec<(i32, u64)>) = {
        let st = state();
        let mut own = Vec::new();
        let mut other = Vec::new();
        for &(pid, start, ref origin) in &st.active_origins {
            if *origin == expected_origin {
                own.push((pid, start));
            } else {
                other.push((pid, start));
            }
        }
        (own, other)
    };
    if own_agents.is_empty() {
        return false;
    }

    let peer_i32 = match i32::try_from(peer_pid) {
        Ok(p) if p > 1 => p,
        _ => return false,
    };

    let table = super::proc_table::read();
    let mut by_pid = std::collections::HashMap::with_capacity(table.len());
    for entry in table {
        by_pid.insert(entry.pid, (entry.ppid, entry.start));
    }

    let mut cur = peer_i32;
    let mut hops = 0usize;
    while cur > 1 && hops < 64 {
        let Some(&(ppid, cur_start)) = by_pid.get(&cur) else {
            break;
        };
        if let Some(start) = cur_start {
            if own_agents
                .iter()
                .any(|&(apid, astart)| apid == cur && astart == start)
            {
                return true;
            }
            if other_agents
                .iter()
                .any(|&(apid, astart)| apid == cur && astart == start)
            {
                return false;
            }
        }
        if ppid > 1 && ppid != cur {
            cur = ppid;
            hops += 1;
        } else {
            break;
        }
    }
    false
}

#[cfg(unix)]
fn write_ledgers(state: &mut State) {
    let Some(engine) = this_engine() else {
        return;
    };
    state
        .agents
        .retain(|agent| super::still_same(agent.pid, Some(agent.start)));
    let ledger = Ledger {
        engine,
        agents: state.agents.clone(),
    };
    let mut dirs = state.dirs.clone();
    dirs.sort();
    dirs.dedup();
    for dir in dirs {
        let path = dir.join(LEDGER_DIR).join(ledger_name(engine));
        if let Err(error) = write_ledger(&path, &ledger) {
            tracing::warn!(path = %path.display(), %error, "could not record the engine's agents");
        }
    }
}

#[cfg(unix)]
fn write_ledger(path: &Path, ledger: &Ledger) -> std::io::Result<()> {
    if ledger.agents.is_empty() {
        return match std::fs::remove_file(path) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        };
    }
    let parent = path.parent().expect("ledger path has a parent");
    std::fs::create_dir_all(parent)?;
    let mut temp = path.as_os_str().to_owned();
    temp.push(".tmp");
    let temp = PathBuf::from(temp);
    let written = (|| {
        let file = std::fs::File::create(&temp)?;
        serde_json::to_writer(&file, ledger)?;
        std::fs::rename(&temp, path)
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    written
}

#[must_use]
pub struct Attachment {
    #[cfg_attr(not(unix), allow(dead_code))]
    dir: PathBuf,
}

pub fn attach(data_dir: &Path) -> Attachment {
    let dir = data_dir.to_path_buf();
    #[cfg(unix)]
    {
        let mut state = state();
        state.dirs.push(dir.clone());
        if !state.agents.is_empty() {
            write_ledgers(&mut state);
        }
    }
    Attachment { dir }
}

impl Drop for Attachment {
    fn drop(&mut self) {
        #[cfg(unix)]
        {
            let mut state = state();
            if let Some(index) = state.dirs.iter().position(|dir| *dir == self.dir) {
                state.dirs.remove(index);
            }
            state
                .agents
                .retain(|agent| super::still_same(agent.pid, Some(agent.start)));
            if state.agents.is_empty()
                && !state.dirs.contains(&self.dir)
                && let Some(engine) = this_engine()
            {
                let _ = std::fs::remove_file(self.dir.join(LEDGER_DIR).join(ledger_name(engine)));
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    End,
    Gone,
    Reused,
    OtherExecutable,
    NotOrphaned,
    LoginRefreshing,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Observed {
    pub start: Option<u64>,
    pub exe: Option<PathBuf>,
    pub argv: Vec<String>,
    pub ppid: Option<i32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Recorder {
    pub pid: i32,
    pub alive: bool,
}

pub fn judge(
    record: &Record,
    now: Option<&Observed>,
    engine: Recorder,
    login_refreshing: bool,
) -> Verdict {
    let Some(now) = now else {
        return Verdict::Gone;
    };
    if now.start != Some(record.start) {
        return Verdict::Reused;
    }
    if now.exe.as_deref() != Some(record.exe.as_path()) && !launched_as(&now.argv, &record.program)
    {
        return Verdict::OtherExecutable;
    }
    let orphaned = !engine.alive && now.ppid.is_some_and(|ppid| ppid == 1 || ppid != engine.pid);
    if !orphaned {
        return Verdict::NotOrphaned;
    }
    if login_refreshing {
        return Verdict::LoginRefreshing;
    }
    Verdict::End
}

fn launched_as(argv: &[String], program: &str) -> bool {
    if program.is_empty() {
        return false;
    }
    let name = |path: &str| {
        Path::new(path)
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
    };
    argv.iter().take(3).any(|arg| {
        arg == program || (!program.contains('/') && name(arg).as_deref() == Some(program))
    })
}

#[cfg(unix)]
fn observe(pid: i32) -> Option<Observed> {
    let start = super::proc_table::start_time(pid)?;
    if super::proc_table::zombie(pid) {
        return None;
    }
    Some(Observed {
        start: Some(start),
        exe: super::proc_table::exe(pid),
        argv: super::proc_table::argv(pid).unwrap_or_default(),
        ppid: super::proc_table::ppid(pid),
    })
}

#[cfg(unix)]
const GRACE: Duration = Duration::from_secs(5);
#[cfg(unix)]
const LOGIN_WAIT: Duration = Duration::from_secs(300);

pub fn sweep_in_background(data_dir: &Path) {
    #[cfg(unix)]
    {
        let dir = data_dir.to_path_buf();
        let started = std::thread::Builder::new()
            .name("zeron-agent-sweep".into())
            .spawn(move || {
                #[cfg(target_os = "linux")]
                super::scope::reset_stale();
                let runtime = match tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    Ok(runtime) => runtime,
                    Err(error) => {
                        tracing::warn!(%error, "no runtime to sweep leftover agents");
                        return;
                    }
                };
                runtime.block_on(sweep(&dir));
            });
        if let Err(error) = started {
            tracing::warn!(%error, "could not start the leftover-agent sweep");
        }
    }
    #[cfg(not(unix))]
    let _ = data_dir;
}

pub async fn sweep(data_dir: &Path) -> Vec<(i32, Verdict)> {
    #[cfg(unix)]
    {
        let folder = data_dir.join(LEDGER_DIR);
        let Ok(entries) = std::fs::read_dir(&folder) else {
            return Vec::new();
        };
        let ours = this_engine().map(ledger_name);
        let mut outcomes = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            if ours
                .as_ref()
                .is_some_and(|ours| name.starts_with(ours.as_str()))
            {
                continue;
            }
            if name.ends_with(".json.tmp") {
                let _ = std::fs::remove_file(&path);
                continue;
            }
            if !name.ends_with(".json") {
                continue;
            }
            let ledger = match std::fs::read(&path)
                .map_err(|error| error.to_string())
                .and_then(|bytes| {
                    serde_json::from_slice::<Ledger>(&bytes).map_err(|error| error.to_string())
                }) {
                Ok(ledger) => ledger,
                Err(error) => {
                    tracing::warn!(path = %path.display(), %error, "unreadable agent ledger; removed");
                    let _ = std::fs::remove_file(&path);
                    continue;
                }
            };
            if super::still_same(ledger.engine.pid, Some(ledger.engine.start)) {
                continue;
            }
            let engine = ledger.engine;
            let verdicts =
                futures::future::join_all(ledger.agents.iter().map(|agent| end(agent, engine)))
                    .await;
            let left: Vec<Record> = ledger
                .agents
                .iter()
                .zip(&verdicts)
                .filter(|(_, verdict)| **verdict == Verdict::LoginRefreshing)
                .map(|(agent, _)| agent.clone())
                .collect();
            for (agent, verdict) in ledger.agents.iter().zip(&verdicts) {
                if *verdict == Verdict::End {
                    tracing::info!(pid = agent.pid, exe = %agent.exe.display(),
                        cwd = ?agent.cwd, engine = ledger.engine.pid,
                        "ended an agent its engine left running");
                }
                outcomes.push((agent.pid, *verdict));
            }
            let rest = Ledger {
                engine: ledger.engine,
                agents: left,
            };
            if let Err(error) = write_ledger(&path, &rest) {
                tracing::warn!(path = %path.display(), %error, "could not update a swept agent ledger");
            }
        }
        outcomes
    }
    #[cfg(not(unix))]
    {
        let _ = data_dir;
        Vec::new()
    }
}

#[cfg(unix)]
async fn end(record: &Record, engine: Engine) -> Verdict {
    let deadline = tokio::time::Instant::now() + LOGIN_WAIT;
    loop {
        let refreshing = crate::claude::refresh_lock::refresh_in_flight(&record.claude_config);
        let recorder = Recorder {
            pid: engine.pid,
            alive: super::still_same(engine.pid, Some(engine.start)),
        };
        match judge(record, observe(record.pid).as_ref(), recorder, refreshing) {
            Verdict::LoginRefreshing => {
                let left = deadline.saturating_duration_since(tokio::time::Instant::now());
                if left.is_zero() {
                    return Verdict::LoginRefreshing;
                }
                crate::claude::refresh_lock::settle(&record.claude_config, left).await;
            }
            Verdict::End => {
                let mut tree = vec![super::Tracked {
                    pid: record.pid,
                    start: Some(record.start),
                }];
                tree.extend(super::descendants(record.pid as u32).await);
                if crate::claude::refresh_lock::refresh_in_flight(&record.claude_config) {
                    continue;
                }
                super::terminate_tree(&tree, GRACE).await;
                return Verdict::End;
            }
            other => return other,
        }
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use super::{Child, Command};
    use std::sync::mpsc;

    struct Job {
        runtime: Option<tokio::runtime::Handle>,
        command: Command,
        reply: mpsc::SyncSender<(Command, std::io::Result<Child>)>,
    }

    fn spawner() -> Option<&'static mpsc::Sender<Job>> {
        static SPAWNER: std::sync::OnceLock<Option<mpsc::Sender<Job>>> = std::sync::OnceLock::new();
        SPAWNER
            .get_or_init(|| {
                let (sender, jobs) = mpsc::channel::<Job>();
                std::thread::Builder::new()
                    .name("zeron-agent-spawner".into())
                    .spawn(move || {
                        for mut job in jobs {
                            let entered = job.runtime.as_ref().map(|runtime| runtime.enter());
                            let spawned = job.command.spawn();
                            drop(entered);
                            let _ = job.reply.send((job.command, spawned));
                        }
                    })
                    .map_err(|error| {
                        tracing::warn!(%error, "no agent spawner thread; agents won't die with the engine")
                    })
                    .ok()
                    .map(|_| sender)
            })
            .as_ref()
    }

    pub(super) fn spawn(command: &mut Command) -> std::io::Result<Child> {
        let Some(spawner) = spawner() else {
            return command.spawn();
        };
        let engine = std::process::id() as libc::pid_t;
        unsafe {
            command.pre_exec(move || {
                if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM) == -1 {
                    return Err(std::io::Error::last_os_error());
                }
                if libc::getppid() != engine {
                    return Err(std::io::Error::from_raw_os_error(libc::ESRCH));
                }
                Ok(())
            });
        }
        let (reply, answer) = mpsc::sync_channel(1);
        let job = Job {
            runtime: tokio::runtime::Handle::try_current().ok(),
            command: std::mem::replace(command, Command::new("")),
            reply,
        };
        if let Err(mpsc::SendError(job)) = spawner.send(job) {
            *command = job.command;
            return command.spawn();
        }
        let (returned, spawned) = answer
            .recv()
            .map_err(|_| std::io::Error::other("the agent spawner thread is gone"))?;
        *command = returned;
        spawned
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record() -> Record {
        Record {
            pid: 4242,
            start: 1_700_000_000_000_000,
            exe: "/bin/bash".into(),
            program: "/home/me/.local/bin/claude".into(),
            pgid: 4242,
            cwd: Some("/tmp/worktree".into()),
            claude_config: "/tmp/home/.claude".into(),
        }
    }

    fn orphan() -> Observed {
        Observed {
            start: Some(record().start),
            exe: Some(record().exe),
            argv: vec!["/bin/sh".into(), record().program, "--print".into()],
            ppid: Some(1),
        }
    }

    const DEAD: Recorder = Recorder {
        pid: 900,
        alive: false,
    };

    #[test]
    fn only_the_recorded_orphan_is_ended() {
        assert_eq!(judge(&record(), Some(&orphan()), DEAD, false), Verdict::End);
    }

    #[test]
    fn an_exited_agent_is_left_alone() {
        assert_eq!(judge(&record(), None, DEAD, false), Verdict::Gone);
    }

    #[test]
    fn a_reused_pid_is_left_alone() {
        let now = Observed {
            start: Some(record().start + 1),
            ..orphan()
        };
        assert_eq!(judge(&record(), Some(&now), DEAD, false), Verdict::Reused);
        let unknown = Observed {
            start: None,
            ..orphan()
        };
        assert_eq!(
            judge(&record(), Some(&unknown), DEAD, false),
            Verdict::Reused
        );
    }

    #[test]
    fn another_executable_is_left_alone() {
        let now = Observed {
            exe: Some("/bin/zsh".into()),
            argv: vec!["zsh".into(), "-l".into()],
            ..orphan()
        };
        assert_eq!(
            judge(&record(), Some(&now), DEAD, false),
            Verdict::OtherExecutable
        );
        let unreadable = Observed {
            exe: None,
            argv: Vec::new(),
            ..orphan()
        };
        assert_eq!(
            judge(&record(), Some(&unreadable), DEAD, false),
            Verdict::OtherExecutable
        );
    }

    #[test]
    fn a_script_is_known_by_its_arguments() {
        let now = Observed {
            exe: Some("/opt/homebrew/bin/node".into()),
            argv: vec!["node".into(), record().program, "--print".into()],
            ..orphan()
        };
        assert_eq!(judge(&record(), Some(&now), DEAD, false), Verdict::End);
        let mention = Observed {
            exe: Some("/usr/bin/grep".into()),
            argv: vec!["grep".into(), "-r".into(), "x".into(), record().program],
            ..orphan()
        };
        assert_eq!(
            judge(&record(), Some(&mention), DEAD, false),
            Verdict::OtherExecutable
        );
    }

    #[test]
    fn an_agent_of_a_live_engine_is_left_alone() {
        let alive = Recorder {
            pid: 900,
            alive: true,
        };
        let child = Observed {
            ppid: Some(900),
            ..orphan()
        };
        assert_eq!(
            judge(&record(), Some(&child), alive, false),
            Verdict::NotOrphaned
        );
        assert_eq!(
            judge(&record(), Some(&orphan()), alive, false),
            Verdict::NotOrphaned
        );
        let unknown = Observed {
            ppid: None,
            ..orphan()
        };
        assert_eq!(
            judge(&record(), Some(&unknown), DEAD, false),
            Verdict::NotOrphaned
        );
    }

    #[test]
    fn an_agent_adopted_by_a_subreaper_is_still_an_orphan() {
        let adopted = Observed {
            ppid: Some(1234),
            ..orphan()
        };
        assert_eq!(judge(&record(), Some(&adopted), DEAD, false), Verdict::End);
    }

    #[test]
    fn a_login_refresh_in_flight_holds_the_signal() {
        assert_eq!(
            judge(&record(), Some(&orphan()), DEAD, true),
            Verdict::LoginRefreshing
        );
        let reused = Observed {
            start: Some(1),
            ..orphan()
        };
        assert_eq!(judge(&record(), Some(&reused), DEAD, true), Verdict::Reused);
    }

    #[cfg(unix)]
    #[test]
    fn the_claude_config_follows_the_commands_own_environment() {
        let mut command = Command::new("claude");
        command.env("CLAUDE_CONFIG_DIR", "/tmp/cfg");
        assert_eq!(claude_config_of(&command), PathBuf::from("/tmp/cfg"));
        command.env("CLAUDE_SECURESTORAGE_CONFIG_DIR", "/tmp/secure");
        assert_eq!(claude_config_of(&command), PathBuf::from("/tmp/secure"));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_agents_get_the_engines_death_signal() {
        if std::env::var_os("ZERON_PDEATHSIG_CHILD").is_some() {
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
                .unwrap();
            runtime.block_on(async {
                let child = tokio::task::spawn_blocking(|| {
                    let mut command = Command::new("sleep");
                    command.arg("300");
                    spawn(&mut command).unwrap()
                })
                .await
                .unwrap();
                println!("agent {}", child.id().unwrap());
                std::mem::forget(child);
                tokio::time::sleep(Duration::from_secs(600)).await;
            });
            return;
        }
        let mut engine = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "process::registry::tests::linux_agents_get_the_engines_death_signal",
                "--nocapture",
                "--test-threads=1",
            ])
            .env("ZERON_PDEATHSIG_CHILD", "1")
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let mut out = std::io::BufReader::new(engine.stdout.take().unwrap());
        let agent = loop {
            let mut line = String::new();
            assert!(
                std::io::BufRead::read_line(&mut out, &mut line).unwrap() > 0,
                "engine exited"
            );
            if let Some((_, pid)) = line.trim().rsplit_once("agent ") {
                break pid.parse::<i32>().unwrap();
            }
        };
        std::thread::sleep(Duration::from_secs(12));
        assert!(
            observe(agent).is_some(),
            "agent died with its calling thread"
        );
        engine.kill().unwrap();
        engine.wait().unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while observe(agent).is_some() {
            if std::time::Instant::now() > deadline {
                unsafe { libc::kill(agent, libc::SIGKILL) };
                panic!("agent outlived its engine");
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn authorize_peer_pid_isolates_simultaneous_chats() {
        assert!(!authorize_peer_pid_for_chat(
            std::process::id(),
            "peer-chat-unregistered"
        ));

        let mut cmd_a = Command::new("/bin/sh");
        cmd_a
            .args(["-c", "sleep 30 & wait"])
            .env(zeron_proto::ORIGIN_ENV, zeron_proto::chat_origin("peer-chat-a"));
        crate::process::owned::configure(&mut cmd_a);
        let mut child_a = crate::process::owned::Child::new(spawn(&mut cmd_a).unwrap());
        let pid_a = child_a.id().unwrap();

        let mut cmd_b = Command::new("/bin/sh");
        cmd_b
            .args(["-c", "sleep 30 & wait"])
            .env(zeron_proto::ORIGIN_ENV, zeron_proto::chat_origin("peer-chat-b"));
        crate::process::owned::configure(&mut cmd_b);
        let mut child_b = crate::process::owned::Child::new(spawn(&mut cmd_b).unwrap());
        let pid_b = child_b.id().unwrap();

        let mut desc_a = Vec::new();
        for _ in 0..40 {
            desc_a = super::super::descendants(pid_a).await;
            if !desc_a.is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(!desc_a.is_empty(), "expected descendant process under chat-a");
        let child_of_a = desc_a[0].pid as u32;
        let child_ppid = super::super::proc_table::read()
            .into_iter()
            .find(|e| e.pid == child_of_a as i32)
            .map(|e| e.ppid);
        assert_eq!(
            child_ppid,
            Some(pid_a as i32),
            "descendant must genuinely report chat-a shell as its kernel parent"
        );

        let mut cmd_pgid_spoof = std::process::Command::new("sleep");
        cmd_pgid_spoof.arg("30");
        let target_pgid = pid_a as libc::pid_t;
        unsafe {
            use std::os::unix::process::CommandExt as _;
            cmd_pgid_spoof.pre_exec(move || {
                if libc::setpgid(0, target_pgid) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let mut pgid_spoof = cmd_pgid_spoof.spawn().unwrap();
        let spoof_pid = pgid_spoof.id();
        let spoof_pgid = unsafe { libc::getpgid(spoof_pid as libc::pid_t) };
        assert_eq!(
            spoof_pgid, target_pgid,
            "spoof sibling must genuinely share chat-a's process group"
        );

        assert!(authorize_peer_pid_for_chat(pid_a, "peer-chat-a"));
        assert!(authorize_peer_pid_for_chat(child_of_a, "peer-chat-a"));
        assert!(!authorize_peer_pid_for_chat(pid_b, "peer-chat-a"));
        assert!(!authorize_peer_pid_for_chat(spoof_pid, "peer-chat-a"));
        assert!(authorize_peer_pid_for_chat(pid_b, "peer-chat-b"));
        assert!(!authorize_peer_pid_for_chat(pid_a, "peer-chat-b"));
        assert!(!authorize_peer_pid_for_chat(child_of_a, "peer-chat-b"));
        assert!(!authorize_peer_pid_for_chat(std::process::id(), "peer-chat-a"));
        assert!(!authorize_peer_pid_for_chat(pid_a, "peer-chat-unregistered"));

        {
            let mut st = state();
            for entry in &mut st.active_origins {
                if entry.0 == pid_a as i32 {
                    entry.1 = entry.1.wrapping_add(1);
                }
            }
        }
        assert!(!authorize_peer_pid_for_chat(pid_a, "peer-chat-a"));
        assert!(!authorize_peer_pid_for_chat(child_of_a, "peer-chat-a"));

        let _ = pgid_spoof.kill();
        let _ = pgid_spoof.wait();
        child_a.shutdown(Duration::from_millis(100)).await;
        child_b.shutdown(Duration::from_millis(100)).await;
    }
}
