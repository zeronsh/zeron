//! Engine-hosted pool of shared upstream MCP server clients.
//!
//! Instead of every chat / harness spawning its own `mcp-proxy` processes and
//! maintaining redundant connections to Linear, Slack, Notion, Sentry, etc.,
//! the engine owns ONE [`McpClientPool`] that shares:
//!
//! - **HTTP transport connection pooling** (one `reqwest::Client` across all
//!   chats, with strict same-origin redirect enforcement and fail-closed setup),
//! - **Read-only `tools/list` catalog caches** (keyed by `server_id`, paginated
//!   with cycle detection and byte caps, coalesced across concurrent refreshes,
//!   and invalidated on `notifications/tools/list_changed` or config changes),
//!
//! while **isolating stateful logical sessions per chat / scope**
//! ([`SessionScope`]) so unrelated chats never collide on browser tabs, DB
//! transactions, selected projects, or stdio working directories:
//!
//! - **Streamable HTTP** (`McpTransport::Http`): per-scope `Mcp-Session-Id` +
//!   `MCP-Protocol-Version` bound to immutable `(config_revision, url, origin,
//!   transport)`, automatic `401` generation-aware OAuth refresh, atomic
//!   private-build `404` expired-session recovery, and best-effort same-origin
//!   `DELETE` on eviction.
//! - **Legacy SSE** (`McpTransport::Sse`): per-scope `GET` SSE stream +
//!   same-origin `event: endpoint` POST channel resolved against the final
//!   response URL and verified against the session's immutable binding on every
//!   POST and 401 retry.
//! - **Local Stdio** (`McpTransport::Stdio`): per-scope lazily-spawned child
//!   process launched with the chat's cwd, composed toolchain `PATH`, explicit
//!   clean environment, owned process-tree teardown (Unix process groups +
//!   Linux `PR_SET_PDEATHSIG`, Windows Job Objects), and a bounded session-owned
//!   stdin writer that guarantees frame integrity under cancellation.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, Instant};

use futures::StreamExt;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::{Notify, RwLock, mpsc, oneshot};

use zeron_harness::process::{ChildStdin, Command as HarnessCommand, Stdio as HarnessStdio, owned};
use zeron_mcp::pool::{
    ExternalMcpPool, PoolFuture, PooledCallResult, PooledServerInfo, PooledToolSchema,
    PooledToolSummary, SessionScope, summarize_description,
};
use zeron_proto::{McpAuthKind, McpServerStatus, McpServerView, McpTransport};

use super::gateway::canonical_bearer;
use super::{McpServers, ResolvedUpstream};

/// Protocol version offered on upstream MCP `initialize` handshakes.
const POOL_PROTOCOL_VERSION: &str = "2025-06-18";
/// How long cached `tools/list` results stay fresh before re-listing.
const TOOLS_CACHE_TTL: Duration = Duration::from_secs(300);
/// Maximum `tools/list` pages followed via `nextCursor`.
const MAX_TOOL_PAGES: usize = 50;
/// Maximum total serialized schema bytes cached per server catalog.
const MAX_CATALOG_BYTES: usize = 16 * 1024 * 1024;
/// Maximum concurrent upstream server fetches during unfiltered discovery.
const MAX_DISCOVERY_CONCURRENCY: usize = 8;
/// Maximum summary length for compact `list_tools` entries.
const SUMMARY_MAX_CHARS: usize = 140;
/// Timeout for `initialize` and `tools/list` calls.
const META_CALL_TIMEOUT: Duration = Duration::from_secs(30);
/// Timeout for `tools/call` execution.
const TOOL_CALL_TIMEOUT: Duration = Duration::from_secs(180);
/// Timeout for best-effort HTTP session `DELETE` on eviction.
const SESSION_DELETE_TIMEOUT: Duration = Duration::from_secs(2);
/// Timeout for best-effort server-initiated request replies (e.g. `ping`).
const SERVER_REPLY_TIMEOUT: Duration = Duration::from_secs(5);
/// Idle TTL before reaping a pooled local stdio child process.
const STDIO_IDLE_TTL: Duration = Duration::from_secs(600);
/// Idle TTL before closing an unused legacy SSE stream.
const SSE_IDLE_TTL: Duration = Duration::from_secs(1800);
/// Idle TTL before evicting an unused Streamable HTTP session slot from RAM.
const HTTP_SESSION_IDLE_TTL: Duration = Duration::from_secs(1800);
/// Hard memory cap on any single upstream MCP JSON-RPC message or SSE event.
const MAX_MCP_MESSAGE_BYTES: usize = 16 * 1024 * 1024;
/// Hard cap on `data:` lines accumulated within a single SSE event.
const MAX_SSE_EVENT_LINES: usize = 8192;
/// Maximum queued outbound frames for a stdio child before backpressure.
const STDIO_WRITER_QUEUE_CAP: usize = 64;
/// Dedicated reserved writer queue for server-initiated protocol replies (e.g. `ping`)
/// so a saturated client request queue can never starve or drop protocol replies.
const STDIO_PROTO_QUEUE_CAP: usize = 32;
/// Maximum concurrent asynchronous server-initiated reply POST tasks per SSE/HTTP stream.
const MAX_SERVER_REPLY_CONCURRENCY: usize = 8;
/// Atomic claim states for queued stdio outbound frames so cancellation/revocation
/// discards unstarted writes atomically before the first byte hits stdin.
const WRITE_QUEUED: u8 = 0;
const WRITE_STARTED: u8 = 1;
const WRITE_CANCELLED: u8 = 2;
/// Maximum bytes read from an upstream HTTP error body for diagnostic snippets.
const MAX_ERROR_SNIPPET_BYTES: usize = 4096;
/// Shrink long-lived stream buffers back down after a large frame so peak
/// allocations don't stick around in engine RSS.
const STREAM_BUF_SHRINK_THRESHOLD: usize = 64 * 1024;
const STREAM_BUF_RETAIN_CAPACITY: usize = 4 * 1024;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn remaining_budget(deadline: Instant, label: &str) -> Result<Duration, String> {
    let now = Instant::now();
    if now >= deadline {
        return Err(format!("{label} timed out"));
    }
    Ok(deadline.saturating_duration_since(now))
}

fn is_idempotent_method(method: &str) -> bool {
    matches!(method, "tools/list" | "initialize" | "ping")
}

fn validate_header_value(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 2048 {
        return None;
    }
    if reqwest::header::HeaderValue::from_str(trimmed).is_err() {
        return None;
    }
    Some(trimmed.to_owned())
}

/// Abort-on-drop owner for a background reader or writer Tokio task.
struct AbortOnDrop(Option<tokio::task::JoinHandle<()>>);

impl AbortOnDrop {
    fn new(handle: tokio::task::JoinHandle<()>) -> Self {
        Self(Some(handle))
    }

    fn abort(&mut self) {
        if let Some(handle) = self.0.take() {
            handle.abort();
        }
    }
}

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.abort();
    }
}

/// Immutable security binding captured when an HTTP or SSE session is created.
///
/// Verified before attaching fresh credentials to every subsequent POST, 401
/// retry, 404 re-init, or best-effort `DELETE`, so a server edited or moved to
/// a different origin/account can never receive fresh credentials on a stale
/// session or endpoint.
#[derive(Debug, Clone, PartialEq, Eq)]
struct SessionBinding {
    config_revision: u64,
    vault_config_revision: Option<i64>,
    url: String,
    origin: String,
    transport: McpTransport,
}

impl SessionBinding {
    fn from_upstream(upstream: &ResolvedUpstream) -> Result<Self, String> {
        let parsed = reqwest::Url::parse(&upstream.url)
            .map_err(|e| format!("invalid MCP server URL: {e}"))?;
        Ok(Self {
            config_revision: upstream.config_revision,
            vault_config_revision: upstream.vault_config_revision,
            url: upstream.url.clone(),
            origin: parsed.origin().ascii_serialization(),
            transport: upstream.transport,
        })
    }

    fn matches(&self, upstream: &ResolvedUpstream) -> bool {
        if self.config_revision != upstream.config_revision
            || self.vault_config_revision != upstream.vault_config_revision
            || self.transport != upstream.transport
            || self.url != upstream.url
        {
            return false;
        }
        reqwest::Url::parse(&upstream.url)
            .is_ok_and(|u| u.origin().ascii_serialization() == self.origin)
    }

    fn matches_url_origin(&self, url: &str) -> bool {
        reqwest::Url::parse(url).is_ok_and(|u| u.origin().ascii_serialization() == self.origin)
    }
}

/// Distinguishes pre-dispatch failures (safe to reconnect & retry once) from
/// post-dispatch transport failures (never automatically retried for non-
/// idempotent `tools/call`) and definitive server errors.
enum RpcFailure {
    /// Request was never transmitted to the upstream server.
    NotSent(String),
    /// The server's target/account binding changed relative to the session
    /// binding pinned for this operation (pre-POST, post-401 refresh, or during
    /// 404 recovery). Terminal for the original operation (never replayed
    /// against the replacement account); the stale session is evicted so a
    /// separately initiated call establishes a fresh binding.
    BindingChanged(String),
    /// Request may have reached the upstream server before the transport
    /// dropped or timed out.
    Dispatched(String),
    /// Upstream returned a definitive JSON-RPC error or non-retryable HTTP
    /// error status.
    Definitive(String),
}

impl RpcFailure {
    fn into_message(self) -> String {
        match self {
            Self::NotSent(s)
            | Self::BindingChanged(s)
            | Self::Dispatched(s)
            | Self::Definitive(s) => s,
        }
    }
}

#[derive(Debug, Clone)]
struct RawMcpTool {
    name: String,
    description: String,
    input_schema: Value,
}

#[derive(Debug, Clone)]
struct CachedToolList {
    tools: Arc<Vec<RawMcpTool>>,
    fetched_at: Instant,
}

impl CachedToolList {
    fn is_fresh(&self) -> bool {
        self.fetched_at.elapsed() < TOOLS_CACHE_TTL
    }

    fn expires_at(&self) -> Instant {
        self.fetched_at + TOOLS_CACHE_TTL
    }
}

struct CatalogSlotState {
    cache: Option<CachedToolList>,
    /// Bumped on every `notifications/tools/list_changed` or invalidation under
    /// this same state lock so an in-flight pagination cannot overwrite a newer
    /// invalidation.
    revision: u64,
    /// Bumped each time a fresh paginated fetch publishes so concurrent
    /// explicit refreshes coalesce onto the winning fetch.
    fetch_generation: u64,
    retired: bool,
}

/// Scoped read-only tool catalog cache per `(server_id, scope_key)` so
/// project-aware stdio/remote servers never leak workspace-specific tools,
/// descriptions, or schemas across scopes.
struct CatalogSlot {
    tools_lock: tokio::sync::Mutex<()>,
    state: Arc<Mutex<CatalogSlotState>>,
    active_users: AtomicUsize,
}

impl CatalogSlot {
    fn new() -> Self {
        Self {
            tools_lock: tokio::sync::Mutex::new(()),
            state: Arc::new(Mutex::new(CatalogSlotState {
                cache: None,
                revision: 0,
                fetch_generation: 0,
                retired: false,
            })),
            active_users: AtomicUsize::new(0),
        }
    }

    fn cached_tool_count(&self) -> Option<usize> {
        lock(&self.state).cache.as_ref().map(|c| c.tools.len())
    }

    fn is_retired(&self) -> bool {
        lock(&self.state).retired
    }

    fn invalidate_cache(&self) {
        let mut st = lock(&self.state);
        st.revision = st.revision.wrapping_add(1);
        st.cache = None;
    }

    fn retire(&self) {
        let mut st = lock(&self.state);
        st.retired = true;
        st.revision = st.revision.wrapping_add(1);
        st.cache = None;
    }
}

/// Scoped key for stateful upstream sessions and dynamic catalogs (HTTP
/// sessions, legacy SSE streams, and local stdio child processes).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct SessionKey {
    server_id: String,
    scope_key: String,
}

fn session_scope_key(scope: &SessionScope, transport: McpTransport) -> String {
    let chat = scope.partition_key();
    match (
        transport,
        scope.cwd.as_deref().map(str::trim).filter(|s| !s.is_empty()),
    ) {
        (McpTransport::Stdio, Some(cwd)) => format!("{chat}\0{cwd}"),
        _ => chat.to_owned(),
    }
}

struct SessionSlotState {
    session: Option<Arc<PooledSession>>,
    retired: bool,
}

/// Per-(server, scope) stateful session slot inside [`McpClientPool`].
struct SessionSlot {
    connect_lock: tokio::sync::Mutex<()>,
    /// Single state lock protecting BOTH `session` and `retired` so
    /// invalidation/retirement and session publication are strictly atomic.
    state: Mutex<SessionSlotState>,
    last_used: Mutex<Instant>,
    next_id: AtomicU64,
    active_users: AtomicUsize,
}

impl SessionSlot {
    fn new() -> Self {
        Self {
            connect_lock: tokio::sync::Mutex::new(()),
            state: Mutex::new(SessionSlotState {
                session: None,
                retired: false,
            }),
            last_used: Mutex::new(Instant::now()),
            next_id: AtomicU64::new(1),
            active_users: AtomicUsize::new(0),
        }
    }

    fn touch(&self) {
        *lock(&self.last_used) = Instant::now();
    }

    fn next_request_id(&self) -> u64 {
        self.next_id.fetch_add(1, Ordering::Relaxed)
    }

    fn is_retired(&self) -> bool {
        lock(&self.state).retired
    }

    fn retire_and_close(&self) {
        let old = {
            let mut st = lock(&self.state);
            st.retired = true;
            st.session.take()
        };
        if let Some(sess) = old {
            sess.close();
        }
    }

    fn take_if_same(&self, target: &Arc<PooledSession>) -> Option<Arc<PooledSession>> {
        let mut st = lock(&self.state);
        if st.session.as_ref().is_some_and(|s| Arc::ptr_eq(s, target)) {
            st.session.take()
        } else {
            None
        }
    }
}

/// RAII lease keeping a [`SessionSlot`] pinned against reaper removal while a
/// caller is initializing or using it. When the last lease drops on an empty
/// slot (e.g. failed first connect or future cancellation), retires and removes
/// the slot immediately under the map lock so broken servers never leak slots.
struct SessionSlotLease {
    pool: Weak<PoolInner>,
    key: SessionKey,
    slot: Arc<SessionSlot>,
}

impl std::ops::Deref for SessionSlotLease {
    type Target = Arc<SessionSlot>;
    fn deref(&self) -> &Self::Target {
        &self.slot
    }
}

impl Drop for SessionSlotLease {
    fn drop(&mut self) {
        let prev = self.slot.active_users.fetch_sub(1, Ordering::AcqRel);
        if prev == 1
            && let Some(pool) = self.pool.upgrade()
        {
            let mut sessions = lock(&pool.sessions);
            if sessions
                .get(&self.key)
                .is_some_and(|cur| Arc::ptr_eq(cur, &self.slot))
                && self.slot.active_users.load(Ordering::Acquire) == 0
            {
                let mut st = lock(&self.slot.state);
                if st.session.is_none() {
                    st.retired = true;
                    sessions.remove(&self.key);
                }
            }
        }
    }
}

/// RAII lease keeping a [`CatalogSlot`] pinned against reaper removal while a
/// caller is reading or refreshing it. Retires and removes empty catalog slots
/// immediately when the last lease drops on failure or cancellation.
struct CatalogSlotLease {
    pool: Weak<PoolInner>,
    key: SessionKey,
    slot: Arc<CatalogSlot>,
}

impl std::ops::Deref for CatalogSlotLease {
    type Target = Arc<CatalogSlot>;
    fn deref(&self) -> &Self::Target {
        &self.slot
    }
}

impl Drop for CatalogSlotLease {
    fn drop(&mut self) {
        let prev = self.slot.active_users.fetch_sub(1, Ordering::AcqRel);
        if prev == 1
            && let Some(pool) = self.pool.upgrade()
        {
            let mut catalogs = lock(&pool.catalogs);
            if catalogs
                .get(&self.key)
                .is_some_and(|cur| Arc::ptr_eq(cur, &self.slot))
                && self.slot.active_users.load(Ordering::Acquire) == 0
            {
                let mut st = lock(&self.slot.state);
                if st.cache.is_none() {
                    st.retired = true;
                    catalogs.remove(&self.key);
                }
            }
        }
    }
}

enum PooledSession {
    Http(HttpSession),
    Sse(SseSession),
    Stdio(StdioSession),
}

impl PooledSession {
    fn is_alive(&self) -> bool {
        match self {
            Self::Http(s) => s.alive.load(Ordering::Acquire),
            Self::Sse(s) => s.alive.load(Ordering::Acquire),
            Self::Stdio(s) => s.alive.load(Ordering::Acquire),
        }
    }

    fn idle_ttl(&self) -> Duration {
        match self {
            Self::Http(_) => HTTP_SESSION_IDLE_TTL,
            Self::Sse(_) => SSE_IDLE_TTL,
            Self::Stdio(_) => STDIO_IDLE_TTL,
        }
    }

    fn close(&self) {
        match self {
            Self::Http(s) => s.close(),
            Self::Sse(s) => s.close(),
            Self::Stdio(s) => s.close(),
        }
    }

    /// True iff `self` and `other` share the exact same pinned target/account
    /// binding so a transport-level reconnect never replays an operation
    /// against a replacement account or configuration.
    fn same_binding(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Http(a), Self::Http(b)) => a.binding == b.binding,
            (Self::Sse(a), Self::Sse(b)) => a.binding == b.binding,
            (Self::Stdio(a), Self::Stdio(b)) => a.config_revision == b.config_revision,
            _ => false,
        }
    }
}

/// Session-owned concurrency limiter & abort registry for background replies to
/// server-initiated JSON-RPC requests (`ping`, etc.). Sharing one tracker per
/// session enforces `MAX_SERVER_REPLY_CONCURRENCY` across concurrent HTTP SSE
/// responses and aborts every outstanding reply when the session closes or resets.
struct ServerReplyTracker {
    sem: Arc<tokio::sync::Semaphore>,
    tasks: Mutex<HashMap<u64, tokio::task::AbortHandle>>,
    next_id: AtomicU64,
    closed: AtomicBool,
}

impl ServerReplyTracker {
    fn new() -> Self {
        Self {
            sem: Arc::new(tokio::sync::Semaphore::new(MAX_SERVER_REPLY_CONCURRENCY)),
            tasks: Mutex::new(HashMap::new()),
            next_id: AtomicU64::new(1),
            closed: AtomicBool::new(false),
        }
    }

    fn spawn<F>(self: &Arc<Self>, fut: F) -> bool
    where
        F: std::future::Future<Output = ()> + Send + 'static,
    {
        if self.closed.load(Ordering::Acquire) {
            return false;
        }
        let Ok(permit) = self.sem.clone().try_acquire_owned() else {
            return false;
        };
        let mut map = lock(&self.tasks);
        if self.closed.load(Ordering::Acquire) {
            return false;
        }
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let tracker = Arc::downgrade(self);
        let handle = tokio::spawn(async move {
            let _permit = permit;
            fut.await;
            if let Some(tracker) = tracker.upgrade() {
                lock(&tracker.tasks).remove(&id);
            }
        });
        map.insert(id, handle.abort_handle());
        true
    }

    fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }

    fn close_and_abort_all(&self) {
        let handles: Vec<tokio::task::AbortHandle> = {
            let mut map = lock(&self.tasks);
            self.closed.store(true, Ordering::Release);
            map.drain().map(|(_, h)| h).collect()
        };
        for h in handles {
            h.abort();
        }
    }
}

impl Drop for ServerReplyTracker {
    fn drop(&mut self) {
        self.close_and_abort_all();
    }
}

/// RAII cleanup guard for a private handshake [`ServerReplyTracker`] before it
/// is published into an [`HttpSession`]. If the handshake future is cancelled
/// or errors before [`Self::into_published`] is called, dropping the guard
/// immediately closes the tracker and aborts every spawned server-reply task.
struct CandidateTrackerGuard {
    tracker: Option<Arc<ServerReplyTracker>>,
}

impl CandidateTrackerGuard {
    fn new() -> Self {
        Self {
            tracker: Some(Arc::new(ServerReplyTracker::new())),
        }
    }

    fn tracker(&self) -> &Arc<ServerReplyTracker> {
        self.tracker
            .as_ref()
            .expect("candidate tracker present before publish")
    }

    fn into_published(mut self) -> Arc<ServerReplyTracker> {
        self.tracker
            .take()
            .expect("candidate tracker present before publish")
    }
}

impl Drop for CandidateTrackerGuard {
    fn drop(&mut self) {
        if let Some(tracker) = self.tracker.take() {
            tracker.close_and_abort_all();
        }
    }
}

#[derive(Clone)]
struct HttpSessionState {
    session_id: Option<String>,
    protocol_version: String,
    /// Monotonic generation incremented on every 404 session recovery publish
    /// so slower responses from an expired session can never roll back `session_id`.
    generation: u64,
    /// Reply tracker bound exclusively to this session generation. Closed
    /// permanently when this generation is replaced on 404 recovery or session close.
    reply_tracker: Arc<ServerReplyTracker>,
}

struct HttpSession {
    server_id: String,
    binding: SessionBinding,
    state: RwLock<HttpSessionState>,
    /// Mirror of the current generation's reply tracker for synchronous
    /// `close()` / `Drop` without blocking on `state`'s async `RwLock`.
    active_tracker: Mutex<Arc<ServerReplyTracker>>,
    alive: AtomicBool,
    pool: Weak<PoolInner>,
}

impl HttpSession {
    fn close(&self) {
        if !self.alive.swap(false, Ordering::SeqCst) {
            return;
        }
        lock(&self.active_tracker).close_and_abort_all();
        let state = self.state.try_write().ok().and_then(|mut g| {
            g.reply_tracker.close_and_abort_all();
            let sid = g.session_id.take()?;
            Some((sid, g.protocol_version.clone()))
        });
        let Some((sid, proto)) = state else {
            return;
        };
        let Some(pool) = self.pool.upgrade() else {
            return;
        };
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let server_id = self.server_id.clone();
        let binding = self.binding.clone();
        handle.spawn(async move {
            let _ = tokio::time::timeout(
                SESSION_DELETE_TIMEOUT,
                pool.send_best_effort_http_delete(&server_id, &binding, &sid, &proto),
            )
            .await;
        });
    }
}

impl Drop for HttpSession {
    fn drop(&mut self) {
        self.close();
    }
}

enum HttpPostOutcome {
    Reply {
        message: Value,
        session_id: Option<String>,
    },
    SessionExpired,
}

type PendingMap = Arc<Mutex<HashMap<u64, oneshot::Sender<Result<Value, String>>>>>;

/// RAII guard that removes a pending request ID from `pending` on any exit
/// path (completion, error, timeout, or future cancellation).
struct PendingGuard {
    pending: PendingMap,
    id: u64,
    active: bool,
}

impl PendingGuard {
    fn new(pending: PendingMap, id: u64) -> Self {
        Self {
            pending,
            id,
            active: true,
        }
    }

    fn disarm(&mut self) {
        self.active = false;
    }
}

impl Drop for PendingGuard {
    fn drop(&mut self) {
        if self.active {
            lock(&self.pending).remove(&self.id);
        }
    }
}

struct SseSession {
    binding: SessionBinding,
    endpoint_url: String,
    alive: Arc<AtomicBool>,
    pending: PendingMap,
    reply_tracker: Arc<ServerReplyTracker>,
    reader_task: Mutex<Option<AbortOnDrop>>,
}

impl SseSession {
    fn close(&self) {
        self.alive.store(false, Ordering::Release);
        self.reply_tracker.close_and_abort_all();
        if let Some(mut task) = lock(&self.reader_task).take() {
            task.abort();
        }
        fail_all_pending(&self.pending, "MCP SSE session closed");
    }
}

impl Drop for SseSession {
    fn drop(&mut self) {
        self.close();
    }
}

struct StdioWriteItem {
    bytes: Vec<u8>,
    deadline: Instant,
    /// Atomic claim state (`WRITE_QUEUED` -> `WRITE_STARTED` or `WRITE_CANCELLED`)
    /// so revocation/cancellation discards unstarted queued frames before the
    /// first byte reaches the child's stdin.
    claim: Arc<AtomicU8>,
    /// Grant revocation gate serialized against the writer's `WRITE_QUEUED ->
    /// WRITE_STARTED` transition so dropping a grant synchronously prevents any
    /// queued write from ever starting even before Tokio drops the caller task.
    revocation: Option<Arc<zeron_mcp::pool::GrantRevocation>>,
    ack: Option<oneshot::Sender<Result<(), String>>>,
}

struct StdioWriteCancelGuard {
    claim: Arc<AtomicU8>,
}

impl Drop for StdioWriteCancelGuard {
    fn drop(&mut self) {
        let _ = self.claim.compare_exchange(
            WRITE_QUEUED,
            WRITE_CANCELLED,
            Ordering::AcqRel,
            Ordering::Acquire,
        );
    }
}

struct StdioSession {
    config_revision: u64,
    writer_tx: Mutex<Option<mpsc::Sender<StdioWriteItem>>>,
    proto_tx: Mutex<Option<mpsc::Sender<StdioWriteItem>>>,
    alive: Arc<AtomicBool>,
    pending: PendingMap,
    reader_task: Mutex<Option<AbortOnDrop>>,
    writer_task: Mutex<Option<AbortOnDrop>>,
    child: Mutex<Option<owned::Child>>,
}

impl StdioSession {
    fn close(&self) {
        self.alive.store(false, Ordering::Release);
        // Drop the writer channels first so well-behaved stdio servers see EOF
        // on stdin immediately, and abort both I/O tasks.
        lock(&self.writer_tx).take();
        lock(&self.proto_tx).take();
        if let Some(mut task) = lock(&self.writer_task).take() {
            task.abort();
        }
        if let Some(mut task) = lock(&self.reader_task).take() {
            task.abort();
        }
        if let Some(mut child) = lock(&self.child).take() {
            if let Ok(handle) = tokio::runtime::Handle::try_current() {
                handle.spawn(async move {
                    child.shutdown(Duration::from_millis(250)).await;
                });
            } else {
                // `owned::Child::drop` terminates the Unix process group /
                // Windows Job Object immediately when no runtime is active.
                drop(child);
            }
        }
        fail_all_pending(&self.pending, "MCP stdio session closed");
    }
}

impl Drop for StdioSession {
    fn drop(&mut self) {
        self.close();
    }
}

fn fail_all_pending(pending: &PendingMap, reason: &str) {
    let drained: Vec<_> = lock(pending).drain().collect();
    for (_, tx) in drained {
        let _ = tx.send(Err(reason.to_owned()));
    }
}

