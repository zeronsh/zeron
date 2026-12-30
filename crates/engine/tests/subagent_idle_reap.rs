use std::sync::{Arc, Once};
use std::time::Duration;

use async_trait::async_trait;
use futures::StreamExt;
use futures::stream::BoxStream;
use tokio::sync::{Mutex, mpsc};

use zeron_doc::{MessagePart, SessionMessageEntry, SubagentStatus};
use zeron_engine::{EngineCore, HarnessRegistry};
use zeron_harness::{Harness, HarnessError, RunControls};
use zeron_proto::{
    AgentEvent, DoneStatus, HarnessId, Model, ReasoningLevel, RunRequest, SandboxLevel,
    SessionStatus, SteeringMode, ToolCall,
};

const CHAT: &str = "chat-subagent-reap";
const SPAWN: &str = "toolu_spawn";
const IDLE_MS: u64 = 400;

fn init_env() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        unsafe { std::env::set_var("ZERON_SESSION_IDLE_MS", IDLE_MS.to_string()) };
    });
}

fn run_request(prompt: &str) -> RunRequest {
    RunRequest {
        mcp: None,
        prompt: prompt.into(),
        harness: None,
        model: None,
        reasoning: None,
        model_options: Default::default(),
        cwd: "/tmp".into(),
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
    }
}

fn done(status: DoneStatus) -> AgentEvent {
    AgentEvent::Done {
        status,
        result: None,
        error: None,
        session_id: Some("hs-r".into()),
    }
}

fn tagged(event: AgentEvent) -> AgentEvent {
    AgentEvent::Subagent {
        parent_tool_use_id: SPAWN.into(),
        event: Box::new(event),
    }
}

struct FeedHarness {
    main_prompt: String,
    feed: Mutex<Option<mpsc::UnboundedReceiver<AgentEvent>>>,
    turn: Arc<std::sync::Mutex<Option<zeron_harness::TurnControl>>>,
}

#[async_trait]
impl Harness for FeedHarness {
    fn id(&self) -> HarnessId {
        HarnessId::Mock
    }
    fn display_name(&self) -> &str {
        "Feed"
    }
    fn supports_steering(&self) -> bool {
        true
    }
    fn steering_mode(&self) -> SteeringMode {
        SteeringMode::StepBoundary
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
        controls: RunControls,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
        if request.prompt != self.main_prompt {
            let events = vec![Ok(done(DoneStatus::Completed))];
            return Ok(futures::stream::iter(events).boxed());
        }
        let mut feed = self
            .feed
            .lock()
            .await
            .take()
            .expect("FeedHarness serves the main dispatch once per test");
        *self.turn.lock().unwrap() = Some(controls.turn.clone());
        let (tx, rx) = mpsc::channel::<Result<AgentEvent, HarnessError>>(64);
        let cancel = controls.interrupt.clone();
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = cancel.cancelled() => return,
                    event = feed.recv() => match event {
                        Some(event) => {
                            if tx.send(Ok(event)).await.is_err() {
                                return;
                            }
                        }
                        None => return,
                    },
                }
            }
        });
        Ok(futures::stream::unfold(rx, |mut rx| async move {
            rx.recv().await.map(|event| (event, rx))
        })
        .boxed())
    }
}

fn entries(core: &EngineCore) -> Vec<SessionMessageEntry> {
    core.doc_host
        .open(CHAT)
        .ok()
        .and_then(|h| h.doc().read_entries().ok())
        .unwrap_or_default()
}

