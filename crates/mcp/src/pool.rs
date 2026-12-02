//! Shared wire types and trait for the engine-hosted external MCP client pool.
//!
//! `zeron-mcp` depends only on this narrow trait; the concrete pool lives in
//! `zeron-engine` (`crates/engine/src/mcp_servers/pool.rs`) so all chats and
//! stateless CLI invocations share one upstream connection per MCP server.

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Boxed `Send` future returned by [`ExternalMcpPool`] methods.
pub type PoolFuture<T> = Pin<Box<dyn Future<Output = T> + Send>>;

#[derive(Default)]
struct RevocationState {
    revoked: bool,
    next_id: u64,
    hooks: HashMap<u64, Box<dyn FnOnce() + Send>>,
}

/// Synchronous revocation coordinator shared between a run's [`crate::http::Grant`]
/// and downstream operations (queued stdio writes, live gateway upstream bodies).
///
/// [`Self::revoke`] runs synchronously inside `Grant::drop`, transitioning
/// `revoked = true` under the state mutex (serializing against writer start
/// transitions via [`Self::try_start_while_live`]) and immediately executing
/// all registered cleanup hooks without waiting for Tokio abort polling.
#[derive(Default)]
pub struct GrantRevocation {
    revoked: AtomicBool,
    state: Mutex<RevocationState>,
}

/// RAII guard that removes a registered hook from [`GrantRevocation`] when an
/// operation completes normally before revocation.
pub struct RevocationHookGuard {
    revocation: Arc<GrantRevocation>,
    id: u64,
}

impl Drop for RevocationHookGuard {
    fn drop(&mut self) {
        let mut st = self
            .revocation
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        st.hooks.remove(&self.id);
    }
}

impl GrantRevocation {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    pub fn is_revoked(&self) -> bool {
        self.revoked.load(Ordering::Acquire)
    }

    /// Register a synchronous cancellation hook invoked immediately on
    /// [`Self::revoke`]. Returns `None` if already revoked (without invoking
    /// `hook`, so callers can reject work before enqueuing).
    pub fn register(
        self: &Arc<Self>,
        hook: impl FnOnce() + Send + 'static,
    ) -> Option<RevocationHookGuard> {
        let mut st = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if st.revoked {
            return None;
        }
        st.next_id = st.next_id.wrapping_add(1);
        let id = st.next_id;
        st.hooks.insert(id, Box::new(hook));
        Some(RevocationHookGuard {
            revocation: self.clone(),
            id,
        })
    }

    /// Serialize an irreversible start transition (e.g. a stdio writer moving a
    /// queued frame to `WRITE_STARTED`) against [`Self::revoke`]. Returns
    /// `false` if revocation already won; otherwise executes `transition` under
    /// the revocation lock and returns its result.
    pub fn try_start_while_live(&self, transition: impl FnOnce() -> bool) -> bool {
        let st = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if st.revoked {
            return false;
        }
        transition()
    }

    /// Mark revoked under the state mutex and synchronously run all registered
    /// cancellation hooks.
    pub fn revoke(&self) {
        let hooks: Vec<Box<dyn FnOnce() + Send>> = {
            let mut st = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if st.revoked {
                return;
            }
            st.revoked = true;
            self.revoked.store(true, Ordering::Release);
            st.hooks.drain().map(|(_, h)| h).collect()
        };
        for hook in hooks {
            hook();
        }
    }
}

/// Isolation scope for pooled external MCP server sessions.
///
/// The pool shares HTTP transport clients and read-only tool catalogs across
/// chats, while stateful logical sessions (stdio child processes, legacy SSE
/// streams, and HTTP sessions with `Mcp-Session-Id`) are scoped per chat so
/// unrelated chats never collide on browser tabs, DB transactions, or working
/// directories.
#[derive(Clone, Default)]
pub struct SessionScope {
    /// Originating chat id (`None` for standalone terminal CLI sessions).
    pub chat_id: Option<String>,
    /// Trusted workspace working directory for launching pooled stdio servers.
    pub cwd: Option<String>,
    /// Synchronous revocation handle of the calling grant, when invoked under a
    /// run grant (serialized against stdio writer start transitions).
    pub revocation: Option<Arc<GrantRevocation>>,
}

impl std::fmt::Debug for SessionScope {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SessionScope")
            .field("chat_id", &self.chat_id)
            .field("cwd", &self.cwd)
            .field("has_revocation", &self.revocation.is_some())
            .finish()
    }
}

impl PartialEq for SessionScope {
    fn eq(&self, other: &Self) -> bool {
        self.chat_id == other.chat_id && self.cwd == other.cwd
    }
}

