use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use futures::StreamExt;
use futures::stream::BoxStream;

use zeron_doc::{MessageRole, MessageStatus, SessionCommandPayload, SessionMessageEntry};
use zeron_engine::{EngineCore, HarnessRegistry};
use zeron_harness::{Harness, HarnessError, RunControls};
use zeron_proto::{
    AgentEvent, DoneStatus, HarnessId, Model, ReasoningLevel, RunRequest, SandboxLevel,
    SteeringMode,
};

const CHAT: &str = "chat-born-gen2-race";

struct OneLinerHarness;

#[async_trait]
impl Harness for OneLinerHarness {
    fn id(&self) -> HarnessId {
        HarnessId::Mock
    }
    fn display_name(&self) -> &str {
        "OneLiner"
    }
    fn supports_steering(&self) -> bool {
        false
    }
    fn steering_mode(&self) -> SteeringMode {
        SteeringMode::TurnBoundary
    }
    fn reasoning_levels(&self) -> &[ReasoningLevel] {
        &[ReasoningLevel::Medium]
    }
    async fn models(&self) -> Result<Vec<Model>, HarnessError> {
        Ok(vec![])
    }
    async fn run(
        &self,
        request: RunRequest,
        _controls: RunControls,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
        let events: Vec<Result<AgentEvent, HarnessError>> = vec![
            Ok(AgentEvent::SessionStarted {
                harness: HarnessId::Mock,
                model: "mock-1".into(),
                tools: vec![],
                cwd: request.cwd.clone(),
                session_id: "sess-race".into(),
                assistant_message_id: "a-1".into(),
            }),
            Ok(AgentEvent::TextDelta {
                text: "the codeword is PINEAPPLE".into(),
            }),
            Ok(AgentEvent::Done {
                status: DoneStatus::Completed,
                result: None,
                error: None,
                session_id: Some("sess-race".into()),
            }),
        ];
        Ok(futures::stream::iter(events).boxed())
    }
}

fn assemble(dir: &std::path::Path) -> EngineCore {
    let registry = HarnessRegistry::new();
    registry.register(Arc::new(OneLinerHarness));
    EngineCore::assemble(dir, Arc::new(registry), HarnessId::Mock, None)
        .expect("engine core assembles")
}

async fn wait_for<F>(mut predicate: F, what: &str)
where
    F: FnMut() -> bool,
{
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while !predicate() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for {what}"
        );
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
}

fn entries(core: &EngineCore) -> Vec<SessionMessageEntry> {
    core.doc_host
        .open(CHAT)
        .ok()
        .and_then(|h| h.doc().read_entries().ok())
        .unwrap_or_default()
}

fn complete_assistant_count(core: &EngineCore) -> usize {
    entries(core)
        .iter()
        .filter(|e| e.role == MessageRole::Assistant && e.status == Some(MessageStatus::Complete))
        .count()
}

#[tokio::test(flavor = "multi_thread")]
async fn transcript_survives_open_racing_create_chat() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("data");

    let watch_holder;
    {
        let core = assemble(&dir);

        let handle = core.doc_host.open(CHAT).expect("open before createChat");
        watch_holder = handle.watch_messages();
        let live_writer_ref = handle.doc_arc();

        let client = zeron_rpc::memory_client(core.rpc_service());
        client
            .call(
                zeron_rpc::methods::MUTATE,
                serde_json::json!({
                    "op": "createChat",
                    "chatId": CHAT,
                    "deviceId": core.device_id,
                }),
            )
            .await
            .expect("createChat lands after the open");
        core.workspace
            .rename_chat(CHAT, "Pre-titled")
            .expect("rename chat");

        core.doc_host
            .queue_command(
                CHAT,
                SessionCommandPayload::Run { injected: None,
                    request: RunRequest {
                        mcp: None,
                        prompt: "what's the codeword?".into(),
                        harness: None,
                        model: None,
                        reasoning: None,
                        model_options: Default::default(),
                        cwd: "~".into(),
                        sandbox: SandboxLevel::WorkspaceWrite,
                        auto_approve: true,
                        access: Default::default(),
                        plan: false,
                        code_mode: false,
                        zeron_mcp_only: false,
                        attachments: Vec::new(),
                        worktree: None,
                        resume: None,
                        env: Default::default(),
                        extra_mcp: Vec::new(),
                        system_instructions: None,
                        disable_native_subagents: false,
                    },
                    message_id: "msg-race-1".into(),
                },
            )
            .expect("queue run command");
        wait_for(|| complete_assistant_count(&core) == 1, "turn to complete").await;

        let mid = entries(&core);
        assert!(
            mid.iter().any(|e| e.role == MessageRole::User),
            "user message lost after registry row arrived: {mid:?}"
        );

        drop(live_writer_ref);
        core.shutdown().await;
    }
    drop(watch_holder);

    let core = assemble(&dir);
    let after = entries(&core);
    assert_eq!(
        complete_assistant_count(&core),
        1,
        "assistant turn lost across restart: {after:?}"
    );
    assert!(
        after.iter().any(|e| e.role == MessageRole::User),
        "user message lost across restart: {after:?}"
    );
    core.shutdown().await;
}