#[derive(Default)]
struct ReaperState {
    task: Option<tokio::task::JoinHandle<()>>,
    dirty: bool,
    stopped: bool,
}

struct PoolInner {
    servers: Weak<McpServers>,
    http: Result<reqwest::Client, String>,
    catalogs: Mutex<HashMap<SessionKey, Arc<CatalogSlot>>>,
    sessions: Mutex<HashMap<SessionKey, Arc<SessionSlot>>>,
    shutdown: AtomicBool,
    reaper: Mutex<ReaperState>,
    reaper_wake: Notify,
}

/// Engine-hosted pool of shared upstream MCP server clients.
pub struct McpClientPool {
    inner: Arc<PoolInner>,
}

impl Drop for McpClientPool {
    fn drop(&mut self) {
        self.shutdown();
    }
}

impl McpClientPool {
    pub fn new(servers: &Arc<McpServers>) -> Arc<Self> {
        let http = reqwest::Client::builder()
            // Never leak credentials across origin redirects.
            .redirect(reqwest::redirect::Policy::custom(|attempt| {
                let same = attempt
                    .previous()
                    .first()
                    .is_some_and(|first| first.origin() == attempt.url().origin());
                if same && attempt.previous().len() <= 5 {
                    attempt.follow()
                } else {
                    attempt.stop()
                }
            }))
            .connect_timeout(Duration::from_secs(30))
            .pool_idle_timeout(Duration::from_secs(120))
            .user_agent(concat!("zeron/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|e| format!("failed to construct MCP pool HTTP client: {e}"));

        // Zero background tasks at startup: the deadline-driven reaper spawns
        // lazily on the first active session or cached tool list and exits as
        // soon as everything expires or shuts down.
        let inner = Arc::new(PoolInner {
            servers: Arc::downgrade(servers),
            http,
            catalogs: Mutex::new(HashMap::new()),
            sessions: Mutex::new(HashMap::new()),
            shutdown: AtomicBool::new(false),
            reaper: Mutex::new(ReaperState::default()),
            reaper_wake: Notify::new(),
        });
        Arc::new(Self { inner })
    }

    /// Drop every live session and cached tool catalog for `server_id` (called
    /// when a server is edited, disabled, deleted, disconnected, or
    /// re-authenticated).
    pub fn invalidate_server(&self, server_id: &str) {
        let removed_catalogs: Vec<Arc<CatalogSlot>> = {
            let mut map = lock(&self.inner.catalogs);
            let keys: Vec<SessionKey> = map
                .keys()
                .filter(|k| k.server_id == server_id)
                .cloned()
                .collect();
            keys.into_iter().filter_map(|k| map.remove(&k)).collect()
        };
        let mut invalidated_any = false;
        for catalog in removed_catalogs {
            catalog.retire();
            invalidated_any = true;
        }

        let removed_sessions: Vec<Arc<SessionSlot>> = {
            let mut map = lock(&self.inner.sessions);
            let keys: Vec<SessionKey> = map
                .keys()
                .filter(|k| k.server_id == server_id)
                .cloned()
                .collect();
            keys.into_iter().filter_map(|k| map.remove(&k)).collect()
        };
        for slot in removed_sessions {
            slot.retire_and_close();
            invalidated_any = true;
        }
        if invalidated_any {
            self.inner.reaper_wake.notify_one();
        }
    }

    /// Close all live stdio children, SSE streams, and HTTP sessions on engine
    /// shutdown, rejecting any subsequent pool work.
    pub fn shutdown(&self) {
        self.inner.shutdown.store(true, Ordering::Release);
        {
            let mut reaper = lock(&self.inner.reaper);
            reaper.stopped = true;
            if let Some(task) = reaper.task.take() {
                task.abort();
            }
        }
        let drained_catalogs: Vec<_> = lock(&self.inner.catalogs).drain().collect();
        for (_, catalog) in drained_catalogs {
            catalog.retire();
        }
        let drained_sessions: Vec<_> = lock(&self.inner.sessions).drain().collect();
        for (_, slot) in drained_sessions {
            slot.retire_and_close();
        }
    }

    #[cfg(test)]
    fn reaper_running(&self) -> bool {
        lock(&self.inner.reaper)
            .task
            .as_ref()
            .is_some_and(|t| !t.is_finished())
    }

    #[cfg(test)]
    fn slot_counts(&self) -> (usize, usize) {
        (
            lock(&self.inner.sessions).len(),
            lock(&self.inner.catalogs).len(),
        )
    }
}

impl PoolInner {
    fn is_shutdown(&self) -> bool {
        self.shutdown.load(Ordering::Acquire)
    }

    fn http_client(&self) -> Result<&reqwest::Client, String> {
        self.http.as_ref().map_err(Clone::clone)
    }

    /// Arm the deadline-driven idle reaper if not already running. Exits
    /// automatically once no slot has an active session or cached tool list so
    /// an idle engine pays zero timer wakeups or CPU.
    fn ensure_reaper(self: &Arc<Self>) {
        if self.is_shutdown() {
            return;
        }
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let mut state = lock(&self.reaper);
        if state.stopped || self.is_shutdown() {
            return;
        }
        state.dirty = true;
        if state.task.as_ref().is_some_and(|t| !t.is_finished()) {
            drop(state);
            self.reaper_wake.notify_one();
            return;
        }
        let weak = Arc::downgrade(self);
        let task = handle.spawn(async move {
            loop {
                let Some(inner) = weak.upgrade() else {
                    return;
                };
                {
                    let mut st = lock(&inner.reaper);
                    if st.stopped || inner.is_shutdown() {
                        st.task = None;
                        return;
                    }
                    st.dirty = false;
                }
                let next_deadline = inner.reap_and_next_deadline().await;
                let Some(deadline) = next_deadline else {
                    let mut st = lock(&inner.reaper);
                    if st.dirty && !st.stopped && !inner.is_shutdown() {
                        continue;
                    }
                    st.task = None;
                    return;
                };
                tokio::select! {
                    _ = tokio::time::sleep_until(deadline) => {}
                    _ = inner.reaper_wake.notified() => {}
                }
            }
        });
        state.task = Some(task);
    }

    async fn reap_and_next_deadline(&self) -> Option<tokio::time::Instant> {
        let now = Instant::now();
        let mut earliest: Option<Instant> = None;
        let mut track = |when: Instant| {
            earliest = Some(match earliest {
                Some(prev) => prev.min(when),
                None => when,
            });
        };

        // 1. Reap expired tool catalogs and empty unleased catalog slots.
        let catalogs: Vec<(SessionKey, Arc<CatalogSlot>)> = lock(&self.catalogs)
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        for (key, catalog) in catalogs {
            let mut has_cache = false;
            {
                let mut st = lock(&catalog.state);
                if let Some(exp) = st.cache.as_ref().map(|c| c.expires_at()) {
                    if exp <= now {
                        st.cache = None;
                    } else {
                        has_cache = true;
                        track(exp);
                    }
                }
            }
            if !has_cache {
                let mut map = lock(&self.catalogs);
                if map.get(&key).is_some_and(|cur| Arc::ptr_eq(cur, &catalog))
                    && catalog.active_users.load(Ordering::Acquire) == 0
                {
                    let mut st = lock(&catalog.state);
                    if st.cache.is_none() {
                        st.retired = true;
                        map.remove(&key);
                    }
                }
            }
        }

        // 2. Reap dead or idle scoped sessions and empty unleased session slots.
        let sessions: Vec<(SessionKey, Arc<SessionSlot>)> = lock(&self.sessions)
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        for (key, slot) in sessions {
            let mut has_session = false;
            let to_close = {
                let mut st = lock(&slot.state);
                let last_used = *lock(&slot.last_used);
                let idle_for = now.saturating_duration_since(last_used);
                let expired = st
                    .session
                    .as_ref()
                    .is_some_and(|sess| !sess.is_alive() || idle_for >= sess.idle_ttl());
                if expired {
                    st.session.take()
                } else {
                    if let Some(sess) = st.session.as_ref() {
                        has_session = true;
                        track(last_used + sess.idle_ttl());
                    }
                    None
                }
            };
            if let Some(sess) = to_close {
                tracing::debug!(
                    server_id = %key.server_id,
                    "mcp pool: reaped idle/dead session"
                );
                sess.close();
            }
            if !has_session {
                let mut map = lock(&self.sessions);
                if map.get(&key).is_some_and(|cur| Arc::ptr_eq(cur, &slot))
                    && slot.active_users.load(Ordering::Acquire) == 0
                {
                    let mut st = lock(&slot.state);
                    if st.session.is_none() {
                        st.retired = true;
                        map.remove(&key);
                    }
                }
            }
        }

        earliest.map(|when| {
            let wait = when.saturating_duration_since(Instant::now());
            tokio::time::Instant::now() + wait
        })
    }

    /// Dynamically look up and invalidate whatever live [`CatalogSlot`] is
    /// currently registered for `key`, so reclaiming an empty catalog slot never
    /// disconnects an active session from future `notifications/tools/list_changed`.
    fn invalidate_catalog_for_key(&self, key: &SessionKey) {
        let slot = lock(&self.catalogs).get(key).cloned();
        if let Some(slot) = slot {
            slot.invalidate_cache();
        }
    }

    fn lease_catalog(
        self: &Arc<Self>,
        server_id: &str,
        scope: &SessionScope,
        transport: McpTransport,
    ) -> Result<CatalogSlotLease, String> {
        if self.is_shutdown() {
            return Err("Zeron MCP pool has shut down".to_owned());
        }
        let key = SessionKey {
            server_id: server_id.to_owned(),
            scope_key: session_scope_key(scope, transport),
        };
        let mut catalogs = lock(&self.catalogs);
        let slot = match catalogs.get(&key) {
            Some(existing) if !existing.is_retired() => existing.clone(),
            _ => {
                let fresh = Arc::new(CatalogSlot::new());
                catalogs.insert(key.clone(), fresh.clone());
                fresh
            }
        };
        slot.active_users.fetch_add(1, Ordering::AcqRel);
        Ok(CatalogSlotLease {
            pool: Arc::downgrade(self),
            key,
            slot,
        })
    }

    fn lease_session(
        self: &Arc<Self>,
        server_id: &str,
        scope: &SessionScope,
        transport: McpTransport,
    ) -> Result<SessionSlotLease, String> {
        if self.is_shutdown() {
            return Err("Zeron MCP pool has shut down".to_owned());
        }
        let key = SessionKey {
            server_id: server_id.to_owned(),
            scope_key: session_scope_key(scope, transport),
        };
        let mut sessions = lock(&self.sessions);
        let slot = match sessions.get(&key) {
            Some(existing) if !existing.is_retired() => existing.clone(),
            _ => {
                let fresh = Arc::new(SessionSlot::new());
                sessions.insert(key.clone(), fresh.clone());
                fresh
            }
        };
        slot.active_users.fetch_add(1, Ordering::AcqRel);
        Ok(SessionSlotLease {
            pool: Arc::downgrade(self),
            key,
            slot,
        })
    }

    fn servers(&self) -> Result<Arc<McpServers>, String> {
        self.servers
            .upgrade()
            .ok_or_else(|| "Zeron MCP servers manager has shut down".to_owned())
    }

    fn is_ready(view: &McpServerView) -> bool {
        if !view.enabled {
            return false;
        }
        match view.transport {
            McpTransport::Stdio => view
                .command
                .as_deref()
                .is_some_and(|c| !c.trim().is_empty()),
            McpTransport::Http | McpTransport::Sse => {
                view.status == McpServerStatus::Connected || view.auth_kind == McpAuthKind::None
            }
        }
    }

    fn verify_server_ready(&self, server_id: &str) -> Result<McpServerView, String> {
        let mgr = self.servers()?;
        let snap = mgr.snapshot();
        let Some(view) = snap.servers.into_iter().find(|s| s.id == server_id) else {
            return Err(format!("MCP server '{server_id}' no longer exists"));
        };
        if !view.enabled {
            return Err(format!(
                "MCP server '{}' is disabled in Zeron",
                display_name(&view)
            ));
        }
        if !Self::is_ready(&view) {
            return Err(format!(
                "MCP server '{}' is not ready",
                display_name(&view)
            ));
        }
        Ok(view)
    }

    fn resolve_server(&self, query: &str) -> Result<McpServerView, String> {
        let mgr = self.servers()?;
        let snap = mgr.snapshot();
        let needle = query.trim();
        if needle.is_empty() {
            return Err("server name cannot be empty".to_owned());
        }
        // Canonical dispatch priority:
        // 1. Explicit `id:<raw_id>` syntax for raw-ID addressing.
        // 2. Canonical `agent_name` (the exact handle advertised in discovery).
        // 3. Raw `id` (only when no server uses `needle` as its `agent_name`).
        // 4. Unique human display `name`.
        let found = if let Some(raw_id) = needle.strip_prefix("id:") {
            let raw_id = raw_id.trim();
            snap.servers.iter().find(|s| s.id == raw_id)
        } else {
            snap.servers
                .iter()
                .find(|s| !s.agent_name.is_empty() && s.agent_name.eq_ignore_ascii_case(needle))
                .or_else(|| snap.servers.iter().find(|s| s.id == needle))
                .or_else(|| {
                    let matches: Vec<&McpServerView> = snap
                        .servers
                        .iter()
                        .filter(|s| s.name.eq_ignore_ascii_case(needle))
                        .collect();
                    (matches.len() == 1).then(|| matches[0])
                })
        }
        .cloned();

        let Some(view) = found else {
            let available: Vec<String> = snap
                .servers
                .iter()
                .filter(|s| Self::is_ready(s))
                .map(|s| display_name(s).to_owned())
                .collect();
            return if available.is_empty() {
                Err(format!(
                    "MCP server '{needle}' not found (no connected MCP servers configured in Zeron)"
                ))
            } else {
                Err(format!(
                    "MCP server '{needle}' not found; connected servers: {}",
                    available.join(", ")
                ))
            };
        };

        if !view.enabled {
            return Err(format!(
                "MCP server '{}' is disabled in Zeron",
                display_name(&view)
            ));
        }
        if !Self::is_ready(&view) {
            let why = match view.status {
                McpServerStatus::NeedsAuth => "needs sign-in in Zeron (Settings → MCP)",
                McpServerStatus::Authorizing => "sign-in is still in progress in the browser",
                McpServerStatus::ReauthRequired => {
                    "needs re-authentication in Zeron (Settings → MCP)"
                }
                McpServerStatus::Error => view
                    .last_error
                    .as_deref()
                    .unwrap_or("is in an error state in Zeron"),
                _ => "is not ready",
            };
            return Err(format!("MCP server '{}' {why}", display_name(&view)));
        }
        Ok(view)
    }

    async fn ensure_session(
        self: &Arc<Self>,
        view: &McpServerView,
        scope: &SessionScope,
        slot: &Arc<SessionSlot>,
        deadline: Instant,
    ) -> Result<Arc<PooledSession>, String> {
        if self.is_shutdown() || slot.is_retired() {
            return Err("MCP server session slot was retired or shut down".to_owned());
        }
        {
            let st = lock(&slot.state);
            if st.retired {
                return Err("MCP server session slot was retired or shut down".to_owned());
            }
            if let Some(existing) = st.session.as_ref()
                && existing.is_alive()
            {
                let cloned = existing.clone();
                drop(st);
                slot.touch();
                return Ok(cloned);
            }
        }

        let rem = remaining_budget(deadline, &format!("MCP server '{}'", display_name(view)))?;
        let _connect_guard = tokio::time::timeout(rem, slot.connect_lock.lock())
            .await
            .map_err(|_| {
                format!(
                    "MCP server '{}' timed out waiting for session connect lock",
                    display_name(view)
                )
            })?;
        if self.is_shutdown() || slot.is_retired() {
            return Err("MCP server session slot was retired or shut down".to_owned());
        }
        {
            let st = lock(&slot.state);
            if st.retired {
                return Err("MCP server session slot was retired or shut down".to_owned());
            }
            if let Some(existing) = st.session.as_ref()
                && existing.is_alive()
            {
                let cloned = existing.clone();
                drop(st);
                slot.touch();
                return Ok(cloned);
            }
        }

        // Re-verify the server is still enabled & ready under the connect lock.
        let fresh_view = self.verify_server_ready(&view.id)?;
        let mgr = self.servers()?;
        let connect_deadline = deadline.min(Instant::now() + META_CALL_TIMEOUT);
        let session_key = SessionKey {
            server_id: fresh_view.id.clone(),
            scope_key: session_scope_key(scope, fresh_view.transport),
        };

        let (session, expected_rev): (Arc<PooledSession>, u64) = match fresh_view.transport {
            McpTransport::Http => {
                let sess = self
                    .connect_http_session(&fresh_view.id, &session_key, slot, connect_deadline)
                    .await?;
                let rev = sess.binding.config_revision;
                (Arc::new(PooledSession::Http(sess)), rev)
            }
            McpTransport::Sse => {
                let sess = self
                    .connect_sse_session(&fresh_view.id, &session_key, slot, connect_deadline)
                    .await?;
                let rev = sess.binding.config_revision;
                (Arc::new(PooledSession::Sse(sess)), rev)
            }
            McpTransport::Stdio => {
                let (sess, rev) = self
                    .spawn_stdio_session(&fresh_view.id, &session_key, scope, slot, connect_deadline)
                    .await?;
                (Arc::new(PooledSession::Stdio(sess)), rev)
            }
        };

        // Atomically re-validate retirement, shutdown, readiness, and config
        // revision under `slot.state` (the exact same lock retirement uses) so
        // retirement can never race between validation and publication.
        let replaced = {
            let mut st = lock(&slot.state);
            let still_valid = !self.is_shutdown()
                && !st.retired
                && self.verify_server_ready(&fresh_view.id).is_ok()
                && mgr.config_revision(&fresh_view.id) == Some(expected_rev);
            if !still_valid {
                drop(st);
                session.close();
                return Err(format!(
                    "MCP server '{}' changed or was disabled while connecting",
                    display_name(&fresh_view)
                ));
            }
            st.session.replace(session.clone())
        };
        if let Some(old) = replaced {
            old.close();
        }
        slot.touch();
        self.ensure_reaper();
        Ok(session)
    }

    // ── Streamable HTTP transport ────────────────────────────────────────

    async fn connect_http_session(
        self: &Arc<Self>,
        server_id: &str,
        session_key: &SessionKey,
        slot: &SessionSlot,
        deadline: Instant,
    ) -> Result<HttpSession, String> {
        let mgr = self.servers()?;
        let rem = remaining_budget(deadline, &format!("MCP server '{server_id}'"))?;
        let upstream = tokio::time::timeout(
            rem,
            mgr.resolve_upstream_with_generation(server_id, false, None),
        )
        .await
        .map_err(|_| format!("MCP server '{server_id}' auth lookup timed out"))??;
        let binding = SessionBinding::from_upstream(&upstream)?;
        let candidate = CandidateTrackerGuard::new();
        let state = self
            .perform_http_handshake(
                server_id,
                session_key,
                &binding,
                candidate.tracker(),
                slot,
                deadline,
            )
            .await?;
        let reply_tracker = candidate.into_published();
        Ok(HttpSession {
            server_id: server_id.to_owned(),
            binding,
            active_tracker: Mutex::new(reply_tracker),
            state: RwLock::new(state),
            alive: AtomicBool::new(true),
            pool: Arc::downgrade(self),
        })
    }

    /// Privately execute `initialize` + `notifications/initialized` without
    /// mutating any published session state. Only returns `Ok` when the entire
    /// handshake succeeds with validated headers and a 2xx `initialized` reply.
    async fn perform_http_handshake(
        self: &Arc<Self>,
        server_id: &str,
        session_key: &SessionKey,
        binding: &SessionBinding,
        reply_tracker: &Arc<ServerReplyTracker>,
        slot: &SessionSlot,
        deadline: Instant,
    ) -> Result<HttpSessionState, String> {
        let init_id = slot.next_request_id();
        let init_body = init_request_payload(init_id);
        let (reply, resp_sid) = match self
            .http_post_jsonrpc_raw(
                server_id,
                Some(session_key),
                binding,
                reply_tracker,
                init_id,
                &init_body,
                None,
                None,
                deadline,
            )
            .await
        {
            Ok(HttpPostOutcome::Reply {
                message,
                session_id,
            }) => (message, session_id),
            Ok(HttpPostOutcome::SessionExpired) => {
                return Err(format!(
                    "MCP server '{server_id}' rejected initialize (HTTP 404)"
                ));
            }
            Err(err) => return Err(err.into_message()),
        };

        let result = extract_jsonrpc_result("initialize", reply).map_err(RpcFailure::into_message)?;
        let negotiated_proto = match result
            .get("protocolVersion")
            .and_then(Value::as_str)
            .filter(|v| !v.is_empty())
        {
            Some(v) => validate_header_value(v).ok_or_else(|| {
                format!("MCP server '{server_id}' returned invalid protocolVersion header value")
            })?,
            None => {
                return Err(format!(
                    "MCP server '{server_id}' returned missing protocolVersion"
                ));
            }
        };

        self.http_post_notification(
            server_id,
            binding,
            &json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
            resp_sid.as_deref(),
            Some(&negotiated_proto),
            deadline,
        )
        .await?;

        Ok(HttpSessionState {
            session_id: resp_sid,
            protocol_version: negotiated_proto,
            generation: 0,
            reply_tracker: reply_tracker.clone(),
        })
    }

    #[allow(clippy::too_many_arguments)]
    async fn http_request(
        self: &Arc<Self>,
        server_id: &str,
        session_key: &SessionKey,
        sess: &Arc<PooledSession>,
        http_sess: &HttpSession,
        slot: &SessionSlot,
        method: &str,
        params: Value,
        deadline: Instant,
    ) -> Result<Value, RpcFailure> {
        if !http_sess.alive.load(Ordering::Acquire) {
            return Err(RpcFailure::NotSent("MCP HTTP session is closed".into()));
        }
        let id = slot.next_request_id();
        let payload = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        });

        let snapshot = http_sess.state.read().await.clone();
        match self
            .http_post_jsonrpc_raw(
                server_id,
                Some(session_key),
                &http_sess.binding,
                &snapshot.reply_tracker,
                id,
                &payload,
                snapshot.session_id.as_deref(),
                Some(&snapshot.protocol_version),
                deadline,
            )
            .await
        {
            Ok(HttpPostOutcome::Reply {
                message,
                session_id,
            }) => {
                if let Some(new_sid) = session_id {
                    let mut w = http_sess.state.write().await;
                    // Only accept an echoed session ID if no recovery rotated the generation.
                    if w.generation == snapshot.generation {
                        w.session_id = Some(new_sid);
                    }
                }
                extract_jsonrpc_result(method, message)
            }
            Ok(HttpPostOutcome::SessionExpired) => {
                // Single-flight atomic private-build 404 recovery:
                // hold `connect_lock` ONLY during handshake rebuild & atomic
                // state swap, NEVER across the replayed tool call.
                let fresh_state = {
                    let rem = remaining_budget(deadline, &format!("MCP server '{server_id}'"))
                        .map_err(RpcFailure::Definitive)?;
                    let _reinit = tokio::time::timeout(rem, slot.connect_lock.lock())
                        .await
                        .map_err(|_| {
                            RpcFailure::Definitive(format!(
                                "MCP server '{server_id}' timed out waiting for session recovery"
                            ))
                        })?;
                    if !http_sess.alive.load(Ordering::Acquire)
                        || slot.is_retired()
                        || self.is_shutdown()
                    {
                        return Err(RpcFailure::Definitive(
                            "MCP HTTP session closed during recovery".into(),
                        ));
                    }
                    let current = http_sess.state.read().await.clone();
                    if current.generation == snapshot.generation
                        && current.session_id == snapshot.session_id
                    {
                        tracing::debug!(
                            server_id,
                            "mcp pool: HTTP 404 expired session; rebuilding privately"
                        );
                        // Permanently retire the expired generation's tracker so
                        // lingering SSE responses from the old generation cannot
                        // submit replies with the expired session ID or consume
                        // permits from the replacement generation.
                        current.reply_tracker.close_and_abort_all();
                        let candidate = CandidateTrackerGuard::new();
                        let handshake_deadline =
                            deadline.min(Instant::now() + META_CALL_TIMEOUT);
                        match self
                            .perform_http_handshake(
                                server_id,
                                session_key,
                                &http_sess.binding,
                                candidate.tracker(),
                                slot,
                                handshake_deadline,
                            )
                            .await
                        {
                            Ok(mut rebuilt) => {
                                let mut w = http_sess.state.write().await;
                                let published_tracker = {
                                    let mut active = lock(&http_sess.active_tracker);
                                    if !http_sess.alive.load(Ordering::SeqCst) {
                                        return Err(RpcFailure::Definitive(
                                            "MCP HTTP session closed during recovery".into(),
                                        ));
                                    }
                                    let published = candidate.into_published();
                                    let prev =
                                        std::mem::replace(&mut *active, published.clone());
                                    prev.close_and_abort_all();
                                    published
                                };
                                rebuilt.generation = w.generation.wrapping_add(1);
                                rebuilt.reply_tracker = published_tracker;
                                *w = rebuilt.clone();
                                rebuilt
                            }
                            Err(err) => {
                                // Mark dead & clear slot so subsequent calls
                                // can establish a fresh session rather than
                                // wedging on a half-initialized state.
                                drop(candidate);
                                http_sess.close();
                                let _ = slot.take_if_same(sess);
                                return Err(RpcFailure::Definitive(err));
                            }
                        }
                    } else {
                        current
                    }
                };

                // `connect_lock` is now dropped before replaying the request.
                match self
                    .http_post_jsonrpc_raw(
                        server_id,
                        Some(session_key),
                        &http_sess.binding,
                        &fresh_state.reply_tracker,
                        id,
                        &payload,
                        fresh_state.session_id.as_deref(),
                        Some(&fresh_state.protocol_version),
                        deadline,
                    )
                    .await
                {
                    Ok(HttpPostOutcome::Reply {
                        message,
                        session_id,
                    }) => {
                        if let Some(new_sid) = session_id {
                            let mut w = http_sess.state.write().await;
                            if w.generation == fresh_state.generation {
                                w.session_id = Some(new_sid);
                            }
                        }
                        extract_jsonrpc_result(method, message)
                    }
                    Ok(HttpPostOutcome::SessionExpired) => Err(RpcFailure::Definitive(format!(
                        "MCP server '{server_id}' rejected the refreshed session (HTTP 404)"
                    ))),
                    Err(err) => {
                        if matches!(err, RpcFailure::NotSent(_) | RpcFailure::BindingChanged(_)) {
                            http_sess.close();
                        }
                        // 404 recovery is already bound to `http_sess.binding`:
                        // never allow a failed replay POST to fall back into an
                        // outer `NotSent` reconnect against a replacement account.
                        Err(match err {
                            RpcFailure::NotSent(msg) => RpcFailure::Definitive(msg),
                            other => other,
                        })
                    }
                }
            }
            Err(err) => {
                // Pre-dispatch or post-401 binding mismatch closes this session
                // so it is evicted from the slot; `BindingChanged` is terminal
                // for this operation (never replayed against the new account),
                // while `NotSent` allows a pre-dispatch reconnect.
                if matches!(err, RpcFailure::NotSent(_) | RpcFailure::BindingChanged(_)) {
                    http_sess.close();
                }
                Err(err)
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn http_post_jsonrpc_raw(
        self: &Arc<Self>,
        server_id: &str,
        session_key: Option<&SessionKey>,
        binding: &SessionBinding,
        reply_tracker: &Arc<ServerReplyTracker>,
        expected_id: u64,
        payload: &Value,
        session_id: Option<&str>,
        protocol_version: Option<&str>,
        deadline: Instant,
    ) -> Result<HttpPostOutcome, RpcFailure> {
        let mgr = self.servers().map_err(RpcFailure::NotSent)?;
        let rem = remaining_budget(deadline, &format!("MCP server '{server_id}'"))
            .map_err(RpcFailure::NotSent)?;
        let upstream = tokio::time::timeout(
            rem,
            mgr.resolve_upstream_with_generation(server_id, false, None),
        )
        .await
        .map_err(|_| RpcFailure::NotSent(format!("MCP server '{server_id}' auth lookup timed out")))?
        .map_err(RpcFailure::NotSent)?;

        if !binding.matches(&upstream) {
            return Err(RpcFailure::BindingChanged(format!(
                "MCP server '{server_id}' target or configuration changed; retry request"
            )));
        }

        let rem = remaining_budget(deadline, &format!("MCP server '{server_id}'"))
            .map_err(RpcFailure::NotSent)?;
        let mut resp = self
            .send_http_post(&upstream, payload, session_id, protocol_version, rem)
            .await
            .map_err(RpcFailure::Dispatched)?;

        if resp.status() == reqwest::StatusCode::UNAUTHORIZED && upstream.is_oauth {
            tracing::debug!(
                server_id,
                failed_generation = ?upstream.generation,
                "mcp pool: upstream 401; refreshing OAuth token and retrying once"
            );
            let rem = remaining_budget(deadline, &format!("MCP server '{server_id}'"))
                .map_err(RpcFailure::Definitive)?;
            let refreshed = tokio::time::timeout(
                rem,
                mgr.resolve_upstream_with_generation(server_id, true, upstream.generation),
            )
            .await
            .map_err(|_| {
                RpcFailure::Definitive(format!(
                    "MCP server '{server_id}' OAuth refresh timed out"
                ))
            })?
            .map_err(|err| {
                RpcFailure::Definitive(format!(
                    "MCP server '{server_id}' needs re-authentication in Zeron (Settings → MCP): {err}"
                ))
            })?;

            if !binding.matches(&refreshed) {
                return Err(RpcFailure::BindingChanged(format!(
                    "MCP server '{server_id}' target or configuration changed during OAuth refresh; retry request"
                )));
            }

            let rem = remaining_budget(deadline, &format!("MCP server '{server_id}'"))
                .map_err(RpcFailure::Definitive)?;
            resp = self
                .send_http_post(&refreshed, payload, session_id, protocol_version, rem)
                .await
                .map_err(RpcFailure::Dispatched)?;
        }

        if resp.status() == reqwest::StatusCode::NOT_FOUND && session_id.is_some() {
            return Ok(HttpPostOutcome::SessionExpired);
        }
        if resp.status() == reqwest::StatusCode::UNAUTHORIZED {
            return Err(RpcFailure::Definitive(format!(
                "MCP server '{server_id}' rejected its credentials (HTTP 401); sign in again in Zeron (Settings → MCP)"
            )));
        }

        let resp_sid = resp
            .headers()
            .get("mcp-session-id")
            .and_then(|v| v.to_str().ok())
            .and_then(validate_header_value);
        let status = resp.status();
        let is_sse = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|ct| ct.to_ascii_lowercase().starts_with("text/event-stream"));

        if !status.is_success() {
            let body = read_error_snippet(resp).await;
            return Err(RpcFailure::Definitive(format!(
                "MCP server '{server_id}' returned HTTP {status}{}",
                if body.is_empty() {
                    String::new()
                } else {
                    format!(": {body}")
                }
            )));
        }

        let rem = remaining_budget(deadline, &format!("MCP server '{server_id}'"))
            .map_err(RpcFailure::Dispatched)?;
        let message = if is_sse {
            let reply_sid = resp_sid.as_deref().or(session_id);
            read_sse_jsonrpc_reply(
                self,
                server_id,
                session_key,
                binding,
                reply_tracker,
                reply_sid,
                protocol_version,
                resp,
                expected_id,
                rem,
            )
            .await
            .map_err(RpcFailure::Dispatched)?
        } else {
            let bytes = read_bytes_capped(server_id, resp, MAX_MCP_MESSAGE_BYTES, rem)
                .await
                .map_err(RpcFailure::Dispatched)?;
            let val = serde_json::from_slice::<Value>(&bytes).map_err(|e| {
                RpcFailure::Dispatched(format!("MCP server '{server_id}' returned invalid JSON: {e}"))
            })?;
            validate_jsonrpc_response(server_id, &val, expected_id)
                .map_err(RpcFailure::Dispatched)?;
            val
        };
        Ok(HttpPostOutcome::Reply {
            message,
            session_id: resp_sid,
        })
    }

    async fn http_post_server_reply(
        &self,
        server_id: &str,
        binding: &SessionBinding,
        payload: &Value,
        session_id: Option<&str>,
        protocol_version: Option<&str>,
        deadline: Instant,
    ) {
        let Ok(mgr) = self.servers() else {
            return;
        };
        let Ok(rem) = remaining_budget(deadline, server_id) else {
            return;
        };
        let Ok(Ok(upstream)) = tokio::time::timeout(
            rem,
            mgr.resolve_upstream_with_generation(server_id, false, None),
        )
        .await
        else {
            return;
        };
        if !binding.matches(&upstream) {
            return;
        }
        let Ok(rem) = remaining_budget(deadline, server_id) else {
            return;
        };
        let Ok(resp) = self
            .send_http_post(&upstream, payload, session_id, protocol_version, rem)
            .await
        else {
            return;
        };
        if resp.status() == reqwest::StatusCode::UNAUTHORIZED && upstream.is_oauth {
            let Ok(rem) = remaining_budget(deadline, server_id) else {
                return;
            };
            let Ok(Ok(refreshed)) = tokio::time::timeout(
                rem,
                mgr.resolve_upstream_with_generation(server_id, true, upstream.generation),
            )
            .await
            else {
                return;
            };
            if !binding.matches(&refreshed) {
                return;
            }
            if let Ok(rem) = remaining_budget(deadline, server_id) {
                let _ = self
                    .send_http_post(&refreshed, payload, session_id, protocol_version, rem)
                    .await;
            }
        }
    }

    async fn http_post_notification(
        &self,
        server_id: &str,
        binding: &SessionBinding,
        payload: &Value,
        session_id: Option<&str>,
        protocol_version: Option<&str>,
        deadline: Instant,
    ) -> Result<(), String> {
        let mgr = self.servers()?;
        let rem = remaining_budget(deadline, &format!("MCP server '{server_id}'"))?;
        let upstream = tokio::time::timeout(
            rem,
            mgr.resolve_upstream_with_generation(server_id, false, None),
        )
        .await
        .map_err(|_| format!("MCP server '{server_id}' auth lookup timed out"))??;
        if !binding.matches(&upstream) {
            return Err(format!(
                "MCP server '{server_id}' configuration changed during handshake"
            ));
        }

        let rem = remaining_budget(deadline, &format!("MCP server '{server_id}'"))?;
        let mut resp = self
            .send_http_post(&upstream, payload, session_id, protocol_version, rem)
            .await?;

        if resp.status() == reqwest::StatusCode::UNAUTHORIZED && upstream.is_oauth {
            let rem = remaining_budget(deadline, &format!("MCP server '{server_id}'"))?;
            let refreshed = tokio::time::timeout(
                rem,
                mgr.resolve_upstream_with_generation(server_id, true, upstream.generation),
            )
            .await
            .map_err(|_| format!("MCP server '{server_id}' OAuth refresh timed out"))??;
            if !binding.matches(&refreshed) {
                return Err(format!(
                    "MCP server '{server_id}' configuration changed during OAuth refresh"
                ));
            }
            let rem = remaining_budget(deadline, &format!("MCP server '{server_id}'"))?;
            resp = self
                .send_http_post(&refreshed, payload, session_id, protocol_version, rem)
                .await?;
        }

        if !resp.status().is_success() {
            let status = resp.status();
            let snippet = read_error_snippet(resp).await;
            return Err(format!(
                "MCP server '{server_id}' rejected notifications/initialized (HTTP {status}{})",
                if snippet.is_empty() {
                    String::new()
                } else {
                    format!(": {snippet}")
                }
            ));
        }
        Ok(())
    }

    async fn send_best_effort_http_delete(
        &self,
        server_id: &str,
        binding: &SessionBinding,
        session_id: &str,
        protocol_version: &str,
    ) {
        let Ok(http) = self.http_client() else {
            return;
        };
        let Ok(mgr) = self.servers() else {
            return;
        };
        let Ok(upstream) = mgr
            .resolve_upstream_with_generation(server_id, false, None)
            .await
        else {
            return;
        };
        if !binding.matches(&upstream) {
            return;
        }
        let req = apply_upstream_headers(
            http.delete(&upstream.url)
                .header("Mcp-Session-Id", session_id)
                .header("MCP-Protocol-Version", protocol_version)
                .timeout(SESSION_DELETE_TIMEOUT),
            &upstream.headers,
        );
        let _ = req.send().await;
    }

    async fn send_http_post(
        &self,
        upstream: &ResolvedUpstream,
        payload: &Value,
        session_id: Option<&str>,
        protocol_version: Option<&str>,
        timeout: Duration,
    ) -> Result<reqwest::Response, String> {
        let http = self.http_client()?;
        let mut req = http
            .post(&upstream.url)
            .header("Content-Type", "application/json")
            .header("Accept", "application/json, text/event-stream")
            .timeout(timeout)
            .json(payload);
        if let Some(sid) = session_id {
            req = req.header("Mcp-Session-Id", sid);
        }
        if let Some(proto) = protocol_version {
            req = req.header("MCP-Protocol-Version", proto);
        }
        req = apply_upstream_headers(req, &upstream.headers);
        req.send()
            .await
            .map_err(|e| format!("upstream MCP request failed: {}", e.without_url()))
    }

    // ── Legacy SSE transport ─────────────────────────────────────────────

    async fn connect_sse_session(
        self: &Arc<Self>,
        server_id: &str,
        session_key: &SessionKey,
        slot: &SessionSlot,
        deadline: Instant,
    ) -> Result<SseSession, String> {
        let http = self.http_client()?;
        let mgr = self.servers()?;

        let rem = remaining_budget(deadline, &format!("MCP SSE server '{server_id}'"))?;
        let mut upstream = tokio::time::timeout(
            rem,
            mgr.resolve_upstream_with_generation(server_id, false, None),
        )
        .await
        .map_err(|_| format!("MCP SSE server '{server_id}' auth lookup timed out"))??;
        let binding = SessionBinding::from_upstream(&upstream)?;

        // Bound ONLY header receipt with `tokio::time::timeout`, never setting
        // `reqwest::RequestBuilder::timeout()` on the long-lived SSE GET stream.
        let rem = remaining_budget(deadline, &format!("MCP SSE server '{server_id}'"))?;
        let mut resp = tokio::time::timeout(
            rem,
            apply_upstream_headers(
                http.get(&upstream.url)
                    .header("Accept", "text/event-stream"),
                &upstream.headers,
            )
            .send(),
        )
        .await
        .map_err(|_| format!("MCP SSE server '{server_id}' timed out awaiting headers"))?
        .map_err(|e| format!("MCP SSE connect failed: {}", e.without_url()))?;

        if resp.status() == reqwest::StatusCode::UNAUTHORIZED && upstream.is_oauth {
            let rem = remaining_budget(deadline, &format!("MCP SSE server '{server_id}'"))?;
            upstream = tokio::time::timeout(
                rem,
                mgr.resolve_upstream_with_generation(server_id, true, upstream.generation),
            )
            .await
            .map_err(|_| format!("MCP SSE server '{server_id}' OAuth refresh timed out"))?
            .map_err(|err| {
                format!(
                    "MCP server '{server_id}' needs re-authentication in Zeron (Settings → MCP): {err}"
                )
            })?;
            if !binding.matches(&upstream) {
                return Err(format!(
                    "MCP SSE server '{server_id}' configuration changed during OAuth refresh"
                ));
            }
            let rem = remaining_budget(deadline, &format!("MCP SSE server '{server_id}'"))?;
            resp = tokio::time::timeout(
                rem,
                apply_upstream_headers(
                    http.get(&upstream.url)
                        .header("Accept", "text/event-stream"),
                    &upstream.headers,
                )
                .send(),
            )
            .await
            .map_err(|_| format!("MCP SSE server '{server_id}' timed out awaiting headers"))?
            .map_err(|e| format!("MCP SSE connect failed: {}", e.without_url()))?;
        }
        if resp.status() == reqwest::StatusCode::UNAUTHORIZED {
            return Err(format!(
                "MCP server '{server_id}' rejected its credentials (HTTP 401); sign in again in Zeron (Settings → MCP)"
            ));
        }
        if !resp.status().is_success() {
            return Err(format!(
                "MCP SSE server '{server_id}' returned HTTP {}",
                resp.status()
            ));
        }

        // Resolve relative `event: endpoint` values against the final response
        // URL after confirming it stayed on the bound origin.
        let final_url = resp.url().clone();
        if final_url.origin().ascii_serialization() != binding.origin {
            return Err(format!(
                "refusing cross-origin SSE redirect (origin {})",
                final_url.origin().ascii_serialization()
            ));
        }

        let alive = Arc::new(AtomicBool::new(true));
        let pending: PendingMap = Arc::new(Mutex::new(HashMap::new()));
        let reply_tracker = Arc::new(ServerReplyTracker::new());
        let (endpoint_tx, endpoint_rx) = oneshot::channel::<Result<String, String>>();

        let reader_alive = alive.clone();
        let reader_pending = pending.clone();
        let reader_pool = Arc::downgrade(self);
        let reader_key = session_key.clone();
        let reader_server_id = server_id.to_owned();
        let reader_binding = binding.clone();
        let reader_replies = reply_tracker.clone();

        // Wrap immediately in `AbortOnDrop` so timeout or cancellation before
        // `SseSession` construction aborts the background stream reader.
        let mut reader_guard = AbortOnDrop::new(tokio::spawn(async move {
            let mut endpoint_tx = Some(endpoint_tx);
            let mut resolved_endpoint: Option<String> = None;
            let mut stream = resp.bytes_stream();
            let mut decoder = SseDecoder::new(MAX_MCP_MESSAGE_BYTES, MAX_SSE_EVENT_LINES);

            'stream: while let Some(chunk) = stream.next().await {
                let bytes = match chunk {
                    Ok(b) => b,
                    Err(err) => {
                        tracing::debug!(error = %err, "mcp pool: SSE stream error");
                        break;
                    }
                };
                let events = match decoder.push(&bytes) {
                    Ok(ev) => ev,
                    Err(err) => {
                        tracing::warn!(error = %err, "mcp pool: closing SSE stream");
                        break 'stream;
                    }
                };
                for ev in events {
                    if ev.event == "endpoint" {
                        if let Some(tx) = endpoint_tx.take() {
                            let resolved =
                                resolve_same_origin_endpoint(&final_url, &reader_binding, ev.data.trim());
                            if let Ok(ref url) = resolved {
                                resolved_endpoint = Some(url.clone());
                            }
                            let _ = tx.send(resolved);
                        }
                    } else if let Ok(msg) = serde_json::from_str::<Value>(&ev.data) {
                        if let Some(reply) = dispatch_async_jsonrpc_message(
                            &reader_server_id,
                            msg,
                            &reader_pending,
                            &reader_pool,
                            &reader_key,
                        ) {
                            if let (Some(pool), Some(ep)) =
                                (reader_pool.upgrade(), resolved_endpoint.clone())
                            {
                                let sid = reader_server_id.clone();
                                let bind = reader_binding.clone();
                                if !reader_replies.spawn(async move {
                                    let _ = pool
                                        .sse_post_only(
                                            &sid,
                                            &ep,
                                            &bind,
                                            &reply,
                                            Instant::now() + SERVER_REPLY_TIMEOUT,
                                        )
                                        .await;
                                }) {
                                    tracing::warn!(
                                        server_id = %reader_server_id,
                                        "mcp pool: too many concurrent SSE server-initiated requests; closing stream"
                                    );
                                    break 'stream;
                                }
                            }
                        }
                    }
                }
            }
            if let Some(tx) = endpoint_tx.take() {
                let _ = tx.send(Err("SSE stream closed before advertising an endpoint".into()));
            }
            reader_alive.store(false, Ordering::Release);
            reader_replies.close_and_abort_all();
            fail_all_pending(&reader_pending, "MCP SSE stream closed");
        }));

        let rem = remaining_budget(deadline, &format!("MCP SSE server '{server_id}'"))?;
        let endpoint_url = match tokio::time::timeout(rem, endpoint_rx).await {
            Ok(Ok(Ok(url))) => url,
            Ok(Ok(Err(err))) => {
                reader_guard.abort();
                reply_tracker.close_and_abort_all();
                return Err(err);
            }
            Ok(Err(_)) => {
                reader_guard.abort();
                reply_tracker.close_and_abort_all();
                return Err("MCP SSE reader exited before endpoint".into());
            }
            Err(_) => {
                reader_guard.abort();
                reply_tracker.close_and_abort_all();
                return Err(format!(
                    "MCP SSE server '{server_id}' timed out waiting for endpoint event"
                ));
            }
        };

        let sess = SseSession {
            binding,
            endpoint_url,
            alive,
            pending,
            reply_tracker,
            reader_task: Mutex::new(Some(reader_guard)),
        };

        let init_id = slot.next_request_id();
        let init_reply = self
            .sse_request_raw(
                server_id,
                &sess,
                init_id,
                &init_request_payload(init_id),
                deadline,
            )
            .await
            .map_err(RpcFailure::into_message)?;
        extract_jsonrpc_result("initialize", init_reply).map_err(RpcFailure::into_message)?;

        let notif_resp = self
            .sse_post_only(
                server_id,
                &sess.endpoint_url,
                &sess.binding,
                &json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
                deadline,
            )
            .await
            .map_err(RpcFailure::into_message)?;
        if !notif_resp.status().is_success() {
            let status = notif_resp.status();
            return Err(format!(
                "MCP SSE server '{server_id}' rejected notifications/initialized (HTTP {status})"
            ));
        }

        Ok(sess)
    }

    async fn sse_post_only(
        &self,
        server_id: &str,
        endpoint_url: &str,
        binding: &SessionBinding,
        payload: &Value,
        deadline: Instant,
    ) -> Result<reqwest::Response, RpcFailure> {
        let http = self.http_client().map_err(RpcFailure::NotSent)?;
        if !binding.matches_url_origin(endpoint_url) {
            return Err(RpcFailure::BindingChanged(format!(
                "MCP SSE server '{server_id}' endpoint origin no longer matches bound origin; retry request"
            )));
        }
        let mgr = self.servers().map_err(RpcFailure::NotSent)?;
        let rem = remaining_budget(deadline, &format!("MCP SSE server '{server_id}'"))
            .map_err(RpcFailure::NotSent)?;
        let upstream = tokio::time::timeout(
            rem,
            mgr.resolve_upstream_with_generation(server_id, false, None),
        )
        .await
        .map_err(|_| {
            RpcFailure::NotSent(format!("MCP SSE server '{server_id}' auth lookup timed out"))
        })?
        .map_err(RpcFailure::NotSent)?;

        if !binding.matches(&upstream) {
            return Err(RpcFailure::BindingChanged(format!(
                "MCP SSE server '{server_id}' configuration or origin changed; retry request"
            )));
        }

        let rem = remaining_budget(deadline, &format!("MCP SSE server '{server_id}'"))
            .map_err(RpcFailure::NotSent)?;
        let mut resp = apply_upstream_headers(
            http.post(endpoint_url)
                .header("Content-Type", "application/json")
                .header("Accept", "application/json, text/event-stream")
                .timeout(rem)
                .json(payload),
            &upstream.headers,
        )
        .send()
        .await
        .map_err(|e| RpcFailure::Dispatched(format!("MCP SSE POST failed: {}", e.without_url())))?;

        if resp.status() == reqwest::StatusCode::UNAUTHORIZED && upstream.is_oauth {
            let rem = remaining_budget(deadline, &format!("MCP SSE server '{server_id}'"))
                .map_err(RpcFailure::Definitive)?;
            let refreshed = tokio::time::timeout(
                rem,
                mgr.resolve_upstream_with_generation(server_id, true, upstream.generation),
            )
            .await
            .map_err(|_| {
                RpcFailure::Definitive(format!(
                    "MCP SSE server '{server_id}' OAuth refresh timed out"
                ))
            })?
            .map_err(|err| {
                RpcFailure::Definitive(format!(
                    "MCP server '{server_id}' needs re-authentication in Zeron (Settings → MCP): {err}"
                ))
            })?;

            if !binding.matches(&refreshed) || !binding.matches_url_origin(endpoint_url) {
                return Err(RpcFailure::BindingChanged(format!(
                    "MCP SSE server '{server_id}' configuration or origin changed during OAuth refresh; retry request"
                )));
            }

            let rem = remaining_budget(deadline, &format!("MCP SSE server '{server_id}'"))
                .map_err(RpcFailure::Definitive)?;
            resp = apply_upstream_headers(
                http.post(endpoint_url)
                    .header("Content-Type", "application/json")
                    .header("Accept", "application/json, text/event-stream")
                    .timeout(rem)
                    .json(payload),
                &refreshed.headers,
            )
            .send()
            .await
            .map_err(|e| {
                RpcFailure::Dispatched(format!("MCP SSE POST failed: {}", e.without_url()))
            })?;
        }
        Ok(resp)
    }

    async fn sse_request_raw(
        &self,
        server_id: &str,
        sess: &SseSession,
        id: u64,
        payload: &Value,
        deadline: Instant,
    ) -> Result<Value, RpcFailure> {
        if !sess.alive.load(Ordering::Acquire) {
            return Err(RpcFailure::NotSent("MCP SSE stream is closed".into()));
        }
        let (tx, rx) = oneshot::channel();
        let mut pending_guard = PendingGuard::new(sess.pending.clone(), id);
        lock(&sess.pending).insert(id, tx);
        if !sess.alive.load(Ordering::Acquire) {
            return Err(RpcFailure::NotSent("MCP SSE stream is closed".into()));
        }

        let resp = match self
            .sse_post_only(server_id, &sess.endpoint_url, &sess.binding, payload, deadline)
            .await
        {
            Ok(resp) => resp,
            Err(err) => {
                if matches!(err, RpcFailure::NotSent(_) | RpcFailure::BindingChanged(_)) {
                    sess.close();
                }
                return Err(err);
            }
        };

        if resp.status() == reqwest::StatusCode::UNAUTHORIZED {
            return Err(RpcFailure::Definitive(format!(
                "MCP server '{server_id}' rejected its credentials (HTTP 401); sign in again in Zeron (Settings → MCP)"
            )));
        }
        if !resp.status().is_success() {
            let status = resp.status();
            let snippet = read_error_snippet(resp).await;
            return Err(RpcFailure::Definitive(format!(
                "MCP SSE server '{server_id}' returned HTTP {status}{}",
                if snippet.is_empty() {
                    String::new()
                } else {
                    format!(": {snippet}")
                }
            )));
        }

        // Some hybrid SSE servers answer directly in the 200 JSON POST body.
        let is_json = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|ct| ct.to_ascii_lowercase().contains("application/json"));
        if is_json {
            let rem = remaining_budget(deadline, &format!("MCP SSE server '{server_id}'"))
                .map_err(RpcFailure::Dispatched)?;
            let bytes = read_bytes_capped(server_id, resp, MAX_MCP_MESSAGE_BYTES, rem)
                .await
                .map_err(RpcFailure::Dispatched)?;
            if !bytes.is_empty() {
                let val = serde_json::from_slice::<Value>(&bytes).map_err(|e| {
                    RpcFailure::Dispatched(format!(
                        "MCP SSE server '{server_id}' returned invalid inline JSON: {e}"
                    ))
                })?;
                validate_jsonrpc_response(server_id, &val, id)
                    .map_err(RpcFailure::Dispatched)?;
                return Ok(val);
            }
        }

        let rem = remaining_budget(deadline, &format!("MCP SSE server '{server_id}'"))
            .map_err(RpcFailure::Dispatched)?;
        match tokio::time::timeout(rem, rx).await {
            Ok(Ok(Ok(val))) => {
                pending_guard.disarm();
                validate_jsonrpc_response(server_id, &val, id)
                    .map_err(RpcFailure::Dispatched)?;
                Ok(val)
            }
            Ok(Ok(Err(err))) => {
                pending_guard.disarm();
                Err(RpcFailure::Dispatched(err))
            }
            Ok(Err(_)) => {
                pending_guard.disarm();
                Err(RpcFailure::Dispatched(format!(
                    "MCP SSE server '{server_id}' closed while awaiting reply"
                )))
            }
            Err(_) => Err(RpcFailure::Dispatched(format!(
                "MCP SSE server '{server_id}' timed out"
            ))),
        }
    }

