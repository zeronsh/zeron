//! A turn in progress, for tests: a harness whose runs stay Working until
//! the test ends them, started the way the engine starts one (the message,
//! with the engine's stamp, written before the session is Working), and
//! the request each run was handed, as a harness receives it.

use std::sync::{Arc, Mutex};

use futures::StreamExt;
use tokio::sync::mpsc;
use zeron_harness::{Harness, RunControls};
use zeron_proto::{AgentEvent, DoneStatus, HarnessId, RunRequest, SandboxLevel, SessionStatus};

use crate::registry::HarnessRegistry;

/// A run: what it was handed, and its feed while it runs.
type Run = (RunRequest, Option<mpsc::UnboundedSender<AgentEvent>>);

/// Every run the harness was asked for: what it was handed and how to feed
/// it events (`None` once it ended: its stream closed, as a harness process
/// exits, so the chat's next turn is a run of its own).
#[derive(Clone, Default)]
pub(super) struct Turns {
    runs: Arc<Mutex<Vec<Run>>>,
    /// The engine's RPC service, kept for the test as the app keeps its own
    /// (what judges a turn reaches the engine's services through it).
    rpc: Arc<Mutex<Option<Arc<crate::rpc::EngineRpc>>>>,
}

struct Held(Turns);

#[async_trait::async_trait]
impl Harness for Held {
    fn id(&self) -> HarnessId {
        HarnessId::Mock
    }
    fn display_name(&self) -> &str {
        "Held"
    }
    fn supports_steering(&self) -> bool {
        true
    }
    fn steering_mode(&self) -> zeron_proto::SteeringMode {
        zeron_proto::SteeringMode::StepBoundary
    }
    fn reasoning_levels(&self) -> &[zeron_proto::ReasoningLevel] {
        &[zeron_proto::ReasoningLevel::Medium]
    }
    async fn models(&self) -> Result<Vec<zeron_proto::Model>, zeron_harness::HarnessError> {
        Ok(vec![])
    }
    async fn run(
        &self,
        request: RunRequest,
        controls: RunControls,
    ) -> Result<futures::stream::BoxStream<'static, Result<AgentEvent, zeron_harness::HarnessError>>, zeron_harness::HarnessError> {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let _ = tx.send(AgentEvent::SessionStarted {
            harness: HarnessId::Mock,
            model: "m".into(),
            tools: vec![],
            cwd: "/tmp".into(),
            session_id: uuid::Uuid::new_v4().to_string(),
            assistant_message_id: uuid::Uuid::new_v4().to_string(),
        });
        // (What is steered in is taken, as a harness does.)
        let (mut steering, steered) = (controls.steering, tx.downgrade());
        tokio::spawn(async move {
            while steering.recv().await.is_some() {
                if let Some(tx) = steered.upgrade() {
                    let _ = tx.send(AgentEvent::Steered { assistant_message_id: None, next_assistant_message_id: None });
                }
            }
        });
        self.0.runs.lock().unwrap().push((request, Some(tx)));
        Ok(futures::stream::poll_fn(move |cx| rx.poll_recv(cx).map(|e| e.map(Ok))).boxed())
    }
}

/// An engine with Orchestrators on whose runs stay Working until ended.
pub(super) async fn core_with_turns() -> (tempfile::TempDir, crate::EngineCore, Turns) {
    let temp = tempfile::tempdir().unwrap();
    let turns = Turns::default();
    let registry = HarnessRegistry::new();
    registry.register(Arc::new(Held(turns.clone())));
    let core = crate::EngineCore::assemble_with_profile(
        crate::EngineProfile::local(temp.path()).unwrap(),
        Arc::new(registry),
        HarnessId::Mock,
        None,
    )
    .unwrap();
    core.set_orchestrators(true).await;
    *turns.rpc.lock().unwrap() = Some(core.rpc_service());
    (temp, core, turns)
}

