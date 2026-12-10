use std::collections::HashMap;
use std::convert::Infallible;
use std::future::Future;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use bytes::Bytes;
use http_body_util::{BodyExt, Full, StreamBody, combinators::UnsyncBoxBody};
use hyper::body::Frame;
use hyper::header::{HeaderMap, HeaderValue};
use hyper::{Method, Request, Response, StatusCode};
use serde_json::{Value, json};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::sync::mpsc;

use crate::jsonrpc::{cap_reply, error_response, handle_request_with_context};
use crate::pool::ExternalMcpPool;
use crate::tools::Tools;
use crate::zeron::Origin;

pub const CLI_HEADER: &str = "x-zeron-cli";

pub const MODERN_VERSIONS: [&str; 1] = ["2026-07-28"];
pub const LEGACY_VERSIONS: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

const META_VERSION: &str = "io.modelcontextprotocol/protocolVersion";
const META_SERVER_INFO: &str = "io.modelcontextprotocol/serverInfo";
const META_SUBSCRIPTION: &str = "io.modelcontextprotocol/subscriptionId";

const HEADER_MISMATCH: i64 = -32020;
const UNSUPPORTED_VERSION: i64 = -32022;
const METHOD_NOT_FOUND: i64 = -32601;
const INVALID_REQUEST: i64 = -32600;
const PARSE_ERROR: i64 = -32700;

const MAX_BODY: usize = 8 * 1024 * 1024;
const PROGRESS_EVERY: Duration = Duration::from_secs(30);
const KEEP_ALIVE_EVERY: Duration = Duration::from_secs(15);
const TOOLS_TTL_MS: u64 = 30_000;
const MAX_CONNECTIONS: usize = 512;
const HEADER_READ_TIMEOUT: Duration = Duration::from_secs(10);
const KEEP_ALIVE_IDLE_TIMEOUT: Duration = Duration::from_secs(300);
const BODY_READ_TIMEOUT: Duration = Duration::from_secs(30);

type Body = UnsyncBoxBody<Bytes, std::io::Error>;

pub type ToolsFactory = Arc<dyn Fn(&Origin) -> Arc<Tools> + Send + Sync>;

pub struct ExternalProxyRequest {
    pub server_id: String,
    pub method: hyper::Method,
    pub headers: hyper::HeaderMap,
    pub body: bytes::Bytes,
}

pub struct ExternalProxyResponse {
    pub status: hyper::StatusCode,
    pub headers: hyper::HeaderMap,
    pub body: UnsyncBoxBody<bytes::Bytes, std::io::Error>,
}

pub trait ExternalMcpProxy: Send + Sync {
    fn forward(
        &self,
        req: ExternalProxyRequest,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<ExternalProxyResponse, String>> + Send>,
    >;
}

pub type PeerAuthorizer = Arc<dyn Fn(u32, &Origin) -> bool + Send + Sync>;

/// What happens to a run's call of a connector's tool, as the engine decides
/// it from what the run's bot may use.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Gate {
    Go,
    /// Not made: why.
    Refuse(String),
    /// Not made now: kept for the person's approval; what the agent is told.
    Held(String),
}

/// The engine's say on a connector call (`chat_id`: the run's chat, from its
/// grant), asked where a call's name and arguments are read: the gateway's
/// `tools/call` here, and every call of the engine's pool.
pub trait ActionGate: Send + Sync {
    /// `server`: a connector's id (`id:<id>`) or a name it is known by.
    fn gate(
        &self,
        chat_id: &str,
        server: &str,
        tool: &str,
        arguments: &Value,
    ) -> Pin<Box<dyn Future<Output = Gate> + Send>>;

    /// Whether `chat_id`'s calls are judged at all (a bot's): what can't be
    /// read of one is refused.
    fn governs(&self, chat_id: &str) -> bool;

    /// Whether `chat_id` mustn't be handed connector `server_id` to call
    /// directly, past every gate.
    fn withholds(&self, chat_id: &str, server_id: &str) -> bool;

    /// Whether `tool` of connector `server_id` is off for `chat_id`: not
    /// offered.
    fn off(&self, chat_id: &str, server_id: &str, tool: &str, read_only: Option<bool>) -> bool;

    /// How strictly `chat_id`'s turn is judged now: 0 not at all, 1 by a
    /// bot's grants, 2 by a bot's grants with an outside event in the turn.
    fn tier(&self, chat_id: &str) -> u8 {
        u8::from(self.governs(chat_id))
    }

    /// [`Self::off`] of each of `tools` (connector id, tool, read-only
    /// hint), judging `chat_id`'s turn once.
    fn offs(&self, chat_id: &str, tools: &[(String, String, Option<bool>)]) -> Vec<bool> {
        tools
            .iter()
            .map(|(server, tool, read_only)| self.off(chat_id, server, tool, *read_only))
            .collect()
    }

    /// The most a run of `chat_id`'s turn may do (sandbox, access): the
    /// strictest of the bots that judge it, and of `also` (the bots a
    /// message about to join it was sent for). `None`: no bot's.
    fn ceiling(
        &self,
        _chat_id: &str,
        _also: &[String],
    ) -> Option<(zeron_proto::SandboxLevel, zeron_proto::AccessMode)> {
        None
    }
}