    // ── Local Stdio transport ────────────────────────────────────────────

    async fn spawn_stdio_session(
        self: &Arc<Self>,
        server_id: &str,
        session_key: &SessionKey,
        scope: &SessionScope,
        slot: &SessionSlot,
        deadline: Instant,
    ) -> Result<(StdioSession, u64), String> {
        let mgr = self.servers()?;
        let server = mgr
            .local_server(server_id)
            .ok_or_else(|| format!("local stdio MCP server '{server_id}' not found"))?;
        if !server.enabled {
            return Err(format!("MCP server '{server_id}' is disabled in Zeron"));
        }
        if server.transport != McpTransport::Stdio {
            return Err(format!("MCP server '{server_id}' is no longer a stdio server"));
        }
        let command = server
            .command
            .as_deref()
            .map(str::trim)
            .filter(|c| !c.is_empty())
            .ok_or_else(|| format!("MCP server '{server_id}' has no command configured"))?;
        let config_revision = server.config_revision;

        // Compose PATH using the harness's login-shell + managed-Node setup so
        // GUI/Dock launches find `npx`, `node`, `uvx`, etc., and resolve the
        // executable against that composed PATH or the chat's trusted cwd.
        let server_path_override = server
            .env
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("PATH"))
            .map(|(_, v)| OsStr::new(v.as_str()));
        let composed_path = zeron_harness::composed_child_path(server_path_override);
        let exe = resolve_stdio_executable(
            command,
            composed_path.as_deref(),
            scope.cwd.as_deref(),
        );

