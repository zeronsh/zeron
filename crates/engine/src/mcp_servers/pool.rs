//! Engine-hosted pool of shared upstream MCP server clients.
//!
//! Instead of every chat / harness spawning its own `mcp-proxy` processes and
//! maintaining redundant stateful sessions to Linear, Slack, Notion, Sentry, etc.,
//! the engine owns ONE [`McpClientPool`] shared across all runs and all stateless
//! `zeron mcp` CLI invocations:
//!
//! - **Streamable HTTP** (`McpTransport::Http`): persistent connection pool,
//!   tracked `Mcp-Session-Id` + `MCP-Protocol-Version`, automatic `401`
//!   generation-aware OAuth refresh, and automatic `404` expired-session recovery.
//! - **Legacy SSE** (`McpTransport::Sse`): shared `GET` SSE stream + same-origin
//!   `event: endpoint` POST channel with automatic reconnect on stream drop.
//! - **Local Stdio** (`McpTransport::Stdio`): single lazily-spawned child process
//!   per server multiplexed by JSON-RPC `id`, reaped after an idle TTL to keep
//!   engine RSS minimal.
//! - **Cached `tools/list`**: paginated across `nextCursor` (never truncating
//!   large servers), cached with TTL, invalidated on `notifications/tools/list_changed`
//!   or server configuration changes.

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, Instant};

use futures::StreamExt;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::{Notify, RwLock, oneshot};

use zeron_mcp::pool::{
    ExternalMcpPool, PoolFuture, PooledCallResult, PooledServerInfo, PooledToolSchema,
    PooledToolSummary, summarize_description,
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
/// Maximum summary length for compact `list_tools` entries.
const SUMMARY_MAX_CHARS: usize = 140;
/// Timeout for `initialize` and `tools/list` calls.
const META_CALL_TIMEOUT: Duration = Duration::from_secs(30);
/// Timeout for `tools/call` execution.
const TOOL_CALL_TIMEOUT: Duration = Duration::from_secs(180);
/// Timeout waiting for legacy SSE `event: endpoint`.
const SSE_ENDPOINT_TIMEOUT: Duration = Duration::from_secs(15);
/// Idle TTL before reaping a shared local stdio child process.
const STDIO_IDLE_TTL: Duration = Duration::from_secs(600);
/// Idle TTL before closing an unused legacy SSE stream.
const SSE_IDLE_TTL: Duration = Duration::from_secs(1800);
/// Idle TTL before evicting an unused Streamable HTTP session slot from RAM.
const HTTP_SESSION_IDLE_TTL: Duration = Duration::from_secs(1800);
/// Hard memory cap on any single upstream MCP JSON-RPC message or SSE event.
const MAX_MCP_MESSAGE_BYTES: usize = 16 * 1024 * 1024;
/// Maximum bytes read from an upstream HTTP error body for diagnostic snippets.
const MAX_ERROR_SNIPPET_BYTES: usize = 4096;
/// Shrink long-lived stream buffers back down after a large frame so peak
/// allocations don't stick around in engine RSS.
const STREAM_BUF_SHRINK_THRESHOLD: usize = 64 * 1024;
const STREAM_BUF_RETAIN_CAPACITY: usize = 4 * 1024;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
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

/// Per-server state inside [`McpClientPool`].
struct ServerSlot {
    connect_lock: tokio::sync::Mutex<()>,
    tools_lock: tokio::sync::Mutex<()>,
    session: RwLock<Option<Arc<PooledSession>>>,
    tools_cache: Arc<RwLock<Option<CachedToolList>>>,
    last_used: Mutex<Instant>,
    next_id: AtomicU64,
}

impl ServerSlot {
    fn new() -> Self {
        Self {
            connect_lock: tokio::sync::Mutex::new(()),
            tools_lock: tokio::sync::Mutex::new(()),
            session: RwLock::new(None),
            tools_cache: Arc::new(RwLock::new(None)),
            last_used: Mutex::new(Instant::now()),
            next_id: AtomicU64::new(1),
        }
    }

    fn touch(&self) {
        *lock(&self.last_used) = Instant::now();
    }

    fn next_request_id(&self) -> u64 {
        self.next_id.fetch_add(1, Ordering::Relaxed)
    }

    fn cached_tool_count(&self) -> Option<usize> {
        self.tools_cache
            .try_read()
            .ok()
            .and_then(|guard| guard.as_ref().map(|c| c.tools.len()))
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
            Self::Http(_) => true,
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
            Self::Http(_) => {}
            Self::Sse(s) => s.close(),
            Self::Stdio(s) => s.close(),
        }
    }
}

struct HttpSession {
    session_id: RwLock<Option<String>>,
    protocol_version: RwLock<String>,
}

enum HttpPostOutcome {
    Reply {
        message: Value,
        session_id: Option<String>,
    },
    SessionExpired,
}

type PendingMap = Arc<Mutex<HashMap<u64, oneshot::Sender<Result<Value, String>>>>>;

struct SseSession {
    endpoint_url: String,
    alive: Arc<AtomicBool>,
    pending: PendingMap,
    reader_task: Mutex<Option<tokio::task::JoinHandle<()>>>,
}