struct InFlightCall {
    seq: u64,
    abort: tokio::task::AbortHandle,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum GrantScope {
    Run,
    ExternalServer(String),
}

static NEXT_GRANT_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

struct GrantState {
    id: u64,
    run_grant_id: u64,
    token: String,
    origin: Origin,
    scope: GrantScope,
    exec_target: Option<(String, String)>,
    children: Mutex<Vec<Weak<GrantState>>>,
    tools: std::sync::OnceLock<Arc<Tools>>,
    revoked: AtomicBool,
    revoked_notify: Arc<tokio::sync::Notify>,
    revocation: Arc<crate::pool::GrantRevocation>,
    run_dispatch_gate: Arc<Mutex<bool>>,
    dispatch_gate: Arc<Mutex<bool>>,
    uds_only: Arc<AtomicBool>,
    in_flight: Mutex<HashMap<String, InFlightCall>>,
    next_call_seq: std::sync::atomic::AtomicU64,
    listens: Mutex<HashMap<u64, tokio::task::AbortHandle>>,
    active_streams: Mutex<std::collections::HashSet<u64>>,
    next_listen: std::sync::atomic::AtomicU64,
}

impl GrantState {
    fn revoke_and_abort(self: &Arc<Self>, inner: Option<&Inner>) {
        if let Some(inner) = inner {
            lock(&inner.grants).retain(|grant| !Arc::ptr_eq(grant, self));
        }
        {
            let mut in_flight = lock(&self.in_flight);
            self.revoked.store(true, Ordering::Release);
            for (_, call) in in_flight.drain() {
                call.abort.abort();
            }
        }
        {
            let mut closed = lock(&self.dispatch_gate);
            *closed = true;
        }
        self.revocation.revoke();
        self.revoked_notify.notify_waiters();
        {
            let mut listens = lock(&self.listens);
            for (_, stream) in listens.drain() {
                stream.abort();
            }
        }
        let children: Vec<Arc<GrantState>> = {
            let mut list = lock(&self.children);
            list.drain(..).filter_map(|w| w.upgrade()).collect()
        };
        for child in children {
            child.revoke_and_abort(inner);
        }
    }
}

struct TokenFileGuard {
    #[cfg(not(unix))]
    dir: PathBuf,
    path: PathBuf,
    #[cfg(unix)]
    parent_dir_fd: Arc<std::os::fd::OwnedFd>,
    #[cfg(unix)]
    leaf_name: std::ffi::CString,
    #[cfg(unix)]
    leaf_dev: u64,
    #[cfg(unix)]
    leaf_ino: u64,
    #[cfg(unix)]
    file_name: std::ffi::CString,
}

impl Drop for TokenFileGuard {
    fn drop(&mut self) {
        #[cfg(unix)]
        {
            use std::os::fd::{AsRawFd as _, FromRawFd as _};
            let euid = unsafe { libc::geteuid() };
            let raw = unsafe {
                libc::openat(
                    self.parent_dir_fd.as_raw_fd(),
                    self.leaf_name.as_ptr(),
                    libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                )
            };
            if raw >= 0 {
                let leaf_fd = unsafe { std::os::fd::OwnedFd::from_raw_fd(raw) };
                let matches = fstat_fd(leaf_fd.as_raw_fd()).is_some_and(|st| {
                    is_owned_dir(&st, euid)
                        && st.st_dev as u64 == self.leaf_dev
                        && st.st_ino as u64 == self.leaf_ino
                });
                if matches {
                    let _ = unsafe { libc::unlinkat(leaf_fd.as_raw_fd(), self.file_name.as_ptr(), 0) };
                }
                drop(leaf_fd);
                if matches {
                    let _ = unsafe {
                        libc::unlinkat(
                            self.parent_dir_fd.as_raw_fd(),
                            self.leaf_name.as_ptr(),
                            libc::AT_REMOVEDIR,
                        )
                    };
                }
            }
        }
        #[cfg(not(unix))]
        {
            let _ = std::fs::remove_file(&self.path);
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }
}

struct TokenDirGuard {
    dir: PathBuf,
    #[cfg(unix)]
    parent_fd: Arc<std::os::fd::OwnedFd>,
    #[cfg(unix)]
    dir_fd: Arc<std::os::fd::OwnedFd>,
    #[cfg(unix)]
    dir_name: std::ffi::CString,
    #[cfg(unix)]
    dir_dev: u64,
    #[cfg(unix)]
    dir_ino: u64,
}

impl Drop for TokenDirGuard {
    fn drop(&mut self) {
        #[cfg(unix)]
        {
            use std::os::fd::AsRawFd as _;
            let euid = unsafe { libc::geteuid() };
            let dir_matches = fstat_fd(self.dir_fd.as_raw_fd()).is_some_and(|st| {
                is_owned_dir(&st, euid)
                    && st.st_dev as u64 == self.dir_dev
                    && st.st_ino as u64 == self.dir_ino
            });
            if !dir_matches {
                return;
            }
            let _ = unsafe { libc::fchmod(self.dir_fd.as_raw_fd(), 0o700) };
            remove_dir_children_fd(self.dir_fd.as_raw_fd(), euid, 0);
            let mut parent_entry: libc::stat = unsafe { std::mem::zeroed() };
            if unsafe {
                libc::fstatat(
                    self.parent_fd.as_raw_fd(),
                    self.dir_name.as_ptr(),
                    &mut parent_entry,
                    libc::AT_SYMLINK_NOFOLLOW,
                )
            } == 0
                && is_owned_dir(&parent_entry, euid)
                && parent_entry.st_dev as u64 == self.dir_dev
                && parent_entry.st_ino as u64 == self.dir_ino
            {
                let _ = unsafe {
                    libc::unlinkat(
                        self.parent_fd.as_raw_fd(),
                        self.dir_name.as_ptr(),
                        libc::AT_REMOVEDIR,
                    )
                };
            }
        }
        #[cfg(not(unix))]
        {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }
}

const TOKEN_DIR_PREFIX: &str = "zeron-mcp-grants-";

#[cfg(unix)]
fn c_path(path: &std::path::Path) -> Option<std::ffi::CString> {
    use std::os::unix::ffi::OsStrExt as _;
    std::ffi::CString::new(path.as_os_str().as_bytes()).ok()
}

#[cfg(unix)]
fn open_dir_nofollow(path: &std::path::Path) -> Option<std::os::fd::OwnedFd> {
    use std::os::fd::FromRawFd as _;
    let c = c_path(path)?;
    let fd = unsafe {
        libc::open(
            c.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return None;
    }
    Some(unsafe { std::os::fd::OwnedFd::from_raw_fd(fd) })
}

#[cfg(unix)]
fn fstat_fd(fd: std::os::fd::RawFd) -> Option<libc::stat> {
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstat(fd, &mut st) } == 0 {
        Some(st)
    } else {
        None
    }
}

#[cfg(unix)]
fn is_owned_dir(st: &libc::stat, euid: libc::uid_t) -> bool {
    (st.st_mode & libc::S_IFMT) == libc::S_IFDIR && st.st_uid == euid
}

#[cfg(unix)]
fn chmod_owned_child_dir_nofollow(
    parent_fd: std::os::fd::RawFd,
    c_name: &std::ffi::CStr,
    euid: libc::uid_t,
) -> Option<(u64, u64)> {
    #[cfg(target_os = "linux")]
    {
        use std::os::fd::{AsRawFd as _, FromRawFd as _};
        let child_raw = unsafe {
            libc::openat(
                parent_fd,
                c_name.as_ptr(),
                libc::O_PATH | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if child_raw < 0 {
            return None;
        }
        let child_fd = unsafe { std::os::fd::OwnedFd::from_raw_fd(child_raw) };
        let fd_st = fstat_fd(child_fd.as_raw_fd())?;
        if !is_owned_dir(&fd_st, euid) {
            return None;
        }
        let proc_fd =
            std::ffi::CString::new(format!("/proc/self/fd/{}", child_fd.as_raw_fd())).ok()?;
        if unsafe { libc::chmod(proc_fd.as_ptr(), 0o700) } != 0 {
            return None;
        }
        Some((fd_st.st_dev as u64, fd_st.st_ino as u64))
    }
    #[cfg(target_os = "macos")]
    {
        use std::os::fd::{AsRawFd as _, FromRawFd as _};
        let child_raw = unsafe {
            libc::openat(
                parent_fd,
                c_name.as_ptr(),
                libc::O_SEARCH | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if child_raw < 0 {
            return None;
        }
        let child_fd = unsafe { std::os::fd::OwnedFd::from_raw_fd(child_raw) };
        let fd_st = fstat_fd(child_fd.as_raw_fd())?;
        if !is_owned_dir(&fd_st, euid) {
            return None;
        }
        if unsafe { libc::fchmod(child_fd.as_raw_fd(), 0o700) } != 0 {
            return None;
        }
        Some((fd_st.st_dev as u64, fd_st.st_ino as u64))
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        use std::os::fd::{AsRawFd as _, FromRawFd as _};
        let child_raw = unsafe {
            libc::openat(
                parent_fd,
                c_name.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if child_raw < 0 {
            return None;
        }
        let child_fd = unsafe { std::os::fd::OwnedFd::from_raw_fd(child_raw) };
        let fd_st = fstat_fd(child_fd.as_raw_fd())?;
        if !is_owned_dir(&fd_st, euid) {
            return None;
        }
        if unsafe { libc::fchmod(child_fd.as_raw_fd(), 0o700) } != 0 {
            return None;
        }
        Some((fd_st.st_dev as u64, fd_st.st_ino as u64))
    }
}

#[cfg(unix)]
fn remove_dir_children_fd(dir_fd: std::os::fd::RawFd, euid: libc::uid_t, depth: usize) {
    if depth > 8 {
        return;
    }
    let dup_fd = unsafe { libc::fcntl(dir_fd, libc::F_DUPFD_CLOEXEC, 0) };
    if dup_fd < 0 {
        return;
    }
    let _ = unsafe { libc::lseek(dup_fd, 0, libc::SEEK_SET) };
    let dirp = unsafe { libc::fdopendir(dup_fd) };
    if dirp.is_null() {
        unsafe { libc::close(dup_fd) };
        return;
    }
    let sub_fd = unsafe { libc::dirfd(dirp) };
    loop {
        let ent = unsafe { libc::readdir(dirp) };
        if ent.is_null() {
            break;
        }
        let name_cstr = unsafe { std::ffi::CStr::from_ptr((*ent).d_name.as_ptr()) };
        let name_bytes = name_cstr.to_bytes();
        if name_bytes == b"." || name_bytes == b".." {
            continue;
        }
        let mut child_st: libc::stat = unsafe { std::mem::zeroed() };
        if unsafe {
            libc::fstatat(
                sub_fd,
                name_cstr.as_ptr(),
                &mut child_st,
                libc::AT_SYMLINK_NOFOLLOW,
            )
        } != 0
        {
            continue;
        }
        if (child_st.st_mode & libc::S_IFMT) == libc::S_IFDIR {
            remove_dir_tree_at_nofollow(sub_fd, name_cstr, euid, depth + 1);
        } else {
            let _ = unsafe { libc::unlinkat(sub_fd, name_cstr.as_ptr(), 0) };
        }
    }
    unsafe { libc::closedir(dirp) };
}

#[cfg(unix)]
fn remove_dir_tree_at_nofollow(
    parent_fd: std::os::fd::RawFd,
    c_name: &std::ffi::CStr,
    euid: libc::uid_t,
    depth: usize,
) {
    use std::os::fd::{AsRawFd as _, FromRawFd as _};
    if depth > 8 {
        return;
    }
    let Some((expected_dev, expected_ino)) = chmod_owned_child_dir_nofollow(parent_fd, c_name, euid)
    else {
        return;
    };
    let raw = unsafe {
        libc::openat(
            parent_fd,
            c_name.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if raw < 0 {
        return;
    }
    let dir_fd = unsafe { std::os::fd::OwnedFd::from_raw_fd(raw) };
    let Some(st) = fstat_fd(dir_fd.as_raw_fd()) else {
        return;
    };
    if !is_owned_dir(&st, euid)
        || st.st_dev as u64 != expected_dev
        || st.st_ino as u64 != expected_ino
    {
        return;
    }
    remove_dir_children_fd(dir_fd.as_raw_fd(), euid, depth);
    drop(dir_fd);
    let _ = unsafe { libc::unlinkat(parent_fd, c_name.as_ptr(), libc::AT_REMOVEDIR) };
}

#[cfg(unix)]
fn sweep_dead_token_dirs_fd(base_fd: std::os::fd::RawFd) {
    let euid = unsafe { libc::geteuid() };
    let Some(base_st) = fstat_fd(base_fd) else {
        return;
    };
    if !is_owned_dir(&base_st, euid) {
        return;
    }
    let dup_fd = unsafe { libc::fcntl(base_fd, libc::F_DUPFD_CLOEXEC, 0) };
    if dup_fd < 0 {
        return;
    }
    let dirp = unsafe { libc::fdopendir(dup_fd) };
    if dirp.is_null() {
        unsafe { libc::close(dup_fd) };
        return;
    }
    let my_pid = std::process::id();
    let mut dead_names: Vec<std::ffi::CString> = Vec::new();
    loop {
        let ent = unsafe { libc::readdir(dirp) };
        if ent.is_null() {
            break;
        }
        let name_cstr = unsafe { std::ffi::CStr::from_ptr((*ent).d_name.as_ptr()) };
        let Ok(name) = name_cstr.to_str() else {
            continue;
        };
        let Some(rest) = name.strip_prefix(TOKEN_DIR_PREFIX) else {
            continue;
        };
        let Some((pid_str, _)) = rest.split_once('-') else {
            continue;
        };
        let Ok(pid) = pid_str.parse::<u32>() else {
            continue;
        };
        if pid == 0 || pid == my_pid {
            continue;
        }
        let rc = unsafe { libc::kill(pid as libc::pid_t, 0) };
        if rc == -1 && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH) {
            dead_names.push(name_cstr.to_owned());
        }
    }
    unsafe { libc::closedir(dirp) };
    for c_name in dead_names {
        remove_dir_tree_at_nofollow(base_fd, &c_name, euid, 0);
    }
}

#[cfg(all(unix, test))]
fn sweep_dead_token_dirs(base: &std::path::Path) {
    use std::os::fd::AsRawFd as _;
    if let Some(base_fd) = open_dir_nofollow(base) {
        sweep_dead_token_dirs_fd(base_fd.as_raw_fd());
    }
}

#[cfg(unix)]
fn verified_grant_root() -> Option<(PathBuf, Arc<std::os::fd::OwnedFd>)> {
    use std::os::fd::AsRawFd as _;
    use std::os::unix::fs::DirBuilderExt;
    let euid = unsafe { libc::geteuid() };
    let root = std::env::temp_dir().join(format!("{TOKEN_DIR_PREFIX}u{euid}"));
    let mut b = std::fs::DirBuilder::new();
    b.mode(0o700);
    let _ = b.create(&root);
    let fd = open_dir_nofollow(&root)?;
    let st = fstat_fd(fd.as_raw_fd())?;
    if !is_owned_dir(&st, euid) {
        return None;
    }
    if (st.st_mode & 0o077) != 0 && unsafe { libc::fchmod(fd.as_raw_fd(), 0o700) } != 0 {
        return None;
    }
    Some((root, Arc::new(fd)))
}

fn create_private_token_dir() -> std::io::Result<TokenDirGuard> {
    let name = format!("{TOKEN_DIR_PREFIX}{}-{}", std::process::id(), uuid::Uuid::new_v4());
    #[cfg(unix)]
    {
        use std::os::fd::{AsRawFd as _, FromRawFd as _};
        let (base, parent_fd) = if let Some((root, root_fd)) = verified_grant_root() {
            sweep_dead_token_dirs_fd(root_fd.as_raw_fd());
            (root, root_fd)
        } else {
            let tmp = std::env::temp_dir();
            let tmp_fd = open_dir_nofollow(&tmp).ok_or_else(|| {
                std::io::Error::other("could not open temporary directory for grant storage")
            })?;
            (tmp, Arc::new(tmp_fd))
        };
        let c_name = std::ffi::CString::new(name.as_str())
            .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidInput, "invalid dir name"))?;
        if unsafe { libc::mkdirat(parent_fd.as_raw_fd(), c_name.as_ptr(), 0o700) } != 0 {
            return Err(std::io::Error::last_os_error());
        }
        let raw_dir_fd = unsafe {
            libc::openat(
                parent_fd.as_raw_fd(),
                c_name.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if raw_dir_fd < 0 {
            let err = std::io::Error::last_os_error();
            let _ = unsafe { libc::unlinkat(parent_fd.as_raw_fd(), c_name.as_ptr(), libc::AT_REMOVEDIR) };
            return Err(err);
        }
        let dir_fd = Arc::new(unsafe { std::os::fd::OwnedFd::from_raw_fd(raw_dir_fd) });
        let dir_st = fstat_fd(dir_fd.as_raw_fd())
            .ok_or_else(|| std::io::Error::other("could not stat created token directory"))?;
        if unsafe { libc::fchmod(dir_fd.as_raw_fd(), 0o300) } != 0 {
            let err = std::io::Error::last_os_error();
            let _ = unsafe { libc::unlinkat(parent_fd.as_raw_fd(), c_name.as_ptr(), libc::AT_REMOVEDIR) };
            return Err(err);
        }
        Ok(TokenDirGuard {
            dir: base.join(name),
            parent_fd,
            dir_fd,
            dir_name: c_name,
            dir_dev: dir_st.st_dev as u64,
            dir_ino: dir_st.st_ino as u64,
        })
    }
    #[cfg(not(unix))]
    {
        let dir = std::env::temp_dir().join(name);
        std::fs::DirBuilder::new().create(&dir)?;
        Ok(TokenDirGuard { dir })
    }
}

fn write_private_file(
    token_dir: &TokenDirGuard,
    filename: &str,
    contents: &[u8],
) -> std::io::Result<TokenFileGuard> {
    use std::io::Write as _;
    let leaf_str = uuid::Uuid::new_v4().to_string();
    let leaf_dir = token_dir.dir.join(&leaf_str);
    let path = leaf_dir.join(filename);

    #[cfg(unix)]
    {
        use std::os::fd::{AsRawFd as _, FromRawFd as _};
        let leaf_name = std::ffi::CString::new(leaf_str.as_str()).map_err(|_| {
            std::io::Error::new(std::io::ErrorKind::InvalidInput, "invalid leaf name")
        })?;
        let file_name = std::ffi::CString::new(filename).map_err(|_| {
            std::io::Error::new(std::io::ErrorKind::InvalidInput, "invalid file name")
        })?;
        let parent_raw = token_dir.dir_fd.as_raw_fd();
        if unsafe { libc::mkdirat(parent_raw, leaf_name.as_ptr(), 0o700) } != 0 {
            return Err(std::io::Error::last_os_error());
        }
        let leaf_raw = unsafe {
            libc::openat(
                parent_raw,
                leaf_name.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if leaf_raw < 0 {
            let err = std::io::Error::last_os_error();
            let _ = unsafe { libc::unlinkat(parent_raw, leaf_name.as_ptr(), libc::AT_REMOVEDIR) };
            return Err(err);
        }
        let leaf_fd = unsafe { std::os::fd::OwnedFd::from_raw_fd(leaf_raw) };
        let leaf_st = fstat_fd(leaf_fd.as_raw_fd())
            .ok_or_else(|| std::io::Error::other("could not stat grant leaf directory"))?;
        let file_raw = unsafe {
            libc::openat(
                leaf_fd.as_raw_fd(),
                file_name.as_ptr(),
                libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                0o600 as libc::c_uint,
            )
        };
        if file_raw < 0 {
            let err = std::io::Error::last_os_error();
            drop(leaf_fd);
            let _ = unsafe { libc::unlinkat(parent_raw, leaf_name.as_ptr(), libc::AT_REMOVEDIR) };
            return Err(err);
        }
        let mut file = unsafe { std::fs::File::from_raw_fd(file_raw) };
        if let Err(err) = file.write_all(contents) {
            drop(file);
            let _ = unsafe { libc::unlinkat(leaf_fd.as_raw_fd(), file_name.as_ptr(), 0) };
            drop(leaf_fd);
            let _ = unsafe { libc::unlinkat(parent_raw, leaf_name.as_ptr(), libc::AT_REMOVEDIR) };
            return Err(err);
        }
        Ok(TokenFileGuard {
            path,
            parent_dir_fd: token_dir.dir_fd.clone(),
            leaf_name,
            leaf_dev: leaf_st.st_dev as u64,
            leaf_ino: leaf_st.st_ino as u64,
            file_name,
        })
    }
    #[cfg(not(unix))]
    {
        std::fs::DirBuilder::new().create(&leaf_dir)?;
        let mut file = match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(f) => f,
            Err(err) => {
                let _ = std::fs::remove_dir_all(&leaf_dir);
                return Err(err);
            }
        };
        if let Err(err) = file.write_all(contents) {
            drop(file);
            let _ = std::fs::remove_dir_all(&leaf_dir);
            return Err(err);
        }
        Ok(TokenFileGuard {
            dir: leaf_dir,
            path,
        })
    }
}

#[cfg(unix)]
struct SocketDirGuard {
    path: PathBuf,
    parent_fd: std::os::fd::OwnedFd,
    dir_fd: std::os::fd::OwnedFd,
    dir_name: std::ffi::CString,
    sock_name: std::ffi::CString,
    dir_dev: u64,
    dir_ino: u64,
}

#[cfg(unix)]
impl Drop for SocketDirGuard {
    fn drop(&mut self) {
        use std::os::fd::AsRawFd as _;
        let euid = unsafe { libc::geteuid() };
        let matches = fstat_fd(self.dir_fd.as_raw_fd()).is_some_and(|st| {
            is_owned_dir(&st, euid)
                && st.st_dev as u64 == self.dir_dev
                && st.st_ino as u64 == self.dir_ino
        });
        if !matches {
            return;
        }
        let _ = unsafe { libc::unlinkat(self.dir_fd.as_raw_fd(), self.sock_name.as_ptr(), 0) };
        let mut parent_entry: libc::stat = unsafe { std::mem::zeroed() };
        if unsafe {
            libc::fstatat(
                self.parent_fd.as_raw_fd(),
                self.dir_name.as_ptr(),
                &mut parent_entry,
                libc::AT_SYMLINK_NOFOLLOW,
            )
        } == 0
            && is_owned_dir(&parent_entry, euid)
            && parent_entry.st_dev as u64 == self.dir_dev
            && parent_entry.st_ino as u64 == self.dir_ino
        {
            let _ = unsafe {
                libc::unlinkat(
                    self.parent_fd.as_raw_fd(),
                    self.dir_name.as_ptr(),
                    libc::AT_REMOVEDIR,
                )
            };
        }
    }
}

#[cfg(unix)]
fn bind_private_unix_socket() -> std::io::Result<(tokio::net::UnixListener, SocketDirGuard)> {
    use std::os::fd::{AsRawFd as _, FromRawFd as _};
    let short_id = &uuid::Uuid::new_v4().simple().to_string()[..12];
    let dir_name_str = format!("zm-{}-{short_id}", std::process::id());
    let temp = std::env::temp_dir();
    let candidate = temp.join(&dir_name_str).join("s");
    let base = if candidate.as_os_str().len() < 96 {
        temp
    } else {
        PathBuf::from("/tmp")
    };
    let parent_fd = open_dir_nofollow(&base)
        .ok_or_else(|| std::io::Error::other("could not open socket parent directory"))?;
    let dir_name = std::ffi::CString::new(dir_name_str.as_str())
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidInput, "invalid dir name"))?;
    let sock_name = std::ffi::CString::new("s").expect("static socket name");
    if unsafe { libc::mkdirat(parent_fd.as_raw_fd(), dir_name.as_ptr(), 0o700) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    let dir_raw = unsafe {
        libc::openat(
            parent_fd.as_raw_fd(),
            dir_name.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if dir_raw < 0 {
        let err = std::io::Error::last_os_error();
        let _ = unsafe { libc::unlinkat(parent_fd.as_raw_fd(), dir_name.as_ptr(), libc::AT_REMOVEDIR) };
        return Err(err);
    }
    let dir_fd = unsafe { std::os::fd::OwnedFd::from_raw_fd(dir_raw) };
    let dir_st = fstat_fd(dir_fd.as_raw_fd())
        .ok_or_else(|| std::io::Error::other("could not stat socket directory"))?;
    if unsafe { libc::fchmod(dir_fd.as_raw_fd(), 0o700) } != 0 {
        let err = std::io::Error::last_os_error();
        drop(dir_fd);
        let _ = unsafe { libc::unlinkat(parent_fd.as_raw_fd(), dir_name.as_ptr(), libc::AT_REMOVEDIR) };
        return Err(err);
    }
    let path = base.join(&dir_name_str).join("s");
    let listener = match tokio::net::UnixListener::bind(&path) {
        Ok(l) => l,
        Err(err) => {
            drop(dir_fd);
            let _ = unsafe { libc::unlinkat(parent_fd.as_raw_fd(), dir_name.as_ptr(), libc::AT_REMOVEDIR) };
            return Err(err);
        }
    };
    let _ = unsafe { libc::fchmodat(dir_fd.as_raw_fd(), sock_name.as_ptr(), 0o600, 0) };
    Ok((
        listener,
        SocketDirGuard {
            path,
            parent_fd,
            dir_fd,
            dir_name,
            sock_name,
            dir_dev: dir_st.st_dev as u64,
            dir_ino: dir_st.st_ino as u64,
        },
    ))
}

struct Inner {
    port: u16,
    factory: ToolsFactory,
    external: Option<Arc<dyn ExternalMcpProxy>>,
    pool: Option<Arc<dyn ExternalMcpPool>>,
    grants: Mutex<Vec<Arc<GrantState>>>,
    token_dir: std::sync::OnceLock<TokenDirGuard>,
    token_dir_lock: Mutex<()>,
    peer_authorizer: Mutex<Option<PeerAuthorizer>>,
    action_gate: Mutex<Option<Arc<dyn ActionGate>>>,
    #[cfg(unix)]
    socket_path: Option<PathBuf>,
}

impl Inner {
    /// Whether `grant`'s chat is a bot's, its calls judged.
    fn governs(&self, grant: &GrantState) -> bool {
        let gate = lock(&self.action_gate).clone();
        match (gate, grant.origin.chat_id.as_deref().filter(|c| !c.is_empty())) {
            (Some(gate), Some(chat)) => gate.governs(chat),
            _ => false,
        }
    }

    /// The engine's say on `grant`'s call of `tool` on `server` (go, with no
    /// gate or no chat).
    async fn gate(&self, grant: &GrantState, server: &str, tool: &str, arguments: &Value) -> Gate {
        let gate = lock(&self.action_gate).clone();
        match (gate, grant.origin.chat_id.as_deref().filter(|c| !c.is_empty())) {
            (Some(gate), Some(chat)) => gate.gate(chat, server, tool, arguments).await,
            _ => Gate::Go,
        }
    }

    fn has_peer_authenticated_transport(&self) -> bool {
        #[cfg(unix)]
        {
            self.socket_path.is_some()
        }
        #[cfg(not(unix))]
        {
            false
        }
    }
}

pub struct Grant {
    inner: Weak<Inner>,
    state: Arc<GrantState>,
    token_file: Mutex<Option<TokenFileGuard>>,
    run_file: Mutex<Option<TokenFileGuard>>,
}

impl Grant {
    pub fn id(&self) -> u64 {
        self.state.id
    }

    pub fn run_grant_id(&self) -> u64 {
        self.state.run_grant_id
    }

    pub fn exec_doc_id(&self) -> Option<&str> {
        self.state.exec_target.as_ref().map(|(d, _)| d.as_str())
    }

    pub fn execution_key(&self) -> Option<&str> {
        self.state.exec_target.as_ref().map(|(_, k)| k.as_str())
    }

    pub fn child_for_exec(
        &self,
        doc_id: impl Into<String>,
        execution_key: impl Into<String>,
    ) -> std::io::Result<Grant> {
        if self.state.scope != GrantScope::Run || self.state.exec_target.is_some() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "per-execution child grants require a root parent run grant",
            ));
        }
        let doc_id = doc_id.into();
        let execution_key = execution_key.into();
        if doc_id.is_empty() || execution_key.is_empty() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "doc_id and execution_key must be non-empty",
            ));
        }
        let inner = self
            .inner
            .upgrade()
            .ok_or_else(|| std::io::Error::other("MCP HTTP server is closed"))?;
        if self.state.revoked.load(Ordering::Acquire) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "parent run grant is revoked",
            ));
        }
        let token = zeron_rpc::ipc_auth::generate_token()?;
        let child = Arc::new(GrantState {
            id: NEXT_GRANT_ID.fetch_add(1, Ordering::Relaxed),
            run_grant_id: self.state.run_grant_id,
            token,
            origin: self.state.origin.clone(),
            scope: GrantScope::Run,
            exec_target: Some((doc_id, execution_key)),
            children: Mutex::new(Vec::new()),
            tools: std::sync::OnceLock::new(),
            revoked: AtomicBool::new(false),
            revoked_notify: Arc::new(tokio::sync::Notify::new()),
            revocation: crate::pool::GrantRevocation::new(),
            run_dispatch_gate: Arc::clone(&self.state.run_dispatch_gate),
            dispatch_gate: Arc::new(Mutex::new(false)),
            uds_only: Arc::clone(&self.state.uds_only),
            in_flight: Mutex::new(HashMap::new()),
            next_call_seq: std::sync::atomic::AtomicU64::new(1),
            listens: Mutex::new(HashMap::new()),
            active_streams: Mutex::new(std::collections::HashSet::new()),
            next_listen: std::sync::atomic::AtomicU64::new(0),
        });
        {
            let mut kids = lock(&self.state.children);
            if self.state.revoked.load(Ordering::Acquire) {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "parent run grant is revoked",
                ));
            }
            kids.retain(|w| w.strong_count() > 0);
            kids.push(Arc::downgrade(&child));
        }
        lock(&inner.grants).push(child.clone());
        if self.state.revoked.load(Ordering::Acquire) {
            child.revoke_and_abort(Some(&inner));
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "parent run grant is revoked",
            ));
        }
        Ok(Grant {
            inner: Arc::downgrade(&inner),
            state: child,
            token_file: Mutex::new(None),
            run_file: Mutex::new(None),
        })
    }

    pub fn token(&self) -> &str {
        &self.state.token
    }

    pub fn origin(&self) -> &Origin {
        &self.state.origin
    }

    pub fn require_uds_peer_identity(&self) -> std::io::Result<()> {
        if self.state.scope != GrantScope::Run {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "peer-authenticated CLI mode requires a general run grant",
            ));
        }
        let Some(inner) = self.inner.upgrade() else {
            return Err(std::io::Error::other("MCP HTTP server is closed"));
        };
        if !inner.has_peer_authenticated_transport() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::Unsupported,
                "peer-authenticated local MCP transport is unavailable",
            ));
        }
        self.state.uds_only.store(true, Ordering::Release);
        Ok(())
    }

    fn ensure_token_dir(inner: &Inner) -> std::io::Result<&TokenDirGuard> {
        let _guard = lock(&inner.token_dir_lock);
        if let Some(existing) = inner.token_dir.get() {
            Ok(existing)
        } else {
            let created = create_private_token_dir()?;
            let _ = inner.token_dir.set(created);
            Ok(inner.token_dir.get().expect("just set"))
        }
    }

    pub fn token_file(&self) -> std::io::Result<PathBuf> {
        let mut slot = lock(&self.token_file);
        if let Some(guard) = slot.as_ref() {
            return Ok(guard.path.clone());
        }
        let inner = self
            .inner
            .upgrade()
            .ok_or_else(|| std::io::Error::other("MCP HTTP server is closed"))?;
        let dir = Self::ensure_token_dir(&inner)?;
        let guard = write_private_file(dir, "grant", self.state.token.as_bytes())?;
        let path = guard.path.clone();
        *slot = Some(guard);
        Ok(path)
    }

    pub fn run_file(&self) -> std::io::Result<PathBuf> {
        if self.state.scope != GrantScope::Run {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "external server gateway grants cannot be written to ZERON_RUN_FILE",
            ));
        }
        let mut slot = lock(&self.run_file);
        if let Some(guard) = slot.as_ref() {
            return Ok(guard.path.clone());
        }
        let inner = self
            .inner
            .upgrade()
            .ok_or_else(|| std::io::Error::other("MCP HTTP server is closed"))?;
        if self.state.uds_only.load(Ordering::Acquire) && !inner.has_peer_authenticated_transport() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::Unsupported,
                "peer-authenticated local MCP transport is unavailable",
            ));
        }
        let dir = Self::ensure_token_dir(&inner)?;
        let mut obj = json!({
            "url": format!("http://127.0.0.1:{}/mcp", inner.port),
            "token": &self.state.token,
        });
        #[cfg(unix)]
        if let Some(sock) = inner.socket_path.as_ref().and_then(|p| p.to_str()) {
            obj["socket"] = Value::String(sock.to_owned());
        }
        let payload = obj.to_string();
        let guard = write_private_file(dir, "run", payload.as_bytes())?;
        let path = guard.path.clone();
        *slot = Some(guard);
        Ok(path)
    }
}