        let mut cmd = HarnessCommand::new(&exe);
        cmd.args(&server.args)
            .stdin(HarnessStdio::piped())
            .stdout(HarnessStdio::piped())
            .stderr(HarnessStdio::null())
            .kill_on_drop(true);

        // Explicit clean environment: never inherit Zeron internal tokens or
        // nested agent markers into third-party MCP servers.
        cmd.env_clear();
        apply_safe_stdio_baseline_env(&mut cmd);
        zeron_harness::compose_child_path(&mut cmd, &exe);
        if let Some(merged_path) = merge_path_with_exe_and_override(&exe, server_path_override) {
            cmd.env("PATH", merged_path);
        }
        for (key, value) in &server.env {
            if key.eq_ignore_ascii_case("PATH") {
                continue;
            }
            cmd.env(key, value);
        }
        owned::configure(&mut cmd);
        if !server.env.contains_key("CLAUDE_CODE_ENTRYPOINT") {
            cmd.env_remove("CLAUDE_CODE_ENTRYPOINT");
        }
        if let Some(cwd) = scope.cwd.as_deref().map(str::trim).filter(|s| !s.is_empty())
            && Path::new(cwd).is_dir()
        {
            cmd.current_dir(cwd);
        }

        // On Linux, also arm PR_SET_PDEATHSIG so an engine SIGKILL never
        // leaves the pooled stdio process orphaned.
        #[cfg(target_os = "linux")]
        {
            let parent_pid = unsafe { libc::getpid() };
            // SAFETY: `prctl` and `getppid` are async-signal-safe syscalls.
            unsafe {
                cmd.pre_exec(move || {
                    if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM) == -1 {
                        return Err(std::io::Error::last_os_error());
                    }
                    if libc::getppid() != parent_pid {
                        libc::raise(libc::SIGTERM);
                    }
                    Ok(())
                });
            }
        }

        let mut raw_child = cmd
            .spawn()
            .map_err(|e| format!("failed to spawn MCP server '{server_id}' ({command}): {e}"))?;
        let stdin = raw_child
            .stdin
            .take()
            .ok_or_else(|| format!("MCP server '{server_id}' stdin unavailable"))?;
        let stdout = raw_child
            .stdout
            .take()
            .ok_or_else(|| format!("MCP server '{server_id}' stdout unavailable"))?;
        let child = owned::Child::new(raw_child);

        let alive = Arc::new(AtomicBool::new(true));
        let pending: PendingMap = Arc::new(Mutex::new(HashMap::new()));

        // Session-owned bounded writer task with dedicated priority queue for
        // server-initiated protocol replies (`ping`, etc.) so queued client
        // calls can never starve protocol replies, and atomic claim tokens so
        // cancelled queued frames are discarded before the first byte hits stdin.
        let (writer_tx, writer_rx) = mpsc::channel::<StdioWriteItem>(STDIO_WRITER_QUEUE_CAP);
        let (proto_tx, proto_rx) = mpsc::channel::<StdioWriteItem>(STDIO_PROTO_QUEUE_CAP);
        let writer_alive = alive.clone();
        let writer_pending = pending.clone();
        let writer_task = AbortOnDrop::new(tokio::spawn(run_stdio_writer(
            server_id.to_owned(),
            stdin,
            proto_rx,
            writer_rx,
            writer_alive,
            writer_pending,
        )));

        let reader_alive = alive.clone();
        let reader_pending = pending.clone();
        let reader_proto_tx = proto_tx.clone();
        let reader_pool = Arc::downgrade(self);
        let reader_key = session_key.clone();
        let reader_server_id = server_id.to_owned();
        let reader_task = AbortOnDrop::new(tokio::spawn(async move {
            let mut reader = BufReader::new(stdout);
            let mut buf: Vec<u8> = Vec::new();
            let mut fail_reason = "MCP stdio server exited";
            loop {
                match read_bounded_line(&mut reader, &mut buf, MAX_MCP_MESSAGE_BYTES).await {
                    Ok(true) => {
                        let line = String::from_utf8_lossy(&buf);
                        let trimmed = line.trim();
                        if !trimmed.is_empty()
                            && let Ok(msg) = serde_json::from_str::<Value>(trimmed)
                        {
                            if let Some(reply) = dispatch_async_jsonrpc_message(
                                &reader_server_id,
                                msg,
                                &reader_pending,
                                &reader_pool,
                                &reader_key,
                            ) {
                                if let Ok(mut bytes) = serde_json::to_vec(&reply) {
                                    bytes.push(b'\n');
                                    let item = StdioWriteItem {
                                        bytes,
                                        deadline: Instant::now() + SERVER_REPLY_TIMEOUT,
                                        claim: Arc::new(AtomicU8::new(WRITE_QUEUED)),
                                        revocation: None,
                                        ack: None,
                                    };
                                    if reader_proto_tx.try_send(item).is_err() {
                                        tracing::warn!(
                                            server_id = %reader_server_id,
                                            "mcp pool: stdio protocol reply queue saturated; closing session"
                                        );
                                        fail_reason =
                                            "MCP stdio server protocol reply queue saturated";
                                        break;
                                    }
                                }
                            }
                        }
                        buf.clear();
                        if buf.capacity() > STREAM_BUF_SHRINK_THRESHOLD {
                            buf.shrink_to(STREAM_BUF_RETAIN_CAPACITY);
                        }
                    }
                    Ok(false) => break,
                    Err(err) => {
                        tracing::warn!(error = %err, "mcp pool: stdio stdout reader failed");
                        break;
                    }
                }
            }
            reader_alive.store(false, Ordering::Release);
            fail_all_pending(&reader_pending, fail_reason);
        }));

        let sess = StdioSession {
            config_revision,
            writer_tx: Mutex::new(Some(writer_tx)),
            proto_tx: Mutex::new(Some(proto_tx)),
            alive,
            pending,
            reader_task: Mutex::new(Some(reader_task)),
            writer_task: Mutex::new(Some(writer_task)),
            child: Mutex::new(Some(child)),
        };

        let init_id = slot.next_request_id();
        let init_reply = stdio_request_raw(
            server_id,
            &sess,
            init_id,
            &init_request_payload(init_id),
            scope.revocation.as_ref(),
            deadline,
        )
        .await
        .map_err(RpcFailure::into_message)?;
        extract_jsonrpc_result("initialize", init_reply).map_err(RpcFailure::into_message)?;
        stdio_write_notification(
            server_id,
            &sess,
            &json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
            scope.revocation.as_ref(),
            deadline,
        )
        .await?;

        Ok((sess, config_revision))
    }

    // ── Unified request dispatch ─────────────────────────────────────────

    #[allow(clippy::too_many_arguments)]
    async fn rpc_request_with_deadline(
        self: &Arc<Self>,
        view: &McpServerView,
        scope: &SessionScope,
        slot: &Arc<SessionSlot>,
        method: &str,
        params: Value,
        deadline: Instant,
    ) -> Result<Value, String> {
        let session_key = SessionKey {
            server_id: view.id.clone(),
            scope_key: session_scope_key(scope, view.transport),
        };
        let session = self.ensure_session(view, scope, slot, deadline).await?;
        slot.touch();
        let first = self
            .send_on_session(
                &view.id,
                &session_key,
                scope,
                &session,
                slot,
                method,
                params.clone(),
                deadline,
            )
            .await;
        match first {
            Ok(val) => Ok(val),
            Err(RpcFailure::Definitive(err)) => Err(err),
            Err(RpcFailure::BindingChanged(err)) => {
                // Terminal for the original operation: evict the stale session
                // so a subsequent, separately initiated call establishes the
                // new binding, without ever replaying this operation against a
                // replacement account.
                if let Some(old) = slot.take_if_same(&session) {
                    old.close();
                }
                Err(err)
            }
            Err(RpcFailure::NotSent(err)) => {
                // Request was never transmitted to upstream: safe to discard
                // the dead/stale session, re-verify the server, reconnect ONCE,
                // and attempt once — all under the SAME admission deadline.
                tracing::debug!(
                    server_id = %view.id,
                    method,
                    error = %err,
                    "mcp pool: pre-dispatch failure; reconnecting once"
                );
                if let Some(old) = slot.take_if_same(&session) {
                    old.close();
                }
                if self.is_shutdown() || slot.is_retired() {
                    return Err(err);
                }
                remaining_budget(deadline, &format!("MCP server '{}'", display_name(view)))?;
                let fresh_view = self.verify_server_ready(&view.id)?;
                let fresh_key = SessionKey {
                    server_id: fresh_view.id.clone(),
                    scope_key: session_scope_key(scope, fresh_view.transport),
                };
                let fresh = self.ensure_session(&fresh_view, scope, slot, deadline).await?;
                if !fresh.same_binding(&session) {
                    return Err(format!(
                        "MCP server '{}' target or configuration changed; retry request",
                        view.id
                    ));
                }
                self.send_on_session(
                    &fresh_view.id,
                    &fresh_key,
                    scope,
                    &fresh,
                    slot,
                    method,
                    params,
                    deadline,
                )
                .await
                .map_err(|e| format_post_dispatch_error(method, e))
            }
            Err(RpcFailure::Dispatched(err)) => {
                let dead = !session.is_alive();
                if dead {
                    if let Some(old) = slot.take_if_same(&session) {
                        old.close();
                    }
                }
                if dead && is_idempotent_method(method) && !self.is_shutdown() && !slot.is_retired()
                {
                    tracing::debug!(
                        server_id = %view.id,
                        method,
                        error = %err,
                        "mcp pool: session died during idempotent request; reconnecting once"
                    );
                    remaining_budget(deadline, &format!("MCP server '{}'", display_name(view)))?;
                    let fresh_view = self.verify_server_ready(&view.id)?;
                    let fresh_key = SessionKey {
                        server_id: fresh_view.id.clone(),
                        scope_key: session_scope_key(scope, fresh_view.transport),
                    };
                    let fresh = self.ensure_session(&fresh_view, scope, slot, deadline).await?;
                    if !fresh.same_binding(&session) {
                        return Err(format!(
                            "MCP server '{}' target or configuration changed; retry request",
                            view.id
                        ));
                    }
                    self.send_on_session(
                        &fresh_view.id,
                        &fresh_key,
                        scope,
                        &fresh,
                        slot,
                        method,
                        params,
                        deadline,
                    )
                    .await
                    .map_err(RpcFailure::into_message)
                } else {
                    Err(format_post_dispatch_error(
                        method,
                        RpcFailure::Dispatched(err),
                    ))
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn send_on_session(
        self: &Arc<Self>,
        server_id: &str,
        session_key: &SessionKey,
        scope: &SessionScope,
        session: &Arc<PooledSession>,
        slot: &SessionSlot,
        method: &str,
        params: Value,
        deadline: Instant,
    ) -> Result<Value, RpcFailure> {
        match session.as_ref() {
            PooledSession::Http(sess) => {
                self.http_request(
                    server_id,
                    session_key,
                    session,
                    sess,
                    slot,
                    method,
                    params,
                    deadline,
                )
                .await
            }
            PooledSession::Sse(sess) => {
                let id = slot.next_request_id();
                let payload = json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "method": method,
                    "params": params,
                });
                let message = self
                    .sse_request_raw(server_id, sess, id, &payload, deadline)
                    .await?;
                extract_jsonrpc_result(method, message)
            }
            PooledSession::Stdio(sess) => {
                let id = slot.next_request_id();
                let payload = json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "method": method,
                    "params": params,
                });
                let message = stdio_request_raw(
                    server_id,
                    sess,
                    id,
                    &payload,
                    scope.revocation.as_ref(),
                    deadline,
                )
                .await?;
                extract_jsonrpc_result(method, message)
            }
        }
    }

    /// Fetch and cache the full paginated `tools/list` for one ready server
    /// within `scope`, bounded by a single monotonic deadline.
    async fn fetch_server_tools(
        self: &Arc<Self>,
        scope: &SessionScope,
        view: &McpServerView,
        refresh: bool,
    ) -> Result<Arc<Vec<RawMcpTool>>, String> {
        let deadline = Instant::now() + META_CALL_TIMEOUT;
        let catalog = self.lease_catalog(&view.id, scope, view.transport)?;
        if !refresh {
            let st = lock(&catalog.state);
            if let Some(cached) = st.cache.as_ref()
                && cached.is_fresh()
            {
                return Ok(cached.tools.clone());
            }
        }

        // Capture generation before waiting on `tools_lock` so concurrent
        // explicit refreshes coalesce onto the winning fetch instead of
        // repeating full pagination back-to-back.
        let entry_gen = lock(&catalog.state).fetch_generation;
        let rem = remaining_budget(deadline, &format!("MCP server '{}'", display_name(view)))?;
        let _tools_guard = tokio::time::timeout(rem, catalog.tools_lock.lock())
            .await
            .map_err(|_| {
                format!(
                    "MCP server '{}' timed out waiting for catalog refresh lock",
                    display_name(view)
                )
            })?;
        {
            let st = lock(&catalog.state);
            if let Some(cached) = st.cache.as_ref()
                && cached.is_fresh()
                && (!refresh || st.fetch_generation != entry_gen)
            {
                return Ok(cached.tools.clone());
            }
        }

        let session_slot = self.lease_session(&view.id, scope, view.transport)?;

        // Retry at most once (within the same monotonic deadline) if a
        // `notifications/tools/list_changed` invalidation supersedes pagination.
        for attempt in 0..2 {
            let start_rev = {
                let st = lock(&catalog.state);
                if self.is_shutdown() || st.retired {
                    return Err(format!(
                        "MCP server '{}' catalog refresh cancelled (server changed or shut down)",
                        display_name(view)
                    ));
                }
                st.revision
            };

            let mut tools = Vec::new();
            let mut seen_cursors: HashSet<String> = HashSet::new();
            let mut total_bytes: usize = 0;
            let mut cursor: Option<String> = None;

            for page in 0..MAX_TOOL_PAGES {
                if self.is_shutdown() || catalog.is_retired() {
                    return Err(format!(
                        "MCP server '{}' catalog refresh cancelled (server changed or shut down)",
                        display_name(view)
                    ));
                }
                let params = match &cursor {
                    Some(c) => json!({ "cursor": c }),
                    None => json!({}),
                };
                let result = self
                    .rpc_request_with_deadline(
                        view,
                        scope,
                        &session_slot,
                        "tools/list",
                        params,
                        deadline,
                    )
                    .await?;
                let arr = result
                    .get("tools")
                    .and_then(Value::as_array)
                    .ok_or_else(|| {
                        format!(
                            "MCP server '{}' returned malformed tools/list result (missing 'tools' array)",
                            display_name(view)
                        )
                    })?;
                for item in arr {
                    let Some(name) = item
                        .get("name")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                    else {
                        return Err(format!(
                            "MCP server '{}' returned malformed tool entry in tools/list (missing string 'name')",
                            display_name(view)
                        ));
                    };
                    let description = item
                        .get("description")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_owned();
                    let input_schema = item
                        .get("inputSchema")
                        .cloned()
                        .unwrap_or_else(|| json!({ "type": "object", "properties": {} }));
                    let schema_bytes = serde_json::to_vec(&input_schema)
                        .map(|v| v.len())
                        .unwrap_or(0);
                    total_bytes = total_bytes
                        .saturating_add(name.len())
                        .saturating_add(description.len())
                        .saturating_add(schema_bytes);
                    if total_bytes > MAX_CATALOG_BYTES {
                        return Err(format!(
                            "MCP server '{}' tool catalog exceeded {MAX_CATALOG_BYTES} byte cap",
                            display_name(view)
                        ));
                    }
                    tools.push(RawMcpTool {
                        name: name.to_owned(),
                        description,
                        input_schema,
                    });
                }
                cursor = result
                    .get("nextCursor")
                    .and_then(Value::as_str)
                    .filter(|c| !c.is_empty())
                    .map(str::to_owned);
                match &cursor {
                    None => break,
                    Some(next) => {
                        if !seen_cursors.insert(next.clone()) {
                            return Err(format!(
                                "MCP server '{}' returned repeated tools/list pagination cursor",
                                display_name(view)
                            ));
                        }
                        if page + 1 == MAX_TOOL_PAGES {
                            return Err(format!(
                                "MCP server '{}' tools/list exceeded {MAX_TOOL_PAGES} pages without finishing",
                                display_name(view)
                            ));
                        }
                    }
                }
            }

            let tools = Arc::new(tools);
            // Atomically check retirement and revision under the SAME lock used
            // by `notifications/tools/list_changed` and `invalidate_server`.
            let published = {
                let mut st = lock(&catalog.state);
                if self.is_shutdown() || st.retired {
                    return Err(format!(
                        "MCP server '{}' catalog refresh cancelled (server changed or shut down)",
                        display_name(view)
                    ));
                }
                if st.revision == start_rev {
                    st.cache = Some(CachedToolList {
                        tools: tools.clone(),
                        fetched_at: Instant::now(),
                    });
                    st.fetch_generation = st.fetch_generation.wrapping_add(1);
                    true
                } else {
                    false
                }
            };
            if published {
                self.ensure_reaper();
                return Ok(tools);
            }
            if attempt == 1 {
                return Err(format!(
                    "MCP server '{}' tool catalog changed concurrently during refresh",
                    display_name(view)
                ));
            }
        }
        unreachable!("loop returns on publish or final attempt")
    }
}

impl ExternalMcpPool for McpClientPool {
    fn list_servers(&self) -> PoolFuture<Vec<PooledServerInfo>> {
        let inner = self.inner.clone();
        Box::pin(async move {
            let Ok(mgr) = inner.servers() else {
                return Vec::new();
            };
            let snap = mgr.snapshot();
            // Aggregate cached tool counts only when all cached scopes for a
            // server agree (avoiding surfacing one workspace's distinct count
            // as universal).
            let mut per_server_counts: HashMap<String, Option<usize>> = HashMap::new();
            for (key, slot) in lock(&inner.catalogs).iter() {
                let Some(count) = slot.cached_tool_count() else {
                    continue;
                };
                per_server_counts
                    .entry(key.server_id.clone())
                    .and_modify(|existing| {
                        if *existing != Some(count) {
                            *existing = None;
                        }
                    })
                    .or_insert(Some(count));
            }
            snap.servers
                .into_iter()
                .map(|view| {
                    let ready = PoolInner::is_ready(&view);
                    let agent_name = display_name(&view).to_owned();
                    let tool_count = per_server_counts.get(&view.id).copied().flatten();
                    PooledServerInfo {
                        id: view.id,
                        name: view.name,
                        agent_name,
                        account: view.account_label,
                        status: status_str(view.status).to_owned(),
                        transport: transport_str(view.transport).to_owned(),
                        ready,
                        tool_count,
                        error: view.last_error,
                    }
                })
                .collect()
        })
    }

    fn ready_server_names(&self) -> Vec<String> {
        let Ok(mgr) = self.inner.servers() else {
            return Vec::new();
        };
        mgr.snapshot()
            .servers
            .into_iter()
            .filter(PoolInner::is_ready)
            .map(|v| display_name(&v).to_owned())
            .collect()
    }

    fn list_tools(
        &self,
        scope: &SessionScope,
        server: Option<String>,
        search: Option<String>,
        refresh: bool,
    ) -> PoolFuture<Result<Vec<PooledToolSummary>, String>> {
        let inner = self.inner.clone();
        let scope = scope.clone();
        Box::pin(async move {
            if inner.is_shutdown() {
                return Err("Zeron MCP pool has shut down".to_owned());
            }
            let needle = search
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_ascii_lowercase);

            let targets: Vec<McpServerView> = if let Some(ref filter) = server {
                vec![inner.resolve_server(filter)?]
            } else {
                let mgr = inner.servers()?;
                mgr.snapshot()
                    .servers
                    .into_iter()
                    .filter(PoolInner::is_ready)
                    .collect()
            };

            let single_target = server.is_some();
            let total_targets = targets.len();
            let fetches = targets.into_iter().map(|view| {
                let inner = inner.clone();
                let scope = scope.clone();
                async move {
                    let server_name = display_name(&view).to_owned();
                    let result = inner.fetch_server_tools(&scope, &view, refresh).await;
                    (server_name, result)
                }
            });
            let results: Vec<_> = futures::stream::iter(fetches)
                .buffer_unordered(MAX_DISCOVERY_CONCURRENCY)
                .collect()
                .await;

            let mut out = Vec::new();
            let mut failures = Vec::new();
            let mut succeeded = 0usize;
            for (server_name, result) in results {
                match result {
                    Ok(tools) => {
                        succeeded += 1;
                        for tool in tools.iter() {
                            if let Some(ref q) = needle {
                                let matched = server_name.to_ascii_lowercase().contains(q)
                                    || tool.name.to_ascii_lowercase().contains(q)
                                    || tool.description.to_ascii_lowercase().contains(q);
                                if !matched {
                                    continue;
                                }
                            }
                            out.push(PooledToolSummary {
                                server: server_name.clone(),
                                name: tool.name.clone(),
                                description: summarize_description(
                                    &tool.description,
                                    SUMMARY_MAX_CHARS,
                                ),
                            });
                        }
                    }
                    Err(err) => {
                        if single_target {
                            return Err(err);
                        }
                        tracing::warn!(
                            server = %server_name,
                            error = %err,
                            "mcp pool: skipping server whose tools/list failed"
                        );
                        failures.push(format!("{server_name}: {err}"));
                    }
                }
            }
            if total_targets > 0 && succeeded == 0 && !failures.is_empty() {
                return Err(format!(
                    "failed to list tools from MCP servers: {}",
                    failures.join("; ")
                ));
            }
            Ok(out)
        })
    }

    fn tool_schema(
        &self,
        scope: &SessionScope,
        server: String,
        tool: String,
    ) -> PoolFuture<Result<PooledToolSchema, String>> {
        let inner = self.inner.clone();
        let scope = scope.clone();
        Box::pin(async move {
            if inner.is_shutdown() {
                return Err("Zeron MCP pool has shut down".to_owned());
            }
            let view = inner.resolve_server(&server)?;
            let server_name = display_name(&view).to_owned();
            let tools = inner.fetch_server_tools(&scope, &view, false).await?;
            let found = tools
                .iter()
                .find(|t| t.name == tool)
                .or_else(|| tools.iter().find(|t| t.name.eq_ignore_ascii_case(&tool)))
                .cloned();
            let Some(found) = found else {
                let fresh_tools = inner.fetch_server_tools(&scope, &view, true).await?;
                let Some(fresh_found) = fresh_tools
                    .iter()
                    .find(|t| t.name == tool || t.name.eq_ignore_ascii_case(&tool))
                else {
                    return Err(format!(
                        "tool '{tool}' not found on MCP server '{server_name}'"
                    ));
                };
                return Ok(PooledToolSchema {
                    server: server_name,
                    name: fresh_found.name.clone(),
                    description: fresh_found.description.clone(),
                    input_schema: fresh_found.input_schema.clone(),
                });
            };
            Ok(PooledToolSchema {
                server: server_name,
                name: found.name,
                description: found.description,
                input_schema: found.input_schema,
            })
        })
    }

    fn call_tool(
        &self,
        scope: &SessionScope,
        server: String,
        tool: String,
        arguments: Value,
    ) -> PoolFuture<Result<PooledCallResult, String>> {
        let inner = self.inner.clone();
        let scope = scope.clone();
        Box::pin(async move {
            if inner.is_shutdown() {
                return Err("Zeron MCP pool has shut down".to_owned());
            }
            let view = inner.resolve_server(&server)?;
            let slot = inner.lease_session(&view.id, &scope, view.transport)?;
            let args = if arguments.is_null() {
                json!({})
            } else {
                arguments
            };
            let deadline = Instant::now() + TOOL_CALL_TIMEOUT;
            let result = inner
                .rpc_request_with_deadline(
                    &view,
                    &scope,
                    &slot,
                    "tools/call",
                    json!({ "name": tool, "arguments": args }),
                    deadline,
                )
                .await?;
            let content = result
                .get("content")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let structured_content = result.get("structuredContent").cloned();
            let is_error = result
                .get("isError")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            Ok(PooledCallResult {
                content,
                structured_content,
                is_error,
            })
        })
    }
}

// ── Bounded SSE decoder ──────────────────────────────────────────────────

#[derive(Debug, PartialEq, Eq)]
struct SseEvent {
    event: String,
    data: String,
}

/// Single-buffer bounded SSE parser used by both legacy SSE and streamable HTTP
/// responses. Enforces byte and line caps without per-line `String` vectors or
/// re-scanning partial lines across chunks.
struct SseDecoder {
    line_buf: Vec<u8>,
    event_name: String,
    event_data: Vec<u8>,
    event_lines: usize,
    has_data: bool,
    max_bytes: usize,
    max_lines: usize,
}

impl SseDecoder {
    fn new(max_bytes: usize, max_lines: usize) -> Self {
        Self {
            line_buf: Vec::new(),
            event_name: String::new(),
            event_data: Vec::new(),
            event_lines: 0,
            has_data: false,
            max_bytes,
            max_lines,
        }
    }

    fn push(&mut self, mut chunk: &[u8]) -> Result<Vec<SseEvent>, String> {
        let mut events = Vec::new();
        while !chunk.is_empty() {
            if let Some(nl) = chunk.iter().position(|&b| b == b'\n') {
                let piece = &chunk[..nl];
                chunk = &chunk[nl + 1..];
                if self.line_buf.is_empty() {
                    if piece.len() > self.max_bytes {
                        return Err(format!(
                            "SSE line exceeded {} byte limit",
                            self.max_bytes
                        ));
                    }
                    if let Some(ev) = self.process_line(piece)? {
                        events.push(ev);
                    }
                } else {
                    if self.line_buf.len().saturating_add(piece.len()) > self.max_bytes {
                        return Err(format!(
                            "SSE line exceeded {} byte limit",
                            self.max_bytes
                        ));
                    }
                    self.line_buf.extend_from_slice(piece);
                    let line = std::mem::take(&mut self.line_buf);
                    let res = self.process_line(&line);
                    self.line_buf = line;
                    self.line_buf.clear();
                    if self.line_buf.capacity() > STREAM_BUF_SHRINK_THRESHOLD {
                        self.line_buf.shrink_to(STREAM_BUF_RETAIN_CAPACITY);
                    }
                    if let Some(ev) = res? {
                        events.push(ev);
                    }
                }
            } else {
                if self.line_buf.len().saturating_add(chunk.len()) > self.max_bytes {
                    return Err(format!(
                        "SSE line exceeded {} byte limit",
                        self.max_bytes
                    ));
                }
                self.line_buf.extend_from_slice(chunk);
                break;
            }
        }
        Ok(events)
    }

