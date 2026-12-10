use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub type PoolFuture<T> = Pin<Box<dyn Future<Output = T> + Send>>;

#[derive(Default)]
struct RevocationState {
    revoked: bool,
    next_id: u64,
    hooks: HashMap<u64, Box<dyn FnOnce() + Send>>,
}

#[derive(Default)]
pub struct GrantRevocation {
    revoked: AtomicBool,
    state: Mutex<RevocationState>,
}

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

#[derive(Clone, Default)]
pub struct SessionScope {
    pub chat_id: Option<String>,
    pub cwd: Option<String>,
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

    pub fn partition_key(&self) -> &str {
        self.chat_id
            .as_deref()
            .filter(|s| !s.is_empty())
            .unwrap_or("_standalone")
    }
}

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

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PooledToolSummary {
    pub server: String,
    pub name: String,
    pub description: String,
    /// The tool's read-only hint (MCP `annotations.readOnlyHint`), when it
    /// gives one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read_only: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PooledToolSchema {
    pub server: String,
    pub name: String,
    pub description: String,
    pub input_schema: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PooledCallResult {
    pub content: Vec<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub structured_content: Option<Value>,
    #[serde(default)]
    pub is_error: bool,
}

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

pub trait ExternalMcpPool: Send + Sync {
    fn list_servers(&self) -> PoolFuture<Vec<PooledServerInfo>>;

    fn ready_server_names(&self) -> Vec<String>;

    fn list_tools(
        &self,
        scope: &SessionScope,
        server: Option<String>,
        search: Option<String>,
        refresh: bool,
    ) -> PoolFuture<Result<Vec<PooledToolSummary>, String>>;

    fn tool_schema(
        &self,
        scope: &SessionScope,
        server: String,
        tool: String,
    ) -> PoolFuture<Result<PooledToolSchema, String>>;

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