impl std::fmt::Debug for Grant {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Grant")
            .field("origin", &self.state.origin)
            .field("scope", &self.state.scope)
            .finish()
    }
}

impl Drop for Grant {
    fn drop(&mut self) {
        let inner = self.inner.upgrade();
        self.state.revoke_and_abort(inner.as_deref());
    }
}

pub struct McpHttpServer {
    inner: Arc<Inner>,
    accept: tokio::task::JoinHandle<()>,
    #[cfg(unix)]
    uds_accept: Option<tokio::task::JoinHandle<()>>,
    #[cfg(unix)]
    _socket_guard: Option<SocketDirGuard>,
}

impl Drop for McpHttpServer {
    fn drop(&mut self) {
        self.accept.abort();
        #[cfg(unix)]
        if let Some(task) = self.uds_accept.take() {
            task.abort();
        }
    }
}

impl McpHttpServer {
    pub async fn bind(factory: ToolsFactory) -> std::io::Result<Self> {
        Self::bind_with_external(factory, None).await
    }

    pub async fn bind_with_external(
        factory: ToolsFactory,
        external: Option<Arc<dyn ExternalMcpProxy>>,
    ) -> std::io::Result<Self> {
        Self::bind_inner(factory, external, None, MAX_CONNECTIONS, true).await
    }