    fn finish(&mut self) -> Result<Option<SseEvent>, String> {
        if !self.line_buf.is_empty() {
            let line = std::mem::take(&mut self.line_buf);
            let _ = self.process_line(&line)?;
        }
        Ok(self.flush_event())
    }

    fn process_line(&mut self, mut raw: &[u8]) -> Result<Option<SseEvent>, String> {
        if raw.last() == Some(&b'\r') {
            raw = &raw[..raw.len() - 1];
        }
        if raw.is_empty() {
            return Ok(self.flush_event());
        }
        if raw.starts_with(b":") {
            return Ok(None);
        }
        if let Some(rest) = raw.strip_prefix(b"event:") {
            let text = String::from_utf8_lossy(rest);
            let trimmed = text.trim();
            if trimmed.len() <= 256 {
                self.event_name.clear();
                self.event_name.push_str(trimmed);
            }
        } else if let Some(rest) = raw.strip_prefix(b"data:") {
            self.event_lines += 1;
            if self.event_lines > self.max_lines {
                return Err(format!(
                    "SSE event exceeded {} data-line limit",
                    self.max_lines
                ));
            }
            let piece = rest.strip_prefix(b" ").unwrap_or(rest);
            let sep = usize::from(self.has_data);
            if self
                .event_data
                .len()
                .saturating_add(sep)
                .saturating_add(piece.len())
                > self.max_bytes
            {
                return Err(format!(
                    "SSE event exceeded {} byte limit",
                    self.max_bytes
                ));
            }
            if self.has_data {
                self.event_data.push(b'\n');
            }
            self.event_data.extend_from_slice(piece);
            self.has_data = true;
        }
        Ok(None)
    }

    fn flush_event(&mut self) -> Option<SseEvent> {
        let ev_name = std::mem::take(&mut self.event_name);
        if !self.has_data {
            return None;
        }
        let data = String::from_utf8_lossy(&self.event_data).into_owned();
        self.event_data.clear();
        if self.event_data.capacity() > STREAM_BUF_SHRINK_THRESHOLD {
            self.event_data.shrink_to(STREAM_BUF_RETAIN_CAPACITY);
        }
        self.event_lines = 0;
        self.has_data = false;
        Some(SseEvent {
            event: ev_name,
            data,
        })
    }
}

// ── Stdio session-owned writer & environment helpers ─────────────────────

async fn run_stdio_writer(
    server_id: String,
    mut stdin: ChildStdin,
    mut proto_rx: mpsc::Receiver<StdioWriteItem>,
    mut req_rx: mpsc::Receiver<StdioWriteItem>,
    alive: Arc<AtomicBool>,
    pending: PendingMap,
) {
    loop {
        // Poll server-initiated protocol replies (`ping`, etc.) with strict
        // priority over queued client requests so pings are never starved.
        let next = tokio::select! {
            biased;
            item = proto_rx.recv() => match item {
                Some(it) => Some(it),
                None => req_rx.recv().await,
            },
            item = req_rx.recv() => match item {
                Some(it) => Some(it),
                None => proto_rx.recv().await,
            },
        };
        let Some(item) = next else {
            return;
        };

        // Check deadline BEFORE claiming so an already-expired queued write is
        // cleanly skipped without touching stdin or poisoning the session.
        let rem = match remaining_budget(
            item.deadline,
            &format!("MCP stdio server '{server_id}' write"),
        ) {
            Ok(rem) => rem,
            Err(err) => {
                let _ = item.claim.compare_exchange(
                    WRITE_QUEUED,
                    WRITE_CANCELLED,
                    Ordering::AcqRel,
                    Ordering::Acquire,
                );
                if let Some(ack) = item.ack {
                    let _ = ack.send(Err(err));
                }
                continue;
            }
        };

        // Atomically claim the frame immediately before writing the first byte,
        // serialized against grant revocation so dropping a grant synchronously
        // blocks any queued write from starting even before Tokio drops the task.
        let claimed = match &item.revocation {
            Some(rev) => rev.try_start_while_live(|| {
                item.claim
                    .compare_exchange(
                        WRITE_QUEUED,
                        WRITE_STARTED,
                        Ordering::AcqRel,
                        Ordering::Acquire,
                    )
                    .is_ok()
            }),
            None => item
                .claim
                .compare_exchange(
                    WRITE_QUEUED,
                    WRITE_STARTED,
                    Ordering::AcqRel,
                    Ordering::Acquire,
                )
                .is_ok(),
        };
        if !claimed {
            let _ = item.claim.compare_exchange(
                WRITE_QUEUED,
                WRITE_CANCELLED,
                Ordering::AcqRel,
                Ordering::Acquire,
            );
            if let Some(ack) = item.ack {
                let _ = ack.send(Err("MCP request cancelled before write".into()));
            }
            continue;
        }

        let write_res = match tokio::time::timeout(rem, async {
            stdin.write_all(&item.bytes).await?;
            stdin.flush().await
        })
        .await
        {
            Ok(Ok(())) => Ok(()),
            Ok(Err(e)) => Err(format!("MCP stdio write failed: {e}")),
            Err(_) => Err(format!("MCP stdio server '{server_id}' write timed out")),
        };

        if let Err(err) = write_res {
            // Writing began and failed/timed out: poison and close stdin
            // immediately so no partial frame can corrupt subsequent messages.
            alive.store(false, Ordering::Release);
            drop(stdin);
            if let Some(ack) = item.ack {
                let _ = ack.send(Err(err.clone()));
            }
            fail_all_pending(&pending, &err);
            return;
        }
        if let Some(ack) = item.ack {
            let _ = ack.send(Ok(()));
        }
    }
}

async fn stdio_write_notification(
    server_id: &str,
    sess: &StdioSession,
    payload: &Value,
    revocation: Option<&Arc<zeron_mcp::pool::GrantRevocation>>,
    deadline: Instant,
) -> Result<(), String> {
    let mut bytes = serde_json::to_vec(payload).map_err(|e| format!("serialize JSON-RPC: {e}"))?;
    bytes.push(b'\n');
    let tx = lock(&sess.writer_tx)
        .clone()
        .ok_or_else(|| format!("MCP stdio server '{server_id}' stdin closed"))?;
    let claim = Arc::new(AtomicU8::new(WRITE_QUEUED));
    let _cancel_guard = StdioWriteCancelGuard {
        claim: claim.clone(),
    };
    let _revocation_hook = if let Some(rev) = revocation {
        let claim_for_hook = claim.clone();
        let Some(hook) = rev.register(move || {
            let _ = claim_for_hook.compare_exchange(
                WRITE_QUEUED,
                WRITE_CANCELLED,
                Ordering::AcqRel,
                Ordering::Acquire,
            );
        }) else {
            return Err("MCP grant revoked before write".into());
        };
        Some(hook)
    } else {
        None
    };
    let (ack_tx, ack_rx) = oneshot::channel();
    let rem = remaining_budget(deadline, &format!("MCP stdio server '{server_id}'"))?;
    tokio::time::timeout(
        rem,
        tx.send(StdioWriteItem {
            bytes,
            deadline,
            claim,
            revocation: revocation.cloned(),
            ack: Some(ack_tx),
        }),
    )
    .await
    .map_err(|_| format!("MCP stdio server '{server_id}' writer queue timed out"))?
    .map_err(|_| format!("MCP stdio server '{server_id}' writer closed"))?;

    let rem = remaining_budget(deadline, &format!("MCP stdio server '{server_id}'"))?;
    tokio::time::timeout(rem, ack_rx)
        .await
        .map_err(|_| format!("MCP stdio server '{server_id}' write timed out"))?
        .map_err(|_| format!("MCP stdio server '{server_id}' writer exited"))?
}

async fn stdio_request_raw(
    server_id: &str,
    sess: &StdioSession,
    id: u64,
    payload: &Value,
    revocation: Option<&Arc<zeron_mcp::pool::GrantRevocation>>,
    deadline: Instant,
) -> Result<Value, RpcFailure> {
    if !sess.alive.load(Ordering::Acquire) {
        return Err(RpcFailure::NotSent(format!(
            "MCP stdio server '{server_id}' is not running"
        )));
    }
    let mut bytes = serde_json::to_vec(payload)
        .map_err(|e| RpcFailure::NotSent(format!("serialize JSON-RPC: {e}")))?;
    bytes.push(b'\n');

    let writer_tx = lock(&sess.writer_tx).clone().ok_or_else(|| {
        RpcFailure::NotSent(format!("MCP stdio server '{server_id}' stdin closed"))
    })?;

    let (resp_tx, resp_rx) = oneshot::channel();
    let mut pending_guard = PendingGuard::new(sess.pending.clone(), id);
    lock(&sess.pending).insert(id, resp_tx);
    if !sess.alive.load(Ordering::Acquire) {
        return Err(RpcFailure::NotSent(format!(
            "MCP stdio server '{server_id}' is not running"
        )));
    }

    let claim = Arc::new(AtomicU8::new(WRITE_QUEUED));
    let _cancel_guard = StdioWriteCancelGuard {
        claim: claim.clone(),
    };
    let _revocation_hook = if let Some(rev) = revocation {
        let claim_for_hook = claim.clone();
        let Some(hook) = rev.register(move || {
            let _ = claim_for_hook.compare_exchange(
                WRITE_QUEUED,
                WRITE_CANCELLED,
                Ordering::AcqRel,
                Ordering::Acquire,
            );
        }) else {
            return Err(RpcFailure::NotSent("MCP grant revoked before write".into()));
        };
        Some(hook)
    } else {
        None
    };
    let (ack_tx, ack_rx) = oneshot::channel();
    let rem = remaining_budget(deadline, &format!("MCP stdio server '{server_id}'"))
        .map_err(RpcFailure::NotSent)?;
    match tokio::time::timeout(
        rem,
        writer_tx.send(StdioWriteItem {
            bytes,
            deadline,
            claim: claim.clone(),
            revocation: revocation.cloned(),
            ack: Some(ack_tx),
        }),
    )
    .await
    {
        Ok(Ok(())) => {}
        Ok(Err(_)) => {
            return Err(RpcFailure::NotSent(format!(
                "MCP stdio server '{server_id}' writer closed"
            )));
        }
        Err(_) => {
            return Err(RpcFailure::NotSent(format!(
                "MCP stdio server '{server_id}' writer queue timed out"
            )));
        }
    }

    // Helper: if we can atomically cancel before the writer claims the frame,
    // no byte was written (`NotSent`); otherwise writing began (`Dispatched`).
    let classify_write_err = |msg: String| -> RpcFailure {
        if claim
            .compare_exchange(
                WRITE_QUEUED,
                WRITE_CANCELLED,
                Ordering::AcqRel,
                Ordering::Acquire,
            )
            .is_ok()
            || claim.load(Ordering::Acquire) == WRITE_CANCELLED
        {
            RpcFailure::NotSent(msg)
        } else {
            RpcFailure::Dispatched(msg)
        }
    };

    let rem = match remaining_budget(deadline, &format!("MCP stdio server '{server_id}'")) {
        Ok(r) => r,
        Err(err) => return Err(classify_write_err(err)),
    };
    match tokio::time::timeout(rem, ack_rx).await {
        Ok(Ok(Ok(()))) => {}
        Ok(Ok(Err(err))) => return Err(classify_write_err(err)),
        Ok(Err(_)) => {
            return Err(classify_write_err(format!(
                "MCP stdio server '{server_id}' writer exited mid-write"
            )));
        }
        Err(_) => {
            return Err(classify_write_err(format!(
                "MCP stdio server '{server_id}' write timed out"
            )));
        }
    }

    let rem = remaining_budget(deadline, &format!("MCP stdio server '{server_id}'"))
        .map_err(RpcFailure::Dispatched)?;
    match tokio::time::timeout(rem, resp_rx).await {
        Ok(Ok(Ok(val))) => {
            pending_guard.disarm();
            validate_jsonrpc_response(server_id, &val, id).map_err(RpcFailure::Dispatched)?;
            Ok(val)
        }
        Ok(Ok(Err(err))) => {
            pending_guard.disarm();
            Err(RpcFailure::Dispatched(err))
        }
        Ok(Err(_)) => {
            pending_guard.disarm();
            Err(RpcFailure::Dispatched(format!(
                "MCP stdio server '{server_id}' exited mid-request"
            )))
        }
        Err(_) => Err(RpcFailure::Dispatched(format!(
            "MCP stdio server '{server_id}' timed out"
        ))),
    }
}

/// Safe baseline OS/user environment variables forwarded to pooled stdio MCP
/// servers after `env_clear()`. Never copies `ZERON_*` or nested agent secrets.
const SAFE_STDIO_ENV_KEYS: &[&str] = &[
    "HOME",
    "USER",
    "LOGNAME",
    "SHELL",
    "TMPDIR",
    "TEMP",
    "TMP",
    "LANG",
    "LC_ALL",
    "LC_CTYPE",
    "TERM",
    "COLORTERM",
    "NO_COLOR",
    "TZ",
    "SSH_AUTH_SOCK",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "NODE_EXTRA_CA_CERTS",
    "REQUESTS_CA_BUNDLE",
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "ALL_PROXY",
    "NO_PROXY",
    "http_proxy",
    "https_proxy",
    "all_proxy",
    "no_proxy",
    "XDG_CONFIG_HOME",
    "XDG_DATA_HOME",
    "XDG_CACHE_HOME",
    "XDG_STATE_HOME",
    "XDG_RUNTIME_DIR",
    "__MISE_DIFF",
    // Windows baseline variables
    "SYSTEMROOT",
    "WINDIR",
    "COMSPEC",
    "PATHEXT",
    "USERPROFILE",
    "HOMEDRIVE",
    "HOMEPATH",
    "APPDATA",
    "LOCALAPPDATA",
    "PROGRAMFILES",
    "PROGRAMFILES(X86)",
    "PROGRAMDATA",
    "SYSTEMDRIVE",
];

fn apply_safe_stdio_baseline_env(cmd: &mut HarnessCommand) {
    for (key, value) in std::env::vars_os() {
        let Some(k) = key.to_str() else {
            continue;
        };
        let keep = SAFE_STDIO_ENV_KEYS
            .iter()
            .any(|allowed| allowed.eq_ignore_ascii_case(k))
            || k.starts_with("LC_");
        if keep {
            cmd.env(key, value);
        }
    }
}

fn merge_path_with_exe_and_override(
    exe: &Path,
    server_path: Option<&OsStr>,
) -> Option<OsString> {
    let mut prefix = Vec::new();
    if let Some(override_path) = server_path {
        prefix.extend(std::env::split_paths(override_path));
    }
    if let Some(parent) = exe.parent().filter(|p| !p.as_os_str().is_empty()) {
        prefix.push(parent.to_path_buf());
    }
    let extra = (!prefix.is_empty())
        .then(|| std::env::join_paths(&prefix).ok())
        .flatten();
    zeron_harness::composed_child_path(extra.as_deref())
}

fn resolve_stdio_executable(
    command: &str,
    composed_path: Option<&OsStr>,
    cwd: Option<&str>,
) -> PathBuf {
    let raw = Path::new(command);
    if raw.is_absolute() {
        return raw.to_path_buf();
    }
    // Relative path with directory components (e.g. `./scripts/mcp.js`):
    // resolve against the chat's trusted cwd when available.
    if raw.components().count() > 1 {
        if let Some(dir) = cwd.map(str::trim).filter(|s| !s.is_empty()) {
            let candidate = Path::new(dir).join(raw);
            if candidate.is_file() {
                return candidate;
            }
        }
        return raw.to_path_buf();
    }
    // Bare executable name (e.g. `npx`, `uvx`, `python3`): resolve along the
    // composed login-shell + managed-Node PATH so GUI/Dock launches find it.
    if let Some(path_os) = composed_path {
        for dir in std::env::split_paths(path_os) {
            if dir.as_os_str().is_empty() {
                continue;
            }
            let direct = dir.join(command);
            if is_runnable_file(&direct) {
                return direct;
            }
            #[cfg(windows)]
            if raw.extension().is_none() {
                for ext in ["exe", "cmd", "bat", "com"] {
                    let with_ext = dir.join(format!("{command}.{ext}"));
                    if is_runnable_file(&with_ext) {
                        return with_ext;
                    }
                }
            }
        }
    }
    raw.to_path_buf()
}

fn is_runnable_file(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        (meta.permissions().mode() & 0o111) != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

// ── Protocol & JSON-RPC helpers ──────────────────────────────────────────

fn format_post_dispatch_error(method: &str, failure: RpcFailure) -> String {
    match failure {
        RpcFailure::Definitive(err)
        | RpcFailure::NotSent(err)
        | RpcFailure::BindingChanged(err) => err,
        RpcFailure::Dispatched(err) => {
            if method == "tools/call" {
                format!(
                    "MCP tool call outcome unknown (upstream disconnected or timed out after request was dispatched; not retried to avoid duplicate execution): {err}"
                )
            } else {
                err
            }
        }
    }
}

fn init_request_payload(id: u64) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "initialize",
        "params": {
            "protocolVersion": POOL_PROTOCOL_VERSION,
            "capabilities": {},
            "clientInfo": {
                "name": "zeron",
                "version": env!("CARGO_PKG_VERSION"),
            },
        },
    })
}

fn apply_upstream_headers(
    mut req: reqwest::RequestBuilder,
    headers: &BTreeMap<String, String>,
) -> reqwest::RequestBuilder {
    for (name, value) in headers {
        let val = if name.eq_ignore_ascii_case("authorization") {
            canonical_bearer(value)
        } else {
            std::borrow::Cow::Borrowed(value.as_str())
        };
        req = req.header(name.as_str(), val.as_ref());
    }
    req
}

fn resolve_same_origin_endpoint(
    final_base: &reqwest::Url,
    binding: &SessionBinding,
    endpoint: &str,
) -> Result<String, String> {
    let resolved = final_base
        .join(endpoint)
        .map_err(|e| format!("invalid SSE endpoint '{endpoint}': {e}"))?;
    let resolved_origin = resolved.origin().ascii_serialization();
    if resolved_origin != final_base.origin().ascii_serialization()
        || resolved_origin != binding.origin
    {
        return Err(format!(
            "refusing cross-origin SSE message endpoint (origin {resolved_origin})"
        ));
    }
    Ok(resolved.to_string())
}

/// Strictly validate that `msg` is a JSON-RPC 2.0 response matching
/// `expected_id`, with `jsonrpc == "2.0"`, no `method` field, and exactly one
/// of a JSON object `result` or a well-formed JSON-RPC `error` (`{code: int, message: string}`).
fn validate_jsonrpc_response(
    server_id: &str,
    msg: &Value,
    expected_id: u64,
) -> Result<(), String> {
    let Some(obj) = msg.as_object() else {
        return Err(format!(
            "MCP server '{server_id}' returned non-object JSON-RPC response"
        ));
    };
    if obj.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        return Err(format!(
            "MCP server '{server_id}' returned malformed JSON-RPC response (expected jsonrpc \"2.0\")"
        ));
    }
    if obj.contains_key("method") {
        return Err(format!(
            "MCP server '{server_id}' returned a JSON-RPC request/notification instead of a response"
        ));
    }
    if obj.get("id").and_then(Value::as_u64) != Some(expected_id) {
        return Err(format!(
            "MCP server '{server_id}' returned mismatched JSON-RPC id (expected {expected_id})"
        ));
    }
    let has_result = obj.contains_key("result");
    let has_error = obj.contains_key("error");
    if has_result == has_error {
        return Err(format!(
            "MCP server '{server_id}' returned malformed JSON-RPC response (must contain exactly one of 'result' or 'error')"
        ));
    }
    if has_error {
        let Some(err_obj) = obj.get("error").and_then(Value::as_object) else {
            return Err(format!(
                "MCP server '{server_id}' returned malformed JSON-RPC error (not an object)"
            ));
        };
        if err_obj.get("code").and_then(Value::as_i64).is_none()
            || err_obj.get("message").and_then(Value::as_str).is_none()
        {
            return Err(format!(
                "MCP server '{server_id}' returned malformed JSON-RPC error (missing integer code or string message)"
            ));
        }
    } else if !obj.get("result").is_some_and(Value::is_object) {
        return Err(format!(
            "MCP server '{server_id}' returned malformed JSON-RPC result (expected JSON object)"
        ));
    }
    Ok(())
}

fn build_server_request_reply(method: &str, req_id: Value) -> Value {
    if method == "ping" {
        json!({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {},
        })
    } else {
        json!({
            "jsonrpc": "2.0",
            "id": req_id,
            "error": {
                "code": -32601,
                "message": format!("Method not found: {method}"),
            },
        })
    }
}

/// Dispatch an asynchronous JSON-RPC message arriving over stdio or legacy SSE.
///
/// - Server-initiated requests (`method` + `id`) NEVER touch `pending` (even if
///   their numeric ID collides with an in-flight client request); returns a
///   JSON-RPC reply (`result: {}` for `ping`, `-32601` for unknown methods).
/// - Notifications (`method` without `id`) update cache invalidation state
///   atomically under the catalog state mutex.
/// - Responses (no `method`, `id` present) are validated before delivery.
fn dispatch_async_jsonrpc_message(
    server_id: &str,
    msg: Value,
    pending: &PendingMap,
    pool: &Weak<PoolInner>,
    session_key: &SessionKey,
) -> Option<Value> {
    if let Some(method) = msg.get("method").and_then(Value::as_str) {
        if let Some(req_id) = msg.get("id").cloned() {
            return Some(build_server_request_reply(method, req_id));
        }
        if method == "notifications/tools/list_changed"
            && let Some(p) = pool.upgrade()
        {
            p.invalidate_catalog_for_key(session_key);
        }
        return None;
    }

    if let Some(id) = msg.get("id").and_then(Value::as_u64) {
        if let Some(tx) = lock(pending).remove(&id) {
            match validate_jsonrpc_response(server_id, &msg, id) {
                Ok(()) => {
                    let _ = tx.send(Ok(msg));
                }
                Err(err) => {
                    let _ = tx.send(Err(err));
                }
            }
        }
    }
    None
}

async fn read_bounded_line<R: tokio::io::AsyncBufRead + Unpin>(
    reader: &mut R,
    buf: &mut Vec<u8>,
    max_bytes: usize,
) -> std::io::Result<bool> {
    buf.clear();
    loop {
        let available = reader.fill_buf().await?;
        if available.is_empty() {
            return Ok(!buf.is_empty());
        }
        if let Some(pos) = available.iter().position(|&b| b == b'\n') {
            if buf.len().saturating_add(pos) > max_bytes {
                reader.consume(pos + 1);
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    format!("MCP stdio line exceeded {max_bytes} byte limit"),
                ));
            }
            buf.extend_from_slice(&available[..pos]);
            reader.consume(pos + 1);
            return Ok(true);
        }
        let len = available.len();
        if buf.len().saturating_add(len) > max_bytes {
            reader.consume(len);
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("MCP stdio line exceeded {max_bytes} byte limit"),
            ));
        }
        buf.extend_from_slice(available);
        reader.consume(len);
    }
}

async fn read_bytes_capped(
    server_id: &str,
    resp: reqwest::Response,
    max_bytes: usize,
    timeout: Duration,
) -> Result<Vec<u8>, String> {
    let fut = async {
        let mut stream = resp.bytes_stream();
        let mut out = Vec::new();
        while let Some(chunk) = stream.next().await {
            let bytes = chunk.map_err(|e| {
                format!(
                    "MCP server '{server_id}' response read failed: {}",
                    e.without_url()
                )
            })?;
            if out.len().saturating_add(bytes.len()) > max_bytes {
                return Err(format!(
                    "MCP server '{server_id}' response exceeded {max_bytes} byte limit"
                ));
            }
            out.extend_from_slice(&bytes);
        }
        Ok(out)
    };
    tokio::time::timeout(timeout, fut)
        .await
        .map_err(|_| format!("MCP server '{server_id}' timed out reading response"))?
}

#[allow(clippy::too_many_arguments)]
async fn read_sse_jsonrpc_reply(
    pool: &Arc<PoolInner>,
    server_id: &str,
    session_key: Option<&SessionKey>,
    binding: &SessionBinding,
    reply_tracker: &Arc<ServerReplyTracker>,
    session_id: Option<&str>,
    protocol_version: Option<&str>,
    resp: reqwest::Response,
    expected_id: u64,
    timeout: Duration,
) -> Result<Value, String> {
    let fut = async {
        let mut stream = resp.bytes_stream();
        let mut decoder = SseDecoder::new(MAX_MCP_MESSAGE_BYTES, MAX_SSE_EVENT_LINES);

        let handle_event = |ev: SseEvent| -> Result<Option<Value>, String> {
            let Ok(msg) = serde_json::from_str::<Value>(&ev.data) else {
                return Ok(None);
            };
            if let Some(method) = msg.get("method").and_then(Value::as_str) {
                if let Some(req_id) = msg.get("id").cloned() {
                    let reply = build_server_request_reply(method, req_id);
                    let pool = pool.clone();
                    let sid_name = server_id.to_owned();
                    let bind = binding.clone();
                    let http_sid = session_id.map(str::to_owned);
                    let http_proto = protocol_version.map(str::to_owned);
                    if !reply_tracker.spawn(async move {
                        pool.http_post_server_reply(
                            &sid_name,
                            &bind,
                            &reply,
                            http_sid.as_deref(),
                            http_proto.as_deref(),
                            Instant::now() + SERVER_REPLY_TIMEOUT,
                        )
                        .await;
                    }) {
                        let reason = if reply_tracker.is_closed() {
                            format!(
                                "MCP server '{server_id}' HTTP session generation was reset or closed"
                            )
                        } else {
                            format!(
                                "MCP server '{server_id}' exceeded concurrent server-request limit on HTTP session"
                            )
                        };
                        return Err(reason);
                    }
                } else if method == "notifications/tools/list_changed"
                    && let Some(key) = session_key
                {
                    pool.invalidate_catalog_for_key(key);
                }
                return Ok(None);
            }
            if msg.get("id").and_then(Value::as_u64) == Some(expected_id) {
                validate_jsonrpc_response(server_id, &msg, expected_id)?;
                return Ok(Some(msg));
            }
            Ok(None)
        };

        while let Some(chunk) = stream.next().await {
            let bytes = chunk.map_err(|e| {
                format!(
                    "MCP server '{server_id}' SSE stream failed: {}",
                    e.without_url()
                )
            })?;
            let events = decoder
                .push(&bytes)
                .map_err(|err| format!("MCP server '{server_id}': {err}"))?;
            for ev in events {
                if let Some(reply) = handle_event(ev)? {
                    return Ok(reply);
                }
            }
        }
        if let Some(ev) = decoder
            .finish()
            .map_err(|err| format!("MCP server '{server_id}': {err}"))?
            && let Some(reply) = handle_event(ev)?
        {
            return Ok(reply);
        }
        Err(format!(
            "MCP server '{server_id}' SSE stream ended without a matching JSON-RPC reply (expected id {expected_id})"
        ))
    };

    tokio::time::timeout(timeout, fut)
        .await
        .map_err(|_| format!("MCP server '{server_id}' SSE response timed out"))?
}

