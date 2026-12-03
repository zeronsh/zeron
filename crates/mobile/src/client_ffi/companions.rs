use std::sync::Arc;

use zeron_client as zc;

use super::CoreClient;
use super::session::SessionHandle;
use super::types::CoreResult;

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum SubagentState {
    Running,
    Done,
    Failed,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct SubagentRow {
    pub id: String,
    pub chat_id: Option<String>,
    pub device_name: Option<String>,
    pub harness: Option<String>,
    pub asks: bool,
    pub doc_id: Option<String>,
    pub title: String,
    pub model: Option<String>,
    pub kind: Option<String>,
    pub state: SubagentState,
    pub tail: Option<String>,
    pub started_at_ms: i64,
}

impl From<zc::SubagentInfo> for SubagentRow {
    fn from(s: zc::SubagentInfo) -> Self {
        let (chat_id, device_name, harness, asks) = match s.origin {
            zc::SubagentOrigin::Native => (None, None, None, false),
            zc::SubagentOrigin::Delegated { chat_id, device_name, harness, asks, .. } => (Some(chat_id), device_name, harness, asks),
        };
        Self {
            chat_id,
            device_name,
            harness,
            asks,
            id: s.id,
            doc_id: s.doc_id,
            title: s.title,
            model: s.model,
            kind: s.kind,
            state: match s.state {
                zc::SubagentState::Running => SubagentState::Running,
                zc::SubagentState::Done => SubagentState::Done,
                zc::SubagentState::Failed => SubagentState::Failed,
            },
            tail: s.tail,
            started_at_ms: s.started_at_ms,
        }
    }
}

#[uniffi::export]
impl SessionHandle {
    pub fn subagents(&self) -> Vec<SubagentRow> {
        self.inner
            .subagents()
            .into_iter()
            .map(Into::into)
            .collect()
    }
}

#[uniffi::export]
impl CoreClient {
    pub fn create_side_chat(&self, parent_id: String) -> CoreResult<String> {
        Ok(self.client.create_side_chat(&parent_id)?)
    }

    pub async fn fork_side_chat(&self, source_id: String) -> CoreResult<String> {
        let client = self.client.clone();
        zc::runtime::run(async move { client.fork_side_chat(&source_id).await })
            .await
            .map_err(Into::into)
    }
}

pub(crate) struct SubagentFollow(#[allow(dead_code)] pub(crate) zc::SubagentWatch);

pub(crate) fn follow_subagent(
    client: &CoreClient,
    chat_id: &str,
    doc_id: &str,
    frozen: bool,
    sink: Arc<dyn zc::SubagentSink>,
) -> Option<SubagentFollow> {
    client
        .client
        .watch_subagent(chat_id, doc_id, frozen, sink)
        .ok()
        .map(SubagentFollow)
}