    pub async fn bind_with_backends(
        factory: ToolsFactory,
        external: Option<Arc<dyn ExternalMcpProxy>>,
        pool: Option<Arc<dyn ExternalMcpPool>>,
    ) -> std::io::Result<Self> {
        Self::bind_inner(factory, external, pool, MAX_CONNECTIONS, true).await
    }

    #[cfg(test)]
    async fn bind_with(factory: ToolsFactory, max_connections: usize) -> std::io::Result<Self> {
        Self::bind_inner(factory, None, None, max_connections, true).await
    }

    #[cfg(test)]
    pub async fn bind_without_uds_for_test(factory: ToolsFactory) -> std::io::Result<Self> {
        Self::bind_inner(factory, None, None, MAX_CONNECTIONS, false).await
    }

    async fn bind_inner(
        factory: ToolsFactory,
        external: Option<Arc<dyn ExternalMcpProxy>>,
        pool: Option<Arc<dyn ExternalMcpPool>>,
        max_connections: usize,
        enable_uds: bool,
    ) -> std::io::Result<Self> {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await?;
        let port = listener.local_addr()?.port();
        #[cfg(not(unix))]
        let _ = enable_uds;
        #[cfg(unix)]
        let (uds_listener, socket_guard, socket_path) = if enable_uds {
            match bind_private_unix_socket() {
                Ok((l, guard)) => {
                    let p = guard.path.clone();
                    (Some(l), Some(guard), Some(p))
                }
                Err(err) => {
                    tracing::warn!(error = %err, "mcp http: could not bind private Unix socket; CLI-only mode will fall back to MCP transport");
                    (None, None, None)
                }
            }
        } else {
            (None, None, None)
        };
        let inner = Arc::new(Inner {
            port,
            factory,
            external,
            pool,
            grants: Mutex::new(Vec::new()),
            token_dir: std::sync::OnceLock::new(),
            token_dir_lock: Mutex::new(()),
            peer_authorizer: Mutex::new(None),
            action_gate: Mutex::new(None),
            #[cfg(unix)]
            socket_path,
        });
        let weak = Arc::downgrade(&inner);
        let tcp_slots = Arc::new(tokio::sync::Semaphore::new(max_connections));
        let tcp_weak = weak.clone();
        let accept = tokio::spawn(async move {
            loop {
                let Ok(slot) = tcp_slots.clone().acquire_owned().await else {
                    return;
                };
                let (stream, peer) = match listener.accept().await {
                    Ok(accepted) => accepted,
                    Err(err) => {
                        tracing::warn!(error = %err, "mcp http: accept failed");
                        tokio::time::sleep(Duration::from_millis(100)).await;
                        continue;
                    }
                };
                let Some(inner) = tcp_weak.upgrade() else { return };
                tokio::spawn(async move {
                    serve_socket(inner, stream, peer).await;
                    drop(slot);
                });
            }
        });
        #[cfg(unix)]
        let uds_accept = uds_listener.map(|uds| {
            let uds_slots = Arc::new(tokio::sync::Semaphore::new(max_connections));
            tokio::spawn(async move {
                loop {
                    let Ok(slot) = uds_slots.clone().acquire_owned().await else {
                        return;
                    };
                    let (stream, _) = match uds.accept().await {
                        Ok(accepted) => accepted,
                        Err(err) => {
                            tracing::warn!(error = %err, "mcp uds: accept failed");
                            tokio::time::sleep(Duration::from_millis(100)).await;
                            continue;
                        }
                    };
                    let peer_pid = stream
                        .peer_cred()
                        .ok()
                        .and_then(|cred| cred.pid())
                        .and_then(|pid| u32::try_from(pid).ok());
                    let Some(inner) = weak.upgrade() else { return };
                    tokio::spawn(async move {
                        serve_io(inner, stream, peer_pid).await;
                        drop(slot);
                    });
                }
            })
        });
        tracing::info!(port, "agent MCP endpoint listening");
        Ok(Self {
            inner,
            accept,
            #[cfg(unix)]
            uds_accept,
            #[cfg(unix)]
            _socket_guard: socket_guard,
        })
    }

    pub fn set_peer_authorizer(&self, auth: PeerAuthorizer) {
        *lock(&self.inner.peer_authorizer) = Some(auth);
    }

    pub fn set_action_gate(&self, gate: Arc<dyn ActionGate>) {
        *lock(&self.inner.action_gate) = Some(gate);
    }

    pub fn has_peer_authenticated_transport(&self) -> bool {
        self.inner.has_peer_authenticated_transport()
    }

    #[cfg(unix)]
    pub fn socket_path(&self) -> Option<&std::path::Path> {
        self.inner.socket_path.as_deref()
    }

    pub fn port(&self) -> u16 {
        self.inner.port
    }

    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}/mcp", self.inner.port)
    }

    pub fn server_url(&self, server_id: &str) -> String {
        format!("http://127.0.0.1:{}/mcp/server/{}", self.inner.port, server_id)
    }

    pub fn grant(&self, origin: Origin) -> std::io::Result<Grant> {
        self.mint_grant(origin, GrantScope::Run)
    }

    pub fn grant_external_server(
        &self,
        origin: Origin,
        server_id: impl Into<String>,
    ) -> std::io::Result<Grant> {
        self.mint_grant(origin, GrantScope::ExternalServer(server_id.into()))
    }

    fn mint_grant(&self, origin: Origin, scope: GrantScope) -> std::io::Result<Grant> {
        let token = zeron_rpc::ipc_auth::generate_token()?;
        let id = NEXT_GRANT_ID.fetch_add(1, Ordering::Relaxed);
        let run_dispatch_gate = Arc::new(Mutex::new(false));
        let state = Arc::new(GrantState {
            id,
            run_grant_id: id,
            token,
            origin,
            scope,
            exec_target: None,
            children: Mutex::new(Vec::new()),
            tools: std::sync::OnceLock::new(),
            revoked: AtomicBool::new(false),
            revoked_notify: Arc::new(tokio::sync::Notify::new()),
            revocation: crate::pool::GrantRevocation::new(),
            dispatch_gate: Arc::clone(&run_dispatch_gate),
            run_dispatch_gate,
            uds_only: Arc::new(AtomicBool::new(false)),
            in_flight: Mutex::new(HashMap::new()),
            next_call_seq: std::sync::atomic::AtomicU64::new(1),
            listens: Mutex::new(HashMap::new()),
            active_streams: Mutex::new(std::collections::HashSet::new()),
            next_listen: std::sync::atomic::AtomicU64::new(0),
        });
        lock(&self.inner.grants).push(state.clone());
        Ok(Grant {
            inner: Arc::downgrade(&self.inner),
            state,
            token_file: Mutex::new(None),
            run_file: Mutex::new(None),
        })
    }

    pub fn calls_in_flight(&self) -> usize {
        lock(&self.inner.grants)
            .iter()
            .map(|grant| lock(&grant.in_flight).len())
            .sum()
    }

    pub fn live_grants(&self) -> usize {
        lock(&self.inner.grants).len()
    }

    pub fn listens_open(&self) -> usize {
        lock(&self.inner.grants)
            .iter()
            .map(|grant| lock(&grant.listens).len())
            .sum()
    }

    pub fn external_streams_open(&self) -> usize {
        lock(&self.inner.grants)
            .iter()
            .map(|grant| lock(&grant.active_streams).len())
            .sum()
    }
    #[cfg(test)]
    fn serve_test_io<S>(&self, io: S) -> tokio::task::JoinHandle<()>
    where
        S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        let inner = self.inner.clone();
        tokio::spawn(async move {
            serve_io(inner, io, None).await;
        })
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReadFrameState {
    InitialHeader(tokio::time::Instant),
    Header(tokio::time::Instant),
    FixedBody { remaining: usize },
    OpaqueBody,
    Idle,
}

struct ConnPhaseState {
    frame: ReadFrameState,
    header_buf: Vec<u8>,
    sleep_waker: Option<std::task::Waker>,
    saw_opaque_body: bool,
}

struct ConnPhase {
    state: Mutex<ConnPhaseState>,
}

impl ConnPhase {
    fn new() -> Self {
        Self {
            state: Mutex::new(ConnPhaseState {
                frame: ReadFrameState::InitialHeader(tokio::time::Instant::now()),
                header_buf: Vec::new(),
                sleep_waker: None,
                saw_opaque_body: false,
            }),
        }
    }