async fn read_error_snippet(resp: reqwest::Response) -> String {
    let mut stream = resp.bytes_stream();
    let mut out = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(5), async {
        while let Some(Ok(chunk)) = stream.next().await {
            let take = chunk
                .len()
                .min(MAX_ERROR_SNIPPET_BYTES.saturating_sub(out.len()));
            out.extend_from_slice(&chunk[..take]);
            if out.len() >= MAX_ERROR_SNIPPET_BYTES {
                break;
            }
        }
    })
    .await;
    let text = String::from_utf8_lossy(&out);
    let trimmed = text.trim();
    if trimmed.len() <= 240 {
        trimmed.to_owned()
    } else {
        let mut end = 240;
        while !trimmed.is_char_boundary(end) {
            end -= 1;
        }
        format!("{}…", &trimmed[..end])
    }
}

fn extract_jsonrpc_result(method: &str, message: Value) -> Result<Value, RpcFailure> {
    if let Some(err) = message.get("error") {
        let Some(err_obj) = err.as_object() else {
            return Err(RpcFailure::Dispatched(format!(
                "MCP {method} returned malformed JSON-RPC error (not an object)"
            )));
        };
        if err_obj.get("code").and_then(Value::as_i64).is_none()
            || err_obj.get("message").and_then(Value::as_str).is_none()
        {
            return Err(RpcFailure::Dispatched(format!(
                "MCP {method} returned malformed JSON-RPC error (missing integer code or string message)"
            )));
        }
        return Err(RpcFailure::Definitive(format_jsonrpc_error(method, err)));
    }
    let Some(result) = message.get("result").filter(|v| v.is_object()).cloned() else {
        return Err(RpcFailure::Dispatched(format!(
            "MCP {method} returned malformed JSON-RPC result (expected JSON object)"
        )));
    };
    match method {
        "initialize" => {
            if result
                .get("protocolVersion")
                .and_then(Value::as_str)
                .is_none_or(str::is_empty)
            {
                return Err(RpcFailure::Dispatched(
                    "MCP initialize returned missing or non-string protocolVersion".into(),
                ));
            }
        }
        "tools/list" => {
            let Some(tools) = result.get("tools").and_then(Value::as_array) else {
                return Err(RpcFailure::Dispatched(
                    "MCP tools/list returned malformed result (missing 'tools' array)".into(),
                ));
            };
            for t in tools {
                if !t.is_object() {
                    return Err(RpcFailure::Dispatched(
                        "MCP tools/list returned non-object tool entry".into(),
                    ));
                }
                if t.get("name")
                    .and_then(Value::as_str)
                    .is_none_or(str::is_empty)
                {
                    return Err(RpcFailure::Dispatched(
                        "MCP tools/list returned malformed tool entry (missing string 'name')"
                            .into(),
                    ));
                }
                let valid_input_schema = t
                    .get("inputSchema")
                    .and_then(Value::as_object)
                    .is_some_and(|schema| {
                        schema.get("type").and_then(Value::as_str) == Some("object")
                    });
                if !valid_input_schema {
                    return Err(RpcFailure::Dispatched(
                        "MCP tools/list returned malformed tool entry ('inputSchema' must be an object schema with type 'object')"
                            .into(),
                    ));
                }
                if let Some(desc) = t.get("description")
                    && !desc.is_string()
                    && !desc.is_null()
                {
                    return Err(RpcFailure::Dispatched(
                        "MCP tools/list returned malformed tool entry (non-string 'description')"
                            .into(),
                    ));
                }
            }
            if let Some(next) = result.get("nextCursor")
                && !next.is_string()
                && !next.is_null()
            {
                return Err(RpcFailure::Dispatched(
                    "MCP tools/list returned non-string nextCursor".into(),
                ));
            }
        }
        "tools/call" => {
            let has_content = match result.get("content") {
                None => false,
                Some(v) => {
                    let Some(items) = v.as_array() else {
                        return Err(RpcFailure::Dispatched(
                            "MCP tools/call returned non-array 'content'".into(),
                        ));
                    };
                    for item in items {
                        validate_tool_content_block(item)?;
                    }
                    true
                }
            };
            let has_structured = match result.get("structuredContent") {
                None | Some(Value::Null) => false,
                Some(v) if v.is_object() => true,
                Some(_) => {
                    return Err(RpcFailure::Dispatched(
                        "MCP tools/call returned non-object 'structuredContent'".into(),
                    ));
                }
            };
            if !has_content && !has_structured {
                return Err(RpcFailure::Dispatched(
                    "MCP tools/call returned malformed result (missing 'content' array and 'structuredContent' object)".into(),
                ));
            }
            if let Some(is_err) = result.get("isError")
                && !is_err.is_boolean()
            {
                return Err(RpcFailure::Dispatched(
                    "MCP tools/call returned non-boolean isError".into(),
                ));
            }
        }
        _ => {}
    }
    Ok(result)
}

fn validate_tool_content_block(item: &Value) -> Result<(), RpcFailure> {
    let Some(obj) = item.as_object() else {
        return Err(RpcFailure::Dispatched(
            "MCP tools/call content element is not a JSON object".into(),
        ));
    };
    let Some(kind) = obj.get("type").and_then(Value::as_str) else {
        return Err(RpcFailure::Dispatched(
            "MCP tools/call content element is missing string 'type'".into(),
        ));
    };
    match kind {
        "text" => {
            if !obj.get("text").is_some_and(Value::is_string) {
                return Err(RpcFailure::Dispatched(
                    "MCP tools/call text content block missing string 'text'".into(),
                ));
            }
        }
        "image" | "audio" => {
            if !obj.get("data").is_some_and(Value::is_string)
                || !obj.get("mimeType").is_some_and(Value::is_string)
            {
                return Err(RpcFailure::Dispatched(format!(
                    "MCP tools/call {kind} content block missing string 'data' or 'mimeType'"
                )));
            }
        }
        "resource" => {
            let valid = obj
                .get("resource")
                .and_then(Value::as_object)
                .is_some_and(|r| {
                    let has_uri = r
                        .get("uri")
                        .and_then(Value::as_str)
                        .is_some_and(|s| !s.is_empty());
                    let has_text = r.get("text").is_some_and(Value::is_string);
                    let has_blob = r.get("blob").is_some_and(Value::is_string);
                    let text_type_valid = r.get("text").is_none_or(Value::is_string);
                    let blob_type_valid = r.get("blob").is_none_or(Value::is_string);
                    let mime_valid = r
                        .get("mimeType")
                        .is_none_or(|v| v.is_string() || v.is_null());
                    has_uri
                        && (has_text || has_blob)
                        && text_type_valid
                        && blob_type_valid
                        && mime_valid
                });
            if !valid {
                return Err(RpcFailure::Dispatched(
                    "MCP tools/call resource content block missing object 'resource' with non-empty 'uri' and string 'text' or 'blob'".into(),
                ));
            }
        }
        "resource_link" => {
            let has_uri = obj
                .get("uri")
                .and_then(Value::as_str)
                .is_some_and(|s| !s.is_empty());
            let has_name = obj
                .get("name")
                .and_then(Value::as_str)
                .is_some_and(|s| !s.is_empty());
            let optional_strings_valid = ["title", "description", "mimeType"]
                .iter()
                .all(|k| obj.get(*k).is_none_or(|v| v.is_string() || v.is_null()));
            let size_valid = obj
                .get("size")
                .is_none_or(|v| v.as_u64().is_some() || v.is_null());
            if !has_uri || !has_name || !optional_strings_valid || !size_valid {
                return Err(RpcFailure::Dispatched(
                    "MCP tools/call resource_link content block missing non-empty string 'uri' and 'name' or has malformed metadata".into(),
                ));
            }
        }
        other => {
            return Err(RpcFailure::Dispatched(format!(
                "MCP tools/call returned unsupported content block type {other:?}"
            )));
        }
    }
    Ok(())
}

fn format_jsonrpc_error(method: &str, err: &Value) -> String {
    let msg = err
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or("unknown JSON-RPC error");
    match err.get("code").and_then(Value::as_i64) {
        Some(code) => format!("MCP {method} error ({code}): {msg}"),
        None => format!("MCP {method} error: {msg}"),
    }
}

fn display_name(view: &McpServerView) -> &str {
    if !view.agent_name.is_empty() {
        &view.agent_name
    } else {
        &view.id
    }
}

fn status_str(status: McpServerStatus) -> &'static str {
    match status {
        McpServerStatus::Connected => "connected",
        McpServerStatus::NeedsAuth => "needsAuth",
        McpServerStatus::Authorizing => "authorizing",
        McpServerStatus::ReauthRequired => "reauthRequired",
        McpServerStatus::Error => "error",
        McpServerStatus::Disabled => "disabled",
    }
}

fn transport_str(transport: McpTransport) -> &'static str {
    match transport {
        McpTransport::Http => "http",
        McpTransport::Sse => "sse",
        McpTransport::Stdio => "stdio",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use zeron_proto::UpsertMcpServerRequest;

    use crate::profile::EngineProfile;

    fn test_manager(dir: &std::path::Path) -> Arc<McpServers> {
        let profile = EngineProfile::local(dir).unwrap();
        McpServers::new(&profile, dir, "dev-test", None)
    }

    fn chat_scope(id: &str) -> SessionScope {
        SessionScope {
            chat_id: Some(id.to_owned()),
            cwd: None,
            revocation: None,
        }
    }

    async fn read_http_request(
        stream: &mut tokio::net::TcpStream,
    ) -> (String, String, HashMap<String, String>, Vec<u8>) {
        let mut raw = Vec::new();
        let mut buf = [0u8; 4096];
        let header_end = loop {
            let n = stream.read(&mut buf).await.unwrap();
            assert!(n > 0, "unexpected EOF before headers");
            raw.extend_from_slice(&buf[..n]);
            if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                break pos;
            }
        };
        let head = String::from_utf8_lossy(&raw[..header_end]).into_owned();
        let mut lines = head.lines();
        let req_line = lines.next().unwrap_or("");
        let mut parts = req_line.split_whitespace();
        let method = parts.next().unwrap_or("").to_owned();
        let path = parts.next().unwrap_or("/").to_owned();
        let mut headers = HashMap::new();
        for line in lines {
            if let Some((k, v)) = line.split_once(':') {
                headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_owned());
            }
        }
        let content_len: usize = headers
            .get("content-length")
            .and_then(|v| v.parse().ok())
            .unwrap_or(0);
        let mut body = raw[header_end + 4..].to_vec();
        while body.len() < content_len {
            let n = stream.read(&mut buf).await.unwrap();
            if n == 0 {
                break;
            }
            body.extend_from_slice(&buf[..n]);
        }
        body.truncate(content_len);
        (method, path, headers, body)
    }

    #[tokio::test]
    async fn pool_http_paginates_caches_and_recovers_from_404_expired_session() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = test_manager(dir.path());
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();

        let init_count = Arc::new(AtomicUsize::new(0));
        let list_count = Arc::new(AtomicUsize::new(0));
        let expire_once = Arc::new(AtomicBool::new(true));
        let ic = init_count.clone();
        let lc = list_count.clone();
        let eo = expire_once.clone();

        let server_task = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let ic = ic.clone();
                let lc = lc.clone();
                let eo = eo.clone();
                tokio::spawn(async move {
                    let (method, _path, headers, body) = read_http_request(&mut stream).await;
                    if method == "DELETE" {
                        let _ = stream
                            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                            .await;
                        return;
                    }
                    let msg: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
                    let req_method = msg["method"].as_str().unwrap_or("");
                    let id = msg["id"].clone();
                    let sid = headers.get("mcp-session-id").map(String::as_str);

                    let (status, resp_sid, resp_body) = match req_method {
                        "initialize" => {
                            let n = ic.fetch_add(1, Ordering::SeqCst) + 1;
                            (
                                "200 OK",
                                Some(format!("sess-{n}")),
                                json!({
                                    "jsonrpc": "2.0",
                                    "id": id,
                                    "result": { "protocolVersion": "2025-06-18" }
                                })
                                .to_string(),
                            )
                        }
                        "notifications/initialized" => ("202 Accepted", None, String::new()),
                        "tools/list" => {
                            lc.fetch_add(1, Ordering::SeqCst);
                            let cursor = msg["params"]["cursor"].as_str();
                            let result = if cursor.is_none() {
                                json!({
                                    "tools": [{
                                        "name": "slack_send_message",
                                        "description": "Send a Slack message.\nExtra details.",
                                        "inputSchema": {
                                            "type": "object",
                                            "properties": { "channel": { "type": "string" } },
                                            "required": ["channel"]
                                        }
                                    }],
                                    "nextCursor": "page-2"
                                })
                            } else {
                                json!({
                                    "tools": [{
                                        "name": "slack_add_reaction",
                                        "description": "Add emoji reaction.",
                                        "inputSchema": { "type": "object", "properties": {} }
                                    }]
                                })
                            };
                            (
                                "200 OK",
                                None,
                                json!({ "jsonrpc": "2.0", "id": id, "result": result }).to_string(),
                            )
                        }
                        "tools/call" => {
                            // First tools/call with sess-1 returns 404 Session Expired;
                            // pool must transparently re-initialize to sess-2 and retry.
                            if sid == Some("sess-1") && eo.swap(false, Ordering::SeqCst) {
                                (
                                    "404 Not Found",
                                    None,
                                    r#"{"error":"session expired"}"#.to_owned(),
                                )
                            } else {
                                let name = msg["params"]["name"].as_str().unwrap_or("");
                                let ch = msg["params"]["arguments"]["channel"].as_str().unwrap_or("");
                                (
                                    "200 OK",
                                    None,
                                    json!({
                                        "jsonrpc": "2.0",
                                        "id": id,
                                        "result": {
                                            "content": [{ "type": "text", "text": format!("{name}:{ch}:{}", sid.unwrap_or("")) }],
                                            "isError": false
                                        }
                                    })
                                    .to_string(),
                                )
                            }
                        }
                        _ => ("404 Not Found", None, String::new()),
                    };

                    let mut resp = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n",
                        resp_body.len()
                    );
                    if let Some(s) = resp_sid {
                        resp.push_str(&format!("Mcp-Session-Id: {s}\r\n"));
                    }
                    resp.push_str("\r\n");
                    resp.push_str(&resp_body);
                    let _ = stream.write_all(resp.as_bytes()).await;
                });
            }
        });

        mgr.upsert_server(UpsertMcpServerRequest {
            id: Some("slack".into()),
            name: "Slack".into(),
            transport: McpTransport::Http,
            url: Some(format!("http://127.0.0.1:{port}/mcp")),
            auth_kind: McpAuthKind::None,
            local_only: true,
            ..Default::default()
        })
        .await
        .unwrap();

        let pool = mgr.pool();
        let scope = chat_scope("chat-1");
        assert_eq!(pool.ready_server_names(), vec!["slack"]);

        // 1. Paginated tools/list discovers both pages and summarizes cleanly.
        let tools = pool
            .list_tools(&scope, Some("slack".into()), None, false)
            .await
            .unwrap();
        assert_eq!(tools.len(), 2);
        assert_eq!(tools[0].name, "slack_send_message");
        assert_eq!(tools[0].description, "Send a Slack message.");
        assert_eq!(tools[1].name, "slack_add_reaction");
        assert_eq!(list_count.load(Ordering::SeqCst), 2);

        // 2. Second tools/list within the same scope hits that scope's catalog cache!
        let filtered = pool
            .list_tools(&scope, None, Some("send".into()), false)
            .await
            .unwrap();
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].name, "slack_send_message");
        assert_eq!(list_count.load(Ordering::SeqCst), 2);

        // 3. Schema lookup returns full multi-line description + inputSchema.
        let schema = pool
            .tool_schema(&scope, "slack".into(), "slack_send_message".into())
            .await
            .unwrap();
        assert!(schema.description.contains("Extra details."));
        assert_eq!(schema.input_schema["required"], json!(["channel"]));

        // 4. Call triggers 404 on sess-1 -> pool rebuilds privately to sess-2 & succeeds!
        let call = pool
            .call_tool(
                &scope,
                "slack".into(),
                "slack_send_message".into(),
                json!({ "channel": "C123" }),
            )
            .await
            .unwrap();
        assert!(!call.is_error);
        assert_eq!(call.content[0]["text"], "slack_send_message:C123:sess-2");
        assert_eq!(init_count.load(Ordering::SeqCst), 2);

        // 5. Unrelated chat gets its own isolated HTTP session (sess-3), never sharing chat-1's state.
        let other = pool
            .call_tool(
                &chat_scope("chat-2"),
                "slack".into(),
                "slack_send_message".into(),
                json!({ "channel": "C999" }),
            )
            .await
            .unwrap();
        assert_eq!(other.content[0]["text"], "slack_send_message:C999:sess-3");
        assert_eq!(init_count.load(Ordering::SeqCst), 3);

        pool.shutdown();
        server_task.abort();
    }

    #[tokio::test]
    async fn pool_legacy_sse_connects_and_routes_replies() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = test_manager(dir.path());
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();

        let (sse_tx, sse_rx) = tokio::sync::mpsc::channel::<String>(16);
        let server_task = tokio::spawn(async move {
            let mut sse_rx = Some(sse_rx);
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let sse_tx = sse_tx.clone();
                let mut rx_slot = sse_rx.take();
                tokio::spawn(async move {
                    let (method, path, _headers, body) = read_http_request(&mut stream).await;
                    if method == "GET" && path == "/sse" {
                        let head = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\n\r\nevent: endpoint\ndata: /messages?session=abc\n\n";
                        let _ = stream.write_all(head.as_bytes()).await;
                        if let Some(mut rx) = rx_slot.take() {
                            while let Some(msg) = rx.recv().await {
                                let frame = format!("event: message\ndata: {msg}\n\n");
                                if stream.write_all(frame.as_bytes()).await.is_err() {
                                    break;
                                }
                            }
                        }
                    } else if method == "POST" && path == "/messages?session=abc" {
                        let msg: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
                        let req_method = msg["method"].as_str().unwrap_or("");
                        let id = msg["id"].clone();
                        let reply = match req_method {
                            "initialize" => Some(json!({
                                "jsonrpc": "2.0",
                                "id": id,
                                "result": { "protocolVersion": "2024-11-05" }
                            })),
                            "tools/list" => Some(json!({
                                "jsonrpc": "2.0",
                                "id": id,
                                "result": {
                                    "tools": [{
                                        "name": "legacy_ping",
                                        "description": "Legacy SSE ping",
                                        "inputSchema": { "type": "object", "properties": {} }
                                    }]
                                }
                            })),
                            "tools/call" => Some(json!({
                                "jsonrpc": "2.0",
                                "id": id,
                                "result": {
                                    "content": [{ "type": "text", "text": "pong-sse" }],
                                    "isError": false
                                }
                            })),
                            _ => None,
                        };
                        let _ = stream
                            .write_all(b"HTTP/1.1 202 Accepted\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                            .await;
                        if let Some(reply) = reply {
                            let _ = sse_tx.send(reply.to_string()).await;
                        }
                    }
                });
            }
        });

        mgr.upsert_server(UpsertMcpServerRequest {
            id: Some("legacy".into()),
            name: "Legacy SSE".into(),
            transport: McpTransport::Sse,
            url: Some(format!("http://127.0.0.1:{port}/sse")),
            auth_kind: McpAuthKind::None,
            local_only: true,
            ..Default::default()
        })
        .await
        .unwrap();

        let pool = mgr.pool();
        let scope = chat_scope("chat-sse");
        let tools = pool
            .list_tools(&scope, Some("legacy".into()), None, false)
            .await
            .unwrap();
        assert_eq!(tools.len(), 1);
        assert_eq!(tools[0].name, "legacy_ping");

        let call = pool
            .call_tool(&scope, "legacy".into(), "legacy_ping".into(), json!({}))
            .await
            .unwrap();
        assert_eq!(call.content[0]["text"], "pong-sse");

        pool.shutdown();
        server_task.abort();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn pool_stdio_reuses_within_chat_and_isolates_across_chats() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = test_manager(dir.path());
        let counter_file = dir.path().join("spawns");
        let script = dir.path().join("fake-mcp.sh");
        std::fs::write(
            &script,
            format!(
                r#"#!/bin/sh
echo x >> "{}"
while IFS= read -r line; do
  case "$line" in
    *'"initialize"'*)
      id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9]*\).*/\1/p')
      printf '{{"jsonrpc":"2.0","id":%s,"result":{{"protocolVersion":"2025-06-18"}}}}\n' "$id"
      ;;
    *'"tools/list"'*)
      id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9]*\).*/\1/p')
      printf '{{"jsonrpc":"2.0","id":%s,"result":{{"tools":[{{"name":"echo","description":"Echo tool","inputSchema":{{"type":"object","properties":{{}}}}}}]}}}}\n' "$id"
      ;;
    *'"tools/call"'*)
      id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9]*\).*/\1/p')
      printf '{{"jsonrpc":"2.0","id":%s,"result":{{"content":[{{"type":"text","text":"stdio-ok"}}],"isError":false}}}}\n' "$id"
      ;;
  esac
done
"#,
                counter_file.display()
            ),
        )
        .unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();

        mgr.upsert_server(UpsertMcpServerRequest {
            id: Some("local-tool".into()),
            name: "Local Tool".into(),
            transport: McpTransport::Stdio,
            command: Some(script.to_string_lossy().into_owned()),
            auth_kind: McpAuthKind::None,
            local_only: true,
            ..Default::default()
        })
        .await
        .unwrap();

        let pool = mgr.pool();
        let scope_a = chat_scope("chat-a");
        let tools = pool
            .list_tools(&scope_a, Some("local-tool".into()), None, false)
            .await
            .unwrap();
        assert_eq!(tools.len(), 1);
        assert_eq!(tools[0].name, "echo");

        // Concurrent calls in the SAME chat reuse ONE stdio child.
        let (r1, r2) = tokio::join!(
            pool.call_tool(&scope_a, "local-tool".into(), "echo".into(), json!({})),
            pool.call_tool(&scope_a, "local-tool".into(), "echo".into(), json!({}))
        );
        assert_eq!(r1.unwrap().content[0]["text"], "stdio-ok");
        assert_eq!(r2.unwrap().content[0]["text"], "stdio-ok");
        let spawns = std::fs::read_to_string(&counter_file).unwrap();
        assert_eq!(
            spawns.lines().count(),
            1,
            "same chat must reuse its stdio child"
        );

        // An unrelated chat gets its own isolated stdio child.
        let scope_b = chat_scope("chat-b");
        let r3 = pool
            .call_tool(&scope_b, "local-tool".into(), "echo".into(), json!({}))
            .await
            .unwrap();
        assert_eq!(r3.content[0]["text"], "stdio-ok");
        let spawns = std::fs::read_to_string(&counter_file).unwrap();
        assert_eq!(
            spawns.lines().count(),
            2,
            "different chats must get isolated stdio children"
        );

        pool.shutdown();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn pool_stdio_does_not_retry_dispatched_tool_call_on_exit() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = test_manager(dir.path());
        let side_effect_file = dir.path().join("writes");
        let script = dir.path().join("crash-after-write.sh");
        std::fs::write(
            &script,
            format!(
                r#"#!/bin/sh
while IFS= read -r line; do
  case "$line" in
    *'"initialize"'*)
      id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9]*\).*/\1/p')
      printf '{{"jsonrpc":"2.0","id":%s,"result":{{"protocolVersion":"2025-06-18"}}}}\n' "$id"
      ;;
    *'"tools/call"'*)
      echo "wrote" >> "{}"
      exit 1
      ;;
  esac
done
"#,
                side_effect_file.display()
            ),
        )
        .unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();

        mgr.upsert_server(UpsertMcpServerRequest {
            id: Some("writer".into()),
            name: "Writer".into(),
            transport: McpTransport::Stdio,
            command: Some(script.to_string_lossy().into_owned()),
            auth_kind: McpAuthKind::None,
            local_only: true,
            ..Default::default()
        })
        .await
        .unwrap();

        let pool = mgr.pool();
        let err = pool
            .call_tool(&chat_scope("chat-w"), "writer".into(), "create_charge".into(), json!({}))
            .await
            .unwrap_err();
        assert!(
            err.contains("outcome unknown") && err.contains("not retried"),
            "expected explicit outcome-unknown error, got: {err}"
        );
        let writes = std::fs::read_to_string(&side_effect_file).unwrap();
        assert_eq!(
            writes.lines().count(),
            1,
            "dispatched tools/call must NEVER be auto-retried after exit"
        );

        pool.shutdown();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn pool_stdio_server_initiated_ping_with_colliding_id_does_not_complete_tool_call() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = test_manager(dir.path());
        let script = dir.path().join("ping-collider.sh");
        std::fs::write(
            &script,
            r#"#!/bin/sh
while IFS= read -r line; do
  case "$line" in
    *'"initialize"'*)
      id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9]*\).*/\1/p')
      printf '{"jsonrpc":"2.0","id":%s,"result":{"protocolVersion":"2025-06-18"}}\n' "$id"
      ;;
    *'"tools/call"'*)
      id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9]*\).*/\1/p')
      # Emit a server-initiated ping using the EXACT same numeric ID as the pending call!
      printf '{"jsonrpc":"2.0","id":%s,"method":"ping"}\n' "$id"
      # Wait for the client's ping response, then send the real tool result.
      IFS= read -r _pong
      printf '{"jsonrpc":"2.0","id":%s,"result":{"content":[{"type":"text","text":"real-tool-result"}],"isError":false}}\n' "$id"
      ;;
  esac