fn chip_status(core: &EngineCore) -> Option<SubagentStatus> {
    entries(core)
        .iter()
        .flat_map(|e| &e.parts)
        .find_map(|p| match p {
            MessagePart::Tool {
                id,
                subagent_status,
                ..
            } if id == SPAWN => *subagent_status,
            _ => None,
        })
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
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

struct Parked {
    core: EngineCore,
    feed: mpsc::UnboundedSender<AgentEvent>,
    turn: Arc<std::sync::Mutex<Option<zeron_harness::TurnControl>>>,
    _dir: tempfile::TempDir,
}

async fn park_after_spawn() -> Parked {
    init_env();
    let (feed, rx) = mpsc::unbounded_channel();
    let turn = Arc::new(std::sync::Mutex::new(None));
    let registry = HarnessRegistry::new();
    registry.register(Arc::new(FeedHarness {
        main_prompt: "fan out".into(),
        feed: Mutex::new(Some(rx)),
        turn: turn.clone(),
    }));
    let dir = tempfile::tempdir().unwrap();
    let core = EngineCore::assemble(dir.path(), Arc::new(registry), HarnessId::Mock, None)
        .expect("engine core assembles");
    core.sessions
        .dispatch(CHAT, HarnessId::Mock, run_request("fan out"), None)
        .await
        .expect("dispatch");

    feed.send(AgentEvent::SessionStarted {
        harness: HarnessId::Mock,
        model: "mock-1".into(),
        tools: vec![],
        cwd: "/tmp".into(),
        session_id: "hs-r".into(),
        assistant_message_id: "a-r".into(),
    })
    .unwrap();
    feed.send(AgentEvent::ToolCall {
        id: SPAWN.into(),
        call: ToolCall::Unknown {
            name: "Agent: scout".into(),
            input: Some(serde_json::json!({"description": "scout", "prompt": "look around"})),
        },
    })
    .unwrap();
    feed.send(AgentEvent::ToolResult {
        id: SPAWN.into(),
        is_error: false,
        output: None,
        diff: None,
        preview_paths: Vec::new(),
        image_payloads: Vec::new(),
        exit_code: None,
    })
    .unwrap();
    feed.send(done(DoneStatus::Completed)).unwrap();
    wait_for(
        || {
            core.sessions
                .session_status(CHAT)
                .is_some_and(|s| s.status == SessionStatus::Idle)
        },
        "park after Done",
    )
    .await;
    Parked {
        core,
        feed,
        turn,
        _dir: dir,
    }
}

#[tokio::test]
async fn background_work_holds_a_machine_awake() {
    let Parked {
        core, feed: _feed, turn, _dir,
    } = park_after_spawn().await;
    let turn = turn.lock().unwrap().clone().expect("the main run's turn control");
    assert_eq!(core.sessions.run_counts().background, 0);

    turn.set_background(1);
    let counts = core.sessions.run_counts();
    assert_eq!((counts.active, counts.background), (0, 1));
    let busy = core.doc_host.quiesce_for_sleep().await.unwrap_err();
    assert!(busy.contains("background work"), "{busy}");

    turn.set_background(0);
    assert_eq!(core.sessions.run_counts().background, 0);
    core.doc_host.quiesce_for_sleep().await.expect("idle now");
    core.doc_host.lift_quiesce();
    core.sessions.shutdown().await;
}

#[tokio::test]
async fn reaper_spares_a_parked_session_with_a_live_subagent() {
    let Parked {
        core, feed, _dir, ..
    } = park_after_spawn().await;

    let started = tokio::time::Instant::now();
    while started.elapsed() < Duration::from_millis(IDLE_MS * 4) {
        let _ = feed.send(tagged(AgentEvent::TextDelta {
            text: "still digging. ".into(),
        }));
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let _ = feed.send(tagged(done(DoneStatus::Completed)));

    wait_for(
        || chip_status(&core).is_some_and(|s| s != SubagentStatus::Running),
        "subagent chip to settle",
    )
    .await;
    assert_eq!(
        chip_status(&core),
        Some(SubagentStatus::Done),
        "the idle reaper killed a live background subagent"
    );

    wait_for(|| feed.is_closed(), "reap after the subagent settled").await;
    assert_eq!(chip_status(&core), Some(SubagentStatus::Done));

    core.sessions.shutdown().await;
}

#[tokio::test]
async fn reaper_still_ends_a_session_whose_subagent_went_silent() {
    let Parked {
        core, feed, _dir, ..
    } = park_after_spawn().await;

    feed.send(tagged(AgentEvent::TextDelta {
        text: "starting. ".into(),
    }))
    .unwrap();
    wait_for(
        || chip_status(&core) == Some(SubagentStatus::Running),
        "subagent chip to run",
    )
    .await;

    tokio::time::sleep(Duration::from_millis(IDLE_MS * 3)).await;
    assert!(!feed.is_closed(), "reaped a subagent inside its window");
    assert_eq!(chip_status(&core), Some(SubagentStatus::Running));

    wait_for(|| feed.is_closed(), "reap of the silent subagent").await;
    wait_for(
        || chip_status(&core) == Some(SubagentStatus::Failed),
        "lost subagent chip to fail",
    )
    .await;

    core.sessions.shutdown().await;
}