    fn take_saw_opaque_body(&self) -> bool {
        std::mem::take(&mut lock(&self.state).saw_opaque_body)
    }

    fn on_bytes_read(&self, mut bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        let now = tokio::time::Instant::now();
        let mut wake = None;
        {
            let mut st = lock(&self.state);
            while !bytes.is_empty() {
                match st.frame {
                    ReadFrameState::Idle => {
                        st.frame = ReadFrameState::Header(now);
                        st.header_buf.clear();
                        wake = st.sleep_waker.take();
                    }
                    ReadFrameState::InitialHeader(_) | ReadFrameState::Header(_) => {
                        const MAX_SCAN_HEADER: usize = 64 * 1024;
                        let room = MAX_SCAN_HEADER.saturating_sub(st.header_buf.len());
                        let take = bytes.len().min(room);
                        st.header_buf.extend_from_slice(&bytes[..take]);
                        if let Some(end_idx) = find_header_end(&st.header_buf) {
                            let consumed_from_new =
                                end_idx.saturating_sub(st.header_buf.len() - take);
                            let content_len = parse_content_length_from_head(&st.header_buf[..end_idx]);
                            let chunked = has_chunked_te(&st.header_buf[..end_idx]);
                            st.header_buf.clear();
                            bytes = &bytes[consumed_from_new..];
                            if chunked {
                                st.frame = ReadFrameState::OpaqueBody;
                                st.saw_opaque_body = true;
                            } else if let Some(len) = content_len {
                                if len == 0 {
                                    st.frame = ReadFrameState::Idle;
                                } else {
                                    st.frame = ReadFrameState::FixedBody { remaining: len };
                                }
                            } else {
                                st.frame = ReadFrameState::Idle;
                            }
                        } else {
                            break;
                        }
                    }
                    ReadFrameState::FixedBody { remaining } => {
                        if bytes.len() >= remaining {
                            bytes = &bytes[remaining..];
                            st.frame = ReadFrameState::Idle;
                        } else {
                            st.frame = ReadFrameState::FixedBody {
                                remaining: remaining - bytes.len(),
                            };
                            break;
                        }
                    }
                    ReadFrameState::OpaqueBody => {
                        break;
                    }
                }
            }
        }
        if let Some(waker) = wake {
            waker.wake();
        }
    }

    fn on_request_finished(&self) {
        let mut st = lock(&self.state);
        if matches!(st.frame, ReadFrameState::OpaqueBody) {
            st.frame = ReadFrameState::Idle;
            st.header_buf.clear();
        }
    }

    fn deadline_for(&self, fallback: tokio::time::Instant) -> (tokio::time::Instant, bool) {
        let st = lock(&self.state);
        match st.frame {
            ReadFrameState::Idle => (tokio::time::Instant::now() + KEEP_ALIVE_IDLE_TIMEOUT, false),
            ReadFrameState::InitialHeader(started) | ReadFrameState::Header(started) => {
                (started + HEADER_READ_TIMEOUT, true)
            }
            ReadFrameState::FixedBody { .. } | ReadFrameState::OpaqueBody => (fallback, true),
        }
    }
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4)
        .position(|w| w == b"\r\n\r\n")
        .map(|pos| pos + 4)
}

fn parse_content_length_from_head(head: &[u8]) -> Option<usize> {
    let text = std::str::from_utf8(head).ok()?;
    for line in text.split("\r\n").skip(1) {
        if let Some((name, val)) = line.split_once(':')
            && name.trim().eq_ignore_ascii_case("content-length")
        {
            return val.trim().parse::<usize>().ok();
        }
    }
    None
}

fn has_chunked_te(head: &[u8]) -> bool {
    let Ok(text) = std::str::from_utf8(head) else {
        return false;
    };
    text.split("\r\n").skip(1).any(|line| {
        line.split_once(':').is_some_and(|(name, val)| {
            name.trim().eq_ignore_ascii_case("transfer-encoding")
                && val.to_ascii_lowercase().contains("chunked")
        })
    })
}

struct TrackedStream<S> {
    inner: S,
    phase: Arc<ConnPhase>,
}

impl<S: AsyncRead + Unpin> AsyncRead for TrackedStream<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        let before = buf.filled().len();
        let poll = Pin::new(&mut self.inner).poll_read(cx, buf);
        if matches!(poll, Poll::Ready(Ok(()))) && buf.filled().len() > before {
            self.phase.on_bytes_read(&buf.filled()[before..]);
        }
        poll
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for TrackedStream<S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        Pin::new(&mut self.inner).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }

    fn is_write_vectored(&self) -> bool {
        self.inner.is_write_vectored()
    }

    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &[std::io::IoSlice<'_>],
    ) -> Poll<std::io::Result<usize>> {
        Pin::new(&mut self.inner).poll_write_vectored(cx, bufs)
    }
}

#[derive(Clone)]
struct IdleSafeTimer {
    phase: Arc<ConnPhase>,
}

struct IdleSafeSleep {
    inner: Pin<Box<tokio::time::Sleep>>,
    phase: Arc<ConnPhase>,
    tightened: bool,
}

impl Future for IdleSafeSleep {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        if !self.tightened {
            let started = {
                let mut st = lock(&self.phase.state);
                match st.frame {
                    ReadFrameState::Header(started) | ReadFrameState::InitialHeader(started) => {
                        Some(started)
                    }
                    ReadFrameState::Idle => {
                        st.sleep_waker = Some(cx.waker().clone());
                        None
                    }
                    _ => None,
                }
            };
            if let Some(started) = started {
                self.tightened = true;
                let tightened_deadline = started + HEADER_READ_TIMEOUT;
                if tightened_deadline < self.inner.deadline() {
                    self.inner.as_mut().reset(tightened_deadline);
                }
            }
        }
        self.inner.as_mut().poll(cx)
    }
}

impl hyper::rt::Sleep for IdleSafeSleep {}

impl hyper::rt::Timer for IdleSafeTimer {
    fn sleep(&self, duration: Duration) -> Pin<Box<dyn hyper::rt::Sleep>> {
        let fallback = tokio::time::Instant::now() + duration;
        let (deadline, tightened) = self.phase.deadline_for(fallback);
        Box::pin(IdleSafeSleep {
            inner: Box::pin(tokio::time::sleep_until(deadline)),
            phase: self.phase.clone(),
            tightened,
        })
    }

    fn sleep_until(&self, deadline: Instant) -> Pin<Box<dyn hyper::rt::Sleep>> {
        let fallback = tokio::time::Instant::from_std(deadline);
        let (effective, tightened) = self.phase.deadline_for(fallback);
        Box::pin(IdleSafeSleep {
            inner: Box::pin(tokio::time::sleep_until(effective)),
            phase: self.phase.clone(),
            tightened,
        })
    }

    fn reset(&self, sleep: &mut Pin<Box<dyn hyper::rt::Sleep>>, new_deadline: Instant) {
        if let Some(sleep) = sleep.as_mut().downcast_mut_pin::<IdleSafeSleep>() {
            let sleep = sleep.get_mut();
            let fallback = tokio::time::Instant::from_std(new_deadline);
            let (effective, tightened) = self.phase.deadline_for(fallback);
            sleep.tightened = tightened;
            sleep.inner.as_mut().reset(effective);
        }
    }

    fn now(&self) -> Instant {
        tokio::time::Instant::now().into_std()
    }
}

async fn serve_socket(inner: Arc<Inner>, stream: tokio::net::TcpStream, peer: SocketAddr) {
    if !peer.ip().is_loopback() {
        return;
    }
    let _ = stream.set_nodelay(true);
    serve_io(inner, stream, None).await;
}

async fn serve_io<S>(inner: Arc<Inner>, stream: S, peer_pid: Option<u32>)
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let phase = Arc::new(ConnPhase::new());
    let service_phase = phase.clone();
    let service = hyper::service::service_fn(move |request| {
        let inner = inner.clone();
        let phase = service_phase.clone();
        async move {
            let mut response = handle(inner, request, peer_pid).await;
            if response.status().is_client_error() || phase.take_saw_opaque_body() {
                response
                    .headers_mut()
                    .insert(hyper::header::CONNECTION, HeaderValue::from_static("close"));
            }
            phase.on_request_finished();
            Ok::<_, Infallible>(response)
        }
    });
    let io = hyper_util::rt::TokioIo::new(TrackedStream {
        inner: stream,
        phase: phase.clone(),
    });
    if let Err(err) = hyper::server::conn::http1::Builder::new()
        .timer(IdleSafeTimer { phase })
        .header_read_timeout(HEADER_READ_TIMEOUT)
        .keep_alive(true)
        .serve_connection(io, service)
        .await
    {
        tracing::debug!(error = %err, "mcp http: connection ended");
    }
}

fn full(bytes: impl Into<Bytes>) -> Body {
    Full::new(bytes.into())
        .map_err(|never: Infallible| match never {})
        .boxed_unsync()
}

fn empty(status: StatusCode) -> Response<Body> {
    let mut response = Response::new(full(Bytes::new()));
    *response.status_mut() = status;
    response
}

fn json_response(status: StatusCode, value: &Value) -> Response<Body> {
    let mut response = Response::new(full(value.to_string()));
    *response.status_mut() = status;
    response
        .headers_mut()
        .insert("content-type", HeaderValue::from_static("application/json"));
    response
}

fn refusal(status: StatusCode, message: &str) -> Response<Body> {
    json_response(status, &error_response(Value::Null, INVALID_REQUEST, message))
}

fn header<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name).and_then(|value| value.to_str().ok())
}

fn host_allowed(headers: &HeaderMap, port: u16) -> bool {
    let Some(host) = header(headers, "host") else {
        return false;
    };
    let host = host.trim().to_ascii_lowercase();
    ["127.0.0.1", "localhost", "[::1]"]
        .iter()
        .any(|name| host == format!("{name}:{port}"))
}