impl SseSession {
    fn close(&self) {
        self.alive.store(false, Ordering::Release);
        if let Some(task) = lock(&self.reader_task).take() {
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

struct StdioSession {
    stdin: tokio::sync::Mutex<Option<ChildStdin>>,
    alive: Arc<AtomicBool>,
    pending: PendingMap,
    reader_task: Mutex<Option<tokio::task::JoinHandle<()>>>,
    child: Mutex<Option<Child>>,
    #[cfg(unix)]
    pgid: Mutex<Option<i32>>,
}

impl StdioSession {
    fn close(&self) {
        self.alive.store(false, Ordering::Release);
        if let Some(task) = lock(&self.reader_task).take() {
            task.abort();
        }
        // Close stdin first if uncontended so well-behaved servers see EOF.
        if let Ok(mut guard) = self.stdin.try_lock() {
            guard.take();
        }
        #[cfg(unix)]
        let pgid = lock(&self.pgid).take();
        let child = lock(&self.child).take();
        if let Some(mut child) = child {
            #[cfg(unix)]
            if let Some(pgid) = pgid {
                // SAFETY: `pgid` was created as a dedicated process group via
                // `process_group(0)` for this child and is only signalled once.
                unsafe {
                    libc::kill(-pgid, libc::SIGTERM);
                }
            }
            if let Ok(handle) = tokio::runtime::Handle::try_current() {
                // Reap asynchronously after a brief grace period so neither
                // grandchildren nor zombie entries linger.
                handle.spawn(async move {
                    let exited = tokio::time::timeout(
                        Duration::from_millis(250),
                        child.wait(),
                    )
                    .await;
                    if exited.is_err() {
                        #[cfg(unix)]
                        if let Some(pgid) = pgid {
                            unsafe {
                                libc::kill(-pgid, libc::SIGKILL);
                            }
                        }
                        let _ = child.start_kill();
                        let _ = tokio::time::timeout(Duration::from_secs(2), child.wait()).await;
                    }
                });
            } else {
                #[cfg(unix)]
                if let Some(pgid) = pgid {
                    unsafe {
                        libc::kill(-pgid, libc::SIGKILL);
                    }
                }
                let _ = child.start_kill();
                let _ = child.try_wait();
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
    http: reqwest::Client,
    slots: Mutex<HashMap<String, Arc<ServerSlot>>>,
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
            .unwrap_or_else(|_| reqwest::Client::new());

        // Zero background tasks at startup: the deadline-driven reaper spawns
        // lazily on the first active session or cached tool list and exits as
        // soon as everything expires or shuts down.
        let inner = Arc::new(PoolInner {
            servers: Arc::downgrade(servers),
            http,
            slots: Mutex::new(HashMap::new()),
            reaper: Mutex::new(ReaperState::default()),
            reaper_wake: Notify::new(),
        });
        Arc::new(Self { inner })
    }

    /// Drop any live session and cached tool list for `server_id` (called when
    /// a server is edited, disabled, deleted, disconnected, or re-authenticated).
    pub fn invalidate_server(&self, server_id: &str) {
        let slot = lock(&self.inner.slots).remove(server_id);
        if let Some(slot) = slot {
            close_slot(slot);
            self.inner.reaper_wake.notify_one();
        }
    }

    /// Close all live stdio children and SSE tasks on engine shutdown.
    pub fn shutdown(&self) {
        {
            let mut reaper = lock(&self.inner.reaper);
            reaper.stopped = true;
            if let Some(task) = reaper.task.take() {
                task.abort();
            }
        }
        let drained: Vec<_> = lock(&self.inner.slots).drain().collect();
        for (_, slot) in drained {
            close_slot(slot);
        }
    }

    #[cfg(test)]
    fn reaper_running(&self) -> bool {
        lock(&self.inner.reaper)
            .task
            .as_ref()
            .is_some_and(|t| !t.is_finished())
    }
}

fn close_slot(slot: Arc<ServerSlot>) {
    if let Ok(mut guard) = slot.session.try_write() {
        if let Some(sess) = guard.take() {
            sess.close();
        }
    } else if let Ok(handle) = tokio::runtime::Handle::try_current() {
        handle.spawn(async move {
            let mut guard = slot.session.write().await;
            if let Some(sess) = guard.take() {
                sess.close();
            }
        });
    }
}

impl PoolInner {
    /// Arm the deadline-driven idle reaper if not already running. Exits
    /// automatically once no slot has an active session or cached tool list so
    /// an idle engine pays zero timer wakeups or CPU.
    fn ensure_reaper(self: &Arc<Self>) {
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let mut state = lock(&self.reaper);
        if state.stopped {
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
                    if st.stopped {
                        st.task = None;
                        return;
                    }
                    st.dirty = false;
                }
                let next_deadline = inner.reap_and_next_deadline().await;
                let Some(deadline) = next_deadline else {
                    let mut st = lock(&inner.reaper);
                    if st.dirty && !st.stopped {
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
        let slots: Vec<(String, Arc<ServerSlot>)> = lock(&self.slots)
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        let mut earliest: Option<Instant> = None;
        let mut track = |when: Instant| {
            earliest = Some(match earliest {
                Some(prev) => prev.min(when),
                None => when,
            });
        };

        for (id, slot) in slots {
            // 1. Evict expired tool schema caches so idle schemas free RAM.
            let cache_state = {
                let guard = slot.tools_cache.read().await;
                guard.as_ref().map(|c| c.expires_at())
            };
            let mut has_cache = false;
            if let Some(exp) = cache_state {
                if exp <= now {
                    let mut guard = slot.tools_cache.write().await;
                    if guard.as_ref().is_some_and(|c| c.expires_at() <= now) {
                        *guard = None;
                    } else if let Some(c) = guard.as_ref() {
                        has_cache = true;
                        track(c.expires_at());
                    }
                } else {
                    has_cache = true;
                    track(exp);
                }
            }

            // 2. Evict dead or idle upstream sessions (stdio children, SSE streams,
            //    and stale HTTP session slots).
            let last_used = *lock(&slot.last_used);
            let idle_for = now.saturating_duration_since(last_used);
            let sess_deadline = {
                let guard = slot.session.read().await;
                guard.as_ref().map(|sess| {
                    let ttl = sess.idle_ttl();
                    (!sess.is_alive() || idle_for >= ttl, last_used + ttl)
                })
            };
            let mut has_session = false;
            if let Some((expired, deadline)) = sess_deadline {
                if expired {
                    let mut guard = slot.session.write().await;
                    let still_expired = guard.as_ref().is_some_and(|sess| {
                        let idle = now.saturating_duration_since(*lock(&slot.last_used));
                        !sess.is_alive() || idle >= sess.idle_ttl()
                    });
                    if still_expired {
                        if let Some(sess) = guard.take() {
                            tracing::debug!(server_id = %id, "mcp pool: reaped idle/dead session");
                            sess.close();
                        }
                    } else if let Some(sess) = guard.as_ref() {
                        has_session = true;
                        track(*lock(&slot.last_used) + sess.idle_ttl());
                    }
                } else {
                    has_session = true;
                    track(deadline);
                }
            }

            // 3. Drop completely empty, uncontended slots from the HashMap.
            if !has_cache
                && !has_session
                && slot.connect_lock.try_lock().is_ok()
                && slot.tools_lock.try_lock().is_ok()
            {
                let mut map = lock(&self.slots);
                if map.get(&id).is_some_and(|cur| Arc::ptr_eq(cur, &slot)) {
                    let still_empty = slot.session.try_read().is_ok_and(|g| g.is_none())
                        && slot.tools_cache.try_read().is_ok_and(|g| g.is_none());
                    if still_empty {
                        map.remove(&id);
                    }
                }
            }
        }

        earliest.map(|when| {
            let wait = when.saturating_duration_since(Instant::now());
            tokio::time::Instant::now() + wait
        })
    }

    fn slot_for(&self, server_id: &str) -> Arc<ServerSlot> {
        let mut slots = lock(&self.slots);
        slots
            .entry(server_id.to_owned())
            .or_insert_with(|| Arc::new(ServerSlot::new()))
            .clone()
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

    fn resolve_server(&self, query: &str) -> Result<McpServerView, String> {
        let mgr = self.servers()?;
        let snap = mgr.snapshot();
        let needle = query.trim();
        if needle.is_empty() {
            return Err("server name cannot be empty".to_owned());
        }
        let found = snap
            .servers
            .iter()
            .find(|s| s.id == needle)
            .or_else(|| {
                snap.servers
                    .iter()
                    .find(|s| !s.agent_name.is_empty() && s.agent_name.eq_ignore_ascii_case(needle))
            })
            .or_else(|| {
                let matches: Vec<&McpServerView> = snap
                    .servers
                    .iter()
                    .filter(|s| s.name.eq_ignore_ascii_case(needle))
                    .collect();
                (matches.len() == 1).then(|| matches[0])
            })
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
        slot: &Arc<ServerSlot>,
    ) -> Result<Arc<PooledSession>, String> {
        if let Some(existing) = slot.session.read().await.as_ref()
            && existing.is_alive()
        {
            slot.touch();
            return Ok(existing.clone());
        }

        let _connect_guard = slot.connect_lock.lock().await;
        if let Some(existing) = slot.session.read().await.as_ref()
            && existing.is_alive()
        {
            slot.touch();
            return Ok(existing.clone());
        }

        let session = match view.transport {
            McpTransport::Http => {
                let sess = HttpSession {
                    session_id: RwLock::new(None),
                    protocol_version: RwLock::new(POOL_PROTOCOL_VERSION.to_owned()),
                };
                self.init_http_session(&view.id, &sess, slot).await?;
                Arc::new(PooledSession::Http(sess))
            }
            McpTransport::Sse => {
                let sess = self.connect_sse_session(&view.id, slot).await?;
                Arc::new(PooledSession::Sse(sess))
            }
            McpTransport::Stdio => {
                let sess = self.spawn_stdio_session(&view.id, slot).await?;
                Arc::new(PooledSession::Stdio(sess))
            }
        };

        *slot.session.write().await = Some(session.clone());
        slot.touch();
        self.ensure_reaper();
        Ok(session)
    }

    // ── Streamable HTTP transport ────────────────────────────────────────

    async fn init_http_session(
        &self,
        server_id: &str,
        sess: &HttpSession,
        slot: &ServerSlot,
    ) -> Result<(), String> {
        *sess.session_id.write().await = None;
        *sess.protocol_version.write().await = POOL_PROTOCOL_VERSION.to_owned();

        let id = slot.next_request_id();
        let init_body = init_request_payload(id);
        let (reply, resp_sid) = self
            .http_post_jsonrpc(server_id, &init_body, None, None, META_CALL_TIMEOUT)
            .await?;

        if let Some(sid) = resp_sid {
            *sess.session_id.write().await = Some(sid);
        }
        if let Some(version) = reply
            .get("result")
            .and_then(|r| r.get("protocolVersion"))
            .and_then(Value::as_str)
            .filter(|v| !v.is_empty())
        {
            *sess.protocol_version.write().await = version.to_owned();
        }
        if let Some(err) = reply.get("error") {
            return Err(format_jsonrpc_error("initialize", err));
        }

        let sid = sess.session_id.read().await.clone();
        let proto = sess.protocol_version.read().await.clone();
        let _ = self
            .http_post_notification(
                server_id,
                &json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
                sid.as_deref(),
                Some(proto.as_str()),
            )
            .await;
        Ok(())
    }

    async fn http_request(
        &self,
        server_id: &str,
        sess: &HttpSession,
        slot: &ServerSlot,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, String> {
        let id = slot.next_request_id();
        let payload = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        });

        let sid = sess.session_id.read().await.clone();
        let proto = sess.protocol_version.read().await.clone();
        match self
            .http_post_jsonrpc_raw(server_id, &payload, sid.as_deref(), Some(&proto), timeout)
            .await
        {
            Ok(HttpPostOutcome::Reply {
                message,
                session_id,
            }) => {
                if let Some(new_sid) = session_id {
                    *sess.session_id.write().await = Some(new_sid);
                }
                extract_jsonrpc_result(method, message)
            }
            Ok(HttpPostOutcome::SessionExpired) => {
                // Single-flight transparent 404 re-initialization.
                let _reinit = slot.connect_lock.lock().await;
                let current_sid = sess.session_id.read().await.clone();
                if current_sid == sid {
                    tracing::debug!(
                        server_id,
                        "mcp pool: HTTP 404 expired session; re-initializing transparently"
                    );
                    self.init_http_session(server_id, sess, slot).await?;
                }
                let fresh_sid = sess.session_id.read().await.clone();
                let fresh_proto = sess.protocol_version.read().await.clone();
                let (message, new_sid) = self
                    .http_post_jsonrpc(
                        server_id,
                        &payload,
                        fresh_sid.as_deref(),
                        Some(&fresh_proto),
                        timeout,
                    )
                    .await?;
                if let Some(new_sid) = new_sid {
                    *sess.session_id.write().await = Some(new_sid);
                }
                extract_jsonrpc_result(method, message)
            }
            Err(err) => Err(err),
        }
    }

    async fn http_post_jsonrpc(
        &self,
        server_id: &str,
        payload: &Value,
        session_id: Option<&str>,
        protocol_version: Option<&str>,
        timeout: Duration,
    ) -> Result<(Value, Option<String>), String> {
        match self
            .http_post_jsonrpc_raw(server_id, payload, session_id, protocol_version, timeout)
            .await?
        {
            HttpPostOutcome::Reply {
                message,
                session_id,
            } => Ok((message, session_id)),
            HttpPostOutcome::SessionExpired => Err(format!(
                "MCP server '{server_id}' rejected the session (HTTP 404)"
            )),
        }
    }

    async fn http_post_jsonrpc_raw(
        &self,
        server_id: &str,
        payload: &Value,
        session_id: Option<&str>,
        protocol_version: Option<&str>,
        timeout: Duration,
    ) -> Result<HttpPostOutcome, String> {
        let mgr = self.servers()?;
        let upstream = mgr
            .resolve_upstream_with_generation(server_id, false, None)
            .await?;
        let mut resp = self
            .send_http_post(&upstream, payload, session_id, protocol_version, timeout)
            .await?;

        if resp.status() == reqwest::StatusCode::UNAUTHORIZED && upstream.is_oauth {
            tracing::debug!(
                server_id,
                failed_generation = ?upstream.generation,
                "mcp pool: upstream 401; refreshing OAuth token and retrying once"
            );
            let refreshed = mgr
                .resolve_upstream_with_generation(server_id, true, upstream.generation)
                .await
                .map_err(|err| {
                    format!(
                        "MCP server '{server_id}' needs re-authentication in Zeron (Settings → MCP): {err}"
                    )
                })?;
            resp = self
                .send_http_post(&refreshed, payload, session_id, protocol_version, timeout)
                .await?;
        }

        if resp.status() == reqwest::StatusCode::NOT_FOUND && session_id.is_some() {
            return Ok(HttpPostOutcome::SessionExpired);
        }
        if resp.status() == reqwest::StatusCode::UNAUTHORIZED {
            return Err(format!(
                "MCP server '{server_id}' rejected its credentials (HTTP 401); sign in again in Zeron (Settings → MCP)"
            ));
        }
        let resp_sid = resp
            .headers()
            .get("mcp-session-id")
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let status = resp.status();
        let is_sse = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|ct| ct.to_ascii_lowercase().starts_with("text/event-stream"));

        if !status.is_success() {
            let body = read_error_snippet(resp).await;
            return Err(format!(
                "MCP server '{server_id}' returned HTTP {status}{}",
                if body.is_empty() {
                    String::new()
                } else {
                    format!(": {body}")
                }
            ));
        }

        let expected_id = payload.get("id").cloned();
        let message = if is_sse {
            read_sse_jsonrpc_reply(server_id, resp, expected_id.as_ref(), timeout).await?
        } else {
            let bytes = read_bytes_capped(server_id, resp, MAX_MCP_MESSAGE_BYTES, timeout).await?;
            serde_json::from_slice::<Value>(&bytes)
                .map_err(|e| format!("MCP server '{server_id}' returned invalid JSON: {e}"))?
        };
        Ok(HttpPostOutcome::Reply {
            message,
            session_id: resp_sid,
        })
    }

    async fn http_post_notification(
        &self,
        server_id: &str,
        payload: &Value,
        session_id: Option<&str>,
        protocol_version: Option<&str>,
    ) -> Result<(), String> {
        let mgr = self.servers()?;
        let upstream = mgr
            .resolve_upstream_with_generation(server_id, false, None)
            .await?;
        let _ = self
            .send_http_post(
                &upstream,
                payload,
                session_id,
                protocol_version,
                META_CALL_TIMEOUT,
            )
            .await?;
        Ok(())
    }

    async fn send_http_post(
        &self,
        upstream: &ResolvedUpstream,
        payload: &Value,
        session_id: Option<&str>,
        protocol_version: Option<&str>,
        timeout: Duration,
    ) -> Result<reqwest::Response, String> {
        let mut req = self
            .http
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
        &self,
        server_id: &str,
        slot: &Arc<ServerSlot>,
    ) -> Result<SseSession, String> {
        let mgr = self.servers()?;
        let mut upstream = mgr
            .resolve_upstream_with_generation(server_id, false, None)
            .await?;

        let mut resp = apply_upstream_headers(
            self.http
                .get(&upstream.url)
                .header("Accept", "text/event-stream"),
            &upstream.headers,
        )
        .send()
        .await
        .map_err(|e| format!("MCP SSE connect failed: {}", e.without_url()))?;

        if resp.status() == reqwest::StatusCode::UNAUTHORIZED && upstream.is_oauth {
            upstream = mgr
                .resolve_upstream_with_generation(server_id, true, upstream.generation)
                .await
                .map_err(|err| {
                    format!(
                        "MCP server '{server_id}' needs re-authentication in Zeron (Settings → MCP): {err}"
                    )
                })?;
            resp = apply_upstream_headers(
                self.http
                    .get(&upstream.url)
                    .header("Accept", "text/event-stream"),
                &upstream.headers,
            )
            .send()
            .await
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

        let base_url = reqwest::Url::parse(&upstream.url)
            .map_err(|e| format!("invalid MCP server URL: {e}"))?;
        let alive = Arc::new(AtomicBool::new(true));
        let pending: PendingMap = Arc::new(Mutex::new(HashMap::new()));
        let tools_cache = slot.tools_cache.clone();
        let (endpoint_tx, endpoint_rx) = oneshot::channel::<Result<String, String>>();

        let reader_alive = alive.clone();
        let reader_pending = pending.clone();
        let reader_task = tokio::spawn(async move {
            let mut endpoint_tx = Some(endpoint_tx);
            let mut stream = resp.bytes_stream();
            let mut buf: Vec<u8> = Vec::new();
            let mut event_name = String::new();
            let mut data_lines: Vec<String> = Vec::new();
            let mut data_bytes: usize = 0;

            'stream: while let Some(chunk) = stream.next().await {
                let bytes = match chunk {
                    Ok(b) => b,
                    Err(err) => {
                        tracing::debug!(error = %err, "mcp pool: SSE stream error");
                        break;
                    }
                };
                if buf.len().saturating_add(bytes.len()) > MAX_MCP_MESSAGE_BYTES {
                    tracing::warn!("mcp pool: SSE line exceeded {MAX_MCP_MESSAGE_BYTES} byte cap; closing stream");
                    break;
                }
                buf.extend_from_slice(&bytes);
                let mut offset = 0usize;
                while let Some(rel) = buf[offset..].iter().position(|&b| b == b'\n') {
                    let end = offset + rel;
                    let mut raw_line = &buf[offset..end];
                    if raw_line.last() == Some(&b'\r') {
                        raw_line = &raw_line[..raw_line.len() - 1];
                    }
                    let line = String::from_utf8_lossy(raw_line);
                    offset = end + 1;
                    if line.is_empty() {
                        if !data_lines.is_empty() {
                            let data = data_lines.join("\n");
                            data_lines.clear();
                            data_bytes = 0;
                            let ev = std::mem::take(&mut event_name);
                            if ev == "endpoint" {
                                if let Some(tx) = endpoint_tx.take() {
                                    let resolved =
                                        resolve_same_origin_endpoint(&base_url, data.trim());
                                    let _ = tx.send(resolved);
                                }
                            } else if let Ok(msg) = serde_json::from_str::<Value>(&data) {
                                dispatch_async_jsonrpc_message(msg, &reader_pending, &tools_cache)
                                    .await;
                            }
                        } else {
                            event_name.clear();
                        }
                    } else if let Some(rest) = line.strip_prefix("event:") {
                        event_name = rest.trim().to_owned();
                    } else if let Some(rest) = line.strip_prefix("data:") {
                        let piece = rest.strip_prefix(' ').unwrap_or(rest);
                        data_bytes = data_bytes.saturating_add(piece.len());
                        if data_bytes > MAX_MCP_MESSAGE_BYTES {
                            tracing::warn!("mcp pool: SSE event exceeded {MAX_MCP_MESSAGE_BYTES} byte cap; closing stream");
                            break 'stream;
                        }
                        data_lines.push(piece.to_owned());
                    }
                }
                if offset > 0 {
                    buf.drain(..offset);
                    if buf.is_empty() && buf.capacity() > STREAM_BUF_SHRINK_THRESHOLD {
                        buf.shrink_to(STREAM_BUF_RETAIN_CAPACITY);
                    }
                }
            }
            if let Some(tx) = endpoint_tx.take() {
                let _ = tx.send(Err("SSE stream closed before advertising an endpoint".into()));
            }
            reader_alive.store(false, Ordering::Release);
            fail_all_pending(&reader_pending, "MCP SSE stream closed");
        });

        let endpoint_url = match tokio::time::timeout(SSE_ENDPOINT_TIMEOUT, endpoint_rx).await {
            Ok(Ok(Ok(url))) => url,
            Ok(Ok(Err(err))) => {
                reader_task.abort();
                return Err(err);
            }
            Ok(Err(_)) => {
                reader_task.abort();
                return Err("MCP SSE reader exited before endpoint".into());
            }
            Err(_) => {
                reader_task.abort();
                return Err(format!(
                    "MCP SSE server '{server_id}' timed out waiting for endpoint event"
                ));
            }
        };

        let sess = SseSession {
            endpoint_url,
            alive,
            pending,
            reader_task: Mutex::new(Some(reader_task)),
        };

        let init_id = slot.next_request_id();
        let init_reply = self
            .sse_request_raw(
                server_id,
                &sess,
                init_id,
                &init_request_payload(init_id),
                META_CALL_TIMEOUT,
            )
            .await?;
        if let Some(err) = init_reply.get("error") {
            sess.close();
            return Err(format_jsonrpc_error("initialize", err));
        }
        let _ = self
            .sse_post_only(
                server_id,
                &sess.endpoint_url,
                &json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
                META_CALL_TIMEOUT,
            )
            .await;

        Ok(sess)
    }

    async fn sse_post_only(
        &self,
        server_id: &str,
        endpoint_url: &str,
        payload: &Value,
        timeout: Duration,
    ) -> Result<reqwest::Response, String> {
        let mgr = self.servers()?;
        let upstream = mgr
            .resolve_upstream_with_generation(server_id, false, None)
            .await?;
        let mut resp = apply_upstream_headers(
            self.http
                .post(endpoint_url)
                .header("Content-Type", "application/json")
                .header("Accept", "application/json, text/event-stream")
                .timeout(timeout)
                .json(payload),
            &upstream.headers,
        )
        .send()
        .await
        .map_err(|e| format!("MCP SSE POST failed: {}", e.without_url()))?;

        if resp.status() == reqwest::StatusCode::UNAUTHORIZED && upstream.is_oauth {
            let refreshed = mgr
                .resolve_upstream_with_generation(server_id, true, upstream.generation)
                .await
                .map_err(|err| {
                    format!(
                        "MCP server '{server_id}' needs re-authentication in Zeron (Settings → MCP): {err}"
                    )
                })?;
            resp = apply_upstream_headers(
                self.http
                    .post(endpoint_url)
                    .header("Content-Type", "application/json")
                    .header("Accept", "application/json, text/event-stream")
                    .timeout(timeout)
                    .json(payload),
                &refreshed.headers,
            )
            .send()
            .await
            .map_err(|e| format!("MCP SSE POST failed: {}", e.without_url()))?;
        }
        Ok(resp)
    }

    async fn sse_request_raw(
        &self,
        server_id: &str,
        sess: &SseSession,
        id: u64,
        payload: &Value,
        timeout: Duration,
    ) -> Result<Value, String> {
        if !sess.alive.load(Ordering::Acquire) {
            return Err("MCP SSE stream is closed".into());
        }
        let (tx, rx) = oneshot::channel();
        lock(&sess.pending).insert(id, tx);

        let resp = match self
            .sse_post_only(server_id, &sess.endpoint_url, payload, timeout)
            .await
        {
            Ok(resp) => resp,
            Err(err) => {
                lock(&sess.pending).remove(&id);
                return Err(err);
            }
        };

        if !resp.status().is_success() {
            lock(&sess.pending).remove(&id);
            let status = resp.status();
            let snippet = read_error_snippet(resp).await;
            return Err(format!(
                "MCP SSE server '{server_id}' returned HTTP {status}{}",
                if snippet.is_empty() {
                    String::new()
                } else {
                    format!(": {snippet}")
                }
            ));
        }

        // Some hybrid SSE servers answer directly in the 200 JSON POST body.
        let is_json = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|ct| ct.to_ascii_lowercase().contains("application/json"));
        if is_json
            && let Ok(bytes) = read_bytes_capped(server_id, resp, MAX_MCP_MESSAGE_BYTES, timeout).await
            && !bytes.is_empty()
            && let Ok(val) = serde_json::from_slice::<Value>(&bytes)
            && val.get("id").is_some()
        {
            lock(&sess.pending).remove(&id);
            return Ok(val);
        }

        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err(format!(
                "MCP SSE server '{server_id}' closed while awaiting reply"
            )),
            Err(_) => {
                lock(&sess.pending).remove(&id);
                Err(format!("MCP SSE server '{server_id}' timed out"))
            }
        }
    }

    // ── Local Stdio transport ────────────────────────────────────────────

    async fn spawn_stdio_session(
        &self,
        server_id: &str,
        slot: &Arc<ServerSlot>,
    ) -> Result<StdioSession, String> {
        let mgr = self.servers()?;
        let server = mgr
            .local_server(server_id)
            .ok_or_else(|| format!("local stdio MCP server '{server_id}' not found"))?;
        let command = server
            .command
            .as_deref()
            .map(str::trim)
            .filter(|c| !c.is_empty())
            .ok_or_else(|| format!("MCP server '{server_id}' has no command configured"))?;

        let mut cmd = Command::new(command);
        cmd.args(&server.args)
            .envs(&server.env)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true);
        // Run each pooled stdio MCP server in its own process group so idle
        // reaping and shutdown terminate grandchildren (e.g. `npx` -> `node`),
        // and arm PR_SET_PDEATHSIG on Linux so an engine SIGKILL never orphans it.
        #[cfg(unix)]
        {
            cmd.process_group(0);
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
        }
        let mut child = cmd
            .spawn()
            .map_err(|e| format!("failed to spawn MCP server '{server_id}' ({command}): {e}"))?;
        #[cfg(unix)]
        let pgid = child.id().map(|pid| pid as i32);
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| format!("MCP server '{server_id}' stdin unavailable"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| format!("MCP server '{server_id}' stdout unavailable"))?;

        let alive = Arc::new(AtomicBool::new(true));
        let pending: PendingMap = Arc::new(Mutex::new(HashMap::new()));
        let tools_cache = slot.tools_cache.clone();

        let reader_alive = alive.clone();
        let reader_pending = pending.clone();
        let reader_task = tokio::spawn(async move {
            let mut reader = BufReader::new(stdout);
            let mut buf: Vec<u8> = Vec::new();
            loop {
                match read_bounded_line(&mut reader, &mut buf, MAX_MCP_MESSAGE_BYTES).await {
                    Ok(true) => {
                        let line = String::from_utf8_lossy(&buf);
                        let trimmed = line.trim();
                        if !trimmed.is_empty()
                            && let Ok(msg) = serde_json::from_str::<Value>(trimmed)
                        {
                            dispatch_async_jsonrpc_message(msg, &reader_pending, &tools_cache)
                                .await;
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
            fail_all_pending(&reader_pending, "MCP stdio server exited");
        });

        let sess = StdioSession {
            stdin: tokio::sync::Mutex::new(Some(stdin)),
            alive,
            pending,
            reader_task: Mutex::new(Some(reader_task)),
            child: Mutex::new(Some(child)),
            #[cfg(unix)]
            pgid: Mutex::new(pgid),
        };

        let init_id = slot.next_request_id();
        let init_reply = stdio_request_raw(
            server_id,
            &sess,
            init_id,
            &init_request_payload(init_id),
            META_CALL_TIMEOUT,
        )
        .await?;
        if let Some(err) = init_reply.get("error") {
            sess.close();
            return Err(format_jsonrpc_error("initialize", err));
        }
        let _ = stdio_write_line(
            &sess,
            &json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
        )
        .await;

        Ok(sess)
    }

    // ── Unified request dispatch ─────────────────────────────────────────

    async fn rpc_request(
        self: &Arc<Self>,
        view: &McpServerView,
        slot: &Arc<ServerSlot>,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, String> {
        let session = self.ensure_session(view, slot).await?;
        slot.touch();
        let first = self
            .send_on_session(&view.id, &session, slot, method, params.clone(), timeout)
            .await;
        match first {
            Ok(val) => Ok(val),
            Err(err) if !session.is_alive() => {
                // Dead SSE / stdio session: drop and reconnect transparently once.
                tracing::debug!(
                    server_id = %view.id,
                    error = %err,
                    "mcp pool: session died; reconnecting once"
                );
                {
                    let mut guard = slot.session.write().await;
                    if guard.as_ref().is_some_and(|s| Arc::ptr_eq(s, &session)) {
                        guard.take();
                    }
                }
                let fresh = self.ensure_session(view, slot).await?;
                self.send_on_session(&view.id, &fresh, slot, method, params, timeout)
                    .await
            }
            Err(err) => Err(err),
        }
    }

    async fn send_on_session(
        &self,
        server_id: &str,
        session: &PooledSession,
        slot: &ServerSlot,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, String> {
        match session {
            PooledSession::Http(sess) => {
                self.http_request(server_id, sess, slot, method, params, timeout)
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
                    .sse_request_raw(server_id, sess, id, &payload, timeout)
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
                let message = stdio_request_raw(server_id, sess, id, &payload, timeout).await?;
                extract_jsonrpc_result(method, message)
            }
        }
    }

    /// Fetch and cache the full paginated `tools/list` for one ready server.
    async fn fetch_server_tools(
        self: &Arc<Self>,
        view: &McpServerView,
        refresh: bool,
    ) -> Result<Arc<Vec<RawMcpTool>>, String> {
        let slot = self.slot_for(&view.id);
        if !refresh
            && let Some(cached) = slot.tools_cache.read().await.as_ref()
            && cached.is_fresh()
        {
            slot.touch();
            return Ok(cached.tools.clone());
        }

        // Single-flight cold/refresh `tools/list` per server so parallel
        // callers never duplicate paginated upstream fetches.
        let _tools_guard = slot.tools_lock.lock().await;
        if !refresh
            && let Some(cached) = slot.tools_cache.read().await.as_ref()
            && cached.is_fresh()
        {
            slot.touch();
            return Ok(cached.tools.clone());
        }

        let mut tools = Vec::new();
        let mut cursor: Option<String> = None;
        for _ in 0..MAX_TOOL_PAGES {
            let params = match &cursor {
                Some(c) => json!({ "cursor": c }),
                None => json!({}),
            };
            let result = self
                .rpc_request(view, &slot, "tools/list", params, META_CALL_TIMEOUT)
                .await?;
            if let Some(arr) = result.get("tools").and_then(Value::as_array) {
                for item in arr {
                    let Some(name) = item.get("name").and_then(Value::as_str) else {
                        continue;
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
                    tools.push(RawMcpTool {
                        name: name.to_owned(),
                        description,
                        input_schema,
                    });
                }
            }
            cursor = result
                .get("nextCursor")
                .and_then(Value::as_str)
                .filter(|c| !c.is_empty())
                .map(str::to_owned);
            if cursor.is_none() {
                break;
            }
        }

        let tools = Arc::new(tools);
        *slot.tools_cache.write().await = Some(CachedToolList {
            tools: tools.clone(),
            fetched_at: Instant::now(),
        });
        self.ensure_reaper();
        Ok(tools)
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
            let counts: HashMap<String, Option<usize>> = lock(&inner.slots)
                .iter()
                .map(|(id, slot)| (id.clone(), slot.cached_tool_count()))
                .collect();
            snap.servers
                .into_iter()
                .map(|view| {
                    let ready = PoolInner::is_ready(&view);
                    let agent_name = display_name(&view).to_owned();
                    let tool_count = counts.get(&view.id).copied().flatten();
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
        server: Option<String>,
        search: Option<String>,
        refresh: bool,
    ) -> PoolFuture<Result<Vec<PooledToolSummary>, String>> {
        let inner = self.inner.clone();
        Box::pin(async move {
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
            let fetches = targets.into_iter().map(|view| {
                let inner = inner.clone();
                async move {
                    let server_name = display_name(&view).to_owned();
                    let result = inner.fetch_server_tools(&view, refresh).await;
                    (server_name, result)
                }
            });
            let results = futures::future::join_all(fetches).await;

            let mut out = Vec::new();
            for (server_name, result) in results {
                match result {
                    Ok(tools) => {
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
                    }
                }
            }
            Ok(out)
        })
    }

    fn tool_schema(
        &self,
        server: String,
        tool: String,
    ) -> PoolFuture<Result<PooledToolSchema, String>> {
        let inner = self.inner.clone();
        Box::pin(async move {
            let view = inner.resolve_server(&server)?;
            let server_name = display_name(&view).to_owned();
            let tools = inner.fetch_server_tools(&view, false).await?;
            let found = tools
                .iter()
                .find(|t| t.name == tool)
                .or_else(|| tools.iter().find(|t| t.name.eq_ignore_ascii_case(&tool)))
                .cloned();
            let Some(found) = found else {
                let fresh_tools = inner.fetch_server_tools(&view, true).await?;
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
        server: String,
        tool: String,
        arguments: Value,
    ) -> PoolFuture<Result<PooledCallResult, String>> {
        let inner = self.inner.clone();
        Box::pin(async move {
            let view = inner.resolve_server(&server)?;
            let slot = inner.slot_for(&view.id);
            let args = if arguments.is_null() {
                json!({})
            } else {
                arguments
            };
            let result = inner
                .rpc_request(
                    &view,
                    &slot,
                    "tools/call",
                    json!({ "name": tool, "arguments": args }),
                    TOOL_CALL_TIMEOUT,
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

// ── Helpers ──────────────────────────────────────────────────────────────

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

fn resolve_same_origin_endpoint(base: &reqwest::Url, endpoint: &str) -> Result<String, String> {
    let resolved = base
        .join(endpoint)
        .map_err(|e| format!("invalid SSE endpoint '{endpoint}': {e}"))?;
    if resolved.origin() != base.origin() {
        return Err(format!(
            "refusing cross-origin SSE message endpoint (origin {})",
            resolved.origin().ascii_serialization()
        ));
    }
    Ok(resolved.to_string())
}

async fn dispatch_async_jsonrpc_message(
    msg: Value,
    pending: &PendingMap,
    tools_cache: &Arc<RwLock<Option<CachedToolList>>>,
) {
    if let Some(id) = msg.get("id").and_then(Value::as_u64) {
        if let Some(tx) = lock(pending).remove(&id) {
            let _ = tx.send(Ok(msg));
        }
        return;
    }
    if msg.get("method").and_then(Value::as_str) == Some("notifications/tools/list_changed") {
        *tools_cache.write().await = None;
    }
}

async fn stdio_write_line(sess: &StdioSession, payload: &Value) -> Result<(), String> {
    let mut bytes = serde_json::to_vec(payload).map_err(|e| format!("serialize JSON-RPC: {e}"))?;
    bytes.push(b'\n');
    let mut guard = sess.stdin.lock().await;
    let Some(stdin) = guard.as_mut() else {
        return Err("MCP stdio stdin closed".to_owned());
    };
    stdin
        .write_all(&bytes)
        .await
        .map_err(|e| format!("MCP stdio write failed: {e}"))?;
    stdin
        .flush()
        .await
        .map_err(|e| format!("MCP stdio flush failed: {e}"))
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

async fn stdio_request_raw(
    server_id: &str,
    sess: &StdioSession,
    id: u64,
    payload: &Value,
    timeout: Duration,
) -> Result<Value, String> {
    if !sess.alive.load(Ordering::Acquire) {
        return Err(format!("MCP stdio server '{server_id}' is not running"));
    }
    let (tx, rx) = oneshot::channel();
    lock(&sess.pending).insert(id, tx);

    if let Err(err) = stdio_write_line(sess, payload).await {
        lock(&sess.pending).remove(&id);
        sess.alive.store(false, Ordering::Release);
        return Err(err);
    }

    match tokio::time::timeout(timeout, rx).await {
        Ok(Ok(result)) => result,
        Ok(Err(_)) => Err(format!("MCP stdio server '{server_id}' exited mid-request")),
        Err(_) => {
            lock(&sess.pending).remove(&id);
            Err(format!("MCP stdio server '{server_id}' timed out"))
        }
    }
}

async fn read_sse_jsonrpc_reply(
    server_id: &str,
    resp: reqwest::Response,
    expected_id: Option<&Value>,
    timeout: Duration,
) -> Result<Value, String> {
    let fut = async {
        let mut stream = resp.bytes_stream();
        let mut buf: Vec<u8> = Vec::new();
        let mut data_lines: Vec<String> = Vec::new();
        let mut data_bytes: usize = 0;
        let mut last_message: Option<Value> = None;

        while let Some(chunk) = stream.next().await {
            let bytes = chunk.map_err(|e| {
                format!(
                    "MCP server '{server_id}' SSE stream failed: {}",
                    e.without_url()
                )
            })?;
            if buf.len().saturating_add(bytes.len()) > MAX_MCP_MESSAGE_BYTES {
                return Err(format!(
                    "MCP server '{server_id}' SSE line exceeded {MAX_MCP_MESSAGE_BYTES} byte limit"
                ));
            }
            buf.extend_from_slice(&bytes);
            let mut offset = 0usize;
            while let Some(rel) = buf[offset..].iter().position(|&b| b == b'\n') {
                let end = offset + rel;
                let mut raw_line = &buf[offset..end];
                if raw_line.last() == Some(&b'\r') {
                    raw_line = &raw_line[..raw_line.len() - 1];
                }
                let line = String::from_utf8_lossy(raw_line);
                offset = end + 1;
                if line.is_empty() {
                    if !data_lines.is_empty() {
                        let data = data_lines.join("\n");
                        data_lines.clear();
                        data_bytes = 0;
                        if let Ok(msg) = serde_json::from_str::<Value>(&data) {
                            let matches_id = expected_id
                                .is_some_and(|want| msg.get("id") == Some(want))
                                && msg.get("method").is_none();
                            if matches_id {
                                return Ok(msg);
                            }
                            if msg.get("result").is_some() || msg.get("error").is_some() {
                                last_message = Some(msg);
                            }
                        }
                    }
                } else if let Some(rest) = line.strip_prefix("data:") {
                    let piece = rest.strip_prefix(' ').unwrap_or(rest);
                    data_bytes = data_bytes.saturating_add(piece.len());
                    if data_bytes > MAX_MCP_MESSAGE_BYTES {
                        return Err(format!(
                            "MCP server '{server_id}' SSE event exceeded {MAX_MCP_MESSAGE_BYTES} byte limit"
                        ));
                    }
                    data_lines.push(piece.to_owned());
                }
            }
            if offset > 0 {
                buf.drain(..offset);
                if buf.is_empty() && buf.capacity() > STREAM_BUF_SHRINK_THRESHOLD {
                    buf.shrink_to(STREAM_BUF_RETAIN_CAPACITY);
                }
            }
        }
        if !data_lines.is_empty()
            && let Ok(msg) = serde_json::from_str::<Value>(&data_lines.join("\n"))
            && (msg.get("result").is_some() || msg.get("error").is_some())
        {
            return Ok(msg);
        }
        last_message.ok_or_else(|| {
            format!("MCP server '{server_id}' SSE stream ended without a JSON-RPC reply")
        })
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
            let take = chunk.len().min(MAX_ERROR_SNIPPET_BYTES.saturating_sub(out.len()));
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

fn extract_jsonrpc_result(method: &str, message: Value) -> Result<Value, String> {
    if let Some(err) = message.get("error") {
        return Err(format_jsonrpc_error(method, err));
    }
    Ok(message.get("result").cloned().unwrap_or(Value::Null))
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

    use std::sync::atomic::AtomicUsize;

    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use zeron_proto::UpsertMcpServerRequest;

    use crate::profile::EngineProfile;

    fn test_manager(dir: &std::path::Path) -> Arc<McpServers> {
        let profile = EngineProfile::local(dir).unwrap();
        McpServers::new(&profile, dir, "dev-test", None)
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
                    let (_method, _path, headers, body) = read_http_request(&mut stream).await;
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
                                ("404 Not Found", None, r#"{"error":"session expired"}"#.to_owned())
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
        assert_eq!(pool.ready_server_names(), vec!["slack"]);

        // 1. Paginated tools/list discovers both pages and summarizes cleanly.
        let tools = pool
            .list_tools(Some("slack".into()), None, false)
            .await
            .unwrap();
        assert_eq!(tools.len(), 2);
        assert_eq!(tools[0].name, "slack_send_message");
        assert_eq!(tools[0].description, "Send a Slack message.");
        assert_eq!(tools[1].name, "slack_add_reaction");
        assert_eq!(list_count.load(Ordering::SeqCst), 2);

        // 2. Second tools/list hits cache (no extra upstream calls!).
        let filtered = pool
            .list_tools(None, Some("send".into()), false)
            .await
            .unwrap();
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].name, "slack_send_message");
        assert_eq!(list_count.load(Ordering::SeqCst), 2);

        // 3. Schema lookup returns full multi-line description + inputSchema.
        let schema = pool
            .tool_schema("slack".into(), "slack_send_message".into())
            .await
            .unwrap();
        assert!(schema.description.contains("Extra details."));
        assert_eq!(schema.input_schema["required"], json!(["channel"]));

        // 4. Call triggers 404 on sess-1 -> pool transparently re-inits to sess-2 & succeeds!
        let call = pool
            .call_tool(
                "slack".into(),
                "slack_send_message".into(),
                json!({ "channel": "C123" }),
            )
            .await
            .unwrap();
        assert!(!call.is_error);
        assert_eq!(call.content[0]["text"], "slack_send_message:C123:sess-2");
        assert_eq!(init_count.load(Ordering::SeqCst), 2);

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
        let tools = pool
            .list_tools(Some("legacy".into()), None, false)
            .await
            .unwrap();
        assert_eq!(tools.len(), 1);
        assert_eq!(tools[0].name, "legacy_ping");

        let call = pool
            .call_tool("legacy".into(), "legacy_ping".into(), json!({}))
            .await
            .unwrap();
        assert_eq!(call.content[0]["text"], "pong-sse");

        pool.shutdown();
        server_task.abort();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn pool_stdio_shares_one_child_across_calls_and_reaps_on_shutdown() {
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
        let tools = pool
            .list_tools(Some("local-tool".into()), None, false)
            .await
            .unwrap();
        assert_eq!(tools.len(), 1);
        assert_eq!(tools[0].name, "echo");

        let (r1, r2) = tokio::join!(
            pool.call_tool("local-tool".into(), "echo".into(), json!({})),
            pool.call_tool("local-tool".into(), "echo".into(), json!({}))
        );
        assert_eq!(r1.unwrap().content[0]["text"], "stdio-ok");
        assert_eq!(r2.unwrap().content[0]["text"], "stdio-ok");

        // Verify the pool spawned ONE single shared child process across all calls!
        let spawns = std::fs::read_to_string(&counter_file).unwrap();
        assert_eq!(spawns.lines().count(), 1, "must reuse one shared stdio child");

        pool.shutdown();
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
                    let (_m, _p, _h, body) = read_http_request(&mut stream).await;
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
        let (a, b) = tokio::join!(
            pool.list_tools(Some("idle-test".into()), None, false),
            pool.list_tools(Some("idle-test".into()), None, false),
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
}