impl Eq for SessionScope {}

impl std::hash::Hash for SessionScope {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.chat_id.hash(state);
        self.cwd.hash(state);
    }
}

impl SessionScope {
    pub fn from_origin(origin: &crate::zeron::Origin) -> Self {
        Self {
            chat_id: origin.chat_id.clone(),
            cwd: origin.cwd.clone(),
            revocation: None,
        }
    }

    pub fn from_origin_with_revocation(
        origin: &crate::zeron::Origin,
        revocation: Arc<GrantRevocation>,
    ) -> Self {
        Self {
            chat_id: origin.chat_id.clone(),
            cwd: origin.cwd.clone(),
            revocation: Some(revocation),
        }
    }

    /// Stable slot partition key for stateful upstream sessions.
    pub fn partition_key(&self) -> &str {
        self.chat_id
            .as_deref()
            .filter(|s| !s.is_empty())
            .unwrap_or("_standalone")
    }
}

/// Summary of one configured external MCP server in the pool.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PooledServerInfo {
    pub id: String,
    pub name: String,
    pub agent_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    pub status: String,
    pub transport: String,
    pub ready: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_count: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Compact one-line summary of one external MCP tool (for low-token discovery).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PooledToolSummary {
    pub server: String,
    pub name: String,
    pub description: String,
}

/// Full schema for one external MCP tool (fetched on demand right before calling).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PooledToolSchema {
    pub server: String,
    pub name: String,
    pub description: String,
    pub input_schema: Value,
}

/// Result of executing one tool on a pooled external MCP server.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PooledCallResult {
    pub content: Vec<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub structured_content: Option<Value>,
    #[serde(default)]
    pub is_error: bool,
}

/// Collapse a multi-line MCP tool description into a compact single-line
/// summary bounded at `max_chars` characters.
pub fn summarize_description(raw: &str, max_chars: usize) -> String {
    let first_line = raw
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("");
    let mut collapsed = String::with_capacity(first_line.len().min(max_chars + 4));
    let mut prev_space = false;
    let mut count = 0usize;
    for ch in first_line.chars() {
        let is_ws = ch.is_whitespace();
        if is_ws {
            if prev_space || collapsed.is_empty() {
                continue;
            }
            prev_space = true;
        } else {
            prev_space = false;
        }
        if count >= max_chars {
            let trimmed = collapsed.trim_end();
            collapsed.truncate(trimmed.len());
            collapsed.push('…');
            return collapsed;
        }
        collapsed.push(if is_ws { ' ' } else { ch });
        count += 1;
    }
    collapsed.trim_end().to_owned()
}

/// Engine-hosted pool of shared upstream external MCP server clients.
pub trait ExternalMcpPool: Send + Sync {
    /// Snapshot of configured external MCP servers (enabled or not, ready or not).
    fn list_servers(&self) -> PoolFuture<Vec<PooledServerInfo>>;

    /// Synchronous snapshot of agent names for enabled, ready external servers
    /// (used to build compact `initialize` / `server/discover` instructions).
    fn ready_server_names(&self) -> Vec<String>;

    /// List tools across one server (or every ready server when `server` is
    /// `None`), optionally filtered by case-insensitive `search`.
    fn list_tools(
        &self,
        scope: &SessionScope,
        server: Option<String>,
        search: Option<String>,
        refresh: bool,
    ) -> PoolFuture<Result<Vec<PooledToolSummary>, String>>;

    /// Retrieve the full description and JSON input schema for one tool.
    fn tool_schema(
        &self,
        scope: &SessionScope,
        server: String,
        tool: String,
    ) -> PoolFuture<Result<PooledToolSchema, String>>;

    /// Execute `tool` on `server` with `arguments`.
    fn call_tool(
        &self,
        scope: &SessionScope,
        server: String,
        tool: String,
        arguments: Value,
    ) -> PoolFuture<Result<PooledCallResult, String>>;
}

#[cfg(test)]
mod tests {
    use super::summarize_description;

    #[test]
    fn summarize_description_picks_first_line_collapses_spaces_and_truncates() {
        assert_eq!(summarize_description("", 140), "");
        assert_eq!(
            summarize_description("\n\n  Send   a   Slack\tmessage. \nSecond paragraph.", 140),
            "Send a Slack message."
        );
        let long = "a".repeat(200);
        let cut = summarize_description(&long, 20);
        assert_eq!(cut.chars().count(), 21);
        assert!(cut.ends_with('…'));
    }
}