fn same_token(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

fn find_grant(inner: &Inner, headers: &HeaderMap) -> Option<Arc<GrantState>> {
    let presented = header(headers, "authorization")?.strip_prefix("Bearer ")?.trim();
    if presented.is_empty() {
        return None;
    }
    let grants = lock(&inner.grants);
    let mut found = None;
    for grant in grants.iter() {
        if same_token(&grant.token, presented) && found.is_none() {
            found = Some(grant.clone());
        }
    }
    found
}

fn decode_header_value(value: &str) -> Option<String> {
    use base64::Engine as _;
    match value
        .strip_prefix("=?base64?")
        .and_then(|rest| rest.strip_suffix("?="))
    {
        Some(encoded) => base64::engine::general_purpose::STANDARD
            .decode(encoded)
            .ok()
            .and_then(|bytes| String::from_utf8(bytes).ok()),
        None => Some(value.to_owned()),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Era<'a> {
    Modern(&'a str),
    Legacy,
}

fn era(message: &Value) -> Era<'_> {
    match message
        .get("params")
        .and_then(|params| params.get("_meta"))
        .and_then(|meta| meta.get(META_VERSION))
        .and_then(Value::as_str)
    {
        Some(version) => Era::Modern(version),
        None => Era::Legacy,
    }
}

fn mismatch(id: Value, message: String) -> Response<Body> {
    json_response(
        StatusCode::BAD_REQUEST,
        &error_response(id, HEADER_MISMATCH, &message),
    )
}

fn check_modern_headers(
    headers: &HeaderMap,
    id: &Value,
    version: &str,
    method: &str,
    params: &Value,
) -> Result<(), Response<Body>> {
    match header(headers, "mcp-protocol-version") {
        Some(sent) if sent == version => {}
        Some(sent) => {
            return Err(mismatch(
                id.clone(),
                format!("Header mismatch: MCP-Protocol-Version '{sent}' does not match body '{version}'"),
            ));
        }
        None => {
            return Err(mismatch(id.clone(), "Missing MCP-Protocol-Version header".into()));
        }
    }
    match header(headers, "mcp-method") {
        Some(sent) if sent == method => {}
        Some(sent) => {
            return Err(mismatch(
                id.clone(),
                format!("Header mismatch: Mcp-Method '{sent}' does not match body '{method}'"),
            ));
        }
        None => return Err(mismatch(id.clone(), "Missing Mcp-Method header".into())),
    }
    let named = match method {
        "tools/call" | "prompts/get" => params.get("name").and_then(Value::as_str),
        "resources/read" => params.get("uri").and_then(Value::as_str),
        _ => return Ok(()),
    };
    let Some(named) = named else {
        return Ok(());
    };
    match header(headers, "mcp-name").map(decode_header_value) {
        Some(Some(sent)) if sent == named => Ok(()),
        Some(Some(sent)) => Err(mismatch(
            id.clone(),
            format!("Header mismatch: Mcp-Name header value '{sent}' does not match body value '{named}'"),
        )),
        Some(None) => Err(mismatch(id.clone(), "Malformed Mcp-Name header".into())),
        None => Err(mismatch(id.clone(), "Missing Mcp-Name header".into())),
    }
}

fn server_info() -> Value {
    json!({ "name": "zeron", "version": env!("CARGO_PKG_VERSION") })
}

fn modernize(mut response: Value, method: &str) -> Value {
    if let Some(result) = response.get_mut("result").and_then(Value::as_object_mut) {
        result.insert("resultType".into(), json!("complete"));
        let meta = result
            .entry("_meta")
            .or_insert_with(|| json!({}));
        if let Some(meta) = meta.as_object_mut() {
            meta.insert(META_SERVER_INFO.into(), server_info());
        }
        if method == "tools/list" {
            result.insert("ttlMs".into(), json!(TOOLS_TTL_MS));
            result.insert("cacheScope".into(), json!("private"));
        }
    }
    response
}

fn tools_for(inner: &Inner, grant: &GrantState) -> Arc<Tools> {
    grant
        .tools
        .get_or_init(|| {
            let tools = (inner.factory)(&grant.origin);
            tools.attach_revocation(grant.revocation.clone());
            tools.attach_grant_id(grant.run_grant_id);
            tools.attach_dispatch_gates(
                Arc::clone(&grant.run_dispatch_gate),
                Arc::clone(&grant.dispatch_gate),
            );
            if let Some((doc_id, execution_key)) = &grant.exec_target {
                tools.attach_exec_target(doc_id.clone(), execution_key.clone());
            }
            tools
        })
        .clone()
}

fn external_server_id(path: &str) -> Option<&str> {
    let id = path.strip_prefix("/mcp/server/")?;
    if id.is_empty()
        || id == "."
        || id == ".."
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    {
        return None;
    }
    Some(id)
}

fn is_hop_by_hop_response_header(name: &hyper::header::HeaderName) -> bool {
    matches!(
        name.as_str(),
        "connection"
            | "keep-alive"
            | "proxy-authenticate"
            | "proxy-authorization"
            | "te"
            | "trailer"
            | "transfer-encoding"
            | "upgrade"
            | "content-length"
    )
}

fn revoked_response(message: &str) -> Response<Body> {
    let mut response = refusal(StatusCode::UNAUTHORIZED, message);
    response
        .headers_mut()
        .insert("www-authenticate", HeaderValue::from_static("Bearer"));
    response
}

async fn collect_body_bounded_for_grant(
    grant: &GrantState,
    body: hyper::body::Incoming,
) -> Result<Bytes, Response<Body>> {
    let mut revoked = Box::pin(grant.revoked_notify.notified());
    revoked.as_mut().enable();
    if grant.revoked.load(Ordering::Acquire) {
        return Err(revoked_response("token revoked"));
    }
    tokio::select! {
        biased;
        _ = &mut revoked => Err(revoked_response("token revoked")),
        res = tokio::time::timeout(
            BODY_READ_TIMEOUT,
            http_body_util::Limited::new(body, MAX_BODY).collect(),
        ) => match res {
            Ok(Ok(collected)) => {
                if grant.revoked.load(Ordering::Acquire) {
                    Err(revoked_response("token revoked"))
                } else {
                    Ok(collected.to_bytes())
                }
            }
            Ok(Err(_)) => Err(refusal(StatusCode::PAYLOAD_TOO_LARGE, "request too large")),
            Err(_) => Err(refusal(StatusCode::REQUEST_TIMEOUT, "request body timed out")),
        }
    }
}

async fn run_under_grant<T, F>(
    grant: &Arc<GrantState>,
    fut: F,
) -> Result<T, Response<Body>>
where
    T: Send + 'static,
    F: Future<Output = T> + Send + 'static,
{
    let seq = grant.next_call_seq.fetch_add(1, Ordering::Relaxed);
    let key = format!("grant-op:{seq}");
    let (tx, rx) = tokio::sync::oneshot::channel();
    let abort = {
        let mut in_flight = lock(&grant.in_flight);
        if grant.revoked.load(Ordering::Acquire) {
            let mut resp = refusal(StatusCode::UNAUTHORIZED, "token revoked");
            resp.headers_mut()
                .insert("www-authenticate", HeaderValue::from_static("Bearer"));
            return Err(resp);
        }
        let grant_weak = Arc::downgrade(grant);
        let done_key = key.clone();
        let handle = tokio::spawn(async move {
            let result = fut.await;
            let _ = tx.send(result);
            if let Some(g) = grant_weak.upgrade() {
                let mut map = lock(&g.in_flight);
                if map.get(&done_key).is_some_and(|entry| entry.seq == seq) {
                    map.remove(&done_key);
                }
            }
        });
        let abort = handle.abort_handle();
        in_flight.insert(
            key.clone(),
            InFlightCall {
                seq,
                abort: abort.clone(),
            },
        );
        abort
    };
    let _guard = CallGuard {
        call: abort,
        grant: Arc::downgrade(grant),
        key,
        seq,
    };
    match rx.await {
        Ok(val) => Ok(val),
        Err(_) => {
            let mut resp = refusal(StatusCode::UNAUTHORIZED, "request cancelled: grant revoked");
            resp.headers_mut()
                .insert("www-authenticate", HeaderValue::from_static("Bearer"));
            Err(resp)
        }
    }
}

struct RevocableBody {
    grant: Arc<GrantState>,
    stream_id: u64,
    upstream: Arc<Mutex<Option<Body>>>,
    _revocation_hook: Option<crate::pool::RevocationHookGuard>,
    revoked: Pin<Box<tokio::sync::futures::OwnedNotified>>,
}

impl Drop for RevocableBody {
    fn drop(&mut self) {
        let body = lock(&self.upstream).take();
        drop(body);
        lock(&self.grant.active_streams).remove(&self.stream_id);
    }
}

impl hyper::body::Body for RevocableBody {
    type Data = Bytes;
    type Error = std::io::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Self::Data>, Self::Error>>> {
        if self.grant.revoked.load(Ordering::Acquire) || self.revoked.as_mut().poll(cx).is_ready() {
            let body = lock(&self.upstream).take();
            drop(body);
            return Poll::Ready(Some(Err(std::io::Error::new(
                std::io::ErrorKind::ConnectionAborted,
                "grant revoked",
            ))));
        }
        let mut guard = lock(&self.upstream);
        let Some(inner) = guard.as_mut() else {
            return Poll::Ready(Some(Err(std::io::Error::new(
                std::io::ErrorKind::ConnectionAborted,
                "grant revoked",
            ))));
        };
        let poll = Pin::new(inner).poll_frame(cx);
        if matches!(poll, Poll::Ready(None) | Poll::Ready(Some(Err(_)))) {
            *guard = None;
        }
        poll
    }

    fn is_end_stream(&self) -> bool {
        self.grant.revoked.load(Ordering::Acquire)
            || lock(&self.upstream)
                .as_ref()
                .is_none_or(|b| b.is_end_stream())
    }

    fn size_hint(&self) -> hyper::body::SizeHint {
        if self.grant.revoked.load(Ordering::Acquire) {
            hyper::body::SizeHint::with_exact(0)
        } else {
            lock(&self.upstream)
                .as_ref()
                .map_or_else(|| hyper::body::SizeHint::with_exact(0), |b| b.size_hint())
        }
    }
}

/// The JSON-RPC answer to a `tools/call` in `body` the engine holds or
/// refuses (`None`: the body goes on as it is). A bot's chat's body that
/// can't be read, or that is a batch, is refused whole.
async fn gated_call(inner: &Inner, grant: &GrantState, server: &str, body: &Bytes) -> Option<Value> {
    let governed = inner.governs(grant);
    let refused = |id: Value, why: &str| {
        Some(json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32600, "message": why } }))
    };
    let call: Value = match serde_json::from_slice(body) {
        Ok(call) => call,
        Err(_) if governed && !body.is_empty() => return refused(Value::Null, "A bot's request must be one readable JSON-RPC message"),
        Err(_) => return None,
    };
    if call.is_array() && governed {
        return refused(Value::Null, "A bot's calls go one at a time: batched requests are refused");
    }
    if call.get("method").and_then(Value::as_str) != Some("tools/call") {
        return None;
    }
    let Some(tool) = call.pointer("/params/name").and_then(Value::as_str) else {
        return governed.then(|| refused(call.get("id").cloned().unwrap_or(Value::Null), "A tool call names its tool")).flatten();
    };
    let arguments = call.pointer("/params/arguments").cloned().unwrap_or_else(|| json!({}));
    let (text, is_error) = match inner.gate(grant, &format!("id:{server}"), tool, &arguments).await {
        Gate::Go => return None,
        Gate::Refuse(why) => (why, true),
        Gate::Held(said) => (said, false),
    };
    Some(json!({
        "jsonrpc": "2.0",
        "id": call.get("id").cloned().unwrap_or(Value::Null),
        "result": { "content": [{ "type": "text", "text": text }], "isError": is_error },
    }))
}

async fn handle_external(
    inner: &Inner,
    grant: Arc<GrantState>,
    server_id: String,
    mut headers: HeaderMap,
    request: Request<hyper::body::Incoming>,
) -> Response<Body> {
    let method = request.method().clone();
    if !matches!(method, Method::POST | Method::GET | Method::DELETE) {
        let mut response = empty(StatusCode::METHOD_NOT_ALLOWED);
        response
            .headers_mut()
            .insert("allow", HeaderValue::from_static("GET, POST, DELETE"));
        return response;
    }
    let Some(proxy) = inner.external.clone() else {
        return empty(StatusCode::NOT_FOUND);
    };
    let body = if method == Method::POST {
        match collect_body_bounded_for_grant(&grant, request.into_body()).await {
            Ok(bytes) => bytes,
            Err(resp) => return resp,
        }
    } else {
        Bytes::new()
    };
    headers.remove(hyper::header::AUTHORIZATION);
    // A tool call is read for the engine's say: held or refused, it is
    // answered here and never forwarded.
    if let Some(answer) = gated_call(inner, &grant, &server_id, &body).await {
        return json_response(StatusCode::OK, &answer);
    }
    let server_id_for_log = server_id.clone();
    let forwarded = match run_under_grant(&grant, async move {
        proxy
            .forward(ExternalProxyRequest {
                server_id,
                method,
                headers,
                body,
            })
            .await
    })
    .await
    {
        Ok(res) => res,
        Err(resp) => return resp,
    };
    match forwarded {
        Ok(ext) => {
            let mut revoked = Box::pin(grant.revoked_notify.clone().notified_owned());
            revoked.as_mut().enable();
            let stream_id = {
                let _in_flight = lock(&grant.in_flight);
                if grant.revoked.load(Ordering::Acquire) {
                    drop(ext.body);
                    let mut resp = refusal(StatusCode::UNAUTHORIZED, "token revoked");
                    resp.headers_mut()
                        .insert("www-authenticate", HeaderValue::from_static("Bearer"));
                    return resp;
                }
                let id = grant.next_listen.fetch_add(1, Ordering::Relaxed);
                lock(&grant.active_streams).insert(id);
                id
            };
            let upstream = Arc::new(Mutex::new(Some(ext.body)));
            let upstream_on_revoke = upstream.clone();
            let Some(revocation_hook) = grant.revocation.register(move || {
                let body = lock(&upstream_on_revoke).take();
                drop(body);
            }) else {
                let body = lock(&upstream).take();
                drop(body);
                let mut resp = refusal(StatusCode::UNAUTHORIZED, "token revoked");
                resp.headers_mut()
                    .insert("www-authenticate", HeaderValue::from_static("Bearer"));
                return resp;
            };
            let guarded = RevocableBody {
                grant,
                stream_id,
                upstream,
                _revocation_hook: Some(revocation_hook),
                revoked,
            }
            .boxed_unsync();
            let mut response = Response::new(guarded);
            *response.status_mut() = ext.status;
            let mut last_name: Option<hyper::header::HeaderName> = None;
            for (name, value) in ext.headers {
                let name = match name {
                    Some(n) => {
                        last_name = Some(n.clone());
                        n
                    }
                    None => match last_name.clone() {
                        Some(n) => n,
                        None => continue,
                    },
                };
                if is_hop_by_hop_response_header(&name) {
                    continue;
                }
                response.headers_mut().append(name, value);
            }
            response
        }
        Err(err) => {
            tracing::warn!(server = %server_id_for_log, error = %err, "mcp gateway: forward failed");
            json_response(
                StatusCode::BAD_GATEWAY,
                &error_response(Value::Null, -32603, &err),
            )
        }
    }
}