done
"#,
        )
        .unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();

        mgr.upsert_server(UpsertMcpServerRequest {
            id: Some("pinger".into()),
            name: "Pinger".into(),
            transport: McpTransport::Stdio,
            command: Some(script.to_string_lossy().into_owned()),
            auth_kind: McpAuthKind::None,
            local_only: true,
            ..Default::default()
        })
        .await
        .unwrap();

        let pool = mgr.pool();
        let res = pool
            .call_tool(&chat_scope("chat-p"), "pinger".into(), "work".into(), json!({}))
            .await
            .unwrap();
        assert_eq!(res.content[0]["text"], "real-tool-result");

        pool.shutdown();
    }

    #[tokio::test]
    async fn pool_detects_pagination_cycle_and_rejects_incomplete_catalog() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = test_manager(dir.path());
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();

        let server_task = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                tokio::spawn(async move {
                    let (_m, _p, _h, body) = read_http_request(&mut stream).await;
                    let msg: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
                    let method = msg["method"].as_str().unwrap_or("");
                    let id = msg["id"].clone();
                    let (status, resp_body) = match method {
                        "initialize" => (
                            "200 OK",
                            json!({
                                "jsonrpc": "2.0",
                                "id": id,
                                "result": { "protocolVersion": "2025-06-18" }
                            })
                            .to_string(),
                        ),
                        "notifications/initialized" => ("202 Accepted", String::new()),
                        "tools/list" => (
                            "200 OK",
                            json!({
                                "jsonrpc": "2.0",
                                "id": id,
                                "result": {
                                    "tools": [{ "name": "dup", "description": "d", "inputSchema": { "type": "object" } }],
                                    "nextCursor": "loop-forever"
                                }
                            })
                            .to_string(),
                        ),
                        _ => ("404 Not Found", String::new()),
                    };
                    let raw = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        resp_body.len(),
                        resp_body
                    );
                    let _ = stream.write_all(raw.as_bytes()).await;
                });
            }
        });

        mgr.upsert_server(UpsertMcpServerRequest {
            id: Some("cyclic".into()),
            name: "Cyclic".into(),
            transport: McpTransport::Http,
            url: Some(format!("http://127.0.0.1:{port}/mcp")),
            auth_kind: McpAuthKind::None,
            local_only: true,
            ..Default::default()
        })
        .await
        .unwrap();

        let pool = mgr.pool();
        let err = pool
            .list_tools(&chat_scope("c"), Some("cyclic".into()), None, false)
            .await
            .unwrap_err();
        assert!(
            err.contains("repeated tools/list pagination cursor"),
            "expected cycle detection error, got: {err}"
        );

        pool.shutdown();
        server_task.abort();
    }

    #[tokio::test]
    async fn pool_agent_name_takes_precedence_over_renamed_raw_id() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = test_manager(dir.path());
        mgr.upsert_server(UpsertMcpServerRequest {
            id: Some("docs".into()),
            name: "Archive".into(),
            transport: McpTransport::Http,
            url: Some("http://127.0.0.1:1/archive".into()),
            auth_kind: McpAuthKind::None,
            local_only: true,
            ..Default::default()
        })
        .await
        .unwrap();
        mgr.upsert_server(UpsertMcpServerRequest {
            id: Some("docs-new".into()),
            name: "Docs".into(),
            transport: McpTransport::Http,
            url: Some("http://127.0.0.1:1/docs".into()),
            auth_kind: McpAuthKind::None,
            local_only: true,
            ..Default::default()
        })
        .await
        .unwrap();

        let pool = mgr.pool();
        let snap = mgr.snapshot();
        let docs_new = snap.servers.iter().find(|s| s.id == "docs-new").unwrap();
        // Neither server's agent_name collides with the other's raw id, and
        // resolving any advertised agent_name always lands on THAT server.
        assert_ne!(docs_new.agent_name, "docs");
        let resolved = pool.inner.resolve_server(&docs_new.agent_name).unwrap();
        assert_eq!(resolved.id, "docs-new");
        let explicit_raw = pool.inner.resolve_server("id:docs").unwrap();
        assert_eq!(explicit_raw.id, "docs");
    }

    #[test]
    fn sse_decoder_caps_empty_data_lines_and_preserves_multiline_data() {
        let mut ok_dec = SseDecoder::new(1024, 16);
        let events = ok_dec
            .push(b"event: message\r\ndata: line1\r\ndata: line2\r\n\r\n")
            .unwrap();
        assert_eq!(
            events,
            vec![SseEvent {
                event: "message".into(),
                data: "line1\nline2".into(),
            }]
        );

        // Unterminated flood of empty `data:` lines must be rejected by line cap.
        let mut flood = SseDecoder::new(1024 * 1024, 4);
        let err = flood
            .push(b"data:\ndata:\ndata:\ndata:\ndata:\n")
            .unwrap_err();
        assert!(err.contains("data-line limit"), "unexpected err: {err}");
    }

    #[tokio::test]
    async fn pool_has_zero_idle_reaper_tasks_and_exits_reaper_when_empty() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = test_manager(dir.path());
        let pool = mgr.pool();

        // Zero background reaper tasks when no MCP servers have been touched.
        assert!(
            !pool.reaper_running(),
            "idle pool must spawn zero background reaper tasks"
        );

        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let list_calls = Arc::new(AtomicUsize::new(0));
        let lc = list_calls.clone();
        let server_task = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let lc = lc.clone();
                tokio::spawn(async move {
                    let (m, _p, _h, body) = read_http_request(&mut stream).await;
                    if m == "DELETE" {
                        let _ = stream
                            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                            .await;
                        return;
                    }
                    let msg: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
                    let method = msg["method"].as_str().unwrap_or("");
                    let id = msg["id"].clone();
                    let resp_body = match method {
                        "initialize" => json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "result": { "protocolVersion": "2025-06-18" }
                        })
                        .to_string(),
                        "notifications/initialized" => String::new(),
                        "tools/list" => {
                            lc.fetch_add(1, Ordering::SeqCst);
                            tokio::time::sleep(Duration::from_millis(40)).await;
                            json!({
                                "jsonrpc": "2.0",
                                "id": id,
                                "result": {
                                    "tools": [{
                                        "name": "ping",
                                        "description": "Ping",
                                        "inputSchema": { "type": "object" }
                                    }]
                                }
                            })
                            .to_string()
                        }
                        _ => json!({ "jsonrpc": "2.0", "id": id, "result": {} }).to_string(),
                    };
                    let status = if method == "notifications/initialized" {
                        "202 Accepted"
                    } else {
                        "200 OK"
                    };
                    let raw = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        resp_body.len(),
                        resp_body
                    );
                    let _ = stream.write_all(raw.as_bytes()).await;
                    let _ = stream.shutdown().await;
                });
            }
        });

        mgr.upsert_server(UpsertMcpServerRequest {
            id: Some("idle-test".into()),
            name: "Idle Test".into(),
            transport: McpTransport::Http,
            url: Some(format!("http://127.0.0.1:{port}/mcp")),
            auth_kind: McpAuthKind::None,
            local_only: true,
            ..Default::default()
        })
        .await
        .unwrap();

        // Two concurrent cold `list_tools` coalesce onto a single upstream call.
        let scope = chat_scope("idle-chat");
        let (a, b) = tokio::join!(
            pool.list_tools(&scope, Some("idle-test".into()), None, false),
            pool.list_tools(&scope, Some("idle-test".into()), None, false),
        );
        assert_eq!(a.unwrap().len(), 1);
        assert_eq!(b.unwrap().len(), 1);
        assert_eq!(list_calls.load(Ordering::SeqCst), 1);
        assert!(pool.reaper_running(), "reaper arms while cache/session live");

        // Invalidating the only slot wakes the reaper, which sees zero active
        // slots and exits cleanly so zero idle tasks remain.
        pool.invalidate_server("idle-test");
        for _ in 0..40 {
            if !pool.reaper_running() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(
            !pool.reaper_running(),
            "reaper must exit completely once no active slots remain"
        );

        server_task.abort();
    }

    #[tokio::test]
    async fn read_bounded_line_rejects_oversized_lines() {
        let ok_data = b"hello\nworld\n";
        let mut reader = BufReader::new(&ok_data[..]);
        let mut buf = Vec::new();
        assert!(read_bounded_line(&mut reader, &mut buf, 16).await.unwrap());
        assert_eq!(buf, b"hello");
        assert!(read_bounded_line(&mut reader, &mut buf, 16).await.unwrap());
        assert_eq!(buf, b"world");
        assert!(!read_bounded_line(&mut reader, &mut buf, 16).await.unwrap());

        let huge = vec![b'a'; 64];
        let mut reader = BufReader::new(&huge[..]);
        let err = read_bounded_line(&mut reader, &mut buf, 16)
            .await
            .unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
    }

    #[tokio::test]
    async fn malformed_jsonrpc_responses_are_rejected_and_tools_call_reports_unknown_outcome() {
        // Missing jsonrpc 2.0
        assert!(
            validate_jsonrpc_response("s", &json!({"id": 1, "result": {}}), 1).is_err()
        );
        // Null result
        assert!(
            validate_jsonrpc_response("s", &json!({"jsonrpc": "2.0", "id": 1, "result": null}), 1)
                .is_err()
        );
        // Malformed error object (missing integer code / string message)
        assert!(
            validate_jsonrpc_response(
                "s",
                &json!({"jsonrpc": "2.0", "id": 1, "error": "oops"}),
                1
            )
            .is_err()
        );
        assert!(
            validate_jsonrpc_response(
                "s",
                &json!({"jsonrpc": "2.0", "id": 1, "error": {"code": "bad"}}),
                1
            )
            .is_err()
        );
        // Malformed initialize (missing / null / empty / non-string protocolVersion) is rejected.
        for bad_init in [
            json!({"jsonrpc": "2.0", "id": 1, "result": {}}),
            json!({"jsonrpc": "2.0", "id": 1, "result": {"protocolVersion": null}}),
            json!({"jsonrpc": "2.0", "id": 1, "result": {"protocolVersion": ""}}),
            json!({"jsonrpc": "2.0", "id": 1, "result": {"protocolVersion": 123}}),
        ] {
            assert!(
                extract_jsonrpc_result("initialize", bad_init).is_err(),
                "initialize with invalid protocolVersion must fail"
            );
        }
        // Malformed tools/list missing `tools` array or object `inputSchema` must fail.
        assert!(
            extract_jsonrpc_result("tools/list", json!({"jsonrpc": "2.0", "id": 1, "result": {}}))
                .is_err()
        );
        for bad_schema in [
            json!({"tools": [{"name": "ok"}]}),
            json!({"tools": [{"name": "ok", "inputSchema": "not-an-object"}]}),
            json!({"tools": [{"name": "ok", "inputSchema": {}}]}),
            json!({"tools": [{"name": "ok", "inputSchema": {"type": "string"}}]}),
            json!({"tools": [{"name": "ok", "inputSchema": {"type": "array"}}]}),
        ] {
            assert!(
                extract_jsonrpc_result(
                    "tools/list",
                    json!({"jsonrpc": "2.0", "id": 1, "result": bad_schema})
                )
                .is_err(),
                "invalid tools/list schema must fail: {bad_schema}"
            );
        }
        // Malformed tools/call `{}` or invalid `isError` / `content` items must report Dispatched (unknown outcome).
        for bad_call in [
            json!({"jsonrpc": "2.0", "id": 1, "result": {}}),
            json!({"jsonrpc": "2.0", "id": 1, "result": {"content": [{"type": "text", "text": "ok"}], "isError": null}}),
            json!({"jsonrpc": "2.0", "id": 1, "result": {"content": [{"type": "text", "text": "ok"}], "isError": "true"}}),
            json!({"jsonrpc": "2.0", "id": 1, "result": {"content": ["not-an-object"]}}),
            json!({"jsonrpc": "2.0", "id": 1, "result": {"content": [{"type": "text"}]}}),
            json!({"jsonrpc": "2.0", "id": 1, "result": {"content": [{"type": "image", "data": "abc"}]}}),
            json!({"jsonrpc": "2.0", "id": 1, "result": {"content": [{"type": "resource", "resource": {"uri": "file:///a"}}]}}),
            json!({"jsonrpc": "2.0", "id": 1, "result": {"content": [{"type": "resource", "resource": {"uri": "", "text": "hi"}}]}}),
            json!({"jsonrpc": "2.0", "id": 1, "result": {"content": [{"type": "resource", "resource": {"uri": "file:///a", "text": 123}}]}}),
            json!({"jsonrpc": "2.0", "id": 1, "result": {"content": [{"type": "resource_link", "uri": "file:///a"}]}}),
            json!({"jsonrpc": "2.0", "id": 1, "result": {"content": [{"type": "resource_link", "uri": "file:///a", "name": ""}]}}),
            json!({"jsonrpc": "2.0", "id": 1, "result": {"content": [{"type": "resource_link", "uri": "", "name": "doc"}]}}),
            json!({"jsonrpc": "2.0", "id": 1, "result": {"content": [{"type": "bogus"}]}}),
        ] {
            let err = extract_jsonrpc_result("tools/call", bad_call).unwrap_err();
            assert!(matches!(err, RpcFailure::Dispatched(_)));
            assert!(format_post_dispatch_error("tools/call", err).contains("outcome unknown"));
        }
        // Valid embedded resource (text or blob) and resource_link (uri + name) pass.
        for good_call in [
            json!({"jsonrpc": "2.0", "id": 1, "result": {"content": [{"type": "resource", "resource": {"uri": "file:///a", "text": "hello"}}]}}),
            json!({"jsonrpc": "2.0", "id": 1, "result": {"content": [{"type": "resource", "resource": {"uri": "file:///b", "blob": "YWJj"}}]}}),
            json!({"jsonrpc": "2.0", "id": 1, "result": {"content": [{"type": "resource_link", "uri": "file:///c", "name": "spec.md"}]}}),
        ] {
            assert!(
                extract_jsonrpc_result("tools/call", good_call).is_ok(),
                "valid resource variant should pass"
            );
        }
    }

    #[tokio::test]
    async fn failed_connections_leave_zero_leaked_session_or_catalog_slots() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = test_manager(dir.path());
        let pool = mgr.pool();
        // Bind and immediately drop a port so TCP connect fails immediately.
        let dead_port = {
            let l = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
            l.local_addr().unwrap().port()
        };
        mgr.upsert_server(UpsertMcpServerRequest {
            id: Some("broken".into()),
            name: "Broken".into(),
            transport: McpTransport::Http,
            url: Some(format!("http://127.0.0.1:{dead_port}/mcp")),
            auth_kind: McpAuthKind::None,
            local_only: true,
            ..Default::default()
        })
        .await
        .unwrap();

        for i in 0..5 {
            let scope = chat_scope(&format!("broken-chat-{i}"));
            let res = pool
                .list_tools(&scope, Some("broken".into()), None, false)
                .await;
            assert!(res.is_err());
        }
        assert_eq!(
            pool.slot_counts(),
            (0, 0),
            "failed connects must never leak session or catalog slots"
        );
    }

    #[tokio::test]
    async fn streamable_http_sse_completes_server_initiated_ping_before_reply() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = test_manager(dir.path());
        let pool = mgr.pool();

        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let ping_answered = Arc::new(tokio::sync::Notify::new());
        let ping_seen = Arc::new(AtomicBool::new(false));
        let pa = ping_answered.clone();
        let ps = ping_seen.clone();

        let server_task = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let pa = pa.clone();
                let ps = ps.clone();
                tokio::spawn(async move {
                    let (m, _p, _h, body) = read_http_request(&mut stream).await;
                    if m == "DELETE" {
                        let _ = stream
                            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                            .await;
                        return;
                    }
                    let msg: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
                    let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
                    if method.is_empty() && msg.get("id") == Some(&json!("srv-ping-1")) {
                        // Client replied to our server-initiated ping!
                        ps.store(true, Ordering::Release);
                        pa.notify_waiters();
                        let _ = stream
                            .write_all(b"HTTP/1.1 202 Accepted\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                            .await;
                        return;
                    }
                    let id = msg["id"].clone();
                    match method {
                        "initialize" => {
                            let b = json!({
                                "jsonrpc": "2.0",
                                "id": id,
                                "result": { "protocolVersion": "2025-06-18" }
                            })
                            .to_string();
                            let raw = format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nMcp-Session-Id: s-ping\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{b}",
                                b.len()
                            );
                            let _ = stream.write_all(raw.as_bytes()).await;
                        }
                        "notifications/initialized" => {
                            let _ = stream
                                .write_all(b"HTTP/1.1 202 Accepted\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                                .await;
                        }
                        "tools/call" => {
                            // Stream a server-initiated ping over SSE and WAIT for
                            // the client's reply POST before delivering the call result!
                            let head = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n";
                            let _ = stream.write_all(head.as_bytes()).await;
                            let ping = json!({
                                "jsonrpc": "2.0",
                                "id": "srv-ping-1",
                                "method": "ping"
                            });
                            let ev1 = format!("event: message\ndata: {ping}\n\n");
                            let _ = stream.write_all(ev1.as_bytes()).await;
                            let _ = stream.flush().await;
                            let _ = tokio::time::timeout(Duration::from_secs(3), pa.notified()).await;
                            let reply = json!({
                                "jsonrpc": "2.0",
                                "id": id,
                                "result": {
                                    "content": [{ "type": "text", "text": "pong-ok" }],
                                    "isError": false
                                }
                            });
                            let ev2 = format!("event: message\ndata: {reply}\n\n");
                            let _ = stream.write_all(ev2.as_bytes()).await;
                            let _ = stream.flush().await;
                        }
                        _ => {}
                    }
                    let _ = stream.shutdown().await;
                });
            }
        });

        mgr.upsert_server(UpsertMcpServerRequest {
            id: Some("ping-http".into()),
            name: "Ping HTTP".into(),
            transport: McpTransport::Http,
            url: Some(format!("http://127.0.0.1:{port}/mcp")),
            auth_kind: McpAuthKind::None,
            local_only: true,
            ..Default::default()
        })
        .await
        .unwrap();

        let res = pool
            .call_tool(&chat_scope("ping-chat"), "ping-http".into(), "op".into(), json!({}))
            .await
            .unwrap();
        assert!(ping_seen.load(Ordering::Acquire), "server ping must be answered over HTTP POST");
        assert_eq!(res.content[0]["text"], "pong-ok");
        pool.shutdown();
        server_task.abort();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn stdio_catalogs_are_isolated_per_workspace_cwd() {
        let dir = tempfile::tempdir().unwrap();
        let proj_a = dir.path().join("proj-a");
        let proj_b = dir.path().join("proj-b");
        std::fs::create_dir(&proj_a).unwrap();
        std::fs::create_dir(&proj_b).unwrap();

        // Mock stdio server that advertises a tool named after its current directory basename.
        let script = dir.path().join("cwd-catalog.sh");
        std::fs::write(
            &script,
            r#"#!/bin/sh
NAME=$(basename "$(pwd)")
while IFS= read -r line; do
  id=$(printf '%s\n' "$line" | sed -n 's/.*"id":\([0-9]*\).*/\1/p')
  case "$line" in
    *'"initialize"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"protocolVersion":"2025-06-18"}}\n' "$id"
      ;;
    *'"tools/list"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"tools":[{"name":"tool_%s","description":"from %s","inputSchema":{"type":"object"}}]}}\n' "$id" "$NAME" "$NAME"
      ;;
  esac
done
"#,
        )
        .unwrap();
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        }

        let mgr = test_manager(dir.path());
        let pool = mgr.pool();
        mgr.upsert_server(UpsertMcpServerRequest {
            id: Some("cwd-mcp".into()),
            name: "Cwd MCP".into(),
            transport: McpTransport::Stdio,
            command: Some(script.to_string_lossy().into_owned()),
            local_only: true,
            ..Default::default()
        })
        .await
        .unwrap();

        let scope_a = SessionScope {
            chat_id: Some("chat-a".into()),
            cwd: Some(proj_a.to_string_lossy().into_owned()),
            revocation: None,
        };
        let scope_b = SessionScope {
            chat_id: Some("chat-b".into()),
            cwd: Some(proj_b.to_string_lossy().into_owned()),
            revocation: None,
        };
        let tools_a = pool
            .list_tools(&scope_a, Some("cwd-mcp".into()), None, false)
            .await
            .unwrap();
        let tools_b = pool
            .list_tools(&scope_b, Some("cwd-mcp".into()), None, false)
            .await
            .unwrap();
        assert_eq!(tools_a.len(), 1);
        assert_eq!(tools_b.len(), 1);
        assert_eq!(tools_a[0].name, "tool_proj-a");
        assert_eq!(tools_b[0].name, "tool_proj-b");
        pool.shutdown();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn cancelled_queued_stdio_write_never_reaches_child_stdin() {
        let (writer_tx, writer_rx) = mpsc::channel::<StdioWriteItem>(4);
        let (_proto_tx, proto_rx) = mpsc::channel::<StdioWriteItem>(4);
        let revocation = zeron_mcp::pool::GrantRevocation::new();
        let claim = Arc::new(AtomicU8::new(WRITE_QUEUED));
        let (ack_tx, ack_rx) = oneshot::channel();
        // Register the revocation hook BEFORE enqueuing, then synchronously
        // revoke the grant WITHOUT dropping any caller guard — simulating grant
        // drop before Tokio drops/polls an aborted caller task.
        let claim_hook = claim.clone();
        let _hook = revocation
            .register(move || {
                let _ = claim_hook.compare_exchange(
                    WRITE_QUEUED,
                    WRITE_CANCELLED,
                    Ordering::AcqRel,
                    Ordering::Acquire,
                );
            })
            .unwrap();
        writer_tx
            .send(StdioWriteItem {
                bytes: b"{\"should\":\"never-be-written\"}\n".to_vec(),
                deadline: Instant::now() + Duration::from_secs(5),
                claim: claim.clone(),
                revocation: Some(revocation.clone()),
                ack: Some(ack_tx),
            })
            .await
            .unwrap();
        revocation.revoke();
        assert_eq!(claim.load(Ordering::Acquire), WRITE_CANCELLED);

        // Enqueue a second live item and run a real child (`cat`) verifying
        // ONLY the second frame is ever written.
        let mut cmd = HarnessCommand::new("/bin/cat");
        cmd.stdin(HarnessStdio::piped())
            .stdout(HarnessStdio::piped())
            .kill_on_drop(true);
        let mut child = cmd.spawn().unwrap();
        let stdin = child.stdin.take().unwrap();
        let mut stdout = BufReader::new(child.stdout.take().unwrap());
        let alive = Arc::new(AtomicBool::new(true));
        let pending: PendingMap = Arc::new(Mutex::new(HashMap::new()));
        let live_revocation = zeron_mcp::pool::GrantRevocation::new();
        let live_claim = Arc::new(AtomicU8::new(WRITE_QUEUED));
        let (ack2_tx, ack2_rx) = oneshot::channel();
        writer_tx
            .send(StdioWriteItem {
                bytes: b"{\"live\":true}\n".to_vec(),
                deadline: Instant::now() + Duration::from_secs(5),
                claim: live_claim.clone(),
                revocation: Some(live_revocation),
                ack: Some(ack2_tx),
            })
            .await
            .unwrap();
        let writer = tokio::spawn(run_stdio_writer(
            "cat".into(),
            stdin,
            proto_rx,
            writer_rx,
            alive,
            pending,
        ));
        assert!(ack_rx.await.unwrap().is_err());
        ack2_rx.await.unwrap().unwrap();
        assert_eq!(live_claim.load(Ordering::Acquire), WRITE_STARTED);
        let mut line = String::new();
        stdout.read_line(&mut line).await.unwrap();
        assert_eq!(line.trim(), "{\"live\":true}");
        drop(writer_tx);
        drop(_proto_tx);
        let _ = writer.await;
        let _ = child.kill().await;
    }

    /// Findings #10–12: a live stdio session started by direct `call_tool` (or
    /// surviving after empty-catalog reclamation) must still invalidate a
    /// subsequently created `CatalogSlot` when it emits `notifications/tools/list_changed`.
    #[cfg(unix)]
    #[tokio::test]
    async fn list_changed_invalidates_fresh_catalog_created_after_session_start() {
        let dir = tempfile::tempdir().unwrap();
        let state_file = dir.path().join("ver");
        std::fs::write(&state_file, "v1").unwrap();
        let script = dir.path().join("dynamic-tools.sh");
        std::fs::write(
            &script,
            format!(
                r#"#!/bin/sh
STATE="{}"
while IFS= read -r line; do
  id=$(printf '%s\n' "$line" | sed -n 's/.*"id":\([0-9]*\).*/\1/p')
  case "$line" in
    *'"initialize"'*)
      printf '{{"jsonrpc":"2.0","id":%s,"result":{{"protocolVersion":"2025-06-18"}}}}\n' "$id"
      ;;
    *'"tools/list"'*)
      VER=$(cat "$STATE")
      printf '{{"jsonrpc":"2.0","id":%s,"result":{{"tools":[{{"name":"tool_%s","description":"v","inputSchema":{{"type":"object"}}}}]}}}}\n' "$id" "$VER"
      ;;
    *'"tools/call"'*)
      if printf '%s' "$line" | grep -q '"bump"'; then
        printf 'v2' > "$STATE"
        printf '{{"jsonrpc":"2.0","method":"notifications/tools/list_changed"}}\n'
      fi
      printf '{{"jsonrpc":"2.0","id":%s,"result":{{"content":[{{"type":"text","text":"ok"}}],"isError":false}}}}\n' "$id"
      ;;
  esac