fn request(prompt: &str) -> RunRequest {
    RunRequest {
        prompt: prompt.into(),
        harness: None,
        model: None,
        reasoning: None,
        model_options: serde_json::Map::new(),
        cwd: "/tmp".into(),
        sandbox: SandboxLevel::WorkspaceWrite,
        auto_approve: false,
        access: Default::default(),
        plan: false,
        code_mode: false,
        zeron_mcp_only: false,
        resume: None,
        attachments: Vec::new(),
        worktree: None,
        mcp: None,
        extra_mcp: Vec::new(),
        env: Default::default(),
        system_instructions: None,
        disable_native_subagents: false,
    }
}

async fn until(mut f: impl FnMut() -> bool, what: &str) {
    for _ in 0..500 {
        if f() {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    panic!("never: {what}");
}

impl Turns {
    /// Start a turn of `chat` with a message stamped `stamp` (`None`: the
    /// person's), as the engine does: its message written, then the run
    /// Working. The run's index.
    pub(super) async fn start(&self, core: &crate::EngineCore, chat: &str, stamp: Option<zeron_doc::Injected>) -> usize {
        let before = self.runs.lock().unwrap().len();
        let id = uuid::Uuid::new_v4().to_string();
        core.doc_host.open(chat).unwrap().expect_injected(&id, stamp.as_ref());
        core.sessions.dispatch(chat, HarnessId::Mock, request("go"), Some(id.clone())).await.unwrap();
        until(|| self.runs.lock().unwrap().len() > before, "the run started").await;
        until(|| core.sessions.turn_in_flight(chat), "the turn is Working").await;
        let written = core.doc_host.open(chat).unwrap().doc().read_entries_shared().unwrap();
        assert!(written.iter().any(|e| e.id == id), "its message is written");
        before
    }

    /// A message stamped `stamp` steered into `chat`'s turn under way.
    pub(super) async fn steer(&self, core: &crate::EngineCore, chat: &str, stamp: Option<zeron_doc::Injected>) {
        let id = uuid::Uuid::new_v4().to_string();
        core.doc_host.open(chat).unwrap().expect_injected(&id, stamp.as_ref());
        let outcome = core.sessions.steer_now(chat, "and", Vec::new(), Some(id), chrono::Utc::now().timestamp_millis()).await.unwrap();
        assert_eq!(outcome, crate::sessions::SteerOutcome::Accepted);
    }

    /// End run `run` (of `chat`): its turn over. What was steered into it
    /// and never taken (this harness takes nothing) the engine runs again
    /// after it: the runs started since are ended too.
    pub(super) async fn end(&self, core: &crate::EngineCore, chat: &str, run: usize) {
        let mut from = run;
        for _ in 0..20 {
            let feeds: Vec<_> = {
                let mut runs = self.runs.lock().unwrap();
                let open = runs[from..].iter_mut().filter_map(|(_, feed)| feed.take()).collect();
                from = runs.len();
                open
            };
            for feed in feeds {
                let _ = feed.send(AgentEvent::Done { status: DoneStatus::Completed, result: None, error: None, session_id: None });
            }
            for _ in 0..50 {
                let idle = core.sessions.session_status(chat).is_some_and(|s| s.status == SessionStatus::Idle);
                if idle && self.count() == from {
                    return;
                }
                if self.count() > from {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        }
        panic!("never: the turn ended");
    }

    /// End run `run` only: the turn queued behind it starts. Its index.
    pub(super) async fn next(&self, run: usize) -> usize {
        let after = self.count();
        if let Some(feed) = self.runs.lock().unwrap()[run].1.take() {
            let _ = feed.send(AgentEvent::Done { status: DoneStatus::Completed, result: None, error: None, session_id: None });
        }
        until(|| self.count() > after, "the next turn started").await;
        after
    }

    /// What run `run` was handed, as the harness received it.
    pub(super) fn request(&self, run: usize) -> RunRequest {
        self.runs.lock().unwrap()[run].0.clone()
    }

    /// How many runs were started.
    pub(super) fn count(&self) -> usize {
        self.runs.lock().unwrap().len()
    }
}