async fn handle_pool(
    inner: &Inner,
    grant: Arc<GrantState>,
    path: &str,
    peer_pid: Option<u32>,
    request: Request<hyper::body::Incoming>,
) -> Response<Body> {
    let Some(pool) = inner.pool.clone() else {
        return json_response(
            StatusCode::NOT_FOUND,
            &json!({ "error": "external MCP pool is not enabled on this engine" }),
        );
    };
    let scope = crate::pool::SessionScope::from_origin_with_revocation(
        &grant.origin,
        grant.revocation.clone(),
    );
    let method = request.method().clone();
    match (method, path) {
        (Method::GET, "/mcp/pool/servers") => {
            if !tools_for(inner, &grant)
                .notify_authenticated_dispatch("mcp", "servers", None, true, peer_pid)
            {
                return revoked_response("token revoked");
            }
            match run_under_grant(&grant, async move { pool.list_servers().await }).await {
                Ok(servers) => json_response(StatusCode::OK, &json!({ "servers": servers })),
                Err(resp) => resp,
            }
        }
        (Method::POST, "/mcp/pool/tools") => {
            let body = match read_json_body_for_grant(&grant, request).await {
                Ok(v) => v,
                Err(resp) => return resp,
            };
            if !tools_for(inner, &grant)
                .notify_authenticated_dispatch("mcp", "tools", None, true, peer_pid)
            {
                return revoked_response("token revoked");
            }
            let server = body
                .get("server")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            let search = body
                .get("search")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            let refresh = body
                .get("refresh")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            match run_under_grant(&grant, async move {
                pool.list_tools(&scope, server, search, refresh).await
            })
            .await
            {
                Ok(Ok(tools)) => json_response(StatusCode::OK, &json!({ "tools": tools })),
                Ok(Err(err)) => json_response(StatusCode::BAD_GATEWAY, &json!({ "error": err })),
                Err(resp) => resp,
            }
        }
        (Method::POST, "/mcp/pool/schema") => {
            let body = match read_json_body_for_grant(&grant, request).await {
                Ok(v) => v,
                Err(resp) => return resp,
            };
            let Some(server) = body.get("server").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned) else {
                return json_response(StatusCode::BAD_REQUEST, &json!({ "error": "missing `server`" }));
            };
            let Some(tool) = body.get("tool").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned) else {
                return json_response(StatusCode::BAD_REQUEST, &json!({ "error": "missing `tool`" }));
            };
            if !tools_for(inner, &grant)
                .notify_authenticated_dispatch("mcp", "schema", None, true, peer_pid)
            {
                return revoked_response("token revoked");
            }
            match run_under_grant(&grant, async move { pool.tool_schema(&scope, server, tool).await }).await {
                Ok(Ok(schema)) => json_response(
                    StatusCode::OK,
                    &serde_json::to_value(schema).unwrap_or_else(|_| json!({})),
                ),
                Ok(Err(err)) => json_response(StatusCode::BAD_GATEWAY, &json!({ "error": err })),
                Err(resp) => resp,
            }
        }
        (Method::POST, "/mcp/pool/call") => {
            if !grant.origin.allows_external_pool_calls() {
                return json_response(
                    StatusCode::FORBIDDEN,
                    &json!({
                        "error": "external MCP tools cannot be invoked through Zeron's pooled endpoint in restricted access mode; use the directly attached approval-gated MCP server tool"
                    }),
                );
            }
            let body = match read_json_body_for_grant(&grant, request).await {
                Ok(v) => v,
                Err(resp) => return resp,
            };
            let Some(server) = body.get("server").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned) else {
                return json_response(StatusCode::BAD_REQUEST, &json!({ "error": "missing `server`" }));
            };
            let Some(tool) = body.get("tool").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned) else {
                return json_response(StatusCode::BAD_REQUEST, &json!({ "error": "missing `tool`" }));
            };
            let arguments = body.get("arguments").cloned().unwrap_or_else(|| json!({}));
            if !tools_for(inner, &grant)
                .notify_authenticated_dispatch(&server, &tool, None, true, peer_pid)
            {
                return revoked_response("token revoked");
            }

            match run_under_grant(&grant, async move {
                pool.call_tool(&scope, server, tool, arguments).await
            })
            .await
            {
                Ok(Ok(result)) => json_response(
                    StatusCode::OK,
                    &serde_json::to_value(result).unwrap_or_else(|_| json!({})),
                ),
                Ok(Err(err)) => json_response(StatusCode::BAD_GATEWAY, &json!({ "error": err })),
                Err(resp) => resp,
            }
        }
        (_, "/mcp/pool/servers") => {
            let mut resp = empty(StatusCode::METHOD_NOT_ALLOWED);
            resp.headers_mut().insert("allow", HeaderValue::from_static("GET"));
            resp
        }
        (_, "/mcp/pool/tools" | "/mcp/pool/schema" | "/mcp/pool/call") => {
            let mut resp = empty(StatusCode::METHOD_NOT_ALLOWED);
            resp.headers_mut().insert("allow", HeaderValue::from_static("POST"));
            resp
        }
        _ => empty(StatusCode::NOT_FOUND),
    }
}

async fn read_json_body_for_grant(
    grant: &GrantState,
    request: Request<hyper::body::Incoming>,
) -> Result<Value, Response<Body>> {
    let bytes = collect_body_bounded_for_grant(grant, request.into_body()).await?;
    if bytes.is_empty() {
        return Ok(json!({}));
    }
    serde_json::from_slice::<Value>(&bytes).map_err(|err| {
        json_response(
            StatusCode::BAD_REQUEST,
            &json!({ "error": format!("invalid JSON body: {err}") }),
        )
    })
}

async fn authorize_grant(
    inner: &Inner,
    headers: &HeaderMap,
    peer_pid: Option<u32>,
) -> Result<Arc<GrantState>, Response<Body>> {
    let Some(grant) = find_grant(inner, headers) else {
        let mut response = refusal(StatusCode::UNAUTHORIZED, "missing or wrong token");
        response
            .headers_mut()
            .insert("www-authenticate", HeaderValue::from_static("Bearer"));
        return Err(response);
    };
    if grant.revoked.load(Ordering::Acquire) {
        let mut response = refusal(StatusCode::UNAUTHORIZED, "token revoked");
        response
            .headers_mut()
            .insert("www-authenticate", HeaderValue::from_static("Bearer"));
        return Err(response);
    }
    let authorizer = lock(&inner.peer_authorizer).clone();
    if grant.uds_only.load(Ordering::Acquire) {
        let Some(pid) = peer_pid else {
            return Err(refusal(
                StatusCode::FORBIDDEN,
                "CLI grant requires local socket peer authentication",
            ));
        };
        let Some(auth) = authorizer else {
            return Err(refusal(
                StatusCode::FORBIDDEN,
                "CLI grant requires a configured peer process authorizer",
            ));
        };
        let origin = grant.origin.clone();
        let allowed = tokio::task::spawn_blocking(move || auth(pid, &origin))
            .await
            .unwrap_or(false);
        if !allowed {
            return Err(refusal(
                StatusCode::FORBIDDEN,
                "bearer token belongs to a different agent process",
            ));
        }
    } else if let (Some(pid), Some(auth)) = (peer_pid, authorizer) {
        let origin = grant.origin.clone();
        let allowed = tokio::task::spawn_blocking(move || auth(pid, &origin))
            .await
            .unwrap_or(false);
        if !allowed {
            return Err(refusal(
                StatusCode::FORBIDDEN,
                "bearer token belongs to a different agent process",
            ));
        }
    }
    Ok(grant)
}