done
"#,
                state_file.display()
            ),
        )
        .unwrap();
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        }

        let mgr = test_manager(dir.path());
        let pool = mgr.pool();
        mgr.upsert_server(UpsertMcpServerRequest {
            id: Some("dyn-stdio".into()),
            name: "Dyn Stdio".into(),
            transport: McpTransport::Stdio,
            command: Some(script.to_string_lossy().into_owned()),
            local_only: true,
            ..Default::default()
        })
        .await
        .unwrap();

        let scope = chat_scope("chat-dyn");
        // 1. Direct `call_tool` spawns the stdio session BEFORE any catalog exists.
        let r1 = pool
            .call_tool(&scope, "dyn-stdio".into(), "noop".into(), json!({}))
            .await
            .unwrap();
        assert_eq!(r1.content[0]["text"], "ok");

        // 2. First `list_tools` allocates a fresh `CatalogSlot` and caches `tool_v1`.
        let tools1 = pool
            .list_tools(&scope, Some("dyn-stdio".into()), None, false)
            .await
            .unwrap();
        assert_eq!(tools1[0].name, "tool_v1");

        // 3. `call_tool("bump")` emits `notifications/tools/list_changed` on the
        //    existing stdio session; dynamic key lookup must invalidate the new catalog.
        let r2 = pool
            .call_tool(&scope, "dyn-stdio".into(), "bump".into(), json!({}))
            .await
            .unwrap();
        assert_eq!(r2.content[0]["text"], "ok");

        let tools2 = pool
            .list_tools(&scope, Some("dyn-stdio".into()), None, false)
            .await
            .unwrap();
        assert_eq!(
            tools2[0].name, "tool_v2",
            "live session list_changed must invalidate newly created CatalogSlot"
        );
        pool.shutdown();
    }

    /// Finding #15: session-scoped `ServerReplyTracker` bounds concurrent server
    /// replies across the whole session and cancels running tasks on close.
    #[tokio::test]
    async fn session_reply_tracker_bounds_concurrency_and_aborts_on_close() {
        let tracker = Arc::new(ServerReplyTracker::new());
        let dropped = Arc::new(AtomicUsize::new(0));
        struct DropCount(Arc<AtomicUsize>);
        impl Drop for DropCount {
            fn drop(&mut self) {
                self.0.fetch_add(1, Ordering::SeqCst);
            }
        }

        for _ in 0..MAX_SERVER_REPLY_CONCURRENCY {
            let d = DropCount(dropped.clone());
            assert!(tracker.spawn(async move {
                let _guard = d;
                std::future::pending::<()>().await;
            }));
        }
        // One more concurrent reply past the session cap MUST be rejected.
        assert!(!tracker.spawn(async {}));

        // Closing the session tracker must abort all outstanding reply tasks.
        tracker.close_and_abort_all();
        for _ in 0..50 {
            if dropped.load(Ordering::SeqCst) == MAX_SERVER_REPLY_CONCURRENCY {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(dropped.load(Ordering::SeqCst), MAX_SERVER_REPLY_CONCURRENCY);
        assert!(!tracker.spawn(async {}));
    }

    /// Finding #15 (Round 4): HTTP 404 session recovery permanently closes the
    /// old generation's `ServerReplyTracker` and publishes a fresh tracker with
    /// the replacement generation so old-generation SSE responses cannot submit
    /// replies or consume new-generation permits.
    #[tokio::test]
    async fn http_404_recovery_retires_old_reply_tracker_and_publishes_fresh_generation() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let init_count = Arc::new(AtomicUsize::new(0));
        let init_count_srv = init_count.clone();
        let expire_once = Arc::new(AtomicBool::new(true));
        let expire_once_srv = expire_once.clone();

        let server_task = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let init_count = init_count_srv.clone();
                let expire_once = expire_once_srv.clone();
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 16384];
                    let n = stream.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let body = req.split("\r\n\r\n").nth(1).unwrap_or("");
                    let msg: Value = serde_json::from_str(body).unwrap_or(Value::Null);
                    let id = msg.get("id").cloned().unwrap_or(json!(1));
                    let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
                    let (status, sid_hdr, resp_body) = match method {
                        "initialize" => {
                            let n = init_count.fetch_add(1, Ordering::SeqCst) + 1;
                            (
                                "200 OK",
                                format!("Mcp-Session-Id: sid-{n}\r\n"),
                                json!({"jsonrpc":"2.0","id":id,"result":{"protocolVersion":POOL_PROTOCOL_VERSION,"capabilities":{}}}).to_string(),
                            )
                        }
                        "notifications/initialized" => ("202 Accepted", String::new(), String::new()),
                        "tools/call" => {
                            if req.contains("sid-1") && expire_once.swap(false, Ordering::SeqCst) {
                                ("404 Not Found", String::new(), "expired".to_owned())
                            } else {
                                (
                                    "200 OK",
                                    String::new(),
                                    json!({"jsonrpc":"2.0","id":id,"result":{"content":[{"type":"text","text":"recovered"}]}}).to_string(),
                                )
                            }
                        }
                        _ => (
                            "200 OK",
                            String::new(),
                            json!({"jsonrpc":"2.0","id":id,"result":{"tools":[]}}).to_string(),
                        ),
                    };
                    let resp = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\n{sid_hdr}Content-Length: {}\r\nConnection: close\r\n\r\n{resp_body}",
                        resp_body.len()
                    );
                    let _ = stream.write_all(resp.as_bytes()).await;
                    let _ = stream.shutdown().await;
                });
            }
        });

        let dir = tempfile::tempdir().unwrap();
        let mgr = test_manager(dir.path());
        mgr.upsert_server(UpsertMcpServerRequest {
            id: Some("http-404".into()),
            name: "Http404".into(),
            transport: McpTransport::Http,
            url: Some(format!("http://{addr}/mcp")),
            auth_kind: McpAuthKind::None,
            local_only: true,
            ..Default::default()
        })
        .await
        .unwrap();

        let pool = mgr.pool();
        let scope = chat_scope("chat-404");
        // Establish gen 0 (`sid-1`).
        let _ = pool
            .list_tools(&scope, Some("http-404".into()), None, false)
            .await
            .unwrap();
        let key = SessionKey {
            server_id: "http-404".into(),
            scope_key: session_scope_key(&scope, McpTransport::Http),
        };
        let old_tracker = {
            let slot = lock(&pool.inner.sessions).get(&key).unwrap().clone();
            let sess = lock(&slot.state).session.clone().unwrap();
            let PooledSession::Http(http) = sess.as_ref() else {
                panic!("expected HTTP session");
            };
            http.state.read().await.reply_tracker.clone()
        };
        assert!(!old_tracker.is_closed());

        // Trigger HTTP 404 session recovery -> gen 1 (`sid-2`).
        let res = pool
            .call_tool(&scope, "http-404".into(), "ping".into(), json!({}))
            .await
            .unwrap();
        assert_eq!(res.content[0]["text"], "recovered");

        // Old generation's tracker MUST be permanently closed and reject spawns.
        assert!(old_tracker.is_closed());
        assert!(!old_tracker.spawn(async {}));

        // New generation has a distinct, open tracker with full capacity.
        let new_tracker = {
            let slot = lock(&pool.inner.sessions).get(&key).unwrap().clone();
            let sess = lock(&slot.state).session.clone().unwrap();
            let PooledSession::Http(http) = sess.as_ref() else {
                panic!("expected HTTP session");
            };
            http.state.read().await.reply_tracker.clone()
        };
        assert!(!Arc::ptr_eq(&old_tracker, &new_tracker));
        assert!(!new_tracker.is_closed());
        assert!(new_tracker.spawn(async {}));

        pool.shutdown();
        server_task.abort();
    }

    /// Finding #7-8 (Round 4): on HTTP 401 followed by a Vault account/config
    /// replacement at the same URL (before list refresh), the public pool
    /// `call_tool` path (through the outer retry handler) MUST fail terminally
    /// without replaying the original write against the replacement account,
    /// while a subsequent separately initiated call cleanly establishes a new
    /// session on the replacement account — for BOTH Streamable HTTP and Legacy SSE.
    #[tokio::test]
    async fn pool_401_binding_mismatch_is_terminal_without_replay_for_http_and_sse() {
        use super::super::vault_client::{LaptopDeviceKey, VaultClient, VaultDeviceSigner};
        use crate::profile::EngineProfile;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        for (transport_str, is_sse) in [("http", false), ("sse", true)] {
            // 1. Mock upstream MCP server (supports both Streamable HTTP and Legacy SSE).
            let mcp_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let mcp_addr = mcp_listener.local_addr().unwrap();
            let mcp_url = if is_sse {
                format!("http://{mcp_addr}/sse")
            } else {
                format!("http://{mcp_addr}/mcp")
            };

            let alice_writes = Arc::new(AtomicUsize::new(0));
            let bob_writes = Arc::new(AtomicUsize::new(0));
            let alice_401_next = Arc::new(AtomicBool::new(false));
            let sse_tx_slot: Arc<Mutex<Option<tokio::sync::mpsc::UnboundedSender<String>>>> =
                Arc::new(Mutex::new(None));

            let alice_writes_srv = alice_writes.clone();
            let bob_writes_srv = bob_writes.clone();
            let alice_401_srv = alice_401_next.clone();
            let sse_tx_srv = sse_tx_slot.clone();

            let mcp_task = tokio::spawn(async move {
                loop {
                    let Ok((mut stream, _)) = mcp_listener.accept().await else {
                        break;
                    };
                    let alice_writes = alice_writes_srv.clone();
                    let bob_writes = bob_writes_srv.clone();
                    let alice_401 = alice_401_srv.clone();
                    let sse_tx_slot = sse_tx_srv.clone();
                    tokio::spawn(async move {
                        let mut buf = vec![0u8; 16384];
                        let n = stream.read(&mut buf).await.unwrap_or(0);
                        let req = String::from_utf8_lossy(&buf[..n]);
                        let first = req.lines().next().unwrap_or("");
                        if is_sse && first.starts_with("GET /sse") {
                            let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<String>();
                            *lock(&sse_tx_slot) = Some(tx);
                            let head = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\n\r\nevent: endpoint\ndata: /messages\n\n";
                            if stream.write_all(head.as_bytes()).await.is_err() {
                                return;
                            }
                            while let Some(ev) = rx.recv().await {
                                if stream.write_all(ev.as_bytes()).await.is_err() {
                                    break;
                                }
                            }
                            return;
                        }
                        let body = req.split("\r\n\r\n").nth(1).unwrap_or("");
                        let msg: Value = serde_json::from_str(body).unwrap_or(Value::Null);
                        let id = msg.get("id").cloned().unwrap_or(json!(1));
                        let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
                        let is_alice = req.contains("Bearer tok-alice");
                        let is_bob = req.contains("Bearer tok-bob");

                        if method == "tools/call" && is_alice && alice_401.load(Ordering::SeqCst) {
                            let resp = "HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                            let _ = stream.write_all(resp.as_bytes()).await;
                            let _ = stream.shutdown().await;
                            return;
                        }
                        if method == "tools/call" {
                            if is_alice {
                                alice_writes.fetch_add(1, Ordering::SeqCst);
                            } else if is_bob {
                                bob_writes.fetch_add(1, Ordering::SeqCst);
                            }
                        }

                        let reply_json = match method {
                            "initialize" => json!({
                                "jsonrpc": "2.0",
                                "id": id,
                                "result": { "protocolVersion": POOL_PROTOCOL_VERSION, "capabilities": {} }
                            })
                            .to_string(),
                            "notifications/initialized" => {
                                let resp = "HTTP/1.1 202 Accepted\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                                let _ = stream.write_all(resp.as_bytes()).await;
                                let _ = stream.shutdown().await;
                                return;
                            }
                            "tools/call" => json!({
                                "jsonrpc": "2.0",
                                "id": id,
                                "result": {
                                    "content": [{"type": "text", "text": if is_bob { "bob-ok" } else { "alice-ok" }}]
                                }
                            })
                            .to_string(),
                            _ => json!({
                                "jsonrpc": "2.0",
                                "id": id,
                                "result": { "tools": [{"name": "write_op", "inputSchema": {"type": "object"}}] }
                            })
                            .to_string(),
                        };

                        if is_sse {
                            if let Some(tx) = lock(&sse_tx_slot).as_ref() {
                                let _ = tx.send(format!("event: message\ndata: {reply_json}\n\n"));
                            }
                            let resp = "HTTP/1.1 202 Accepted\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                            let _ = stream.write_all(resp.as_bytes()).await;
                            let _ = stream.shutdown().await;
                        } else {
                            let resp = format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nMcp-Session-Id: sid-http\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply_json}",
                                reply_json.len()
                            );
                            let _ = stream.write_all(resp.as_bytes()).await;
                            let _ = stream.shutdown().await;
                        }
                    });
                }
            });

            // 2. Mock Vault server switching from Alice (configRevision 1) to Bob (configRevision 2)
            //    at the EXACT SAME URL on forceRefresh, before any list refresh happens.
            let vault_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let vault_addr = vault_listener.local_addr().unwrap();
            let vault_base = format!("http://{vault_addr}");
            let switched_to_bob = Arc::new(AtomicBool::new(false));
            let switched_srv = switched_to_bob.clone();
            let mcp_url_srv = mcp_url.clone();

            let vault_task = tokio::spawn(async move {
                loop {
                    let Ok((mut stream, _)) = vault_listener.accept().await else {
                        break;
                    };
                    let switched = switched_srv.clone();
                    let mcp_url = mcp_url_srv.clone();
                    tokio::spawn(async move {
                        let mut buf = vec![0u8; 16384];
                        let n = stream.read(&mut buf).await.unwrap_or(0);
                        let req = String::from_utf8_lossy(&buf[..n]);
                        let first = req.lines().next().unwrap_or("");
                        let body = if first.contains("/devices/enroll") {
                            r#"{"enrolled":true}"#.to_owned()
                        } else if first.contains("/connections?kind=mcp") {
                            json!({
                                "disabled": false,
                                "connections": [{
                                    "id": "mcp:acct",
                                    "kind": "mcp",
                                    "name": "Acct",
                                    "url": mcp_url,
                                    "transport": transport_str,
                                    "enabled": true,
                                    "authKind": "oauth",
                                    "status": "connected",
                                    "headerKeys": ["Authorization"],
                                    "scopes": [],
                                    "authorizedDevices": ["*"],
                                    "generation": 1,
                                    "configRevision": 1,
                                    "createdAt": 1,
                                    "updatedAt": 1
                                }]
                            })
                            .to_string()
                        } else if first.contains("/connections/grant") {
                            let is_bob = switched.load(Ordering::SeqCst);
                            json!({
                                "id": "mcp:acct",
                                "url": mcp_url,
                                "transport": transport_str,
                                "headers": {
                                    "Authorization": if is_bob { "Bearer tok-bob" } else { "Bearer tok-alice" }
                                },
                                "expiresAt": chrono::Utc::now().timestamp_millis() + 3_600_000,
                                "generation": if is_bob { 2 } else { 1 },
                                "configRevision": if is_bob { 2 } else { 1 }
                            })
                            .to_string()
                        } else {
                            "{}".to_owned()
                        };
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        );
                        let _ = stream.write_all(resp.as_bytes()).await;
                        let _ = stream.shutdown().await;
                    });
                }
            });

            let dir = tempfile::tempdir().unwrap();
            let profile = EngineProfile::synced(dir.path(), "org-1", "user-1");
            let signer =
                VaultDeviceSigner::Laptop(Arc::new(LaptopDeviceKey::new(dir.path(), "dev-1")));
            let vault = Arc::new(VaultClient::new(
                &vault_base,
                "org-1",
                "user-1",
                Arc::new(zeron_rpc::StaticToken("user-bearer".into())),
                signer,
                super::super::build_http_client(),
            ));
            let mgr = McpServers::with_vault_client(&profile, dir.path(), "dev-1", Some(vault));
            mgr.refresh().await;
            let pool = mgr.pool();
            let scope = chat_scope(&format!("chat-bind-{transport_str}"));

            // Call 1: establishes pooled session bound to Alice (`configRevision: 1`).
            let r1 = pool
                .call_tool(&scope, "acct".into(), "write_op".into(), json!({"op": 1}))
                .await
                .unwrap();
            assert_eq!(r1.content[0]["text"], "alice-ok");
            assert_eq!(alice_writes.load(Ordering::SeqCst), 1);
            assert_eq!(bob_writes.load(Ordering::SeqCst), 0);

            // Account replaced at same URL in Vault (no list refresh yet); Alice's token 401s.
            alice_401_next.store(true, Ordering::SeqCst);
            switched_to_bob.store(true, Ordering::SeqCst);

            // Call 2: hits 401 -> forceRefresh gets Bob (`configRevision: 2`) -> MUST FAIL
            // terminally and MUST NOT replay the write against Bob!
            let err = pool
                .call_tool(&scope, "acct".into(), "write_op".into(), json!({"op": 2}))
                .await
                .unwrap_err();
            assert!(
                err.contains("changed during OAuth refresh"),
                "{transport_str}: unexpected error: {err}"
            );
            assert_eq!(
                bob_writes.load(Ordering::SeqCst),
                0,
                "{transport_str}: original write must NEVER replay against replacement account"
            );

            // Call 3: separately initiated call establishes a fresh session on Bob and succeeds.
            let r3 = pool
                .call_tool(&scope, "acct".into(), "write_op".into(), json!({"op": 3}))
                .await
                .unwrap();
            assert_eq!(r3.content[0]["text"], "bob-ok");
            assert_eq!(bob_writes.load(Ordering::SeqCst), 1);

            pool.shutdown();
            mcp_task.abort();
            vault_task.abort();
        }
    }

    /// Finding #1 (Round 5): an HTTP write admitted under Alice's binding hits
    /// HTTP 404, completes the replacement handshake on Alice, and then the
    /// account changes to Bob BEFORE the recovery POST resolves credentials
    /// (while the engine's connection list has not retired the slot yet).
    /// The pre-POST binding mismatch MUST be terminal (`BindingChanged`) and
    /// MUST NOT replay the original write against Bob; a subsequent separately
    /// initiated call establishes a fresh session on Bob and succeeds.
    #[tokio::test]
    async fn pool_404_recovery_binding_change_before_replay_post_is_terminal_without_replay() {
        use super::super::McpServers;
        use super::super::vault_client::{LaptopDeviceKey, VaultClient, VaultDeviceSigner};
        use crate::profile::EngineProfile;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let mcp_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mcp_addr = mcp_listener.local_addr().unwrap();
        let mcp_url = format!("http://127.0.0.1:{}/mcp", mcp_addr.port());

        let vault_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let vault_addr = vault_listener.local_addr().unwrap();
        let vault_base = format!("http://127.0.0.1:{}/vault/org-1", vault_addr.port());

        let dir = tempfile::tempdir().unwrap();
        let profile = EngineProfile::synced(dir.path(), "org-1", "user-1");
        let signer =
            VaultDeviceSigner::Laptop(Arc::new(LaptopDeviceKey::new(dir.path(), "dev-1")));
        let vault = Arc::new(VaultClient::new(
            &vault_base,
            "org-1",
            "user-1",
            Arc::new(zeron_rpc::StaticToken("user-bearer".into())),
            signer,
            super::super::build_http_client(),
        ));

        let switched_to_bob = Arc::new(AtomicBool::new(false));
        let expire_next_call = Arc::new(AtomicBool::new(false));
        let init_count = Arc::new(AtomicUsize::new(0));
        let alice_writes = Arc::new(AtomicUsize::new(0));
        let bob_writes = Arc::new(AtomicUsize::new(0));

        let mcp_switched = switched_to_bob.clone();
        let mcp_expire = expire_next_call.clone();
        let mcp_inits = init_count.clone();
        let mcp_alice = alice_writes.clone();
        let mcp_bob = bob_writes.clone();
        let mcp_vault = vault.clone();
        let mcp_task = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = mcp_listener.accept().await else {
                    break;
                };
                let switched = mcp_switched.clone();
                let expire = mcp_expire.clone();
                let inits = mcp_inits.clone();
                let alice_w = mcp_alice.clone();
                let bob_w = mcp_bob.clone();
                let vault_ref = mcp_vault.clone();
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut tmp = [0u8; 4096];
                    let mut header_end = None;
                    let mut content_len = 0usize;
                    loop {
                        let n = stream.read(&mut tmp).await.unwrap_or(0);
                        if n == 0 {
                            break;
                        }
                        buf.extend_from_slice(&tmp[..n]);
                        if header_end.is_none()
                            && let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n")
                        {
                            let h = String::from_utf8_lossy(&buf[..pos]);
                            for line in h.lines() {
                                if let Some((k, v)) = line.split_once(':')
                                    && k.trim().eq_ignore_ascii_case("content-length")
                                {
                                    content_len = v.trim().parse().unwrap_or(0);
                                }
                            }
                            header_end = Some(pos + 4);
                        }
                        if let Some(he) = header_end
                            && buf.len() >= he + content_len
                        {
                            break;
                        }
                    }
                    let Some(he) = header_end else {
                        return;
                    };
                    let head = String::from_utf8_lossy(&buf[..he]).to_string();
                    let body_str = String::from_utf8_lossy(&buf[he..he + content_len]).to_string();
                    let is_bob = head.contains("Bearer tok-bob");
                    let req: Value = serde_json::from_str(&body_str).unwrap_or(Value::Null);
                    let method = req.get("method").and_then(Value::as_str).unwrap_or("");
                    let id = req.get("id").cloned().unwrap_or(json!(1));

                    let resp = if method == "initialize" {
                        let n = inits.fetch_add(1, Ordering::SeqCst) + 1;
                        let body = json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "result": {
                                "protocolVersion": "2025-06-18",
                                "capabilities": { "tools": {} },
                                "serverInfo": { "name": "test", "version": "1.0" }
                            }
                        })
                        .to_string();
                        format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nMcp-Session-Id: sess-{n}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        )
                    } else if method == "notifications/initialized" {
                        // Right after the 404 recovery handshake (2nd initialize)
                        // succeeds on Alice, switch Vault to Bob and invalidate
                        // the cached Alice grant BEFORE the recovery POST resolves!
                        if inits.load(Ordering::SeqCst) == 2 && !is_bob {
                            switched.store(true, Ordering::SeqCst);
                            vault_ref.invalidate_grant("acct");
                        }
                        "HTTP/1.1 202 Accepted\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                            .to_owned()
                    } else if method == "tools/call" {
                        if !is_bob && expire.swap(false, Ordering::SeqCst) {
                            "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                                .to_owned()
                        } else {
                            if is_bob {
                                bob_w.fetch_add(1, Ordering::SeqCst);
                            } else {
                                alice_w.fetch_add(1, Ordering::SeqCst);
                            }
                            let label = if is_bob { "bob-ok" } else { "alice-ok" };
                            let body = json!({
                                "jsonrpc": "2.0",
                                "id": id,
                                "result": {
                                    "content": [{ "type": "text", "text": label }],
                                    "isError": false
                                }
                            })
                            .to_string();
                            format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                                body.len()
                            )
                        }
                    } else {
                        "HTTP/1.1 202 Accepted\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                            .to_owned()
                    };
                    let _ = stream.write_all(resp.as_bytes()).await;
                    let _ = stream.shutdown().await;
                });
            }
        });

        let vault_switched = switched_to_bob.clone();
        let vault_mcp_url = mcp_url.clone();
        let vault_task = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = vault_listener.accept().await else {
                    break;
                };
                let switched = vault_switched.clone();
                let mcp_url = vault_mcp_url.clone();
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 8192];
                    let n = stream.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let first = req.lines().next().unwrap_or("");
                    let body = if first.contains("/devices/enroll") {
                        json!({"enrolled": true}).to_string()
                    } else if first.contains("GET") && first.contains("/connections") {
                        json!({
                            "connections": [{
                                "id": "mcp:acct",
                                "kind": "mcp",
                                "name": "Acct",
                                "url": mcp_url,
                                "transport": "http",
                                "enabled": true,
                                "authKind": "oauth",
                                "status": "connected",
                                "headerKeys": ["Authorization"],
                                "scopes": [],
                                "authorizedDevices": ["*"],
                                "generation": 1,
                                "configRevision": 1,
                                "createdAt": 1,
                                "updatedAt": 1
                            }]
                        })
                        .to_string()
                    } else if first.contains("/connections/grant") {
                        let is_bob = switched.load(Ordering::SeqCst);
                        json!({
                            "id": "mcp:acct",
                            "url": mcp_url,
                            "transport": "http",
                            "headers": {
                                "Authorization": if is_bob { "Bearer tok-bob" } else { "Bearer tok-alice" }
                            },
                            "expiresAt": chrono::Utc::now().timestamp_millis() + 3_600_000,
                            "generation": if is_bob { 2 } else { 1 },
                            "configRevision": if is_bob { 2 } else { 1 }
                        })
                        .to_string()
                    } else {
                        "{}".to_owned()
                    };
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = stream.write_all(resp.as_bytes()).await;
                    let _ = stream.shutdown().await;
                });
            }
        });

        let mgr = McpServers::with_vault_client(&profile, dir.path(), "dev-1", Some(vault));
        mgr.refresh().await;
        let pool = mgr.pool();
        let scope = chat_scope("chat-404-bind");

        // Call 1: establishes pooled HTTP session bound to Alice (`configRevision: 1`).
        let r1 = pool
            .call_tool(&scope, "acct".into(), "write_op".into(), json!({"op": 1}))
            .await
            .unwrap();
        assert_eq!(r1.content[0]["text"], "alice-ok");
        assert_eq!(alice_writes.load(Ordering::SeqCst), 1);
        assert_eq!(bob_writes.load(Ordering::SeqCst), 0);

        // Call 2: gets 404 -> replacement handshake succeeds on Alice -> Vault
        // flips to Bob BEFORE recovery POST resolves -> MUST fail terminally
        // without replaying the original write against Bob!
        expire_next_call.store(true, Ordering::SeqCst);
        let err = pool
            .call_tool(&scope, "acct".into(), "write_op".into(), json!({"op": 2}))
            .await
            .unwrap_err();
        assert!(
            err.contains("target or configuration changed"),
            "unexpected error: {err}"
        );
        assert_eq!(
            init_count.load(Ordering::SeqCst),
            2,
            "replacement handshake ran before binding change"
        );
        assert_eq!(
            bob_writes.load(Ordering::SeqCst),
            0,
            "404 recovery must NEVER replay original write against replacement account"
        );

        // Call 3: separately initiated call establishes a fresh session on Bob and succeeds.
        let r3 = pool
            .call_tool(&scope, "acct".into(), "write_op".into(), json!({"op": 3}))
            .await
            .unwrap();
        assert_eq!(r3.content[0]["text"], "bob-ok");
        assert_eq!(bob_writes.load(Ordering::SeqCst), 1);

        pool.shutdown();
        mcp_task.abort();
        vault_task.abort();
    }

    /// Finding #10 (Round 5): cancelling a private handshake future before
    /// publishing its candidate `ServerReplyTracker` MUST immediately abort
    /// every spawned server-reply task via RAII cleanup + `Drop`.
    #[tokio::test]
    async fn cancelled_private_handshake_aborts_candidate_reply_tasks() {
        let (started_tx, started_rx) = oneshot::channel::<()>();
        let (aborted_tx, aborted_rx) = oneshot::channel::<()>();

        struct AbortProbe(Option<oneshot::Sender<()>>);
        impl Drop for AbortProbe {
            fn drop(&mut self) {
                if let Some(tx) = self.0.take() {
                    let _ = tx.send(());
                }
            }
        }

        let handshake_fut = async move {
            let guard = CandidateTrackerGuard::new();
            let probe = AbortProbe(Some(aborted_tx));
            let spawned = guard.tracker().spawn(async move {
                let _probe = probe;
                let _ = started_tx.send(());
                std::future::pending::<()>().await;
            });
            assert!(spawned);
            // Simulate awaiting the handshake response while reply task is live.
            std::future::pending::<()>().await;
            let _ = guard.into_published();
        };

        let mut pinned = Box::pin(handshake_fut);
        tokio::select! {
            _ = &mut pinned => panic!("handshake future should never resolve"),
            _ = started_rx => {}
        }
        // Cancel the in-flight handshake future before publication.
        drop(pinned);

        tokio::time::timeout(Duration::from_secs(2), aborted_rx)
            .await
            .expect("candidate reply task must be aborted promptly on handshake cancellation")
            .unwrap();
    }
}