async fn handle(
    inner: Arc<Inner>,
    request: Request<hyper::body::Incoming>,
    peer_pid: Option<u32>,
) -> Response<Body> {
    let headers = request.headers().clone();
    if headers.contains_key("origin") {
        return refusal(StatusCode::FORBIDDEN, "origin not allowed");
    }
    if !host_allowed(&headers, inner.port) {
        return refusal(StatusCode::FORBIDDEN, "host not allowed");
    }
    if request.uri().path().starts_with("/mcp/pool/") {
        let grant = match authorize_grant(&inner, &headers, peer_pid).await {
            Ok(g) => g,
            Err(resp) => return resp,
        };
        if grant.scope != GrantScope::Run {
            return refusal(
                StatusCode::FORBIDDEN,
                "external server gateway capability cannot access Zeron pool endpoints",
            );
        }
        let path = request.uri().path().to_owned();
        return handle_pool(&inner, grant, &path, peer_pid, request).await;
    }
    if let Some(server_id) = external_server_id(request.uri().path()).map(str::to_owned) {
        let grant = match authorize_grant(&inner, &headers, peer_pid).await {
            Ok(g) => g,
            Err(resp) => {
                tracing::warn!(server = %server_id, "mcp gateway: refused unauthorized request");
                return resp;
            }
        };
        match &grant.scope {
            GrantScope::ExternalServer(allowed_id) if allowed_id == &server_id => {}
            _ => {
                tracing::warn!(
                    server = %server_id,
                    "mcp gateway: refused grant not scoped to this external server"
                );
                return refusal(
                    StatusCode::FORBIDDEN,
                    "request requires a capability scoped to this external MCP server",
                );
            }
        }
        return handle_external(&inner, grant, server_id, headers, request).await;
    }
    if request.uri().path() != "/mcp" {
        return empty(StatusCode::NOT_FOUND);
    }
    if request.method() != Method::POST {
        let mut response = empty(StatusCode::METHOD_NOT_ALLOWED);
        response
            .headers_mut()
            .insert("allow", HeaderValue::from_static("POST"));
        return response;
    }
    let grant = match authorize_grant(&inner, &headers, peer_pid).await {
        Ok(g) => g,
        Err(resp) => return resp,
    };
    if grant.scope != GrantScope::Run {
        return refusal(
            StatusCode::FORBIDDEN,
            "external server gateway capability cannot access Zeron MCP endpoint",
        );
    }
    let body = match collect_body_bounded_for_grant(&grant, request.into_body()).await {
        Ok(bytes) => bytes,
        Err(resp) => return resp,
    };
    let message: Value = match serde_json::from_slice(&body) {
        Ok(message) => message,
        Err(err) => {
            return json_response(
                StatusCode::BAD_REQUEST,
                &error_response(Value::Null, PARSE_ERROR, &format!("parse error: {err}")),
            );
        }
    };
    if !message.is_object() {
        return refusal(StatusCode::BAD_REQUEST, "expected one JSON-RPC object");
    }
    let id = message.get("id").cloned();
    if let Some(ref req_id) = id
        && !crate::jsonrpc::validate_jsonrpc_id(req_id)
    {
        return json_response(
            StatusCode::BAD_REQUEST,
            &error_response(
                Value::Null,
                INVALID_REQUEST,
                "invalid or oversized JSON-RPC id",
            ),
        );
    }
    let Some(method) = message.get("method").and_then(Value::as_str).map(str::to_owned) else {
        return refusal(StatusCode::BAD_REQUEST, "expected a request or notification");
    };
    let params = message.get("params").cloned().unwrap_or(Value::Null);
    let era = era(&message);
    match (era, method.as_str()) {
        (Era::Legacy, "initialize") => tracing::info!(
            chat = ?grant.origin.chat_id,
            version = %params["protocolVersion"],
            client = %params["clientInfo"],
            header = header(&headers, "mcp-protocol-version").unwrap_or("-"),
            "agent MCP: legacy initialize"
        ),
        (Era::Modern(version), "server/discover") => tracing::info!(
            chat = ?grant.origin.chat_id,
            version,
            client = %params["_meta"]["io.modelcontextprotocol/clientInfo"],
            "agent MCP: modern discover"
        ),
        _ => tracing::debug!(chat = ?grant.origin.chat_id, method, ?era, "agent MCP request"),
    }

    let Some(id) = id else {
        if method == "notifications/cancelled"
            && let Some(key) = params.get("requestId").map(Value::to_string)
            && let Some(call) = lock(&grant.in_flight).remove(&key)
        {
            call.abort.abort();
        }
        return empty(StatusCode::ACCEPTED);
    };

    let from_cli = header(&headers, CLI_HEADER) == Some("1")
        || grant.uds_only.load(Ordering::Acquire)
        || peer_pid.is_some();

    match era {
        Era::Modern(version) => {
            if !MODERN_VERSIONS.contains(&version) {
                let supported: Vec<&str> =
                    MODERN_VERSIONS.iter().chain(LEGACY_VERSIONS.iter()).copied().collect();
                return json_response(
                    StatusCode::BAD_REQUEST,
                    &json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "error": {
                            "code": UNSUPPORTED_VERSION,
                            "message": "Unsupported protocol version",
                            "data": { "supported": supported, "requested": version },
                        },
                    }),
                );
            }
            if let Err(refused) = check_modern_headers(&headers, &id, version, &method, &params) {
                return refused;
            }
            match method.as_str() {
                "server/discover" => {
                    let tools = tools_for(&inner, &grant);
                    json_response(
                        StatusCode::OK,
                        &json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "result": {
                                "resultType": "complete",
                                "supportedVersions": MODERN_VERSIONS,
                                "capabilities": { "tools": { "listChanged": true } },
                                "_meta": { META_SERVER_INFO: server_info() },
                                "instructions": crate::jsonrpc::instructions_for_mode(
                                    tools.waits_on_background(),
                                    tools.side_chats_only(),
                                    tools.delegation(),
                                    &tools.external_server_names(),
                                    tools.is_compact_bridge(),
                                    tools.allows_external_pool_calls(),
                                ),
                                "ttlMs": TOOLS_TTL_MS,
                                "cacheScope": "private",
                            },
                        }),
                    )
                }
                "subscriptions/listen" => listen(&inner, &grant, id, &params),
                "initialize" | "ping" | "logging/setLevel" => json_response(
                    StatusCode::NOT_FOUND,
                    &error_response(id, METHOD_NOT_FOUND, &format!("unknown method: {method}")),
                ),
                "tools/call" => call(&inner, &grant, &headers, id, method, params, true, from_cli, peer_pid),
                _ => {
                    let tools = tools_for(&inner, &grant);
                    let response = handle_request_with_context(
                        &tools, id, &method, params, from_cli, peer_pid,
                    )
                    .await;
                    if response["error"]["message"] == "grant revoked" {
                        return revoked_response("token revoked");
                    }
                    let status = if response["error"]["code"] == METHOD_NOT_FOUND {
                        StatusCode::NOT_FOUND
                    } else {
                        StatusCode::OK
                    };
                    json_response(status, &modernize(response, &method))
                }
            }
        }
        Era::Legacy => {
            if method != "initialize"
                && let Some(sent) = header(&headers, "mcp-protocol-version")
                && !LEGACY_VERSIONS.contains(&sent)
            {
                return refusal(
                    StatusCode::BAD_REQUEST,
                    &format!("unsupported MCP-Protocol-Version: {sent}"),
                );
            }
            match method.as_str() {
                "tools/call" => {
                    call(&inner, &grant, &headers, id, method, params, false, from_cli, peer_pid)
                }
                _ => {
                    let tools = tools_for(&inner, &grant);
                    let response = handle_request_with_context(
                        &tools, id, &method, params, from_cli, peer_pid,
                    )
                    .await;
                    if response["error"]["message"] == "grant revoked" {
                        return revoked_response("token revoked");
                    }
                    json_response(StatusCode::OK, &response)
                }
            }
        }
    }
}

struct ListenGuard {
    stream: tokio::task::AbortHandle,
    grant: Weak<GrantState>,
    key: u64,
}

impl Drop for ListenGuard {
    fn drop(&mut self) {
        self.stream.abort();
        if let Some(grant) = self.grant.upgrade() {
            lock(&grant.listens).remove(&self.key);
        }
    }
}

struct CallGuard {
    call: tokio::task::AbortHandle,
    grant: Weak<GrantState>,
    key: String,
    seq: u64,
}

impl Drop for CallGuard {
    fn drop(&mut self) {
        self.call.abort();
        if let Some(grant) = self.grant.upgrade() {
            let mut map = lock(&grant.in_flight);
            if map.get(&self.key).is_some_and(|entry| entry.seq == self.seq) {
                map.remove(&self.key);
            }
        }
    }
}

fn sse_headers(response: &mut Response<Body>) {
    let headers = response.headers_mut();
    headers.insert("content-type", HeaderValue::from_static("text/event-stream"));
    headers.insert("cache-control", HeaderValue::from_static("no-cache"));
    headers.insert("x-accel-buffering", HeaderValue::from_static("no"));
}

fn sse_event(message: &Value) -> Bytes {
    Bytes::from(format!("event: message\ndata: {message}\n\n"))
}

fn sse_body<G: Send + 'static>(rx: mpsc::Receiver<Bytes>, guard: G) -> Body {
    let stream = futures::stream::unfold((rx, guard), |(mut rx, guard)| async move {
        rx.recv()
            .await
            .map(|chunk| (Ok::<_, std::io::Error>(Frame::data(chunk)), (rx, guard)))
    });
    BodyExt::boxed_unsync(StreamBody::new(stream))
}

fn call(
    inner: &Arc<Inner>,
    grant: &Arc<GrantState>,
    headers: &HeaderMap,
    id: Value,
    method: String,
    params: Value,
    modern: bool,
    from_cli: bool,
    peer_pid: Option<u32>,
) -> Response<Body> {
    let tools = tools_for(inner, grant);
    let progress_token = params
        .get("_meta")
        .and_then(|meta| meta.get("progressToken"))
        .cloned();
    let streams = header(headers, "accept").is_some_and(|accept| accept.contains("text/event-stream"));
    let key = id.to_string();
    let (out_tx, out_rx) = mpsc::channel::<Bytes>(16);
    let registry = Arc::downgrade(grant);
    let done_key = key.clone();
    let mut in_flight = lock(&grant.in_flight);
    if grant.revoked.load(Ordering::Acquire) {
        let mut response = refusal(StatusCode::UNAUTHORIZED, "token revoked");
        response
            .headers_mut()
            .insert("www-authenticate", HeaderValue::from_static("Bearer"));
        return response;
    }
    if in_flight.contains_key(&key) {
        return json_response(
            StatusCode::BAD_REQUEST,
            &error_response(id, INVALID_REQUEST, "duplicate active request id"),
        );
    }
    let seq = grant.next_call_seq.fetch_add(1, Ordering::Relaxed);
    let task = tokio::spawn(async move {
        let work = handle_request_with_context(&tools, id, &method, params, from_cli, peer_pid);
        tokio::pin!(work);
        let mut progress = tokio::time::interval_at(
            tokio::time::Instant::now() + PROGRESS_EVERY,
            PROGRESS_EVERY,
        );
        let mut keep_alive = tokio::time::interval_at(
            tokio::time::Instant::now() + KEEP_ALIVE_EVERY,
            KEEP_ALIVE_EVERY,
        );
        let mut beat = 0u64;
        let response = loop {
            tokio::select! {
                response = &mut work => break response,
                _ = progress.tick(), if streams && progress_token.is_some() => {
                    beat += 1;
                    let note = json!({
                        "jsonrpc": "2.0",
                        "method": "notifications/progress",
                        "params": { "progressToken": progress_token, "progress": beat, "message": "still working" },
                    });
                    let _ = out_tx.send(sse_event(&note)).await;
                }
                _ = keep_alive.tick(), if streams => {
                    let _ = out_tx.send(Bytes::from_static(b": keep-alive\n\n")).await;
                }
            }
        };
        let response = cap_reply(response);
        let response = if modern { modernize(response, "tools/call") } else { response };
        let bytes = if streams {
            sse_event(&response)
        } else {
            Bytes::from(response.to_string())
        };
        let _ = out_tx.send(bytes).await;
        if let Some(grant) = registry.upgrade() {
            let mut map = lock(&grant.in_flight);
            if map.get(&done_key).is_some_and(|entry| entry.seq == seq) {
                map.remove(&done_key);
            }
        }
    });
    in_flight.insert(
        key.clone(),
        InFlightCall {
            seq,
            abort: task.abort_handle(),
        },
    );
    drop(in_flight);
    let guard = CallGuard {
        call: task.abort_handle(),
        grant: Arc::downgrade(grant),
        key,
        seq,
    };
    if streams {
        let mut response = Response::new(sse_body(out_rx, guard));
        sse_headers(&mut response);
        response
    } else {
        let mut response = Response::new(sse_body(out_rx, guard));
        response
            .headers_mut()
            .insert("content-type", HeaderValue::from_static("application/json"));
        response
    }
}

fn listen(inner: &Arc<Inner>, grant: &Arc<GrantState>, id: Value, params: &Value) -> Response<Body> {
    let wants_tools = params
        .get("notifications")
        .and_then(|filter| filter.get("toolsListChanged"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let tools = tools_for(inner, grant);
    let (out_tx, out_rx) = mpsc::channel::<Bytes>(16);
    let mut listens = lock(&grant.listens);
    if grant.revoked.load(Ordering::Acquire) {
        let mut response = refusal(StatusCode::UNAUTHORIZED, "token revoked");
        response
            .headers_mut()
            .insert("www-authenticate", HeaderValue::from_static("Bearer"));
        return response;
    }
    let task = tokio::spawn(async move {
        let honoured = if wants_tools {
            json!({ "toolsListChanged": true })
        } else {
            json!({})
        };
        let ack = json!({
            "jsonrpc": "2.0",
            "method": "notifications/subscriptions/acknowledged",
            "params": { "_meta": { META_SUBSCRIPTION: id }, "notifications": honoured },
        });
        if out_tx.send(sse_event(&ack)).await.is_err() {
            return;
        }
        let (changed_tx, mut changed) = mpsc::channel::<()>(1);
        let watch = async {
            if wants_tools {
                tools.watch_plugin_tools(changed_tx).await;
            }
            std::future::pending::<()>().await;
        };
        let forward = async {
            let mut keep_alive = tokio::time::interval_at(
                tokio::time::Instant::now() + KEEP_ALIVE_EVERY,
                KEEP_ALIVE_EVERY,
            );
            loop {
                let chunk = tokio::select! {
                    Some(()) = changed.recv() => sse_event(&json!({
                        "jsonrpc": "2.0",
                        "method": "notifications/tools/list_changed",
                        "params": { "_meta": { META_SUBSCRIPTION: id } },
                    })),
                    _ = keep_alive.tick() => Bytes::from_static(b": keep-alive\n\n"),
                };
                if out_tx.send(chunk).await.is_err() {
                    return;
                }
            }
        };
        tokio::select! {
            () = watch => {}
            () = forward => {}
        }
    });
    let key = grant
        .next_listen
        .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    listens.insert(key, task.abort_handle());
    drop(listens);
    let guard = ListenGuard {
        stream: task.abort_handle(),
        grant: Arc::downgrade(grant),
        key,
    };
    let mut response = Response::new(sse_body(out_rx, guard));
    sse_headers(&mut response);
    response
}

#[cfg(test)]
#[path = "http_tests.rs"]
mod tests;
